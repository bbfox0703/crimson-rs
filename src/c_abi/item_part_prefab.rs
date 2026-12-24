//! `_itemKey → _partPrefabKey` bridge — combined handle.
//!
//! There is no `_partPrefabKey` field in `iteminfo.pabgb` or any sibling
//! table. Each `partprefabdyeslotinfo` row describes one **`.pac` mesh**:
//! its slots are the mesh's sub-meshes in order, the last slot's
//! `tail_name` is the `.pac` path, and the row key is the Jenkins
//! [`calculate_checksum`](crate::crypto::checksum::calculate_checksum) of
//! that path in lower case. An item names
//! *character prefabs*, and a prefab is a scene file that lists the `.pac`
//! meshes it is built from. So the join is:
//!
//! ```text
//! ItemKey
//!   → iteminfo.merged_prefab_visual_list[].prefab_names[]  (StringInfoKey)
//!   → stringinfo.pabgb                  → "cd_m0001_00_so_phm_ub_31067"
//!   → <name>.prefab (character PAZ group, 0009 on 2.06)
//!   → its .pac paths                    → ".../cd_m0001_00_so_phm_ub_31066.pac", ...
//!   → calculate_checksum(lower(path))   = PartPrefabKey (row key)
//! ```
//!
//! An item's dye slot numbers are the union of its rows' masks. One prefab
//! usually yields 2–5 rows (upper body, lower body, shoulder, accessories).
//!
//! Two loaders build the join:
//!
//! - `crimson_item_part_prefab_load_from_{bytes,file}_with_prefab_pamt`
//!   reads the prefabs from the caller's character PAMT and follows the
//!   chain above. It resolves nearly every `is_dyeable` item.
//! - `crimson_item_part_prefab_load_from_{bytes,file}` (the name join)
//!   matches the prefab *name* against a row's `prefab_name`, which is the
//!   mesh's **first sub-mesh** name. It resolves a small share of the
//!   dyeable items, and some of those to the wrong mesh (sub-mesh names
//!   repeat across meshes). Kept for compatibility.
//!
//! ## Body variants
//!
//! Each `merged_prefab_visual_list` element is one body variant, tagged
//! with the tribe / genders that wear it (`tribe_gender_list`, e.g.
//! `player_1`, `human_female`, `bosshuman_male`). Most dyeable items with
//! several variants offer the same dye slot numbers in every variant. In a
//! few the variants differ (usually a male mesh offering more numbers than
//! a female or boss one), and some name a dye slot number with different
//! default materials in different variants. The save keeps one dye list per item,
//! so the item-level lookups take an optional tribe / gender filter and
//! union every matching variant (all variants when the filter is null).
//!
//! ## DLC (optional)
//!
//! `crimson_item_part_prefab_merge_dlc_from_bytes` adds an installed DLC's
//! items (`iteminfo.dlc_01` + `stringinfo.dlc_01` from `dlc/dlc_01/0008`,
//! prefabs from `dlc/dlc_01/0009`). The DLC ships no dye rows of its own:
//! `partprefabdyeslotinfo.dlc_01` is empty and the base table already
//! holds the DLC meshes' rows. Skipping it (no DLC) changes
//! nothing, and a failed merge leaves the handle untouched.
//!
//! ## Input requirements
//!
//! From the gamedata PAZ group (0008): `iteminfo.pabgb`,
//! `stringinfo.pabgb` and `partprefabdyeslotinfo.pabgb` + `.pabgh`
//! (extract them with [`super::paz`]). The prefab loaders also take the
//! path of the PAZ group's `0.pamt` that holds the character `.prefab`
//! files (0009 on 2.06); prefabs are found there by file name.

use std::collections::HashMap;
use std::ffi::CStr;
use std::io;
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use super::error;
use crate::part_prefab_dye_slot_info::PartPrefabDyeSlotInfoEntry;

/// One body variant of an item: one `merged_prefab_visual_list` element
/// that resolved to at least one `partprefabdyeslotinfo` row.
struct ItemPrefabVariant {
    /// `tribe_gender_list`, resolved through stringinfo (`"player_1"`, ...).
    tribe_genders: Vec<String>,
    /// Row keys, in prefab / mesh order, deduplicated within the variant.
    keys: Vec<u32>,
}

/// Opaque handle exposing precomputed `ItemKey → Vec<PartPrefabKey>`
/// lookups.
pub struct CrimsonItemPartPrefabHandle {
    /// Joined map. Keys are item keys; values are the list of
    /// part-prefab keys resolvable for that item, in
    /// `iteminfo.merged_prefab_visual_list` traversal order, deduplicated.
    /// Empty entries are dropped from the map.
    part_prefab_keys_by_item: HashMap<u32, Vec<u32>>,
    /// Each part-prefab key's row `prefab_name` (its first sub-mesh name),
    /// parallel to `part_prefab_keys_by_item`, for debugging / display.
    prefab_names_by_item: HashMap<u32, Vec<String>>,
    /// The item's body variants, in list order (same item set as above).
    variants_by_item: HashMap<u32, Vec<ItemPrefabVariant>>,
    /// Every `partprefabdyeslotinfo` row by key.
    rows: HashMap<u32, PartPrefabDyeSlotInfoEntry>,
    /// stringinfo (base, then each merged DLC's new hashes), kept so a DLC
    /// item can name a base prefab.
    strings: HashMap<u32, String>,
    /// How prefab names resolve; a merge reuses it.
    resolver: Resolver,
    /// Items a DLC merge added → that DLC's number (1 = first merge).
    /// Absent = base table.
    source_by_item: HashMap<u32, u32>,
    /// Number of successful DLC merges.
    dlc_count: u32,
}

/// The `PartPrefabKey` of the `partprefabdyeslotinfo` row describing the
/// mesh at `pac_path`: the Jenkins checksum of the path in lower case.
pub(crate) fn part_prefab_key_for_pac(pac_path: &str) -> u32 {
    crate::crypto::checksum::calculate_checksum(pac_path.to_ascii_lowercase().as_bytes())
}

/// The `.pac` paths a character `.prefab` references, in file order. The
/// prefab is a reflection-serialized scene; every string in it is
/// `[u32 len][len bytes]`, and the mesh references are the ones ending in
/// `.pac` (any case). A `\` separator is turned into `/`, the form the row
/// key's checksum is taken over.
pub(crate) fn prefab_pac_paths(prefab: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(len_bytes) = prefab.get(i..i + 4) {
        let len = u32::from_le_bytes(len_bytes.try_into().unwrap()) as usize;
        if (5..=1024).contains(&len)
            && let Some(s) = prefab.get(i + 4..i + 4 + len)
            && s[len - 4..].eq_ignore_ascii_case(b".pac")
            && s.iter().all(u8::is_ascii_graphic)
        {
            out.push(String::from_utf8_lossy(s).replace('\\', "/"));
            i += 4 + len;
        } else {
            i += 1;
        }
    }
    out
}

/// The character `.prefab` files of one PAZ group, by lower-case file stem.
struct PrefabArchive {
    group_dir: PathBuf,
    meta: crate::binary::pamt::PackMeta,
    /// stem → (directory index, file index); first occurrence wins.
    by_stem: HashMap<String, (usize, usize)>,
}

impl PrefabArchive {
    fn open(pamt_path: &Path) -> io::Result<Self> {
        let meta = crate::binary::pamt::PackMeta::parse(&std::fs::read(pamt_path)?, None)?;
        let group_dir = pamt_path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "PAMT path has no parent"))?
            .to_path_buf();
        let mut by_stem = HashMap::new();
        for (di, d) in meta.directories.iter().enumerate() {
            for (fi, f) in d.files.iter().enumerate() {
                let name = f.name.to_ascii_lowercase();
                if let Some(stem) = name.strip_suffix(".prefab") {
                    by_stem.entry(stem.to_string()).or_insert((di, fi));
                }
            }
        }
        Ok(PrefabArchive { group_dir, meta, by_stem })
    }

    /// The `.pac` paths of prefab `name`: `Ok(None)` when the group has no
    /// such prefab, `Err` when it has one that cannot be extracted. Kept
    /// apart so an unreadable prefab never reads as "no prefab", gets cached
    /// for every item using it, or lets a DLC merge fall back to a
    /// same-named base prefab.
    fn pac_paths(&self, name: &str) -> io::Result<Option<Vec<String>>> {
        let Some(&(di, fi)) = self.by_stem.get(&name.to_ascii_lowercase()) else {
            return Ok(None);
        };
        let d = &self.meta.directories[di];
        let bytes = crate::binary::paz::extract_file(
            &self.group_dir,
            &d.files[fi],
            &d.path,
            &self.meta.header.encrypt_info.encrypt_info,
        )
        .map_err(|e| io::Error::new(e.kind(), format!("prefab {name}: {e}")))?;
        Ok(Some(prefab_pac_paths(&bytes)))
    }
}

/// How a handle turns an item prefab name into row keys.
enum Resolver {
    /// The name join: prefab name == a row's `prefab_name`.
    Names(HashMap<String, u32>),
    /// The prefab join, over these archives in order (a merged DLC's first).
    Prefabs(Vec<PrefabArchive>),
}

impl Resolver {
    /// Row keys for prefab `name`. A prefab that exists but cannot be
    /// extracted is recorded in `failure` (first one kept) and resolves to
    /// nothing; the load then fails with it.
    fn keys(
        &self,
        name: &str,
        rows: &HashMap<u32, PartPrefabDyeSlotInfoEntry>,
        failure: &mut Option<io::Error>,
    ) -> Vec<u32> {
        match self {
            Resolver::Names(by_name) => by_name.get(name).copied().into_iter().collect(),
            Resolver::Prefabs(archives) => {
                for a in archives {
                    match a.pac_paths(name) {
                        Ok(Some(paths)) => return pac_keys(&paths, rows),
                        Ok(None) => {}
                        Err(e) => {
                            failure.get_or_insert(e);
                            return Vec::new();
                        }
                    }
                }
                Vec::new()
            }
        }
    }
}

/// The row keys of `.pac` paths that have a row, in path order.
fn pac_keys(paths: &[String], rows: &HashMap<u32, PartPrefabDyeSlotInfoEntry>) -> Vec<u32> {
    paths
        .iter()
        .map(|p| part_prefab_key_for_pac(p))
        .filter(|k| rows.contains_key(k))
        .collect()
}

/// The dye slot table's rows. A table that lists rows and gives none is an
/// error ([`super::check_rows`]): joined with it, every item would read as
/// having no dye slots.
fn dye_rows(pabgb: &[u8], pabgh: &[u8]) -> io::Result<Vec<PartPrefabDyeSlotInfoEntry>> {
    let rows = crate::part_prefab_dye_slot_info::parse_part_prefab_dye_slot_info_lossy(pabgb, pabgh);
    super::check_rows(pabgb, Some(pabgh), rows.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "partprefabdyeslotinfo does not parse"))?;
    Ok(rows)
}

/// Add a stringinfo body's entries to `strings`; an existing hash keeps
/// its value (`stringinfo.dlc_01` agrees with the base on the hashes they
/// share).
fn add_strings(strings: &mut HashMap<u32, String>, stringinfo_pabgb: &[u8]) -> io::Result<()> {
    for e in crate::string_info::StringInfoData::parse_pabgb(stringinfo_pabgb)? {
        strings.entry(e.hash).or_insert(e.value);
    }
    Ok(())
}

/// Walk an iteminfo body and resolve every prefab name of every variant to
/// row keys with `resolve` (called once per distinct name). Returns the
/// items with at least one row, in table order.
fn join_items(
    iteminfo_pabgb: &[u8],
    strings: &HashMap<u32, String>,
    mut resolve: impl FnMut(&str) -> Vec<u32>,
) -> io::Result<Vec<(u32, Vec<ItemPrefabVariant>)>> {
    let mut cache: HashMap<&str, Vec<u32>> = HashMap::new();
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < iteminfo_pabgb.len() {
        let item = crate::item_info::read_item(iteminfo_pabgb, &mut offset)?;
        let mut variants: Vec<ItemPrefabVariant> = Vec::new();
        for pd in &item.merged_prefab_visual_list.items {
            let mut keys: Vec<u32> = Vec::new();
            for sik in &pd.prefab_names.items {
                let Some(name) = strings.get(&sik.0) else {
                    continue;
                };
                let resolved = cache.entry(name.as_str()).or_insert_with(|| resolve(name));
                for &k in resolved.iter() {
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
            }
            if keys.is_empty() {
                continue;
            }
            let tribe_genders = pd
                .tribe_gender_list
                .items
                .iter()
                .filter_map(|k| strings.get(&k.0).cloned())
                .collect();
            variants.push(ItemPrefabVariant { tribe_genders, keys });
        }
        if !variants.is_empty() {
            out.push((item.key.0, variants));
        }
    }
    Ok(out)
}

impl CrimsonItemPartPrefabHandle {
    /// The name join: an item prefab name matches a row whose
    /// `prefab_name` (first sub-mesh name) equals it.
    fn from_bytes(
        iteminfo_pabgb: &[u8],
        stringinfo_pabgb: &[u8],
        partprefab_pabgb: &[u8],
        partprefab_pabgh: &[u8],
    ) -> io::Result<Self> {
        let rows = dye_rows(partprefab_pabgb, partprefab_pabgh)?;
        let mut key_by_name: HashMap<String, u32> = HashMap::with_capacity(rows.len());
        for e in &rows {
            // First occurrence wins on a name collision.
            key_by_name.entry(e.prefab_name.clone()).or_insert(e.key);
        }
        Self::build(iteminfo_pabgb, stringinfo_pabgb, rows, Resolver::Names(key_by_name))
    }

    /// The prefab join: an item prefab name → its `.prefab` in `prefabs`
    /// → the `.pac` paths it lists → the rows keyed by their checksums.
    fn from_bytes_with_prefabs(
        iteminfo_pabgb: &[u8],
        stringinfo_pabgb: &[u8],
        partprefab_pabgb: &[u8],
        partprefab_pabgh: &[u8],
        prefabs: PrefabArchive,
    ) -> io::Result<Self> {
        let rows = dye_rows(partprefab_pabgb, partprefab_pabgh)?;
        Self::build(iteminfo_pabgb, stringinfo_pabgb, rows, Resolver::Prefabs(vec![prefabs]))
    }

    fn build(
        iteminfo_pabgb: &[u8],
        stringinfo_pabgb: &[u8],
        rows: Vec<PartPrefabDyeSlotInfoEntry>,
        resolver: Resolver,
    ) -> io::Result<Self> {
        let mut strings: HashMap<u32, String> = HashMap::new();
        add_strings(&mut strings, stringinfo_pabgb)?;
        // First row wins for a duplicate key, as in the slot-info handle, so
        // the two answer from the same row.
        let mut by_key: HashMap<u32, PartPrefabDyeSlotInfoEntry> = HashMap::with_capacity(rows.len());
        for e in rows {
            by_key.entry(e.key).or_insert(e);
        }
        let rows = by_key;
        let mut failure = None;
        let items = join_items(iteminfo_pabgb, &strings, |name| resolver.keys(name, &rows, &mut failure))?;
        if let Some(e) = failure {
            return Err(e);
        }
        let mut h = CrimsonItemPartPrefabHandle {
            part_prefab_keys_by_item: HashMap::new(),
            prefab_names_by_item: HashMap::new(),
            variants_by_item: HashMap::new(),
            rows,
            strings,
            resolver,
            source_by_item: HashMap::new(),
            dlc_count: 0,
        };
        for (key, variants) in items {
            h.insert_item(key, variants);
        }
        Ok(h)
    }

    /// Record an item's variants (non-empty) and its deduplicated keys.
    fn insert_item(&mut self, item_key: u32, variants: Vec<ItemPrefabVariant>) {
        let mut keys: Vec<u32> = Vec::new();
        for v in &variants {
            for &k in &v.keys {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        let names = keys.iter().map(|k| self.rows[k].prefab_name.clone()).collect();
        self.part_prefab_keys_by_item.insert(item_key, keys);
        self.prefab_names_by_item.insert(item_key, names);
        self.variants_by_item.insert(item_key, variants);
    }

    /// Merge a DLC's `iteminfo` + `stringinfo` and, for a prefab-join
    /// handle, its character prefabs. Everything is parsed and joined
    /// before the handle changes, so an error leaves it as it was. Adds the
    /// items the handle has no rows for and returns how many; an item the
    /// handle already resolves keeps its base join.
    fn merge_dlc(
        &mut self,
        iteminfo_pabgb: &[u8],
        stringinfo_pabgb: &[u8],
        prefabs: Option<PrefabArchive>,
    ) -> io::Result<u32> {
        let mut strings = self.strings.clone();
        add_strings(&mut strings, stringinfo_pabgb)?;
        let items = {
            let (rows, resolver) = (&self.rows, &self.resolver);
            let dlc = prefabs.as_ref().filter(|_| matches!(resolver, Resolver::Prefabs(_)));
            let mut failure = None;
            let items = join_items(iteminfo_pabgb, &strings, |name| {
                match dlc.map(|d| d.pac_paths(name)).transpose() {
                    Ok(Some(Some(paths))) => pac_keys(&paths, rows),
                    Ok(_) => resolver.keys(name, rows, &mut failure),
                    Err(e) => {
                        failure.get_or_insert(e);
                        Vec::new()
                    }
                }
            })?;
            if let Some(e) = failure {
                return Err(e);
            }
            items
        };
        // Commit.
        self.dlc_count += 1;
        let source = self.dlc_count;
        let mut added = 0u32;
        for (key, variants) in items {
            // Items both tables carry join identically from either table,
            // so keeping the base join changes no answer.
            if self.variants_by_item.contains_key(&key) {
                continue;
            }
            self.insert_item(key, variants);
            self.source_by_item.insert(key, source);
            added += 1;
        }
        self.strings = strings;
        if let (Resolver::Prefabs(archives), Some(p)) = (&mut self.resolver, prefabs) {
            archives.insert(0, p);
        }
        Ok(added)
    }

    /// The rows of the item's variants that `tribe_gender` selects (every
    /// variant when `None`), in variant then mesh order. `None` when the
    /// item has no rows or no variant lists `tribe_gender`.
    fn selected_rows(
        &self,
        item_key: u32,
        tribe_gender: Option<&str>,
    ) -> Option<Vec<&PartPrefabDyeSlotInfoEntry>> {
        let variants = self.variants_by_item.get(&item_key)?;
        let mut out: Vec<&PartPrefabDyeSlotInfoEntry> = Vec::new();
        for v in variants {
            if tribe_gender.is_some_and(|t| !v.tribe_genders.iter().any(|g| g == t)) {
                continue;
            }
            for k in &v.keys {
                if let Some(r) = self.rows.get(k)
                    && !out.iter().any(|o| o.key == r.key)
                {
                    out.push(r);
                }
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// Union of the selected rows' dye slot bits (bit `n` = `_dyeSlotNo` `n`).
    fn dye_slot_bits(&self, item_key: u32, tribe_gender: Option<&str>) -> Option<u32> {
        let rows = self.selected_rows(item_key, tribe_gender)?;
        Some(rows.iter().fold(0, |a, r| a | r.dye_slot_bits()))
    }

    /// Union of the selected rows' channel numbers, dyeable or not.
    fn channel_dye_slot_bits(&self, item_key: u32, tribe_gender: Option<&str>) -> Option<u32> {
        let rows = self.selected_rows(item_key, tribe_gender)?;
        Some(rows.iter().fold(0, |a, r| a | r.channel_dye_slot_bits()))
    }

    /// Default material of `dye_slot_no` over the selected rows: the first
    /// non-empty name in variant then mesh order. `Ok(Some(""))` when the
    /// number is used but unnamed, `Ok(None)` when no selected row uses it,
    /// `Err(())` when nothing is selected.
    fn dye_slot_material(
        &self,
        item_key: u32,
        tribe_gender: Option<&str>,
        dye_slot_no: u8,
    ) -> Result<Option<&str>, ()> {
        let rows = self.selected_rows(item_key, tribe_gender).ok_or(())?;
        let mut used = None;
        for r in rows {
            match r.dye_slot_material(dye_slot_no) {
                Some(m) if !m.is_empty() => return Ok(Some(m)),
                Some(m) => used = used.or(Some(m)),
                None => {}
            }
        }
        Ok(used)
    }
}

// ── Load / free ────────────────────────────────────────────────────────────

/// Parse the three required tables from disk (the name join;
/// prefer [`crimson_item_part_prefab_load_from_file_with_prefab_pamt`],
/// see the module docs). `BODY_PARSE` when a table does not parse.
///
/// # Safety
/// All four path arguments must be NUL-terminated UTF-8 strings.
/// `out_handle` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_load_from_file(
    iteminfo_pabgb_path: *const c_char,
    stringinfo_pabgb_path: *const c_char,
    partprefab_pabgb_path: *const c_char,
    partprefab_pabgh_path: *const c_char,
    out_handle: *mut *mut CrimsonItemPartPrefabHandle,
) -> i32 {
    if iteminfo_pabgb_path.is_null()
        || stringinfo_pabgb_path.is_null()
        || partprefab_pabgb_path.is_null()
        || partprefab_pabgh_path.is_null()
        || out_handle.is_null()
    {
        return error::NULL_ARG;
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let paths = [
            iteminfo_pabgb_path,
            stringinfo_pabgb_path,
            partprefab_pabgb_path,
            partprefab_pabgh_path,
        ];
        let mut buffers: [Vec<u8>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for (i, p) in paths.iter().enumerate() {
            let s = match unsafe { CStr::from_ptr(*p) }.to_str() {
                Ok(s) => s,
                Err(_) => return error::INVALID_PATH,
            };
            buffers[i] = match std::fs::read(s) {
                Ok(b) => b,
                Err(_) => return error::IO,
            };
        }
        let [it, si, pp_b, pp_h] = buffers;
        match CrimsonItemPartPrefabHandle::from_bytes(&it, &si, &pp_b, &pp_h) {
            Ok(h) => {
                unsafe { *out_handle = Box::into_raw(Box::new(h)) };
                error::OK
            }
            Err(_) => error::BODY_PARSE,
        }
    }))
    .unwrap_or(error::PANIC)
}

/// Parse the three required tables from in-memory bytes. `BODY_PARSE` when a
/// table does not parse.
///
/// # Safety
/// Each of the four `*_bytes` pointers must point to `*_len` readable
/// bytes (may be null iff length is 0). `out_handle` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_load_from_bytes(
    iteminfo_pabgb: *const u8,
    iteminfo_pabgb_len: usize,
    stringinfo_pabgb: *const u8,
    stringinfo_pabgb_len: usize,
    partprefab_pabgb: *const u8,
    partprefab_pabgb_len: usize,
    partprefab_pabgh: *const u8,
    partprefab_pabgh_len: usize,
    out_handle: *mut *mut CrimsonItemPartPrefabHandle,
) -> i32 {
    if out_handle.is_null() {
        return error::NULL_ARG;
    }
    let pairs = [
        (iteminfo_pabgb, iteminfo_pabgb_len),
        (stringinfo_pabgb, stringinfo_pabgb_len),
        (partprefab_pabgb, partprefab_pabgb_len),
        (partprefab_pabgh, partprefab_pabgh_len),
    ];
    for &(p, n) in &pairs {
        if p.is_null() && n != 0 {
            return error::NULL_ARG;
        }
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let slice = |p: *const u8, n: usize| -> &[u8] {
            if n == 0 {
                &[][..]
            } else {
                unsafe { std::slice::from_raw_parts(p, n) }
            }
        };
        match CrimsonItemPartPrefabHandle::from_bytes(
            slice(iteminfo_pabgb, iteminfo_pabgb_len),
            slice(stringinfo_pabgb, stringinfo_pabgb_len),
            slice(partprefab_pabgb, partprefab_pabgb_len),
            slice(partprefab_pabgh, partprefab_pabgh_len),
        ) {
            Ok(h) => {
                unsafe { *out_handle = Box::into_raw(Box::new(h)) };
                error::OK
            }
            Err(_) => error::BODY_PARSE,
        }
    }))
    .unwrap_or(error::PANIC)
}

/// Open the character PAMT for the prefab loaders. `NOT_FOUND` when it
/// lists no `.prefab` file (the caller passed another group).
///
/// # Safety
/// `prefab_pamt_path` must be a NUL-terminated string.
unsafe fn open_prefab_archive(prefab_pamt_path: *const c_char) -> Result<PrefabArchive, i32> {
    let s = unsafe { CStr::from_ptr(prefab_pamt_path) }
        .to_str()
        .map_err(|_| error::INVALID_PATH)?;
    let archive = PrefabArchive::open(Path::new(s)).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => error::IO,
        _ => error::BODY_PARSE,
    })?;
    if archive.by_stem.is_empty() {
        return Err(error::NOT_FOUND);
    }
    Ok(archive)
}

/// Build the join through the character prefabs (the prefab join; see
/// the module docs). Same three tables as
/// [`crimson_item_part_prefab_load_from_bytes`], plus the path of the PAZ
/// group `0.pamt` that holds the character `.prefab` files (0009 on 2.06,
/// `character/bin__/prefab/...`). Prefabs are looked up there by file name;
/// their `.prefab` files are read from that group's `.paz` chunks.
///
/// Returns `IO` when the PAMT cannot be read, `BODY_PARSE` when it or a
/// table does not parse, `NOT_FOUND` when the PAMT lists no `.prefab` file.
///
/// # Safety
/// As [`crimson_item_part_prefab_load_from_bytes`]; `prefab_pamt_path` must
/// be a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
    iteminfo_pabgb: *const u8,
    iteminfo_pabgb_len: usize,
    stringinfo_pabgb: *const u8,
    stringinfo_pabgb_len: usize,
    partprefab_pabgb: *const u8,
    partprefab_pabgb_len: usize,
    partprefab_pabgh: *const u8,
    partprefab_pabgh_len: usize,
    prefab_pamt_path: *const c_char,
    out_handle: *mut *mut CrimsonItemPartPrefabHandle,
) -> i32 {
    if out_handle.is_null() || prefab_pamt_path.is_null() {
        return error::NULL_ARG;
    }
    let pairs = [
        (iteminfo_pabgb, iteminfo_pabgb_len),
        (stringinfo_pabgb, stringinfo_pabgb_len),
        (partprefab_pabgb, partprefab_pabgb_len),
        (partprefab_pabgh, partprefab_pabgh_len),
    ];
    for &(p, n) in &pairs {
        if p.is_null() && n != 0 {
            return error::NULL_ARG;
        }
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let slice = |p: *const u8, n: usize| -> &[u8] {
            if n == 0 {
                &[][..]
            } else {
                unsafe { std::slice::from_raw_parts(p, n) }
            }
        };
        let archive = match unsafe { open_prefab_archive(prefab_pamt_path) } {
            Ok(a) => a,
            Err(rc) => return rc,
        };
        match CrimsonItemPartPrefabHandle::from_bytes_with_prefabs(
            slice(iteminfo_pabgb, iteminfo_pabgb_len),
            slice(stringinfo_pabgb, stringinfo_pabgb_len),
            slice(partprefab_pabgb, partprefab_pabgb_len),
            slice(partprefab_pabgh, partprefab_pabgh_len),
            archive,
        ) {
            Ok(h) => {
                unsafe { *out_handle = Box::into_raw(Box::new(h)) };
                error::OK
            }
            Err(_) => error::BODY_PARSE,
        }
    }))
    .unwrap_or(error::PANIC)
}

/// File-path form of
/// [`crimson_item_part_prefab_load_from_bytes_with_prefab_pamt`].
///
/// # Safety
/// All five path arguments must be NUL-terminated UTF-8 strings.
/// `out_handle` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_load_from_file_with_prefab_pamt(
    iteminfo_pabgb_path: *const c_char,
    stringinfo_pabgb_path: *const c_char,
    partprefab_pabgb_path: *const c_char,
    partprefab_pabgh_path: *const c_char,
    prefab_pamt_path: *const c_char,
    out_handle: *mut *mut CrimsonItemPartPrefabHandle,
) -> i32 {
    let paths = [
        iteminfo_pabgb_path,
        stringinfo_pabgb_path,
        partprefab_pabgb_path,
        partprefab_pabgh_path,
    ];
    if paths.iter().any(|p| p.is_null()) || prefab_pamt_path.is_null() || out_handle.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let mut buffers: [Vec<u8>; 4] = Default::default();
        for (i, p) in paths.iter().enumerate() {
            let Ok(s) = unsafe { CStr::from_ptr(*p) }.to_str() else {
                return error::INVALID_PATH;
            };
            buffers[i] = match std::fs::read(s) {
                Ok(b) => b,
                Err(_) => return error::IO,
            };
        }
        let archive = match unsafe { open_prefab_archive(prefab_pamt_path) } {
            Ok(a) => a,
            Err(rc) => return rc,
        };
        let [it, si, pp_b, pp_h] = buffers;
        match CrimsonItemPartPrefabHandle::from_bytes_with_prefabs(&it, &si, &pp_b, &pp_h, archive)
        {
            Ok(h) => {
                unsafe { *out_handle = Box::into_raw(Box::new(h)) };
                error::OK
            }
            Err(_) => error::BODY_PARSE,
        }
    }))
    .unwrap_or(error::PANIC)
}

/// Merge an installed DLC into a loaded handle: its `iteminfo` and
/// `stringinfo` bodies (`iteminfo.dlc_01.staticinfobody`,
/// `stringinfo.dlc_01.staticinfobody` from `<install>/dlc/<name>/0008`) and,
/// for a handle from a `_with_prefab_pamt` loader, the DLC's character
/// PAMT (`<install>/dlc/<name>/0009/0.pamt`). DLC prefabs are tried first,
/// then the base ones, so a DLC item can wear a base prefab. The dye rows
/// stay the base table's (`partprefabdyeslotinfo.dlc_01` is empty; the
/// base table already holds the DLC meshes' rows).
///
/// Adds the items the handle has no rows for; an item it already resolves
/// keeps its base join (items both tables carry join identically).
/// `*out_added` = items added.
///
/// **Optional.** Without the DLC installed (Steam installs `dlc/dlc_01` only
/// for owners) skip this call: every function works on the base items. An
/// error leaves the handle unchanged, so a failed merge never breaks the
/// base answers. `dlc_prefab_pamt_path` may be null (no DLC prefabs; a
/// name-join handle ignores it). Call once per DLC, in folder order. Not
/// thread-safe against concurrent lookups on the same handle.
///
/// Returns `IO` / `BODY_PARSE` / `NOT_FOUND` for the PAMT as the
/// `_with_prefab_pamt` loaders, `BODY_PARSE` for a table that does not
/// parse.
///
/// # Safety
/// `handle` and `out_added` must be non-null; each `*_pabgb` must point to
/// `*_len` readable bytes (null iff the length is 0); `dlc_prefab_pamt_path`
/// must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_merge_dlc_from_bytes(
    handle: *mut CrimsonItemPartPrefabHandle,
    iteminfo_pabgb: *const u8,
    iteminfo_pabgb_len: usize,
    stringinfo_pabgb: *const u8,
    stringinfo_pabgb_len: usize,
    dlc_prefab_pamt_path: *const c_char,
    out_added: *mut u32,
) -> i32 {
    if handle.is_null() || out_added.is_null() {
        return error::NULL_ARG;
    }
    if (iteminfo_pabgb.is_null() && iteminfo_pabgb_len != 0)
        || (stringinfo_pabgb.is_null() && stringinfo_pabgb_len != 0)
    {
        return error::NULL_ARG;
    }
    unsafe { *out_added = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &mut *handle };
        let it = unsafe { super::slice_from_raw_or_empty(iteminfo_pabgb, iteminfo_pabgb_len) };
        let si = unsafe { super::slice_from_raw_or_empty(stringinfo_pabgb, stringinfo_pabgb_len) };
        // A name-join handle has no prefab archive to extend, so its path is
        // not even opened.
        let archive = if dlc_prefab_pamt_path.is_null() || matches!(h.resolver, Resolver::Names(_)) {
            None
        } else {
            match unsafe { open_prefab_archive(dlc_prefab_pamt_path) } {
                Ok(a) => Some(a),
                Err(rc) => return rc,
            }
        };
        match h.merge_dlc(it, si, archive) {
            Ok(added) => {
                unsafe { *out_added = added };
                error::OK
            }
            Err(_) => error::BODY_PARSE,
        }
    }))
    .unwrap_or(error::PANIC)
}

/// Where an item's join came from: 0 = the base table, `n` = the `n`-th
/// [`crimson_item_part_prefab_merge_dlc_from_bytes`]. Lets a list hide DLC
/// items. `NOT_FOUND` (and 0) when the item has no rows.
///
/// # Safety
/// `handle` and `out_source` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_source(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    out_source: *mut u32,
) -> i32 {
    if handle.is_null() || out_source.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_source = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        if !h.variants_by_item.contains_key(&item_key) {
            return error::NOT_FOUND;
        }
        unsafe { *out_source = h.source_by_item.get(&item_key).copied().unwrap_or(0) };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Free a handle returned by any loader.
///
/// # Safety
/// `handle` must be null or a pointer previously returned by one of
/// the loaders and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_free(
    handle: *mut CrimsonItemPartPrefabHandle,
) {
    if handle.is_null() {
        return;
    }
    unsafe {
        let _ = Box::from_raw(handle);
    }
}

// ── Lookups ────────────────────────────────────────────────────────────────

/// Number of items with at least one resolvable partprefab key. Useful
/// for diagnostics — divide by `iteminfo`'s total item count to get a
/// coverage estimate.
///
/// # Safety
/// `handle` must be live; `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_resolved_item_count(
    handle: *const CrimsonItemPartPrefabHandle,
    out_count: *mut u32,
) -> i32 {
    if handle.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_count = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        unsafe { *out_count = h.part_prefab_keys_by_item.len() as u32 };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Number of partprefab keys resolvable for a given item. Returns
/// `NOT_FOUND` (and writes 0) when the item has no resolvable keys.
///
/// # Safety
/// `handle` and `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_count(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    out_count: *mut u32,
) -> i32 {
    if handle.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_count = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        match h.part_prefab_keys_by_item.get(&item_key) {
            Some(v) => {
                unsafe { *out_count = v.len() as u32 };
                error::OK
            }
            None => {
                unsafe { *out_count = 0 };
                error::NOT_FOUND
            }
        }
    }))
    .unwrap_or(error::PANIC)
}

/// Get the partprefab key at insertion order `idx` for the given item.
///
/// Returns `NOT_FOUND` when the item has no resolvable keys,
/// `OUT_OF_RANGE` when `idx >= count`.
///
/// # Safety
/// `handle` and `out_key` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_key_at(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    idx: u32,
    out_key: *mut u32,
) -> i32 {
    if handle.is_null() || out_key.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_key = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(v) = h.part_prefab_keys_by_item.get(&item_key) else {
            return error::NOT_FOUND;
        };
        let Some(&k) = v.get(idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_key = k };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Get the prefab name string corresponding to the partprefab key at
/// position `idx`. Same indexing as
/// [`crimson_item_part_prefab_lookup_key_at`]. Two-call pattern.
///
/// Returns `NOT_FOUND` when the item has no resolvable keys,
/// `OUT_OF_RANGE` when `idx >= count`.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_prefab_name_at(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    idx: u32,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || required.is_null() {
        return error::NULL_ARG;
    }
    if buf.is_null() && buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe { *required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(v) = h.prefab_names_by_item.get(&item_key) else {
            return error::NOT_FOUND;
        };
        let Some(name) = v.get(idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let needed = name.len() + 1;
        unsafe { *required = needed };
        if buf_len < needed {
            return error::BUFFER_TOO_SMALL;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(name.as_ptr(), buf, name.len());
            *buf.add(name.len()) = 0;
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// The optional tribe / gender filter of the item-level dye lookups.
/// `Ok(None)` for a null pointer.
///
/// # Safety
/// `tribe_gender` must be null or a NUL-terminated string that outlives `'a`.
unsafe fn tribe_gender_arg<'a>(tribe_gender: *const c_char) -> Result<Option<&'a str>, i32> {
    if tribe_gender.is_null() {
        return Ok(None);
    }
    unsafe { CStr::from_ptr(tribe_gender) }
        .to_str()
        .map(Some)
        .map_err(|_| error::INVALID_PATH)
}

/// The dye slot numbers an item offers: the union of the dye slot bits of
/// every `partprefabdyeslotinfo` row of its body variants (bit `n` =
/// `ItemDyeSaveData._dyeSlotNo` `n`, absent = 0). Equals OR-ing
/// `crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits` over the item's
/// keys when `tribe_gender` is null.
///
/// `tribe_gender` (nullable, NUL-terminated) keeps only the variants whose
/// `tribe_gender_list` names it, e.g. `"player_1"` or `"human_female"`.
///
/// Returns `NOT_FOUND` (and writes 0) when the item has no rows, or no
/// variant lists `tribe_gender`; `INVALID_PATH` when `tribe_gender` is not
/// UTF-8.
///
/// # Safety
/// `handle` and `out_bits` must be non-null; `tribe_gender` must be null or
/// a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_dye_slot_bits(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    tribe_gender: *const c_char,
    out_bits: *mut u32,
) -> i32 {
    if handle.is_null() || out_bits.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_bits = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let tg = match unsafe { tribe_gender_arg(tribe_gender) } {
            Ok(t) => t,
            Err(rc) => return rc,
        };
        let Some(bits) = h.dye_slot_bits(item_key, tg) else {
            return error::NOT_FOUND;
        };
        unsafe { *out_bits = bits };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Every dye slot number a material channel of the item's rows carries
/// (`mat_indices`), whether or not the current mask enables it: a superset
/// of [`crimson_item_part_prefab_lookup_dye_slot_bits`]. Saves written
/// before 2.01 hold `_dyeSlotNo` values in this set but outside the
/// current masks, so an editor should keep such elements rather than
/// treat them as invalid.
/// Same arguments and return codes as `lookup_dye_slot_bits`.
///
/// # Safety
/// As [`crimson_item_part_prefab_lookup_dye_slot_bits`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_channel_dye_slot_bits(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    tribe_gender: *const c_char,
    out_bits: *mut u32,
) -> i32 {
    if handle.is_null() || out_bits.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_bits = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let tg = match unsafe { tribe_gender_arg(tribe_gender) } {
            Ok(t) => t,
            Err(rc) => return rc,
        };
        let Some(bits) = h.channel_dye_slot_bits(item_key, tg) else {
            return error::NOT_FOUND;
        };
        unsafe { *out_bits = bits };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Default material name of dye slot number `dye_slot_no` on an item: the
/// first non-empty name over its rows, in variant then mesh order. Variants
/// can disagree; pass `tribe_gender` to pick one. Writes
/// `""` when the number is used but no channel names a material. Two-call
/// pattern.
///
/// Returns `NOT_FOUND` as [`crimson_item_part_prefab_lookup_dye_slot_bits`],
/// `OUT_OF_RANGE` when no selected row uses `dye_slot_no`.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`; `tribe_gender` must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_lookup_dye_slot_material(
    handle: *const CrimsonItemPartPrefabHandle,
    item_key: u32,
    tribe_gender: *const c_char,
    dye_slot_no: u8,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || required.is_null() {
        return error::NULL_ARG;
    }
    if buf.is_null() && buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe { *required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let tg = match unsafe { tribe_gender_arg(tribe_gender) } {
            Ok(t) => t,
            Err(rc) => return rc,
        };
        let name = match h.dye_slot_material(item_key, tg, dye_slot_no) {
            Err(()) => return error::NOT_FOUND,
            Ok(None) => return error::OUT_OF_RANGE,
            Ok(Some(m)) => m,
        };
        let needed = name.len() + 1;
        unsafe { *required = needed };
        if buf_len < needed {
            return error::BUFFER_TOO_SMALL;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(name.as_ptr(), buf, name.len());
            *buf.add(name.len()) = 0;
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Constants for `out_resolve_source` of
/// [`crimson_item_part_prefab_resolve_dye_slot_count`].
///
/// Numeric stability: these constants are part of the C ABI surface
/// and MUST NOT be reassigned. Add new states with the next free
/// integer; never reuse a retired one.
pub mod resolve_dye_slot_count_source {
    /// `out_slot_count` is the number of dye slot numbers the item
    /// offers: the bits set in the union of its rows' dye slot masks.
    pub const DIRECT: u32 = 0;
    /// `item_key` has no entry in the `item_part_prefab` join — its
    /// mesh prefab(s) aren't in `partprefabdyeslotinfo`. With a name-join
    /// handle this is common, typically a body-type variant (goblin /
    /// dwarf / tribe mesh) that shares the human male's dye-slot layout
    /// but isn't itself listed; with a handle from the `_with_prefab_pamt`
    /// loaders it is rare. Editor should fall back to a curated default (e.g. the
    /// human-male equip-slot prefab's slot count) or display
    /// "unknown" with a warning. `out_slot_count` is 0.
    pub const NOT_RESOLVED_NO_PARTPREFAB: u32 = 1;
    /// `item_key` mapped to a partprefab via the join, but that
    /// partprefab key isn't in `partprefabdyeslotinfo`. This
    /// shouldn't happen given how the join is built (it only emits
    /// keys that exist in the slot-info table) but the guard stays
    /// in place for defense-in-depth — a future patch could split
    /// the tables. `out_slot_count` is 0.
    pub const NOT_RESOLVED_NO_SLOT_INFO: u32 = 2;
}

/// One-shot "how many dye slots does this item have?": the number of
/// `_dyeSlotNo` values the item offers, i.e. the bits set in the union of
/// [`crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits`] over every
/// row key the join gives the item (all body variants and meshes). For
/// the numbers themselves, which need not be contiguous, use
/// [`crimson_item_part_prefab_lookup_dye_slot_bits`]; this count is its
/// popcount when both handles come from the same install. A row's
/// `slot_count` counts its mesh's sub-meshes, not dye slots, and is not
/// this number.
///
/// [`crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits`]: super::part_prefab_dye_slot_info::crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits
///
/// **Return shape**: always returns `OK` (or `NULL_ARG` / `PANIC` for
/// fatal call errors). The "did it resolve?" question is communicated
/// via `out_resolve_source`:
///
/// - `DIRECT` (0): `out_slot_count` is the item's dye slot count.
/// - `NOT_RESOLVED_NO_PARTPREFAB` (1): item has no partprefab mapping;
///   editor should fall back to a default or display "unknown".
/// - `NOT_RESOLVED_NO_SLOT_INFO` (2): partprefab present but missing
///   from the slot-info table (shouldn't happen given how the join
///   is built; defensive).
///
/// In all non-`DIRECT` cases `*out_slot_count = 0`.
///
/// # Safety
/// All four pointer arguments must be non-null. Both handles must be
/// live (returned by their respective loaders and not yet freed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_item_part_prefab_resolve_dye_slot_count(
    item_part_prefab_handle: *const CrimsonItemPartPrefabHandle,
    slot_info_handle: *const super::part_prefab_dye_slot_info::CrimsonPartPrefabDyeSlotInfoHandle,
    item_key: u32,
    out_slot_count: *mut u32,
    out_resolve_source: *mut u32,
) -> i32 {
    if item_part_prefab_handle.is_null()
        || slot_info_handle.is_null()
        || out_slot_count.is_null()
        || out_resolve_source.is_null()
    {
        return error::NULL_ARG;
    }
    unsafe {
        *out_slot_count = 0;
        *out_resolve_source = resolve_dye_slot_count_source::NOT_RESOLVED_NO_PARTPREFAB;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let ipp = unsafe { &*item_part_prefab_handle };

        // Step 1: ItemKey → every prefab row key of the item.
        let Some(prefab_keys) = ipp.part_prefab_keys_by_item.get(&item_key) else {
            return error::OK; // NOT_RESOLVED_NO_PARTPREFAB (already written)
        };

        // Step 2: OR the dye slot bits of the rows the slot-info table has.
        let mut bits = 0u32;
        let mut found = false;
        for &pp_key in prefab_keys {
            let mut row_bits = 0u32;
            let rc = unsafe {
                super::part_prefab_dye_slot_info::crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits(
                    slot_info_handle,
                    pp_key,
                    &mut row_bits,
                )
            };
            match rc {
                x if x == error::OK => {
                    bits |= row_bits;
                    found = true;
                }
                x if x == error::NOT_FOUND => {}
                // PANIC / NULL_ARG from the slot-info bridge: don't swallow it.
                other => return other,
            }
        }
        unsafe {
            if found {
                *out_slot_count = bits.count_ones();
                *out_resolve_source = resolve_dye_slot_count_source::DIRECT;
            } else {
                *out_resolve_source = resolve_dye_slot_count_source::NOT_RESOLVED_NO_SLOT_INFO;
            }
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

#[cfg(test)]
mod tests {
    use crate::binary::gamedata_layout;
    use super::*;
    use crate::c_abi::paz::crimson_paz_extract_file;
    use std::ffi::{CStr, CString};
    use std::path::PathBuf;
    use std::ptr;

    fn find_pamt() -> Option<PathBuf> {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let p = game_root.join("0008").join("0.pamt");
        p.is_file().then_some(p)
    }

    fn extract_file(pamt: &CStr, dir: &str, name: &str) -> Vec<u8> {
        let dir_c = CString::new(dir).unwrap();
        let name_c = CString::new(name).unwrap();
        let mut needed: usize = 0;
        let rc = unsafe {
            crimson_paz_extract_file(
                pamt.as_ptr(),
                dir_c.as_ptr(),
                name_c.as_ptr(),
                ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        assert_eq!(rc, error::BUFFER_TOO_SMALL);
        let mut buf = vec![0u8; needed];
        let rc = unsafe {
            crimson_paz_extract_file(
                pamt.as_ptr(),
                dir_c.as_ptr(),
                name_c.as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut needed,
            )
        };
        assert_eq!(rc, error::OK);
        buf.truncate(needed);
        buf
    }

    #[test]
    fn c_abi_item_part_prefab_live() {
        let Some(pamt_path) = find_pamt() else {
            eprintln!("skipping c_abi_item_part_prefab_live: no game install");
            return;
        };
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let item_b = extract_file(
            pamt.as_c_str(),
            gamedata_layout::bin_dir(),
            &gamedata_layout::body("iteminfo"),
        );
        let si_b = extract_file(
            pamt.as_c_str(),
            gamedata_layout::bin_dir(),
            &gamedata_layout::body("stringinfo"),
        );
        let pp_b = extract_file(
            pamt.as_c_str(),
            gamedata_layout::bin_dir(),
            &gamedata_layout::body("partprefabdyeslotinfo"),
        );
        let pp_h = extract_file(
            pamt.as_c_str(),
            gamedata_layout::bin_dir(),
            &gamedata_layout::header("partprefabdyeslotinfo"),
        );

        let mut h: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_item_part_prefab_load_from_bytes(
                item_b.as_ptr(),
                item_b.len(),
                si_b.as_ptr(),
                si_b.len(),
                pp_b.as_ptr(),
                pp_b.len(),
                pp_h.as_ptr(),
                pp_h.len(),
                &mut h,
            )
        };
        assert_eq!(rc, error::OK);
        assert!(!h.is_null());

        let mut resolved_items: u32 = 0;
        assert_eq!(
            unsafe { crimson_item_part_prefab_resolved_item_count(h, &mut resolved_items) },
            error::OK
        );
        // A floor well under the name join's real count, leaving headroom
        // for patch drift.
        assert!(
            resolved_items >= 50,
            "expected ≥50 items with partprefab keys, got {resolved_items}"
        );

        // NOT_FOUND for an unknown item key.
        let mut c: u32 = 0;
        assert_eq!(
            unsafe { crimson_item_part_prefab_lookup_count(h, u32::MAX, &mut c) },
            error::NOT_FOUND
        );
        assert_eq!(c, 0);

        // Pin invariants on a resolved item: its keys + names must be
        // non-empty and the same length, and every returned partprefab key
        // must round-trip its prefab_name. This guards against desync
        // between the two parallel HashMap entries.
        // The handle has no enumeration, so scan a capped item-key range
        // for the first item with a resolved count.
        let mut found_item: Option<u32> = None;
        for k in 1..200000u32 {
            let mut n: u32 = 0;
            if unsafe { crimson_item_part_prefab_lookup_count(h, k, &mut n) } == error::OK
                && n > 0
            {
                found_item = Some(k);
                break;
            }
        }
        let item = found_item.expect("at least one item must have a resolved partprefab key");
        let mut cnt: u32 = 0;
        assert_eq!(
            unsafe { crimson_item_part_prefab_lookup_count(h, item, &mut cnt) },
            error::OK
        );
        assert!(cnt > 0);
        let mut pk: u32 = 0;
        assert_eq!(
            unsafe { crimson_item_part_prefab_lookup_key_at(h, item, 0, &mut pk) },
            error::OK
        );
        assert!(pk != 0, "resolved partprefab key must be non-zero");

        // Prefab name round-trip — two-call pattern.
        let mut req: usize = 0;
        let rc = unsafe {
            crimson_item_part_prefab_lookup_prefab_name_at(
                h,
                item,
                0,
                ptr::null_mut(),
                0,
                &mut req,
            )
        };
        assert_eq!(rc, error::BUFFER_TOO_SMALL);
        assert!(req > 1);
        let mut buf = vec![0u8; req];
        let mut req2: usize = 0;
        let rc = unsafe {
            crimson_item_part_prefab_lookup_prefab_name_at(
                h,
                item,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &mut req2,
            )
        };
        assert_eq!(rc, error::OK);
        let name = std::str::from_utf8(&buf[..req2 - 1]).unwrap();
        // Prefab names all start with `cd_` per the partprefab schema.
        assert!(
            name.starts_with("cd_"),
            "resolved prefab name does not start with cd_: {name:?}"
        );

        // OUT_OF_RANGE for an idx past the end.
        assert_eq!(
            unsafe { crimson_item_part_prefab_lookup_key_at(h, item, cnt, &mut pk) },
            error::OUT_OF_RANGE
        );

        unsafe { crimson_item_part_prefab_free(h) };
    }

    #[test]
    fn c_abi_item_part_prefab_null_args() {
        let mut sh: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        assert_eq!(
            unsafe {
                crimson_item_part_prefab_load_from_bytes(
                    ptr::null(),
                    16,
                    ptr::null(),
                    16,
                    ptr::null(),
                    16,
                    ptr::null(),
                    16,
                    &mut sh,
                )
            },
            error::NULL_ARG,
        );
        assert_eq!(
            unsafe {
                crimson_item_part_prefab_load_from_bytes(
                    [0u8; 1].as_ptr(),
                    1,
                    [0u8; 1].as_ptr(),
                    1,
                    [0u8; 1].as_ptr(),
                    1,
                    [0u8; 1].as_ptr(),
                    1,
                    ptr::null_mut(),
                )
            },
            error::NULL_ARG,
        );
    }

    /// Live test for the dye-slot-count wrapper. Walks the
    /// resolved-items set, asserts every directly-resolved item gives
    /// a count of at most 12 that equals the popcount of its dye slot
    /// bits. Also pins NOT_RESOLVED_NO_PARTPREFAB for an unknown item key
    /// and the three dye slots of 121013.
    #[test]
    fn c_abi_item_part_prefab_resolve_dye_slot_count_live() {
        use super::super::part_prefab_dye_slot_info::*;
        let Some(pamt_path) = find_pamt() else {
            eprintln!("skipping: no game install");
            return;
        };
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let item_b =
            extract_file(pamt.as_c_str(), gamedata_layout::bin_dir(), &gamedata_layout::body("iteminfo"));
        let si_b =
            extract_file(pamt.as_c_str(), gamedata_layout::bin_dir(), &gamedata_layout::body("stringinfo"));
        let pp_b = extract_file(
            pamt.as_c_str(),
            gamedata_layout::bin_dir(),
            &gamedata_layout::body("partprefabdyeslotinfo"),
        );
        let pp_h = extract_file(
            pamt.as_c_str(),
            gamedata_layout::bin_dir(),
            &gamedata_layout::header("partprefabdyeslotinfo"),
        );

        // Build both handles.
        let mut ipp_handle: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_item_part_prefab_load_from_bytes(
                item_b.as_ptr(), item_b.len(),
                si_b.as_ptr(), si_b.len(),
                pp_b.as_ptr(), pp_b.len(),
                pp_h.as_ptr(), pp_h.len(),
                &mut ipp_handle,
            )
        };
        assert_eq!(rc, error::OK);

        let mut slot_handle: *mut CrimsonPartPrefabDyeSlotInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_part_prefab_dye_slot_info_load_from_bytes(
                pp_b.as_ptr(), pp_b.len(),
                pp_h.as_ptr(), pp_h.len(),
                &mut slot_handle,
            )
        };
        assert_eq!(rc, error::OK);

        // Unknown item key → NOT_RESOLVED_NO_PARTPREFAB.
        let mut count: u32 = 99;
        let mut source: u32 = 99;
        let rc = unsafe {
            crimson_item_part_prefab_resolve_dye_slot_count(
                ipp_handle, slot_handle, u32::MAX,
                &mut count, &mut source,
            )
        };
        assert_eq!(rc, error::OK);
        assert_eq!(count, 0, "unknown key should yield 0 slot count");
        assert_eq!(
            source, resolve_dye_slot_count_source::NOT_RESOLVED_NO_PARTPREFAB,
            "unknown key should report NOT_RESOLVED_NO_PARTPREFAB",
        );

        // Find a directly-resolvable item by scanning the resolved-items set.
        let mut found_item: Option<u32> = None;
        for k in 1..1_000_000u32 {
            let mut n: u32 = 0;
            if unsafe { crimson_item_part_prefab_lookup_count(ipp_handle, k, &mut n) }
                == error::OK
                && n > 0
            {
                found_item = Some(k);
                break;
            }
        }
        let item = found_item.expect("at least one item must have a resolved partprefab key");

        // Resolve via the wrapper.
        let mut wrapper_count: u32 = 0;
        let mut wrapper_source: u32 = 99;
        let rc = unsafe {
            crimson_item_part_prefab_resolve_dye_slot_count(
                ipp_handle, slot_handle, item,
                &mut wrapper_count, &mut wrapper_source,
            )
        };
        assert_eq!(rc, error::OK);
        assert_eq!(
            wrapper_source, resolve_dye_slot_count_source::DIRECT,
            "resolved item should report DIRECT",
        );
        // A dye slot number is one of the 12 mask flags (2.01+), so the
        // count is at most 12; an item whose meshes have no dyeable channel
        // offers none.
        assert!(wrapper_count <= 12, "dye slot count {wrapper_count} > 12 for item {item}");

        // The count is the popcount of the item's dye slot bits.
        let dye_bits = |k: u32| {
            let mut b = 0u32;
            let rc = unsafe { crimson_item_part_prefab_lookup_dye_slot_bits(ipp_handle, k, ptr::null(), &mut b) };
            (rc, b)
        };
        assert_eq!(dye_bits(item).1.count_ones(), wrapper_count, "item {item}");

        // 121013: one mesh row with one sub-mesh (`slot_count` 1) but three
        // dye slots, so the count cannot come from `slot_count`.
        let mut c121013 = 0u32;
        let mut s121013 = 99u32;
        assert_eq!(
            unsafe {
                crimson_item_part_prefab_resolve_dye_slot_count(
                    ipp_handle, slot_handle, 121_013, &mut c121013, &mut s121013,
                )
            },
            error::OK,
        );
        if s121013 == resolve_dye_slot_count_source::DIRECT {
            assert_eq!(c121013, 3, "121013 has three dye slots");
        }

        // Full sweep: every resolved item gives DIRECT and its popcount.
        let mut direct_count = 0u32;
        let mut not_resolved_no_partprefab = 0u32;
        let mut not_resolved_no_slot_info = 0u32;
        for k in 1..1_000_000u32 {
            let mut n: u32 = 0;
            if unsafe { crimson_item_part_prefab_lookup_count(ipp_handle, k, &mut n) }
                != error::OK
            {
                continue;
            }
            if n == 0 {
                continue;
            }
            let mut c: u32 = 0;
            let mut s: u32 = 0;
            assert_eq!(
                unsafe {
                    crimson_item_part_prefab_resolve_dye_slot_count(
                        ipp_handle, slot_handle, k, &mut c, &mut s,
                    )
                },
                error::OK,
            );
            match s {
                x if x == resolve_dye_slot_count_source::DIRECT => {
                    assert!(c <= 12, "item {k} dye slot count {c} > 12");
                    assert_eq!(dye_bits(k).1.count_ones(), c, "item {k}");
                    direct_count += 1;
                }
                x if x == resolve_dye_slot_count_source::NOT_RESOLVED_NO_PARTPREFAB => {
                    not_resolved_no_partprefab += 1;
                }
                x if x == resolve_dye_slot_count_source::NOT_RESOLVED_NO_SLOT_INFO => {
                    not_resolved_no_slot_info += 1;
                }
                other => panic!("unexpected source {other} for item {k}"),
            }
        }
        eprintln!(
            "resolve_dye_slot_count sweep: direct={direct_count}, \
             no_partprefab={not_resolved_no_partprefab}, no_slot_info={not_resolved_no_slot_info}",
        );
        // A floor under the real count, so the test stays stable across
        // patch drift and item-key reshuffles. The sibling `c_abi_item_part_prefab_live` test
        // pins the broader `resolved_items >= 50` invariant via
        // `crimson_item_part_prefab_resolved_item_count`, which
        // doesn't rely on a key-range scan.
        assert!(
            direct_count >= 30,
            "expected ≥30 DIRECT resolutions in the 1..1M key range, got {direct_count}",
        );
        // NO_PARTPREFAB shouldn't fire from this loop — the loop only
        // visits items WITH a partprefab mapping (lookup_count != 0).
        // If we hit it here, the wrapper's branch logic is wrong.
        assert_eq!(
            not_resolved_no_partprefab, 0,
            "wrapper emitted NO_PARTPREFAB for items in the join — branch logic bug",
        );

        unsafe {
            crimson_part_prefab_dye_slot_info_free(slot_handle);
            crimson_item_part_prefab_free(ipp_handle);
        }
    }

    #[test]
    fn c_abi_item_part_prefab_resolve_dye_slot_count_null_args() {
        // Every required pointer must trigger NULL_ARG.
        let mut count: u32 = 0;
        let mut source: u32 = 0;
        let rc = unsafe {
            crimson_item_part_prefab_resolve_dye_slot_count(
                ptr::null(), ptr::null(), 9102, &mut count, &mut source,
            )
        };
        assert_eq!(rc, error::NULL_ARG);

        // out_slot_count null
        let rc = unsafe {
            crimson_item_part_prefab_resolve_dye_slot_count(
                ptr::null(), ptr::null(), 9102, ptr::null_mut(), &mut source,
            )
        };
        assert_eq!(rc, error::NULL_ARG);

        // out_resolve_source null
        let rc = unsafe {
            crimson_item_part_prefab_resolve_dye_slot_count(
                ptr::null(), ptr::null(), 9102, &mut count, ptr::null_mut(),
            )
        };
        assert_eq!(rc, error::NULL_ARG);
    }

    /// Constants must be distinct and stable. Layout check on the
    /// `resolve_dye_slot_count_source` module.
    #[test]
    fn resolve_dye_slot_count_source_constants_are_distinct() {
        let vals = [
            resolve_dye_slot_count_source::DIRECT,
            resolve_dye_slot_count_source::NOT_RESOLVED_NO_PARTPREFAB,
            resolve_dye_slot_count_source::NOT_RESOLVED_NO_SLOT_INFO,
        ];
        let mut sorted = vals.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), vals.len(), "source constants collide");
        // Pin the numeric values so a future renumbering breaks loud.
        assert_eq!(resolve_dye_slot_count_source::DIRECT, 0);
        assert_eq!(resolve_dye_slot_count_source::NOT_RESOLVED_NO_PARTPREFAB, 1);
        assert_eq!(resolve_dye_slot_count_source::NOT_RESOLVED_NO_SLOT_INFO, 2);
    }

    #[test]
    fn c_abi_item_part_prefab_empty_bytes_yields_empty_handle() {
        // Empty iteminfo + empty stringinfo + empty partprefab must
        // produce a valid (empty) handle without panicking.
        let mut sh: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_item_part_prefab_load_from_bytes(
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                &mut sh,
            )
        };
        assert_eq!(rc, error::OK);
        assert!(!sh.is_null());
        let mut c: u32 = 0;
        assert_eq!(
            unsafe { crimson_item_part_prefab_resolved_item_count(sh, &mut c) },
            error::OK
        );
        assert_eq!(c, 0);
        unsafe { crimson_item_part_prefab_free(sh) };
    }

    /// One `_itemDyeDataList` in a decoded save: the owning item's key and
    /// its `ItemDyeSaveData` elements.
    type DyeList<'a> = (u32, &'a [crate::save::ObjectBlock]);

    fn save_scalar(b: &crate::save::ObjectBlock, n: &str) -> Option<i64> {
        use crate::save::{FieldValue, ScalarValue};
        b.fields.iter().find(|f| f.name == n && f.present).and_then(|f| match &f.value {
            FieldValue::Scalar(ScalarValue::U8(v)) => Some(i64::from(*v)),
            FieldValue::Scalar(ScalarValue::I8(v)) => Some(i64::from(*v)),
            FieldValue::Scalar(ScalarValue::U16(v)) => Some(i64::from(*v)),
            FieldValue::Scalar(ScalarValue::U32(v)) => Some(i64::from(*v)),
            FieldValue::Scalar(ScalarValue::Bool(v)) => Some(i64::from(*v)),
            _ => None,
        })
    }

    /// Every `_itemDyeDataList` under `b`, whatever container holds the item.
    fn dye_lists<'a>(b: &'a crate::save::ObjectBlock, out: &mut Vec<DyeList<'a>>) {
        use crate::save::FieldValue;
        for f in &b.fields {
            if f.name == "_itemDyeDataList"
                && f.present
                && let FieldValue::ObjectList { elements, .. } = &f.value
            {
                let key = save_scalar(b, "_itemKey").unwrap_or(-1) as u32;
                out.push((key, elements));
            }
        }
        for f in &b.fields {
            match &f.value {
                FieldValue::ObjectList { elements, .. } => {
                    for e in elements {
                        dye_lists(e, out);
                    }
                }
                FieldValue::Locator { child: Some(c), .. } => dye_lists(c, out),
                _ => {}
            }
        }
    }

    /// The live join handle plus the slot rows by key, or `None` without an
    /// install.
    fn live_join() -> Option<(
        CrimsonItemPartPrefabHandle,
        HashMap<u32, crate::part_prefab_dye_slot_info::PartPrefabDyeSlotInfoEntry>,
    )> {
        let pamt_path = find_pamt()?;
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let x = |n: String| extract_file(pamt.as_c_str(), gamedata_layout::bin_dir(), &n);
        let item_b = x(gamedata_layout::body("iteminfo"));
        let si_b = x(gamedata_layout::body("stringinfo"));
        let pp_b = x(gamedata_layout::body("partprefabdyeslotinfo"));
        let pp_h = x(gamedata_layout::header("partprefabdyeslotinfo"));
        let h = CrimsonItemPartPrefabHandle::from_bytes(&item_b, &si_b, &pp_b, &pp_h).unwrap();
        let rows = crate::part_prefab_dye_slot_info::parse_part_prefab_dye_slot_info_lossy(&pp_b, &pp_h)
            .into_iter()
            .map(|e| (e.key, e))
            .collect();
        Some((h, rows))
    }

    /// The save's `_dyeSlotNo` is a dye slot number of the item's prefab —
    /// the bit index of the 2.01+ 12-byte mask, not a slot index. Items
    /// 121013 and 131013 were dyed in-game on 1.10; each has one prefab with
    /// one slot, yet three and two dye entries, numbered exactly like the
    /// prefab's dye slots on live 2.06. Skips without the private fixture
    /// repo (`crate::test_fixtures`).
    #[test]
    fn dye_slot_no_is_a_prefab_dye_slot_in_the_1_10_fixture() {
        use crate::save::{Body, Save};
        let Some(raw) =
            crate::test_fixtures::save("1.10/broken_save_after_length_change/base_sample/save.save")
        else {
            return;
        };
        let Some((h, rows)) = live_join() else {
            eprintln!("skipping: no game install");
            return;
        };
        let save = Save::parse(&raw).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let blocks = body.decode_blocks(&save.body);
        let mut lists = Vec::new();
        for b in &blocks {
            dye_lists(b, &mut lists);
        }
        let mut resolved = HashMap::new();
        for (item, elements) in lists {
            let Some(keys) = h.part_prefab_keys_by_item.get(&item) else {
                continue;
            };
            // Absent `_dyeSlotNo` is slot 0.
            let used = elements
                .iter()
                .map(|e| save_scalar(e, "_dyeSlotNo").unwrap_or(0))
                .fold(0u32, |a, n| {
                    let bit = u32::try_from(n).ok().and_then(|n| 1u32.checked_shl(n));
                    a | bit.unwrap_or_else(|| panic!("_dyeSlotNo {n} out of range"))
                });
            let offered = keys.iter().filter_map(|k| rows.get(k)).fold(0, |a, r| a | r.dye_slot_bits());
            assert_eq!(used & !offered, 0, "item {item}: _dyeSlotNo outside the prefab's dye slots");
            resolved.insert(item, (keys.clone(), used));
        }
        assert_eq!(resolved.get(&121013), Some(&(vec![0x8dfa1dd5], 0b111)));
        assert_eq!(resolved.get(&131013), Some(&(vec![0x5cfb1da4], 0b11)));
        assert_eq!(rows[&0x8dfa1dd5].slot_count(), 1);
        assert_eq!(rows[&0x8dfa1dd5].dye_slot_bits(), 0b111);
        assert_eq!(rows[&0x5cfb1da4].dye_slot_bits(), 0b11);
    }

    /// Joins every `_itemDyeDataList` element in the live saves to the
    /// item's `partprefabdyeslotinfo` rows, one block per dyed item, so the
    /// save's `_dyeSlotNo` can be compared against the slot masks. Reads
    /// every `save.save` under `%LOCALAPPDATA%\Pearl Abyss\CD\save`
    /// (override: `CRIMSON_DYE_JOIN_ROOT`, e.g. the private fixture `saves` folder).
    #[test]
    #[ignore]
    fn _probe_dye_save_slot_join() {
        use crate::save::{Body, Save};
        let Some((h, rows)) = live_join() else {
            eprintln!("skipping: no game install");
            return;
        };
        let root = std::env::var_os("CRIMSON_DYE_JOIN_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                    .join("Pearl Abyss")
                    .join("CD")
                    .join("save")
            });
        let mut paths = Vec::new();
        let mut stack = vec![root];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.file_name().is_some_and(|n| n == "save.save") {
                    paths.push(p);
                }
            }
        }
        paths.sort();
        for p in paths {
            let Ok(raw) = std::fs::read(&p) else { continue };
            let (Ok(save), true) = (Save::parse(&raw), raw.get(..4) == Some(b"SAVE")) else {
                println!("SAVE {} unreadable", p.display());
                continue;
            };
            let Ok(body) = Body::parse(&save.body) else {
                continue;
            };
            let blocks = body.decode_blocks(&save.body);
            let mut lists = Vec::new();
            for b in &blocks {
                dye_lists(b, &mut lists);
            }
            println!("SAVE {} dyed_items={}", p.display(), lists.len());
            for (key, elements) in lists {
                println!("ITEM {key}");
                for e in elements {
                    let s = |n| save_scalar(e, n);
                    println!(
                        "  DYE no={:?} rgba={:?},{:?},{:?},{:?} grime={:?} grp={:?} pal={:?} nosym={:?}",
                        s("_dyeSlotNo"),
                        s("_dyeColorR"),
                        s("_dyeColorG"),
                        s("_dyeColorB"),
                        s("_dyeColorA"),
                        s("_grimeOpacity"),
                        s("_dyeColorGroupInfoKey").map(|v| format!("{v:x}")),
                        s("_texturePalleteKey"),
                        s("_disableSymbol"),
                    );
                }
                let keys = h.part_prefab_keys_by_item.get(&key).into_iter().flatten();
                let names = h.prefab_names_by_item.get(&key).into_iter().flatten();
                for (pk, name) in keys.zip(names) {
                    let Some(r) = rows.get(pk) else { continue };
                    println!(
                        "  PREFAB {pk:08x} {name} slots={} dye_slot_bits={:012b}",
                        r.slots.len(),
                        r.dye_slot_bits()
                    );
                    for (i, s) in r.slots.iter().enumerate() {
                        let m: String = s.mask.iter().map(|b| char::from(b'0' + b)).collect();
                        println!(
                            "    SLOT {i} mi={:?} mats={:?} mask={m} active={:?} extra={}",
                            s.mat_indices,
                            s.default_materials,
                            s.active_channels(),
                            s.extra_layers.len()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn prefab_pac_paths_reads_length_prefixed_pac_strings() {
        let s = |v: &str| {
            let mut b = (v.len() as u32).to_le_bytes().to_vec();
            b.extend_from_slice(v.as_bytes());
            b
        };
        let mut blob = b"\x01\x02junk".to_vec();
        blob.extend(s("Upperbody"));
        blob.extend(s("character/model/a/b_ub.pac"));
        blob.push(b'y');
        blob.extend(s("character/model/a/b_ub.pac_xml"));
        blob.extend(s("character/model/a/b_lb.pac"));
        blob.extend(s("character/model/a/B_HD.PAC"));
        blob.extend(s("character\\model\\a\\b_ft.pac"));
        assert_eq!(
            prefab_pac_paths(&blob),
            [
                "character/model/a/b_ub.pac",
                "character/model/a/b_lb.pac",
                "character/model/a/B_HD.PAC",
                "character/model/a/b_ft.pac",
            ]
        );
        assert!(prefab_pac_paths(&[]).is_empty());
        assert!(prefab_pac_paths(&[5, 0, 0]).is_empty());
    }

    /// The live 2.06 tables, the character PAMT next to the gamedata group,
    /// and the prefab-join handle built through the C ABI.
    struct LivePrefabJoin {
        item_b: Vec<u8>,
        h: *mut CrimsonItemPartPrefabHandle,
    }

    impl Drop for LivePrefabJoin {
        fn drop(&mut self) {
            unsafe { crimson_item_part_prefab_free(self.h) };
        }
    }

    fn live_prefab_join() -> Option<LivePrefabJoin> {
        let pamt_path = find_pamt()?;
        let prefab_pamt = pamt_path.parent()?.parent()?.join("0009").join("0.pamt");
        if !prefab_pamt.is_file() {
            return None;
        }
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let x = |n: String| extract_file(pamt.as_c_str(), gamedata_layout::bin_dir(), &n);
        let item_b = x(gamedata_layout::body("iteminfo"));
        let si_b = x(gamedata_layout::body("stringinfo"));
        let pp_b = x(gamedata_layout::body("partprefabdyeslotinfo"));
        let pp_h = x(gamedata_layout::header("partprefabdyeslotinfo"));
        let prefab_c = CString::new(prefab_pamt.to_str().unwrap()).unwrap();
        let mut h: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                item_b.as_ptr(),
                item_b.len(),
                si_b.as_ptr(),
                si_b.len(),
                pp_b.as_ptr(),
                pp_b.len(),
                pp_h.as_ptr(),
                pp_h.len(),
                prefab_c.as_ptr(),
                &mut h,
            )
        };
        assert_eq!(rc, error::OK);
        Some(LivePrefabJoin { item_b, h })
    }

    fn keys_of(h: *const CrimsonItemPartPrefabHandle, item: u32) -> Vec<u32> {
        let mut n = 0u32;
        if unsafe { crimson_item_part_prefab_lookup_count(h, item, &mut n) } != error::OK {
            return Vec::new();
        }
        (0..n)
            .map(|i| {
                let mut k = 0u32;
                assert_eq!(unsafe { crimson_item_part_prefab_lookup_key_at(h, item, i, &mut k) }, error::OK);
                k
            })
            .collect()
    }

    fn bits_of(h: *const CrimsonItemPartPrefabHandle, item: u32, tg: Option<&str>) -> (i32, u32) {
        let tg = tg.map(|t| CString::new(t).unwrap());
        let mut bits = u32::MAX;
        let rc = unsafe {
            crimson_item_part_prefab_lookup_dye_slot_bits(
                h,
                item,
                tg.as_ref().map_or(ptr::null(), |t| t.as_ptr()),
                &mut bits,
            )
        };
        (rc, bits)
    }

    fn material_of(h: *const CrimsonItemPartPrefabHandle, item: u32, tg: Option<&str>, n: u8) -> Result<String, i32> {
        let tg = tg.map(|t| CString::new(t).unwrap());
        let tgp = tg.as_ref().map_or(ptr::null(), |t| t.as_ptr());
        let mut req = 0usize;
        let rc = unsafe {
            crimson_item_part_prefab_lookup_dye_slot_material(h, item, tgp, n, ptr::null_mut(), 0, &mut req)
        };
        if rc != error::BUFFER_TOO_SMALL {
            return Err(rc);
        }
        let mut buf = vec![0u8; req];
        let rc = unsafe {
            crimson_item_part_prefab_lookup_dye_slot_material(h, item, tgp, n, buf.as_mut_ptr(), buf.len(), &mut req)
        };
        assert_eq!(rc, error::OK);
        Ok(String::from_utf8(buf[..req - 1].to_vec()).unwrap())
    }

    /// Every `partprefabdyeslotinfo` row is one `.pac` mesh, keyed by the
    /// checksum of its path (the last slot's `tail_name`).
    #[test]
    fn part_prefab_key_is_the_pac_path_checksum_live() {
        // Only the 0008 table is needed, not the 0009 prefabs or the join.
        let (Some(pp_b), Some(pp_h)) = (
            gamedata_layout::extract_bin(&gamedata_layout::body("partprefabdyeslotinfo")),
            gamedata_layout::extract_bin(&gamedata_layout::header("partprefabdyeslotinfo")),
        ) else {
            eprintln!("skipping: no game install");
            return;
        };
        let rows = crate::part_prefab_dye_slot_info::parse_part_prefab_dye_slot_info_lossy(&pp_b, &pp_h);
        let listed = crate::binary::static_header::detect_named_pair(&pp_h, &pp_b).expect("2.06 header").2.len();
        assert_eq!(rows.len(), listed, "every row the header lists parses");
        for r in &rows {
            let pac = &r.slots.last().expect("row has slots").tail_name;
            assert!(pac.ends_with(".pac"), "{:08x}: last tail {pac:?}", r.key);
            assert_eq!(part_prefab_key_for_pac(pac), r.key, "{pac}");
        }
        assert_eq!(
            part_prefab_key_for_pac("character/model/1_pc/1_phm/armor/9_upperbody/cd_phm_00_ub_00_0374.pac"),
            0xe3634591
        );
    }

    /// The prefab join on live 2.06: body-type armor resolves through its
    /// `.prefab`'s meshes, the slot numbers dyed in game on 2.06 (111147 in
    /// save slot102: `_dyeSlotNo` 0, 1, 7) are among them, and the join
    /// covers nearly every dyeable item.
    #[test]
    fn c_abi_item_part_prefab_with_prefab_pamt_live() {
        let Some(j) = live_prefab_join() else {
            eprintln!("skipping: no game install");
            return;
        };
        let h = j.h;

        // 111147 Demeniss Honor Armor: prefab cd_m0001_00_so_phm_ub_31067
        // → ub / lb / lb_belt / sho _31066 meshes.
        assert_eq!(keys_of(h, 111147), [0xf407029b, 0x4170373c, 0x86db33f9, 0xf736011d]);
        let (rc, bits) = bits_of(h, 111147, None);
        assert_eq!(rc, error::OK);
        assert_eq!(bits & 0b1000_0011, 0b1000_0011, "slot102 dyed numbers 0, 1, 7");
        assert_eq!(bits, 0b1111_1111);
        assert_eq!(bits_of(h, 111147, Some("player_1")), (error::OK, 0b1111_1111));
        assert_eq!(bits_of(h, 111147, Some("human_female")).0, error::NOT_FOUND);
        // 9102 Hernand ceremonial guard armor: cd_phm_00_ub_00_0374.
        assert_eq!(keys_of(h, 9102), [0xe3634591, 0xed21cd67, 0x30ffb974, 0x86db33f9, 0xbd4d4886]);
        assert_eq!(bits_of(h, 9102, None), (error::OK, 0b0010_1100_1101));
        // The name join sends this spear to a horse-saddle hook mesh.
        assert_eq!(
            keys_of(h, 1001163),
            [part_prefab_key_for_pac("character/model/1_pc/1_phm/weapon/2_twohandweapon/cd_phm_02_spear_0029.pac")]
        );

        // Variants that differ: 133172's male mesh offers 0..4, the female 0..2.
        assert_eq!(bits_of(h, 133172, None), (error::OK, 0b11111));
        assert_eq!(bits_of(h, 133172, Some("player_1")), (error::OK, 0b11111));
        assert_eq!(bits_of(h, 133172, Some("human_female")), (error::OK, 0b111));
        assert_eq!(material_of(h, 133172, Some("player_1"), 0).as_deref(), Ok("cloth"));
        assert_eq!(material_of(h, 133172, Some("human_female"), 0).as_deref(), Ok("leather"));
        assert_eq!(material_of(h, 133172, None, 0).as_deref(), Ok("cloth"));
        assert_eq!(material_of(h, 111147, None, 11), Err(error::OUT_OF_RANGE));
        assert_eq!(material_of(h, u32::MAX, None, 0), Err(error::NOT_FOUND));
        assert_eq!(bits_of(h, u32::MAX, None), (error::NOT_FOUND, 0));

        // Coverage: at least 98% of is_dyeable items have a row.
        let (mut dyeable, mut resolved) = (0u32, 0u32);
        let mut off = 0;
        while off < j.item_b.len() {
            let it = crate::item_info::read_item(&j.item_b, &mut off).unwrap();
            if it.is_dyeable != 0 {
                dyeable += 1;
                resolved += u32::from(bits_of(h, it.key.0, None).0 == error::OK);
            }
        }
        println!("prefab coverage: {resolved} of {dyeable} dyeable items resolve");
        assert!(dyeable >= 900, "dyeable {dyeable}");
        assert!(resolved * 100 >= dyeable * 98, "resolved {resolved} / {dyeable}");
    }

    #[test]
    fn c_abi_item_part_prefab_with_prefab_pamt_null_args() {
        let mut h: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        let p = CString::new("x").unwrap();
        unsafe {
            assert_eq!(
                crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                    ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, ptr::null(), &mut h
                ),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                    ptr::null(), 1, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, p.as_ptr(), &mut h
                ),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                    ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, p.as_ptr(), &mut h
                ),
                error::IO
            );
            assert!(h.is_null());
            assert_eq!(
                crimson_item_part_prefab_load_from_file_with_prefab_pamt(
                    p.as_ptr(), p.as_ptr(), p.as_ptr(), p.as_ptr(), ptr::null(), &mut h
                ),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_load_from_file_with_prefab_pamt(
                    p.as_ptr(), p.as_ptr(), p.as_ptr(), p.as_ptr(), p.as_ptr(), &mut h
                ),
                error::IO
            );
            let mut bits = 0u32;
            let mut req = 0usize;
            assert_eq!(
                crimson_item_part_prefab_lookup_dye_slot_bits(ptr::null(), 1, ptr::null(), &mut bits),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_lookup_channel_dye_slot_bits(ptr::null(), 1, ptr::null(), &mut bits),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_lookup_dye_slot_material(
                    ptr::null(), 1, ptr::null(), 0, ptr::null_mut(), 0, &mut req
                ),
                error::NULL_ARG
            );
        }
    }

    /// The 1.10 fixtures hold dyed body-type armor the name join cannot
    /// resolve (200914, 1000313, 2111103, 103023). Through the prefab join
    /// every `_dyeSlotNo` they carry is one of the item's channel numbers on
    /// live 2.06; three of them are numbers whose 2.06 mask bit is clear.
    /// Skips without the private fixtures or an install.
    #[test]
    fn dye_slot_no_is_an_item_dye_slot_via_prefabs_in_the_1_10_fixture() {
        use crate::save::{Body, Save};
        let Some(raw) =
            crate::test_fixtures::save("1.10/broken_save_after_length_change/base_sample/save.save")
        else {
            return;
        };
        let Some(j) = live_prefab_join() else {
            eprintln!("skipping: no game install");
            return;
        };
        let save = Save::parse(&raw).unwrap();
        let body = Body::parse(&save.body).unwrap();
        let blocks = body.decode_blocks(&save.body);
        let mut lists = Vec::new();
        for b in &blocks {
            dye_lists(b, &mut lists);
        }
        let mut used_by_item = HashMap::new();
        for (item, elements) in lists {
            let used = elements
                .iter()
                .map(|e| save_scalar(e, "_dyeSlotNo").unwrap_or(0))
                .fold(0u32, |a, n| {
                    let bit = u32::try_from(n).ok().and_then(|n| 1u32.checked_shl(n));
                    a | bit.unwrap_or_else(|| panic!("_dyeSlotNo {n} out of range"))
                });
            let (rc, offered) = bits_of(j.h, item, None);
            assert_eq!(rc, error::OK, "item {item} does not resolve");
            let mut channels = 0u32;
            assert_eq!(
                unsafe { crimson_item_part_prefab_lookup_channel_dye_slot_bits(j.h, item, ptr::null(), &mut channels) },
                error::OK
            );
            assert_eq!(offered & !channels, 0, "item {item}: a mask bit with no channel");
            assert_eq!(used & !channels, 0, "item {item}: used {used:b}, channels {channels:b}");
            used_by_item.insert(item, used & !offered);
        }
        // The numbers 1.10 wrote that the 2.06 masks do not enable.
        let mut outside: Vec<(u32, u32)> = used_by_item.into_iter().collect();
        outside.sort_unstable();
        assert_eq!(
            outside,
            [(103023, 1 << 1), (121013, 0), (131013, 0), (200914, 1 << 3), (1000313, 0), (2111103, 1 << 2)]
        );
    }

    /// Everything the base join answers for a few items, to compare before
    /// and after a merge.
    /// (item, keys, (rc, dye slot bits), resolved item count).
    type Answer = (u32, Vec<u32>, (i32, u32), u32);

    fn base_answers(h: *const CrimsonItemPartPrefabHandle) -> Vec<Answer> {
        let mut count = 0u32;
        assert_eq!(unsafe { crimson_item_part_prefab_resolved_item_count(h, &mut count) }, error::OK);
        [111147u32, 9102, 133172, 1001163]
            .iter()
            .map(|&i| (i, keys_of(h, i), bits_of(h, i, None), count))
            .collect()
    }

    fn source_of(h: *const CrimsonItemPartPrefabHandle, item: u32) -> (i32, u32) {
        let mut s = u32::MAX;
        let rc = unsafe { crimson_item_part_prefab_lookup_source(h, item, &mut s) };
        (rc, s)
    }

    /// Without the DLC the handle answers from the base items, and a merge
    /// that fails (missing PAMT, unparsable table) leaves every answer as it
    /// was. Needs only the base install.
    #[test]
    fn c_abi_item_part_prefab_without_dlc_is_unchanged_live() {
        let Some(j) = live_prefab_join() else {
            eprintln!("skipping: no game install");
            return;
        };
        let before = base_answers(j.h);
        assert_eq!(source_of(j.h, 111147), (error::OK, 0));
        let missing = CString::new(r"Z:\no\such\dlc\0009\0.pamt").unwrap();
        let mut added = u32::MAX;
        let rc = unsafe {
            crimson_item_part_prefab_merge_dlc_from_bytes(j.h, ptr::null(), 0, ptr::null(), 0, missing.as_ptr(), &mut added)
        };
        assert_eq!((rc, added), (error::IO, 0));
        let junk = [0xFFu8; 64];
        let rc = unsafe {
            crimson_item_part_prefab_merge_dlc_from_bytes(j.h, junk.as_ptr(), junk.len(), ptr::null(), 0, ptr::null(), &mut added)
        };
        assert_eq!((rc, added), (error::BODY_PARSE, 0));
        assert_eq!(base_answers(j.h), before);
        assert_eq!(source_of(j.h, 111147), (error::OK, 0));
        assert_eq!(unsafe { &*j.h }.dlc_count, 0, "a failed merge must not count");
    }

    /// The `dlc_01` merge: DLC-only dyeable items resolve through the DLC
    /// prefabs (and base prefabs), the base answers do not move, and
    /// `lookup_source` tells them apart. Skips without the DLC.
    #[test]
    fn c_abi_item_part_prefab_merge_dlc_live() {
        let Some(j) = live_prefab_join() else {
            eprintln!("skipping: no game install");
            return;
        };
        let root = find_pamt().unwrap().parent().unwrap().parent().unwrap().to_path_buf();
        let dlc_pamt = root.join("dlc").join("dlc_01").join("0009").join("0.pamt");
        let (Some(it_d), Some(si_d), true) = (
            gamedata_layout::extract_dlc_bin("dlc_01", &gamedata_layout::body("iteminfo.dlc_01")),
            gamedata_layout::extract_dlc_bin("dlc_01", &gamedata_layout::body("stringinfo.dlc_01")),
            dlc_pamt.is_file(),
        ) else {
            eprintln!("skipping: dlc_01 not installed");
            return;
        };
        let before = base_answers(j.h);
        let dlc_c = CString::new(dlc_pamt.to_str().unwrap()).unwrap();
        let mut added = 0u32;
        let rc = unsafe {
            crimson_item_part_prefab_merge_dlc_from_bytes(
                j.h,
                it_d.as_ptr(),
                it_d.len(),
                si_d.as_ptr(),
                si_d.len(),
                dlc_c.as_ptr(),
                &mut added,
            )
        };
        assert_eq!(rc, error::OK);
        // 82 DLC-only dyeable items + 7 non-dyeable ones that reference rows.
        assert_eq!(added, 89);

        // Base answers unchanged except the resolved-item count.
        let after = base_answers(j.h);
        for (b, a) in before.iter().zip(&after) {
            assert_eq!((b.0, &b.1, b.2), (a.0, &a.1, a.2));
            assert_eq!(a.3, b.3 + added);
        }
        assert_eq!(source_of(j.h, 111147), (error::OK, 0));

        // DLC-only dyeable items: which resolve, and from where.
        let base_keys = j_item_keys(&j);
        let (mut dlc_dyeable, mut resolved) = (0u32, 0u32);
        let mut off = 0;
        while off < it_d.len() {
            let it = crate::item_info::read_item(&it_d, &mut off).unwrap();
            if base_keys.contains(&it.key.0) || it.is_dyeable == 0 {
                continue;
            }
            dlc_dyeable += 1;
            if bits_of(j.h, it.key.0, None).0 == error::OK {
                resolved += 1;
                assert_eq!(source_of(j.h, it.key.0), (error::OK, 1));
            }
        }
        assert_eq!((dlc_dyeable, resolved), (85, 82));
        // A DLC-only item: 1004390.
        assert_eq!(keys_of(j.h, 1004390), [0x38aac90e, 0xb4808dc8]);
        assert_eq!(bits_of(j.h, 1004390, None), (error::OK, 0b11111));

        // Without the DLC's character PAMT only the 11 DLC items that wear
        // base prefabs resolve; 1004390 wears a DLC prefab.
        let j2 = live_prefab_join().unwrap();
        let rc = unsafe {
            crimson_item_part_prefab_merge_dlc_from_bytes(
                j2.h, it_d.as_ptr(), it_d.len(), si_d.as_ptr(), si_d.len(), ptr::null(), &mut added,
            )
        };
        assert_eq!(rc, error::OK);
        assert_eq!(added, 11);
        assert_eq!(bits_of(j2.h, 1004390, None).0, error::NOT_FOUND);
    }

    fn j_item_keys(j: &LivePrefabJoin) -> std::collections::HashSet<u32> {
        let mut s = std::collections::HashSet::new();
        let mut off = 0;
        while off < j.item_b.len() {
            s.insert(crate::item_info::read_item(&j.item_b, &mut off).unwrap().key.0);
        }
        s
    }

    #[test]
    fn c_abi_item_part_prefab_merge_dlc_null_args() {
        let mut h: *mut CrimsonItemPartPrefabHandle = ptr::null_mut();
        assert_eq!(
            unsafe { crimson_item_part_prefab_load_from_bytes(ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, &mut h) },
            error::OK
        );
        let mut added = 0u32;
        let mut src = 0u32;
        unsafe {
            assert_eq!(
                crimson_item_part_prefab_merge_dlc_from_bytes(ptr::null_mut(), ptr::null(), 0, ptr::null(), 0, ptr::null(), &mut added),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_merge_dlc_from_bytes(h, ptr::null(), 1, ptr::null(), 0, ptr::null(), &mut added),
                error::NULL_ARG
            );
            assert_eq!(
                crimson_item_part_prefab_merge_dlc_from_bytes(h, ptr::null(), 0, ptr::null(), 0, ptr::null(), ptr::null_mut()),
                error::NULL_ARG
            );
            // Empty tables merge nothing.
            assert_eq!(
                crimson_item_part_prefab_merge_dlc_from_bytes(h, ptr::null(), 0, ptr::null(), 0, ptr::null(), &mut added),
                error::OK
            );
            assert_eq!(added, 0);
            assert_eq!(crimson_item_part_prefab_lookup_source(ptr::null(), 1, &mut src), error::NULL_ARG);
            assert_eq!(crimson_item_part_prefab_lookup_source(h, 1, &mut src), error::NOT_FOUND);
            crimson_item_part_prefab_free(h);
        }
    }
}

#[cfg(test)]
mod synthetic_tests {
    //! The join over hand-built tables and a small character archive: no
    //! install needed.

    use super::super::part_prefab_dye_slot_info::synthetic_tests::{bad_path, c_path, text};
    use super::super::part_prefab_dye_slot_info::{
        crimson_part_prefab_dye_slot_info_free, crimson_part_prefab_dye_slot_info_load_from_bytes,
    };
    use super::*;
    use crate::binary::pamt::{Compression, CryptoType};
    use crate::binary::paz::PackGroupBuilder;
    use crate::crypto::checksum::calculate_checksum;
    use crate::part_prefab_dye_slot_info::test_rows::{rest, slot};
    use crate::test_synthetic::{lp, row, table_206};
    use std::ffi::CString;
    use std::ptr;

    // The meshes with a dye row, in the lower case the row key is taken over.
    const TOP: &str = "character/test/top.pac";
    const LEGS: &str = "character/test/legs.pac";
    const DRESS: &str = "character/test/dress.pac";

    fn key(pac: &str) -> u32 {
        calculate_checksum(pac.as_bytes())
    }

    /// The dye rows. `top` and `dress` name dye slot 0 differently, `top`
    /// leaves number 1 unnamed where `legs` names it, and `dress` has number 2
    /// on a channel its mask does not enable. The fourth row repeats `top`'s
    /// sub-mesh name, the last one its key.
    fn dye_rows() -> (Vec<u8>, Vec<u8>) {
        let top = slot([0, 1, 0xFF], ["cloth", "", ""], &[0, 1], &[], TOP);
        let legs = slot([1, 4, 4], ["leather", "metal", "metal"], &[4], &[], LEGS);
        let dress = slot([0, 2, 0xFF], ["silk", "", ""], &[0], &[], DRESS);
        let other = "character/test/other.pac";
        table_206(
            &[
                row(key(TOP).into(), "", rest("Mesh_Top", &[top])),
                row(key(LEGS).into(), "", rest("mesh_legs", &[legs])),
                row(key(DRESS).into(), "", rest("mesh_dress", &[dress])),
                row(key(other).into(), "", rest("Mesh_Top", &[slot([7; 3], [""; 3], &[7], &[], other)])),
                row(key(TOP).into(), "", rest("mesh_late", &[slot([8; 3], [""; 3], &[8], &[], TOP)])),
            ],
            2,
            4,
        )
    }

    // stringinfo hashes.
    const HERO_TOP: u32 = 0x1001;
    const HERO_DRESS: u32 = 0x1002;
    const NO_PREFAB: u32 = 0x1003;
    const MESH_TOP: u32 = 0x1004;
    const MALE: u32 = 0x2001;
    const FEMALE: u32 = 0x2002;
    const BOSS: u32 = 0x2003;
    const DLC_TOP: u32 = 0x3001;
    const UNLISTED: u32 = 0x9999;

    /// `[hash][row index][flag 0][len][bytes]` per string.
    fn strings(entries: &[(u32, &str)]) -> Vec<u8> {
        let mut b = Vec::new();
        for (i, (hash, s)) in entries.iter().enumerate() {
            b.extend(hash.to_le_bytes());
            b.extend((i as u32).to_le_bytes());
            b.push(0);
            b.extend(lp(s));
        }
        b
    }

    fn base_strings() -> Vec<u8> {
        strings(&[
            (HERO_TOP, "cd_hero_top"),
            (HERO_DRESS, "cd_hero_dress"),
            (NO_PREFAB, "cd_no_such_prefab"),
            (MESH_TOP, "Mesh_Top"),
            (MALE, "player_1"),
            (FEMALE, "human_female"),
            (BOSS, "bosshuman_male"),
        ])
    }

    /// One body variant: its prefab names and tribe / genders, as hashes.
    type Variant<'a> = (&'a [u32], &'a [u32]);

    fn hashes(v: &[u32]) -> Vec<u8> {
        let mut b = (v.len() as u32).to_le_bytes().to_vec();
        b.extend(v.iter().flat_map(|h| h.to_le_bytes()));
        b
    }

    /// An iteminfo row, zero or empty but for its key and its prefab list.
    fn item(key: u32, variants: &[Variant]) -> Vec<u8> {
        let mut b = key.to_le_bytes().to_vec();
        b.extend([0; 4]); // row index
        // `is_blocked` through `unk_post_apply_drop_stat_type`: 39 u8, u16, u64.
        b.extend([0; 39 + 2 + 8]);
        // `look_detail_mission_info` through `equipable_hash`: 17 u32, 2 u16.
        b.extend([0; 17 * 4 + 2 * 2]);
        b.push(18); // `default_sub_item`: none
        b.extend([0; 8 * 4]); // `discard_offset_y` through `unk_post_max_charged_b`
        b.extend([0; 3]); // the three display texts, absent
        b.extend([0; 6 * 4]); // four empty strings, two texture hashes
        b.extend([0; 3]); // equip slots, tags, use info
        b.extend([0; 4]); // icons
        b.extend([0; 13]); // passive skills through reserve slots
        b.extend([0; 2]); // drop default, enchants
        b.extend([0; 4]); // prices
        b.extend([0; 7]); // docking child through inspect action
        b.push(1); // `unk_pre_cooltime_flag`
        b.extend([0; 3 * 8]); // cooltime and its two neighbours
        b.extend([0; 2]); // sharpness, hackable groups
        b.extend([0; 4]); // item groups
        b.extend([0; 4]); // patterns, bundles, money, respawn block
        b.extend([0; 8]); // respawn time
        b.push(0); // repair data
        b.extend((variants.len() as u32).to_le_bytes());
        for (prefabs, tribes) in variants {
            b.extend([1f32; 3].iter().flat_map(|f| f.to_le_bytes()));
            b.extend(hashes(prefabs));
            b.extend([0; 8]); // animations, equip slots
            b.extend(hashes(tribes));
            b.extend([0; 4 + 3]);
        }
        b.extend([0xFF; 24]); // inventory slots
        b
    }

    const ARMOR: u32 = 100;
    const UNRESOLVED: u32 = 200;
    const NAMED: u32 = 300;

    fn base_items() -> Vec<u8> {
        [
            item(ARMOR, &[(&[HERO_TOP, UNLISTED], &[MALE, BOSS]), (&[HERO_DRESS], &[FEMALE])]),
            item(UNRESOLVED, &[(&[NO_PREFAB, UNLISTED], &[MALE])]),
            item(NAMED, &[(&[MESH_TOP, MESH_TOP], &[MALE])]),
        ]
        .concat()
    }

    /// A character archive in a temp folder: `0.pamt` plus its chunk.
    struct Archive {
        dir: tempfile::TempDir,
    }

    impl Archive {
        /// `(file name, the strings it holds)` per file.
        fn new(files: &[(&str, &[&str])]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut b =
                PackGroupBuilder::new(dir.path(), Compression::Lz4, CryptoType::ChaCha20, [2, 14, 97], 1 << 20);
            for (name, refs) in files {
                let mut data = b"scene\x01".to_vec();
                data.extend(refs.iter().flat_map(|s| lp(s)));
                b.add_file("character/bin__/prefab", name, &data).unwrap();
            }
            b.finish().unwrap();
            Archive { dir }
        }

        fn base() -> Self {
            Archive::new(&[
                // The name and the paths differ in case and separator from the
                // table's; the last mesh has no dye row.
                ("CD_Hero_Top.prefab", &["Upperbody", "Character\\Test\\TOP.pac", LEGS, "character/test/none.pac"]),
                ("cd_hero_dress.prefab", &[DRESS, LEGS, DRESS]),
                ("cd_no_such_prefab.xml", &[TOP]),
            ])
        }

        fn pamt(&self) -> CString {
            c_path(&self.dir.path().join("0.pamt"))
        }

        /// Leave the PAMT listing files whose bytes are gone.
        fn drop_chunk(&self) {
            std::fs::remove_file(self.dir.path().join("0.paz")).unwrap();
        }
    }

    type Handle = *mut CrimsonItemPartPrefabHandle;

    fn load_names(items: &[u8], strings: &[u8]) -> (i32, Handle) {
        let (b, hd) = dye_rows();
        let mut h = ptr::dangling_mut();
        let rc = unsafe {
            crimson_item_part_prefab_load_from_bytes(
                items.as_ptr(), items.len(), strings.as_ptr(), strings.len(), b.as_ptr(), b.len(), hd.as_ptr(),
                hd.len(), &mut h,
            )
        };
        (rc, h)
    }

    fn load_prefabs(items: &[u8], strings: &[u8], pamt: &CStr) -> (i32, Handle) {
        let (b, hd) = dye_rows();
        let mut h = ptr::dangling_mut();
        let rc = unsafe {
            crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                items.as_ptr(), items.len(), strings.as_ptr(), strings.len(), b.as_ptr(), b.len(), hd.as_ptr(),
                hd.len(), pamt.as_ptr(), &mut h,
            )
        };
        (rc, h)
    }

    fn base_handle() -> Handle {
        let (rc, h) = load_prefabs(&base_items(), &base_strings(), &Archive::base().pamt_kept());
        assert_eq!(rc, error::OK);
        h
    }

    impl Archive {
        /// The PAMT path of an archive the test never reads after loading; the
        /// folder outlives the call.
        fn pamt_kept(self) -> CString {
            let p = self.pamt();
            KEPT.with(|k| k.borrow_mut().push(self));
            p
        }
    }

    thread_local! {
        static KEPT: std::cell::RefCell<Vec<Archive>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn num(get: impl Fn(*mut u32) -> i32) -> (i32, u32) {
        let mut v = u32::MAX;
        let rc = get(&mut v);
        (rc, v)
    }

    fn keys(h: Handle, item: u32) -> Vec<u32> {
        let (rc, n) = num(|o| unsafe { crimson_item_part_prefab_lookup_count(h, item, o) });
        assert!(rc == error::OK && n > 0 || rc == error::NOT_FOUND && n == 0);
        (0..n)
            .map(|i| {
                let (rc, k) = num(|o| unsafe { crimson_item_part_prefab_lookup_key_at(h, item, i, o) });
                assert_eq!(rc, error::OK);
                k
            })
            .collect()
    }

    fn source(h: Handle, item: u32) -> (i32, u32) {
        num(|o| unsafe { crimson_item_part_prefab_lookup_source(h, item, o) })
    }

    fn resolved(h: Handle) -> u32 {
        let (rc, n) = num(|o| unsafe { crimson_item_part_prefab_resolved_item_count(h, o) });
        assert_eq!(rc, error::OK);
        n
    }

    fn arg(tribe: Option<&str>) -> Option<CString> {
        tribe.map(|t| CString::new(t).unwrap())
    }

    fn bits(h: Handle, item: u32, tribe: Option<&str>) -> (i32, u32) {
        let t = arg(tribe);
        let t = t.as_ref().map_or(ptr::null(), |t| t.as_ptr());
        num(|o| unsafe { crimson_item_part_prefab_lookup_dye_slot_bits(h, item, t, o) })
    }

    fn channel_bits(h: Handle, item: u32, tribe: Option<&str>) -> (i32, u32) {
        let t = arg(tribe);
        let t = t.as_ref().map_or(ptr::null(), |t| t.as_ptr());
        num(|o| unsafe { crimson_item_part_prefab_lookup_channel_dye_slot_bits(h, item, t, o) })
    }

    fn material(h: Handle, item: u32, tribe: Option<&str>, no: u8) -> Result<String, i32> {
        let t = arg(tribe);
        let t = t.as_ref().map_or(ptr::null(), |t| t.as_ptr());
        text(|b, n, r| unsafe { crimson_item_part_prefab_lookup_dye_slot_material(h, item, t, no, b, n, r) })
    }

    #[test]
    fn the_prefab_join_follows_an_item_to_its_mesh_rows() {
        let h = base_handle();
        // Male: top, legs. Female: dress, legs. In that order, once each.
        assert_eq!(keys(h, ARMOR), [key(TOP), key(LEGS), key(DRESS)]);
        // An `.xml` of the right name is not a prefab, and `mesh_top` is a
        // sub-mesh name.
        assert!(keys(h, UNRESOLVED).is_empty());
        assert!(keys(h, NAMED).is_empty());
        assert_eq!(resolved(h), 1);
        unsafe {
            assert_eq!(num(|o| crimson_item_part_prefab_lookup_key_at(h, ARMOR, 3, o)), (error::OUT_OF_RANGE, 0));
            assert_eq!(num(|o| crimson_item_part_prefab_lookup_key_at(h, NAMED, 0, o)), (error::NOT_FOUND, 0));
            let name =
                |i, n| text(|b, l, r| crimson_item_part_prefab_lookup_prefab_name_at(h, i, n, b, l, r));
            assert_eq!([name(ARMOR, 0), name(ARMOR, 2)], [Ok("Mesh_Top".into()), Ok("mesh_dress".into())]);
            assert_eq!(name(ARMOR, 3), Err(error::OUT_OF_RANGE));
            assert_eq!(name(NAMED, 0), Err(error::NOT_FOUND));
            crimson_item_part_prefab_free(h);
        }
    }

    #[test]
    fn dye_lookups_union_the_variants_the_tribe_selects() {
        let h = base_handle();
        let (male, female) = (Some("player_1"), Some("human_female"));
        // top enables 0 and 1, legs 4, dress 0.
        assert_eq!(bits(h, ARMOR, None), (error::OK, 0b1_0011));
        assert_eq!(bits(h, ARMOR, male), (error::OK, 0b1_0011));
        assert_eq!(bits(h, ARMOR, Some("bosshuman_male")), (error::OK, 0b1_0011), "a variant worn by two");
        assert_eq!(bits(h, ARMOR, female), (error::OK, 0b1_0001));
        assert_eq!(bits(h, ARMOR, Some("player")), (error::NOT_FOUND, 0));
        assert_eq!(bits(h, UNRESOLVED, None), (error::NOT_FOUND, 0));
        // Channels: top 0 1, legs 1 4, dress 0 2.
        assert_eq!(channel_bits(h, ARMOR, None), (error::OK, 0b1_0111));
        assert_eq!(channel_bits(h, ARMOR, male), (error::OK, 0b1_0011));
        assert_eq!(channel_bits(h, ARMOR, Some("player")), (error::NOT_FOUND, 0));

        assert_eq!(material(h, ARMOR, None, 0).as_deref(), Ok("cloth"));
        assert_eq!(material(h, ARMOR, female, 0).as_deref(), Ok("silk"));
        assert_eq!(material(h, ARMOR, None, 1).as_deref(), Ok("leather"), "unnamed on top, named on legs");
        assert_eq!(material(h, ARMOR, None, 2).as_deref(), Ok(""));
        assert_eq!(material(h, ARMOR, male, 2), Err(error::OUT_OF_RANGE));
        assert_eq!(material(h, ARMOR, Some("player"), 0), Err(error::NOT_FOUND));

        let bad = bad_path();
        unsafe {
            assert_eq!(
                num(|o| crimson_item_part_prefab_lookup_dye_slot_bits(h, ARMOR, bad.as_ptr(), o)),
                (error::INVALID_PATH, 0)
            );
            assert_eq!(
                num(|o| crimson_item_part_prefab_lookup_channel_dye_slot_bits(h, ARMOR, bad.as_ptr(), o)),
                (error::INVALID_PATH, 0)
            );
            assert_eq!(
                text(|b, n, r| crimson_item_part_prefab_lookup_dye_slot_material(h, ARMOR, bad.as_ptr(), 0, b, n, r)),
                Err(error::INVALID_PATH)
            );
            crimson_item_part_prefab_free(h);
        }
    }

    /// The name join matches a row's first sub-mesh name; the first of two
    /// rows sharing one wins.
    #[test]
    fn the_name_join_matches_sub_mesh_names() {
        let (rc, h) = load_names(&base_items(), &base_strings());
        assert_eq!(rc, error::OK);
        assert_eq!(keys(h, NAMED), [key(TOP)]);
        assert!(keys(h, ARMOR).is_empty());
        assert_eq!(resolved(h), 1);

        // Such a handle has no archive to extend, so a merge ignores the path.
        let dlc = item(400, &[(&[MESH_TOP], &[MALE])]);
        let nowhere = CString::new("no/such/0.pamt").unwrap();
        let merged = num(|o| unsafe {
            crimson_item_part_prefab_merge_dlc_from_bytes(
                h, dlc.as_ptr(), dlc.len(), ptr::null(), 0, nowhere.as_ptr(), o,
            )
        });
        assert_eq!(merged, (error::OK, 1));
        assert_eq!((keys(h, 400), source(h, 400)), (vec![key(TOP)], (error::OK, 1)));
        unsafe { crimson_item_part_prefab_free(h) };
    }

    #[test]
    fn loads_that_cannot_finish_say_why() {
        let (items, strs) = (base_items(), base_strings());
        let base = Archive::base();
        let null = ptr::null_mut();
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(load_names(&items[..items.len() - 1], &strs), (error::BODY_PARSE, null));
        assert_eq!(load_names(&items, &strs[..strs.len() - 1]), (error::BODY_PARSE, null));
        assert_eq!(load_prefabs(&items[..items.len() - 1], &strs, &base.pamt()), (error::BODY_PARSE, null));

        assert_eq!(load_prefabs(&items, &strs, &bad_path()), (error::INVALID_PATH, null));
        assert_eq!(load_prefabs(&items, &strs, &c_path(&dir.path().join("none"))), (error::IO, null));
        let junk = dir.path().join("0.pamt");
        std::fs::write(&junk, [7u8; 64]).unwrap();
        assert_eq!(load_prefabs(&items, &strs, &c_path(&junk)), (error::BODY_PARSE, null));
        let no_prefabs = Archive::new(&[("a.xml", &[TOP])]);
        assert_eq!(load_prefabs(&items, &strs, &no_prefabs.pamt()), (error::NOT_FOUND, null));

        // A prefab the archive lists but cannot give fails the load; it does
        // not read as an item without rows.
        base.drop_chunk();
        let (rc, h) = load_prefabs(&items, &strs, &base.pamt());
        assert_eq!(rc, error::BODY_PARSE);
        assert!(h.is_null());
    }

    /// A dye slot table that lists rows of which none reads, or that its header
    /// does not match, fails all four loaders: with no rows to join, every
    /// item would read as having no dye slots.
    #[test]
    fn a_dye_slot_table_that_does_not_read_fails_the_load() {
        let (good_body, good_header) = dye_rows();
        // The byte after a row's head is always 0; here it is not.
        let mut moved = rest("Mesh_Top", &[slot([0; 3], [""; 3], &[0], &[], TOP)]);
        moved[0] = 1;
        let drifted = table_206(&[row(key(TOP).into(), "", moved)], 2, 4);
        let cases = [
            ("no row reads", drifted),
            ("truncated header", (good_body.clone(), good_header[..good_header.len() - 1].to_vec())),
            ("body without a header", (good_body, Vec::new())),
            ("header without a body", (Vec::new(), good_header)),
        ];
        let (items, strs) = (base_items(), base_strings());
        let archive = Archive::base();
        let pamt = archive.pamt();
        let dir = tempfile::tempdir().unwrap();
        for (what, (body, header)) in &cases {
            let paths = [&items, &strs, body, header].map(|t| {
                let p = dir.path().join(format!("t{}", t.as_ptr() as usize));
                std::fs::write(&p, t).unwrap();
                c_path(&p)
            });
            let p = paths.each_ref().map(|p| p.as_ptr());
            let (i, il, s, sl) = (items.as_ptr(), items.len(), strs.as_ptr(), strs.len());
            let (b, bl, hd, hl) = (body.as_ptr(), body.len(), header.as_ptr(), header.len());
            let mut h = [ptr::dangling_mut(); 4];
            let codes = unsafe {
                [
                    crimson_item_part_prefab_load_from_bytes(i, il, s, sl, b, bl, hd, hl, &mut h[0]),
                    crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                        i, il, s, sl, b, bl, hd, hl, pamt.as_ptr(), &mut h[1],
                    ),
                    crimson_item_part_prefab_load_from_file(p[0], p[1], p[2], p[3], &mut h[2]),
                    crimson_item_part_prefab_load_from_file_with_prefab_pamt(
                        p[0], p[1], p[2], p[3], pamt.as_ptr(), &mut h[3],
                    ),
                ]
            };
            assert_eq!(codes, [error::BODY_PARSE; 4], "{what}");
            assert_eq!(h, [ptr::null_mut(); 4], "{what}");
        }
    }

    #[test]
    fn empty_item_tables_resolve_nothing() {
        let (rc, h) = load_prefabs(&[], &[], &Archive::base().pamt_kept());
        assert_eq!((rc, resolved(h)), (error::OK, 0));
        assert!(keys(h, ARMOR).is_empty());
        unsafe { crimson_item_part_prefab_free(h) };
    }

    #[test]
    fn a_dlc_merge_adds_items_and_prefers_the_dlc_prefabs() {
        let h = base_handle();
        // The DLC has its own `cd_hero_top`, without the top mesh.
        let dlc = Archive::new(&[("cd_dlc_top.prefab", &[TOP]), ("cd_hero_top.prefab", &[LEGS])]);
        let dlc_strings = strings(&[(DLC_TOP, "cd_dlc_top"), (HERO_DRESS, "cd_dlc_top")]);
        let merge = |items: &[u8], strs: &[u8], pamt: Option<&CStr>| {
            num(|o| unsafe {
                crimson_item_part_prefab_merge_dlc_from_bytes(
                    h, items.as_ptr(), items.len(), strs.as_ptr(), strs.len(),
                    pamt.map_or(ptr::null(), CStr::as_ptr), o,
                )
            })
        };
        let items = [
            item(ARMOR, &[(&[DLC_TOP], &[MALE])]),
            item(400, &[(&[DLC_TOP], &[MALE])]),
            item(500, &[(&[HERO_DRESS], &[FEMALE])]),
            item(600, &[(&[HERO_TOP], &[MALE])]),
            item(700, &[(&[NO_PREFAB], &[MALE])]),
        ]
        .concat();
        assert_eq!(merge(&items, &dlc_strings, Some(&dlc.pamt())), (error::OK, 3));
        assert_eq!(resolved(h), 4);
        // The base item keeps its base join.
        assert_eq!((keys(h, ARMOR), source(h, ARMOR)), (vec![key(TOP), key(LEGS), key(DRESS)], (error::OK, 0)));
        assert_eq!((keys(h, 400), source(h, 400)), (vec![key(TOP)], (error::OK, 1)));
        // A base prefab, through the string the base table gave the hash.
        assert_eq!(keys(h, 500), [key(DRESS), key(LEGS)]);
        assert_eq!(keys(h, 600), [key(LEGS)]);
        assert_eq!(source(h, 700), (error::NOT_FOUND, 0));

        // A second DLC still reaches the first one's strings and prefabs.
        assert_eq!(merge(&item(800, &[(&[DLC_TOP], &[MALE])]), &[], None), (error::OK, 1));
        assert_eq!((keys(h, 800), source(h, 800)), (vec![key(TOP)], (error::OK, 2)));
        // For a prefab both archives have, the DLC's still comes first.
        assert_eq!(merge(&item(900, &[(&[HERO_TOP], &[MALE])]), &[], None), (error::OK, 1));
        assert_eq!(keys(h, 900), [key(LEGS)]);
        unsafe { crimson_item_part_prefab_free(h) };
    }

    #[test]
    fn a_failed_dlc_merge_changes_nothing() {
        let h = base_handle();
        let new_item = item(400, &[(&[HERO_TOP], &[MALE])]);
        let merge = |items: &[u8], strs: &[u8], pamt: Option<&CStr>| {
            num(|o| unsafe {
                crimson_item_part_prefab_merge_dlc_from_bytes(
                    h, items.as_ptr(), items.len(), strs.as_ptr(), strs.len(),
                    pamt.map_or(ptr::null(), CStr::as_ptr), o,
                )
            })
        };
        let missing = CString::new("no/such/0.pamt").unwrap();
        assert_eq!(merge(&new_item, &[], Some(&missing)), (error::IO, 0));
        let half = [&new_item[..], &new_item[..50]].concat();
        assert_eq!(merge(&half, &[], None), (error::BODY_PARSE, 0));
        assert_eq!(merge(&new_item, &[1, 2, 3], None), (error::BODY_PARSE, 0));
        // The DLC lists `cd_hero_top` but cannot give it: the base prefab of
        // that name must not stand in.
        let broken = Archive::new(&[("cd_hero_top.prefab", &[LEGS])]);
        broken.drop_chunk();
        let (rc, added) = merge(&new_item, &[], Some(&broken.pamt()));
        assert_eq!(rc, error::BODY_PARSE);
        assert_eq!(added, 0);

        assert_eq!(resolved(h), 1);
        assert_eq!(source(h, 400), (error::NOT_FOUND, 0));
        // The next merge that works is DLC 1.
        assert_eq!(merge(&new_item, &[], None), (error::OK, 1));
        assert_eq!((keys(h, 400), source(h, 400)), (vec![key(TOP), key(LEGS)], (error::OK, 1)));
        unsafe { crimson_item_part_prefab_free(h) };
    }

    #[test]
    fn dye_slot_count_is_the_number_of_offered_dye_slots() {
        let h = base_handle();
        let slot_info = |(b, hd): (Vec<u8>, Vec<u8>)| {
            let mut s = ptr::null_mut();
            let rc = unsafe {
                crimson_part_prefab_dye_slot_info_load_from_bytes(b.as_ptr(), b.len(), hd.as_ptr(), hd.len(), &mut s)
            };
            assert_eq!(rc, error::OK);
            s
        };
        let (full, empty) = (slot_info(dye_rows()), slot_info((Vec::new(), Vec::new())));
        let count = |s, item| {
            let (mut n, mut src) = (u32::MAX, u32::MAX);
            let rc = unsafe { crimson_item_part_prefab_resolve_dye_slot_count(h, s, item, &mut n, &mut src) };
            (rc, n, src)
        };
        // Dye slots 0, 1 and 4, over three meshes of one sub-mesh each.
        assert_eq!(count(full, ARMOR), (error::OK, 3, resolve_dye_slot_count_source::DIRECT));
        assert_eq!(
            count(full, UNRESOLVED),
            (error::OK, 0, resolve_dye_slot_count_source::NOT_RESOLVED_NO_PARTPREFAB)
        );
        assert_eq!(count(empty, ARMOR), (error::OK, 0, resolve_dye_slot_count_source::NOT_RESOLVED_NO_SLOT_INFO));
        let (mut n, mut src) = (0, 0);
        for null_at in 0..4 {
            let p = |i, live: *mut u32| if i == null_at { ptr::null_mut() } else { live };
            let ipp = if null_at == 0 { ptr::null() } else { h.cast_const() };
            let slots = if null_at == 1 { ptr::null() } else { full.cast_const() };
            let rc = unsafe {
                crimson_item_part_prefab_resolve_dye_slot_count(ipp, slots, ARMOR, p(2, &mut n), p(3, &mut src))
            };
            assert_eq!(rc, error::NULL_ARG, "argument {null_at}");
        }
        unsafe {
            crimson_part_prefab_dye_slot_info_free(full);
            crimson_part_prefab_dye_slot_info_free(empty);
            crimson_item_part_prefab_free(h);
        }
    }

    #[test]
    fn load_from_file_reads_the_four_tables_and_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let (body, header) = dye_rows();
        let tables = [base_items(), base_strings(), body, header];
        let paths: Vec<CString> = tables
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let p = dir.path().join(format!("table{i}"));
                std::fs::write(&p, t).unwrap();
                c_path(&p)
            })
            .collect();
        let archive = Archive::base();
        // Table `swap.0` replaced by another path.
        let load = |swap: Option<(usize, &CString)>, pamt: Option<&CStr>| {
            let p: Vec<*const c_char> = (0..4)
                .map(|i| match swap {
                    Some((at, other)) if at == i => other.as_ptr(),
                    _ => paths[i].as_ptr(),
                })
                .collect();
            let mut h: Handle = ptr::dangling_mut();
            let rc = unsafe {
                match pamt {
                    None => crimson_item_part_prefab_load_from_file(p[0], p[1], p[2], p[3], &mut h),
                    Some(a) => crimson_item_part_prefab_load_from_file_with_prefab_pamt(
                        p[0], p[1], p[2], p[3], a.as_ptr(), &mut h,
                    ),
                }
            };
            (rc, h)
        };
        let pamt = archive.pamt();
        let (rc, by_name) = load(None, None);
        assert_eq!((rc, keys(by_name, NAMED)), (error::OK, vec![key(TOP)]));
        let (rc, by_prefab) = load(None, Some(&pamt));
        assert_eq!((rc, keys(by_prefab, ARMOR)), (error::OK, vec![key(TOP), key(LEGS), key(DRESS)]));
        unsafe {
            crimson_item_part_prefab_free(by_name);
            crimson_item_part_prefab_free(by_prefab);
        }

        let null = ptr::null_mut();
        let (bad, missing) = (bad_path(), c_path(&dir.path().join("none")));
        let junk = dir.path().join("junk");
        std::fs::write(&junk, [0xFFu8; 64]).unwrap();
        let junk = c_path(&junk);
        for pamt in [None, Some(pamt.as_c_str())] {
            assert_eq!(load(Some((3, &bad)), pamt), (error::INVALID_PATH, null));
            assert_eq!(load(Some((1, &missing)), pamt), (error::IO, null));
            assert_eq!(load(Some((0, &junk)), pamt), (error::BODY_PARSE, null));
        }
        assert_eq!(load(None, Some(&missing)), (error::IO, null));
    }

    #[test]
    fn every_entry_point_refuses_null_pointers() {
        let live = base_handle();
        let (mut w, mut need) = (0u32, 0usize);
        let mut out: Handle = ptr::null_mut();
        let nb = ptr::null_mut::<u8>();
        let x = CString::new("x").unwrap();
        let x = x.as_ptr();
        unsafe {
            for (h, w) in [(ptr::null(), &raw mut w), (live.cast_const(), ptr::null_mut())] {
                let codes = [
                    crimson_item_part_prefab_resolved_item_count(h, w),
                    crimson_item_part_prefab_lookup_count(h, ARMOR, w),
                    crimson_item_part_prefab_lookup_key_at(h, ARMOR, 0, w),
                    crimson_item_part_prefab_lookup_source(h, ARMOR, w),
                    crimson_item_part_prefab_lookup_dye_slot_bits(h, ARMOR, ptr::null(), w),
                    crimson_item_part_prefab_lookup_channel_dye_slot_bits(h, ARMOR, ptr::null(), w),
                ];
                assert_eq!(codes, [error::NULL_ARG; 6]);
            }
            // No handle, no `required`, a length without a buffer.
            for (h, len, r) in
                [(ptr::null(), 0, &raw mut need), (live.cast_const(), 0, ptr::null_mut()), (live, 8, &raw mut need)]
            {
                assert_eq!(crimson_item_part_prefab_lookup_prefab_name_at(h, ARMOR, 0, nb, len, r), error::NULL_ARG);
                assert_eq!(
                    crimson_item_part_prefab_lookup_dye_slot_material(h, ARMOR, ptr::null(), 0, nb, len, r),
                    error::NULL_ARG
                );
            }
            // Each of the four table paths, then the handle.
            for null_at in 0..5 {
                let p = [0, 1, 2, 3].map(|i| if i == null_at { ptr::null() } else { x });
                let o = if null_at == 4 { ptr::null_mut() } else { &raw mut out };
                assert_eq!(crimson_item_part_prefab_load_from_file(p[0], p[1], p[2], p[3], o), error::NULL_ARG);
                assert_eq!(
                    crimson_item_part_prefab_load_from_file_with_prefab_pamt(p[0], p[1], p[2], p[3], x, o),
                    error::NULL_ARG
                );
            }
            // Each of the four tables: a length without a pointer.
            for null_at in 0..4 {
                let n = [0, 1, 2, 3].map(|i| usize::from(i == null_at));
                let p = ptr::null::<u8>();
                assert_eq!(
                    crimson_item_part_prefab_load_from_bytes_with_prefab_pamt(
                        p, n[0], p, n[1], p, n[2], p, n[3], x, &mut out,
                    ),
                    error::NULL_ARG
                );
            }
            crimson_item_part_prefab_free(live);
            crimson_item_part_prefab_free(ptr::null_mut());
        }
    }
}
