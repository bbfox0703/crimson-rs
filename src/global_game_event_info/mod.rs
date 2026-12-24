//! `globalgameevent.pabgb` parser — custom-PABGH (u16-key).
//!
//! Resolves `GlobalGameEventInfoKey (u16-widened-u32)` — server-side
//! global event templates (`Drought_Varnian`, `Flood_Demenissian`,
//! `Typhoon_Delesyian`, …). The save layer references these as
//! active-event identifiers.
//!
//! `u16 count + (u16 key, u32 offset)*` PABGH. Body: `[u32 name_len]
//! [name][u16 key]` followed by per-event payload (timing, action list,
//! cross-references). See [`docs/archive/globalgameevent-body-re.md`](../../docs/archive/globalgameevent-body-re.md)
//! for the full body-schema analysis, written against the pre-2.04 layout.
//!
//! ## Payload layout
//!
//! `group_key` sits at `payload[1..3]` and is followed by 13 zero bytes, so
//! the `PalocStringRef` starts at `payload[0x1F..]` (the archived body-RE
//! doc, written against the pre-2.04 layout, has it at `0x12`).
//!
//! ## Bridge surface
//!
//! - `key + name` — universal, 100% coverage.
//! - `group_key` (u32, widened from u16) — universal, 100% coverage.
//!   Cross-references the `globalgameeventgroup` table (e.g.
//!   `WeatherEventGroup`, `FactionBlockEventGroup`).
//! - `paloc_key` (u64, parsed from a 14-char ASCII decimal string
//!   embedded in the body) — present on most rows but absent on the
//!   `RoyalSupply` + `FactionBlockEvent_*` groups. Returned as 0 when
//!   absent.
//!
//! Per-group action lists and per-row payload schemas are not exposed;
//! the body-RE doc above records what is mapped.

use crate::binary::row_head::read_row_head;

#[derive(Debug, Clone)]
pub struct GlobalGameEventInfoEntry {
    /// `GlobalGameEventInfoKey` (u16 on disk, widened to u32).
    pub key: u32,
    /// ASCII internal name (e.g. `"Drought_Varnian"`).
    pub name: String,
    /// `GlobalGameEventGroupKey` cross-reference — pulled from
    /// `payload[1..3]` as u16 LE, widened to u32. Always present.
    pub group_key: u32,
    /// PALOC localization key for the event's display name, parsed
    /// from the 14-char ASCII decimal field at payload offset 0x2C.
    /// `0` when absent (RoyalSupply / FactionBlockEvent_* groups
    /// lack the embedded `PalocStringRef` structure).
    pub paloc_key: u64,
}

pub fn parse_global_game_event_info_lossy(
    pabgb: &[u8],
    pabgh: &[u8],
) -> Vec<GlobalGameEventInfoEntry> {
    // 2.06 moved row names into the header; rebuild the pre-2.06 layout.
    let (pabgb, pabgh) = crate::binary::static_header::legacy_pair(pabgb, pabgh);
    let (pabgb, pabgh): (&[u8], &[u8]) = (&pabgb, &pabgh);
    if pabgh.len() < 2 {
        return Vec::new();
    }
    let count = u16::from_le_bytes([pabgh[0], pabgh[1]]) as usize;
    if pabgh.len() != 2 + count * 6 {
        return Vec::new();
    }
    let (keys, offsets): (Vec<u16>, Vec<u32>) = pabgh[2..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|e| (u16::from_le_bytes([e[0], e[1]]), u32::from_le_bytes([e[2], e[3], e[4], e[5]])))
        .unzip();
    let ranges = crate::skill_info::offset_ranges(&offsets, pabgb.len());
    let mut out = Vec::with_capacity(count);
    for (key16, (start, end)) in keys.into_iter().zip(ranges) {
        let Some(body) = pabgb.get(start..end) else { continue };
        let Some(head) = read_row_head(body, 2) else { continue };
        if head.key != u32::from(key16) || !(1..=128).contains(&head.name.len()) {
            continue;
        }
        // Per-row payload (everything after the key) — used to extract
        // group_key + paloc_key; see the module docs for the layout.
        let payload = &body[head.body_at..];
        let group_key = extract_group_key(payload).unwrap_or(0);
        let paloc_key = extract_paloc_key(payload).unwrap_or(0);
        out.push(GlobalGameEventInfoEntry {
            key: u32::from(key16),
            name: head.name.to_owned(),
            group_key,
            paloc_key,
        });
    }
    out
}

/// Pull `group_key` from `payload[1..3]` (u16 LE → u32), a key of
/// `globalgameeventgroup.pabgb`. Returns `None` when the payload is too
/// short.
fn extract_group_key(payload: &[u8]) -> Option<u32> {
    if payload.len() < 3 {
        return None;
    }
    Some(u32::from(u16::from_le_bytes([payload[1], payload[2]])))
}

/// Pull `paloc_key` from the embedded `PalocStringRef` structure that
/// sits at `payload[0x1F..]` on most rows. Layout:
///
/// ```text
/// payload[0x1F..0x23]: u32 class_tag = 0x0002C12C (signals PalocStringRef)
/// payload[0x23]:       u8 zero
/// payload[0x24..0x26]: u16 key_echo (= the row's key)
/// payload[0x26..0x28]: u16 zero
/// payload[0x28..0x2C]: u32 name_len = 14 (always, for the PALOC numeric key)
/// payload[0x2C..0x3A]: 14 ASCII decimal digits — the u64 PALOC key
/// ```
///
/// Returns `None` (caller maps to 0) when:
/// - payload is shorter than `0x3A`
/// - `class_tag` doesn't match — signals the row uses a different
///   payload shape (RoyalSupply / FactionBlockEvent_*)
/// - the name isn't 1..=20 ASCII digits / doesn't parse as u64
const PALOC_STRING_REF_TAG: u32 = 0x0002_C12C;
const PALOC_STRING_REF_TAG_OFFSET: usize = 0x1F;
const PALOC_STRING_REF_LEN_OFFSET: usize = 0x28;
const PALOC_STRING_REF_NAME_OFFSET: usize = 0x2C;
/// The numeric PALOC key, `(hi32 = event_key) << 32 | lo32 = namespace`,
/// rendered in decimal. Every key in the data is 14 digits, but that is a
/// property of the data, not the format: a key outside 0x0919..=0x5AF3
/// renders as 13 or 15 digits, so the length field is trusted up to the 20
/// digits a u64 can take.
const PALOC_NUMERIC_MAX_LEN: usize = 20;
fn extract_paloc_key(payload: &[u8]) -> Option<u64> {
    if payload.len() < PALOC_STRING_REF_NAME_OFFSET {
        return None;
    }
    let tag = u32::from_le_bytes([
        payload[PALOC_STRING_REF_TAG_OFFSET],
        payload[PALOC_STRING_REF_TAG_OFFSET + 1],
        payload[PALOC_STRING_REF_TAG_OFFSET + 2],
        payload[PALOC_STRING_REF_TAG_OFFSET + 3],
    ]);
    if tag != PALOC_STRING_REF_TAG {
        return None;
    }
    let name_len = u32::from_le_bytes([
        payload[PALOC_STRING_REF_LEN_OFFSET],
        payload[PALOC_STRING_REF_LEN_OFFSET + 1],
        payload[PALOC_STRING_REF_LEN_OFFSET + 2],
        payload[PALOC_STRING_REF_LEN_OFFSET + 3],
    ]) as usize;
    if !(1..=PALOC_NUMERIC_MAX_LEN).contains(&name_len) {
        return None;
    }
    let bytes = payload.get(PALOC_STRING_REF_NAME_OFFSET..PALOC_STRING_REF_NAME_OFFSET + name_len)?;
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use crate::binary::gamedata_layout;
    use super::*;

    const KNOWN: &[(u32, &str)] = &[
        (0x4258, "Drought_Varnian"),
        (0x426b, "Flood_Demenissian"),
        (0x426c, "Typhoon_Delesyian"),
    ];

    /// Pinned (key, group_key, paloc_key). The group_key
    /// matches a `globalgameeventgroup` row; the paloc_key resolves
    /// the localized display name via the PALOC table.
    ///
    /// The `RoyalSupply_*` (group 0x4241) + `FactionBlockEvent_*`
    /// (group 0x4244) rows have `paloc_key = 0` because their body
    /// shape lacks the embedded PalocStringRef.
    const KNOWN_BODY: &[(u32, u32, u64)] = &[
        // (key,    group_key, paloc_key)
        (0x4258, 0x4240, 72_945_724_555_969),  // Drought_Varnian
        (0x426b, 0x4240, 73_027_328_934_593),  // Flood_Demenissian
        (0x426c, 0x4240, 73_031_623_901_889),  // Typhoon_Delesyian
        (0x4308, 0x4241, 0),                   // RoyalSupply_Her (no paloc ref)
        (0x430b, 0x4241, 0),                   // RoyalSupply_Var (no paloc ref)
        (0x448e, 0x4241, 0),                   // RoyalSupply_Her_Dem (no paloc ref)
        (0x448d, 0x4241, 0),                   // RoyalSupply_Her_Dem_Del_Var (no paloc ref)
    ];

    fn find_table_bytes() -> Option<(Vec<u8>, Vec<u8>)> {
        // None only when the install (or the table) is absent; an install
        // that is there but unreadable fails the test.
        Some((
            gamedata_layout::extract_bin(&gamedata_layout::body("globalgameevent"))?,
            gamedata_layout::extract_bin(&gamedata_layout::header("globalgameevent"))?,
        ))
    }

    /// Body-dump probe — reads every globalgameevent row and prints each
    /// body's bytes, a body-size histogram and per-offset u32 statistics.
    #[test]
    #[ignore = "investigation only — dump globalgameevent bodies for body-schema RE"]
    fn _probe_global_game_event_body_dump() {
        let Some((pabgb, pabgh)) = find_table_bytes() else {
            eprintln!("skipping: no game install");
            return;
        };
        eprintln!("pabgb total: {} bytes", pabgb.len());

        let count = u16::from_le_bytes([pabgh[0], pabgh[1]]) as usize;
        let mut idx: Vec<(u16, u32)> = (0..count)
            .map(|i| {
                let pos = 2 + i * 6;
                let k = u16::from_le_bytes([pabgh[pos], pabgh[pos + 1]]);
                let o = u32::from_le_bytes([
                    pabgh[pos + 2], pabgh[pos + 3],
                    pabgh[pos + 4], pabgh[pos + 5],
                ]);
                (k, o)
            })
            .collect();
        idx.sort_by_key(|(_k, o)| *o);

        // First pass: histogram of body sizes so we see if it's truly uniform.
        let mut size_hist: std::collections::BTreeMap<usize, u32> = Default::default();
        for (i, &(_k, off)) in idx.iter().enumerate() {
            let end = if i + 1 < idx.len() { idx[i + 1].1 as usize } else { pabgb.len() };
            let row = &pabgb[off as usize..end];
            let head = read_row_head(row, 2).expect("row head");
            *size_hist.entry(row.len() - head.body_at).or_insert(0) += 1;
        }
        eprintln!("\nbody-size histogram (after `[u32 name_len][name][u16 key]`):");
        for (size, count) in &size_hist {
            eprintln!("  {size} bytes: {count} rows");
        }

        // Second pass: print the first 6 rows in full + every distinct
        // body-size class.
        eprintln!("\n=== Sample row dumps ===");
        let mut printed_sizes: std::collections::BTreeSet<usize> = Default::default();
        for (i, &(key, off)) in idx.iter().enumerate() {
            let end = if i + 1 < idx.len() { idx[i + 1].1 as usize } else { pabgb.len() };
            let row = &pabgb[off as usize..end];
            let head = read_row_head(row, 2).expect("row head");
            let name = head.name;
            let body = &row[head.body_at..];

            // Print: first 8 rows ALWAYS; then one example per distinct size class.
            let should_print = i < 8 || printed_sizes.insert(body.len());
            if !should_print { continue }

            eprintln!(
                "\n--- row {} key=0x{key:04x} name={:32} body_len={} ---",
                i, name, body.len(),
            );
            for (j, chunk) in body.chunks(16).enumerate() {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                let ascii: String = chunk.iter()
                    .map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { '.' })
                    .collect();
                eprintln!(
                    "  {:04x}: {:<48}  |{}|",
                    j * 16, hex.join(" "), ascii,
                );
            }
        }

        // Third pass: scan for repeating fields across rows.
        // For each offset, collect the value across all rows; if they
        // cluster tightly (e.g. all the same, or always small u32), that's
        // a likely field.
        eprintln!("\n=== Per-offset cross-row analysis (first 80 bytes of body) ===");
        let mut by_offset: std::collections::BTreeMap<usize, Vec<u32>> = Default::default();
        let mut first_bodies: Vec<Vec<u8>> = Vec::new();
        for (i, &(_k, off)) in idx.iter().enumerate() {
            let end = if i + 1 < idx.len() { idx[i + 1].1 as usize } else { pabgb.len() };
            let row = &pabgb[off as usize..end];
            let body = row[read_row_head(row, 2).expect("row head").body_at..].to_vec();
            first_bodies.push(body.clone());
            for o in (0..body.len().saturating_sub(4)).step_by(1) {
                let v = u32::from_le_bytes([body[o], body[o+1], body[o+2], body[o+3]]);
                by_offset.entry(o).or_default().push(v);
            }
        }
        for o in 0..80 {
            let Some(vals) = by_offset.get(&o) else { continue };
            let distinct: std::collections::BTreeSet<&u32> = vals.iter().collect();
            let max = *vals.iter().max().unwrap_or(&0);
            let min = *vals.iter().min().unwrap_or(&0);
            let label = if distinct.len() == 1 {
                format!("CONSTANT 0x{max:08x}")
            } else if distinct.len() <= 8 {
                let vs: Vec<String> = distinct.iter().map(|v| format!("0x{v:08x}")).collect();
                format!("{} distinct: {{ {} }}", distinct.len(), vs.join(", "))
            } else if max < 100_000 {
                format!("{} distinct, range [{min}, {max}]", distinct.len())
            } else {
                format!("{} distinct, hi-magnitude", distinct.len())
            };
            eprintln!("  @{o:>2} u32 LE: {label}");
        }
    }

    #[test]
    fn global_game_event_info_lossy_live() {
        let Some((pabgb, pabgh)) = find_table_bytes() else {
            eprintln!("skipping global_game_event_info_lossy_live: no game install");
            return;
        };
        let entries = parse_global_game_event_info_lossy(&pabgb, &pabgh);
        assert_eq!(entries.len(), 194, "expected 194 rows in 2.07.02 (191 in 2.00-2.07.01, 188 in 1.08-1.18)");
        let by_key: std::collections::HashMap<u32, &str> =
            entries.iter().map(|e| (e.key, e.name.as_str())).collect();
        for &(k, expected) in KNOWN {
            assert_eq!(by_key.get(&k).copied(), Some(expected), "key 0x{k:04x}");
        }
    }

    /// Live test pinning the body fields (`group_key`, `paloc_key`).
    /// Skips when the game install isn't present.
    #[test]
    fn global_game_event_info_body_fields_live() {
        let Some((pabgb, pabgh)) = find_table_bytes() else {
            eprintln!("skipping: no game install");
            return;
        };
        let entries = parse_global_game_event_info_lossy(&pabgb, &pabgh);
        assert_eq!(entries.len(), 194);

        let by_key: std::collections::HashMap<u32, &GlobalGameEventInfoEntry> =
            entries.iter().map(|e| (e.key, e)).collect();
        for &(key, expected_group, expected_paloc) in KNOWN_BODY {
            let e = by_key.get(&key).unwrap_or_else(|| panic!("missing key 0x{key:04x}"));
            assert_eq!(
                e.group_key, expected_group,
                "key 0x{key:04x} group_key mismatch",
            );
            assert_eq!(
                e.paloc_key, expected_paloc,
                "key 0x{key:04x} paloc_key mismatch",
            );
        }

        // Every row's group_key must be one of the known
        // GlobalGameEventGroupKeys (0x424a–0x424e are the
        // `FactionBlockEvent_*` groups for per-node faction blocking).
        let known_groups: std::collections::HashSet<u32> = [
            0x4240, 0x4241, 0x4244, 0x4246, 0x4247, 0x4248, 0x4249,
            0x424a, 0x424b, 0x424c, 0x424d, 0x424e,
        ].into_iter().collect();
        for e in &entries {
            assert!(
                known_groups.contains(&e.group_key),
                "key 0x{:04x} ({}) has unexpected group_key 0x{:04x}",
                e.key, e.name, e.group_key,
            );
        }

        // PalocStringRef coverage: most rows have a non-zero
        // paloc_key. Per the body-RE doc the absent set is the
        // RoyalSupply + FactionBlockEvent_* groups.
        let with_paloc = entries.iter().filter(|e| e.paloc_key != 0).count();
        eprintln!("paloc_key coverage: {}/{}", with_paloc, entries.len());
        assert!(
            with_paloc >= 70,
            "paloc_key coverage dropped below 70: got {with_paloc}/{}",
            entries.len(),
        );

        // Cross-check: when paloc_key is present, its hi32 should
        // equal the event key (the PALOC `(hi32, lo32)` convention).
        for e in &entries {
            if e.paloc_key == 0 { continue }
            let hi32 = (e.paloc_key >> 32) as u32;
            assert_eq!(
                hi32, e.key,
                "key 0x{:04x} ({}) has paloc_key hi32 mismatch: paloc={} hi32=0x{:08x}",
                e.key, e.name, e.paloc_key, hi32,
            );
        }
    }

    /// Pure-Rust unit test for the body extractors. Doesn't require
    /// a game install — synthetic payloads pin the exact byte layout
    /// the parser expects.
    #[test]
    fn extract_group_key_handles_short_payload() {
        assert_eq!(extract_group_key(&[]), None);
        assert_eq!(extract_group_key(&[0]), None);
        assert_eq!(extract_group_key(&[0, 0x40, 0x42]), Some(0x4240));
        assert_eq!(extract_group_key(&[0, 0x41, 0x42, 0x80]), Some(0x4241));
    }

    #[test]
    fn extract_paloc_key_round_trip() {
        // Build a synthetic payload with the WeatherEventGroup-style
        // PalocStringRef at offset 0x1F. Anything before that is
        // arbitrary header content.
        let mut payload = vec![0u8; 0x1F];
        payload.extend_from_slice(&PALOC_STRING_REF_TAG.to_le_bytes()); // 0x1F..0x23
        payload.push(0);                                                 // 0x23
        payload.extend_from_slice(&0x4258u16.to_le_bytes());            // 0x24..0x26 (key echo)
        payload.extend_from_slice(&[0, 0]);                             // 0x26..0x28 (u16 zero)
        payload.extend_from_slice(&14u32.to_le_bytes());                // 0x28..0x2C (name_len = 14)
        // 0x2C..0x3A: "72945724555969" (= 14 ASCII digits)
        payload.extend_from_slice(b"72945724555969");
        assert_eq!(extract_paloc_key(&payload), Some(72_945_724_555_969));
    }

    #[test]
    fn extract_paloc_key_rejects_wrong_tag() {
        // Wrong tag → None (signals a different body shape, like
        // RoyalSupply / FactionBlockEvent_*).
        let mut payload = vec![0u8; PALOC_STRING_REF_TAG_OFFSET];
        payload.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        payload.extend(std::iter::repeat_n(0, 32));
        assert_eq!(extract_paloc_key(&payload), None);
    }

    #[test]
    fn extract_paloc_key_rejects_wrong_length() {
        // The length field is trusted for 1..=20 digits: 14 is what the data
        // uses, but an event key outside 0x0919..=0x5AF3 renders as 13 or 15
        // digits. Zero, 21, non-digits or a length running past the payload
        // → None.
        let with = |len: u32, name: &[u8]| {
            let mut payload = vec![0u8; PALOC_STRING_REF_TAG_OFFSET];
            payload.extend_from_slice(&PALOC_STRING_REF_TAG.to_le_bytes());
            payload.push(0);
            payload.extend_from_slice(&0x4258u16.to_le_bytes());
            payload.extend_from_slice(&[0, 0]);
            payload.extend_from_slice(&len.to_le_bytes());
            payload.extend_from_slice(name);
            extract_paloc_key(&payload)
        };
        assert_eq!(with(13, b"7294572455596"), Some(7_294_572_455_596));
        assert_eq!(with(15, b"100000000000000"), Some(100_000_000_000_000));
        assert_eq!(with(0, b""), None);
        assert_eq!(with(21, b"123456789012345678901"), None);
        assert_eq!(with(14, b"7294572455596x"), None);
        assert_eq!(with(14, b"7294"), None, "length past the payload");
    }

    /// The group key and the title key come out of the row's own payload in both
    /// layouts.
    #[test]
    fn body_fields_are_read_in_both_layouts() {
        use crate::test_synthetic::{lp, row, table_206, table_legacy};
        let mut titled = vec![0, 0x40, 0x42];
        titled.resize(PALOC_STRING_REF_TAG_OFFSET, 0);
        titled.extend(PALOC_STRING_REF_TAG.to_le_bytes());
        titled.extend([0, 0x58, 0x42, 0, 0]);
        titled.extend(lp("72945724555969"));
        let mut untitled = vec![0, 0x41, 0x42];
        untitled.resize(0x40, 0);
        let rows = [row(0x4258, "Drought_North", titled), row(0x4308, "Supply_North", untitled)];
        for (body, header) in [table_206(&rows, 2, 2), table_legacy(&rows, 2, 2)] {
            let got: Vec<(u32, u32, u64)> = parse_global_game_event_info_lossy(&body, &header)
                .iter()
                .map(|e| (e.key, e.group_key, e.paloc_key))
                .collect();
            assert_eq!(got, [(0x4258, 0x4240, 72_945_724_555_969), (0x4308, 0x4241, 0)]);
        }
    }

    /// A row shorter than its layout has no group key or title; the next row's
    /// bytes are not its own.
    #[test]
    fn a_short_row_does_not_read_into_the_next_one() {
        use crate::test_synthetic::{row, table_206, table_legacy};
        let rows = [row(0x10, "Event_Short", vec![0]), row(0x11, "Event_Next", vec![0, 0x40, 0x42])];
        for (body, header) in [table_206(&rows, 2, 2), table_legacy(&rows, 2, 2)] {
            let got: Vec<(u32, u32)> =
                parse_global_game_event_info_lossy(&body, &header).iter().map(|e| (e.key, e.group_key)).collect();
            assert_eq!(got, [(0x10, 0), (0x11, 0x4240)]);
        }
    }

    /// A payload that ends before the string reference has no title.
    #[test]
    fn extract_paloc_key_handles_short_payload() {
        assert_eq!(extract_paloc_key(&[]), None);
        assert_eq!(extract_paloc_key(&[0; PALOC_STRING_REF_NAME_OFFSET - 1]), None);
    }
}
