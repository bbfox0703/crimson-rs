//! `partprefabdyetexturepalleteinfo.pabgb` parser — custom PABGH.
//!
//! Resolves `PartPrefabDyeTexturePalleteKey (u16)` — the gamedata key
//! stored as `ItemDyeSaveData._texturePalleteKey` in the save's
//! `_itemDyeDataList`. Keys are small consecutive integers from 0;
//! each row defines a "palette" — a set of 3 materials (cloth /
//! leather / metal) with paired icon + texture DDS paths.
//!
//! The PA/Crimson Desert in-game dye UI groups these as "material
//! variants" — choosing a different `_texturePalleteKey` swaps the
//! texture tier visually (Cloth 5001 → Cloth 5005 etc.). The bridge
//! exposes the full per-row sub-record list so the C# editor can
//! render a richer "palette tier" dropdown than a flat material name
//! would allow.
//!
//! **PABGH layout** — custom 6-byte entries (does NOT match the
//! standard skill / dye_color_group `u16 count + (u32 key, u32 offset)*`
//! 10-byte shape):
//!
//! ```text
//! u16 count, then count × { u16 key, u32 offset }
//! ```
//!
//! The index is `2 + count × 6` bytes. The u16 key matches the
//! save's `_texturePalleteKey` u16 type 1:1.
//!
//! **PABGB row layout** (pre-2.06 body; 2.06 rows are rebuilt into it by
//! `static_header::legacy_pair`). The row's name sits ahead of the u16 key
//! and may be empty (`PartPrefabDyeTexturePallete_DyeingEditorTest` and the
//! like when set).
//!
//! ```text
//! Row {
//!     CString row_name,        // may be empty (it was through 2.04.08)
//!     u16 key,                 // matches PABGH key
//!     u8 pad,                  // = 00
//!     u32 key_copy,            // = key
//!     u32 sub_count,           // 3 (key=0's subs all use the white
//!                              //   default dye texture)
//!     Sub sub[sub_count],
//! }
//! Sub {
//!     CString material_name,   // "cloth"/"leather"/"metal"/"wool"/"velvet"/"silk"
//!     CString icon_path,       // "ui/.../itemicon_*.dds"
//!     CString texture_path,    // "character/texture/cd_texturelayer_*.dds"
//!     CString variant_name,    // empty by default, or "wool"/"velvet"/"silk"
//!     f32 variant_value,       // -1.0 default; positive when variant_name set
//! }
//! ```
//!
//! Each `CString` here is `[u32 len][len bytes]` with NO trailing NUL —
//! the project's standard `CString` shape used by iteminfo.pabgb.

use crate::binary::row_head::read_row_head;

/// One sub-record inside a palette row.
#[derive(Debug, Clone)]
pub struct PaletteSub {
    /// Material identifier — e.g. `"cloth"`, `"leather"`, `"metal"`.
    pub material_name: String,
    /// Path to the UI icon DDS, as stored in the row.
    pub icon_path: String,
    /// Path to the material texture DDS used at runtime.
    pub texture_path: String,
    /// Optional variant label inside the material — e.g. `"wool"`
    /// inside a cloth sub, `"velvet"` / `"silk"` inside cloth rows
    /// for higher palette tiers. Empty string when absent.
    pub variant_name: String,
    /// Variant strength as a float. `-1.0` is the "no variant"
    /// sentinel; positive values (around `0.1..0.4`) appear together
    /// with a non-empty `variant_name`.
    pub variant_value: f32,
}

/// One palette row.
#[derive(Debug, Clone)]
pub struct PartPrefabDyeTexturePalleteEntry {
    /// `PartPrefabDyeTexturePalleteKey` as stored in
    /// `ItemDyeSaveData._texturePalleteKey` (u16 in the save; u32 here
    /// to match the PABGB row header — the high bits are always zero).
    pub key: u32,
    /// Sub-records describing each material variant within the palette.
    pub subs: Vec<PaletteSub>,
}

/// PABGH-equivalent index entry for `partprefabdyetexturepalleteinfo`.
/// Distinct from `SkillIndexEntry` because the keys here are u16, not u32.
#[derive(Debug, Clone, Copy)]
pub struct PaletteIndexEntry {
    pub key: u16,
    pub offset: u32,
}

/// Parse the custom 6-byte-per-entry PABGH layout. Returns `None`
/// when the file's count header would overflow the buffer.
pub fn parse_palette_pabgh(pabgh: &[u8]) -> Option<Vec<PaletteIndexEntry>> {
    if pabgh.len() < 2 {
        return None;
    }
    let count = u16::from_le_bytes([pabgh[0], pabgh[1]]) as usize;
    let needed = 2 + count * 6;
    if pabgh.len() < needed {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = 2 + i * 6;
        let key = u16::from_le_bytes([pabgh[o], pabgh[o + 1]]);
        let offset = u32::from_le_bytes([
            pabgh[o + 2],
            pabgh[o + 3],
            pabgh[o + 4],
            pabgh[o + 5],
        ]);
        out.push(PaletteIndexEntry { key, offset });
    }
    Some(out)
}

/// Compute `(start, end)` body ranges for each palette row, given
/// the index. End-of-row is taken from the *next-by-offset* row's
/// offset (or the PABGB length for the last row on disk).
fn palette_entry_ranges(
    entries: &[PaletteIndexEntry],
    pabgb_len: usize,
) -> Vec<(usize, usize)> {
    let mut by_offset: Vec<usize> = (0..entries.len()).collect();
    by_offset.sort_by_key(|&i| entries[i].offset);
    let mut ends = vec![pabgb_len; entries.len()];
    for win in by_offset.windows(2) {
        ends[win[0]] = entries[win[1]].offset as usize;
    }
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.offset as usize, ends[i]))
        .collect()
}

/// Read a `[u32 len][len bytes]` CString from `data` starting at
/// `*cursor`, advancing the cursor past the consumed bytes. Returns
/// `None` if the buffer is too short.
fn read_cstring(data: &[u8], cursor: &mut usize) -> Option<String> {
    if *cursor + 4 > data.len() {
        return None;
    }
    let len = u32::from_le_bytes([
        data[*cursor],
        data[*cursor + 1],
        data[*cursor + 2],
        data[*cursor + 3],
    ]) as usize;
    *cursor += 4;
    if *cursor + len > data.len() {
        return None;
    }
    let s = std::str::from_utf8(&data[*cursor..*cursor + len]).ok()?.to_owned();
    *cursor += len;
    Some(s)
}

/// Parse one palette row's body. Returns `None` if the body deviates
/// from the schema (e.g. truncated CString, wrong header
/// shape, sub_count overflow).
fn parse_row(body: &[u8], expected_key: u32) -> Option<PartPrefabDyeTexturePalleteEntry> {
    let head = read_row_head(body, 2)?;
    if head.key != expected_key {
        return None;
    }
    // One padding zero after the key.
    if body.get(head.body_at) != Some(&0) {
        return None;
    }
    let fixed = body.get(head.body_at + 1..head.body_at + 9)?;
    let key_copy = u32::from_le_bytes([fixed[0], fixed[1], fixed[2], fixed[3]]);
    if key_copy != head.key {
        return None;
    }
    let sub_count = u32::from_le_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]) as usize;
    if sub_count == 0 || sub_count > 16 {
        return None;
    }

    let mut cursor = head.body_at + 9;
    let mut subs = Vec::with_capacity(sub_count);
    for _ in 0..sub_count {
        let material_name = read_cstring(body, &mut cursor)?;
        let icon_path = read_cstring(body, &mut cursor)?;
        let texture_path = read_cstring(body, &mut cursor)?;
        let variant_name = read_cstring(body, &mut cursor)?;
        if cursor + 4 > body.len() {
            return None;
        }
        let variant_value = f32::from_le_bytes([
            body[cursor],
            body[cursor + 1],
            body[cursor + 2],
            body[cursor + 3],
        ]);
        cursor += 4;
        subs.push(PaletteSub {
            material_name,
            icon_path,
            texture_path,
            variant_name,
            variant_value,
        });
    }
    // The subs fill the body exactly. Trailing bytes signal schema
    // drift — return None so callers see "row missing" rather than
    // silently-truncated data.
    if cursor != body.len() {
        return None;
    }

    Some(PartPrefabDyeTexturePalleteEntry { key: head.key, subs })
}

/// Parse `partprefabdyetexturepalleteinfo.pabgb` using its `.pabgh`
/// index. Returns entries in PABGH on-disk order. Rows that fail to
/// parse against the schema are silently dropped (the bridge
/// surfaces them as `NOT_FOUND` on lookup).
pub fn parse_part_prefab_dye_texture_pallete_info_lossy(
    pabgb: &[u8],
    pabgh: &[u8],
) -> Vec<PartPrefabDyeTexturePalleteEntry> {
    // 2.06 moved row names into the header; rebuild the pre-2.06 layout.
    let (pabgb, pabgh) = crate::binary::static_header::legacy_pair(pabgb, pabgh);
    let (pabgb, pabgh): (&[u8], &[u8]) = (&pabgb, &pabgh);
    let Some(index) = parse_palette_pabgh(pabgh) else {
        return Vec::new();
    };
    let ranges = palette_entry_ranges(&index, pabgb.len());
    let mut out = Vec::with_capacity(index.len());
    for (entry, (start, end)) in index.iter().zip(ranges.iter()) {
        let Some(body) = pabgb.get(*start..*end) else {
            continue;
        };
        if let Some(parsed) = parse_row(body, entry.key as u32) {
            out.push(parsed);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    //! Live-install integration test. Pins enough invariants to catch
    //! schema drift: every key 0..=10 must parse;
    //! every key has 3 subs (`key=0`'s use the white default texture); the materials
    //! in `key=1` are `cloth/leather/metal` in that order; the variant
    //! `"wool"` on `key=1` cloth sub has a positive variant_value.

    use crate::binary::gamedata_layout;
    use super::*;
    use std::path::PathBuf;

    fn extract_pair() -> Option<(Vec<u8>, Vec<u8>)> {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0008").join("0.pamt");
        if !pamt_path.is_file() {
            return None;
        }
        let pamt_data = std::fs::read(&pamt_path).ok()?;
        let pamt = crate::binary::pamt::PackMeta::parse(&pamt_data, None).ok()?;
        let dir = pamt
            .directories
            .iter()
            .find(|d| d.path == gamedata_layout::bin_dir())?;
        let pabgb_file = dir
            .files
            .iter()
            .find(|f| f.name == gamedata_layout::body("partprefabdyetexturepalleteinfo"))?;
        let pabgh_file = dir
            .files
            .iter()
            .find(|f| f.name == gamedata_layout::header("partprefabdyetexturepalleteinfo"))?;
        let group_dir = game_root.join("0008");
        let pabgb = crate::binary::paz::extract_file(
            &group_dir,
            pabgb_file,
            gamedata_layout::bin_dir(),
            &pamt.header.encrypt_info.encrypt_info,
        )
        .ok()?;
        let pabgh = crate::binary::paz::extract_file(
            &group_dir,
            pabgh_file,
            gamedata_layout::bin_dir(),
            &pamt.header.encrypt_info.encrypt_info,
        )
        .ok()?;
        Some((pabgb, pabgh))
    }

    #[test]
    fn palette_pabgh_parses_custom_six_byte_entries() {
        // Mirror of the live file's 68-byte .pabgh.
        let pabgh = vec![
            0x0b, 0x00, // count = 11
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // key=0, off=0
            0x01, 0x00, 0xfb, 0x00, 0x00, 0x00, // key=1, off=251
            0x02, 0x00, 0x84, 0x02, 0x00, 0x00, // key=2, off=644
            0x03, 0x00, 0x0d, 0x04, 0x00, 0x00, // key=3, off=1037
            0x04, 0x00, 0x96, 0x05, 0x00, 0x00, // key=4, off=1430
            0x05, 0x00, 0x1f, 0x07, 0x00, 0x00, // key=5, off=1823
            0x06, 0x00, 0xaa, 0x08, 0x00, 0x00, // key=6, off=2218
            0x07, 0x00, 0x35, 0x0a, 0x00, 0x00, // key=7, off=2613
            0x08, 0x00, 0xc0, 0x0b, 0x00, 0x00, // key=8, off=3008
            0x09, 0x00, 0x49, 0x0d, 0x00, 0x00, // key=9, off=3401
            0x0a, 0x00, 0xd2, 0x0e, 0x00, 0x00, // key=10, off=3794
        ];
        let entries = parse_palette_pabgh(&pabgh).expect("parse pabgh");
        assert_eq!(entries.len(), 11);
        assert_eq!(entries[0].key, 0);
        assert_eq!(entries[0].offset, 0);
        assert_eq!(entries[10].key, 10);
        assert_eq!(entries[10].offset, 3794);
    }

    #[test]
    fn part_prefab_dye_texture_pallete_info_lossy_live() {
        let Some((pabgb, pabgh)) = extract_pair() else {
            eprintln!(
                "skipping part_prefab_dye_texture_pallete_info_lossy_live: no game install"
            );
            return;
        };
        let entries = parse_part_prefab_dye_texture_pallete_info_lossy(&pabgb, &pabgh);
        println!(
            "parsed {} palette entries from {} pabgb bytes",
            entries.len(),
            pabgb.len()
        );
        // The keys are a dense 0..=10 enum that a patch is not expected
        // to shrink.
        assert_eq!(
            entries.len(),
            11,
            "expected 11 palette entries (keys 0..=10), got {}",
            entries.len()
        );

        // Key invariants: keys are exactly 0..=10 in on-disk order.
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(
                e.key, i as u32,
                "palette entry at index {} has key {}, expected {}",
                i, e.key, i
            );
        }

        // key=0 carries the same cloth/leather/metal triple as keys 1..=10,
        // each sub pointing at the white default dye texture
        // (`cd_texturelayer_dyetexture_white.dds`).
        assert_eq!(entries[0].subs.len(), 3, "key=0 should have 3 subs (1.13; was 2 ≤1.12)");
        let mats0: Vec<&str> = entries[0].subs.iter().map(|s| s.material_name.as_str()).collect();
        assert_eq!(mats0, ["cloth", "leather", "metal"], "key=0 materials (1.13)");
        assert!(
            entries[0]
                .subs
                .iter()
                .all(|s| s.texture_path.ends_with("cd_texturelayer_dyetexture_white.dds")),
            "key=0 subs should all reference the white default dye texture",
        );

        // key=1..=10 have 3 sub-records each (cloth / leather / metal).
        for (i, e) in entries.iter().enumerate().skip(1) {
            assert_eq!(e.subs.len(), 3, "key={i} should have 3 subs");
            assert_eq!(
                e.subs[0].material_name, "cloth",
                "key={i} sub[0] should be cloth",
            );
            assert_eq!(
                e.subs[1].material_name, "leather",
                "key={i} sub[1] should be leather",
            );
            assert_eq!(
                e.subs[2].material_name, "metal",
                "key={i} sub[2] should be metal",
            );
        }

        // Spot-check the variant: key=1 sub[0] (cloth) has variant_name
        // "wool" with positive variant_value; sub[1] (leather) has no
        // variant (empty name, value -1.0).
        let k1 = &entries[1];
        assert_eq!(k1.subs[0].variant_name, "wool");
        assert!(
            k1.subs[0].variant_value > 0.0 && k1.subs[0].variant_value < 1.0,
            "key=1 sub[0] (cloth+wool) variant_value should be (0,1); got {}",
            k1.subs[0].variant_value
        );
        assert_eq!(k1.subs[1].variant_name, "");
        assert!(
            (k1.subs[1].variant_value + 1.0).abs() < 1e-6,
            "key=1 sub[1] (leather) variant_value should be ~-1.0; got {}",
            k1.subs[1].variant_value
        );

        // Spot-check texture_path shape: each non-zero key references
        // `cd_texturelayer_*.dds` files under `character/texture/`.
        for e in &entries[1..] {
            for s in &e.subs {
                assert!(
                    s.texture_path.starts_with("character/texture/cd_texturelayer_"),
                    "key={} sub material={} texture_path looks wrong: {:?}",
                    e.key, s.material_name, s.texture_path,
                );
                assert!(
                    s.texture_path.ends_with(".dds"),
                    "key={} sub texture_path should end .dds: {:?}",
                    e.key, s.texture_path,
                );
            }
        }
    }
}

/// Hand-written `partprefabdyetexturepalleteinfo` rows, laid out as the module
/// docs describe them. The C ABI tests build their tables from them too.
#[cfg(test)]
pub(crate) mod test_rows {
    use crate::test_synthetic::lp;

    /// Material, icon, texture, variant name, variant value.
    pub(crate) fn sub(strings: [&str; 4], variant_value: f32) -> Vec<u8> {
        let mut b: Vec<u8> = strings.iter().flat_map(|s| lp(s)).collect();
        b.extend(variant_value.to_le_bytes());
        b
    }

    /// A row after its u16 key: pad, the key again as u32, sub count, subs.
    pub(crate) fn rest(key: u32, subs: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![0];
        b.extend(key.to_le_bytes());
        b.extend((subs.len() as u32).to_le_bytes());
        b.extend(subs.concat());
        b
    }
}

#[cfg(test)]
mod synthetic_tests {
    use super::test_rows::{rest, sub};
    use super::*;
    use crate::test_synthetic::{row, table_206, table_legacy};

    fn wool() -> Vec<u8> {
        sub(["cloth", "ui/icon_wool.dds", "character/tex_wool.dds", "wool"], 0.25)
    }

    fn metal() -> Vec<u8> {
        sub(["metal", "ui/icon_metal.dds", "character/tex_metal.dds", ""], -1.0)
    }

    /// The keys that survive when `bad` is row 2 between two good rows.
    fn keys_around(bad: Vec<u8>) -> Vec<u32> {
        let rows = [row(1, "", rest(1, &[wool()])), row(2, "", bad), row(3, "", rest(3, &[metal()]))];
        let (body, header) = table_206(&rows, 2, 2);
        parse_part_prefab_dye_texture_pallete_info_lossy(&body, &header).iter().map(|e| e.key).collect()
    }

    #[test]
    fn both_table_layouts_read_every_field() {
        let rows = [row(0, "", rest(0, &[metal()])), row(0x1234, "Named_Row", rest(0x1234, &[wool(), metal()]))];
        for (body, header) in [table_206(&rows, 2, 2), table_legacy(&rows, 2, 2)] {
            let got = parse_part_prefab_dye_texture_pallete_info_lossy(&body, &header);
            assert_eq!(got.iter().map(|e| (e.key, e.subs.len())).collect::<Vec<_>>(), [(0, 1), (0x1234, 2)]);
            let s = &got[1].subs[0];
            assert_eq!(
                [&s.material_name, &s.icon_path, &s.texture_path, &s.variant_name],
                ["cloth", "ui/icon_wool.dds", "character/tex_wool.dds", "wool"]
            );
            assert_eq!(s.variant_value, 0.25);
            assert_eq!(got[1].subs[1].material_name, "metal");
            assert_eq!(got[1].subs[1].variant_value, -1.0);
        }
    }

    #[test]
    fn a_row_cut_at_any_byte_is_dropped_alone() {
        let whole = rest(2, &[wool(), metal()]);
        assert_eq!(keys_around(whole.clone()), [1, 2, 3]);
        for cut in 0..whole.len() {
            assert_eq!(keys_around(whole[..cut].to_vec()), [1, 3], "cut at {cut}");
        }
    }

    #[test]
    fn a_row_off_the_layout_is_dropped_alone() {
        let mut pad = rest(2, &[wool()]);
        pad[0] = 1;
        let mut trailing = rest(2, &[wool()]);
        trailing.push(0);
        let mut not_utf8 = rest(2, &[wool()]);
        // Pad, key copy, sub count, then the first name's length prefix.
        not_utf8[13] = 0xFF;
        let dropped = [
            ("pad", pad),
            ("trailing byte", trailing),
            ("not UTF-8", not_utf8),
            ("key copy of another row", rest(9, &[wool()])),
            ("no subs", rest(2, &[])),
            ("17 subs", rest(2, &vec![wool(); 17])),
        ];
        for (what, bad) in dropped {
            assert_eq!(keys_around(bad), [1, 3], "{what}");
        }
        assert_eq!(keys_around(rest(2, &vec![wool(); 16])), [1, 2, 3]);
    }

    /// The index may list rows in another order than the body holds them; a
    /// row ends where the next one on disk begins.
    #[test]
    fn index_order_need_not_be_body_order() {
        let rows = [row(1, "", rest(1, &[wool()])), row(2, "", rest(2, &[metal(), metal()]))];
        let (body, header) = table_legacy(&rows, 2, 2);
        // u16 count, then 6 bytes per row.
        let swapped = [&header[..2], &header[8..14], &header[2..8]].concat();
        let got = parse_part_prefab_dye_texture_pallete_info_lossy(&body, &swapped);
        assert_eq!(got.iter().map(|e| (e.key, e.subs.len())).collect::<Vec<_>>(), [(2, 2), (1, 1)]);

        // An entry with another key, or an offset past the body, yields no row.
        let mut wrong_key = header.clone();
        wrong_key[2] = 9;
        let got = parse_part_prefab_dye_texture_pallete_info_lossy(&body, &wrong_key);
        assert_eq!(got.iter().map(|e| e.key).collect::<Vec<_>>(), [2]);
        let mut past_the_end = header;
        past_the_end[10..14].copy_from_slice(&(body.len() as u32 + 1).to_le_bytes());
        let got = parse_part_prefab_dye_texture_pallete_info_lossy(&body, &past_the_end);
        assert!(got.iter().all(|e| e.key != 2));
    }

    #[test]
    fn an_index_shorter_than_its_count_is_refused() {
        assert!(parse_palette_pabgh(&[]).is_none());
        assert!(parse_palette_pabgh(&[1]).is_none());
        assert!(parse_palette_pabgh(&[1, 0, 7, 0, 0, 0, 0]).is_none());
        assert_eq!(parse_palette_pabgh(&[0, 0]).unwrap().len(), 0);
        assert!(parse_part_prefab_dye_texture_pallete_info_lossy(&[1, 2, 3], &[1]).is_empty());
    }
}
