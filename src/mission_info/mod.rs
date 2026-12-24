//! `missioninfo.pabgb` parser — anchor-scan based.
//!
//! Full schema RE for byte-roundtrip is **not done** for this file. The
//! Save Editor's contract needs the `(MissionKey, internal_name)`
//! pair — the rest of each row (HP / drops / level data / etc.) is
//! opaque to the resolver chain.
//!
//! The legacy-layout row head (see `docs/save-editor-keys-plan.md`):
//!
//! ```text
//! [u32 name_len][name_len bytes ASCII][u32 MissionKey][u8 0x00][...variable body]
//! ```
//!
//! The head is identical in shape to `iteminfo.pabgb`. The variable
//! body's size depends on the row's content (per-mission rewards / loc
//! refs / conditional fields).
//!
//! Anchor scanner is byte-by-byte with rigorous validation, identical
//! in spirit to `python::scan_next_item_start` (which underpins the
//! iteminfo lossy parser). Indexed rows keyed `0xFFFFxxxx` (`Mission_*`,
//! `Challenge_*`, …) fall outside the key rule below, so the scan misses
//! them; a 2.06 header lists every row, and
//! [`parse_mission_info_lossy_with_header`] returns them all from it.

use crate::binary::row_head::{is_row_name_byte, read_row_head};

/// One parsed missioninfo row, reduced to what the bridge consumes.
#[derive(Debug, Clone)]
pub struct MissionInfoEntry {
    /// `MissionKey` as stored in save blocks (e.g.
    /// `_missionStateList[N]._key`).
    pub key: u32,
    /// ASCII internal name (e.g. `"Mission_Intro_Tutorial_I"`). Feeds the
    /// PALOC u64 lookup chain via `hashlittle(name) << 32 | lo32`.
    pub name: String,
}

/// PALOC namespace of a mission's own title, the low word of
/// [`paloc_key`]. Other namespaces hold region headings and descriptions
/// (see `crimson_missioninfo_lookup_display_name`).
pub const TITLE_NAMESPACE: u32 = 0x101;

/// PALOC key of a row's localized text: `hashlittle(name) << 32 | namespace`.
/// PALOC files key their strings by this number written in decimal.
pub fn paloc_key(name: &str, namespace: u32) -> u64 {
    (u64::from(crate::crypto::checksum::calculate_checksum(name.as_bytes())) << 32)
        | u64::from(namespace)
}

/// Every row of a 2.06 body + `.staticinfoheader` pair, in header order, or
/// `None` when the header is not the 2.06 shape or does not match the body.
/// Unlike [`parse_mission_info_lossy_with_header`] it never falls back to the
/// anchor scan, so a caller can tell a mismatched pair from a table.
pub fn parse_mission_info_pair(data: &[u8], header: &[u8]) -> Option<Vec<MissionInfoEntry>> {
    let rows = crate::binary::static_header::header_row_names(data, header)?;
    Some(rows.into_iter().map(|(key, name)| MissionInfoEntry { key, name }).collect())
}

/// 2.06+: row names live in the `.staticinfoheader`, which lists every row,
/// so with a 2.06 header the rows come from it, in header order (the anchor
/// scan drops rows its key and name rules do not expect). A pre-2.06
/// pair, or a header that is not the 2.06 shape, falls back to scanning `data`.
pub fn parse_mission_info_lossy_with_header(data: &[u8], header: &[u8]) -> Vec<MissionInfoEntry> {
    parse_mission_info_pair(data, header).unwrap_or_else(|| parse_mission_info_lossy(data))
}

/// Lossy anchor-scan parse of an in-memory `missioninfo.pabgb` blob.
///
/// Walks the file byte-by-byte, accepting each position where the length,
/// name bytes, key and the body's opening 0x00 form a plausible row head.
/// The validation rules:
///
/// - `key != 0 && (key >> 24) == 0` — regular mission keys are 7-digit
///   decimal numbers well under 2^24.
/// - `name_len ∈ [2, 128]` — internal names range from short to
///   ~70-byte qualified paths.
/// - Every byte in the name slice is an identifier byte (ASCII
///   alphanumeric / `_` / ` `) or a UTF-8 high byte. Pearl Abyss has
///   occasionally used Roman numerals (Ⅲ/Ⅳ/Ⅵ) in iteminfo names, so
///   matching iteminfo's relaxed check here keeps the scanner
///   future-proof.
/// - The full name slice parses as valid UTF-8. The byte-level
///   identifier check permits any `b >= 0x80`, but a real UTF-8
///   high byte is part of a multi-byte sequence — random high bytes
///   inside row bodies (rewards/HP/loc refs/etc.) routinely fail this
///   check. The strict check rejects such body-noise names at scan
///   time, so the bridge never sees mojibake (`U+FFFD` glyphs).
///
/// Returns entries in the order they appear in the file. The bridge's
/// `from_bytes` uses first-wins dedup so any duplicate MissionKey row is
/// suppressed.
pub fn parse_mission_info_lossy(data: &[u8]) -> Vec<MissionInfoEntry> {
    let mut entries = Vec::new();
    let mut cursor = 0;
    while let Some(start) = scan_next_anchor(data, cursor) {
        // Scanner already validated the head — the unwrap is sound.
        let head = read_row_head(&data[start..], 4).unwrap();
        entries.push(MissionInfoEntry {
            key: head.key,
            name: head.name.to_owned(),
        });
        cursor = start + head.body_at;
    }
    entries
}

/// Try to find the next plausible row start at or after `from`.
///
/// Validates UTF-8 in addition to the byte-level identifier-shape
/// check — the latter permits any `b >= 0x80`, which lets random
/// high bytes inside row bodies pass when they shouldn't. Strict
/// UTF-8 catches them; see the parser's doc comment.
fn scan_next_anchor(data: &[u8], from: usize) -> Option<usize> {
    let n = data.len();
    let mut o = from;
    while o + 12 < n {
        let slen = u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as usize;
        // Length, name, key, then the 0x00 that opens every legacy-layout row body —
        // the byte that rejects most body strings followed by a small number.
        if (2..=128).contains(&slen) && o + 9 + slen <= n && data[o + 8 + slen] == 0 {
            let bytes = &data[o + 4..o + 4 + slen];
            let key = u32::from_le_bytes([
                data[o + 4 + slen],
                data[o + 5 + slen],
                data[o + 6 + slen],
                data[o + 7 + slen],
            ]);
            // Require `_` in the name. Every real `Mission_*` / `Challenge_*`
            // row has at least one. Body-byte noise such as the 2-char
            // `"fI"` can share a `(key, slen)` with a real row at a later
            // offset, and first-wins dedup would then keep the noise over
            // the real anchor.
            if key != 0
                && (key >> 24) == 0
                && bytes.contains(&b'_')
                && bytes.iter().all(|&b| is_row_name_byte(b))
                && std::str::from_utf8(bytes).is_ok()
            {
                return Some(o);
            }
        }
        o += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    //! Live-install integration test against the real missioninfo.pabgb.
    //! Skips cleanly when no Steam install is present. Synthesising a
    //! valid file from scratch is impractical (4000+ rows with variable
    //! body sizes), so the only meaningful test is against real bytes.
    //!
    //! Asserts the mappings from `docs/save-editor-keys-plan.md`
    //! ("Verified hash transform") and a Sealed Abyss challenge row.
    //! These map save-side MissionKey values to internal names, each
    //! traced to a PALOC display title. If any one regresses, the
    //! bridge's resolution chain breaks for that quest.

    use crate::binary::gamedata_layout;
    use super::*;

    /// (MissionKey, expected internal_name) pairs verified end-to-end.
    const KNOWN: &[(u32, &str)] = &[
        (1_000_157, "Mission_Intro_Tutorial_I"),
        (1_000_160, "Mission_Intro_MainBattle"),
        (1_000_620, "Mission_Intro_Abyss_Tutorial"),
        (1_000_164, "Mission_Intro_After_Horse"),
        (1_000_052, "Mission_MeetAlustain_Alustain_Strength"),
        (1_000_053, "Mission_MeetAlustain_Alustain_Wisdom"),
        (1_000_083, "Mission_IronStronghold_Block_ReturnToSister"),
        (1_000_913, "Challenge_SealedArtifact_Living_VII"),
    ];

    fn find_missioninfo_bytes() -> Option<Vec<u8>> {
        gamedata_layout::extract_bin(&gamedata_layout::body("missioninfo"))
    }

    /// The 2.06 `.staticinfoheader` beside the body (it holds the row
    /// names); panics when the install has the body but not the header.
    fn find_missioninfo_header() -> Vec<u8> {
        gamedata_layout::extract_bin(&gamedata_layout::header("missioninfo")).expect("the 2.06 header next to the table body (install present but header missing: drift?)")
    }

    #[test]
    fn mission_info_lossy_live() {
        let Some(data) = find_missioninfo_bytes() else {
            eprintln!("skipping mission_info_lossy_live: no game install");
            return;
        };
        let header = find_missioninfo_header();
        let entries = parse_mission_info_lossy_with_header(&data, &header);
        // A 2.06 header lists every row, keys >= 2^24 included, so the key
        // rule below holds for the anchor scan alone.
        let scanned = crate::binary::static_header::header_row_names(&data, &header).is_none();
        println!("parsed {} missioninfo entries from {} bytes", entries.len(), data.len());

        // Every row the 2.06 header lists parses; a floor would let most of
        // the table go missing unnoticed.
        let listed = crate::binary::static_header::detect_named_pair(&header, &data).expect("2.06 header").2.len();
        assert_eq!(entries.len(), listed, "rows parsed vs rows the header lists");

        let by_key: std::collections::HashMap<u32, &str> =
            entries.iter().map(|e| (e.key, e.name.as_str())).collect();

        for &(key, expected) in KNOWN {
            let actual = by_key.get(&key).copied();
            assert_eq!(
                actual,
                Some(expected),
                "MissionKey {} mismatch: got {:?}, expected {:?}",
                key,
                actual,
                expected,
            );
        }

        // Every scanned key should be 7-digit-ish (< 2^24).
        for e in entries.iter().filter(|_| scanned) {
            assert!(
                e.key < (1 << 24),
                "MissionKey {} ({:?}) exceeds 2^24 — scanner constraint violated",
                e.key,
                e.name,
            );
        }

        // No name carries a U+FFFD replacement character: body-byte noise
        // passes the byte-level identifier check (it permits `b >= 0x80`),
        // and the strict `std::str::from_utf8` validation inside the
        // scanner rejects it at scan time.
        for e in &entries {
            assert!(
                !e.name.contains('\u{fffd}'),
                "U+FFFD slipped through: key={}, name={:?}",
                e.key,
                e.name,
            );
            // Real names always have `_` — body-noise fragments like
            // `"fI"` (also valid UTF-8) wouldn't.
            assert!(
                e.name.contains('_'),
                "mission name without underscore: key={}, name={:?}",
                e.key,
                e.name,
            );
        }

        // Duplicate behaviour: `parse_mission_info_lossy` is allowed
        // to return the same MissionKey more than once — e.g.
        // `MissionKey 65536 "Musket_0001_Phase01_00"` (likely a row
        // embedded as a body field of another row, indistinguishable
        // from the real row at scanner level without a full body
        // decode). The bridge's first-wins
        // dedup in `CrimsonMissionInfoHandle::from_bytes` collapses
        // these. The invariant the bridge tests assert is that
        // `get_entry` never surfaces a duplicate key.
    }

    /// A Sealed Abyss challenge row, by the internal name the challenge
    /// editors filter on.
    const SEALED_ABYSS_CHALLENGE: (u32, &str) = (1_000_913, "Challenge_SealedArtifact_Living_VII");

    /// `parse_mission_info_pair`, which the Python binding reads: one row per
    /// header row, a known challenge row, and a pair the header does not
    /// describe is refused instead of scanned.
    #[test]
    fn mission_info_pair_live() {
        let Some(data) = find_missioninfo_bytes() else {
            eprintln!("skipping mission_info_pair_live: no game install");
            return;
        };
        let header = find_missioninfo_header();
        let rows = parse_mission_info_pair(&data, &header).expect("2.06 pair");
        let listed = crate::binary::static_header::detect_named_pair(&header, &data).expect("2.06 header").2.len();
        assert_eq!(rows.len(), listed, "rows vs rows the header lists");

        let (key, name) = SEALED_ABYSS_CHALLENGE;
        let found: Vec<u32> = rows.iter().filter(|r| r.name == name).map(|r| r.key).collect();
        println!("{name}: keys {found:?}");
        assert_eq!(found, [key], "{name}");
        let by_key = rows.iter().find(|r| r.key == key).map(|r| r.name.as_str());
        assert_eq!(by_key, Some(name));

        assert!(parse_mission_info_pair(&data, &[]).is_none(), "empty header");
        assert!(parse_mission_info_pair(&data[..data.len() - 1], &header).is_none(), "short body");
    }

    #[test]
    fn paloc_key_is_hash_high_namespace_low() {
        // `Mission_Intro_Tutorial_I` -> "Unfamiliar Lands" in the English PALOC.
        assert_eq!(paloc_key("Mission_Intro_Tutorial_I", TITLE_NAMESPACE), 8_122_573_288_984_543_489);
    }

    /// The pair parser lists the header's rows and never falls back to a scan.
    #[test]
    fn mission_info_pair_refuses_what_the_header_does_not_describe() {
        use crate::test_synthetic::{row, table_206, table_legacy};
        let rows = [row(1_000_001, "Mission_One", [0; 8]), row(0xFFFF_0001, "Challenge_Two", [0; 8])];
        let (body, header) = table_206(&rows, 2, 4);
        let parsed: Vec<(u32, String)> =
            parse_mission_info_pair(&body, &header).unwrap().into_iter().map(|e| (e.key, e.name)).collect();
        assert_eq!(parsed, [(1_000_001, "Mission_One".to_owned()), (0xFFFF_0001, "Challenge_Two".to_owned())]);

        assert!(parse_mission_info_pair(&body, &[]).is_none(), "empty header");
        assert!(parse_mission_info_pair(&body[..body.len() - 1], &header).is_none(), "short body");
        let (body, header) = table_legacy(&rows, 2, 4);
        assert!(parse_mission_info_pair(&body, &header).is_none(), "pre-2.06 pair");
    }
}
