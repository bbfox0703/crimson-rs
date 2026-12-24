//! `skill.pabgb` + `skill.pabgh` parser for Crimson Desert.
//!
//! Field layout follows the game's `SkillInfo::readEntryFields` and the
//! `BuffData` factory, as ported from the GameMods `skillinfo_parser.py`.
//!
//! Scope notes
//! -----------
//!
//! - The `BuffData` subclass tail size depends on `type_id` (0..=119)
//!   and is **not statically known** for every value. The loader
//!   brute-forces sizes 0..500 and caches per-type_id; entries whose
//!   subclass cannot be resolved fall back to a raw blob path that
//!   preserves bytes for roundtrip but loses semantic structure.
//! - Format flag `field_58` is absent in the oldest format
//!   ([`SkillFormat::NoField58`]). We auto-detect by probing the first
//!   non-null buff entry.
//! - An entry is laid out `[len][name][key][head][buff matrix][tail]`, where
//!   head and tail are the post-buff fields split around the matrix (see
//!   `post_buff`).
//! - 2.06 inlined conditions: `BuffData.field_60`, a `u32 ConditionInfoKey`
//!   in the older formats, is `00` (none) or `01` + bytecode
//!   ([`SkillFormat::InlineCondition`]). The bytecode's length depends on each
//!   function's argument layout, which is not decoded, so the loader probes
//!   for it the same way it probes tail sizes: a length counts only if the
//!   rest of the entry then parses to its end.
//! - Tail sizes for the same `type_id` differ between game versions, so the
//!   brute-force probe stays: hard-coded sizes would silently break other
//!   versions.

mod buff_data;
mod pabgh;
pub(crate) mod post_buff;
#[cfg(test)]
pub(crate) mod test_rows;

pub use buff_data::{BuffData, BuffDataBody, SkillFormat, TailSizeCache};
pub(crate) use pabgh::offset_ranges;
pub use pabgh::{SkillIndexEntry, entry_ranges, parse_pabgh, write_pabgh};
pub use post_buff::{EntryHead, Graph, PostBuff, ResourceItem, ResourceStat};

use std::io;

use crate::binary::{BinaryRead, BinaryWrite};

const PROBE_MAX_TAIL: usize = 500;

/// Buffs one probe may walk over before it gives up and the entry stays raw.
/// A bound against made-up tables: the 2.07.03 base table needs about 1,100.
const PROBE_MAX_WALK: usize = 1_000_000;

/// The flag of a null buff; 0 says a body follows. Any other value means the
/// buff matrix is being read from the wrong place.
const NULL_BUFF: u8 = 1;

/// One skill entry. Carries enough to round-trip the original bytes.
#[derive(Debug, Clone)]
pub struct SkillEntry {
    pub key: u32,
    /// Raw name bytes (`u32 len + len bytes`, no terminator).
    pub name_bytes: Vec<u8>,
    pub unk_post_key: u8,
    pub is_blocked: u8,
    pub pad_01: [u8; 3],
    /// Decoded buff matrix; `None` when the raw fallback is used.
    pub buff_level_list: Option<Vec<Vec<BuffData>>>,
    /// Raw buff blob preserved for entries the probe could not resolve.
    /// Mutually exclusive with `buff_level_list`. The bytes run from the end
    /// of the entry head up to (but not including) the post-buff tail.
    pub buff_raw_fallback: Option<Vec<u8>>,
    pub post_buff: PostBuff,
}

/// Parsed `skill.pabgh` + `skill.pabgb` pair.
#[derive(Debug, Clone)]
pub struct SkillData {
    pub entries: Vec<SkillEntry>,
    pub format: SkillFormat,
    /// On-disk PABGH order — entries are stored in this same order.
    /// Kept for `write` to reproduce the exact byte layout. On a 2.06 table
    /// this is the index of the table rebuilt in the pre-2.06 layout.
    pub index_order: Vec<SkillIndexEntry>,
    /// 2.06+: each row's index, in `index_order` order. `Some` means the
    /// table came in the 2.06 layout (names in the header, `[key][u32 row
    /// index]` opening every row) and `write` produces that layout again.
    pub row_indices: Option<Vec<u32>>,
}

/// Result of [`probe_entry_failures`].
///
/// Test-only: `skill_info` is a private module, so a diagnostic that only the
/// `_probe_skill_entry_failures` test calls would otherwise trip the crate's
/// `-D dead_code` clippy gate under `--features c_abi,python`.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct EntryFailureReport {
    pub total: usize,
    /// `(entry_index, key, error message)` for every entry that failed.
    pub failures: Vec<(usize, u32, String)>,
}

/// Walk every entry independently and collect the ones that fail to parse.
///
/// [`SkillData::parse`] aborts on the first bad entry, so on a new game
/// patch it cannot tell "one odd new skill" from "systematic schema
/// drift". This keeps going, which is the first question to answer before
/// starting any skill RE. Errors only for problems that make per-entry
/// probing impossible at all (bad PABGH, no format detected).
#[cfg(test)]
pub fn probe_entry_failures(pabgh: &[u8], pabgb: &[u8]) -> io::Result<EntryFailureReport> {
    let is_206 = crate::binary::static_header::to_legacy_layout(pabgb, pabgh).is_some();
    let (pabgb, pabgh) = crate::binary::static_header::legacy_pair(pabgb, pabgh);
    let (pabgb, pabgh): (&[u8], &[u8]) = (&pabgb, &pabgh);
    let index = parse_pabgh(pabgh)?;
    let ranges = entry_ranges(&index, pabgb.len());
    let format = if is_206 {
        SkillFormat::InlineCondition
    } else {
        detect_format(pabgb, &index, &ranges)?
    };

    let mut cache = tail_sizes_of_single_buffs(pabgb, &ranges, format);
    let mut failures = Vec::new();
    for (i, &(start, end)) in ranges.iter().enumerate() {
        if start > end || end > pabgb.len() {
            failures.push((i, index[i].key, format!("bad range [{start}, {end})")));
            continue;
        }
        if let Err(e) = parse_skill_entry(&pabgb[start..end], format, &mut cache) {
            failures.push((i, index[i].key, e.to_string()));
        }
    }
    Ok(EntryFailureReport { total: ranges.len(), failures })
}

impl SkillData {
    /// Parse both files, returning entries in PABGH on-disk order. A 2.06
    /// pair (names in the header) is rebuilt in the pre-2.06 layout first and
    /// its row indices kept, so `write` returns the 2.06 layout.
    pub fn parse(pabgh: &[u8], pabgb: &[u8]) -> io::Result<Self> {
        use crate::binary::static_header::{row_indices, to_legacy_layout};
        if let Some(t) = to_legacy_layout(pabgb, pabgh) {
            let rows = row_indices(pabgb, pabgh).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "skill: unreadable 2.06 row index")
            })?;
            // A 2.06 table also carries the 2.06 `BuffData` (inline conditions).
            let mut data = Self::parse_legacy(&t.header, &t.body, Some(SkillFormat::InlineCondition))?;
            data.row_indices = Some(rows);
            return Ok(data);
        }
        Self::parse_legacy(pabgh, pabgb, None)
    }

    /// Parse a pair in the pre-2.06 layout (`[u32 len][name][key]` rows).
    /// `format` is detected when `None`.
    fn parse_legacy(pabgh: &[u8], pabgb: &[u8], format: Option<SkillFormat>) -> io::Result<Self> {
        let index = parse_pabgh(pabgh)?;
        if index.is_empty() && !pabgb.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("skill: the index lists no rows for a body of {} bytes", pabgb.len()),
            ));
        }
        let ranges = entry_ranges(&index, pabgb.len());

        let format = match format {
            Some(f) => f,
            None => detect_format(pabgb, &index, &ranges)?,
        };

        let mut cache = tail_sizes_of_single_buffs(pabgb, &ranges, format);
        let mut entries = Vec::with_capacity(index.len());
        for (i, &(start, end)) in ranges.iter().enumerate() {
            if start > end || end > pabgb.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "entry {} (key={}): bad range [{}, {}) vs len {}",
                        i, index[i].key, start, end, pabgb.len()
                    ),
                ));
            }
            let entry = parse_skill_entry(&pabgb[start..end], format, &mut cache)
                .map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        format!("entry {} (key={}): {}", i, index[i].key, e),
                    )
                })?;
            entries.push(entry);
        }

        Ok(SkillData {
            entries,
            format,
            index_order: index,
            row_indices: None,
        })
    }

    /// Serialise back to `(pabgh_bytes, pabgb_bytes)`. The PABGH on-disk
    /// order is preserved — pass an unmodified `SkillData` from `parse`
    /// for byte-identical roundtrip.
    pub fn write(&self) -> io::Result<(Vec<u8>, Vec<u8>)> {
        // Serialise each entry, recompute its offset within pabgb in the
        // on-disk index order. (For real game files the on-disk order is
        // already offset-sorted, so this just lays bytes out sequentially.)
        if self.entries.len() != self.index_order.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "entries len {} != index_order len {}",
                    self.entries.len(),
                    self.index_order.len()
                ),
            ));
        }

        let mut pabgb = Vec::new();
        let mut new_index = Vec::with_capacity(self.entries.len());
        for (entry, idx) in self.entries.iter().zip(self.index_order.iter()) {
            let offset = pabgb.len() as u32;
            write_skill_entry(&mut pabgb, entry, self.format)?;
            new_index.push(SkillIndexEntry {
                key: idx.key,
                offset,
            });
        }
        let pabgh = write_pabgh(&new_index)?;
        if let Some(rows) = &self.row_indices {
            let (body, header) =
                crate::binary::static_header::from_legacy_layout(&pabgb, &pabgh, 2, 4, rows)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "skill: cannot rebuild the 2.06 layout (row_indices length or a row head)",
                        )
                    })?;
            return Ok((header, body));
        }
        Ok((pabgh, pabgb))
    }
}

/// Tail sizes from the entries that hold exactly one buff, without an inline
/// condition. There the tail is the one unknown; in an entry with several, a
/// longer tail can swallow what follows it and still reach the entry's end. The first size found for a type stays.
fn tail_sizes_of_single_buffs(pabgb: &[u8], ranges: &[(usize, usize)], format: SkillFormat) -> TailSizeCache {
    let mut sizes = TailSizeCache::new();
    for &(start, end) in ranges {
        let Some(body) = pabgb.get(start..end).and_then(entry_body) else { continue };
        let _ = learn_single_buff(body, format, &mut sizes);
    }
    sizes
}

/// Adds the tail size of `body`'s buff to `sizes` if it is the only one there.
/// An error is an entry that does not read; the caller's own parse reports it.
fn learn_single_buff(body: &[u8], format: SkillFormat, sizes: &mut TailSizeCache) -> io::Result<()> {
    let mut p = 0;
    post_buff::read_entry_head(body, &mut p)?;
    if u32::read_from(body, &mut p)? != 1 || u32::read_from(body, &mut p)? != 1 || u8::read_from(body, &mut p)? != 0 {
        return Ok(());
    }
    if buff_data::inline_condition_at(body, p, format)?.is_none() {
        read_buff(body, p, (0, 0), format, sizes)?;
    }
    Ok(())
}

// ── Per-entry parse / write ───────────────────────────────────────────────

/// Parse a single skill entry from a `[start, end)` slice of the pabgb.
fn parse_skill_entry(
    entry_bytes: &[u8],
    format: SkillFormat,
    cache: &mut TailSizeCache,
) -> io::Result<SkillEntry> {
    let mut p: usize = 0;
    let name_bytes = read_name_bytes(entry_bytes, &mut p)?;
    let key = u32::read_from(entry_bytes, &mut p)?;

    let body = &entry_bytes[p..];
    let (head, buff_level_list, buff_raw_fallback, post_buff) = parse_body(body, format, cache)?;

    Ok(SkillEntry {
        key,
        name_bytes,
        unk_post_key: head.unk_post_key,
        is_blocked: head.is_blocked,
        pad_01: head.pad_01,
        buff_level_list,
        buff_raw_fallback,
        post_buff,
    })
}

fn write_skill_entry<W: io::Write>(
    w: &mut W,
    entry: &SkillEntry,
    format: SkillFormat,
) -> io::Result<()> {
    write_name_bytes(w, &entry.name_bytes)?;
    entry.key.write_to(w)?;

    let head = EntryHead {
        unk_post_key: entry.unk_post_key,
        is_blocked: entry.is_blocked,
        pad_01: entry.pad_01,
    };
    post_buff::write_entry_head(w, &head, &entry.post_buff)?;

    if let Some(raw) = &entry.buff_raw_fallback {
        // Raw path: write the preserved blob (already includes level_count
        // + per-level/per-buff bytes).
        w.write_all(raw)?;
    } else if let Some(levels) = &entry.buff_level_list {
        (levels.len() as u32).write_to(w)?;
        for level in levels {
            (level.len() as u32).write_to(w)?;
            for bd in level {
                buff_data::write_buff_data(w, bd)?;
            }
        }
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "entry has neither buff_level_list nor buff_raw_fallback",
        ));
    }

    post_buff::write_post_buff_tail(w, &entry.post_buff)?;
    let _ = format; // currently unused at the entry level; kept for symmetry.
    Ok(())
}

// ── Body parser (the messy bit: probing + fallback) ───────────────────────

#[allow(clippy::type_complexity)]
fn parse_body(
    body: &[u8],
    format: SkillFormat,
    cache: &mut TailSizeCache,
) -> io::Result<(
    EntryHead,
    Option<Vec<Vec<BuffData>>>,
    Option<Vec<u8>>,
    PostBuff,
)> {
    let body_end = body.len();
    let mut head_end = 0;
    let (head, mut post_buff) = post_buff::read_entry_head(body, &mut head_end)?;

    let parse_attempt = try_parse_buff_levels(body, head_end, format, cache);

    let (buff_level_list, buff_raw_fallback, mut p_after_buffs) = match parse_attempt {
        Ok((levels, after)) => (Some(levels), None, after),
        Err(_) => {
            // Brute-force: find a position where the post-buff tail parses
            // cleanly to body_end.
            let pb_start = find_post_buff_start(body, head_end + 4).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "could not locate post-buff boundary for raw fallback",
                )
            })?;
            (None, Some(body[head_end..pb_start].to_vec()), pb_start)
        }
    };

    // Try the tail from the cursor we ended at. If that doesn't reach
    // body_end exactly, fall back to brute-force scan.
    if read_post_buff_strict(body, &mut p_after_buffs, body_end, &mut post_buff).is_err() {
        let pb_start = find_post_buff_start(body, head_end + 4).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "post-buff parse failed and brute-force scan found no boundary",
            )
        })?;
        // If we already had a decoded buff list, demote to raw fallback.
        let raw = body[head_end..pb_start].to_vec();
        let mut p2 = pb_start;
        read_post_buff_strict(body, &mut p2, body_end, &mut post_buff).map_err(|e| {
            io::Error::new(e.kind(), format!("post-buff at fallback start failed: {}", e))
        })?;
        return Ok((head, None, Some(raw), post_buff));
    }

    Ok((head, buff_level_list, buff_raw_fallback, post_buff))
}

fn read_post_buff_strict(
    body: &[u8],
    p: &mut usize,
    body_end: usize,
    post_buff: &mut PostBuff,
) -> io::Result<()> {
    let saved = *p;
    post_buff::read_post_buff_tail(body, p, post_buff)?;
    if *p != body_end {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "post-buff consumed {} bytes (started at {}), body_end={}",
                *p - saved,
                saved,
                body_end
            ),
        ));
    }
    Ok(())
}

/// Walk every buff in every level using the cache + per-type_id probing.
/// Returns the decoded matrix and the cursor position after the buff list.
fn try_parse_buff_levels(
    body: &[u8],
    mut p: usize,
    format: SkillFormat,
    cache: &mut TailSizeCache,
) -> io::Result<(Vec<Vec<BuffData>>, usize)> {
    let level_count = u32::read_from(body, &mut p)? as usize;
    if level_count > 100 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("implausible level_count={}", level_count),
        ));
    }
    let mut levels = Vec::with_capacity(level_count);
    for lev in 0..level_count {
        let buff_count = u32::read_from(body, &mut p)? as usize;
        if buff_count > 200 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("implausible buff_count={}", buff_count),
            ));
        }
        let mut buffs = Vec::with_capacity(buff_count);
        for bi in 0..buff_count {
            let flag = u8::read_from(body, &mut p)?;
            if flag > NULL_BUFF {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("buff flag {flag} is neither 0 nor 1"),
                ));
            }
            if flag == NULL_BUFF {
                buffs.push(BuffData { flag, body: None });
                continue;
            }
            let remaining = (buff_count - bi - 1, level_count - lev - 1);
            let (body_bd, after) = read_buff(body, p, remaining, format, cache)?;
            p = after;
            buffs.push(BuffData {
                flag: 0,
                body: Some(body_bd),
            });
        }
        levels.push(buffs);
    }
    Ok((levels, p))
}

/// Read one non-null buff at `p` (just after its flag): the common base, then
/// the subclass tail. Probes what the bytes do not say: an uncached tail size
/// (inserted into `cache` once found) and, in the 2.06 format, the length of an
/// inline condition with bytecode. A condition length is accepted only if the
/// rest of the entry then parses to its end. `remaining` is `(buffs left in this
/// level, levels left)`. Returns the buff and the position after it.
fn read_buff(
    body: &[u8],
    p: usize,
    remaining: (usize, usize),
    format: SkillFormat,
    cache: &mut TailSizeCache,
) -> io::Result<(BuffDataBody, usize)> {
    let body_end = body.len();
    let (remaining_buffs, remaining_levels) = remaining;
    let probing = buff_data::inline_condition_at(body, p, format)?.is_some();
    let lengths: Vec<Option<usize>> = if probing {
        (2..=buff_data::MAX_INLINE_CONDITION).map(Some).collect()
    } else {
        vec![None]
    };
    let mut budget = PROBE_MAX_WALK;
    let mut known = RestWalk::new(&mut budget);
    for len in lengths {
        let mut q = p;
        let mut bd = match buff_data::read_common_base_with(body, &mut q, format, len) {
            Ok(bd) => bd,
            Err(_) if probing => continue,
            Err(e) => return Err(e),
        };
        let tid = bd.type_id;
        let tail_size = if let Some(&sz) = cache.get(&tid) {
            if probing
                && !rest_fits(body, q + sz, remaining_buffs, remaining_levels, format, cache, &mut known)
            {
                continue;
            }
            sz
        } else {
            match probe_subclass_tail(body, q, tid, remaining, format, cache, known.budget) {
                Some(sz) => {
                    cache.insert(tid, sz);
                    sz
                }
                None if probing => continue,
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("subclass-tail probe failed for type_id={}", tid),
                    ));
                }
            }
        };
        if q + tail_size > body_end {
            if probing {
                continue;
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "subclass tail of {} bytes for type_id={} would overrun body",
                    tail_size, tid
                ),
            ));
        }
        bd.subclass_tail = body[q..q + tail_size].to_vec();
        return Ok((bd, q + tail_size));
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("no inline-condition length up to {} fits at {p}", buff_data::MAX_INLINE_CONDITION),
    ))
}

/// Try sizes 0..=PROBE_MAX_TAIL for the subclass tail of the current buff, of
/// type `type_id`. A candidate holds for every later buff of that type in the
/// entry too; the other types come from `cache` (no nested probe). The first
/// size with which the rest of the entry parses to its end wins.
fn probe_subclass_tail(
    body: &[u8],
    p_after_common: usize,
    type_id: u8,
    (remaining_buffs, remaining_levels): (usize, usize),
    format: SkillFormat,
    cache: &TailSizeCache,
    budget: &mut usize,
) -> Option<usize> {
    let mut sizes = cache.clone();
    (0..=PROBE_MAX_TAIL).take_while(|sz| p_after_common + sz <= body.len()).find(|&sz| {
        sizes.insert(type_id, sz);
        let at = p_after_common + sz;
        rest_fits(body, at, remaining_buffs, remaining_levels, format, &sizes, &mut RestWalk::new(budget))
    })
}

/// State of the [`rest_fits`] walks behind one candidate.
struct RestWalk<'a> {
    /// Results at the branch points, keyed by `(position, buffs left in the
    /// level, levels left)`.
    memo: std::collections::HashMap<(usize, usize, usize), bool>,
    /// Buffs the probe may still walk over; at 0 nothing fits any more. Shared
    /// by all candidates of one buff.
    budget: &'a mut usize,
}

impl<'a> RestWalk<'a> {
    fn new(budget: &'a mut usize) -> Self {
        Self { memo: Default::default(), budget }
    }
}

/// Whether the rest of the entry from `p` parses to the end of `body`: the
/// buffs left in this level, the levels left, then the post-buff tail. Tail
/// sizes come from `cache` only. A 2.06 inline condition with bytecode is the
/// one thing still unknown, so the walk branches over its possible lengths
/// there (memoized); everywhere else it is a straight loop, so a long buff list
/// does not recurse.
fn rest_fits(
    body: &[u8],
    mut p: usize,
    mut buffs_left: usize,
    mut levels_left: usize,
    format: SkillFormat,
    cache: &TailSizeCache,
    walk: &mut RestWalk,
) -> bool {
    let body_end = body.len();
    loop {
        if buffs_left == 0 {
            if levels_left == 0 {
                return post_buff::try_parse_post_buff_end(body, p) == Some(body_end);
            }
            let Some(bc) = body.get(p..p + 4) else { return false };
            let bc = u32::from_le_bytes([bc[0], bc[1], bc[2], bc[3]]) as usize;
            if bc > 200 {
                return false;
            }
            p += 4;
            buffs_left = bc;
            levels_left -= 1;
            continue;
        }
        let Some(&flag) = body.get(p) else { return false };
        p += 1;
        buffs_left -= 1;
        let Some(left) = walk.budget.checked_sub(1) else { return false };
        *walk.budget = left;
        if flag > NULL_BUFF {
            return false;
        }
        if flag == NULL_BUFF {
            continue;
        }
        match buff_data::inline_condition_at(body, p, format) {
            Err(_) => return false,
            Ok(None) => {
                let Ok(bd) = buff_data::read_common_base(body, &mut p, format) else { return false };
                let Some(&sz) = cache.get(&bd.type_id) else { return false };
                p += sz;
                if p > body_end {
                    return false;
                }
            }
            Ok(Some(_)) => {
                let key = (p, buffs_left, levels_left);
                if let Some(&v) = walk.memo.get(&key) {
                    return v;
                }
                let mut fits = false;
                for len in 2..=buff_data::MAX_INLINE_CONDITION {
                    let mut q = p;
                    let Ok(bd) = buff_data::read_common_base_with(body, &mut q, format, Some(len)) else {
                        continue;
                    };
                    let Some(&sz) = cache.get(&bd.type_id) else { continue };
                    if q + sz <= body_end && rest_fits(body, q + sz, buffs_left, levels_left, format, cache, walk) {
                        fits = true;
                        break;
                    }
                }
                walk.memo.insert(key, fits);
                return fits;
            }
        }
    }
}

/// Brute-force scan for the post-buff start position. Tries every offset
/// from `min_start` upward; the first one whose `try_parse_post_buff_end`
/// hits `body.len()` AND whose strict parse succeeds is returned.
fn find_post_buff_start(body: &[u8], min_start: usize) -> Option<usize> {
    let body_end = body.len();
    for start in min_start..body_end {
        if post_buff::try_parse_post_buff_end(body, start) != Some(body_end) {
            continue;
        }
        let mut p = start;
        let mut scratch = PostBuff::default();
        match post_buff::read_post_buff_tail(body, &mut p, &mut scratch) {
            Ok(()) if p == body_end => return Some(start),
            _ => continue,
        }
    }
    None
}

// ── Format auto-detection ─────────────────────────────────────────────────

/// Detect the BuffData format by probing the first entry that has a
/// non-null first buff. Mirrors Python `_detect_format`: under each
/// candidate format, read the first buff's common base, then brute-force
/// subclass-tail sizes 0..=PROBE_MAX_TAIL looking for one where
/// `try_parse_post_buff_end` reaches body_end exactly. The format that
/// admits any such size wins. Ties resolve to `WithField58` (the order
/// of iteration), which is the modern format and the right default.
fn detect_format(
    pabgb: &[u8],
    index: &[SkillIndexEntry],
    ranges: &[(usize, usize)],
) -> io::Result<SkillFormat> {
    for &candidate in &[SkillFormat::WithField58, SkillFormat::NoField58] {
        for ((start, end), _idx) in ranges.iter().zip(index.iter()) {
            // A header offset past the body skips the entry.
            let Some(entry) = pabgb.get(*start..*end) else { continue };
            let Some(body) = entry_body(entry) else { continue };
            let mut head_end = 0;
            if post_buff::read_entry_head(body, &mut head_end).is_err() {
                continue;
            }
            let mut p = head_end;
            let Ok(level_count) = u32::read_from(body, &mut p) else { continue };
            if level_count == 0 {
                continue;
            }
            let Ok(buff_count) = u32::read_from(body, &mut p) else { continue };
            if buff_count == 0 {
                continue;
            }
            let Ok(flag) = u8::read_from(body, &mut p) else { continue };
            if flag != 0 {
                // First buff is null: nothing to probe in this entry.
                continue;
            }
            // Read common base under `candidate` starting after the flag
            // byte. We don't propagate errors — this is just a probe.
            if buff_data::read_common_base(body, &mut p, candidate).is_err() {
                break; // candidate is wrong shape; try the other candidate
            }
            // Try every plausible subclass tail size.
            for try_sz in 0..=PROBE_MAX_TAIL {
                let test_p = p + try_sz;
                if test_p > body.len() {
                    break;
                }
                if post_buff::try_parse_post_buff_end(body, test_p) == Some(body.len()) {
                    return Ok(candidate);
                }
            }
            // This entry didn't admit a size under this format; stop and
            // try the other candidate (the Python heuristic only probes
            // the first non-null-buff entry it finds).
            break;
        }
    }
    Ok(SkillFormat::WithField58)
}

/// Slice off the body of an entry: skips `u32 name_len + name + u32 key`.
/// Returns `None` if the header is malformed.
fn entry_body(entry: &[u8]) -> Option<&[u8]> {
    entry.get(crate::binary::row_head::read_row_head(entry, 4)?.body_at..)
}

// ── Header helpers ────────────────────────────────────────────────────────

/// Read `u32 len + len bytes`.
pub(crate) fn read_name_bytes(data: &[u8], offset: &mut usize) -> io::Result<Vec<u8>> {
    let len = u32::read_from(data, offset)? as usize;
    if *offset + len > data.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "name_bytes: need {} bytes at {}, have {}",
                len,
                *offset,
                data.len() - *offset
            ),
        ));
    }
    let bytes = data[*offset..*offset + len].to_vec();
    *offset += len;
    Ok(bytes)
}

pub(crate) fn write_name_bytes<W: io::Write>(w: &mut W, bytes: &[u8]) -> io::Result<()> {
    (bytes.len() as u32).write_to(w)?;
    w.write_all(bytes)
}

/// The parser on hand-built entries; nothing here needs the game.
#[cfg(test)]
mod tests {
    use super::test_rows::{buff, entry, head, matrix, plain_buff, tail};
    use super::*;
    use crate::item_info::test_rows::le;
    use crate::test_synthetic::{row, table_206, table_legacy};

    /// `(header, body)` in the 2.06 layout, keys from 1 up.
    fn table(entries: &[Vec<u8>]) -> (Vec<u8>, Vec<u8>) {
        let rows: Vec<_> = entries.iter().enumerate().map(|(i, e)| row(i as u64 + 1, "Skill", e.clone())).collect();
        let (body, header) = table_206(&rows, 2, 4);
        (header, body)
    }

    fn legacy(entries: &[Vec<u8>]) -> (Vec<u8>, Vec<u8>) {
        let rows: Vec<_> = entries.iter().enumerate().map(|(i, e)| row(i as u64 + 1, "Skill", e.clone())).collect();
        let (body, header) = table_legacy(&rows, 2, 4);
        (header, body)
    }

    /// Parse and check that the pair writes back byte for byte.
    fn parse((header, body): &(Vec<u8>, Vec<u8>)) -> SkillData {
        let data = SkillData::parse(header, body).unwrap();
        assert_eq!(&data.write().unwrap(), &(header.clone(), body.clone()));
        data
    }

    /// The decoded buffs of entry `i`, `None` where the flag says null.
    fn buffs(data: &SkillData, i: usize) -> Vec<Vec<Option<&BuffDataBody>>> {
        let levels = data.entries[i].buff_level_list.as_ref().expect("a decoded matrix");
        levels.iter().map(|l| l.iter().map(|b| b.body.as_ref()).collect()).collect()
    }

    /// Every field reads from its documented place: the builders give each a
    /// value of its own.
    #[test]
    fn entry_fields_read_from_their_own_positions() {
        let m = matrix(&[&[plain_buff(33, &[0xAA, 0xBB])]]);
        let rows = [row(77, "Skill_One", entry(m))];
        let (body, header) = table_206(&rows, 2, 4);
        let data = parse(&(header, body));
        assert_eq!((data.format, data.row_indices.as_deref()), (SkillFormat::InlineCondition, Some(&[0][..])));
        let e = &data.entries[0];
        assert_eq!((e.key, &e.name_bytes[..], e.unk_post_key), (77, &b"Skill_One"[..], 10));
        assert_eq!((e.is_blocked, e.pad_01), (20, [21, 22, 23]));
        assert!(e.buff_raw_fallback.is_none());

        let p = &e.post_buff;
        assert_eq!(
            [
                p.is_learn_use_artifact,
                p.allow_skill_with_low_resource,
                p.ui_type,
                p.is_ui_use_allowed,
                p.apply_type,
                p.damage_type,
                p.unk_pre_damage_type,
                p.is_use_child_pattern_description_buff_data,
            ],
            [11, 12, 13, 14, 15, 16, 17, 18]
        );
        assert_eq!(
            [
                p.learn_level,
                p.icon_path,
                p.parent_skill,
                p.learn_knowledge_info,
                p.faction_info,
                p.buff_sustain_flag,
                p.max_level,
                p.skill_group_key,
                p.need_upgrade_item_info,
            ],
            [1010, 1011, 1012, 1013, 1014, 1015, 1016, 1017, 1018]
        );
        let graph = |g: &Graph| (g.val0, g.val1, g.val2, g.val3);
        assert_eq!(graph(&p.need_upgrade_item_count_graph), (-1, -2, -3, 1004));
        assert_eq!(graph(&p.need_upgrade_experience_graph), (-5, -6, -7, 1008));
        assert_eq!((&p.usable_character_info_list[..], &p.usable_condition[..]), (&[101, 102][..], &[103][..]));
        let stats = |l: &[ResourceStat]| {
            l.iter().map(|s| (s.stat_type, s.stat_hash, s.flag, s.value, s.hash2, s.hash3)).collect::<Vec<_>>()
        };
        assert_eq!(stats(&p.use_resource_stat_list), [(50, 51, 7, -50, 52, 53)]);
        assert_eq!(stats(&p.use_driver_resource_stat_list), [(60, 61, 7, -60, 62, 63), (70, 71, 7, -70, 72, 73)]);
        let item = &p.use_resource_item_list[0];
        assert_eq!((item.item_hash, item.count, p.use_battery_stat), (104, -105, 106));
        assert_eq!((&p.reserve_slot_info_list[..], &p.skill_group_key_list[..]), (&[107][..], &[108, 109][..]));
        assert_eq!((&p.dev_skill_name[..], &p.dev_skill_desc[..]), (&b"dev name"[..], &b"dev description"[..]));
        assert_eq!(p.video_path, 110);

        let b = buffs(&data, 0)[0][0].unwrap();
        assert_eq!((b.type_id, b.field_12, b.field_16, b.field_20, b.field_21), (33, 12, 16, 20, 21));
        assert_eq!((b.field_24, b.field_32, b.field_40, &b.field_48[..]), (-24, 32, 40, &b"f48"[..]));
        assert_eq!((b.field_56, b.field_58, b.field_60), (56, Some(58), 0));
        assert_eq!(b.field_60_condition.as_deref(), Some(&[0u8][..]));
        assert_eq!((b.field_62, b.field_64, b.field_66, b.field_68, b.field_69), (62, 64, 66, 68, 69));
        assert_eq!((b.field_88, b.field_90, &b.field_96_list[..]), (88, 90, &[961, 962][..]));
        assert_eq!((b.field_128, b.field_72, b.field_76, b.field_80, b.field_84), (128, 72, 76, 80, 84));
        assert_eq!((&b.field_112_list[..], b.field_132, b.field_136), (&[1121][..], 132, 136));
        assert_eq!(b.subclass_tail, [0xAA, 0xBB]);
    }

    /// A tail size found on one entry serves every later buff of the type: the
    /// second entry has two such buffs, between null buffs and another type.
    #[test]
    fn tail_size_found_once_is_reused() {
        let one = entry(matrix(&[&[plain_buff(5, &[1, 2, 3])]]));
        let null = vec![1u8];
        let many = entry(matrix(&[
            &[plain_buff(5, &[4, 5, 6]), null.clone(), plain_buff(5, &[7, 8, 9])],
            &[],
            &[null, plain_buff(6, &[0xEE])],
        ]));
        let data = parse(&table(&[one.clone(), many.clone()]));
        let tails: Vec<Vec<_>> = buffs(&data, 1)
            .iter()
            .map(|l| l.iter().map(|b| b.map(|b| (b.type_id, b.subclass_tail.clone()))).collect())
            .collect();
        assert_eq!(
            tails,
            [vec![Some((5, vec![4, 5, 6])), None, Some((5, vec![7, 8, 9]))], vec![], vec![None, Some((6, vec![0xEE]))]]
        );

        // The entry order does not matter.
        let data = parse(&table(&[many, one]));
        assert_eq!(buffs(&data, 0)[2][1].unwrap().subclass_tail, [0xEE]);
        assert_eq!(buffs(&data, 1)[0][0].unwrap().subclass_tail, [1, 2, 3]);
    }

    /// An entry with several buffs of a type seen nowhere else splits into
    /// all of them: one long tail over the second buff also reaches the end.
    #[test]
    fn a_tail_does_not_swallow_the_next_buff() {
        let twice = entry(matrix(&[&[plain_buff(6, &[1]), plain_buff(6, &[2])]]));
        let tails = |entries: &[Vec<u8>]| {
            let data = parse(&table(entries));
            buffs(&data, 0)[0].iter().map(|b| b.map(|b| b.subclass_tail.clone())).collect::<Vec<_>>()
        };
        let want = [Some(vec![1]), Some(vec![2])];
        assert_eq!(tails(std::slice::from_ref(&twice)), want);
        assert_eq!(tails(&[twice, entry(matrix(&[&[plain_buff(6, &[9])]]))]), want);

        // Two unknown types, the last tail byte 1 (which reads as a null
        // buff): a later entry with one buff settles the first type's size.
        let mixed = entry(matrix(&[&[plain_buff(6, &[1]), plain_buff(7, &[1])]]));
        assert_eq!(tails(&[mixed, entry(matrix(&[&[plain_buff(6, &[9])]]))]), [Some(vec![1]), Some(vec![1])]);
    }

    /// Bytecode lengths are found together with an unknown tail size, and for
    /// several conditions in one entry.
    #[test]
    fn inline_condition_lengths_are_probed() {
        let with = |tid, cond: &[u8], sub: &[u8]| buff(SkillFormat::InlineCondition, tid, cond, sub);
        let (a, b, c): (&[u8], &[u8], &[u8]) = (&[1, 3, 0x73, 1, 9], &[1, 0x44], &[1, 5, 6, 7, 8, 9, 0x0A]);
        let data = parse(&table(&[
            entry(matrix(&[&[with(7, a, &[0xC1, 0xC2])]])),
            entry(matrix(&[&[with(7, b, &[0xC3, 0xC4]), vec![1]], &[with(7, c, &[0xC5, 0xC6]), with(7, &[0], &[0xC7, 0xC8])]])),
        ]));
        let got: Vec<_> = (0..2)
            .flat_map(|i| buffs(&data, i).concat())
            .flatten()
            .map(|b| (b.field_60_condition.clone().unwrap(), b.subclass_tail.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (a.to_vec(), vec![0xC1, 0xC2]),
                (b.to_vec(), vec![0xC3, 0xC4]),
                (c.to_vec(), vec![0xC5, 0xC6]),
                (vec![0], vec![0xC7, 0xC8]),
            ]
        );
    }

    /// A matrix the parser cannot resolve is kept as raw bytes, from the end of
    /// the head to the start of the tail, and the fields around it still read.
    #[test]
    fn unresolvable_matrix_falls_back_to_its_raw_bytes() {
        let known = entry(matrix(&[&[plain_buff(5, &[1, 2, 3])]]));
        let fill = |n| vec![0xF7u8; n];
        // The last byte before the tail is not 1 where a buff precedes the bad
        // one: a 1 reads as the flag of a null buff.
        let bad_tag = buff(SkillFormat::InlineCondition, 5, &[2], &[1, 2, 0]);
        // The count of `field_96_list`, just ahead of its first element.
        let mut huge_list = plain_buff(5, &[1, 2, 3]);
        let first = huge_list.windows(4).position(|w| w == 961u32.to_le_bytes()).unwrap();
        huge_list[first - 4..first].copy_from_slice(&u32::MAX.to_le_bytes());
        let cases: [(&str, Vec<u8>); 9] = [
            // The shortest matrix there is: the tail starts right behind it.
            ("level count over 100 alone", le![101u32]),
            ("list count past the entry", matrix(&[&[huge_list]])),
            ("level count over 100", le![101u32, fill(9)]),
            ("buff count over 200", le![1u32, 201u32, fill(9)]),
            ("condition tag 2", matrix(&[std::slice::from_ref(&bad_tag)])),
            ("condition tag 2 behind an unknown type", matrix(&[&[plain_buff(6, &[1]), bad_tag]])),
            // Type 5 takes three bytes elsewhere in the table.
            ("a longer tail than the known size", matrix(&[&[plain_buff(5, &[1, 2, 3, 0xF7])]])),
            ("two buffs of unknown types", matrix(&[&[plain_buff(6, &[0]), plain_buff(7, &[0])]])),
            ("a condition no length fits", matrix(&[&[
                buff(SkillFormat::InlineCondition, 8, &[1, 9, 9], &[0]),
                buff(SkillFormat::InlineCondition, 9, &[1, 9, 9], &[0]),
            ]])),
        ];
        for (what, m) in cases {
            let data = parse(&table(&[known.clone(), entry(m.clone())]));
            let e = &data.entries[1];
            assert!(e.buff_level_list.is_none(), "{what}");
            assert_eq!(e.buff_raw_fallback.as_deref(), Some(&m[..]), "{what}");
            assert_eq!((e.is_blocked, e.post_buff.video_path), (20, 110), "{what}");
            assert_eq!(e.post_buff.dev_skill_name, b"dev name", "{what}");
        }
    }

    /// A known tail size that runs past the entry is not a match either.
    #[test]
    fn known_tail_size_past_the_entry_falls_back() {
        let long = entry(matrix(&[&[plain_buff(5, &[0xF7; 400])]]));
        let short = matrix(&[&[plain_buff(5, &[1])]]);
        // The same behind a buff whose own tail size is still unknown.
        let behind = matrix(&[&[plain_buff(6, &[0]), plain_buff(5, &[0])]]);
        let data = parse(&table(&[long, entry(short.clone()), entry(behind.clone())]));
        assert_eq!(buffs(&data, 0)[0][0].unwrap().subclass_tail.len(), 400);
        assert_eq!(data.entries[1].buff_raw_fallback.as_deref(), Some(&short[..]));
        assert_eq!(data.entries[2].buff_raw_fallback.as_deref(), Some(&behind[..]));
    }

    /// A bytecode length can let the common base read and still be wrong. Here
    /// one four bytes short takes `field_90` for the list count and 90 elements
    /// out of the long tail; the rest of the entry then does not fit.
    #[test]
    fn bytecode_length_must_fit_the_rest_of_the_entry() {
        let cond = [1u8, 9, 9, 9, 9, 9];
        let long = [0u8; 400];
        let b = buff(SkillFormat::InlineCondition, 5, &cond, &long);
        let mut at = 0;
        buff_data::read_common_base_with(&b[1..], &mut at, SkillFormat::InlineCondition, Some(2)).unwrap();

        let data = parse(&table(&[
            entry(matrix(&[&[plain_buff(5, &long)]])),
            entry(matrix(&[&[b.clone(), b]])),
        ]));
        for b in &buffs(&data, 1)[0] {
            let b = b.unwrap();
            assert_eq!((b.field_60_condition.as_deref(), b.field_90), (Some(&cond[..]), 90));
            assert_eq!(b.subclass_tail, long);
        }
    }

    /// Zeros read as one plain buff after another, so every pair of a bytecode
    /// length and a tail size starts a long walk. The walk budget ends the
    /// probe, and the entry stays raw.
    #[test]
    fn a_probe_that_walks_too_far_gives_up() {
        let mut first = vec![0u8; 2 + 4 + 4 + 1 + 1 + 3 * 8 + 4 + 4 + 1];
        first.push(1);
        first.extend(vec![0u8; 20_000]);
        let m = le![1u32, 200u32, first];
        let data = parse(&table(&[entry(m)]));
        assert!(data.entries[0].buff_raw_fallback.is_some());
    }

    /// The probe tries tails up to 500 bytes.
    #[test]
    fn tail_longer_than_the_probe_limit_falls_back() {
        let decoded = |n: usize| {
            parse(&table(&[entry(matrix(&[&[plain_buff(5, &vec![0xF7; n])]]))])).entries[0].buff_level_list.is_some()
        };
        assert!(decoded(500));
        assert!(!decoded(501));
    }

    /// The pre-2.06 pair keeps its own layout, and `field_60` is a key there.
    #[test]
    fn legacy_pair_reads_the_condition_key_and_keeps_its_layout() {
        let b = buff(SkillFormat::WithField58, 5, &le![60u32], &[1, 2]);
        // The first entry has no buff to probe, the second one does.
        let data = parse(&legacy(&[entry(matrix(&[])), entry(matrix(&[&[]])), entry(matrix(&[&[b]]))]));
        assert_eq!((data.format, data.row_indices.is_none()), (SkillFormat::WithField58, true));
        let b = buffs(&data, 2)[0][0].unwrap();
        assert_eq!((b.field_58, b.field_60, b.field_60_condition.is_none()), (Some(58), 60, true));
        assert_eq!(b.subclass_tail, [1, 2]);
    }

    /// Without `field_58` the 1.04 base does not fit, so the older one is taken.
    #[test]
    fn format_without_field_58_is_detected() {
        let b = buff(SkillFormat::NoField58, 5, &le![60u32], &[1, 2]);
        let data = parse(&legacy(&[entry(matrix(&[&[b]]))]));
        assert_eq!(data.format, SkillFormat::NoField58);
        let b = buffs(&data, 0)[0][0].unwrap();
        assert_eq!((b.field_56, b.field_58, b.field_60, b.field_136), (56, None, 60, 136));

        // A null first buff says nothing about the format.
        let null = entry(matrix(&[&[vec![1u8]]]));
        let b = buff(SkillFormat::NoField58, 5, &le![60u32], &[1, 2]);
        let data = parse(&legacy(&[null, entry(matrix(&[&[b]]))]));
        assert_eq!(data.format, SkillFormat::NoField58);
        assert_eq!(buffs(&data, 1)[0][0].unwrap().subclass_tail, [1, 2]);

        // An all-zero base also reads one byte longer, but with no tail behind
        // it that byte is missing from the fields after the matrix.
        let mut zero = vec![0u8; 2 + 4 + 4 + 1 + 1 + 3 * 8 + 4 + 4 + 4 + 3 * 4 + 1 + 1 + 4 + 4 + 4 + 5 * 4 + 4 + 1 + 4];
        zero[1] = 5;
        let data = parse(&legacy(&[entry(matrix(&[&[zero]]))]));
        assert_eq!(data.format, SkillFormat::NoField58);
        assert!(buffs(&data, 0)[0][0].unwrap().subclass_tail.is_empty());
    }

    /// An all-zero 1.04 base also reads as the older one with one more tail
    /// byte; where both fit, the modern format wins.
    #[test]
    fn format_tie_goes_to_field_58() {
        let mut zero = buff(SkillFormat::WithField58, 5, &[0; 4], &[]);
        // Without the texts and list elements, which are not zeros.
        zero.truncate(zero.len() - 3 - 3 * 4);
        zero.fill(0);
        zero[1] = 5;
        let data = parse(&legacy(&[entry(matrix(&[&[zero]]))]));
        assert_eq!(data.format, SkillFormat::WithField58);
        assert!(buffs(&data, 0)[0][0].unwrap().subclass_tail.is_empty());
    }

    /// The caps on the matrix are inclusive: 100 levels, 200 buffs in one.
    #[test]
    fn matrix_is_decoded_up_to_its_caps() {
        let nulls = |n: usize| vec![vec![1u8]; n];
        let shape = |m: &[u8]| {
            let data = parse(&table(&[entry(m.to_vec())]));
            data.entries[0].buff_level_list.as_ref().map(|l| l.iter().map(Vec::len).collect::<Vec<_>>())
        };
        let one = nulls(1);
        assert_eq!(shape(&matrix(&vec![&one[..]; 100])), Some(vec![1; 100]));
        assert_eq!(shape(&matrix(&vec![&one[..]; 101])), None);
        assert_eq!(shape(&matrix(&[&nulls(200)])), Some(vec![200]));
        assert_eq!(shape(&matrix(&[&nulls(201)])), None);
    }

    /// Bytecode is probed up to `MAX_INLINE_CONDITION` bytes with its tag, in
    /// the buff being read and in one behind it.
    #[test]
    fn inline_condition_is_probed_up_to_its_limit() {
        let known = entry(matrix(&[&[plain_buff(5, &[1])]]));
        let with = |len: usize| {
            let cond = [&[1u8][..], &vec![9; len - 1]].concat();
            buff(SkillFormat::InlineCondition, 5, &cond, &[2])
        };
        let lengths = |second: Vec<u8>| {
            let data = parse(&table(&[known.clone(), entry(matrix(&[&[with(3), second]]))]));
            let levels = data.entries[1].buff_level_list.as_ref()?;
            Some(levels[0].iter().map(|b| b.body.as_ref().unwrap().field_60_condition.as_ref().unwrap().len()).collect::<Vec<_>>())
        };
        assert_eq!(lengths(with(1024)), Some(vec![3, 1024]));
        assert_eq!(lengths(with(1025)), None);
    }

    /// With no buff to probe the modern format is the default.
    #[test]
    fn format_defaults_to_field_58_without_a_buff() {
        let null_first = entry(matrix(&[&[vec![1u8]]]));
        for e in [entry(matrix(&[])), null_first] {
            assert_eq!(parse(&legacy(&[e])).format, SkillFormat::WithField58);
        }
        assert!(parse(&(vec![0, 0], vec![])).entries.is_empty(), "a table without rows");
        let e = SkillData::parse(&[0, 0], &[1]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "a body no row covers");
    }

    /// Entries written out of key order come back in the header's order, with
    /// the row index of each row kept.
    #[test]
    fn row_indices_and_order_survive_the_round_trip() {
        let e = entry(matrix(&[]));
        let (mut body, header) = table_206(&[row(9, "Nine", e.clone()), row(4, "Four", e.clone())], 2, 4);
        let second = body.len() / 2;
        body[4..8].copy_from_slice(&31u32.to_le_bytes());
        body[second + 4..second + 8].copy_from_slice(&30u32.to_le_bytes());
        let data = parse(&(header, body));
        assert_eq!(data.entries.iter().map(|e| e.key).collect::<Vec<_>>(), [9, 4]);
        assert_eq!(data.row_indices, Some(vec![31, 30]));
    }

    /// An entry without a readable tail names itself in the error.
    #[test]
    fn entry_without_a_tail_is_an_error_naming_it() {
        let good = entry(matrix(&[]));
        // A decodable matrix and an implausible one, neither with a tail.
        for m in [matrix(&[]), le![101u32, 0u32]] {
            let (header, body) = table(&[good.clone(), le![head(), m, vec![0xF7u8; 20]]]);
            let e = SkillData::parse(&header, &body).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            assert!(e.to_string().starts_with("entry 1 (key=2)"), "{e}");
        }
        // Bytes left over behind a tail that reads.
        let (header, body) = table(&[le![good, 0u8]]);
        assert_eq!(SkillData::parse(&header, &body).unwrap_err().kind(), io::ErrorKind::InvalidData);
        // Shorter than the head, in both layouts.
        let (header, body) = table(&[le![vec![0u8; 20]]]);
        assert_eq!(SkillData::parse(&header, &body).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        let (header, body) = legacy(&[vec![0u8; 20]]);
        assert_eq!(SkillData::parse(&header, &body).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn legacy_index_or_name_past_the_body_is_an_error() {
        let (mut header, body) = legacy(&[entry(matrix(&[]))]);
        header[6..10].copy_from_slice(&(body.len() as u32 + 1).to_le_bytes());
        let e = SkillData::parse(&header, &body).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(e.to_string().contains("bad range"), "{e}");

        let (header, mut body) = legacy(&[entry(matrix(&[]))]);
        body[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        let e = SkillData::parse(&header, &body).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        assert!(e.to_string().contains("name_bytes"), "{e}");
    }

    /// `write` refuses data whose parts no longer belong together.
    #[test]
    fn write_refuses_inconsistent_data() {
        let data = parse(&table(&[entry(matrix(&[])), entry(matrix(&[]))]));
        let refused = |edit: fn(&mut SkillData)| {
            let mut d = data.clone();
            edit(&mut d);
            let e = d.write().unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
            e.to_string()
        };
        assert!(refused(|d| drop(d.entries.pop())).contains("entries len 1 != index_order len 2"));
        assert!(refused(|d| d.entries[0].buff_level_list = None).contains("neither"));
        assert!(refused(|d| d.row_indices = Some(vec![0])).contains("2.06 layout"));
    }

    /// Unlike `SkillData::parse`, the failure report goes on past a bad entry.
    #[test]
    fn failure_report_lists_every_bad_entry() {
        let (good, bad) = (entry(matrix(&[])), le![head(), 101u32, 0u32, 0u32]);
        let (header, body) = table(&[bad.clone(), good.clone(), bad.clone()]);
        let r = probe_entry_failures(&header, &body).unwrap();
        assert_eq!((r.total, r.failures.iter().map(|f| (f.0, f.1)).collect::<Vec<_>>()), (3, vec![(0, 1), (2, 3)]));

        let (mut header, body) = legacy(&[good]);
        header[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
        let r = probe_entry_failures(&header, &body).unwrap();
        assert!(r.failures[0].2.contains("bad range"), "{:?}", r.failures);
    }

    /// The tail builder agrees with the validator the probe relies on.
    #[test]
    fn hand_built_tail_ends_where_the_validator_says() {
        let t = tail();
        assert_eq!(post_buff::try_parse_post_buff_end(&t, 0), Some(t.len()));
    }
}
