// Dead-code / unused-import lints are only meaningful on the full
// surface (`c_abi` + `python`). Each consumer feature reaches a different
// slice of the core, and the bare-default build reaches neither, so every
// partial build would warn about code the other feature uses — notably
// `cargo build --release --features c_abi`, the build downstream links.
// Silence those two lints everywhere except the full-surface build, where
// the strict clippy gate in `.github/workflows/ci.yml` (`--all-targets
// --features c_abi,python -- -D warnings`) still fails on genuinely dead
// code.
#![cfg_attr(
    not(all(feature = "python", feature = "c_abi")),
    allow(dead_code, unused_imports)
)]

mod binary;
#[cfg(feature = "c_abi")]
mod character_info;
#[cfg(test)]
mod test_fixtures;
#[cfg(test)]
mod repo_doc_budget;
#[cfg(feature = "c_abi")]
mod craft_tool_group_info;
#[cfg(feature = "c_abi")]
mod craft_tool_info;
mod crypto;
#[cfg(feature = "c_abi")]
mod dye_color_group_info;
#[cfg(feature = "c_abi")]
mod faction_info;
#[cfg(feature = "c_abi")]
mod faction_node_info;
#[cfg(feature = "c_abi")]
mod faction_relation_group_info;
#[cfg(feature = "c_abi")]
mod faction_spawn_data_info;
#[cfg(feature = "c_abi")]
mod game_advice_group_info;
#[cfg(feature = "c_abi")]
mod game_advice_info;
#[cfg(feature = "c_abi")]
mod gameplay_variable_info;
#[cfg(feature = "c_abi")]
mod gimmick_info;
#[cfg(feature = "c_abi")]
mod global_game_event_group_info;
#[cfg(feature = "c_abi")]
mod global_game_event_info;
#[cfg(feature = "c_abi")]
mod house_info;
#[cfg(feature = "c_abi")]
mod item_group_info;
mod item_info;
#[cfg(feature = "c_abi")]
mod knowledge_info;
#[cfg(feature = "c_abi")]
mod mercenary_info;
#[cfg(any(feature = "c_abi", feature = "python"))]
mod mission_info;
#[cfg(feature = "c_abi")]
mod part_prefab_dye_slot_info;
#[cfg(feature = "c_abi")]
mod part_prefab_dye_texture_pallete_info;
#[cfg(feature = "python")]
mod python;
#[cfg(feature = "c_abi")]
mod quest_gauge_info;
#[cfg(feature = "c_abi")]
mod quest_info;
#[cfg(feature = "c_abi")]
mod region_info;
#[cfg(feature = "c_abi")]
mod reserve_slot_info;
#[cfg(feature = "c_abi")]
mod royal_supply_info;
mod save;
mod skill_info;
#[cfg(feature = "c_abi")]
mod stage_info;
#[cfg(feature = "c_abi")]
mod store_info;
mod string_info;
#[cfg(feature = "c_abi")]
mod sub_level_info;
#[cfg(feature = "c_abi")]
mod trigger_region_info;
#[cfg(feature = "python")]
pub(crate) mod python_traits;

#[cfg(feature = "c_abi")]
mod c_abi;

#[cfg(feature = "python")]
use pyo3::prelude::*;

#[cfg(feature = "python")]
#[pymodule]
pub fn crimson_rs(m: &Bound<'_, PyModule>) -> PyResult<()> {
    python::register(m)
}

#[cfg(test)]
mod tests {
    use crate::binary::gamedata_layout;
    use crate::binary::BinaryRead;
    use crate::binary::BinaryWrite;
    use crate::binary::paloc::LocalizationFile;
    use crate::binary::pamt::PackMeta;
    use crate::binary::papgt::PackGroupTreeMeta;
    use crate::item_info::ItemInfo;

    // The install the live tests read: `CRIMSON_GAME_ROOT`, else the
    // maintainer's default path (`gamedata_layout::game_root`). Tests skip
    // gracefully if the files aren't present (CI / fresh machines).
    fn game_dir() -> std::path::PathBuf {
        gamedata_layout::game_root()
    }
    // PAPGT / PAMT in the live game install (used by the parse / roundtrip
    // tests below). meta/0.papgt is the global descriptor; any group's
    // 0.pamt works for the parse path — 0019 ships in every region.
    fn papgt_path() -> std::path::PathBuf {
        game_dir().join("meta").join("0.papgt")
    }
    fn pamt_path() -> std::path::PathBuf {
        game_dir().join("0019").join("0.pamt")
    }

    /// Read a file, or print a skip notice and return `None` so tests can
    /// `let Some(data) = ... else { return };` instead of panicking.
    fn try_read(path: std::path::PathBuf, label: &str) -> Option<Vec<u8>> {
        match std::fs::read(&path) {
            Ok(data) => Some(data),
            Err(e) => {
                eprintln!("skipping: {label} not found at {}: {e}", path.display());
                None
            }
        }
    }

    #[test]
    fn test_full_roundtrip() {
        // The live install's table, not a local export, so the round-trip
        // runs on the version that is installed.
        let Some(data) = gamedata_layout::extract_bin(&gamedata_layout::body("iteminfo")) else {
            return;
        };
        let mut offset = 0;
        let mut items = Vec::new();
        while offset < data.len() {
            items.push(ItemInfo::read_from(&data, &mut offset).unwrap());
        }
        assert_eq!(offset, data.len(), "did not consume all bytes");

        let mut out = Vec::with_capacity(data.len());
        for item in &items {
            item.write_to(&mut out).unwrap();
        }
        assert_eq!(out.len(), data.len(), "size mismatch");
        assert_eq!(out, data, "roundtrip bytes mismatch");
    }

    #[test]
    fn test_papgt_parse() {
        let Some(data) = try_read(papgt_path(), "papgt") else {
            return;
        };
        let papgt = PackGroupTreeMeta::parse(&data).unwrap();
        println!("PAPGT: {} entries", papgt.entries.len());
        for entry in &papgt.entries {
            println!(
                "  group={}, optional={}, language={:#06x}, checksum={:#010x}",
                entry.group_name,
                entry.entry.is_optional,
                entry.entry.language.0,
                entry.entry.pack_meta_checksum,
            );
        }
        assert!(!papgt.entries.is_empty(), "should have entries");
    }

    #[test]
    fn test_papgt_roundtrip() {
        let Some(data) = try_read(papgt_path(), "papgt") else {
            return;
        };
        let papgt = PackGroupTreeMeta::parse(&data).unwrap();
        println!("PAPGT: {} entries", papgt.entries.len());
        let written = papgt.to_bytes().unwrap();
        assert_eq!(written.len(), data.len(), "papgt roundtrip size mismatch");
        assert_eq!(written, data, "papgt roundtrip bytes mismatch");
    }

    #[test]
    fn test_pamt_parse() {
        let Some(data) = try_read(pamt_path(), "pamt") else {
            return;
        };
        let pamt = PackMeta::parse(&data, None).unwrap();
        println!(
            "PAMT: {} chunks, {} directories",
            pamt.chunks.len(),
            pamt.directories.len()
        );
        for dir in &pamt.directories {
            println!("  dir={}, {} files", dir.path, dir.files.len());
            for f in dir.files.iter().take(3) {
                println!(
                    "    file={}, compressed={}, uncompressed={}, chunk_id={}",
                    f.name, f.file.compressed_size, f.file.uncompressed_size, f.file.chunk_id
                );
            }
        }
        assert!(!pamt.directories.is_empty(), "should have directories");
    }

    #[test]
    fn test_pamt_roundtrip() {
        let Some(data) = try_read(pamt_path(), "pamt") else {
            return;
        };
        let pamt = PackMeta::parse(&data, None).unwrap();
        let written = pamt.to_bytes().unwrap();
        assert_eq!(written.len(), data.len(), "pamt roundtrip size mismatch");
        assert_eq!(written, data, "pamt roundtrip bytes mismatch");
    }

    fn extract_paloc_data() -> Option<Vec<u8>> {
        extract_paloc_from_archive("0020", "eng")
    }

    /// Returns `None` (with a skip notice on stderr) if the game install
    /// isn't present so tests can fall through gracefully.
    fn extract_paloc_from_archive(group: &str, lang: &str) -> Option<Vec<u8>> {
        let data = gamedata_layout::paloc_bytes(group, lang);
        if data.is_none() {
            eprintln!("skipping: no {lang} paloc in group {group} of {}", game_dir().display());
        }
        data
    }

    #[test]
    fn test_paloc_parse() {
        let Some(data) = extract_paloc_data() else {
            return;
        };
        let paloc = LocalizationFile::parse(&data).unwrap();
        println!("PALOC: {} entries", paloc.entries.len());
        for entry in paloc.entries.iter().take(5) {
            println!(
                "  id={}, key={}, value={}",
                entry.unk_id,
                entry.string_key.data,
                &entry.string_value.data[..entry.string_value.data.len().min(80)],
            );
        }
        assert!(!paloc.entries.is_empty(), "should have entries");
    }

    #[test]
    fn test_paloc_roundtrip() {
        roundtrip_paloc_files("0020", "eng");
    }

    /// Roundtrip every paloc file of one language **as it sits on disk**.
    /// Pre-2.01 that is one blob; 2.01+ it is one file per namespace, and
    /// each has to come back byte-identical on its own — the merged blob
    /// `gamedata_layout::paloc_bytes` builds is a re-serialisation, so
    /// checking that instead would only prove self-consistency.
    ///
    /// From 2.03 each file is an LZ4 container. Its entry list must still
    /// roundtrip byte-identically, and re-wrapping must give back the same
    /// entry list; the compressed bytes themselves are not compared, since
    /// lz4_flex is not the game's compressor (see `binary::paloc`).
    fn roundtrip_paloc_files(group: &str, lang: &str) {
        use crate::binary::paloc::{is_wrapped, unwrap_container, wrap_container};

        let Some(blobs) = gamedata_layout::paloc_blobs(group, lang) else {
            eprintln!("skipping: no {lang} paloc in group {group} of {}", game_dir().display());
            return;
        };
        assert!(!blobs.is_empty());
        for (name, data) in blobs {
            let body = unwrap_container(&data)
                .unwrap_or_else(|e| panic!("{name}: container: {e}"));
            let paloc = LocalizationFile::parse(&body)
                .unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
            let written = paloc.to_bytes().unwrap();
            assert_eq!(written.len(), body.len(), "{name}: roundtrip size mismatch");
            assert_eq!(written, *body, "{name}: roundtrip bytes mismatch");
            if is_wrapped(&data) {
                let rewrapped = wrap_container(&written).unwrap();
                assert_eq!(
                    *unwrap_container(&rewrapped).unwrap(),
                    *body,
                    "{name}: re-wrapped container does not unwrap to the same entry list"
                );
            }
        }
    }

    #[test]
    fn test_paloc_kor_parse() {
        let Some(data) = extract_paloc_from_archive("0019", "kor")
        else {
            return;
        };
        let paloc = LocalizationFile::parse(&data).unwrap();
        println!("PALOC KOR: {} entries", paloc.entries.len());
        for entry in paloc.entries.iter().take(5) {
            let preview: String = entry.string_value.data.chars().take(40).collect();
            println!(
                "  id={}, key={}, value={}",
                entry.unk_id, entry.string_key.data, preview,
            );
        }
        assert!(!paloc.entries.is_empty(), "should have entries");
    }

    #[test]
    fn test_skill_roundtrip_1_05() {
        let Some(pabgh) = gamedata_layout::extract_bin(&gamedata_layout::header("skill")) else {
            return;
        };
        let Some(pabgb) = gamedata_layout::extract_bin(&gamedata_layout::body("skill")) else {
            return;
        };
        let (fallback, total) = run_skill_roundtrip("live game install", &pabgh, &pabgb);
        // The raw fallback keeps an entry's bytes but drops its buff fields,
        // so a schema drift inside `BuffData` still round-trips and every
        // other test stays green. A parser that matches the patch leaves
        // about 14% of entries on the fallback; fail past 20%.
        assert!(
            fallback * 5 <= total,
            "skill raw fallback on {fallback} of {total} entries (over 20%): BuffData drift?"
        );
    }

    /// The post-buff validator that the skill boundary probe relies on caps
    /// every list and `dev_*` string. Real data past a cap makes the whole
    /// table fail to load, so this fails while the largest value is still
    /// under half the cap, leaving a patch's growth room to be noticed first.
    #[test]
    fn skill_post_buff_stays_under_half_the_validator_caps() {
        use crate::skill_info::SkillData;
        use crate::skill_info::post_buff::{POST_BUFF_LIST_CAP, POST_BUFF_TEXT_CAP};
        let Some(pabgh) = gamedata_layout::extract_bin(&gamedata_layout::header("skill")) else {
            return;
        };
        let Some(pabgb) = gamedata_layout::extract_bin(&gamedata_layout::body("skill")) else {
            return;
        };
        let data = SkillData::parse(&pabgh, &pabgb).unwrap();
        let mut list = 0usize;
        let mut text = 0usize;
        for e in &data.entries {
            let p = &e.post_buff;
            list = list
                .max(p.usable_character_info_list.len())
                .max(p.usable_condition.len())
                .max(p.use_resource_stat_list.len())
                .max(p.use_resource_item_list.len())
                .max(p.use_driver_resource_stat_list.len())
                .max(p.reserve_slot_info_list.len())
                .max(p.skill_group_key_list.len());
            text = text.max(p.dev_skill_name.len()).max(p.dev_skill_desc.len());
        }
        println!("skill post-buff maxima: list {list} (cap {POST_BUFF_LIST_CAP}), text {text} B (cap {POST_BUFF_TEXT_CAP})");
        assert!(list * 2 <= POST_BUFF_LIST_CAP as usize, "a post-buff list has {list} elements: raise the validator cap");
        assert!(text * 2 <= POST_BUFF_TEXT_CAP as usize, "a dev_* string has {text} bytes: raise the validator cap");
    }

    /// Per-entry skill diagnostic. `SkillData::parse` aborts on the first
    /// bad entry, which tells you nothing about how widespread a new
    /// patch's drift is. This walks every entry independently and reports
    /// which ones fail, so a new-patch failure can be classified as "one
    /// odd new skill" vs "systematic schema drift" before any RE starts.
    ///
    /// Run with:
    ///   cargo test --lib _probe_skill_entry_failures -- --ignored --nocapture
    #[test]
    #[ignore]
    fn _probe_skill_entry_failures() {
        use crate::skill_info::{SkillData, probe_entry_failures};
        let Some(pabgh) = gamedata_layout::extract_bin(&gamedata_layout::header("skill")) else {
            eprintln!("skipping: live install not found");
            return;
        };
        let Some(pabgb) = gamedata_layout::extract_bin(&gamedata_layout::body("skill")) else {
            return;
        };
        let report = probe_entry_failures(&pabgh, &pabgb)
            .unwrap_or_else(|e| panic!("index/format probe failed: {e}"));
        println!(
            "skill entries: {} total, {} ok, {} failed",
            report.total,
            report.total - report.failures.len(),
            report.failures.len()
        );
        for (i, key, msg) in report.failures.iter().take(40) {
            println!("  entry {i} (key={key}): {msg}");
        }
        // Whole-file parse for comparison (may fail; informational only).
        match SkillData::parse(&pabgh, &pabgb) {
            Ok(d) => println!("SkillData::parse OK, format={:?}", d.format),
            Err(e) => println!("SkillData::parse FAILED: {e}"),
        }
    }

    /// Skill round-trip on the versions in the parser's 2.04+ entry layout,
    /// from the game-data fixtures in `crimson-rs-private` (`gamedata/<ver>/`,
    /// see `test_fixtures::gamedata_dir`): 2.04 (= 2.04.08), 2.05.01 (= 2.05)
    /// and 2.06. Skips a version whose fixture is missing.
    #[test]
    fn test_skill_roundtrip_cross_version() {
        for version in ["2.04", "2.05.01", "2.06"] {
            let (Some(pabgh), Some(pabgb)) = (
                crate::test_fixtures::gamedata(&format!("{version}/skill.staticinfoheader")),
                crate::test_fixtures::gamedata(&format!("{version}/skill.staticinfobody")),
            ) else {
                continue;
            };
            let (fallback, total) = run_skill_roundtrip(version, &pabgh, &pabgb);
            assert!(fallback * 5 <= total, "skill {version}: raw fallback on {fallback} of {total} entries");
        }
    }

    /// Parse, write back, compare bytes. Returns `(raw fallback entries, entries)`.
    fn run_skill_roundtrip(label: &str, pabgh: &[u8], pabgb: &[u8]) -> (usize, usize) {
        use crate::skill_info::SkillData;
        let parsed = SkillData::parse(pabgh, pabgb)
            .unwrap_or_else(|e| panic!("{}: parse failed: {}", label, e));
        let raw_fallback_count = parsed
            .entries
            .iter()
            .filter(|e| e.buff_raw_fallback.is_some())
            .count();
        println!(
            "skill {}: {} entries (raw fallback={}), format={:?}",
            label,
            parsed.entries.len(),
            raw_fallback_count,
            parsed.format
        );
        let (h, b) = parsed
            .write()
            .unwrap_or_else(|e| panic!("{}: write failed: {}", label, e));
        assert_eq!(h.len(), pabgh.len(), "{}: pabgh size mismatch", label);
        assert_eq!(b.len(), pabgb.len(), "{}: pabgb size mismatch", label);
        assert_eq!(h, pabgh, "{}: pabgh bytes mismatch", label);
        assert_eq!(b, pabgb, "{}: pabgb bytes mismatch", label);
        (raw_fallback_count, parsed.entries.len())
    }

    #[test]
    fn test_paloc_kor_roundtrip() {
        roundtrip_paloc_files("0019", "kor");
    }

    #[test]
    fn test_game_dir_papgt_pamt_checksums() {
        use crate::crypto::checksum;

        let papgt_path = game_dir().join("meta/0.papgt");
        let papgt_data = match std::fs::read(&papgt_path) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("skipping: cannot read {}: {}", papgt_path.display(), e);
                return;
            }
        };
        let papgt = PackGroupTreeMeta::parse(&papgt_data).unwrap();

        println!(
            "Validating {} PAPGT entries against game directory...",
            papgt.entries.len()
        );

        let mut validated = 0;
        let mut skipped = 0;
        for entry in &papgt.entries {
            let pamt_path = game_dir().join(&entry.group_name).join("0.pamt");

            if !pamt_path.exists() {
                println!("  SKIP group={} (no 0.pamt found)", entry.group_name);
                skipped += 1;
                continue;
            }

            let pamt_data = std::fs::read(&pamt_path)
                .unwrap_or_else(|e| panic!("cannot read {}: {}", pamt_path.display(), e));

            // Compute checksum of entire pamt file data after header (8 bytes header)
            // The PAPGT stores pack_meta_checksum which is validated against post-header data
            let pamt_header_size = 4 + 2 + 2 + 1 + 3; // checksum + count + unknown0 + encrypt_info
            let post_header = &pamt_data[pamt_header_size..];
            let computed = checksum::calculate_checksum(post_header);

            assert_eq!(
                computed, entry.entry.pack_meta_checksum,
                "Checksum mismatch for group={}: computed={:#010x}, papgt expected={:#010x}",
                entry.group_name, computed, entry.entry.pack_meta_checksum,
            );

            // Also verify full parse with the expected CRC succeeds
            PackMeta::parse(&pamt_data, Some(entry.entry.pack_meta_checksum))
                .unwrap_or_else(|e| panic!("parse failed for group={}: {}", entry.group_name, e));

            println!(
                "  OK   group={}, checksum={:#010x}",
                entry.group_name, computed
            );
            validated += 1;
        }

        println!("Validated: {}, Skipped: {}", validated, skipped);
        assert!(
            validated > 0,
            "should have validated at least one pamt file"
        );
    }

    // ── Save file tests ────────────────────────────────────────────────────
    //
    // Save tests dynamically discover a save.save under
    // %LOCALAPPDATA%\Pearl Abyss\CD\save\<UserID>\slot*\, because the user
    // ID and slot numbers both vary per machine. Tests skip cleanly if no
    // save is found.

    fn try_find_save() -> Option<(std::path::PathBuf, Vec<u8>)> {
        let Some(path) = crate::test_fixtures::newest_live_save() else {
            eprintln!("skipping save tests: no live save under %LOCALAPPDATA%");
            return None;
        };
        let data = std::fs::read(&path).ok()?;
        Some((path, data))
    }

    #[test]
    fn test_save_parse() {
        use crate::save::Save;
        let Some((path, data)) = try_find_save() else {
            return;
        };
        let save = Save::parse(&data).unwrap_or_else(|e| {
            panic!("parse failed for {}: {}", path.display(), e);
        });
        println!(
            "save: {} | version={} flags={:#06x} payload={} uncompressed={} hmac_ok={}",
            path.display(),
            save.header.version(),
            save.header.flags(),
            save.header.payload_size(),
            save.header.uncompressed_size(),
            save.hmac_ok,
        );
        assert_eq!(save.header.as_bytes().len(), 0x80);
        assert!(save.hmac_ok, "HMAC verification failed");
        assert_eq!(
            save.body.len() as u32,
            save.header.uncompressed_size(),
            "decompressed body size must match header field"
        );
    }

    #[test]
    fn test_save_write_parse_roundtrip() {
        // Decode-roundtrip: parse a save, write it back with the original
        // nonce, parse the result, and check that the *bodies* match.
        //
        // We can't guarantee byte-identical output bytes for the on-disk
        // file because lz4_flex uses the standard LZ4 algorithm and the
        // game-shipped saves were written with LZ4 high-compression mode;
        // the compressed lengths will differ. But the format is correct iff
        // we can decode our own output back to the same body.
        use crate::save::Save;
        let Some((_, data)) = try_find_save() else {
            return;
        };
        let original = Save::parse(&data).unwrap();
        let nonce = original.header.nonce();
        let written = original.write_with_nonce(nonce).unwrap();

        let round = Save::parse(&written).unwrap();
        assert!(round.hmac_ok, "roundtripped save fails HMAC");
        assert_eq!(round.body, original.body, "body changed across roundtrip");
        assert_eq!(
            round.header.version(),
            original.header.version(),
            "version drift"
        );
        assert_eq!(
            round.header.uncompressed_size(),
            original.header.uncompressed_size(),
            "uncomp_size drift"
        );
    }

    #[test]
    fn test_save_body_parse() {
        // Parse the decompressed body's schema + TOC and sanity-check shape.
        use crate::save::{Body, Save};
        let Some((path, data)) = try_find_save() else {
            return;
        };
        let save = Save::parse(&data).unwrap();
        let body = Body::parse(&save.body).unwrap_or_else(|e| {
            panic!("body parse failed for {}: {}", path.display(), e);
        });

        println!(
            "body: {} | types={} root='{}' schema_end={} toc_count={} stream_size={}",
            path.display(),
            body.schema.type_count,
            body.schema.root_type,
            body.schema.schema_end,
            body.toc.toc_count,
            body.toc.stream_size,
        );

        assert!(body.schema.type_count > 0, "schema should have types");
        assert_eq!(
            body.schema.types.len(),
            body.schema.type_count as usize,
            "schema type_count and types.len disagree"
        );
        assert!(body.toc.toc_count > 0, "TOC should have entries");

        // Spot-check class index validity — TOC entries should mostly
        // (allow a few out-of-range stragglers per Python's tolerance).
        let in_range = body
            .toc
            .entries
            .iter()
            .filter(|e| (e.class_index as usize) < body.schema.types.len())
            .count();
        assert!(
            in_range as f64 / body.toc.entries.len() as f64 > 0.9,
            "expected >90% of TOC entries to point at valid class indices"
        );

        // Print the first few types + entries so a regression in layout
        // surfaces visually when this runs with --nocapture.
        for t in body.schema.types.iter().take(5) {
            println!("  type[{}] {} ({} fields)", t.index, t.name, t.fields.len());
        }
        for e in body.toc.entries.iter().take(5) {
            let class_name = body
                .schema
                .types
                .get(e.class_index as usize)
                .map(|t| t.name.as_str())
                .unwrap_or("<unknown>");
            println!(
                "  toc[{:3}] class={} '{}' offset={} size={}",
                e.index, e.class_index, class_name, e.data_offset, e.data_size,
            );
        }
    }

    #[test]
    fn test_save_body_decode_all_blocks() {
        // Run the per-object field decoder against every TOC entry in a
        // live save. Asserts shape sanity (>90% of the TOC entries
        // produce a decoded block) and prints a brief decode-quality
        // summary — bytes decoded vs bytes left in undecoded_ranges.
        use crate::save::{Body, FieldKind, Save};
        let Some((path, data)) = try_find_save() else {
            return;
        };
        let save = Save::parse(&data).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let blocks = body.decode_blocks(&save.body);

        assert!(
            blocks.len() as f64 / body.toc.entries.len() as f64 > 0.9,
            "expected >90% of TOC entries to decode into blocks; got {} of {}",
            blocks.len(),
            body.toc.entries.len(),
        );

        // Aggregate decode quality.
        let mut total_block_bytes: usize = 0;
        let mut total_undecoded: usize = 0;
        let mut total_present_fields: usize = 0;
        let mut total_decoded_fields: usize = 0;
        let mut trailing_pad_blocks: usize = 0;
        let mut classes_with_undecoded: std::collections::BTreeMap<&str, usize> =
            std::collections::BTreeMap::new();
        for block in &blocks {
            total_block_bytes += block.data_size as usize;
            for (s, e) in &block.undecoded_ranges {
                total_undecoded += e - s;
            }
            if !block.trailing_pad.is_empty() {
                trailing_pad_blocks += 1;
            }
            if !block.undecoded_ranges.is_empty() {
                *classes_with_undecoded.entry(block.class_name.as_str()).or_default() += 1;
            }
            for f in &block.fields {
                if f.present {
                    total_present_fields += 1;
                    if f.kind != FieldKind::Unknown && f.kind != FieldKind::Absent {
                        total_decoded_fields += 1;
                    }
                }
            }
        }
        let decode_ratio = total_decoded_fields as f64 / total_present_fields as f64;
        let undecoded_ratio = total_undecoded as f64 / total_block_bytes as f64;
        println!(
            "decode_all: {} blocks | fields: {}/{} decoded ({:.1}%) | undecoded bytes: {}/{} ({:.2}%) | trailing_pad on {} blocks",
            blocks.len(),
            total_decoded_fields,
            total_present_fields,
            decode_ratio * 100.0,
            total_undecoded,
            total_block_bytes,
            undecoded_ratio * 100.0,
            trailing_pad_blocks,
        );
        if !classes_with_undecoded.is_empty() {
            let mut by_count: Vec<_> = classes_with_undecoded.iter().collect();
            by_count.sort_by(|a, b| b.1.cmp(a.1));
            println!("classes with any undecoded bytes (top 10):");
            for (name, n) in by_count.iter().take(10) {
                println!("  {n:>5}  {name}");
            }
        }

        // Hard invariant: against every live and fixture save, every byte of
        // every block must be accounted for — either decoded into a
        // typed field or captured as a `trailing_pad`. A regression
        // here means a format detail has drifted.
        assert_eq!(
            total_undecoded, 0,
            "expected zero undecoded bytes against the live save"
        );
        // And every present field must end up with a concrete kind.
        assert_eq!(
            total_decoded_fields, total_present_fields,
            "expected every present field to decode (no Unknown)"
        );
        let _ = path;
    }

    /// Every live save decodes under the engine's absence-marker rule.
    ///
    /// The engine writes one `0x01` byte for every ABSENT dynamic array
    /// (`meta_kind` 3) and object list (6 / 7), and nothing for other absent
    /// fields; present arrays and lists open with a `0x00` tag and a u32
    /// count. The decoder walks every object that way first and falls back
    /// to the legacy walk only where the rule leaves a byte unexplained.
    /// Here it must never need to: the test fails if any object — top-level
    /// block, list element or locator child, at any depth — still carries an
    /// absent array/list without its marker (the fallback's signature), or
    /// if any `trailing_pad` byte is left over, since under the rule every
    /// such byte is a marker.
    ///
    /// It also checks a VALUE, which a byte-identical round-trip cannot: a
    /// walk that misses the markers reads a mercenary's `_currentHp` behind
    /// absent lists as numbers like 1,134,700,311,674,881 — its low bytes
    /// are the markers. Decoded properly, every one is a u32-range stat.
    #[test]
    fn test_save_body_absent_markers_every_live_save() {
        use crate::save::{Body, FieldValue, ObjectBlock, Save, ScalarValue};
        fn visit<'a>(block: &'a ObjectBlock, f: &mut dyn FnMut(&'a ObjectBlock)) {
            f(block);
            for field in &block.fields {
                match &field.value {
                    FieldValue::Locator { child: Some(c), .. } => visit(c, f),
                    FieldValue::ObjectList { elements, .. } => {
                        for e in elements {
                            visit(e, f);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Live saves plus the fixture saves in crimson-rs-private (1.09, 1.10
        // and the 1.10 length-change set), so the rule is also held on older
        // patches and wherever the fixtures are present but no game is
        // installed.
        let mut saves = collect_all_saves();
        for rel in [
            "1.09/save.save",
            "1.10/save.save",
            "1.10/broken_save_after_length_change/base_sample/save.save",
            "1.10/broken_save_after_length_change/add_2_sugar_in_game/save.save",
            "1.10/broken_save_after_length_change/use_editor_add_sugar/save.save",
        ] {
            if let Some(data) = crate::test_fixtures::save(rel) {
                saves.push((crate::test_fixtures::saves_dir().join(rel), data));
            }
        }
        if saves.is_empty() {
            eprintln!("skipping absent-marker check: no saves found");
            return;
        }
        for (path, data) in &saves {
            let save = Save::parse(data).unwrap();
            let body = Body::parse(&save.body).unwrap();
            let blocks = body.decode_blocks(&save.body);

            let mut objects = 0usize;
            let mut markers = 0usize;
            let mut pad_bytes = 0usize;
            let mut prefix_bytes = 0usize;
            let mut odd_prefixes = 0usize;
            let mut fallback: Vec<String> = Vec::new();
            let mut bad_hp: Vec<u64> = Vec::new();
            for block in &blocks {
                visit(block, &mut |obj| {
                    objects += 1;
                    pad_bytes += obj.trailing_pad.len();
                    for f in &obj.fields {
                        if let FieldValue::Locator { wrapper_prefix, .. } = &f.value {
                            prefix_bytes += wrapper_prefix.len();
                            if !matches!(wrapper_prefix.as_slice(), [] | [1]) {
                                odd_prefixes += 1;
                            }
                        }
                        if f.present || !matches!(f.meta_kind, 3 | 6 | 7) {
                            continue;
                        }
                        if f.absent_marker {
                            markers += 1;
                        } else if fallback.len() < 10 {
                            fallback.push(format!("{}.{}", obj.class_name, f.name));
                        }
                    }
                    if obj.class_name == "MercenarySaveData" {
                        for f in &obj.fields {
                            if f.name == "_currentHp"
                                && let FieldValue::Scalar(ScalarValue::U64(hp)) = f.value
                                && hp > u32::MAX as u64
                            {
                                bad_hp.push(hp);
                            }
                        }
                    }
                });
            }
            println!(
                "{}: {objects} objects, {markers} absence markers, {pad_bytes} trailing_pad bytes, {prefix_bytes} wrapper_prefix bytes",
                path.display()
            );
            assert!(
                fallback.is_empty(),
                "{}: absent arrays/lists decoded without their 0x01 marker (legacy fallback): {fallback:?}",
                path.display()
            );
            assert_eq!(pad_bytes, 0, "{}: trailing_pad bytes left over", path.display());
            // The encoder refuses any other prefix, which could hide an offset.
            assert_eq!(odd_prefixes, 0, "{}: a wrapper_prefix other than empty or 01", path.display());
            assert!(
                bad_hp.is_empty(),
                "{}: implausible MercenarySaveData._currentHp (misaligned read?): {bad_hp:?}",
                path.display()
            );
        }
    }

    /// Per-class `trailing_pad` census over every live save, oldest first,
    /// printed as a `pad/blocks` matrix. `test_save_body_decode_all_blocks`
    /// prints only the total, and that total moves with save *content*
    /// (`FieldNPCSaveData` alone swings by a handful between saves), so when
    /// it shifts on a new patch, compare a pre-patch save with a post-patch
    /// re-save of the same playthrough here before suspecting a new trailing
    /// field: real drift shows up as a class that pads in the new save and
    /// never did before.
    #[test]
    #[ignore]
    fn _probe_save_trailing_pad_census() {
        use crate::save::{Body, Save};
        use std::collections::{BTreeMap, BTreeSet};
        type PerClass = BTreeMap<String, (usize, usize)>;
        let mut saves: Vec<(std::time::SystemTime, String, PerClass)> = Vec::new();
        for (path, data) in collect_all_saves() {
            let Ok(save) = Save::parse(&data) else {
                continue;
            };
            let Ok(body) = Body::parse(&save.body) else {
                continue;
            };
            let mut per = PerClass::new();
            for b in body.decode_blocks(&save.body) {
                let e = per.entry(b.class_name.clone()).or_default();
                e.0 += 1;
                if !b.trailing_pad.is_empty() {
                    e.1 += 1;
                }
            }
            let mtime = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            let slot = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            saves.push((mtime, slot, per));
        }
        saves.sort_by_key(|s| s.0);
        let padded: BTreeSet<&String> = saves
            .iter()
            .flat_map(|(_, _, per)| per.iter().filter(|(_, v)| v.1 > 0).map(|(k, _)| k))
            .collect();
        print!("{:<44}", "class \\ slot (pad/blocks)");
        for (_, slot, _) in &saves {
            print!(" {slot:>9}");
        }
        println!();
        print!("{:<44}", "TOTAL");
        for (_, _, per) in &saves {
            let p: usize = per.values().map(|v| v.1).sum();
            let n: usize = per.values().map(|v| v.0).sum();
            print!(" {:>9}", format!("{p}/{n}"));
        }
        println!();
        for c in padded {
            print!("{c:<44}");
            for (_, _, per) in &saves {
                let (n, p) = per.get(c).copied().unwrap_or((0, 0));
                print!(" {:>9}", format!("{p}/{n}"));
            }
            println!();
        }
    }

    /// Walk every save.save under %LOCALAPPDATA%\Pearl Abyss\CD\save\<UserID>\
    /// (slot0..slot199). Returns `(path, file_bytes)` for each one found.
    /// Empty if no install / saves present.
    fn collect_all_saves() -> Vec<(std::path::PathBuf, Vec<u8>)> {
        use std::path::PathBuf;
        let Some(local) = std::env::var_os("LOCALAPPDATA") else {
            return Vec::new();
        };
        let save_root = PathBuf::from(local).join("Pearl Abyss/CD/save");
        let Ok(users) = std::fs::read_dir(&save_root) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for user in users.flatten() {
            let user_path = user.path();
            if !user_path.is_dir() {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&user_path) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                if !name_str.starts_with("slot") {
                    continue;
                }
                let save_path = entry.path().join("save.save");
                if let Ok(data) = std::fs::read(&save_path) {
                    out.push((save_path, data));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// [`collect_all_saves`] plus every `save.save` in the private fixtures
    /// (`test_fixtures::saves_dir`), so the encoder round-trips also run where
    /// the fixtures are present and no game is installed.
    fn collect_saves_with_fixtures() -> Vec<(std::path::PathBuf, Vec<u8>)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.file_name().is_some_and(|n| n == "save.save")
                    && let Ok(data) = std::fs::read(&p)
                {
                    out.push((p, data));
                }
            }
        }
        let mut out = collect_all_saves();
        let mut fixtures = Vec::new();
        walk(&crate::test_fixtures::saves_dir(), &mut fixtures);
        fixtures.sort_by(|a, b| a.0.cmp(&b.0));
        out.extend(fixtures);
        out
    }

    /// Walk a decoded ObjectBlock tree looking for the smallest sub-element
    /// whose stored `data_offset..data_offset+data_size` range straddles the
    /// given body offset. Useful for narrowing down a roundtrip failure.
    fn find_element_at_offset<'a>(
        block: &'a crate::save::ObjectBlock,
        path: &str,
        target_offset: usize,
    ) -> Option<(String, &'a crate::save::ObjectBlock)> {
        use crate::save::FieldValue;
        for field in &block.fields {
            match &field.value {
                FieldValue::ObjectList { elements, .. } => {
                    for (i, el) in elements.iter().enumerate() {
                        let s = el.data_offset as usize;
                        let e = s + el.data_size as usize;
                        if (s..e).contains(&target_offset) {
                            let sub_path = format!("{path}.{}[{}]", field.name, i);
                            return find_element_at_offset(el, &sub_path, target_offset)
                                .or(Some((sub_path, el)));
                        }
                    }
                }
                FieldValue::Locator { child: Some(c), .. } => {
                    let s = c.data_offset as usize;
                    let e = s + c.data_size as usize;
                    if (s..e).contains(&target_offset) {
                        let sub_path = format!("{path}.{}<child>", field.name);
                        return find_element_at_offset(c, &sub_path, target_offset)
                            .or(Some((sub_path, c)));
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Per-block size + structural round-trip: for every top-level TOC
    /// block, encode it standalone and check the byte count matches
    /// the original.
    ///
    /// This test checks sizes only. Byte identity of a no-op re-encode is
    /// asserted by the byte-identity round-trip tests on the saves they
    /// read; `test_save_body_full_roundtrip` checks that the encoder is
    /// idempotent on every save.
    #[test]
    fn test_save_body_block_roundtrip_per_block() {
        use crate::save::{Body, Save, encode_top_level_block};
        let saves = collect_saves_with_fixtures();
        if saves.is_empty() {
            eprintln!("skipping per-block roundtrip: no saves found");
            return;
        }
        let mut total_blocks = 0usize;
        for (path, data) in &saves {
            let save = Save::parse(data).unwrap();
            let body = Body::parse(&save.body).unwrap();
            let blocks = body.decode_blocks(&save.body);
            total_blocks += blocks.len();
            for block in &blocks {
                let start = block.data_offset as usize;
                let end = start + block.data_size as usize;
                let original = &save.body[start..end];
                let encoded = encode_top_level_block(block, block.data_offset).unwrap_or_else(|e| {
                    panic!(
                        "{}: encode failed for block toc_idx?? class={} ({}): {}",
                        path.display(),
                        block.class_name,
                        block.class_index,
                        e
                    )
                });
                // Size invariant: encoder must produce the same number
                // of bytes the original block occupied. Byte identity
                // is asserted by other tests (see the docstring above).
                if encoded.len() != original.len() {
                    let _ = original; // keep `original` in scope for the
                                       // diagnostic block that follows.
                    let first_diff = original
                        .iter()
                        .zip(encoded.iter())
                        .position(|(a, b)| a != b)
                        .unwrap_or(original.len().min(encoded.len()));
                    // Locate the smallest sub-element that contains the
                    // diff offset, so failures pinpoint a specific element.
                    let body_diff_offset = start + first_diff;
                    let smallest = find_element_at_offset(
                        block,
                        &block.class_name,
                        body_diff_offset,
                    );
                    let element_info = match smallest {
                        Some((p, el)) => {
                            let mut s = format!(
                                "    smallest containing element: {p}\n      class={} data_offset={:#x} data_size={} mask_bytes={:02x?} reserved={:#x} trailing_pad_len={}",
                                el.class_name,
                                el.data_offset,
                                el.data_size,
                                el.mask_bytes,
                                el.reserved_u32,
                                el.trailing_pad.len(),
                            );
                            let el_start = el.data_offset as usize;
                            let el_end = el_start + el.data_size as usize;
                            let intra = body_diff_offset.saturating_sub(el_start);
                            s.push_str(&format!(
                                "\n      diff at intra-element offset {} ({:#x})",
                                intra, intra,
                            ));
                            s.push_str("\n      element fields:");
                            for f in &el.fields {
                                if f.start < f.end {
                                    let rs = f.start - el_start;
                                    let re = f.end - el_start;
                                    s.push_str(&format!(
                                        "\n        #{:2} {:28} kind={:14} [{:#x}..{:#x}) len={}",
                                        f.field_index, f.name, f.kind.as_str(), rs, re, re - rs,
                                    ));
                                } else if f.present {
                                    s.push_str(&format!(
                                        "\n        #{:2} {:28} kind={:14} (present, no span)",
                                        f.field_index, f.name, f.kind.as_str(),
                                    ));
                                }
                            }
                            s.push_str(&format!(
                                "\n      element original bytes: {:02x?}",
                                &save.body[el_start..el_end]
                            ));
                            s
                        }
                        None => "    (no sub-element found at diff offset)".to_string(),
                    };
                    // Walk the field tree printing each field's intra-block
                    // span so we can identify which one straddles the diff.
                    let mut field_dump = String::new();
                    let block_start = block.data_offset as usize;
                    for field in &block.fields {
                        if field.start < field.end {
                            let rel_start = field.start - block_start;
                            let rel_end = field.end - block_start;
                            field_dump.push_str(&format!(
                                "    field #{:2} {:30} kind={:14} [{:#x}..{:#x}) len={}\n",
                                field.field_index,
                                field.name,
                                field.kind.as_str(),
                                rel_start,
                                rel_end,
                                rel_end - rel_start,
                            ));
                        }
                    }
                    panic!(
                        "{}: block class={} ({}) at offset {:#x} did not round-trip\n  \
                         original len={}, encoded len={}\n  \
                         first diff at intra-block offset {} ({:#x})\n  \
                         original bytes [diff-32 .. diff+32]: {:02x?}\n  \
                         encoded  bytes [diff-32 .. diff+32]: {:02x?}\n{}\n  \
                         field map:\n{}",
                        path.display(),
                        block.class_name,
                        block.class_index,
                        start,
                        original.len(),
                        encoded.len(),
                        first_diff,
                        first_diff,
                        &original[first_diff.saturating_sub(32)..(first_diff + 32).min(original.len())],
                        &encoded[first_diff.saturating_sub(32)..(first_diff + 32).min(encoded.len())],
                        element_info,
                        field_dump,
                    );
                }
            }
            println!(
                "{}: {} blocks all round-trip ok",
                path.display(),
                blocks.len()
            );
        }
        println!("per-block roundtrip OK across {} saves, {} blocks total", saves.len(), total_blocks);
    }

    /// Full-body round-trip stability: Body::write should be IDEMPOTENT —
    /// the second write of an already-encoded body equals the first.
    ///
    /// The first write is not compared with the raw bytes here; it must
    /// keep the body length, and a second write must equal the first.
    /// The encoder writes every wrapper's `payload_offset` as its own
    /// wrapper end, which is what the game writes in the saves the
    /// byte-identity tests read; a save with any other stored offset would
    /// differ on the first write and match from the second on.
    ///
    /// This proves the encoder is a deterministic structural inverse of
    /// the decoder — the property length-changing edits need.
    #[test]
    fn test_save_body_full_roundtrip() {
        use crate::save::{Body, Save};
        let saves = collect_saves_with_fixtures();
        if saves.is_empty() {
            eprintln!("skipping full-body roundtrip: no saves found");
            return;
        }
        for (path, data) in &saves {
            let save = Save::parse(data).unwrap();
            let body = Body::parse(&save.body).unwrap();
            let blocks = body.decode_blocks(&save.body);

            // First write: not compared with raw here (see the doc comment).
            let first = body.write(&save.body, &blocks).unwrap_or_else(|e| {
                panic!("{}: body.write failed: {}", path.display(), e)
            });
            // Length must always match — encoding never grows or shrinks
            // unmodified data.
            if first.len() != save.body.len() {
                panic!(
                    "{}: body length drifted on first write: {} -> {}",
                    path.display(),
                    save.body.len(),
                    first.len(),
                );
            }

            // Re-parse the canonical output, then re-write. Should be
            // byte-identical to the first write (idempotent stability).
            let body2 = Body::parse(&first).unwrap_or_else(|e| {
                panic!("{}: re-parse of canonical body failed: {}", path.display(), e)
            });
            let blocks2 = body2.decode_blocks(&first);
            let second = body2.write(&first, &blocks2).unwrap_or_else(|e| {
                panic!("{}: body.write[2] failed: {}", path.display(), e)
            });
            if second != first {
                let first_diff = first
                    .iter()
                    .zip(second.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or(first.len().min(second.len()));
                panic!(
                    "{}: encoder is not idempotent (write[2] != write[1])\n  \
                     write[1] len={}, write[2] len={}\n  \
                     first diff at body offset {} ({:#x})",
                    path.display(),
                    first.len(),
                    second.len(),
                    first_diff,
                    first_diff,
                );
            }
            println!(
                "{}: full body round-trip ok ({} bytes; canonical {} bytes; idempotent)",
                path.display(),
                save.body.len(),
                first.len(),
            );
        }
    }

    /// The encoder must refuse a block the decoder did not fully explain,
    /// rather than return a body short by the undecoded bytes. Changing one
    /// absence-marker byte in block 7 of the 1.10 fixture leaves 809
    /// undecoded bytes. The untouched body still re-encodes byte for byte.
    #[test]
    fn test_save_encoder_refuses_undecoded_bytes() {
        let Some(bytes) = crate::test_fixtures::save("1.10/save.save") else {
            return;
        };
        let save = crate::save::Save::parse(&bytes).unwrap();
        let mut raw = save.body.clone();
        let body = crate::save::Body::parse(&raw).unwrap();
        let blocks = body.decode_blocks(&raw);
        assert_eq!(body.write(&raw, &blocks).unwrap(), raw, "no-op re-encode");

        let (bi, at) = blocks
            .iter()
            .enumerate()
            .skip(7)
            .find_map(|(i, b)| b.fields.iter().find(|f| f.absent_marker).map(|f| (i, f.start)))
            .expect("a block with an absence marker");
        raw[at] = 0x02;
        let blocks = body.decode_blocks(&raw);
        let undecoded: usize = blocks[bi].undecoded_ranges.iter().map(|(s, e)| e - s).sum();
        assert!(undecoded > 0, "the changed marker leaves undecoded bytes");
        let err = body.write(&raw, &blocks).expect_err("must refuse to drop undecoded bytes");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
    }

    /// Seven saves of one marriage (Kliff and Dalia, `CharacterKey` 4009): where
    /// the marital state and the affinity sit, that the affinity is kept twice
    /// (`FieldNPCSaveData` and `FriendlySaveData`) with the same value, that the
    /// witches' romance quests stop for the length of the marriage, and that each
    /// body re-encodes byte for byte.
    #[test]
    fn marriage_stages_fixture() {
        use crate::save::{Body, FieldValue, ObjectBlock, Save, ScalarValue};
        const DALIA: u64 = 4009;
        // The playable characters' CharacterKeys, in list order.
        const HEROES: [u64; 3] = [1, 6, 4];
        // Quest_Faction_Graymane_LoveStory_Bari / _Areciel / _Elowen.
        const WITCH_QUESTS: [u64; 3] = [1_000_854, 1_000_858, 1_000_859];

        fn num(block: &ObjectBlock, name: &str) -> Option<u64> {
            match &block.fields.iter().find(|f| f.name == name)?.value {
                FieldValue::Scalar(ScalarValue::Bool(v) | ScalarValue::U8(v)) => Some(u64::from(*v)),
                FieldValue::Scalar(ScalarValue::U32(v)) => Some(u64::from(*v)),
                FieldValue::Scalar(ScalarValue::U64(v)) => Some(*v),
                FieldValue::Scalar(ScalarValue::I64(v)) => Some(*v as u64),
                FieldValue::Scalar(v) => panic!("{name}: unexpected {v:?}"),
                _ => None,
            }
        }
        fn list<'a>(block: &'a ObjectBlock, name: &str) -> &'a [ObjectBlock] {
            match block.fields.iter().find(|f| f.name == name).map(|f| &f.value) {
                Some(FieldValue::ObjectList { elements, .. }) => elements,
                _ => &[],
            }
        }
        fn child<'a>(block: &'a ObjectBlock, name: &str) -> Option<&'a ObjectBlock> {
            match &block.fields.iter().find(|f| f.name == name)?.value {
                FieldValue::Locator { child: Some(c), .. } => Some(c),
                _ => None,
            }
        }

        // (folder, quest state, (Kliff's _maritalState, _isParty, affinity) on
        // Dalia's NPC row). A divorce clears the affinity and not `_isParty`.
        for (dir, quest_state, expected) in [
            ("1-before", 2, None),
            ("2-flirt-20", 2, Some((1, None, Some(20)))),
            ("3-affinity-95", 2, Some((1, None, Some(95)))),
            ("4-married", 3, Some((2, None, Some(100)))),
            ("5-travelling", 3, Some((2, Some(1), Some(100)))),
            ("6-divorced", 2, Some((3, Some(1), None))),
            ("7-reset-courted-again", 2, Some((1, None, Some(20)))),
        ] {
            let Some(bytes) = crate::test_fixtures::save(&format!("2.06.01/marriage/{dir}/save.save")) else {
                return;
            };
            let save = Save::parse(&bytes).unwrap();
            let body = Body::parse(&save.body).unwrap();
            let blocks = body.decode_blocks(&save.body);
            assert!(blocks.iter().all(|b| b.undecoded_ranges.is_empty()), "{dir}");
            assert!(body.write(&save.body, &blocks).unwrap() == save.body, "{dir}: no-op re-encode");

            let quests = blocks.iter().find(|b| b.class_name == "QuestSaveData").unwrap();
            for key in WITCH_QUESTS {
                let quest = list(quests, "_questStateList").iter().find(|e| num(e, "_questKey") == Some(key));
                assert_eq!(quest.and_then(|e| num(e, "_state")), Some(quest_state), "{dir}: quest {key}");
            }

            let npc = blocks
                .iter()
                .find(|b| b.class_name == "FieldNPCSaveData" && num(b, "_characterKey") == Some(DALIA));
            let friendly = blocks.iter().find(|b| b.class_name == "FriendlySaveData").unwrap();
            let trust = list(friendly, "_friendlyDataList")
                .iter()
                .find(|e| num(e, "_characterKey") == Some(DALIA))
                .and_then(|e| num(child(e, "_levelData")?, "_exp"));
            assert_eq!(trust, Some(100), "{dir}: trust");
            let shared = |hero: usize| {
                list(&list(friendly, "_playAbleAffinityDataList")[hero], "_affinityDataList")
                    .iter()
                    .find(|e| num(e, "_characterKey") == Some(DALIA))
                    .and_then(|e| num(child(e, "_levelData")?, "_exp"))
            };
            assert_eq!(list(friendly, "_playAbleAffinityDataList").len(), 3, "{dir}");

            let Some((state, party, affinity)) = expected else {
                assert!(npc.is_none(), "{dir}: Dalia has no FieldNPCSaveData before the first flirt");
                assert_eq!(shared(0), None, "{dir}");
                continue;
            };
            let npc = npc.unwrap_or_else(|| panic!("{dir}: no FieldNPCSaveData for Dalia"));
            assert_eq!(num(child(npc, "_friendly").unwrap(), "_exp"), Some(100), "{dir}: NPC trust");
            let marital = list(npc, "_npcMaritialStateDataList");
            let heroes: Vec<_> = marital.iter().filter_map(|e| num(e, "_playableCharacterKey")).collect();
            assert_eq!(heroes, HEROES, "{dir}");
            let states: Vec<_> = marital.iter().map(|e| num(e, "_maritalState")).collect();
            assert_eq!(states, [Some(state), None, None], "{dir}");
            let parties: Vec<_> = marital.iter().map(|e| num(e, "_isParty")).collect();
            assert_eq!(parties, [party, None, None], "{dir}");
            let npc_affinity: Vec<_> = list(npc, "_affinityList").iter().map(|e| num(e, "_exp")).collect();
            assert_eq!(npc_affinity, [affinity, None, None], "{dir}");
            assert_eq!([shared(0), shared(1), shared(2)], [affinity, None, None], "{dir}");
        }
    }

    /// Guards against the save-loader length-change crash
    /// (docs/save-loader-length-change-crash.md). A non-empty
    /// `_reviveQuestList` with no `01 01 01 01 01` trailer must decode (via the
    /// `prefix_00xx0100_notrailer` dynamic-array variant) so the following
    /// `_factionNodeApplySkillList` object_list is parsed as a field. Otherwise
    /// the forward walk breaks at `_reviveQuestList` and dumps that object_list
    /// — wrapper `payload_offset` and all — into `trailing_pad`; the encoder
    /// writes it verbatim, so a length-changing edit leaves the offset stale and
    /// the game's loader crashes on the dangling pointer.
    #[test]
    fn test_faction_revive_quest_no_trailer_relocates() {
        use crate::save::{Body, FieldKind, FieldValue, Save, encode_top_level_block};

        let Some(data) =
            crate::test_fixtures::save("1.10/broken_save_after_length_change/base_sample/save.save")
        else {
            return;
        };

        let save = Save::parse(&data).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let blocks = body.decode_blocks(&save.body);

        // (a) No FactionNodeElementSaveData may have `_factionNodeApplySkillList`
        // present-but-undecoded — the signature of the broken forward walk.
        fn scan(fields: &[crate::save::DecodedField], broken: &mut usize) {
            for f in fields {
                match &f.value {
                    FieldValue::ObjectList { elements, .. } => {
                        for el in elements {
                            if el.class_name == "FactionNodeElementSaveData"
                                && el.fields.iter().any(|ff| {
                                    ff.name == "_factionNodeApplySkillList"
                                        && ff.present
                                        && ff.kind == FieldKind::Unknown
                                })
                            {
                                *broken += 1;
                            }
                            scan(&el.fields, broken);
                        }
                    }
                    FieldValue::Locator { child: Some(c), .. } => scan(&c.fields, broken),
                    _ => {}
                }
            }
        }
        let mut broken = 0;
        for b in &blocks {
            scan(&b.fields, &mut broken);
        }
        assert_eq!(
            broken, 0,
            "_reviveQuestList must decode so _factionNodeApplySkillList is a field, not trailing_pad",
        );

        // (b) Every self-referential wrapper `payload_offset` in the
        // FactionSaveData block must relocate when the block is re-encoded at a
        // shifted offset (this is what the editor's length-changing edit does).
        let fac = blocks
            .iter()
            .find(|b| b.fields.iter().any(|f| f.name == "_factionNodeElementSaveDataList"))
            .expect("FactionSaveData block present");
        let o = fac.data_offset;
        let at_o = encode_top_level_block(fac, o).unwrap();
        assert_eq!(
            &at_o[..],
            &save.body[o as usize..o as usize + fac.data_size as usize],
            "no-op re-encode of FactionSaveData must be byte-identical",
        );
        let shift = 0x100u32;
        let at_shift = encode_top_level_block(fac, o + shift).unwrap();
        let mut relocated = 0usize;
        let mut p = 0usize;
        while p + 4 <= at_o.len() {
            let v = u32::from_le_bytes(at_o[p..p + 4].try_into().unwrap());
            // self-referential wrapper end: value == its own absolute position + 4
            if v == o + p as u32 + 4 {
                let v2 = u32::from_le_bytes(at_shift[p..p + 4].try_into().unwrap());
                assert_eq!(
                    v2,
                    o + shift + p as u32 + 4,
                    "wrapper payload_offset at +{p} must relocate by the block shift",
                );
                relocated += 1;
            }
            p += 1;
        }
        assert!(relocated > 0, "expected at least one relocatable wrapper offset");
        eprintln!("faction relocation regression: {relocated} wrapper offsets relocate, 0 broken nodes");
    }

    /// Companion to the above for the `_reviveQuestList` header variants the
    /// decoder cannot parse (`00 00 01 00` / `00 01 01 00`): their
    /// `_factionNodeApplySkillList` stays in `trailing_pad`, but the encoder's
    /// self-referential relocation pass must still move its wrapper
    /// `payload_offset` when the block shifts. `engine-natural/before` carries
    /// such a node, so EVERY self-referential offset there must relocate even
    /// though some nodes don't fully decode.
    #[test]
    fn test_faction_node_offset_relocates_through_trailing_pad() {
        use crate::save::{Body, Save, encode_top_level_block};

        let Some(data) =
            crate::test_fixtures::save("1.10/sealed-artifact-challenge/engine-natural/before/save.save")
        else {
            return;
        };

        let save = Save::parse(&data).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let blocks = body.decode_blocks(&save.body);
        let fac = blocks
            .iter()
            .find(|b| b.fields.iter().any(|f| f.name == "_factionNodeElementSaveDataList"))
            .expect("FactionSaveData block present");

        let o = fac.data_offset;
        let at_o = encode_top_level_block(fac, o).unwrap();
        assert_eq!(
            &at_o[..],
            &save.body[o as usize..o as usize + fac.data_size as usize],
            "no-op re-encode must be byte-identical (clean game save)",
        );
        let shift = 0x100u32;
        let at_shift = encode_top_level_block(fac, o + shift).unwrap();
        let mut relocated = 0usize;
        let mut p = 0usize;
        while p + 4 <= at_o.len() {
            let v = u32::from_le_bytes(at_o[p..p + 4].try_into().unwrap());
            if v == o + p as u32 + 4 {
                let v2 = u32::from_le_bytes(at_shift[p..p + 4].try_into().unwrap());
                assert_eq!(
                    v2,
                    o + shift + p as u32 + 4,
                    "offset at +{p} did not relocate (stranded in trailing_pad?)",
                );
                relocated += 1;
            }
            p += 1;
        }
        assert!(relocated > 0, "expected relocatable wrapper offsets");
        eprintln!("trailing_pad relocation regression: {relocated} offsets relocate");
    }

    /// Compare the `ContentsMiscSaveData` block between two saves
    /// (default: slot104 = 1.09, slot107 = 1.10). Dumps each field's
    /// decode kind + object_list count/variant, and the leading bytes of
    /// any undecoded region, for narrowing down a schema drift in that
    /// block.
    ///
    /// ```text
    /// cargo test --lib --features c_abi _probe_contents_misc_drift -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "investigation only — uses the user's live save files"]
    fn _probe_contents_misc_drift() {
        use crate::save::{Body, FieldValue, Save};
        use std::path::PathBuf;

        let base = std::env::var_os("LOCALAPPDATA").map(|l| {
            PathBuf::from(l).join("Pearl Abyss").join("CD").join("save")
        });
        let Some(base) = base else {
            eprintln!("skipping: no LOCALAPPDATA");
            return;
        };
        // Find the account dir.
        let account = std::fs::read_dir(&base)
            .ok()
            .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.is_dir()));
        let Some(account) = account else {
            eprintln!("skipping: no account dir under {}", base.display());
            return;
        };

        let probe_one = |slot: &str| {
            let path = account.join(slot).join("save.save");
            if !path.is_file() {
                eprintln!("  {slot}: not found");
                return;
            }
            let raw = std::fs::read(&path).expect("read save");
            let save = Save::parse(&raw).expect("parse save");
            let body = Body::parse(&save.body).expect("parse body");
            let blocks = body.decode_blocks(&save.body);
            let Some(cms) = blocks.iter().find(|b| b.class_name == "ContentsMiscSaveData") else {
                eprintln!("  {slot}: no ContentsMiscSaveData block");
                return;
            };
            eprintln!(
                "\n=== {slot}: ContentsMiscSaveData (data_offset={}, size={}) ===",
                cms.data_offset, cms.data_size
            );
            eprintln!("  undecoded_ranges: {:?}", cms.undecoded_ranges);
            for f in &cms.fields {
                let detail = match &f.value {
                    FieldValue::ObjectList { count, header_variant, elements, header_bytes } => {
                        format!(
                            "list count={count} variant={header_variant} elements_decoded={} header_bytes={:02x?}",
                            elements.len(),
                            &header_bytes[..header_bytes.len().min(24)],
                        )
                    }
                    FieldValue::Scalar(_) => "scalar".to_string(),
                    FieldValue::None => "none".to_string(),
                    other => format!("{other:?}").chars().take(60).collect(),
                };
                eprintln!(
                    "  [{:2}] present={} kind={:?} name={} start={} end={} :: {}",
                    f.field_index, f.present, f.kind, f.name, f.start, f.end, detail
                );
            }
            // Dump leading bytes of each undecoded range.
            for (s, e) in &cms.undecoded_ranges {
                let end = (*s + 96).min(*e);
                eprintln!("  undecoded [{s},{e}) leading bytes:");
                let mut o = *s;
                while o < end {
                    let stop = (o + 16).min(end);
                    eprintln!("    +{:>5} {:02x?}", o - *s, &save.body[o..stop]);
                    o = stop;
                }
            }
        };

        let slot_a = std::env::var("CRIMSON_SAVE_A").unwrap_or_else(|_| "slot104".into());
        let slot_b = std::env::var("CRIMSON_SAVE_B").unwrap_or_else(|_| "slot107".into());
        probe_one(&slot_a);
        probe_one(&slot_b);
    }
}

/// The 2.06 `_with_header` parsers of the name-only bridges: with a 2.06
/// header they must return every row it lists, which an anchor scan of the
/// body does not.
#[cfg(all(test, feature = "c_abi"))]
mod with_header_tests {
    use crate::binary::gamedata_layout::{body, extract_bin, header};
    use crate::binary::static_header::header_row_names;

    macro_rules! check {
        ($table:expr, $parse:path) => {
            'table: {
                let (Some(b), Some(h)) = (extract_bin(&body($table)), extract_bin(&header($table))) else {
                    eprintln!("skipping {}: no game install", $table);
                    break 'table;
                };
                let Some(rows) = header_row_names(&b, &h) else {
                    eprintln!("skipping {}: not a 2.06 header", $table);
                    break 'table;
                };
                let got: Vec<(u32, String)> = $parse(&b, &h).into_iter().map(|e| (e.key, e.name)).collect();
                assert_eq!(got.len(), rows.len(), "{}: rows", $table);
                assert_eq!(got, rows, "{}: (key, name) in header order", $table);
                eprintln!("{}: {} rows", $table, got.len());
            }
        };
    }

    #[test]
    fn with_header_returns_every_header_row_live() {
        check!("missioninfo", crate::mission_info::parse_mission_info_lossy_with_header);
        check!("questinfo", crate::quest_info::parse_quest_info_lossy_with_header);
        check!("stageinfo", crate::stage_info::parse_stage_info_lossy_with_header);
        check!("knowledgeinfo", crate::knowledge_info::parse_knowledge_info_lossy_with_header);
        check!("gimmickinfo", crate::gimmick_info::parse_gimmick_info_lossy_with_header);
        check!("questgaugeinfo", crate::quest_gauge_info::parse_quest_gauge_info_lossy_with_header);
        check!("sublevelinfo", crate::sub_level_info::parse_sub_level_info_lossy_with_header);
    }
}
