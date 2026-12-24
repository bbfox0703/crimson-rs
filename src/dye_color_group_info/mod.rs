//! `dyecolorgroupinfo.pabgb` parser — PABGH-indexed.
//!
//! Resolves `DyeColorGroupInfoKey (u32)` — the gamedata key stored as
//! `ItemDyeSaveData._dyeColorGroupInfoKey` in the save's
//! `_itemDyeDataList`. The rows are the **themed color
//! palettes** the in-game NPC dye menu offers (e.g.
//! `Her_Color_Group_I` = 埃爾南德, `Por_Color_Group_I` = 波羅琳).
//!
//! ## Schema
//!
//! ```text
//! Row {
//!     u32 name_len,
//!     u8 name[name_len],        // ASCII, e.g. "Her_Color_Group_I"
//!     u32 key,                  // matches PABGH key
//!     u8 flag,                  // always 0
//!     u32 icon_key,             // StringInfoKey of the theme's map icon (see below)
//!     u32 color_count,          // 109 on every row
//!     Color colors[color_count],  // BGRA + unlock condition: 8 bytes per
//!                               //   record through 2.05.01, 22 from 2.06
//!     // trailer:
//!     u8 trailer_marker[5],     // 23 31 02 00 00 — constant across rows
//!     u32 key_copy,             // = key
//!     u32 numeric_id_len,       // 16..=20
//!     u8 numeric_id[numeric_id_len],  // ASCII decimal digits (u64 hash serialized as text)
//! }
//! ```
//!
//! ## 22-byte color records (2.06)
//!
//! The tail of a color record is the condition that unlocks the color. In
//! the pre-2.06 layout it is a 4-byte `ConditionInfoKey` (e.g. 1008623 =
//! `CheckKnowledge(Knowledge_Grey_DyeColor_1)`). 2.06 inlined every such
//! anonymous condition (see "Inlined conditions (2.06)" in `scripts/CLAUDE.md`):
//! the tail is `01` + the condition's compiled bytecode,
//! `01 03 24 00 <u32 KnowledgeKey> 01 00 00 00 00 00 00 00 01` (18 bytes,
//! records 8 → 22). So a color is unlocked by a knowledge entry. Head and
//! trailer are the same in both layouts, and the trailer marker sits right
//! after the last record, which is how [`parse_row_after_key`] finds the
//! records' extent. A different condition would compile to a different
//! length, so the parser does not assume one size: it locates the trailer
//! (marker + the row key), walks the records between one by one, reading each
//! condition as `00` (none) or `01` + a `CheckKnowledge` bytecode, and only
//! when that fails splits them into pre-2.06 8-byte records. A row that fits
//! neither gets an empty palette rather than a misread one.
//!
//! ## Byte order — **BGRA, not RGBA**
//!
//! Each color record opens with `[B, G, R, A]`, followed by its unlock
//! condition (4 bytes through 2.05.01, 18 from 2.06).
//! The save's `_dyeColorR/G/B/A` are u8 scalars stored in logical RGB
//! order, so the gradient bytes MUST be swapped before comparison
//! (`gradient_record[0]` = B, `[1]` = G, `[2]` = R, `[3]` = A).
//!
//! The parser stores positions in **logical RGBA order** (post-swap)
//! to match the save side. Applied dye RGBs read from a save (the
//! [slot103 probe](../c_abi/character_info.rs)) hit exact gradient
//! positions after the swap, e.g. `#f22121` = position 17 in
//! `Her_Color_Group_I` (stored as `21 21 f2 ff`).
//!
//! ## Palette layout
//!
//! 109 positions per theme, organized as:
//! - **Positions 0-8** (9 records): grayscale ramp — varying lightness
//!   of the same hue (Hernand starts white, Pororin starts dark gray).
//! - **Positions 9-108** (100 records): 10 chromatic rows × 10 columns.
//!   Each row is a lightness tier (`0xf2 → 0xd9 → 0xbf → 0xa6 → 0x8c →
//!   0x73 → 0x59 → 0x40 → 0x26 → 0x1a` — the **R** channel after swap,
//!   which is the dominant chromatic channel in red-tinted themes
//!   like Hernand; for cyan-tinted themes like Pororin it's the **G/B**
//!   pair). Each column varies the secondary channel from pale
//!   (column 0) to fully saturated (column 9).
//!
//! ## What this implies for the dye editor
//!
//! The C# editor's dye picker should render the 109 positions per
//! theme as a visual grid (1 row of 9 grays + 10 rows × 10 chromatic).
//! User picks a cell; editor writes the cell's R/G/B back into the
//! save's `_dyeColorR/G/B` u8 scalars. The reverse lookup
//! ([`palette_position_for_rgb`]) lets the editor highlight which
//! cell a currently-applied dye came from. The in-game UI is a
//! discrete picker, not a continuous one: off-grid RGB values aren't
//! reachable through normal gameplay.
//!
//! The bytes after `BGRA` in each record are the color's unlock condition
//! (see "22-byte color records (2.06)" above), parsed into
//! [`DyeColorGroupInfoEntry::conditions`].
//!
//! The file ships with a matching `dyecolorgroupinfo.pabgh` so the
//! row offsets are explicit — no anchor-scanning here. The
//! parser uses `skill_info::parse_pabgh` since the layout is identical
//! (`u16 count + (u32 key, u32 offset)*`).

//! ## Which knowledge unlocks each color, and the theme's name (2.06)
//!
//! Each 2.06 color record's condition is `CheckKnowledge(<KnowledgeKey>)`
//! ([`PaletteCondition::Knowledge`]). Every row follows one layout:
//! positions 0–8 (the gray ramp) need the row's own `Knowledge_Grey_DyeColor_<n>`,
//! and positions 9–108 come in five blocks of 20, each needing
//! `Knowledge_<Theme>_DyeColor_<1..5>` (`Dem` rows add the `_I` / `_II` /
//! `_III` group). No `Knowledge_Collection_Prop_Dyewater_*` row is referenced
//! (the per-row mapping is in `docs/dye-editor-scope.md`).
//!
//! The row head after the key is `u8 0` and a `StringInfoKey` of the theme's
//! map icon (`cd_icon_map_quest_sub_icon_01`; the three Dem rows share one),
//! not a condition. The trailer is a localizable string: `23`, `u32 0x231`,
//! the row key, and a `CString` holding `(row key << 32) | 0x231` in decimal,
//! the PALOC key of the theme's display name ("Hernandian Dye", "Demenissian
//! Dye" on all three Dem rows, "Pailunese Dye" for `Kwe`)
//! ([`DyeColorGroupInfoEntry::display_name_paloc_key`]).
//!
//! **Not established**: what makes a theme appear at a dyer. The theme
//! knowledge rows `Knowledge_<Theme>_DyeColor` (2147483445..454, titled with
//! the dyer's name) are not referenced by this table; `conditioninfo` keeps a
//! `CheckKnowledge(Knowledge_<Theme>_DyeColor)` row for each, but a byte scan
//! cannot show which table uses those (their small keys collide with other
//! `u32` values everywhere).

use crate::binary::row_head::read_row_head;

/// The unlock condition of one palette color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteCondition {
    /// No condition (`00`): always available.
    None,
    /// 2.06: an inlined `CheckKnowledge(<KnowledgeKey>)`.
    Knowledge(u32),
    /// Through 2.05.01: a `ConditionInfoKey` (the condition row itself is not
    /// read here).
    ConditionInfoKey(u32),
    /// A condition this parser does not decode.
    Unknown,
}

/// One parsed dye color group row.
#[derive(Debug, Clone)]
pub struct DyeColorGroupInfoEntry {
    /// `DyeColorGroupInfoKey` as stored in `ItemDyeSaveData._dyeColorGroupInfoKey`.
    pub key: u32,
    /// ASCII internal name (e.g. `"Her_Color_Group_I"`,
    /// `"Dem_Color_Group_III"`). The dye UI shows a localized name
    /// instead, found through [`Self::display_name_paloc_key`].
    pub name: String,
    /// Logical-RGBA palette (109 records per row). Stored as
    /// `(R, G, B, A)` post-swap from the on-disk BGRA byte order, so
    /// each entry can be compared directly against the save's u8
    /// `_dyeColorR/G/B/A` scalars. See module docs for the layout
    /// (positions 0-8 grayscale + 9-108 ten chromatic rows × ten
    /// columns) and how the editor should render this as a picker.
    pub palette: Vec<[u8; 4]>,
    /// The unlock condition of each palette position, parallel to `palette`.
    pub conditions: Vec<PaletteCondition>,
    /// The PALOC key (decimal) of the theme's display name, from the row's
    /// trailer: `(key << 32) | 0x231`.
    pub display_name_paloc_key: Option<String>,
}

/// Parse `dyecolorgroupinfo.pabgb` using its `.pabgh` index.
///
/// Returns entries in PABGH on-disk order. Skips any row whose body
/// is too short to contain `[u32 name_len][name_len bytes][u32 key]`
/// or whose name bytes are not valid UTF-8 — both treated as anchor
/// noise rather than panics so a future patch with new row shapes
/// doesn't break the build.
pub fn parse_dye_color_group_info_lossy(
    pabgb: &[u8],
    pabgh: &[u8],
) -> Vec<DyeColorGroupInfoEntry> {
    // 2.06 moved row names into the header; rebuild the pre-2.06 layout.
    let (pabgb, pabgh) = crate::binary::static_header::legacy_pair(pabgb, pabgh);
    let (pabgb, pabgh): (&[u8], &[u8]) = (&pabgb, &pabgh);
    let Ok(index) = crate::skill_info::parse_pabgh(pabgh) else {
        return Vec::new();
    };
    let ranges = crate::skill_info::entry_ranges(&index, pabgb.len());
    let mut out = Vec::with_capacity(index.len());
    for (entry, (start, end)) in index.iter().zip(ranges.iter()) {
        let Some(body) = pabgb.get(*start..*end) else {
            continue;
        };
        let Some(head) = read_row_head(body, 4) else {
            continue;
        };
        if head.key != entry.key || !(1..=128).contains(&head.name.len()) {
            // PABGH/PABGB mismatch — refuse the row rather than emit
            // garbage. A future patch could change the row prefix; the
            // bridge surface treats this as "row missing".
            continue;
        }

        // Layout after the key: `u8 flag + u32 icon_key + u32 color_count +
        // color_count records`.
        // Each record is [B, G, R, A] + its unlock condition; the palette
        // keeps the logical RGBA (post-swap) so comparisons against the
        // save's u8 _dyeColorR/G/B/A are direct.
        let row = parse_row_after_key(body, head.body_at).unwrap_or_default();

        out.push(DyeColorGroupInfoEntry {
            key: head.key,
            name: head.name.to_owned(),
            palette: row.palette,
            conditions: row.conditions,
            display_name_paloc_key: row.display_name_paloc_key,
        });
    }
    out
}

/// Test helper — extract the `dyecolorgroupinfo` PABGB + PABGH pair
/// from the live game install (PAMT-resolved). Exposed at module
/// scope so the sibling `c_abi/dye_color_group_info.rs` bridge tests
/// can reuse the extraction logic; `#[cfg(test)]` keeps it out of the
/// shipped library binary.
#[cfg(test)]
pub(crate) fn extract_pair_for_tests() -> Option<(Vec<u8>, Vec<u8>)> {
    let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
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
        .find(|d| d.path == crate::binary::gamedata_layout::bin_dir())?;
    let pabgb_file = dir.files.iter().find(|f| f.name == crate::binary::gamedata_layout::body("dyecolorgroupinfo"))?;
    let pabgh_file = dir.files.iter().find(|f| f.name == crate::binary::gamedata_layout::header("dyecolorgroupinfo"))?;
    let group_dir = game_root.join("0008");
    let pabgb = crate::binary::paz::extract_file(
        &group_dir,
        pabgb_file,
        crate::binary::gamedata_layout::bin_dir(),
        &pamt.header.encrypt_info.encrypt_info,
    )
    .ok()?;
    let pabgh = crate::binary::paz::extract_file(
        &group_dir,
        pabgh_file,
        crate::binary::gamedata_layout::bin_dir(),
        &pamt.header.encrypt_info.encrypt_info,
    )
    .ok()?;
    Some((pabgb, pabgh))
}

/// Parse the post-key palette body. Returns `None` when the body is
/// too short or `color_count` is unreasonable — both are treated as
/// anchor noise (row stays in the entry list but with an empty
/// palette, mirroring the parser's "lossy" contract).
#[cfg(test)]
fn parse_palette_after_key(body: &[u8], after_key_off: usize) -> Option<Vec<[u8; 4]>> {
    parse_row_after_key(body, after_key_off).map(|r| r.palette)
}

/// What [`parse_row_after_key`] reads after the row key.
#[derive(Debug, Default)]
struct RowBody {
    palette: Vec<[u8; 4]>,
    conditions: Vec<PaletteCondition>,
    display_name_paloc_key: Option<String>,
}

fn parse_row_after_key(body: &[u8], after_key_off: usize) -> Option<RowBody> {
    // `u8 flag + u32 icon_key`.
    let count_off = after_key_off + 5;
    if count_off + 4 > body.len() {
        return None;
    }
    let color_count = u32::from_le_bytes([
        body[count_off],
        body[count_off + 1],
        body[count_off + 2],
        body[count_off + 3],
    ]) as usize;
    if color_count > 1024 {
        return None;
    }
    let data_off = count_off + 4;
    // The trailer opens with a constant marker and the row key again; the
    // records fill everything between `data_off` and it.
    let key = body.get(after_key_off.checked_sub(4)?..after_key_off)?;
    let mut needle = TRAILER_MARKER.to_vec();
    needle.extend_from_slice(key);
    let trailer = data_off
        + body
            .get(data_off..)?
            .windows(needle.len())
            .position(|w| w == needle.as_slice())?;
    let (starts, walked) = record_starts(body, data_off, trailer, color_count)?;
    // Stored order: [B, G, R, A, ...]. Swap to logical (R, G, B, A).
    let palette = starts.iter().map(|&o| [body[o + 2], body[o + 1], body[o], body[o + 3]]).collect();
    let u32_at = |o: usize| body.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let conditions = starts
        .iter()
        .map(|&o| match (walked, body.get(o + 4)) {
            (true, Some(0)) => PaletteCondition::None,
            (true, Some(1)) => u32_at(o + 9).map_or(PaletteCondition::Unknown, PaletteCondition::Knowledge),
            (false, _) => u32_at(o + 4).map_or(PaletteCondition::Unknown, PaletteCondition::ConditionInfoKey),
            _ => PaletteCondition::Unknown,
        })
        .collect();
    // Trailer: marker (`23` + `u32 0x231`), the row key, then a CString.
    let name_at = trailer + needle.len();
    let display_name_paloc_key = u32_at(name_at).and_then(|len| {
        let s = body.get(name_at + 4..name_at + 4 + len as usize)?;
        (!s.is_empty() && s.iter().all(u8::is_ascii_digit)).then(|| String::from_utf8_lossy(s).into_owned())
    });
    Some(RowBody { palette, conditions, display_name_paloc_key })
}

/// First bytes of a dye-color trailer: `23 31 02 00 00`, then the row key.
const TRAILER_MARKER: [u8; 5] = [0x23, 0x31, 0x02, 0x00, 0x00];

/// The start of each of the `count` color records in `body[from..to]`: a
/// record-by-record walk over `BGRA` + an inline condition (2.06) first, then
/// the pre-2.06 8-byte records (`BGRA` + `u32` ConditionInfoKey). `None` when
/// neither fits. The fallback accepts 8-byte records alone: an even split at
/// another size would read colors from the wrong offsets whenever records of
/// mixed length happen to divide the span. The flag says whether the walk
/// (inline conditions) placed them.
fn record_starts(body: &[u8], from: usize, to: usize, count: usize) -> Option<(Vec<usize>, bool)> {
    let span = to.checked_sub(from)?;
    if count == 0 {
        return (span == 0).then(|| (Vec::new(), false));
    }
    let walk = || {
        let mut starts = Vec::with_capacity(count);
        let mut at = from;
        for _ in 0..count {
            starts.push(at);
            at += 4 + inline_condition_len(body.get(at + 4..to)?)?;
        }
        (at == to).then_some(starts)
    };
    walk().map(|s| (s, true)).or_else(|| {
        (span == count * 8).then(|| ((0..count).map(|i| from + i * 8).collect(), false))
    })
}

/// Length of a 2.06 inline condition at the start of `b`: `00` (none) or `01`
/// followed by the 17-byte `CheckKnowledge` bytecode
/// `01 03 24 00 <u32 KnowledgeKey> 01 00 00 00 00 00 00 00 01`, the form the
/// dye table uses. Other bytecode is not decoded (`None`).
fn inline_condition_len(b: &[u8]) -> Option<usize> {
    const TAIL: [u8; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 1];
    match b.first()? {
        0 => Some(1),
        1 if b.get(1..5) == Some(&[1, 3, 0x24, 0][..]) && b.get(9..18) == Some(&TAIL[..]) => Some(18),
        _ => None,
    }
}

#[cfg(test)]
mod record_tests {
    use super::*;

    /// A row in the shape the parser reads: name len 0, key, flag, hash, count,
    /// records, trailer.
    fn row(records: &[Vec<u8>]) -> (Vec<u8>, usize) {
        let key = 0xc882_11f5u32.to_le_bytes();
        let mut b = 0u32.to_le_bytes().to_vec();
        b.extend_from_slice(&key);
        let after_key = b.len();
        b.push(0);
        b.extend_from_slice(&[0x0e, 0x62, 0x0e, 0x6d]);
        b.extend_from_slice(&(records.len() as u32).to_le_bytes());
        for r in records {
            b.extend_from_slice(r);
        }
        b.extend_from_slice(&TRAILER_MARKER);
        b.extend_from_slice(&key);
        b.extend_from_slice(&[2, 0, 0, 0, b'4', b'2']);
        (b, after_key)
    }

    fn knowledge(bgra: [u8; 4], key: u32) -> Vec<u8> {
        let mut r = bgra.to_vec();
        r.extend_from_slice(&[1, 1, 3, 0x24, 0]);
        r.extend_from_slice(&key.to_le_bytes());
        r.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0, 1]);
        r
    }

    #[test]
    fn reads_uniform_and_mixed_records() {
        // 2.06: every record 22 bytes.
        let (b, k) = row(&[knowledge([3, 2, 1, 255], 1_001_287), knowledge([6, 5, 4, 255], 1_000_294)]);
        assert_eq!(parse_palette_after_key(&b, k).unwrap(), [[1, 2, 3, 255], [4, 5, 6, 255]]);
        // Pre-2.06: 8-byte records (BGRA + u32 ConditionInfoKey).
        let (b, k) = row(&[vec![3, 2, 1, 255, 0xef, 0x63, 0x0f, 0], vec![6, 5, 4, 255, 0xf5, 0x63, 0x0f, 0]]);
        assert_eq!(parse_palette_after_key(&b, k).unwrap(), [[1, 2, 3, 255], [4, 5, 6, 255]]);
        // Mixed sizes: a color without a condition (`00`) next to two gated ones.
        let (b, k) = row(&[
            knowledge([3, 2, 1, 255], 1),
            vec![9, 8, 7, 255, 0],
            knowledge([6, 5, 4, 255], 2),
        ]);
        assert_eq!(
            parse_palette_after_key(&b, k).unwrap(),
            [[1, 2, 3, 255], [7, 8, 9, 255], [4, 5, 6, 255]]
        );
    }

    #[test]
    fn reads_conditions_and_name_key() {
        // 2.06: a gated color, an ungated one.
        let (b, k) = row(&[knowledge([3, 2, 1, 255], 1_001_287), vec![9, 8, 7, 255, 0]]);
        let r = parse_row_after_key(&b, k).unwrap();
        assert_eq!(r.conditions, [PaletteCondition::Knowledge(1_001_287), PaletteCondition::None]);
        assert_eq!(r.display_name_paloc_key.as_deref(), Some("42"));
        // Pre-2.06: 8-byte records carry a ConditionInfoKey.
        let (b, k) = row(&[vec![3, 2, 1, 255, 0xef, 0x63, 0x0f, 0], vec![6, 5, 4, 255, 0xf5, 0x63, 0x0f, 0]]);
        let r = parse_row_after_key(&b, k).unwrap();
        assert_eq!(
            r.conditions,
            [PaletteCondition::ConditionInfoKey(0x000f_63ef), PaletteCondition::ConditionInfoKey(0x000f_63f5)]
        );
    }

    #[test]
    fn refuses_a_condition_it_cannot_walk() {
        let mut other = knowledge([6, 5, 4, 255], 2);
        other[6] = 0x27; // a different function: not walked
        other.push(0); // and a size that no longer splits evenly
        let (b, k) = row(&[knowledge([3, 2, 1, 255], 1), other, vec![9, 8, 7, 255, 0]]);
        assert_eq!(parse_palette_after_key(&b, k), None);
    }
}

#[cfg(test)]
mod tests {
    //! Live-install integration test against the real
    //! `dyecolorgroupinfo.pabgb` + `.pabgh`. Pins the row keys so a
    //! patch changing the row layout is caught. Skips cleanly when the
    //! game install isn't present.

    use super::*;

    /// (key, expected internal name), in on-disk PABGH order.
    const KNOWN: &[(u32, &str)] = &[
        (0xc88211f5, "Her_Color_Group_I"),
        (0xdc274476, "Dem_Color_Group_I"),
        (0x068f0cce, "Dem_Color_Group_II"),
        (0x40707e94, "Dem_Color_Group_III"),
        (0x001835e0, "Kwe_Color_Group_I"),
        (0xa7ec4d9b, "Del_Color_Group_I"),
        (0x2d0517c9, "Cal_Color_Group_I"),
        (0x2a85f874, "Por_Color_Group_I"),
        (0x4f40e9d2, "Tom_Color_Group_I"),
        (0x47564f94, "Bar_Color_Group_I"),
    ];

    fn extract_pair() -> Option<(Vec<u8>, Vec<u8>)> {
        super::extract_pair_for_tests()
    }

    /// Dye consumable → applied RGBA probe.
    ///
    /// Checks that the 109-position gradient stored on each
    /// `Color_Group` row is exactly the set of selectable colors the
    /// in-game NPC dye menu offers under that theme: the observed
    /// slot103 RGBs (applied dyes) must hit *exact* positions inside
    /// the gradient — no interpolation.
    ///
    /// This probe extracts the raw color_data bytes for
    /// `Her_Color_Group_I` + `Por_Color_Group_I`, walks the 109
    /// records, and checks whether each of the 11 slot103-observed
    /// RGBs (6 Hernand-reds + 5 Pororin-olives, from the
    /// `_probe_item_dye_data_with_mercenary_resolution` dump) lands
    /// on an exact position. Successful match → the gradient is the
    /// dye-picker source-of-truth.
    ///
    /// Run: `cargo test --lib --features c_abi
    ///       dye_gradient_vs_slot103_rgbs -- --ignored --nocapture`
    /// (no c_abi gate strictly needed — it's a pure parser probe.)
    ///
    /// This probe reads the pre-2.06 layout only: it parses the raw PABGH
    /// (no `legacy_pair` rebuild), steps fixed 8-byte records, and compares
    /// the stored bytes to RGB without the BGRA swap. On 2.06 data its
    /// positions are wrong. The palette tests below go through
    /// [`parse_dye_color_group_info_lossy`] and are the ones to trust.
    #[test]
    #[ignore = "investigation only — dye gradient vs slot103 observed RGBs"]
    fn dye_gradient_vs_slot103_rgbs() {
        let Some((pabgb, pabgh)) = extract_pair() else {
            eprintln!("skipping: no game install");
            return;
        };
        // Re-walk the PABGH index manually so we can pull the
        // gradient bytes for individual rows.
        let index = crate::skill_info::parse_pabgh(&pabgh).expect("parse pabgh");
        let ranges = crate::skill_info::entry_ranges(&index, pabgb.len());

        // Target keys + their slot103-observed RGBs from the dye probe.
        type Target = (u32, &'static str, &'static [(u8, u8, u8)]);
        let targets: &[Target] = &[
            (
                0xc88211f5,
                "Her_Color_Group_I",
                &[
                    (0xa6, 0x57, 0x57),  // #a65757
                    (0xf2, 0x21, 0x21),  // #f22121
                    (0xd9, 0x85, 0x85),  // #d98585
                    (0xd9, 0x99, 0x99),  // #d99999
                    (0x59, 0x44, 0x44),  // #594444
                    (0xa6, 0x48, 0x48),  // #a64848
                ],
            ),
            (
                0x2a85f874,
                "Por_Color_Group_I",
                &[
                    (0x73, 0x6e, 0x3f),  // #736e3f
                    (0x40, 0x39, 0x13),  // #403913
                    (0x59, 0x54, 0x2a),  // #59542a
                    (0x73, 0x6a, 0x15),  // #736a15
                    (0x8c, 0x85, 0x30),  // #8c8530
                ],
            ),
        ];

        for &(target_key, target_name, observed_rgbs) in targets {
            // Find the row body for target_key.
            let Some((_, (start, end))) = index.iter().zip(ranges.iter()).find(|(e, _)| e.key == target_key)
            else {
                eprintln!("\n[{target_name}] row not found");
                continue;
            };
            let body = &pabgb[*start..*end];
            if body.len() < 12 { continue; }
            let head = read_row_head(body, 4).expect("row head");
            assert_eq!(head.key, target_key);
            // After key + 1-byte flag + 4-byte icon key we hit color_count,
            // then the records (8 bytes each before 2.06).
            let flag = body[head.body_at];
            let color_count_off = head.body_at + 5;
            let color_count = u32::from_le_bytes([
                body[color_count_off],
                body[color_count_off + 1],
                body[color_count_off + 2],
                body[color_count_off + 3],
            ]) as usize;
            let color_data_off = color_count_off + 4;
            eprintln!(
                "\n[{target_name}] key=0x{target_key:08x} flag={flag} color_count={color_count} color_data_off={color_data_off}",
            );

            // Walk every position and check exact match.
            for (rgb_idx, (r, g, b)) in observed_rgbs.iter().enumerate() {
                let mut found_at: Option<usize> = None;
                for i in 0..color_count {
                    let off = color_data_off + i * 8;
                    if off + 4 > body.len() { break; }
                    let pr = body[off];
                    let pg = body[off + 1];
                    let pb = body[off + 2];
                    if pr == *r && pg == *g && pb == *b {
                        found_at = Some(i);
                        break;
                    }
                }
                match found_at {
                    Some(i) => {
                        // Dump the full 8-byte record for context.
                        let off = color_data_off + i * 8;
                        let rec = &body[off..off + 8];
                        eprintln!(
                            "  observed[{rgb_idx}] #{r:02x}{g:02x}{b:02x} -> position {i:>3} (record bytes {rec:02x?})",
                        );
                    }
                    None => {
                        // Find the closest position by L1 distance for diagnostic.
                        let mut best = (usize::MAX, u32::MAX, [0u8; 3]);
                        for i in 0..color_count {
                            let off = color_data_off + i * 8;
                            if off + 3 > body.len() { break; }
                            let pr = body[off];
                            let pg = body[off + 1];
                            let pb = body[off + 2];
                            let d = (pr as i32 - *r as i32).unsigned_abs()
                                + (pg as i32 - *g as i32).unsigned_abs()
                                + (pb as i32 - *b as i32).unsigned_abs();
                            if d < best.1 { best = (i, d, [pr, pg, pb]); }
                        }
                        eprintln!(
                            "  observed[{rgb_idx}] #{r:02x}{g:02x}{b:02x} -> NO EXACT MATCH (closest position {} L1={} RGB=#{:02x}{:02x}{:02x})",
                            best.0, best.1, best.2[0], best.2[1], best.2[2],
                        );
                    }
                }
            }

            // Dump every gradient position so we can eyeball what
            // the 109 records actually contain.
            eprintln!("  all {} gradient positions:", color_count);
            for i in 0..color_count {
                let off = color_data_off + i * 8;
                if off + 8 > body.len() { break; }
                let rec = &body[off..off + 8];
                eprintln!(
                    "    [{i:>3}] RGBA=#{:02x}{:02x}{:02x}{:02x}  tail={:02x?}",
                    rec[0], rec[1], rec[2], rec[3], &rec[4..],
                );
            }
        }
    }

    #[test]
    fn dye_color_group_info_lossy_live() {
        let Some((pabgb, pabgh)) = extract_pair() else {
            eprintln!("skipping dye_color_group_info_lossy_live: no game install");
            return;
        };
        let entries = parse_dye_color_group_info_lossy(&pabgb, &pabgh);
        println!(
            "parsed {} dyecolorgroupinfo entries from {} pabgb bytes",
            entries.len(),
            pabgb.len()
        );
        // A loose floor, so a patch adding color groups doesn't
        // false-fail.
        assert!(
            entries.len() >= 5,
            "expected >=5 dyecolorgroupinfo entries, got {}",
            entries.len()
        );

        let by_key: std::collections::HashMap<u32, &str> = entries
            .iter()
            .map(|e| (e.key, e.name.as_str()))
            .collect();
        for &(key, expected) in KNOWN {
            assert_eq!(
                by_key.get(&key).copied(),
                Some(expected),
                "DyeColorGroupInfoKey 0x{key:08x} mismatch",
            );
        }
    }
}

/// Hand-written `dyecolorgroupinfo` rows, laid out as the module docs describe
/// them. The C ABI tests build their tables from the same helpers.
#[cfg(test)]
pub(crate) mod test_rows {
    use crate::test_synthetic::lp;

    /// A 2.06 color, given as RGBA and stored as BGRA. `Some(key)` gates it
    /// behind `CheckKnowledge(key)`.
    pub(crate) fn color([r, g, b, a]: [u8; 4], knowledge: Option<u32>) -> Vec<u8> {
        let mut out = vec![b, g, r, a];
        match knowledge {
            None => out.push(0),
            Some(key) => {
                out.extend([1, 1, 3, 0x24, 0]);
                out.extend(key.to_le_bytes());
                out.extend([1, 0, 0, 0, 0, 0, 0, 0, 1]);
            }
        }
        out
    }

    /// A row after its key: flag, icon key, color count, colors, then the
    /// trailer (marker, the key again, the display name's PALOC key).
    pub(crate) fn rest(key: u32, colors: &[Vec<u8>], paloc_key: &str) -> Vec<u8> {
        let mut b = vec![0, 0x0e, 0x62, 0x0e, 0x6d];
        b.extend((colors.len() as u32).to_le_bytes());
        b.extend(colors.concat());
        b.extend([0x23, 0x31, 0x02, 0, 0]);
        b.extend(key.to_le_bytes());
        b.extend(lp(paloc_key));
        b
    }
}

#[cfg(test)]
mod synthetic_tests {
    use super::test_rows::{color, rest};
    use super::*;
    use crate::test_synthetic::{row, table_206, table_legacy};

    const RED: [u8; 4] = [0xf2, 0x21, 0x20, 0xff];
    const TEAL: [u8; 4] = [1, 2, 3, 0xff];

    #[test]
    fn both_table_layouts_read_every_field() {
        let a = [color(RED, Some(1_001_287)), color(TEAL, None)];
        let rows = [
            row(0xc000_0001, "Test_Color_Group_I", rest(0xc000_0001, &a, "123456")),
            row(7, "Test_Color_Group_II", rest(7, &[], "789")),
        ];
        for (body, header) in [table_206(&rows, 2, 4), table_legacy(&rows, 2, 4)] {
            let got = parse_dye_color_group_info_lossy(&body, &header);
            assert_eq!(got.len(), 2);
            assert_eq!((got[0].key, got[0].name.as_str()), (0xc000_0001, "Test_Color_Group_I"));
            assert_eq!(got[0].palette, [RED, TEAL]);
            assert_eq!(got[0].conditions, [PaletteCondition::Knowledge(1_001_287), PaletteCondition::None]);
            assert_eq!(got[0].display_name_paloc_key.as_deref(), Some("123456"));
            // A row without colors still names its theme.
            assert_eq!((got[1].key, got[1].palette.len()), (7, 0));
            assert_eq!(got[1].display_name_paloc_key.as_deref(), Some("789"));
        }
    }

    /// A row whose colors do not read stays in the table, with an empty
    /// palette instead of a misread one.
    #[test]
    fn an_unreadable_palette_leaves_the_row_named_and_empty() {
        let good = rest(7, &[color(RED, None), color(TEAL, None)], "789");
        let parse = |r: Vec<u8>| {
            let (body, header) = table_206(&[row(7, "Test_Group", r)], 2, 4);
            let mut got = parse_dye_color_group_info_lossy(&body, &header);
            assert_eq!(got.len(), 1);
            assert_eq!((got[0].key, got[0].name.as_str()), (7, "Test_Group"));
            got.remove(0)
        };
        assert_eq!(parse(good.clone()).palette, [RED, TEAL]);

        // The color count sits after the flag and the icon key.
        let with_count = |n: u32| {
            let mut r = good.clone();
            r[5..9].copy_from_slice(&n.to_le_bytes());
            r
        };
        // 1,025 whole records: the cap is what refuses them.
        let too_many = rest(7, &vec![color(RED, None); 1025], "789");
        let cases = [
            ("too short for a count", good[..8].to_vec()),
            ("no trailer", good[..good.len() - 8].to_vec()),
            ("trailer of another key", rest(8, &[color(RED, None)], "789")),
            ("count 0 over two records", with_count(0)),
            ("one record too few", with_count(1)),
            ("one record too many", with_count(3)),
            ("1,025 colors", too_many),
        ];
        for (what, r) in cases {
            let e = parse(r);
            assert!(e.palette.is_empty() && e.conditions.is_empty(), "{what}");
            assert_eq!(e.display_name_paloc_key, None, "{what}");
        }
        assert_eq!(parse(rest(7, &vec![color(RED, None); 1024], "789")).palette.len(), 1024);
    }

    /// Pre-2.06 records hold a condition key each, however many there are.
    #[test]
    fn legacy_records_keep_their_condition_keys() {
        let old = |[r, g, b, a]: [u8; 4]| [&[b, g, r, a][..], &1_008_623u32.to_le_bytes()].concat();
        for colors in [vec![RED], vec![RED, TEAL]] {
            let records: Vec<_> = colors.iter().map(|&c| old(c)).collect();
            let (body, header) = table_legacy(&[row(7, "Test_Group", rest(7, &records, "789"))], 2, 4);
            let got = parse_dye_color_group_info_lossy(&body, &header);
            assert_eq!(got[0].palette, colors);
            assert_eq!(got[0].conditions, vec![PaletteCondition::ConditionInfoKey(1_008_623); colors.len()]);
        }
    }

    /// The trailer string is a decimal PALOC key; anything else is no key.
    #[test]
    fn a_trailer_that_is_not_a_decimal_key_gives_no_display_name() {
        let parse = |r: Vec<u8>| {
            let (body, header) = table_206(&[row(7, "Test_Group", r)], 2, 4);
            parse_dye_color_group_info_lossy(&body, &header).remove(0)
        };
        let whole = rest(7, &[color(RED, None)], "789");
        for r in [
            rest(7, &[color(RED, None)], ""),
            rest(7, &[color(RED, None)], "12a4"),
            whole[..whole.len() - 1].to_vec(),
            whole[..whole.len() - 5].to_vec(),
        ] {
            let e = parse(r);
            assert_eq!(e.palette, [RED]);
            assert_eq!(e.display_name_paloc_key, None);
        }
    }

    #[test]
    fn a_row_without_a_usable_head_is_dropped_alone() {
        let r = |key| rest(key, &[color(RED, None)], "789");
        let long = "n".repeat(129);
        let rows = [row(1, "", r(1)), row(2, &long, r(2)), row(3, &long[..128], r(3)), row(4, "Last", r(4))];
        let (body, header) = table_206(&rows, 2, 4);
        let keys = |body: &[u8], header: &[u8]| -> Vec<u32> {
            parse_dye_color_group_info_lossy(body, header).iter().map(|e| e.key).collect()
        };
        assert_eq!(keys(&body, &header), [3, 4]);

        // Legacy header: u16 count, then (u32 key, u32 offset) per row.
        let (body, header) = table_legacy(&[row(3, "First", r(3)), row(4, "Last", r(4))], 2, 4);
        assert_eq!(keys(&body, &header), [3, 4]);
        let mut wrong_key = header.clone();
        wrong_key[2] = 77;
        assert_eq!(keys(&body, &wrong_key), [4]);
        // The last row two bytes long holds no head.
        let second_at = u32::from_le_bytes(header[14..18].try_into().unwrap()) as usize;
        assert_eq!(keys(&body[..second_at + 2], &header), [3]);
        let mut past_the_end = header.clone();
        past_the_end[14..18].copy_from_slice(&(body.len() as u32 + 1).to_le_bytes());
        assert!(keys(&body, &past_the_end).iter().all(|&k| k != 4));
        assert!(keys(&body, &header[..header.len() - 1]).is_empty());
    }
}
