//! Per-object field decoder for the save body.
//!
//! Each [`super::toc::TocEntry`] points to a `(data_offset, data_size)`
//! slice in the body. That slice's layout is:
//!
//! ```text
//! u16 mask_byte_count
//! u8  mask_bytes[mask_byte_count]   // one presence bit per field
//! u32 reserved_u32
//! ...field payloads, decoded per the schema's TypeDef...
//! ```
//!
//! The presence mask gates whether a given field is encoded at all. The
//! field walk itself is **bidirectional**: trailing fixed-size fields are
//! peeled off the tail first, then the remaining fields are decoded
//! forward from the head. This is what the Python `save_parser.py`
//! does and we mirror it byte-for-byte so existing fixtures keep matching.
//!
//! Decode failures are tolerated: when a field decoder hits a structural
//! issue we stop walking forward from that point and let the caller see
//! the residue in the block's `undecoded_ranges`. This matches the
//! Python parser's defensive style — better to decode 95% of a save
//! than fail outright on one unfamiliar field shape.

use std::collections::HashMap;
use std::io;

use super::object::{
    ABSENT_MARKER, DecodedField, FieldKind, FieldValue, ObjectBlock, ObjectLocatorWrapper,
    absent_kind_has_marker, decode_scalar, field_present, type_index_map,
};
use super::schema::{FieldDef, Schema, TypeDef};
use super::toc::Toc;

/// Decode every TOC entry whose `class_index` resolves to a schema type.
/// Entries with unknown class indices are skipped silently (matches the
/// Python parser's tolerance).
pub fn decode_blocks(raw: &[u8], schema: &Schema, toc: &Toc) -> Vec<ObjectBlock> {
    let by_index = type_index_map(&schema.types);
    toc.entries
        .iter()
        .filter_map(|entry| {
            let type_def = by_index.get(&entry.class_index).copied()?;
            decode_one_block(raw, entry, type_def, &by_index)
        })
        .collect()
}

fn decode_one_block(
    raw: &[u8],
    entry: &super::toc::TocEntry,
    type_def: &TypeDef,
    by_index: &HashMap<u32, &TypeDef>,
) -> Option<ObjectBlock> {
    let block_start = entry.data_offset as usize;
    let block_end = (entry.data_offset as usize + entry.data_size as usize).min(raw.len());
    if block_end <= block_start || block_start + 2 > block_end {
        return None;
    }

    let expected_mask_bytes = type_def.fields.len().div_ceil(8).max(1);
    let actual_mask_bytes = u16::from_le_bytes(raw[block_start..block_start + 2].try_into().ok()?);
    let mask_byte_count = if (1..=16).contains(&actual_mask_bytes) {
        actual_mask_bytes as usize
    } else {
        expected_mask_bytes
    };

    let header_end = block_start + 2 + mask_byte_count + 4;
    if header_end > block_end {
        return None;
    }
    let mask_bytes = raw[block_start + 2..block_start + 2 + mask_byte_count].to_vec();
    let reserved_u32 = u32::from_le_bytes(
        raw[block_start + 2 + mask_byte_count..block_start + 2 + mask_byte_count + 4]
            .try_into()
            .ok()?,
    );

    // The engine's own layout first (`walk_fields_with_markers`), accepted
    // only when it accounts for the block to the last byte. Anything it
    // cannot explain falls through to the legacy walk below, unchanged.
    if let Some((fields, end)) =
        walk_fields_with_markers(raw, type_def, &mask_bytes, header_end, block_end, by_index)
        && end == block_end
    {
        let undecoded_ranges = compute_undecoded_ranges(header_end, block_end, &fields);
        return Some(ObjectBlock {
            class_index: entry.class_index,
            class_name: type_def.name.clone(),
            data_offset: entry.data_offset,
            data_size: entry.data_size,
            mask_byte_count: actual_mask_bytes,
            mask_bytes,
            reserved_u32,
            fields,
            trailing_pad: Vec::new(),
            undecoded_ranges,
            locator_wrapper: None,
        });
    }

    let (fields, mut undecoded) =
        decode_fields_in_region(raw, type_def, &mask_bytes, header_end, block_end, by_index);

    // Absorb a small trailer region between the forward-walk end and
    // the reverse-peel start (or, when no reverse pass ran, between
    // the forward end and `block_end`). The engine writes a varying
    // number of bytes there in some blocks; the original Python parser
    // leaves them as undecoded too. We capture the bytes on the block
    // for round-trip rather than dropping them.
    //
    // Cap at 16 bytes so a real decode failure (which produces much
    // larger residuals) is still surfaced via `undecoded_ranges`. The
    // per-class census is `_probe_save_trailing_pad_census` (listed in
    // docs/save-side-probes.md).
    const TRAILING_PAD_MAX: usize = 16;
    let trailing_pad: Vec<u8> = if undecoded.len() == 1 {
        let (s, e) = undecoded[0];
        let len = e - s;
        if (1..=TRAILING_PAD_MAX).contains(&len) && e <= raw.len() {
            let pad = raw[s..e].to_vec();
            undecoded.clear();
            pad
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Some(ObjectBlock {
        class_index: entry.class_index,
        class_name: type_def.name.clone(),
        data_offset: entry.data_offset,
        data_size: entry.data_size,
        mask_byte_count: actual_mask_bytes,
        mask_bytes,
        reserved_u32,
        fields,
        trailing_pad,
        undecoded_ranges: undecoded,
        locator_wrapper: None,
    })
}

/// Walk a region's fields head/tail-style, producing a `DecodedField` per
/// schema field plus a list of byte ranges nothing placed.
pub(crate) fn decode_fields_in_region(
    raw: &[u8],
    type_def: &TypeDef,
    mask_bytes: &[u8],
    region_start: usize,
    region_end: usize,
    by_index: &HashMap<u32, &TypeDef>,
) -> (Vec<DecodedField>, Vec<(usize, usize)>) {
    // Seed with one DecodedField per schema field, all "unknown" until a
    // decoder places them.
    let mut fields: Vec<DecodedField> = type_def
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| DecodedField {
            field_index: i as u32,
            name: f.name.clone(),
            type_name: f.type_name.clone(),
            meta_kind: f.meta_kind,
            meta_size: f.meta_size,
            meta_aux: f.meta_aux,
            present: field_present(mask_bytes, i),
            absent_marker: false,
            kind: if field_present(mask_bytes, i) {
                FieldKind::Unknown
            } else {
                FieldKind::Absent
            },
            value: FieldValue::None,
            start: 0,
            end: 0,
            note: String::new(),
        })
        .collect();

    // Reverse pass: peel trailing fixed-size scalars from the tail.
    let mut tail_cursor = region_end;
    for index in (0..type_def.fields.len()).rev() {
        let field = &type_def.fields[index];
        let target = &mut fields[index];
        if !target.present {
            continue;
        }
        if field.meta_kind != 0 && field.meta_kind != 2 {
            break;
        }
        let size = field.meta_size as usize;
        if size == 0 || tail_cursor < region_start + size {
            break;
        }
        let start = tail_cursor - size;
        target.kind = FieldKind::FixedSuffix;
        target.value = FieldValue::Scalar(decode_scalar(&raw[start..tail_cursor], field));
        target.start = start;
        target.end = tail_cursor;
        tail_cursor = start;
    }

    // Forward pass: decode head fields until we hit an issue. Each decoder
    // returns either Ok(new_cursor) or breaks out, leaving the field as
    // Unknown and the remaining bytes in undecoded_ranges.
    let mut head_cursor = region_start;
    'outer: for index in 0..type_def.fields.len() {
        let field = &type_def.fields[index];
        let target_present = fields[index].present;
        let target_already = fields[index].kind != FieldKind::Unknown
            && fields[index].kind != FieldKind::Absent;
        if !target_present {
            continue;
        }
        if target_already {
            // Already placed by the reverse pass.
            continue;
        }
        if head_cursor >= tail_cursor {
            break;
        }

        match field.meta_kind {
            0 | 2 if field.meta_size > 0 => {
                let size = field.meta_size as usize;
                if head_cursor + size > tail_cursor {
                    break 'outer;
                }
                let target = &mut fields[index];
                target.kind = FieldKind::FixedPrefix;
                target.value =
                    FieldValue::Scalar(decode_scalar(&raw[head_cursor..head_cursor + size], field));
                target.start = head_cursor;
                target.end = head_cursor + size;
                head_cursor += size;
            }
            1 if field.meta_size > 0 => {
                match decode_inline_bytes(raw, head_cursor, field, tail_cursor) {
                    Ok((end, value)) => {
                        let target = &mut fields[index];
                        target.kind = FieldKind::InlineBytes;
                        target.value = value;
                        target.start = head_cursor;
                        target.end = end;
                        head_cursor = end;
                    }
                    Err(_) => break 'outer,
                }
            }
            3 if field.meta_size > 0 => {
                match decode_dynamic_array(raw, head_cursor, field, tail_cursor) {
                    Ok((end, value, header_variant)) => {
                        let target = &mut fields[index];
                        target.kind = FieldKind::DynamicArray;
                        target.value = value;
                        target.start = head_cursor;
                        target.end = end;
                        target.note = header_variant.into();
                        head_cursor = end;
                    }
                    Err(_) => break 'outer,
                }
            }
            4 | 5 => {
                match decode_inline_object_locator(raw, head_cursor, tail_cursor, by_index, field.meta_kind) {
                    Ok((end, value)) => {
                        let target = &mut fields[index];
                        target.kind = FieldKind::ObjectLocator;
                        target.value = value;
                        target.start = head_cursor;
                        target.end = end;
                        head_cursor = end;
                    }
                    Err(_) => break 'outer,
                }
            }
            6 | 7 => match decode_object_list(raw, head_cursor, tail_cursor, by_index) {
                Ok((end, value, header_variant)) => {
                    let target = &mut fields[index];
                    target.kind = FieldKind::ObjectList;
                    target.value = value;
                    target.start = head_cursor;
                    target.end = end;
                    target.note = header_variant.into();
                    head_cursor = end;
                }
                Err(_) => break 'outer,
            },
            _ => break 'outer,
        }
    }

    let undecoded = compute_undecoded_ranges(region_start, region_end, &fields);
    (fields, undecoded)
}

// ── Marker-aware walk ──────────────────────────────────────────────────────
//
// The engine serialises an object's fields strictly in schema order. A
// present field writes its payload; an absent field writes nothing, EXCEPT
// absent dynamic arrays (meta_kind 3) and object lists (6 / 7), which each
// write one 0x01 byte (`absent_kind_has_marker`). Present arrays and lists
// open with a 0x00 tag followed by a u32 count.
//
// The legacy walks (`decode_fields_in_region`, the inline-payload walk)
// skip absent fields without consuming anything, so every marker lands in
// the NEXT field: scalars read one byte early per preceding marker, list
// headers match "marker run" variants, dynamic arrays carry leading/trailing
// 01 runs, and what is left at the end becomes `trailing_pad`. The bytes
// still round-trip, but the values after an absent array/list are wrong.
//
// `walk_fields_with_markers` decodes with the real rule and is strict: it
// returns `None` the moment the rule does not explain a byte (a missing
// marker, an array or list without its 0x00 tag, a list whose elements do
// not all decode, a locator without a decodable child). Callers then fall
// back to the legacy walk unchanged, so a block the rule cannot explain
// decodes exactly as the legacy walk reads it.

/// Every schema field placed, and the cursor just past the last one.
type MarkerWalk = (Vec<DecodedField>, usize);

fn walk_fields_with_markers(
    raw: &[u8],
    type_def: &TypeDef,
    mask_bytes: &[u8],
    region_start: usize,
    limit: usize,
    by_index: &HashMap<u32, &TypeDef>,
) -> Option<MarkerWalk> {
    let mut cursor = region_start;
    let mut fields = Vec::with_capacity(type_def.fields.len());
    for (i, def) in type_def.fields.iter().enumerate() {
        let present = field_present(mask_bytes, i);
        let mut field = DecodedField {
            field_index: i as u32,
            name: def.name.clone(),
            type_name: def.type_name.clone(),
            meta_kind: def.meta_kind,
            meta_size: def.meta_size,
            meta_aux: def.meta_aux,
            present,
            absent_marker: false,
            kind: if present {
                FieldKind::Unknown
            } else {
                FieldKind::Absent
            },
            value: FieldValue::None,
            start: 0,
            end: 0,
            note: String::new(),
        };
        if !present {
            if absent_kind_has_marker(def.meta_kind) {
                if cursor >= limit || raw[cursor] != ABSENT_MARKER {
                    return None;
                }
                field.absent_marker = true;
                field.start = cursor;
                field.end = cursor + 1;
                cursor += 1;
            }
            fields.push(field);
            continue;
        }
        let start = cursor;
        match def.meta_kind {
            0 | 2 if def.meta_size > 0 => {
                let end = cursor.checked_add(def.meta_size as usize)?;
                if end > limit {
                    return None;
                }
                field.kind = FieldKind::FixedPrefix;
                field.value = FieldValue::Scalar(decode_scalar(&raw[cursor..end], def));
                cursor = end;
            }
            1 if def.meta_size > 0 => {
                let (end, value) = decode_inline_bytes(raw, cursor, def, limit).ok()?;
                field.kind = FieldKind::InlineBytes;
                field.value = value;
                cursor = end;
            }
            3 if def.meta_size > 0 => {
                let (end, value) = decode_tagged_dynamic_array(raw, cursor, def, limit)?;
                field.kind = FieldKind::DynamicArray;
                field.note = "generic".into();
                field.value = value;
                cursor = end;
            }
            4 | 5 => {
                let (end, value) =
                    decode_inline_object_locator(raw, cursor, limit, by_index, def.meta_kind).ok()?;
                if !matches!(&value, FieldValue::Locator { child: Some(_), .. }) {
                    return None;
                }
                field.kind = FieldKind::ObjectLocator;
                field.value = value;
                cursor = end;
            }
            6 | 7 => {
                if cursor >= limit || raw[cursor] != 0 {
                    return None;
                }
                let (end, value, variant) =
                    try_decode_object_list_at(raw, cursor, cursor, limit, by_index).ok()?;
                let FieldValue::ObjectList { count, elements, .. } = &value else {
                    return None;
                };
                if !matches!(variant, "zero1_count_u24" | "zero4_count_u32")
                    || elements.len() != *count as usize
                    || elements.iter().any(is_placeholder_element)
                {
                    return None;
                }
                field.kind = FieldKind::ObjectList;
                field.note = variant.into();
                field.value = value;
                cursor = end;
            }
            _ => return None,
        }
        field.start = start;
        field.end = cursor;
        fields.push(field);
    }
    Some((fields, cursor))
}

/// A present dynamic array as the engine writes it: a 0x00 tag, a u32
/// element count, then `count * meta_size` bytes. Reported under the
/// legacy `generic` variant name, whose `<u8><u32 count>` header is
/// exactly this shape, so `update_dynamic_array_count_in_header` patches
/// it unchanged.
fn decode_tagged_dynamic_array(
    raw: &[u8],
    offset: usize,
    field: &FieldDef,
    limit: usize,
) -> Option<(usize, FieldValue)> {
    if offset + 5 > limit || raw[offset] != 0 {
        return None;
    }
    let count = read_u32(raw, offset + 1);
    if count >= 0x10000 {
        return None;
    }
    let data_start = offset + 5;
    let data_len = (count as usize).checked_mul(field.meta_size as usize)?;
    let data_end = data_start.checked_add(data_len)?;
    if data_end > limit {
        return None;
    }
    Some((
        data_end,
        FieldValue::DynamicArray {
            count,
            bytes: raw[data_start..data_end].to_vec(),
            header_variant: "generic",
            header_bytes: raw[offset..data_start].to_vec(),
            trailer_bytes: Vec::new(),
        },
    ))
}

/// The stand-in `decode_object_list_element` returns for an element whose
/// child payload failed to decode: wrapper bytes only, no mask, no fields.
fn is_placeholder_element(element: &ObjectBlock) -> bool {
    element.mask_bytes.is_empty() && element.fields.is_empty()
}

/// The parts of `region_start..region_end` no decoder claimed. A payload can
/// lie outside the region (a locator pointing into another block); only its
/// part inside counts.
fn compute_undecoded_ranges(
    region_start: usize,
    region_end: usize,
    fields: &[DecodedField],
) -> Vec<(usize, usize)> {
    let mut decoded: Vec<(usize, usize)> = Vec::new();
    collect_decoded_ranges(fields, &mut decoded);
    decoded.sort_by_key(|r| r.0);

    let mut spans = Vec::new();
    let mut cursor = region_start;
    for (s, e) in decoded {
        let s = s.min(region_end);
        if cursor < s {
            spans.push((cursor, s));
        }
        if e > cursor {
            cursor = e;
        }
    }
    if cursor < region_end {
        spans.push((cursor, region_end));
    }
    spans
}

/// Collect every byte range that some decoder claimed — top-level field
/// ranges plus the byte ranges of any nested child / list-element blocks.
/// Used to account for non-inline locator payloads that sit elsewhere in
/// the block and whose bytes wouldn't otherwise be covered by the
/// top-level field walk.
fn collect_decoded_ranges(fields: &[DecodedField], out: &mut Vec<(usize, usize)>) {
    for f in fields {
        if f.start < f.end {
            out.push((f.start, f.end));
        }
        match &f.value {
            FieldValue::Locator { child: Some(c), .. } => {
                out.push((
                    c.data_offset as usize,
                    (c.data_offset + c.data_size) as usize,
                ));
                collect_decoded_ranges(&c.fields, out);
            }
            FieldValue::ObjectList { elements, .. } => {
                for el in elements {
                    out.push((
                        el.data_offset as usize,
                        (el.data_offset + el.data_size) as usize,
                    ));
                    collect_decoded_ranges(&el.fields, out);
                }
            }
            _ => {}
        }
    }
}

// ── Field decoders ─────────────────────────────────────────────────────────

fn decode_inline_bytes(
    raw: &[u8],
    offset: usize,
    field: &FieldDef,
    tail_cursor: usize,
) -> io::Result<(usize, FieldValue)> {
    if offset + 4 > tail_cursor {
        return overrun("inline bytes");
    }
    let count = read_u32(raw, offset);
    let total = 4 + (count as usize).saturating_mul(field.meta_size as usize);
    let end = offset
        .checked_add(total)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "inline bytes size overflow"))?;
    if end > tail_cursor {
        return overrun("inline bytes");
    }
    let bytes = raw[offset + 4..end].to_vec();
    Ok((end, FieldValue::InlineBytes { count, bytes }))
}

fn decode_dynamic_array(
    raw: &[u8],
    offset: usize,
    field: &FieldDef,
    tail_cursor: usize,
) -> io::Result<(usize, FieldValue, &'static str)> {
    if offset + 5 > tail_cursor {
        return overrun("dynamic array");
    }

    // Variant 1: prefix `00 00 XX 01 00`, count u32, data, trailing
    // `01 01 01 01 01`. The 3rd byte (XX) is a flag whose meaning is
    // not known — observed values include 0x06 (most arrays) and
    // 0x01 (e.g. FactionNodeElementSaveData._reviveQuestList). The
    // surrounding constraints (fixed bytes at 0,1,3,4 + count < 0x10000
    // + 5-byte trailing pattern) are strict enough that allowing any
    // byte at position 2 doesn't risk false matches on real data.
    if offset + 14 <= tail_cursor
        && raw[offset] == 0
        && raw[offset + 1] == 0
        && raw[offset + 3] == 1
        && raw[offset + 4] == 0
    {
        let count = read_u32(raw, offset + 5);
        let total = 9 + (count as usize) * (field.meta_size as usize) + 5;
        let end = offset + total;
        if count < 0x10000 && end <= tail_cursor && raw[end - 5..end] == [1u8; 5] {
            let data_offset = offset + 9;
            let data_end = data_offset + (count as usize) * (field.meta_size as usize);
            let bytes = raw[data_offset..data_end].to_vec();
            let header_bytes = raw[offset..data_offset].to_vec();
            let trailer_bytes = raw[data_end..end].to_vec();
            return Ok((
                end,
                FieldValue::DynamicArray {
                    count,
                    bytes,
                    header_variant: "prefix_00xx0100",
                    header_bytes,
                    trailer_bytes,
                },
                "prefix_00xx0100",
            ));
        }

        // No-trailer sub-variant: same `00 00 XX 01 00` header + u32 count +
        // data, but the field ends immediately after the data — no
        // `01 01 01 01 01` sentinel. Observed on a non-empty
        // `FactionNodeElementSaveData._reviveQuestList` when the *next* field
        // (`_factionNodeApplySkillList`, an object_list) begins right after,
        // so its `01 ..` prefix sits where the sentinel would be. Only reached
        // when the with-trailer match above did NOT return, so the common
        // (trailer-present) arrays are unaffected. Without this, the forward
        // walk breaks here and dumps the following object_list — including its
        // relocatable wrapper `payload_offset` — into `trailing_pad` as opaque
        // bytes that the encoder then fails to relocate on a length-changing
        // edit (docs/save-loader-length-change-crash.md). The `1..=0xFFF`
        // count bound + in-range check keep a stray header from over-reading;
        // any mis-parse is caught by the golden round-trip test.
        if field.meta_size > 0 && (1..=0x0FFF).contains(&count) {
            let data_offset = offset + 9;
            let data_end = data_offset + (count as usize) * (field.meta_size as usize);
            if data_end <= tail_cursor {
                let bytes = raw[data_offset..data_end].to_vec();
                let header_bytes = raw[offset..data_offset].to_vec();
                return Ok((
                    data_end,
                    FieldValue::DynamicArray {
                        count,
                        bytes,
                        header_variant: "prefix_00xx0100_notrailer",
                        header_bytes,
                        trailer_bytes: Vec::new(),
                    },
                    "prefix_00xx0100_notrailer",
                ));
            }
        }
    }

    // Variant 2: 1..N leading `0x01` bytes, then `0x00`, then u32 count.
    if raw[offset] == 1 && offset + 7 <= tail_cursor {
        let mut marker_end = offset;
        while marker_end < tail_cursor && raw[marker_end] == 1 {
            marker_end += 1;
        }
        if marker_end > offset
            && marker_end < tail_cursor
            && raw[marker_end] == 0
            && marker_end + 5 <= tail_cursor
        {
            let count = read_u32(raw, marker_end + 1);
            let total = (marker_end - offset + 1) + 4 + (count as usize) * (field.meta_size as usize);
            let mut end = offset + total;
            if count < 0x10000 && end <= tail_cursor {
                if end < tail_cursor && raw[end] == 1 {
                    end += 1;
                }
                let data_offset = marker_end + 5;
                let data_end = data_offset + (count as usize) * (field.meta_size as usize);
                let bytes = raw[data_offset..data_end].to_vec();
                let header_bytes = raw[offset..data_offset].to_vec();
                let trailer_bytes = raw[data_end..end].to_vec();
                return Ok((
                    end,
                    FieldValue::DynamicArray {
                        count,
                        bytes,
                        header_variant: "marker_prefix",
                        header_bytes,
                        trailer_bytes,
                    },
                    "marker_prefix",
                ));
            }
        }
    }

    // Variant 3: compact header `00 00 <u16 count> 00 00`.
    let compact = offset + 6 <= tail_cursor
        && raw[offset] == 0
        && raw[offset + 1] == 0
        && raw[offset + 4] == 0
        && raw[offset + 5] == 0;
    let (count, total, header_variant, data_skip) = if compact {
        let cnt = read_u16(raw, offset + 2) as u32;
        let total = 6 + (cnt as usize) * (field.meta_size as usize);
        (cnt, total, "compact", 6)
    } else {
        // Variant 4: generic `<u8 prefix> <u32 count> <data>`.
        let cnt = read_u32(raw, offset + 1);
        let total = 1 + 4 + (cnt as usize) * (field.meta_size as usize);
        (cnt, total, "generic", 5)
    };
    let end = offset + total;
    if end > tail_cursor {
        return overrun("dynamic array");
    }
    let data_offset = offset + data_skip;
    let bytes = raw[data_offset..end].to_vec();
    let header_bytes = raw[offset..data_offset].to_vec();
    Ok((
        end,
        FieldValue::DynamicArray {
            count,
            bytes,
            header_variant,
            header_bytes,
            trailer_bytes: Vec::new(),
        },
        header_variant,
    ))
}

thread_local! {
    /// Payload offsets of the locator children this thread is decoding,
    /// outermost first. See [`PayloadGuard`].
    static PAYLOAD_STACK: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Deepest locator / list nesting the decoder follows. Game saves nest at
/// most 5 deep (21 fixture and live saves); every level may try two walks, so
/// the bound also keeps a crafted chain from taking exponential time.
const MAX_PAYLOAD_NESTING: usize = 16;

/// Marks a locator child payload as being decoded. Refuses (`None`) a payload
/// that is already being decoded further up (a child whose
/// `child_payload_offset` points back at an ancestor would recurse until the
/// stack overflows) and nesting past [`MAX_PAYLOAD_NESTING`].
struct PayloadGuard;

impl PayloadGuard {
    fn enter(start: usize) -> Option<Self> {
        PAYLOAD_STACK.with(|s| {
            let mut s = s.borrow_mut();
            if s.len() >= MAX_PAYLOAD_NESTING || s.contains(&start) {
                return None;
            }
            s.push(start);
            Some(PayloadGuard)
        })
    }
}

impl Drop for PayloadGuard {
    fn drop(&mut self) {
        PAYLOAD_STACK.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

fn decode_inline_object_locator(
    raw: &[u8],
    cursor: usize,
    tail_cursor: usize,
    by_index: &HashMap<u32, &TypeDef>,
    locator_kind: u16,
) -> io::Result<(usize, FieldValue)> {
    let field_start = cursor;
    // Kind 5 hides the wrapper behind up to 8 prefix bytes; scan for the
    // first plausible mask_byte_count u16 in 1..=16.
    let body_cursor = if locator_kind == 5 {
        let mut found: Option<usize> = None;
        for delta in 0..=8usize {
            let probe = cursor + delta;
            if probe + 2 > tail_cursor {
                continue;
            }
            let mbc = read_u16(raw, probe);
            if (1..=16).contains(&mbc) {
                found = Some(probe);
                break;
            }
        }
        found.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "kind5 locator: no plausible mask_byte_count"))?
    } else {
        cursor
    };

    if body_cursor + 18 > tail_cursor {
        return overrun("object locator");
    }
    let mask_byte_count = read_u16(raw, body_cursor);
    if !(1..=16).contains(&mask_byte_count) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "locator: invalid mask_byte_count",
        ));
    }
    let mbc = mask_byte_count as usize;
    let wrapper_end = body_cursor + 2 + mbc + 2 + 1 + 4 + 4 + 4;
    if wrapper_end > tail_cursor {
        return overrun("object locator");
    }
    // Wrapper layout: u16 mbc | u8[mbc] child_mask | u16 child_type_index
    //                 | u8 child_reserved | u32 sentinel1 | u32 sentinel2
    //                 | u32 child_payload_offset
    // Total: 2 + mbc + 2 + 1 + 4 + 4 + 4 bytes (= wrapper_end - body_cursor).
    let child_type_index = read_u16(raw, body_cursor + 2 + mbc);
    let child_reserved = raw[body_cursor + 2 + mbc + 2];
    let child_sentinel1 = read_u32(raw, body_cursor + 2 + mbc + 3);
    let child_sentinel2 = read_u32(raw, body_cursor + 2 + mbc + 7);
    let child_payload_offset = read_u32(raw, body_cursor + 2 + mbc + 11);

    let child_type_def = by_index.get(&(child_type_index as u32)).copied();
    let child_type_name = child_type_def
        .map(|t| t.name.clone())
        .unwrap_or_else(|| format!("<type_{child_type_index}>"));

    let mut end = wrapper_end;
    let mut child_block: Option<Box<ObjectBlock>> = None;
    let mut inline_child = false;

    if let Some(td) = child_type_def {
        let child_mask_owned = raw[body_cursor + 2..body_cursor + 2 + mbc].to_vec();

        // The wrapper's `child_payload_offset` normally equals
        // `wrapper_end` (the payload is inline), and the encoder always
        // writes it so. We try inline first and fall back to the stated
        // offset only when the inline decode fails.
        let try_payload = |start: usize, tail: usize| {
            if start + 8 > tail {
                return None;
            }
            let _guard = PayloadGuard::enter(start)?;
            decode_inline_object_payload(raw, td, &child_mask_owned, start, tail, by_index)
                .ok()
                .map(|(child_end, reserved, _, fields, pad)| {
                    (start, child_end, reserved, fields, pad)
                })
        };

        let mut decoded = try_payload(wrapper_end, tail_cursor);
        if decoded.is_none() && (child_payload_offset as usize) != wrapper_end {
            decoded = try_payload(child_payload_offset as usize, raw.len());
        }

        if let Some((payload_start, child_end, payload_reserved, fields, pad)) = decoded {
            if payload_start == wrapper_end {
                // Inline: outer forward cursor advances past wrapper + child.
                end = child_end;
                inline_child = true;
            }
            child_block = Some(Box::new(ObjectBlock {
                class_index: child_type_index as u32,
                class_name: td.name.clone(),
                data_offset: payload_start as u32,
                data_size: (child_end - payload_start) as u32,
                mask_byte_count: mbc as u16,
                mask_bytes: child_mask_owned,
                reserved_u32: payload_reserved,
                fields,
                trailing_pad: pad,
                undecoded_ranges: Vec::new(),
                locator_wrapper: Some(ObjectLocatorWrapper {
                    type_index: child_type_index,
                    child_reserved,
                    sentinel1: child_sentinel1,
                    sentinel2: child_sentinel2,
                    payload_offset: child_payload_offset,
                    inline_payload: inline_child,
                }),
            }));
        }
    }

    let wrapper_prefix = raw[field_start..body_cursor].to_vec();
    let value = FieldValue::Locator {
        child_type_index,
        child_type_name,
        child_payload_offset,
        child_reserved,
        child_sentinel1,
        child_sentinel2,
        wrapper_prefix,
        child: child_block,
        inline_child,
    };
    Ok((end, value))
}

/// Decoded inline-object payload: `(end_offset, reserved_u32, size_u32,
/// fields, pad)`. `pad` holds any bytes between the forward-walk's end
/// cursor and the trailing-size location — needed for round-trip
/// encoding.
type InlinePayloadDecode = (usize, u32, u32, Vec<DecodedField>, Vec<u8>);

/// Decode one inline-object payload (used by the locator path when the
/// child sits right after the wrapper). The payload terminates at a
/// trailing `u32 size` equal to `(probe_offset - payload_start)`.
fn decode_inline_object_payload(
    raw: &[u8],
    type_def: &TypeDef,
    mask_bytes: &[u8],
    payload_start: usize,
    tail_cursor: usize,
    by_index: &HashMap<u32, &TypeDef>,
) -> io::Result<InlinePayloadDecode> {
    if payload_start + 8 > tail_cursor {
        return overrun("inline object payload");
    }
    // The engine's own layout first (`walk_fields_with_markers`), accepted
    // when the fields end exactly on the trailing size u32. The legacy walk
    // below is the fallback; it leaves absence markers in `pad` instead.
    if let Some((fields, cursor)) =
        walk_fields_with_markers(raw, type_def, mask_bytes, payload_start + 4, tail_cursor, by_index)
        && cursor + 4 <= tail_cursor
        && read_u32(raw, cursor) as usize == cursor - payload_start
    {
        let reserved_u32 = read_u32(raw, payload_start);
        let size_u32 = (cursor - payload_start) as u32;
        return Ok((cursor + 4, reserved_u32, size_u32, fields, Vec::new()));
    }
    let reserved_u32 = read_u32(raw, payload_start);
    let mut cursor = payload_start + 4;

    let mut fields: Vec<DecodedField> = type_def
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| DecodedField {
            field_index: i as u32,
            name: f.name.clone(),
            type_name: f.type_name.clone(),
            meta_kind: f.meta_kind,
            meta_size: f.meta_size,
            meta_aux: f.meta_aux,
            present: field_present(mask_bytes, i),
            absent_marker: false,
            kind: if field_present(mask_bytes, i) {
                FieldKind::Unknown
            } else {
                FieldKind::Absent
            },
            value: FieldValue::None,
            start: 0,
            end: 0,
            note: String::new(),
        })
        .collect();

    // Field walk is best-effort: if a field's decode fails, we break out
    // of the loop and leave the remaining fields as `Unknown`. The
    // trailing-size probe below then locates the payload's true end from
    // wherever `cursor` got stuck. This is the only way to recover from
    // unfamiliar sub-format variants (e.g. an unknown dynamic_array
    // header in one of FactionNodeElementSaveData's quest lists) without
    // abandoning the rest of the block.
    for (index, field) in type_def.fields.iter().enumerate() {
        if !fields[index].present {
            continue;
        }
        match field.meta_kind {
            0 | 2 if field.meta_size > 0 => {
                let size = field.meta_size as usize;
                if cursor + size > tail_cursor {
                    break;
                }
                fields[index].kind = FieldKind::FixedPrefix;
                fields[index].value =
                    FieldValue::Scalar(decode_scalar(&raw[cursor..cursor + size], field));
                fields[index].start = cursor;
                fields[index].end = cursor + size;
                cursor += size;
            }
            1 if field.meta_size > 0 => {
                match decode_inline_bytes(raw, cursor, field, tail_cursor) {
                    Ok((end, value)) => {
                        fields[index].kind = FieldKind::InlineBytes;
                        fields[index].value = value;
                        fields[index].start = cursor;
                        fields[index].end = end;
                        cursor = end;
                    }
                    Err(_) => break,
                }
            }
            3 if field.meta_size > 0 => {
                match decode_dynamic_array(raw, cursor, field, tail_cursor) {
                    Ok((end, value, hv)) => {
                        fields[index].kind = FieldKind::DynamicArray;
                        fields[index].value = value;
                        fields[index].start = cursor;
                        fields[index].end = end;
                        fields[index].note = hv.into();
                        cursor = end;
                    }
                    Err(_) => break,
                }
            }
            4 | 5 => {
                match decode_inline_object_locator(
                    raw,
                    cursor,
                    tail_cursor,
                    by_index,
                    field.meta_kind,
                ) {
                    Ok((end, value)) => {
                        fields[index].kind = FieldKind::ObjectLocator;
                        fields[index].value = value;
                        fields[index].start = cursor;
                        fields[index].end = end;
                        cursor = end;
                    }
                    Err(_) => break,
                }
            }
            6 | 7 => {
                match decode_object_list(raw, cursor, tail_cursor, by_index) {
                    Ok((end, value, hv)) => {
                        fields[index].kind = FieldKind::ObjectList;
                        fields[index].value = value;
                        fields[index].start = cursor;
                        fields[index].end = end;
                        fields[index].note = hv.into();
                        cursor = end;
                    }
                    Err(_) => break,
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported inline field kind {}", field.meta_kind),
                ));
            }
        }
    }

    // The payload ends at a probe-located `u32 size = probe - payload_start`.
    let mut size_at = None;
    let max_probe = tail_cursor.saturating_sub(4);
    let mut probe = cursor;
    while probe <= max_probe {
        let candidate = read_u32(raw, probe) as usize;
        if candidate == probe - payload_start {
            size_at = Some(probe);
            break;
        }
        probe += 1;
    }
    let size_at = size_at.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "inline object missing trailing size",
        )
    })?;
    let size_u32 = read_u32(raw, size_at);
    // Bytes between the forward-walk end and the trailing-size location
    // are not claimed by any field (the enclosing block still counts them
    // as covered via collect_decoded_ranges, so undecoded_ranges stays
    // empty). The encoder needs them verbatim — return as a pad slice to
    // caller.
    let pad = raw[cursor..size_at].to_vec();
    Ok((size_at + 4, reserved_u32, size_u32, fields, pad))
}

fn decode_object_list(
    raw: &[u8],
    cursor: usize,
    tail_cursor: usize,
    by_index: &HashMap<u32, &TypeDef>,
) -> io::Result<(usize, FieldValue, &'static str)> {
    if cursor + 18 > tail_cursor {
        return overrun("object list");
    }

    // The Python parser tries cursors {0, 1, 2, 3} bytes off and picks the
    // result whose decode reached the furthest. We do the same — header
    // shapes vary across game versions and a couple of bytes of padding
    // sometimes precede the real header.
    //
    // From 1.10, `ContentsMiscSaveData`'s `ReflectObject` lists (e.g.
    // `_alertHistorySaveDataList`) carry 4 leading pad bytes instead of 3,
    // so the real `zero1_count_u24` header sits at body_offset 4. Without
    // offset 4 in the scan the first list mis-reads its count, decodes zero
    // elements, and every downstream field in the block desyncs. The
    // furthest-reach tiebreak keeps older saves right: their correct offset
    // (≤3) still wins, and offset 4 lands on a non-header byte that errors
    // out. `_probe_contents_misc_drift` in `lib.rs` compares the two
    // layouts.
    const MAX_LEADING_PAD: usize = 4;
    let mut best: Option<(usize, FieldValue, &'static str)> = None;
    let mut last_err: Option<io::Error> = None;

    for body_offset in 0..=MAX_LEADING_PAD {
        let body_cursor = cursor + body_offset;
        if body_cursor + 18 > tail_cursor {
            continue;
        }
        match try_decode_object_list_at(raw, cursor, body_cursor, tail_cursor, by_index) {
            Ok(result) => {
                if best.as_ref().is_none_or(|b| result.0 > b.0) {
                    best = Some(result);
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    best.ok_or_else(|| {
        last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "object list decode failed"))
    })
}

fn try_decode_object_list_at(
    raw: &[u8],
    field_cursor: usize,
    body_cursor: usize,
    tail_cursor: usize,
    by_index: &HashMap<u32, &TypeDef>,
) -> io::Result<(usize, FieldValue, &'static str)> {
    // Every header variant below is at least 18 bytes; a list starting in the
    // last bytes of the region must not index past the body.
    let tail_cursor = tail_cursor.min(raw.len());
    if body_cursor + 18 > tail_cursor {
        return overrun("object list header");
    }
    let prefix_u8 = raw[body_cursor];
    let mut marker_end = body_cursor;
    while marker_end < tail_cursor && raw[marker_end] == 1 {
        marker_end += 1;
    }

    let (count, header_size, header_variant): (u32, usize, &'static str);

    if marker_end > body_cursor
        && marker_end + 18 <= tail_cursor
        && raw[marker_end] == 0
        && raw[marker_end + 5..marker_end + 18] == [0u8; 13]
    {
        count = read_u32(raw, marker_end + 1);
        header_size = (marker_end - body_cursor + 1) + 4 + 13;
        header_variant = "marker_run_plus_zeros";
    } else if prefix_u8 == 0
        && raw[body_cursor + 1] == 0
        && raw[body_cursor + 2] == 0
        && raw[body_cursor + 3] == 0
    {
        count = read_u32(raw, body_cursor + 4);
        header_size = 18;
        // With no elements both count positions read 0, so the header does not
        // say which one it uses. The game writes the count right after the tag,
        // and the variant is where an insert into this list puts the new count.
        header_variant = if count == 0 { "zero1_count_u24" } else { "zero4_count_u32" };
    } else if prefix_u8 == 0 {
        count = read_u24(raw, body_cursor + 1);
        header_size = 18;
        header_variant = "zero1_count_u24";
    } else if prefix_u8 == 1
        && body_cursor + 21 <= tail_cursor
        && raw[body_cursor + 1] == 1
        && raw[body_cursor + 2] == 1
        && raw[body_cursor + 3] == 0
    {
        count = read_u32(raw, body_cursor + 4);
        header_size = 21;
        header_variant = "ones_then_count";
    } else if prefix_u8 == 1 {
        if body_cursor + 19 > tail_cursor {
            return overrun("object list 1-prefix");
        }
        count = read_u16be(raw, body_cursor + 1) as u32;
        header_size = 19;
        header_variant = "one_count_u16be";
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported object list prefix 0x{prefix_u8:02X}"),
        ));
    }

    let mut element_cursor = body_cursor + header_size;
    let mut elements: Vec<ObjectBlock> = Vec::new();
    for _ in 0..count {
        match decode_object_list_element(raw, element_cursor, tail_cursor, by_index) {
            Ok((end, block)) => {
                elements.push(block);
                element_cursor = end;
            }
            Err(_) => break,
        }
    }

    let end = if !elements.is_empty() {
        element_cursor
    } else {
        // No elements decoded: end at the header.
        body_cursor + header_size
    };

    // Capture every byte from the field's declared start (`field_cursor`)
    // up to the end of the variant header (`body_cursor + header_size`).
    // When `decode_object_list` tried body_offset > 0, the bytes between
    // `field_cursor` and `body_cursor` are skipped padding that the
    // encoder needs to re-emit; including them here keeps the round-trip
    // byte-perfect.
    let header_bytes = raw[field_cursor..body_cursor + header_size].to_vec();

    let value = FieldValue::ObjectList {
        count,
        header_variant,
        header_bytes,
        elements,
    };
    Ok((end, value, header_variant))
}

fn decode_object_list_element(
    raw: &[u8],
    cursor: usize,
    tail_cursor: usize,
    by_index: &HashMap<u32, &TypeDef>,
) -> io::Result<(usize, ObjectBlock)> {
    let (end, value) = decode_inline_object_locator(raw, cursor, tail_cursor, by_index, 4)?;
    match value {
        FieldValue::Locator {
            child: Some(b),
            child_type_index,
            child_type_name,
            child_reserved,
            child_sentinel1,
            child_sentinel2,
            child_payload_offset,
            wrapper_prefix: _,
            inline_child: inline,
        } => {
            let mut block = *b;
            // Inline: wrapper and child are contiguous. We
            // expand the element block to cover wrapper + child so a
            // single range describes the whole element's bytes.
            //
            // Non-inline: the child sits elsewhere in the body. Keep the
            // block's data range pointing at the payload only; the wrapper
            // bytes are claimed by the outer object_list field's
            // start..end range.
            let _ = child_type_name;
            if inline {
                block.data_offset = cursor as u32;
                block.data_size = (end - cursor) as u32;
            }
            // Make sure the child block carries the wrapper bytes; decode_inline_object_locator
            // already sets this, but defensively re-stamp so list-element call sites
            // produce a consistent shape.
            block.locator_wrapper = Some(ObjectLocatorWrapper {
                type_index: child_type_index,
                child_reserved,
                sentinel1: child_sentinel1,
                sentinel2: child_sentinel2,
                payload_offset: child_payload_offset,
                inline_payload: inline,
            });
            Ok((end, block))
        }
        FieldValue::Locator {
            child: None,
            child_type_index,
            child_type_name,
            child_reserved,
            child_sentinel1,
            child_sentinel2,
            child_payload_offset,
            wrapper_prefix: _,
            inline_child: _,
        } => {
            // The wrapper was structurally valid but the child payload
            // decode failed (e.g. an unfamiliar dynamic_array header
            // variant inside the child). Return a placeholder block
            // covering just the wrapper bytes so the outer list loop
            // can continue with the next element rather than abandoning
            // the rest of the list.
            let block = ObjectBlock {
                class_index: child_type_index as u32,
                class_name: child_type_name,
                data_offset: cursor as u32,
                data_size: (end - cursor) as u32,
                mask_byte_count: 0,
                mask_bytes: Vec::new(),
                reserved_u32: 0,
                fields: Vec::new(),
                trailing_pad: Vec::new(),
                undecoded_ranges: Vec::new(),
                locator_wrapper: Some(ObjectLocatorWrapper {
                    type_index: child_type_index,
                    child_reserved,
                    sentinel1: child_sentinel1,
                    sentinel2: child_sentinel2,
                    payload_offset: child_payload_offset,
                    inline_payload: false,
                }),
            };
            Ok((end, block))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "list element decode produced unexpected value",
        )),
    }
}

// ── Tiny readers ───────────────────────────────────────────────────────────

#[inline]
fn read_u16(raw: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(raw[at..at + 2].try_into().unwrap())
}

#[inline]
fn read_u16be(raw: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(raw[at..at + 2].try_into().unwrap())
}

#[inline]
fn read_u32(raw: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(raw[at..at + 4].try_into().unwrap())
}

#[inline]
fn read_u24(raw: &[u8], at: usize) -> u32 {
    raw[at] as u32 | ((raw[at + 1] as u32) << 8) | ((raw[at + 2] as u32) << 16)
}

#[inline]
fn overrun<T>(what: &'static str) -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        format!("{what} overruns region"),
    ))
}

/// Decode a single list-element worth of bytes into an [`ObjectBlock`].
///
/// Reads from offset 0: wrapper (`u16 mbc | mask | u16 type_idx | u8
/// reserved | u32 sent1 | u32 sent2 | u32 payload_offset`) followed by
/// the inline payload. Returns the element block with
/// `locator_wrapper` populated, suitable for direct insertion into a
/// `FieldValue::ObjectList::elements` vector.
///
/// Used by the c_abi `list_insert_element` entry point to validate
/// caller-supplied template bytes, hence gated to `c_abi` builds.
#[cfg(feature = "c_abi")]
pub(crate) fn decode_one_list_element_bytes(
    bytes: &[u8],
    schema: &Schema,
) -> io::Result<ObjectBlock> {
    let by_index = type_index_map(&schema.types);
    let (_end, block) = decode_object_list_element(bytes, 0, bytes.len(), &by_index)?;
    Ok(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A payload already being decoded, or nesting past the bound, is refused;
    /// leaving a level pops it again.
    #[test]
    fn payload_guard_refuses_cycles_and_deep_nesting() {
        let a = PayloadGuard::enter(100).unwrap();
        assert!(PayloadGuard::enter(100).is_none(), "a child pointing back at its ancestor");
        let mut nested = Vec::new();
        for i in 1..MAX_PAYLOAD_NESTING {
            nested.push(PayloadGuard::enter(100 + i).unwrap());
        }
        assert!(PayloadGuard::enter(9999).is_none(), "one level past the bound");
        drop(nested);
        drop(a);
        assert!(PayloadGuard::enter(100).is_some(), "the stack unwinds");
    }

    // ── Hand-built blocks ──────────────────────────────────────────────────

    use crate::save::{Body, ScalarValue};
    use crate::test_synthetic::{
        FieldSpec, Obj, TypeSpec, Val, body, class_index, obj, schema_bytes, u16v, u32s, u32v,
    };

    /// `_field` is the one under test; the scalars around it show whether the
    /// walk stays aligned on both sides.
    const AROUND: (FieldSpec, FieldSpec) = (("_id", "uint32_t", 0, 4), ("_tail", "uint16_t", 0, 2));
    const ID: u32 = 0xAABB_CCDD;
    const TAIL: u16 = 0x5566;
    const LEAF: TypeSpec = ("LeafSaveData", &[("_key", "uint32_t", 0, 4)]);

    /// Body offset of the first field of the first of `blocks` blocks, whose
    /// type has at most eight fields.
    fn first_field_at(schema: &[TypeSpec], blocks: usize) -> usize {
        schema_bytes(schema).len() + 12 + blocks * 20 + 2 + 1 + 4
    }

    /// A locator wrapper sitting at body offset `at`, then `payload`. The
    /// wrapper states the offset right after itself.
    fn wrapped(at: usize, class: u16, mask: u8, payload: &[u8]) -> Vec<u8> {
        let mut w = wrapper_to(class, mask, at + 18);
        w.extend(payload);
        w
    }

    /// The 18 wrapper bytes alone, stating `payload_offset`.
    fn wrapper_to(class: u16, mask: u8, payload_offset: usize) -> Vec<u8> {
        let mut w = vec![1, 0, mask];
        w.extend(class.to_le_bytes());
        w.push(0);
        w.extend([0xFF; 8]);
        w.extend((payload_offset as u32).to_le_bytes());
        w
    }

    /// `[u32 0][fields][u32 size]`, the size counting everything before it.
    fn payload(fields: &[u8]) -> Vec<u8> {
        let mut p = vec![0; 4];
        p.extend(fields);
        p.extend((p.len() as u32).to_le_bytes());
        p
    }

    fn leaf_payload(key: u32) -> Vec<u8> {
        payload(&key.to_le_bytes())
    }

    /// The blocks of `raw`.
    fn decode(raw: &[u8]) -> Vec<ObjectBlock> {
        Body::parse(raw).unwrap().decode_blocks(raw)
    }

    fn reencode(raw: &[u8]) -> io::Result<Vec<u8>> {
        Body::parse(raw).unwrap().write(raw, &decode(raw))
    }

    fn u32_of(f: &DecodedField) -> u32 {
        match f.value {
            FieldValue::Scalar(ScalarValue::U32(v)) => v,
            ref other => panic!("{} is not a u32: {other:?}", f.name),
        }
    }

    fn u16_of(f: &DecodedField) -> u16 {
        match f.value {
            FieldValue::Scalar(ScalarValue::U16(v)) => v,
            ref other => panic!("{} is not a u16: {other:?}", f.name),
        }
    }

    fn list_of(f: &DecodedField) -> (u32, &'static str, &[u8], &[ObjectBlock]) {
        match &f.value {
            FieldValue::ObjectList { count, header_variant, header_bytes, elements } => {
                (*count, header_variant, header_bytes, elements)
            }
            other => panic!("{} is not a list: {other:?}", f.name),
        }
    }

    fn child_of(f: &DecodedField) -> Option<&ObjectBlock> {
        match &f.value {
            FieldValue::Locator { child, .. } => child.as_deref(),
            other => panic!("{} is not a locator: {other:?}", f.name),
        }
    }

    /// A body whose only block is `_id`, `_field` (these bytes), `_tail`, and
    /// the offset `_field` starts at.
    fn around(kind: u16, size: u16, field: impl Fn(usize) -> Vec<u8>) -> (Vec<u8>, usize) {
        let fields = [AROUND.0, ("_field", "uint32_t", kind, size), AROUND.1];
        let schema: &[TypeSpec] = &[("RootSaveData", &fields), LEAF];
        let at = first_field_at(schema, 1) + 4;
        let root = obj(
            "RootSaveData",
            vec![("_id", u32v(ID)), ("_field", Val::Verbatim(field(at))), ("_tail", u16v(TAIL))],
        );
        (body(schema, &[root]), at)
    }

    /// Every dynamic-array header layout yields the same two elements, keeps
    /// its header and trailer bytes apart from them, and leaves the scalars on
    /// both sides aligned.
    #[test]
    fn dynamic_array_header_variants_decode_and_round_trip() {
        let data: Vec<u8> = [11u32, 22].iter().flat_map(|v| v.to_le_bytes()).collect();
        let cases: [(&str, &[u8], &[u8]); 7] = [
            ("prefix_00xx0100", &[0, 0, 6, 1, 0, 2, 0, 0, 0], &[1; 5]),
            ("prefix_00xx0100", &[0, 0, 1, 1, 0, 2, 0, 0, 0], &[1; 5]),
            ("prefix_00xx0100_notrailer", &[0, 0, 6, 1, 0, 2, 0, 0, 0], &[]),
            ("marker_prefix", &[1, 1, 1, 0, 2, 0, 0, 0], &[1]),
            ("marker_prefix", &[1, 0, 2, 0, 0, 0], &[]),
            ("compact", &[0, 0, 2, 0, 0, 0], &[]),
            ("generic", &[2, 2, 0, 0, 0], &[]),
        ];
        for (variant, header, trailer) in cases {
            let (raw, at) = around(3, 4, |_| [header, &data, trailer].concat());
            let b = &decode(&raw)[0];
            assert_eq!(u32_of(&b.fields[0]), ID, "{variant}");
            assert_eq!(u16_of(&b.fields[2]), TAIL, "{variant}");
            let f = &b.fields[1];
            let FieldValue::DynamicArray { count, bytes, header_variant, header_bytes, trailer_bytes } = &f.value
            else {
                panic!("{variant}: {:?}", f.value)
            };
            assert_eq!((*header_variant, f.note.as_str()), (variant, variant));
            assert_eq!((*count, bytes), (2, &data), "{variant}");
            assert_eq!((header_bytes.as_slice(), trailer_bytes.as_slice()), (header, trailer), "{variant}");
            assert_eq!((f.start, f.end), (at, at + header.len() + data.len() + trailer.len()), "{variant}");
            assert!(b.undecoded_ranges.is_empty() && b.trailing_pad.is_empty(), "{variant}");
            assert_eq!(reencode(&raw).unwrap(), raw, "{variant}");
        }
    }

    /// An all-zero header is an empty list with its count after the tag, the
    /// one place the game writes it.
    #[test]
    fn empty_object_list_has_its_count_after_the_tag() {
        let (raw, _) = around(6, 0, |_| vec![0; 18]);
        let b = &decode(&raw)[0];
        let (count, variant, header, elements) = list_of(&b.fields[1]);
        assert_eq!((count, variant, header, elements.len()), (0, "zero1_count_u24", &[0u8; 18][..], 0));
        assert_eq!((u32_of(&b.fields[0]), u16_of(&b.fields[2])), (ID, TAIL));
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// Every object-list header layout, four bytes of leading pad included,
    /// yields the same two elements, and the header is kept byte for byte.
    #[test]
    fn object_list_header_variants_decode_and_round_trip() {
        let zeros = [0u8; 14];
        let cases: [(&str, Vec<u8>); 6] = [
            ("zero1_count_u24", [&[0, 2, 0, 0], &zeros[..]].concat()),
            ("zero4_count_u32", [&[0, 0, 0, 0, 2, 0, 0, 0], &zeros[..10]].concat()),
            ("marker_run_plus_zeros", [&[1, 1, 0, 2, 0, 0, 0], &zeros[..13]].concat()),
            ("ones_then_count", [&[1, 1, 1, 0, 2, 0, 0, 0], &[7u8; 13][..]].concat()),
            ("one_count_u16be", [&[1, 0, 2], &[7u8; 16][..]].concat()),
            ("zero1_count_u24", [&[9, 9, 9, 9, 0, 2, 0, 0], &zeros[..]].concat()),
        ];
        for (variant, header) in cases {
            for kind in [6, 7] {
                let (raw, at) = around(kind, 0, |at| {
                    let mut b = header.clone();
                    for key in [101, 102] {
                        b.extend(wrapped(at + b.len(), 1, 1, &leaf_payload(key)));
                    }
                    b
                });
                let b = &decode(&raw)[0];
                assert_eq!((u32_of(&b.fields[0]), u16_of(&b.fields[2])), (ID, TAIL), "{variant}");
                let (count, found, header_bytes, elements) = list_of(&b.fields[1]);
                assert_eq!((count, found, b.fields[1].note.as_str()), (2, variant, variant));
                assert_eq!(header_bytes, header, "{variant}");
                let keys: Vec<u32> = elements.iter().map(|e| u32_of(&e.fields[0])).collect();
                assert_eq!(keys, [101, 102], "{variant}");
                // An element's range covers its wrapper (18) and payload (12).
                let first = (at + header.len()) as u32;
                let ranges: Vec<_> = elements.iter().map(|e| (e.data_offset, e.data_size)).collect();
                assert_eq!(ranges, [(first, 30), (first + 30, 30)], "{variant}");
                assert!(b.undecoded_ranges.is_empty() && b.trailing_pad.is_empty(), "{variant}");
                assert_eq!(reencode(&raw).unwrap(), raw, "{variant}");
            }
        }
    }

    /// An array read by the marker rule may hold up to 0xFFFF elements, and one
    /// with the `00 00 xx 01 00` header and no trailer up to 0xFFF.
    #[test]
    fn dynamic_array_counts_are_believed_up_to_their_bounds() {
        let array = |header: &[u8], count: u32| {
            let (raw, _) = around(3, 1, |_| {
                let mut b = [header, &count.to_le_bytes()].concat();
                b.resize(b.len() + count as usize, 0x33);
                b
            });
            let b = decode(&raw).remove(0);
            assert_eq!((u32_of(&b.fields[0]), u16_of(&b.fields[2])), (ID, TAIL), "{count}");
            (raw, b)
        };
        for count in [0x100, 0xFFFF] {
            let (raw, b) = array(&[0], count);
            assert!(matches!(&b.fields[1].value, FieldValue::DynamicArray { count: c, bytes, .. }
                if *c == count && bytes.len() == count as usize));
            assert_eq!(b.fields[2].kind, FieldKind::FixedPrefix, "the marker rule explains {count} elements");
            assert_eq!(reencode(&raw).unwrap(), raw);
        }
        let header = [0, 0, 6, 1, 0];
        let (raw, b) = array(&header, 0xFFF);
        assert_eq!(reencode(&raw).unwrap(), raw);
        assert_eq!(b.fields[1].note, "prefix_00xx0100_notrailer");
        assert!(matches!(&b.fields[1].value, FieldValue::DynamicArray { count: 0xFFF, bytes, .. } if bytes.len() == 0xFFF));
        assert_ne!(array(&header, 0x1000).1.fields[1].note, "prefix_00xx0100_notrailer");
    }

    /// The optional `0x01` after a marker-prefixed array is taken from the
    /// field's own region: not from the scalar behind it, nor past the body.
    #[test]
    fn marker_array_trailer_stays_inside_the_region() {
        let fields = [("_arr", "uint32_t", 3, 4), ("_tail", "uint16_t", 0, 2)];
        let schema: &[TypeSpec] = &[("RootSaveData", &fields)];
        let array = [&[1, 0, 1, 0, 0, 0][..], &8u32.to_le_bytes()].concat();
        for tail in [Some(0x0101u16), None] {
            let mut present = vec![("_arr", Val::Verbatim(array.clone()))];
            present.extend(tail.map(|v| ("_tail", u16v(v))));
            let raw = body(schema, &[obj("RootSaveData", present)]);
            let b = &decode(&raw)[0];
            assert_eq!(b.fields[0].note, "marker_prefix");
            assert!(matches!(&b.fields[0].value, FieldValue::DynamicArray { count: 1, trailer_bytes, .. }
                if trailer_bytes.is_empty()), "{tail:?}");
            if let Some(v) = tail {
                assert_eq!(u16_of(&b.fields[1]), v);
            }
            assert_eq!(reencode(&raw).unwrap(), raw, "{tail:?}");
        }
    }

    /// A marker-run header of an empty list may be the last thing before the
    /// tail.
    #[test]
    fn empty_marker_run_list_may_end_its_region() {
        let header = [&[1, 0][..], &[0; 17]].concat();
        let (raw, _) = around(6, 0, |_| header.clone());
        let b = &decode(&raw)[0];
        let (count, variant, header_bytes, elements) = list_of(&b.fields[1]);
        assert_eq!((count, variant, elements.len()), (0, "marker_run_plus_zeros", 0));
        assert_eq!(header_bytes, header);
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// The wrapper's reserved byte and its two sentinels keep their own places
    /// on a locator child and on a list element, and are written back there.
    #[test]
    fn wrapper_reserved_and_sentinels_are_kept_apart() {
        let stamped = |at: usize| {
            let mut w = wrapped(at, 1, 1, &leaf_payload(5));
            w[5] = 0xA5;
            w[6..10].copy_from_slice(&0x1111_1111u32.to_le_bytes());
            w[10..14].copy_from_slice(&0x2222_2222u32.to_le_bytes());
            w
        };
        let check = |w: &ObjectLocatorWrapper| {
            assert_eq!((w.type_index, w.child_reserved), (1, 0xA5));
            assert_eq!((w.sentinel1, w.sentinel2), (0x1111_1111, 0x2222_2222));
        };
        let (raw, _) = around(4, 8, stamped);
        let b = &decode(&raw)[0];
        let FieldValue::Locator { child_reserved, child_sentinel1, child_sentinel2, .. } = b.fields[1].value else {
            panic!("{:?}", b.fields[1].value)
        };
        assert_eq!((child_reserved, child_sentinel1, child_sentinel2), (0xA5, 0x1111_1111, 0x2222_2222));
        check(child_of(&b.fields[1]).unwrap().locator_wrapper.as_ref().unwrap());
        assert_eq!(reencode(&raw).unwrap(), raw);

        let (raw, _) = around(6, 0, |at| [&[0, 1, 0, 0][..], &[0; 14], &stamped(at + 18)].concat());
        let b = &decode(&raw)[0];
        check(list_of(&b.fields[1]).3[0].locator_wrapper.as_ref().unwrap());
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// A 16-byte presence mask, the widest one, on a block and on its child.
    #[test]
    fn widest_mask_is_read_on_blocks_and_children() {
        let mut fields: Vec<FieldSpec> = vec![("_absent", "uint8_t", 0, 1); 128];
        fields[126] = ("_next", "WideSaveData", 4, 8);
        fields[127] = ("_last", "uint32_t", 0, 4);
        let schema: &[TypeSpec] = &[("WideSaveData", &fields)];
        let kid = obj("WideSaveData", vec![("_last", u32v(6))]);
        let raw = body(schema, &[obj("WideSaveData", vec![("_next", Val::Child(kid)), ("_last", u32v(7))])]);
        let b = &decode(&raw)[0];
        assert_eq!((b.mask_byte_count, u32_of(&b.fields[127])), (16, 7));
        let kid = child_of(&b.fields[126]).unwrap();
        assert_eq!((kid.mask_byte_count, u32_of(&kid.fields[127])), (16, 6));
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// A list whose count is larger than what follows keeps the elements it
    /// could read, and its stated count.
    #[test]
    fn object_list_stops_at_the_first_unreadable_element() {
        let (raw, _) = around(6, 0, |at| {
            let mut b = [&[0, 5, 0, 0][..], &[0; 14]].concat();
            b.extend(wrapped(at + b.len(), 1, 1, &leaf_payload(7)));
            b
        });
        let b = &decode(&raw)[0];
        let (count, _, _, elements) = list_of(&b.fields[1]);
        assert_eq!((count, elements.len()), (5, 1));
        assert_eq!(u32_of(&elements[0].fields[0]), 7);
        assert_eq!(u16_of(&b.fields[2]), TAIL);
        // The marker rule does not explain such a list: the legacy walk read it.
        assert_eq!(b.fields[2].kind, FieldKind::FixedSuffix);
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// A field no decoder can read stops the forward walk: it is `Unknown`,
    /// its bytes are the block's one undecoded range, the scalars on both
    /// sides still read, and the block is refused for re-encoding.
    #[test]
    fn unreadable_field_is_reported_as_an_undecoded_range() {
        let huge_count = |tag: &[u8]| [tag, &[0xFF; 4], &[0; 20]].concat();
        let cases: [(u16, u16, Vec<u8>); 10] = [
            (1, 1, huge_count(&[])),
            (3, 4, huge_count(&[2])),
            // Marker prefix whose array does not fit.
            (3, 4, huge_count(&[1, 1, 0])),
            // Mask byte count past 16.
            (4, 8, vec![0xFF; 20]),
            // No plausible mask byte count within the prefix scan.
            (5, 8, vec![0xFF; 20]),
            // A wrapper cut short by a 16-byte mask.
            (4, 8, [&[16, 0][..], &[0; 18]].concat()),
            (6, 0, vec![0xFF; 30]),
            // A big-endian count header, which is 19 bytes, one byte short.
            (6, 0, [&[1, 0, 2][..], &[7; 15]].concat()),
            // A kind the format does not have, and a scalar of no size.
            (9, 4, vec![0; 20]),
            (0, 0, vec![0; 20]),
        ];
        for (kind, size, bytes) in cases {
            let (raw, at) = around(kind, size, |_| bytes.clone());
            let b = &decode(&raw)[0];
            let what = format!("kind {kind}");
            assert_eq!((u32_of(&b.fields[0]), u16_of(&b.fields[2])), (ID, TAIL), "{what}");
            assert_eq!(b.fields[1].kind, FieldKind::Unknown, "{what}");
            assert!(matches!(b.fields[1].value, FieldValue::None), "{what}");
            assert_eq!(b.undecoded_ranges, [(at, at + bytes.len())], "{what}");
            let err = reencode(&raw).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert!(err.to_string().contains(&format!("{} undecoded bytes", bytes.len())), "{what}: {err}");
        }
    }

    /// Too few bytes for a field's fixed header: the residue is short enough
    /// to be kept as pad, and the field is still `Unknown`.
    #[test]
    fn field_cut_short_is_unknown_and_its_bytes_become_pad() {
        for (kind, size, fill, len) in
            [(1, 1, 1, 3), (3, 4, 1, 4), (4, 8, 1, 16), (5, 8, 0, 6), (6, 0, 1, 16), (6, 0, 0, 15)]
        {
            let (raw, _) = around(kind, size, |_| vec![fill; len]);
            let b = &decode(&raw)[0];
            assert_eq!(b.fields[1].kind, FieldKind::Unknown, "kind {kind}");
            assert_eq!(b.trailing_pad, vec![fill; len], "kind {kind}");
            assert_eq!(u16_of(&b.fields[2]), TAIL);
            let err = reencode(&raw).unwrap_err().to_string();
            assert!(err.contains("field 1 (_field) was not decoded"), "{err}");
        }
    }

    /// Scalars that do not fit the block are left `Unknown`: the tail is read
    /// first, and what is left over is not split between the others.
    #[test]
    fn block_too_small_for_its_scalars_leaves_them_unknown() {
        let schema: &[TypeSpec] =
            &[("RootSaveData", &[("_a", "uint32_t", 0, 4), ("_b", "uint32_t", 0, 4), ("_c", "uint16_t", 2, 2)])];
        let root = |b: Vec<u8>| {
            obj("RootSaveData", vec![("_a", Val::Verbatim(vec![])), ("_b", Val::Verbatim(b)), ("_c", u16v(TAIL))])
        };
        let raw = body(schema, &[root(vec![7, 8, 9])]);
        let b = &decode(&raw)[0];
        assert_eq!(b.fields[0].kind, FieldKind::Unknown);
        assert_eq!(b.fields[1].kind, FieldKind::Unknown);
        assert_eq!((b.fields[2].kind, u16_of(&b.fields[2])), (FieldKind::FixedSuffix, TAIL));
        assert_eq!(b.trailing_pad, [7, 8, 9]);

        // `_b` takes everything the tail left, so nothing remains for `_a`.
        let raw = body(schema, &[root(vec![7, 0, 0, 0])]);
        let b = &decode(&raw)[0];
        assert_eq!((b.fields[0].kind, b.fields[1].kind), (FieldKind::Unknown, FieldKind::FixedSuffix));
        assert_eq!(u32_of(&b.fields[1]), 7);
        assert!(b.trailing_pad.is_empty() && b.undecoded_ranges.is_empty());
    }

    /// A payload in another block claims nothing here and adds no range there.
    #[test]
    fn undecoded_ranges_stay_inside_the_region() {
        let (raw, _) = around(0, 4, |_| 5u32.to_le_bytes().to_vec());
        let claim = |(start, end)| DecodedField { start, end, ..decode(&raw)[0].fields[0].clone() };
        let ranges = |claimed: &[(usize, usize)]| {
            compute_undecoded_ranges(187, 212, &claimed.iter().map(|&c| claim(c)).collect::<Vec<_>>())
        };
        assert_eq!(ranges(&[(187, 212), (223, 240)]), []);
        assert_eq!(ranges(&[(187, 200), (223, 240)]), [(200, 212)]);
        assert_eq!(ranges(&[(100, 190), (195, 230)]), [(190, 195)]);
    }

    /// Up to 16 stray bytes between the forward walk and the tail are the
    /// block's trailing pad and round-trip; 17 are an undecoded range.
    #[test]
    fn stray_bytes_are_pad_up_to_sixteen() {
        for len in [1, 16, 17] {
            let array = [&[2, 1, 0, 0, 0][..], &5u32.to_le_bytes()].concat();
            let (raw, at) = around(3, 4, |_| [&array[..], &vec![0xEE; len]].concat());
            let b = &decode(&raw)[0];
            assert_eq!(b.fields[1].kind, FieldKind::DynamicArray);
            assert_eq!(u16_of(&b.fields[2]), TAIL);
            let stray = (at + array.len(), at + array.len() + len);
            if len <= 16 {
                assert_eq!(b.trailing_pad, vec![0xEE; len]);
                assert!(b.undecoded_ranges.is_empty());
                assert_eq!(reencode(&raw).unwrap(), raw);
            } else {
                assert!(b.trailing_pad.is_empty());
                assert_eq!(b.undecoded_ranges, [stray]);
                assert!(reencode(&raw).is_err());
            }
        }
    }

    /// Without its absence marker an absent array makes the block fall back to
    /// the legacy walk, which records no marker for it.
    #[test]
    fn absent_array_without_its_marker_uses_the_legacy_walk() {
        let schema: &[TypeSpec] =
            &[("RootSaveData", &[("_id", "uint32_t", 0, 4), ("_keys", "uint32_t", 3, 4), ("_tail", "uint16_t", 0, 2)])];
        let marked = body(schema, &[obj("RootSaveData", vec![("_id", u32v(ID)), ("_tail", u16v(TAIL))])]);
        let b = &decode(&marked)[0];
        let marker_at = first_field_at(schema, 1) + 4;
        assert!(b.fields[1].absent_marker);
        assert_eq!((b.fields[1].start, b.fields[1].end), (marker_at, marker_at + 1));
        assert_eq!(b.fields[2].kind, FieldKind::FixedPrefix);

        // Same block with the marker byte cut out of the data and the sizes.
        let mut raw = marked.clone();
        raw.remove(marker_at);
        let toc = schema_bytes(schema).len();
        let end = raw.len() as u32;
        raw[toc + 8..toc + 12].copy_from_slice(&end.to_le_bytes());
        raw[toc + 28..toc + 32].copy_from_slice(&(b.data_size - 1).to_le_bytes());
        let b = &decode(&raw)[0];
        assert!(!b.fields[1].absent_marker && b.fields[1].kind == FieldKind::Absent);
        assert_eq!((u32_of(&b.fields[0]), u16_of(&b.fields[2])), (ID, TAIL));
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// A kind-5 locator's wrapper is found behind its prefix bytes, which are
    /// kept for the encoder.
    #[test]
    fn kind5_locator_prefix_is_found_and_kept() {
        for prefix in [&[][..], &[1], &[0, 0, 0], &[0xFF; 8]] {
            let (raw, at) =
                around(5, 8, |at| [prefix, &wrapped(at + prefix.len(), 1, 1, &leaf_payload(31))].concat());
            let b = &decode(&raw)[0];
            let FieldValue::Locator { wrapper_prefix, child: Some(child), inline_child, .. } = &b.fields[1].value
            else {
                panic!("{prefix:?}: {:?}", b.fields[1].value)
            };
            assert_eq!((wrapper_prefix.as_slice(), *inline_child), (prefix, true));
            assert_eq!((child.class_name.as_str(), u32_of(&child.fields[0])), ("LeafSaveData", 31));
            assert_eq!(child.data_offset as usize, at + prefix.len() + 18, "the payload follows the wrapper");
            assert_eq!(child.data_size, 12);
            assert_eq!(u16_of(&b.fields[2]), TAIL);
            assert_eq!(reencode(&raw).unwrap(), raw);
        }
    }

    /// A child payload stored elsewhere in the body is read through the
    /// wrapper's stated offset, does not move the outer walk, and cannot be
    /// re-encoded.
    #[test]
    fn child_payload_away_from_its_wrapper_is_followed() {
        let schema: &[TypeSpec] =
            &[("RootSaveData", &[("_blob", "uint8_t", 1, 1), ("_child", "LeafSaveData", 4, 8)]), LEAF];
        let blob = leaf_payload(4242);
        let stored_at = first_field_at(schema, 1) + 4;
        let root = obj(
            "RootSaveData",
            vec![
                ("_blob", Val::Inline(blob.len() as u32, blob.clone())),
                ("_child", Val::Verbatim(wrapper_to(1, 1, stored_at))),
            ],
        );
        let raw = body(schema, &[root]);
        let b = &decode(&raw)[0];
        let f = &b.fields[1];
        assert_eq!(f.end - f.start, 18, "the field is the wrapper alone");
        let FieldValue::Locator { inline_child, child_payload_offset, .. } = f.value else { panic!() };
        assert_eq!((inline_child, child_payload_offset as usize), (false, stored_at));
        let child = child_of(f).unwrap();
        assert_eq!((child.data_offset as usize, child.data_size as usize), (stored_at, blob.len()));
        assert_eq!(u32_of(&child.fields[0]), 4242);
        assert!(b.undecoded_ranges.is_empty());
        let err = reencode(&raw).unwrap_err().to_string();
        assert!(err.contains("field 1 (_child) has a locator child away from its wrapper"), "{err}");
    }

    /// A list element whose payload sits elsewhere is read through its offset;
    /// its range is the payload, while the list field covers the wrapper. It
    /// cannot be re-encoded.
    #[test]
    fn list_element_payload_away_from_its_wrapper_is_followed() {
        let schema: &[TypeSpec] =
            &[("RootSaveData", &[("_blob", "uint8_t", 1, 1), ("_list", "LeafSaveData", 6, 0)]), LEAF];
        let blob = leaf_payload(4242);
        let stored_at = first_field_at(schema, 1) + 4;
        let list = [&[0, 1, 0, 0][..], &[0; 14], &wrapper_to(1, 1, stored_at)].concat();
        let raw = body(
            schema,
            &[obj(
                "RootSaveData",
                vec![("_blob", Val::Inline(blob.len() as u32, blob.clone())), ("_list", Val::Verbatim(list))],
            )],
        );
        let b = &decode(&raw)[0];
        let (count, _, _, elements) = list_of(&b.fields[1]);
        assert_eq!((count, elements.len()), (1, 1));
        assert_eq!(u32_of(&elements[0].fields[0]), 4242);
        assert_eq!((elements[0].data_offset as usize, elements[0].data_size as usize), (stored_at, blob.len()));
        assert_eq!(b.fields[1].end - b.fields[1].start, 18 + 18);
        assert_eq!(elements[0].locator_wrapper.as_ref().unwrap().payload_offset as usize, stored_at);
        let err = reencode(&raw).unwrap_err().to_string();
        assert!(err.contains("_list[0] has its payload away from its wrapper"), "{err}");
    }

    /// Inline bytes in front of a field that needs the legacy walk are read by
    /// that walk too, and end where their count says.
    #[test]
    fn legacy_walk_reads_inline_bytes() {
        let schema: &[TypeSpec] =
            &[("RootSaveData", &[("_text", "char16_t", 1, 2), ("_arr", "uint32_t", 3, 4), ("_tail", "uint16_t", 0, 2)])];
        let array = [&[1, 0, 1, 0, 0, 0][..], &8u32.to_le_bytes()].concat();
        let raw = body(
            schema,
            &[obj(
                "RootSaveData",
                vec![("_text", Val::Inline(2, vec![1, 2, 3, 4])), ("_arr", Val::Verbatim(array)), ("_tail", u16v(TAIL))],
            )],
        );
        let b = &decode(&raw)[0];
        assert!(matches!(&b.fields[0].value, FieldValue::InlineBytes { count: 2, bytes } if bytes == &[1, 2, 3, 4]));
        assert_eq!((b.fields[0].kind, b.fields[0].end - b.fields[0].start), (FieldKind::InlineBytes, 4 + 4));
        assert_eq!(b.fields[1].note, "marker_prefix");
        assert_eq!(u16_of(&b.fields[2]), TAIL);
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// A wrapper naming a class the schema lacks has no child; as a list
    /// element it is a placeholder, and the elements after it still decode.
    /// Neither can be re-encoded.
    #[test]
    fn unknown_child_class_keeps_the_wrapper_only() {
        let (raw, at) = around(4, 8, |at| wrapper_to(99, 1, at + 18));
        let b = &decode(&raw)[0];
        let FieldValue::Locator { child_type_index, child_type_name, child: None, inline_child, .. } =
            &b.fields[1].value
        else {
            panic!("{:?}", b.fields[1].value)
        };
        assert_eq!((*child_type_index, child_type_name.as_str(), *inline_child), (99, "<type_99>", false));
        assert_eq!((b.fields[1].start, b.fields[1].end), (at, at + 18));
        assert_eq!(u16_of(&b.fields[2]), TAIL);
        let err = reencode(&raw).unwrap_err().to_string();
        assert!(err.contains("'_field': locator with no child"), "{err}");

        let (raw, at) = around(6, 0, |at| {
            let mut b = [&[0, 2, 0, 0][..], &[0; 14]].concat();
            b.extend(wrapper_to(99, 1, at + b.len() + 18));
            b.extend(wrapped(at + b.len(), 1, 1, &leaf_payload(8)));
            b
        });
        let b = &decode(&raw)[0];
        let (count, _, _, elements) = list_of(&b.fields[1]);
        assert_eq!((count, elements.len()), (2, 2));
        assert_eq!((elements[0].class_index, elements[0].class_name.as_str()), (99, "<type_99>"));
        assert_eq!((elements[0].data_offset as usize, elements[0].data_size), (at + 18, 18));
        assert!(elements[0].fields.is_empty() && elements[0].mask_bytes.is_empty());
        assert_eq!(elements[0].locator_wrapper.as_ref().unwrap().payload_offset as usize, at + 36);
        assert_eq!(u32_of(&elements[1].fields[0]), 8);
        // The marker rule explains no placeholder, so the legacy walk read it.
        assert_eq!(b.fields[2].kind, FieldKind::FixedSuffix);
        let err = reencode(&raw).unwrap_err().to_string();
        assert!(err.contains("_field[0] is a placeholder"), "{err}");
    }

    /// A child object the marker rule does not explain (here an array with
    /// another header) is read field by field, every kind included, and the
    /// bytes left before its trailing size are kept as its pad.
    #[test]
    fn child_payload_legacy_walk_reads_every_kind_and_keeps_the_pad() {
        let kid: &[FieldSpec] = &[
            ("_a", "uint32_t", 0, 4),
            ("_absent", "uint32_t", 0, 4),
            ("_text", "char", 1, 1),
            ("_keys", "uint32_t", 3, 4),
            ("_leaf", "LeafSaveData", 4, 8),
            ("_leaf5", "LeafSaveData", 5, 8),
            ("_list", "LeafSaveData", 6, 0),
        ];
        let schema: &[TypeSpec] = &[("RootSaveData", &[("_kid", "KidSaveData", 4, 8)]), ("KidSaveData", kid), LEAF];
        let at = first_field_at(schema, 1);
        let mut fields = 77u32.to_le_bytes().to_vec();
        fields.extend([2, 0, 0, 0, b'h', b'i']);
        fields.extend([0, 0, 6, 1, 0, 1, 0, 0, 0, 55, 0, 0, 0, 1, 1, 1, 1, 1]);
        // Fields start after the kid's wrapper (18) and reserved u32 (4).
        fields.extend(wrapped(at + 22 + fields.len(), 2, 1, &leaf_payload(1)));
        fields.push(1);
        fields.extend(wrapped(at + 22 + fields.len(), 2, 1, &leaf_payload(2)));
        fields.extend([0, 1, 0, 0]);
        fields.extend([0; 14]);
        fields.extend(wrapped(at + 22 + fields.len(), 2, 1, &leaf_payload(3)));
        fields.extend([0xEE; 3]);
        let mut kid_payload = payload(&fields);
        kid_payload[..4].copy_from_slice(&0x0102_0304u32.to_le_bytes());
        let root = obj("RootSaveData", vec![("_kid", Val::Verbatim(wrapped(at, 1, 0b111_1101, &kid_payload)))]);
        let raw = body(schema, &[root]);

        let b = &decode(&raw)[0];
        let kid = child_of(&b.fields[0]).unwrap();
        assert_eq!((kid.reserved_u32, kid.data_size as usize), (0x0102_0304, kid_payload.len()));
        assert_eq!(kid.trailing_pad, [0xEE; 3]);
        assert_eq!(u32_of(&kid.fields[0]), 77);
        assert_eq!(kid.fields[1].kind, FieldKind::Absent);
        assert!(matches!(&kid.fields[2].value, FieldValue::InlineBytes { count: 2, bytes } if bytes == b"hi"));
        assert!(matches!(&kid.fields[3].value,
            FieldValue::DynamicArray { count: 1, bytes, .. } if bytes == &55u32.to_le_bytes()));
        assert_eq!(u32_of(&child_of(&kid.fields[4]).unwrap().fields[0]), 1);
        assert_eq!(u32_of(&child_of(&kid.fields[5]).unwrap().fields[0]), 2);
        assert_eq!(u32_of(&list_of(&kid.fields[6]).3[0].fields[0]), 3);
        assert_eq!(reencode(&raw).unwrap(), raw);
    }

    /// A field a child object cannot decode ends its walk; the trailing size
    /// still locates the end, so the fields after the child stay aligned.
    #[test]
    fn unreadable_field_in_a_child_does_not_desync_the_parent() {
        let cases: [(u16, u16, Vec<u8>); 6] = [
            // A scalar wider than the rest of the block.
            (0, 64, vec![]),
            (1, 1, vec![0xFF; 4]),
            (3, 4, vec![2, 0xFF, 0xFF, 0xFF, 0xFF]),
            (4, 8, vec![0xFF; 20]),
            (5, 8, vec![0xFF; 20]),
            (6, 0, vec![0xFF; 24]),
        ];
        for (kind, size, bytes) in cases {
            let kid = [("_bad", "uint32_t", kind, size)];
            let root = [("_kid", "KidSaveData", 4, 8), AROUND.1];
            let schema: &[TypeSpec] = &[("RootSaveData", &root), ("KidSaveData", &kid)];
            let at = first_field_at(schema, 1);
            let raw = body(
                schema,
                &[obj(
                    "RootSaveData",
                    vec![("_kid", Val::Verbatim(wrapped(at, 1, 1, &payload(&bytes)))), ("_tail", u16v(TAIL))],
                )],
            );
            let b = &decode(&raw)[0];
            assert_eq!(u16_of(&b.fields[1]), TAIL, "kind {kind}");
            let kid = child_of(&b.fields[0]).unwrap_or_else(|| panic!("kind {kind}: no child"));
            assert_eq!(kid.fields[0].kind, FieldKind::Unknown, "kind {kind}");
            assert_eq!(kid.trailing_pad, bytes, "kind {kind}");
            let err = reencode(&raw).unwrap_err().to_string();
            assert!(err.contains("_kid.field 0 (_bad) was not decoded"), "kind {kind}: {err}");
        }
    }

    /// A child payload with a field kind the format does not have, or without
    /// its trailing size, does not decode: the locator has no child. That holds
    /// too when the last field ends the block and its value looks like a size.
    #[test]
    fn child_payload_that_cannot_be_delimited_is_dropped() {
        for (kind, size, value, stated_size) in [(9, 4, u32::MAX, 8u32), (0, 4, u32::MAX, 0xDEAD), (0, 8, 4, 0)] {
            let kid = [("_x", "uint64_t", kind, size)];
            let root = [("_kid", "KidSaveData", 4, 8)];
            let schema: &[TypeSpec] = &[("RootSaveData", &root), ("KidSaveData", &kid)];
            let at = first_field_at(schema, 1);
            let mut p = vec![0; 4];
            p.extend(value.to_le_bytes());
            p.extend(stated_size.to_le_bytes());
            let raw = body(schema, &[obj("RootSaveData", vec![("_kid", Val::Verbatim(wrapped(at, 1, 1, &p)))])]);
            let b = &decode(&raw)[0];
            assert!(child_of(&b.fields[0]).is_none(), "kind {kind}, {size} bytes");
            assert_eq!(b.fields[0].end - b.fields[0].start, 18);
            assert_eq!(b.trailing_pad, p, "the payload bytes are what is left over");
        }
    }

    /// A payload offset pointing back at an enclosing payload ends the descent
    /// instead of recursing forever.
    #[test]
    fn locator_cycle_ends_the_descent() {
        let schema: &[TypeSpec] = &[("NodeSaveData", &[("_next", "NodeSaveData", 4, 8)])];
        let at = first_field_at(schema, 1);
        // The outer payload's own `_next` names the outer payload again.
        let inner = wrapper_to(0, 1, at + 18);
        let raw = body(
            schema,
            &[obj("NodeSaveData", vec![("_next", Val::Verbatim(wrapped(at, 0, 1, &payload(&inner))))])],
        );
        let b = &decode(&raw)[0];
        let outer = child_of(&b.fields[0]).unwrap();
        assert_eq!(outer.data_offset as usize, at + 18);
        let FieldValue::Locator { child, child_payload_offset, .. } = &outer.fields[0].value else { panic!() };
        assert_eq!(*child_payload_offset, outer.data_offset);
        assert!(child.is_none());
    }

    /// `depth` objects nested through `_next`, the innermost with none.
    fn chain(depth: usize) -> Obj {
        (0..depth).fold(obj("NodeSaveData", vec![]), |next, _| obj("NodeSaveData", vec![("_next", Val::Child(next))]))
    }

    /// Nesting is followed down to the bound and no further.
    #[test]
    fn nesting_is_followed_to_the_bound() {
        let schema: &[TypeSpec] = &[("NodeSaveData", &[("_next", "NodeSaveData", 4, 8)])];
        let depth_of = |raw: &[u8]| {
            let blocks = decode(raw);
            let mut b = &blocks[0];
            let mut depth = 0;
            while let FieldValue::Locator { child: Some(c), .. } = &b.fields[0].value {
                b = c;
                depth += 1;
            }
            depth
        };
        let raw = body(schema, &[chain(MAX_PAYLOAD_NESTING)]);
        assert_eq!(depth_of(&raw), MAX_PAYLOAD_NESTING);
        assert_eq!(reencode(&raw).unwrap(), raw);
        assert_eq!(depth_of(&body(schema, &[chain(MAX_PAYLOAD_NESTING + 1)])), MAX_PAYLOAD_NESTING);
    }

    /// TOC entries that name an unknown class, an empty range or a range too
    /// small for a block header are skipped; the others keep their order.
    #[test]
    fn toc_entries_without_a_readable_block_are_skipped() {
        let schema: &[TypeSpec] = &[LEAF];
        let blocks: Vec<Obj> = (0..5).map(|k| obj("LeafSaveData", vec![("_key", u32v(k))])).collect();
        let mut raw = body(schema, &blocks);
        let entry = |i: usize| schema_bytes(schema).len() + 12 + i * 20;
        raw[entry(0)..entry(0) + 4].copy_from_slice(&50u32.to_le_bytes());
        raw[entry(1) + 16..entry(1) + 20].copy_from_slice(&0u32.to_le_bytes());
        raw[entry(2) + 16..entry(2) + 20].copy_from_slice(&6u32.to_le_bytes());
        raw[entry(3) + 12..entry(3) + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        let decoded = decode(&raw);
        assert_eq!(decoded.len(), 1);
        assert_eq!(u32_of(&decoded[0].fields[0]), 4);
    }

    /// A mask byte count outside 1..=16 is not believed; the schema's field
    /// count sizes the mask instead. The stated count is written back.
    #[test]
    fn implausible_mask_byte_count_falls_back_to_the_schema() {
        let schema: &[TypeSpec] = &[LEAF];
        for stated in [0u16, 17] {
            let mut raw = body(schema, &[obj("LeafSaveData", vec![("_key", u32v(9))])]);
            let at = first_field_at(schema, 1) - 7;
            raw[at..at + 2].copy_from_slice(&stated.to_le_bytes());
            let b = &decode(&raw)[0];
            assert_eq!((b.mask_byte_count, b.mask_bytes.as_slice()), (stated, &[1][..]));
            assert_eq!(u32_of(&b.fields[0]), 9);
            assert_eq!(reencode(&raw).unwrap(), raw);
        }
    }

    /// One element's bytes decode on their own, wrapper included; bytes that
    /// stop inside the wrapper are an error.
    #[cfg(feature = "c_abi")]
    #[test]
    fn single_element_bytes_decode_from_offset_zero() {
        let schema: &[TypeSpec] = &[("ItemSaveData", &[("_key", "uint32_t", 0, 4), ("_keys", "uint32_t", 3, 4)])];
        let parsed = Body::parse(&body(schema, &[obj("ItemSaveData", vec![("_keys", u32s(&[]))])])).unwrap();
        let mut fields = 12u32.to_le_bytes().to_vec();
        fields.push(1);
        let bytes = wrapped(0, class_index(schema, "ItemSaveData") as u16, 1, &payload(&fields));
        let block = decode_one_list_element_bytes(&bytes, &parsed.schema).unwrap();
        assert_eq!((block.class_name.as_str(), u32_of(&block.fields[0])), ("ItemSaveData", 12));
        assert!(block.fields[1].absent_marker);
        assert_eq!((block.data_offset, block.data_size as usize), (0, bytes.len()));
        let wrapper = block.locator_wrapper.unwrap();
        assert_eq!((wrapper.type_index, wrapper.sentinel1, wrapper.payload_offset), (0, u32::MAX, 18));

        let err = decode_one_list_element_bytes(&bytes[..17], &parsed.schema).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }
}
