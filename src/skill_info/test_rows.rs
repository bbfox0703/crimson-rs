//! Hand-built skill entries for tests that run without the game: an entry is
//! `[len][name][key][head][buff matrix][tail]`, and the 2.06 layout moves the
//! name to the header (`test_synthetic::table_206`).
//!
//! Test-only.

use super::SkillFormat;
use crate::item_info::test_rows::le;

/// The 49 bytes ahead of the buff matrix: nine flags, nine u32s, `is_blocked`
/// and its three pad bytes, each with a value of its own.
pub(crate) fn head() -> Vec<u8> {
    let u32s: Vec<u8> = (1010u32..1019).flat_map(u32::to_le_bytes).collect();
    le![(10..19).collect::<Vec<u8>>(), u32s, vec![20u8, 21, 22, 23]]
}

/// The fields behind the matrix, every list populated and every value distinct.
/// No graph value reads as a list count the boundary probe accepts, so the tail
/// parses from its true start alone; small ones would let an earlier start
/// parse to the end too.
pub(crate) fn tail() -> Vec<u8> {
    let stat = |n: u32| le![n as u8, n + 1, 7u8, -i64::from(n), n + 2, n + 3];
    le![
        // The two graphs.
        -1i64, -2i64, -3i64, 1004u32, -5i64, -6i64, -7i64, 1008u32,
        2u32, 101u32, 102u32, 1u32, 103u32,
        1u32, stat(50), 1u32, 104u32, -105i64, 2u32, stat(60), stat(70),
        // `use_battery_stat`, then the reserve slots and the group keys.
        106i64, 1u32, 107u32, 2u32, 108u16, 109u16,
        "dev name", "dev description", 110u32,
    ]
}

/// A non-null buff: flag 0, then the common base with `cond` as the bytes of
/// `field_60` and `sub` as the subclass tail.
pub(crate) fn buff(format: SkillFormat, type_id: u8, cond: &[u8], sub: &[u8]) -> Vec<u8> {
    let field_58 = if format == SkillFormat::NoField58 { vec![] } else { vec![58u8] };
    le![
        0u8, type_id, 12u32, 16u32, 20u8, 21u8, -24i64, 32i64, 40i64, "f48", 56u32, field_58, cond.to_vec(),
        62u32, 64u32, 66u32, 68u8, 69u8, 88u32, 90u32, 2u32, 961u32, 962u32,
        128u32, 72u32, 76u32, 80u32, 84u32, 1u32, 1121u32, 132u8, 136u32, sub.to_vec(),
    ]
}

/// A 2.06 buff without a condition.
pub(crate) fn plain_buff(type_id: u8, sub: &[u8]) -> Vec<u8> {
    buff(SkillFormat::InlineCondition, type_id, &[0], sub)
}

/// The buff matrix: a level count, then a buff count and the buffs per level.
pub(crate) fn matrix(levels: &[&[Vec<u8>]]) -> Vec<u8> {
    let mut out = le![levels.len() as u32];
    for level in levels {
        out.extend(le![level.len() as u32, level.concat()]);
    }
    out
}

/// What follows an entry's name and key.
pub(crate) fn entry(matrix: Vec<u8>) -> Vec<u8> {
    le![head(), matrix, tail()]
}
