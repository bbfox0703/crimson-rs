//! Save body encoder — the structural inverse of [`super::decoder`].
//!
//! Reached from the C ABI's length-changing edits and deferred batches
//! through [`super::Body::write`].
//!
//! Takes a decoded `ObjectBlock` tree and re-emits the byte sequence the
//! decoder would have parsed. With the decoder's full set of preservation
//! fields (locator wrapper sentinels, dynamic-array header/trailer bytes,
//! object-list header bytes, inline-payload reserved_u32), the encoder
//! achieves byte-perfect round-trip identity against unmodified saves:
//!
//! ```text
//! Body::parse(raw) -> blocks  -> Body::write(blocks) == raw
//! ```
//!
//! This holds as long as every wrapper's stored `payload_offset` equals its
//! wrapper end, since the encoder recomputes that value (it is what the game
//! writes in every save the byte-identity tests read).
//!
//! ## Field-walk ordering
//!
//! The decoder uses a bidirectional walk: a reverse pass peels trailing
//! fixed-size scalars off the tail, then a forward pass decodes the rest.
//! The encoder mirrors that ordering exactly:
//!
//! 1. Write block header (mask_byte_count u16 + mask + reserved_u32).
//! 2. For each field in index order, emit it **unless** its decoded kind
//!    is [`FieldKind::FixedSuffix`] (those go at the tail).
//! 3. Write `trailing_pad` bytes verbatim.
//! 4. For each [`FieldKind::FixedSuffix`] field in index order, emit it.
//!
//! ## Round-trip caveats
//!
//! - Blocks with `undecoded_ranges` are NOT round-trippable — those bytes
//!   were never captured by the decoder. Game-written saves decode with
//!   zero undecoded bytes (enforced by `test_save_body_decode_all_blocks`),
//!   so this matters only after format drift.
//! - Non-inline locators and list elements (where the child payload sits
//!   outside the wrapper's immediate `[wrapper_end..)` range) are NOT re-emitted;
//!   [`check_fully_decoded`] refuses them. No game-written save has one.

use std::io;

use super::Body;
use super::object::{
    ABSENT_MARKER, DecodedField, FieldKind, FieldValue, ObjectBlock, ObjectLocatorWrapper,
    ScalarValue,
};

/// Refuse a block the decoder did not fully explain. The encoder rebuilds a
/// block from its decoded fields alone, so bytes the decoder could not place
/// would silently disappear from the re-emitted body. Checked recursively:
/// - `undecoded_ranges` (bytes no decoder placed),
/// - `Unknown` fields (nothing to re-emit),
/// - placeholder list elements (wrapper only: their child payload failed to
///   decode, and re-emitting them would write an empty child),
/// - non-inline locator children (the encoder re-emits a child only right
///   after its wrapper; the decoder counts a payload found elsewhere as
///   decoded, so it never shows up in `undecoded_ranges`), and list elements
///   stored that way.
///
/// Game-written saves decode with none of these, so this stops a re-encode
/// only after format drift.
fn check_fully_decoded(block: &ObjectBlock) -> Result<(), String> {
    if let Some((s, e)) = block.undecoded_ranges.first() {
        let total: usize = block.undecoded_ranges.iter().map(|(s, e)| e - s).sum();
        return Err(format!("{total} undecoded bytes (first at {s}..{e})"));
    }
    for f in &block.fields {
        if f.kind == FieldKind::Unknown {
            return Err(format!("field {} ({}) was not decoded", f.field_index, f.name));
        }
        match &f.value {
            FieldValue::Locator { child: Some(c), inline_child, .. } => {
                if !inline_child {
                    return Err(format!(
                        "field {} ({}) has a locator child away from its wrapper",
                        f.field_index, f.name
                    ));
                }
                check_fully_decoded(c).map_err(|why| format!("{}.{why}", f.name))?;
            }
            FieldValue::ObjectList { elements, .. } => {
                for (j, el) in elements.iter().enumerate() {
                    if el.mask_bytes.is_empty() && el.fields.is_empty() {
                        return Err(format!("{}[{j}] is a placeholder (its payload did not decode)", f.name));
                    }
                    if el.locator_wrapper.as_ref().is_some_and(|w| !w.inline_payload) {
                        return Err(format!("{}[{j}] has its payload away from its wrapper", f.name));
                    }
                    check_fully_decoded(el).map_err(|why| format!("{}[{j}].{why}", f.name))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Does `block` (or a block nested in it) carry pad bytes that could hide an
/// offset? Pad is written back verbatim and relocated only by the block's own
/// shift, so an offset inside it goes stale when bytes move within the block.
/// A wrapper prefix of one `0x01` byte, which every game-written locator
/// with a prefix has, cannot hold an offset and does not count.
fn carries_pad(block: &ObjectBlock) -> bool {
    !block.trailing_pad.is_empty()
        || block.fields.iter().any(|f| match &f.value {
            FieldValue::Locator { wrapper_prefix, child, .. } => {
                !matches!(wrapper_prefix.as_slice(), [] | [1]) || child.as_deref().is_some_and(carries_pad)
            }
            FieldValue::ObjectList { elements, .. } => elements.iter().any(carries_pad),
            _ => false,
        })
}

/// The encoder lays the data section out as the TOC's blocks back to back,
/// from the end of the TOC to `stream_size`. A save whose blocks overlap,
/// leave gaps or stop short of `stream_size` would lose those bytes on
/// re-encode; every game-written save measured is contiguous.
fn check_contiguous_layout(body: &Body) -> Result<(), String> {
    let entries = &body.toc.entries;
    let mut next = body.schema.schema_end + 12 + entries.len() * 20;
    for e in entries {
        if e.data_offset as usize != next {
            return Err(format!(
                "TOC entry {} starts at {} where the previous block ended at {next}",
                e.index, e.data_offset
            ));
        }
        next += e.data_size as usize;
    }
    if next != body.toc.stream_size as usize {
        return Err(format!("blocks end at {next}, stream_size says {}", body.toc.stream_size));
    }
    Ok(())
}

/// [`check_fully_decoded`] over a whole decoded tree, for callers that need
/// to know a re-decode explained every byte (the C ABI's post-commit check).
#[cfg_attr(not(feature = "c_abi"), allow(dead_code))]
pub(crate) fn blocks_fully_decoded(blocks: &[ObjectBlock]) -> Result<(), String> {
    for (i, block) in blocks.iter().enumerate() {
        check_fully_decoded(block).map_err(|why| format!("block {i} ({}): {why}", block.class_name))?;
    }
    Ok(())
}

/// Encode a single top-level TOC block back to bytes, treating
/// `block_data_offset` as the absolute body offset where this block
/// will sit. The encoder uses this to recompute each locator
/// wrapper's `payload_offset` u32 (an absolute body offset that
/// points at the wrapper's inline payload) instead of trusting the
/// stored value, which goes stale the moment a block moves.
///
/// For unmodified blocks (where `block_data_offset` matches
/// `block.data_offset` — the location the decoder originally read
/// them from), the output is byte-identical to the original save.
/// For mutated saves where blocks have shifted, the recomputed
/// `payload_offset` values point at the new wrapper-end locations.
pub fn encode_top_level_block(block: &ObjectBlock, block_data_offset: u32) -> io::Result<Vec<u8>> {
    encode_block_logged(block, block_data_offset).map(|(out, _)| out)
}

fn encode_block_logged(block: &ObjectBlock, block_data_offset: u32) -> io::Result<(Vec<u8>, EncodeLog)> {
    let mut out = Vec::with_capacity(block.data_size as usize);
    let mut log = EncodeLog::default();
    write_block_header(&mut out, block);
    write_block_fields(&mut out, block, block_data_offset, &mut log)?;
    relocate_trailing_pad_offsets(&mut out, block.data_offset, block_data_offset, &log.pads);
    Ok((out, log))
}

/// Where things landed in one encoded block.
#[derive(Default)]
struct EncodeLog {
    /// Byte ranges emitted verbatim (`trailing_pad` and wrapper prefixes) —
    /// the only regions that can carry an undecoded, stale wrapper
    /// `payload_offset`, so the relocation pass is confined to them (see
    /// [`relocate_trailing_pad_offsets`]).
    pads: Vec<(usize, usize)>,
    /// Where each field starts, nested ones included.
    field_starts: Vec<usize>,
}

/// Does `block` lay out exactly as `original` does: every field and pad at the
/// same place, and the same pad bytes? Only then does an offset hidden in the
/// pad still say what it said.
fn same_layout(block: &ObjectBlock, original: &ObjectBlock) -> io::Result<bool> {
    let (a, log_a) = encode_block_logged(block, original.data_offset)?;
    let (b, log_b) = encode_block_logged(original, original.data_offset)?;
    Ok(a.len() == b.len()
        && log_a.field_starts == log_b.field_starts
        && log_a.pads == log_b.pads
        && log_a.pads.iter().all(|&(s, e)| a[s..e] == b[s..e]))
}

/// Relocate self-referential wrapper `payload_offset`s that the field walk
/// could not decode and therefore left verbatim inside a `trailing_pad`
/// region (e.g. an `object_list` hidden behind a `_reviveQuestList`
/// dynamic-array header variant the decoder doesn't recognize — see
/// `docs/save-loader-length-change-crash.md`).
///
/// An inline list-element wrapper's `payload_offset` always equals its own
/// absolute body position + 4. When the containing block moves from `old_off`
/// to `new_off`, a verbatim-copied offset still points at the OLD wrapper end
/// (`old_off + p + 4`); the game's loader then chases a dangling pointer and
/// crashes. We rewrite any u32 that matches that stale self-reference to the
/// new position (`new_off + p + 4`).
///
/// **Scope: `pad_ranges` only.** The scan is confined to the byte ranges that
/// the field walk emitted verbatim as `trailing_pad` — never decoded field
/// content. Decoded wrapper offsets are already recomputed for the new
/// position by `encode_locator_field` / `encode_list_element_wrapper`, so they
/// don't need this pass; scanning over them only risks a false positive. A
/// fully-decoded scalar / count / hash u32 can coincidentally equal
/// `old_off + p + 4` (e.g. a `StoreItemSaveData` field whose constant value
/// `0x000C0000` lands exactly 4 bytes past its own absolute position after a
/// block shift); rewriting it to `new_off + p + 4` would silently corrupt
/// content, desync the decoder, and grow the block on re-encode. Restricting
/// the pass to `trailing_pad` — the only region that can legitimately hold an
/// undecoded, stale offset — eliminates that whole class of false positive.
///
/// A no-op when the block didn't move (`old_off == new_off`), so unmodified
/// round-trips stay byte-identical.
fn relocate_trailing_pad_offsets(
    out: &mut [u8],
    old_off: u32,
    new_off: u32,
    pad_ranges: &[(usize, usize)],
) {
    if old_off == new_off {
        return;
    }
    for &(start, end) in pad_ranges {
        let end = end.min(out.len());
        if end < start + 4 {
            continue;
        }
        for p in start..=end - 4 {
            let v = u32::from_le_bytes(out[p..p + 4].try_into().unwrap());
            if v == old_off.wrapping_add(p as u32).wrapping_add(4) {
                let nv = new_off.wrapping_add(p as u32).wrapping_add(4);
                out[p..p + 4].copy_from_slice(&nv.to_le_bytes());
            }
        }
    }
}

/// Encode every block in `blocks` plus the surrounding body structure
/// (prefix + schema bytes copied verbatim from `raw`, recomputed TOC header
/// + entries, then the data section).
///
/// `raw` must be the original body `body` was parsed from. The encoder does
/// not re-emit the schema (its layout is preserved verbatim across edits),
/// and compares a block that carries pad with the one `raw` holds.
///
/// The TOC header's `stream_size` and every entry's `data_offset` are
/// recomputed from the encoded block sizes. `class_index`, `sentinel1`,
/// `sentinel2` are taken from the original [`Body::toc`].
pub fn encode_body(
    body: &Body,
    raw: &[u8],
    blocks: &[ObjectBlock],
) -> io::Result<Vec<u8>> {
    let prefix_schema_bytes = raw.get(..body.schema.schema_end).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("raw len {} < schema_end {}", raw.len(), body.schema.schema_end),
        )
    })?;
    if blocks.len() != body.toc.entries.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "blocks len {} != toc entry count {}",
                blocks.len(),
                body.toc.entries.len(),
            ),
        ));
    }
    for (i, block) in blocks.iter().enumerate() {
        check_fully_decoded(block).map_err(|why| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("block {i} ({}): {why}; refusing to re-encode it", block.class_name),
            )
        })?;
    }
    check_contiguous_layout(body).map_err(|why| {
        io::Error::new(io::ErrorKind::InvalidData, format!("{why}; refusing to re-encode the body"))
    })?;

    // Encode each block first so we know its size. To compute the
    // absolute body offset to pass each `encode_top_level_block` call,
    // we need to know the block's data_offset upfront — but data_offset
    // depends on the cumulative size of preceding blocks, which we
    // don't know yet. Two-pass approach: encode every block once with
    // its OLD `data_offset`, accumulate sizes, then if the new offset
    // differs, re-encode that block with the corrected absolute offset.
    //
    // Most edits are append/insert-at-front, so a few blocks move and
    // need re-encoding; the rest match their old data_offset. For an
    // unmodified body, the second pass is a no-op.

    let toc_header_size = 3 * 4;
    let toc_entry_size = 5 * 4;
    let toc_total = toc_header_size + blocks.len() * toc_entry_size;
    let data_start = body.schema.schema_end + toc_total;

    // First pass: encode using the block's OLD data_offset as the body
    // position. For unmodified blocks this is correct; for moved blocks
    // we'll patch in pass 2.
    let mut block_bytes: Vec<Vec<u8>> = Vec::with_capacity(blocks.len());
    let mut originals: Option<Vec<ObjectBlock>> = None;
    for (i, block) in blocks.iter().enumerate() {
        let bytes = encode_top_level_block(block, block.data_offset)?;
        // A block that only moves keeps its pad in place relative to itself,
        // and the relocation pass fixes the shift. Bytes that moved within the
        // block are what the pass cannot follow, and the length alone does not
        // show them: two edits can cancel out. Game-written saves carry no
        // such pad, so this only refuses a block after drift.
        if carries_pad(block) {
            let originals = originals.get_or_insert_with(|| body.decode_blocks(raw));
            let unmoved = match originals.get(i) {
                Some(original) if originals.len() == blocks.len() => same_layout(block, original)?,
                _ => false,
            };
            if !unmoved {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "block {i} ({}) moved bytes inside it and carries pad bytes that may hold an offset; refusing to re-encode it",
                        block.class_name
                    ),
                ));
            }
        }
        block_bytes.push(bytes);
    }

    // Recompute data_offset for each block, accumulating from data_start.
    let mut offsets: Vec<u32> = Vec::with_capacity(blocks.len());
    let mut cursor = data_start;
    for bytes in &block_bytes {
        offsets.push(cursor as u32);
        cursor += bytes.len();
    }
    let stream_size = cursor as u32;

    // Second pass: re-encode any block whose NEW data_offset differs
    // from its OLD data_offset. The re-encoded bytes have the same
    // length (encoder is deterministic w.r.t. structural shape) but
    // carry the corrected absolute `payload_offset` values inside
    // locator wrappers.
    for (i, block) in blocks.iter().enumerate() {
        if offsets[i] != block.data_offset {
            let re_encoded = encode_top_level_block(block, offsets[i])?;
            debug_assert_eq!(
                re_encoded.len(),
                block_bytes[i].len(),
                "block {} re-encode size drift: {} -> {}",
                i,
                block_bytes[i].len(),
                re_encoded.len()
            );
            block_bytes[i] = re_encoded;
        }
    }

    let mut out = Vec::with_capacity(cursor);
    out.extend_from_slice(prefix_schema_bytes);

    // TOC header.
    write_u32(&mut out, body.toc.prefix_zero);
    write_u32(&mut out, blocks.len() as u32);
    write_u32(&mut out, stream_size);

    // TOC entries.
    for (i, original_entry) in body.toc.entries.iter().enumerate() {
        write_u32(&mut out, original_entry.class_index);
        write_u32(&mut out, original_entry.sentinel1);
        write_u32(&mut out, original_entry.sentinel2);
        write_u32(&mut out, offsets[i]);
        write_u32(&mut out, block_bytes[i].len() as u32);
    }

    // Data section.
    for bytes in &block_bytes {
        out.extend_from_slice(bytes);
    }

    Ok(out)
}

// ── Block header / field-walk dispatch ─────────────────────────────────────

fn write_block_header(out: &mut Vec<u8>, block: &ObjectBlock) {
    write_u16(out, block.mask_byte_count);
    out.extend_from_slice(&block.mask_bytes);
    write_u32(out, block.reserved_u32);
}

fn write_block_fields(
    out: &mut Vec<u8>,
    block: &ObjectBlock,
    block_data_offset: u32,
    log: &mut EncodeLog,
) -> io::Result<()> {
    // Fields go out in schema order. The legacy decoder's reverse-peeled
    // tail (`FixedSuffix`) is always the trailing run of present fields,
    // with `trailing_pad` in front of it, so writing the pad just before
    // the first FixedSuffix field (or at the end when there is none)
    // reproduces the legacy forward / pad / tail layout byte for byte. It
    // also keeps absence markers, which sit between fields in schema
    // order, in place when a tail scalar is toggled present on a block the
    // marker-aware walk decoded (those have no pad and no FixedSuffix
    // fields until such a toggle classifies one).
    let mut pad_written = false;
    for field in &block.fields {
        if field.kind == FieldKind::FixedSuffix && !pad_written {
            write_trailing_pad(out, block, log);
            pad_written = true;
        }
        encode_field(out, field, block_data_offset, log)?;
    }
    if !pad_written {
        write_trailing_pad(out, block, log);
    }
    Ok(())
}

/// Trailing pad sits between the forward fields and the reverse-peeled
/// tail. Record its range so the relocation pass can scan it (it may carry
/// an undecoded wrapper offset) without touching decoded field content.
fn write_trailing_pad(out: &mut Vec<u8>, block: &ObjectBlock, log: &mut EncodeLog) {
    let pad_start = out.len();
    out.extend_from_slice(&block.trailing_pad);
    if !block.trailing_pad.is_empty() {
        log.pads.push((pad_start, out.len()));
    }
}

fn encode_field(
    out: &mut Vec<u8>,
    field: &DecodedField,
    block_data_offset: u32,
    log: &mut EncodeLog,
) -> io::Result<()> {
    log.field_starts.push(out.len());
    match field.kind {
        // An absent array / list writes its one-byte absence marker (see
        // `DecodedField::absent_marker`); every other absent field, and a
        // field the decoder could not place, writes nothing.
        FieldKind::Absent if field.absent_marker => {
            out.push(ABSENT_MARKER);
            Ok(())
        }
        FieldKind::Absent | FieldKind::Unknown => Ok(()),
        FieldKind::FixedPrefix | FieldKind::FixedSuffix => match &field.value {
            FieldValue::Scalar(v) => {
                encode_scalar(out, v, field.meta_size as usize);
                Ok(())
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "field '{}' kind={:?} but value is not a Scalar",
                    field.name, field.kind
                ),
            )),
        },
        FieldKind::InlineBytes => match &field.value {
            FieldValue::InlineBytes { count, bytes } => {
                write_u32(out, *count);
                out.extend_from_slice(bytes);
                Ok(())
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("field '{}' kind=InlineBytes but value mismatch", field.name),
            )),
        },
        FieldKind::DynamicArray => match &field.value {
            FieldValue::DynamicArray {
                bytes,
                header_bytes,
                trailer_bytes,
                ..
            } => {
                out.extend_from_slice(header_bytes);
                out.extend_from_slice(bytes);
                out.extend_from_slice(trailer_bytes);
                Ok(())
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "field '{}' kind=DynamicArray but value mismatch",
                    field.name
                ),
            )),
        },
        FieldKind::ObjectLocator => encode_locator_field(out, field, block_data_offset, log),
        FieldKind::ObjectList => match &field.value {
            FieldValue::ObjectList {
                header_bytes,
                elements,
                ..
            } => {
                out.extend_from_slice(header_bytes);
                for element in elements {
                    encode_list_element(out, element, block_data_offset, log)?;
                }
                Ok(())
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("field '{}' kind=ObjectList but value mismatch", field.name),
            )),
        },
    }
}

fn encode_locator_field(
    out: &mut Vec<u8>,
    field: &DecodedField,
    block_data_offset: u32,
    log: &mut EncodeLog,
) -> io::Result<()> {
    let FieldValue::Locator {
        child_type_index,
        child_reserved,
        child_sentinel1,
        child_sentinel2,
        wrapper_prefix,
        child,
        inline_child,
        ..
    } = &field.value
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "field '{}' kind=ObjectLocator but value mismatch",
                field.name
            ),
        ));
    };
    // Kind 5 locators may have 0..=8 prefix bytes ahead of the wrapper.
    // These are emitted verbatim (the decoder never interpreted them), so
    // like `trailing_pad` they may hide a stale self-referential offset —
    // record the range for the relocation pass.
    let prefix_start = out.len();
    out.extend_from_slice(wrapper_prefix);
    if !wrapper_prefix.is_empty() {
        log.pads.push((prefix_start, out.len()));
    }
    // We need the child mask + mbc to emit the wrapper. The decoder always
    // populates them on the child block (when child is Some). For empty
    // locators (child = None), we have no mask bytes to emit — that would
    // produce truncated output. Surface this loudly: a real save that hits
    // it would need a separate "wrapper-only mask" field on
    // FieldValue::Locator; no game-written save has one.
    let child_block = child.as_deref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "field '{}': locator with no child — encoder can't reconstruct wrapper mask",
                field.name
            ),
        )
    })?;
    let mbc = child_block.mask_byte_count;
    write_u16(out, mbc);
    if child_block.mask_bytes.len() != mbc as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "field '{}': child mask_bytes len {} != mbc {}",
                field.name,
                child_block.mask_bytes.len(),
                mbc
            ),
        ));
    }
    out.extend_from_slice(&child_block.mask_bytes);
    write_u16(out, *child_type_index);
    out.push(*child_reserved);
    write_u32(out, *child_sentinel1);
    write_u32(out, *child_sentinel2);
    // payload_offset is the ABSOLUTE body offset where this wrapper's
    // inline payload starts (= wrapper_end). Recompute from the
    // current encode position instead of trusting the stored
    // `child_payload_offset` value, which is correct only when the
    // containing block hasn't moved. After a clone-insert or list
    // shift, the stored value is stale and the game's load-time
    // pointer chase crashes on the dangling offset.
    let wrapper_end_body_offset = block_data_offset + (out.len() as u32) + 4;
    write_u32(out, wrapper_end_body_offset);

    // Inline child payload? The decoder records it (payload_start ==
    // wrapper_end); a non-inline child's payload lives elsewhere in the
    // body and is not re-emitted here. The recorded flag decides, not the
    // field's decoded byte range, which a field built from scratch (the
    // element-template builder) doesn't have.
    if *inline_child {
        encode_inline_payload(out, child_block, block_data_offset, log)?;
    }
    Ok(())
}

fn encode_list_element(
    out: &mut Vec<u8>,
    element: &ObjectBlock,
    block_data_offset: u32,
    log: &mut EncodeLog,
) -> io::Result<()> {
    let wrapper = element.locator_wrapper.as_ref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "list element class={} missing locator_wrapper",
                element.class_name
            ),
        )
    })?;
    encode_list_element_wrapper(out, element, wrapper, block_data_offset);
    encode_inline_payload(out, element, block_data_offset, log)
}

fn encode_list_element_wrapper(
    out: &mut Vec<u8>,
    element: &ObjectBlock,
    wrapper: &ObjectLocatorWrapper,
    block_data_offset: u32,
) {
    write_u16(out, element.mask_byte_count);
    out.extend_from_slice(&element.mask_bytes);
    write_u16(out, wrapper.type_index);
    out.push(wrapper.child_reserved);
    write_u32(out, wrapper.sentinel1);
    write_u32(out, wrapper.sentinel2);
    // Same payload_offset recomputation as encode_locator_field: write
    // the ABSOLUTE body offset of the wrapper's end (= start of the
    // inline payload that follows). Stored wrapper.payload_offset is
    // ignored — stale after any list shift.
    let wrapper_end_body_offset = block_data_offset + (out.len() as u32) + 4;
    write_u32(out, wrapper_end_body_offset);
}

/// Inline object payload: `u32 reserved | fields | pad | u32 trailing_size`.
///
/// The trailing size is `(size_at - payload_start)` where `size_at` is the
/// byte offset of the size u32 itself, measured from the start of the
/// payload (the `reserved` u32). `pad` is the bytes the decoder couldn't
/// claim under any field — captured on the child block as `trailing_pad`
/// so the encoder can splat them back here (no field ownership for them,
/// but they need to round-trip).
fn encode_inline_payload(
    out: &mut Vec<u8>,
    child: &ObjectBlock,
    block_data_offset: u32,
    log: &mut EncodeLog,
) -> io::Result<()> {
    let payload_start = out.len();
    write_u32(out, child.reserved_u32);
    write_inline_payload_fields(out, child, block_data_offset, log)?;
    // The inline-payload pad is the un-capped region that carries the
    // `_reviveQuestList` hidden object_list's wrapper offset — record it so
    // the relocation pass can fix that offset (and only it) on a block move.
    let pad_start = out.len();
    out.extend_from_slice(&child.trailing_pad);
    if !child.trailing_pad.is_empty() {
        log.pads.push((pad_start, out.len()));
    }
    let trailing_size = (out.len() - payload_start) as u32;
    write_u32(out, trailing_size);
    Ok(())
}

fn write_inline_payload_fields(
    out: &mut Vec<u8>,
    child: &ObjectBlock,
    block_data_offset: u32,
    log: &mut EncodeLog,
) -> io::Result<()> {
    // Inline payload field walk is FORWARD-ONLY (no reverse pass) — see
    // decoder::decode_inline_object_payload. So no FixedSuffix handling,
    // no trailing_pad split; just walk fields in order.
    for field in &child.fields {
        encode_field(out, field, block_data_offset, log)?;
    }
    Ok(())
}

// ── Scalar encoders ────────────────────────────────────────────────────────

pub(crate) fn encode_scalar(out: &mut Vec<u8>, value: &ScalarValue, meta_size: usize) {
    match value {
        ScalarValue::Bool(b) => out.push(*b),
        ScalarValue::U8(x) => out.push(*x),
        ScalarValue::U16(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::U32(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::U64(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::I8(x) => out.push(*x as u8),
        ScalarValue::I16(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::I32(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::I64(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::F32(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::F64(x) => out.extend_from_slice(&x.to_le_bytes()),
        ScalarValue::F32x3(xs) => {
            for x in xs {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        ScalarValue::F32x4(xs) => {
            for x in xs {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        ScalarValue::U32x4(xs) => {
            for x in xs {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        ScalarValue::Bytes(b) => {
            // Raw-bytes fallback: emit verbatim. The decoder takes this
            // path for non-power-of-2 sizes / unrecognized type names;
            // the bytes are the original on-disk bytes.
            debug_assert_eq!(
                b.len(),
                meta_size,
                "ScalarValue::Bytes len {} != meta_size {}",
                b.len(),
                meta_size
            );
            out.extend_from_slice(b);
        }
    }
}

// ── Tiny writers ───────────────────────────────────────────────────────────

#[inline]
fn write_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn write_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[cfg(test)]
mod pad_tests {
    use crate::save::{Body, Save};

    /// Every fixture save re-encodes, unedited, to its exact bytes. The
    /// fixtures stay put while live saves change with play, so this holds on
    /// any machine that has the private repo, game installed or not.
    #[test]
    fn fixture_saves_reencode_byte_identical() {
        let mut checked = 0;
        for rel in [
            "1.09/save.save",
            "1.10/save.save",
            "1.10/broken_save_after_length_change/base_sample/save.save",
            "1.10/broken_save_after_length_change/add_2_sugar_in_game/save.save",
        ] {
            let Some(data) = crate::test_fixtures::save(rel) else {
                continue;
            };
            let save = Save::parse(&data).unwrap();
            let body = Body::parse(&save.body).unwrap();
            let blocks = body.decode_blocks(&save.body);
            let out = body.write(&save.body, &blocks).unwrap_or_else(|e| panic!("{rel}: {e}"));
            assert!(out == save.body, "{rel}: no-op re-encode changed the body");
            checked += 1;
        }
        eprintln!("{checked} fixture saves re-encoded byte for byte");
    }

    /// The length-change crash fixture was written by an editor that did not
    /// relocate two self-referential payload offsets after growing a list.
    /// Re-encoding it rewrites exactly those two, each 241 bytes further on,
    /// and leaves every other byte alone.
    #[test]
    fn crash_fixture_reencode_fixes_its_two_stale_offsets() {
        let rel = "1.10/broken_save_after_length_change/use_editor_add_sugar/save.save";
        let Some(data) = crate::test_fixtures::save(rel) else {
            return;
        };
        let save = Save::parse(&data).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let out = body.write(&save.body, &body.decode_blocks(&save.body)).unwrap();
        assert_eq!(out.len(), save.body.len());
        let differ: Vec<usize> = (0..out.len()).filter(|&i| out[i] != save.body[i]).collect();
        // Two offsets, each changed in its low two bytes.
        assert_eq!(differ.len(), 4, "{differ:?}");
        for at in [differ[0], differ[2]] {
            let read = |b: &[u8]| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
            assert_eq!(read(&out) - read(&save.body), 241, "offset at {at}");
        }
    }

    /// A block that changed length while carrying pad is refused.
    #[test]
    fn length_change_with_pad_is_refused() {
        let Some(data) = crate::test_fixtures::save("1.10/save.save") else {
            return;
        };
        let save = Save::parse(&data).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let mut blocks = body.decode_blocks(&save.body);
        assert!(body.write(&save.body, &blocks).is_ok(), "unedited body encodes");

        // Four bytes of pad change the block's length, as an edit would.
        blocks[0].trailing_pad = vec![0; 4];
        let err = body.write(&save.body, &blocks).unwrap_err();
        assert!(err.to_string().contains("carries pad"), "{err}");

        // Back to no pad, the body encodes again.
        blocks[0].trailing_pad.clear();
        assert!(body.write(&save.body, &blocks).is_ok());
    }
}

#[cfg(test)]
mod synthetic_tests {
    use super::*;
    use crate::test_synthetic::{
        Obj, TypeSpec, Val, body, field_index, obj, schema_bytes, u8v, u16v, u32s, u32v, u64v,
    };

    const SCHEMA: &[TypeSpec] = &[
        (
            "RootSaveData",
            &[
                ("_id", "uint32_t", 0, 4),
                ("_text", "char", 1, 1),
                ("_keys", "uint32_t", 3, 4),
                ("_child", "ItemSaveData", 5, 8),
                ("_items", "ItemSaveData", 6, 0),
                ("_absent", "uint32_t", 3, 4),
                ("_tail", "uint16_t", 0, 2),
            ],
        ),
        ("ItemSaveData", &[("_itemKey", "uint32_t", 0, 4), ("_keys", "uint32_t", 3, 4)]),
    ];

    fn item(key: u32) -> Obj {
        obj("ItemSaveData", vec![("_itemKey", u32v(key))])
    }

    fn root(keys: &[u32], items: &[u32]) -> Obj {
        obj(
            "RootSaveData",
            vec![
                ("_id", u32v(1)),
                ("_text", Val::Inline(3, b"abc".to_vec())),
                ("_keys", u32s(keys)),
                ("_child", Val::Child(item(5))),
                ("_items", Val::List(items.iter().map(|&k| item(k)).collect())),
                ("_tail", u16v(0x77)),
            ],
        )
    }

    fn decoded(raw: &[u8]) -> (Body, Vec<ObjectBlock>) {
        let parsed = Body::parse(raw).unwrap();
        let blocks = parsed.decode_blocks(raw);
        (parsed, blocks)
    }

    fn at(name: &str) -> usize {
        field_index(SCHEMA, "RootSaveData", name)
    }

    /// Growing one block rewrites everything that depends on position: the
    /// block sizes, the later blocks' offsets, `stream_size`, and every
    /// wrapper's absolute payload offset. The result is what the format says
    /// a save holding the edited values looks like.
    #[test]
    fn growing_a_block_relocates_everything_after_it() {
        let raw = body(SCHEMA, &[root(&[1, 2], &[10, 11]), root(&[3], &[12]), item(99)]);
        let (parsed, mut blocks) = decoded(&raw);

        let FieldValue::DynamicArray { count, bytes, header_bytes, .. } = &mut blocks[0].fields[at("_keys")].value
        else {
            panic!("_keys is not an array")
        };
        *count = 3;
        header_bytes[1] = 3;
        bytes.extend(7u32.to_le_bytes());
        let expected = body(SCHEMA, &[root(&[1, 2, 7], &[10, 11]), root(&[3], &[12]), item(99)]);
        assert_eq!(expected.len(), raw.len() + 4);
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), expected);

        // Dropping an element shrinks the block the same way.
        let (_, mut blocks) = decoded(&raw);
        let FieldValue::ObjectList { count, header_bytes, elements, .. } = &mut blocks[0].fields[at("_items")].value
        else {
            panic!("_items is not a list")
        };
        *count = 1;
        header_bytes[1] = 1;
        elements.remove(0);
        let expected = body(SCHEMA, &[root(&[1, 2], &[11]), root(&[3], &[12]), item(99)]);
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), expected);
    }

    /// The TOC fields the encoder does not own come back unchanged.
    #[test]
    fn toc_sentinels_are_preserved() {
        let mut raw = body(SCHEMA, &[item(1), item(2)]);
        let toc = schema_bytes(SCHEMA).len();
        for (offset, value) in [(0, 0xA1u32), (12 + 4, 0xB2), (12 + 8, 0xC3), (32 + 4, 0xD4), (32 + 8, 0xE5)] {
            raw[toc + offset..toc + offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let (parsed, blocks) = decoded(&raw);
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), raw);
    }

    /// Every scalar type decodes to its own variant and is written back as the
    /// same little-endian bytes.
    #[test]
    fn every_scalar_type_round_trips() {
        let schema: &[TypeSpec] = &[(
            "RootSaveData",
            &[
                ("_bool", "bool", 0, 1),
                ("_u8", "uint8_t", 0, 1),
                ("_u16", "uint16_t", 0, 2),
                ("_u32", "ItemKey", 0, 4),
                ("_u64", "uint64_t", 2, 8),
                ("_i8", "int8_t", 0, 1),
                ("_i16", "int16_t", 0, 2),
                ("_i32", "int32_t", 0, 4),
                ("_i64", "int64_t", 0, 8),
                ("_f32", "float", 0, 4),
                ("_f64", "float", 0, 8),
                ("_v3", "float3", 0, 12),
                ("_v4", "quaternion", 0, 16),
                ("_uuid", "uint4", 0, 16),
                ("_odd", "Transform", 0, 5),
            ],
        )];
        let floats = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let bytes: Vec<(&str, Vec<u8>)> = vec![
            ("_bool", vec![0xFF]),
            ("_u8", vec![0x80]),
            ("_u16", vec![0x01, 0x80]),
            ("_u32", vec![1, 0, 0, 0x80]),
            ("_u64", vec![1, 0, 0, 0, 0, 0, 0, 0x80]),
            ("_i8", vec![0xFE]),
            ("_i16", vec![0xFE, 0xFF]),
            ("_i32", vec![0xFE, 0xFF, 0xFF, 0xFF]),
            ("_i64", vec![0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
            ("_f32", 1.5f32.to_le_bytes().to_vec()),
            ("_f64", (-2.5f64).to_le_bytes().to_vec()),
            ("_v3", floats(&[1.0, -2.0, 3.0])),
            ("_v4", floats(&[0.0, 1.0, 0.5, -1.0])),
            ("_uuid", (1..=16).collect()),
            ("_odd", vec![9, 8, 7, 6, 5]),
        ];
        let raw =
            body(schema, &[obj("RootSaveData", bytes.iter().map(|(n, b)| (*n, Val::Raw(b.clone()))).collect())]);
        let (parsed, blocks) = decoded(&raw);
        let scalars: Vec<&ScalarValue> = blocks[0]
            .fields
            .iter()
            .map(|f| match &f.value {
                FieldValue::Scalar(v) => v,
                other => panic!("{}: {other:?}", f.name),
            })
            .collect();
        assert!(matches!(
            scalars[..],
            [
                ScalarValue::Bool(0xFF),
                ScalarValue::U8(0x80),
                ScalarValue::U16(0x8001),
                ScalarValue::U32(0x8000_0001),
                ScalarValue::U64(0x8000_0000_0000_0001),
                ScalarValue::I8(-2),
                ScalarValue::I16(-2),
                ScalarValue::I32(-2),
                ScalarValue::I64(-2),
                ScalarValue::F32(1.5),
                ScalarValue::F64(-2.5),
                ScalarValue::F32x3([1.0, -2.0, 3.0]),
                ScalarValue::F32x4([0.0, 1.0, 0.5, -1.0]),
                ScalarValue::U32x4([0x0403_0201, 0x0807_0605, 0x0C0B_0A09, 0x100F_0E0D]),
                ScalarValue::Bytes(_),
            ]
        ), "{scalars:?}");
        for (v, (name, expected)) in scalars.iter().zip(&bytes) {
            let mut out = Vec::new();
            encode_scalar(&mut out, v, expected.len());
            assert_eq!(&out, expected, "{name}");
        }
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), raw);
    }

    /// A body with one scalar block in front of a block whose array is followed
    /// by `pad`, and the pad's offset within the second block.
    const PADDED: &[TypeSpec] = &[
        ("HeadSaveData", &[("_keys", "uint32_t", 3, 4)]),
        ("PadSaveData", &[("_scalar", "uint32_t", 0, 4), ("_arr", "uint32_t", 3, 4), ("_tail", "uint32_t", 0, 4)]),
    ];

    fn padded(scalar: u32, pad: &[u8]) -> Vec<u8> {
        let arr = [&[2, 1, 0, 0, 0][..], &5u32.to_le_bytes(), pad].concat();
        body(
            PADDED,
            &[
                obj("HeadSaveData", vec![("_keys", u32s(&[1]))]),
                obj(
                    "PadSaveData",
                    vec![("_scalar", u32v(scalar)), ("_arr", Val::Verbatim(arr)), ("_tail", u32v(3))],
                ),
            ],
        )
    }

    /// When a block moves, a u32 in its pad that points right past itself is a
    /// wrapper offset the decoder did not see, and moves along. A scalar that
    /// happens to hold such a value is content, and stays.
    #[test]
    fn moving_a_block_relocates_self_references_in_its_pad_only() {
        let offset = decoded(&padded(0, &[0; 7])).1[1].data_offset;
        // Within the block: mask (2 + 1), reserved (4), then `_scalar`.
        let scalar = offset + 7 + 4;
        // `_scalar` (4), `_arr` (9), then two pad bytes ahead of the u32.
        let hidden_at = offset + 7 + 4 + 9 + 2;
        let pad = |shift: u32| [&[0xEE; 2][..], &(hidden_at + shift + 4).to_le_bytes(), &[0xEE]].concat();
        let raw = padded(scalar, &pad(0));
        let (parsed, mut blocks) = decoded(&raw);
        assert_eq!(blocks[1].trailing_pad, pad(0));
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), raw, "nothing moves, nothing changes");

        // Eight more bytes in the first block.
        let FieldValue::DynamicArray { count, bytes, header_bytes, .. } = &mut blocks[0].fields[0].value else {
            panic!("_keys is not an array")
        };
        *count = 3;
        header_bytes[1] = 3;
        bytes.extend([0; 8]);
        let out = parsed.write(&raw, &blocks).unwrap();
        let (_, moved) = decoded(&out);
        assert_eq!(moved[1].data_offset, offset + 8);
        assert_eq!(moved[1].trailing_pad, pad(8));
        assert!(matches!(moved[1].fields[0].value, FieldValue::Scalar(ScalarValue::U32(v)) if v == scalar));
    }

    /// The bytes ahead of a kind-5 wrapper and the pad inside a child payload
    /// are pad too: a self-reference that fills either one moves with the block.
    #[test]
    fn moving_a_block_relocates_self_references_in_nested_pad() {
        // Short names keep every offset below 256: the prefix scan would take
        // a larger one for a mask byte count.
        let schema: &[TypeSpec] = &[
            ("A", &[("k", "u", 3, 4)]),
            ("B", &[("c", "L", 5, 8)]),
            ("L", &[("v", "u", 3, 4)]),
        ];
        // `[u32 0][array of one][self-reference][u32 size]`, behind a wrapper
        // (18) that itself sits behind a self-reference (4).
        let build = |head: &[u32], shift: u32| {
            let toc_end = schema_bytes(schema).len() + 12 + 2 * 20;
            // Mask (2 + 1) and reserved (4) of each block, then the array.
            let field = (toc_end + 7 + 5 + 4 + 7) as u32 + shift;
            let wrapper_end = field + 4 + 18;
            let hidden = wrapper_end + 4 + 9;
            let mut b = (field + 4).to_le_bytes().to_vec();
            b.extend([1, 0, 1, 2, 0, 0]);
            b.extend([0xFF; 8]);
            b.extend(wrapper_end.to_le_bytes());
            b.extend([0, 0, 0, 0, 2, 1, 0, 0, 0, 5, 5, 5, 5]);
            b.extend((hidden + 4).to_le_bytes());
            b.extend(17u32.to_le_bytes());
            body(schema, &[obj("A", vec![("k", u32s(head))]), obj("B", vec![("c", Val::Verbatim(b))])])
        };
        let raw = build(&[1], 0);
        let (parsed, mut blocks) = decoded(&raw);
        let FieldValue::Locator { wrapper_prefix, child: Some(child), .. } = &blocks[1].fields[0].value else {
            panic!("{:?}", blocks[1].fields[0].value)
        };
        assert_eq!((wrapper_prefix.len(), child.trailing_pad.len()), (4, 4));

        let FieldValue::DynamicArray { count, bytes, header_bytes, .. } = &mut blocks[0].fields[0].value else {
            panic!("k is not an array")
        };
        *count = 3;
        header_bytes[1] = 3;
        bytes.extend([2, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), build(&[1, 2, 3], 8));
    }

    /// A block whose own length changed while it carries pad is refused: an
    /// offset hidden in the pad cannot be followed. The same edit without pad
    /// goes through, and so does an unedited block with pad.
    #[test]
    fn length_change_next_to_pad_is_refused() {
        let grow = |block: &mut ObjectBlock| {
            let FieldValue::DynamicArray { count, bytes, header_bytes, .. } = &mut block.fields[1].value else {
                panic!("_arr is not an array")
            };
            *count = 2;
            header_bytes[1] = 2;
            bytes.extend(6u32.to_le_bytes());
        };
        let raw = padded(0, &[0xEE; 3]);
        let (parsed, mut blocks) = decoded(&raw);
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), raw);
        grow(&mut blocks[1]);
        let err = parsed.write(&raw, &blocks).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("block 1 (PadSaveData) moved bytes inside it and carries pad"), "{err}");

        let raw = padded(0, &[]);
        let (parsed, mut blocks) = decoded(&raw);
        grow(&mut blocks[1]);
        assert_eq!(parsed.write(&raw, &blocks).unwrap().len(), raw.len() + 4);
    }

    /// Two edits that cancel out keep the block's length but move the pad
    /// between them, or swap it for a copy from elsewhere: refused as well.
    /// Edits that move nothing go through.
    #[test]
    fn edits_that_move_pad_within_a_block_are_refused() {
        let schema: &[TypeSpec] = &[
            ("RootSaveData", &[("_a", "char", 1, 1), ("_items", "PadSaveData", 6, 0), ("_b", "char", 1, 1)]),
            ("PadSaveData", &[("_arr", "uint32_t", 3, 4)]),
        ];
        let text = |n: usize| Val::Inline(n as u32, vec![b'x'; n]);
        let element = || obj("PadSaveData", vec![("_arr", u32s(&[5]))]);
        let raw = body(
            schema,
            &[obj("RootSaveData", vec![("_a", text(5)), ("_items", Val::List(vec![element(), element()])), ("_b", text(1))])],
        );
        // Each element's payload gains one pad byte ahead of its size, a
        // different one per element.
        let (_, clean) = decoded(&raw);
        let mut padded = clean.clone();
        let elements = |blocks: &mut Vec<ObjectBlock>| match &mut blocks[0].fields[1].value {
            FieldValue::ObjectList { elements, .. } => std::mem::take(elements),
            other => panic!("{other:?}"),
        };
        let put = |blocks: &mut Vec<ObjectBlock>, new: Vec<ObjectBlock>| match &mut blocks[0].fields[1].value {
            FieldValue::ObjectList { elements, .. } => *elements = new,
            other => panic!("{other:?}"),
        };
        let mut list = elements(&mut padded);
        list[0].trailing_pad = vec![0xEE];
        list[1].trailing_pad = vec![0xDD];
        put(&mut padded, list);
        let start = padded[0].data_offset;
        let block = encode_top_level_block(&padded[0], start).unwrap();
        let mut raw = raw[..start as usize].to_vec();
        raw.extend(&block);
        let toc = schema_bytes(schema).len();
        let end = raw.len() as u32;
        raw[toc + 8..toc + 12].copy_from_slice(&end.to_le_bytes());
        raw[toc + 28..toc + 32].copy_from_slice(&(block.len() as u32).to_le_bytes());
        let (parsed, clean) = decoded(&raw);
        assert_eq!(parsed.write(&raw, &clean).unwrap(), raw);

        let set_text = |blocks: &mut Vec<ObjectBlock>, field: usize, value: &[u8]| {
            let FieldValue::InlineBytes { count, bytes } = &mut blocks[0].fields[field].value else { panic!() };
            *count = value.len() as u32;
            *bytes = value.to_vec();
        };
        let mut blocks = clean.clone();
        set_text(&mut blocks, 0, b"yyyyy");
        assert_eq!(parsed.write(&raw, &blocks).unwrap().len(), raw.len(), "same size, nothing moves");

        set_text(&mut blocks, 0, b"y");
        set_text(&mut blocks, 2, b"yyyyy");
        let err = parsed.write(&raw, &blocks).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("block 0 (RootSaveData) moved bytes inside it and carries pad"), "{err}");

        // The first element replaced by a copy of the second: same layout,
        // but the copy's pad describes another position.
        let mut blocks = clean.clone();
        let mut list = elements(&mut blocks);
        list[0] = list[1].clone();
        put(&mut blocks, list);
        let err = parsed.write(&raw, &blocks).unwrap_err().to_string();
        assert!(err.contains("carries pad"), "{err}");
    }

    /// Pad counts wherever it is nested: in a locator child, in a list
    /// element, or as an unusual wrapper prefix. The `0x01` prefix the game
    /// writes does not.
    #[test]
    fn nested_pad_refuses_a_length_change_too() {
        let raw = body(SCHEMA, &[root(&[1], &[10])]);
        let (parsed, clean) = decoded(&raw);
        let shorten = |blocks: &mut Vec<ObjectBlock>| {
            let FieldValue::InlineBytes { count, bytes } = &mut blocks[0].fields[at("_text")].value else {
                panic!("_text is not inline bytes")
            };
            *count = 1;
            bytes.truncate(1);
        };
        let mut blocks = clean.clone();
        shorten(&mut blocks);
        assert_eq!(parsed.write(&raw, &blocks).unwrap().len(), raw.len() - 2);

        type Edit = fn(&mut ObjectBlock);
        let edits: [Edit; 3] = [
            |b| match &mut b.fields[at("_child")].value {
                FieldValue::Locator { child: Some(c), .. } => c.trailing_pad = vec![1],
                other => panic!("{other:?}"),
            },
            |b| match &mut b.fields[at("_items")].value {
                FieldValue::ObjectList { elements, .. } => elements[0].trailing_pad = vec![1],
                other => panic!("{other:?}"),
            },
            |b| match &mut b.fields[at("_child")].value {
                FieldValue::Locator { wrapper_prefix, .. } => *wrapper_prefix = vec![0; 4],
                other => panic!("{other:?}"),
            },
        ];
        for (i, edit) in edits.iter().enumerate() {
            let mut blocks = clean.clone();
            shorten(&mut blocks);
            edit(&mut blocks[0]);
            let err = parsed.write(&raw, &blocks).unwrap_err().to_string();
            assert!(err.contains("carries pad"), "edit {i}: {err}");
        }
    }

    /// Inputs that do not belong to the parsed body are refused up front.
    #[test]
    fn mismatched_inputs_are_refused() {
        let raw = body(SCHEMA, &[item(1), item(2)]);
        let (parsed, blocks) = decoded(&raw);
        let schema_end = schema_bytes(SCHEMA).len();
        assert_eq!(parsed.schema.schema_end, schema_end);

        let err = parsed.write(&raw[..schema_end - 1], &blocks).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains(&format!("schema_end {schema_end}")), "{err}");
        let err = parsed.write(&raw, &blocks[..1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("blocks len 1 != toc entry count 2"), "{err}");
    }

    /// Blocks that leave a gap, or stop short of `stream_size`, would lose the
    /// bytes in between: refused.
    #[test]
    fn non_contiguous_layout_is_refused() {
        let raw = body(SCHEMA, &[item(1), item(2)]);
        let toc = schema_bytes(SCHEMA).len();
        let write = |raw: &[u8]| {
            let (parsed, blocks) = decoded(raw);
            assert_eq!(blocks.len(), 2);
            parsed.write(raw, &blocks)
        };
        assert_eq!(write(&raw).unwrap(), raw);

        let (first, size) = (toc + 12 + 2 * 20, (raw.len() - toc - 52) / 2);
        // One stray byte between the two blocks.
        let mut gap = raw.clone();
        gap.insert(first + size, 0);
        let second_offset = (first + size + 1) as u32;
        gap[toc + 32 + 12..toc + 32 + 16].copy_from_slice(&second_offset.to_le_bytes());
        let err = write(&gap).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let expected = format!("TOC entry 1 starts at {second_offset} where the previous block ended at {}", first + size);
        assert!(err.to_string().contains(&expected), "{err}");

        let mut long = raw.clone();
        long.push(0);
        long[toc + 8..toc + 12].copy_from_slice(&(raw.len() as u32 + 1).to_le_bytes());
        let err = write(&long).unwrap_err().to_string();
        assert!(err.contains(&format!("blocks end at {}, stream_size says {}", raw.len(), raw.len() + 1)), "{err}");
    }

    /// A hand-edited tree whose kinds, values and wrappers disagree is an
    /// error naming the field, never a body with bytes missing.
    #[test]
    fn inconsistent_tree_is_an_error_naming_the_field() {
        let raw = body(SCHEMA, &[root(&[1], &[10])]);
        let (parsed, clean) = decoded(&raw);
        for (name, wanted) in [
            ("_id", "'_id' kind=FixedPrefix but value is not a Scalar"),
            ("_text", "'_text' kind=InlineBytes but value mismatch"),
            ("_keys", "'_keys' kind=DynamicArray but value mismatch"),
            ("_child", "'_child' kind=ObjectLocator but value mismatch"),
            ("_items", "'_items' kind=ObjectList but value mismatch"),
        ] {
            let mut blocks = clean.clone();
            blocks[0].fields[at(name)].value = FieldValue::None;
            let err = parsed.write(&raw, &blocks).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert!(err.to_string().contains(wanted), "{err}");
        }

        let mut blocks = clean.clone();
        let FieldValue::Locator { child: Some(child), .. } = &mut blocks[0].fields[at("_child")].value else {
            panic!("_child has no child")
        };
        child.mask_bytes.push(0);
        let err = parsed.write(&raw, &blocks).unwrap_err().to_string();
        assert!(err.contains("'_child': child mask_bytes len 2 != mbc 1"), "{err}");

        let mut blocks = clean.clone();
        let FieldValue::ObjectList { elements, .. } = &mut blocks[0].fields[at("_items")].value else {
            panic!("_items is not a list")
        };
        elements[0].locator_wrapper = None;
        let err = parsed.write(&raw, &blocks).unwrap_err().to_string();
        assert!(err.contains("class=ItemSaveData missing locator_wrapper"), "{err}");
    }

    /// The tree check names where in the nesting the undecoded part sits.
    #[test]
    fn undecoded_parts_are_reported_with_their_path() {
        let raw = body(SCHEMA, &[item(1), root(&[1], &[10, 11])]);
        let (_, clean) = decoded(&raw);
        assert_eq!(blocks_fully_decoded(&clean), Ok(()));

        let mut blocks = clean.clone();
        let FieldValue::ObjectList { elements, .. } = &mut blocks[1].fields[at("_items")].value else {
            panic!("_items is not a list")
        };
        elements[1].fields[0].kind = FieldKind::Unknown;
        let err = blocks_fully_decoded(&blocks).unwrap_err();
        assert_eq!(err, "block 1 (RootSaveData): _items[1].field 0 (_itemKey) was not decoded");

        let mut blocks = clean;
        blocks[0].undecoded_ranges = vec![(100, 103), (110, 111)];
        let err = blocks_fully_decoded(&blocks).unwrap_err();
        assert_eq!(err, "block 0 (ItemSaveData): 4 undecoded bytes (first at 100..103)");
    }

    /// `u8` and `u64` scalars in the middle of a block keep the walk aligned
    /// when the block carries no array, list or locator.
    #[test]
    fn scalar_only_block_round_trips() {
        let schema: &[TypeSpec] = &[(
            "RootSaveData",
            &[("_a", "uint8_t", 0, 1), ("_gap", "uint32_t", 0, 4), ("_b", "uint64_t", 0, 8), ("_c", "uint8_t", 2, 1)],
        )];
        let raw = body(schema, &[obj("RootSaveData", vec![("_a", u8v(3)), ("_b", u64v(1 << 40)), ("_c", u8v(4))])]);
        let (parsed, blocks) = decoded(&raw);
        assert!(matches!(blocks[0].fields[2].value, FieldValue::Scalar(ScalarValue::U64(v)) if v == 1 << 40));
        assert_eq!(blocks[0].fields[1].kind, FieldKind::Absent);
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), raw);
    }
}
