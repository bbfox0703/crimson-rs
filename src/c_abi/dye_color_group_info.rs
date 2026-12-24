//! `dyecolorgroupinfo.pabgb` bridge — C ABI surface.
//!
//! Resolves `DyeColorGroupInfoKey (u32)` — the gamedata key stored as
//! `ItemDyeSaveData._dyeColorGroupInfoKey` in the save's
//! `_itemDyeDataList`. Returns the row's internal name (e.g.
//! `"Her_Color_Group_I"`, `"Dem_Color_Group_III"`); the localized name the
//! dye UI shows comes from
//! [`crimson_dye_color_group_info_lookup_display_name`].
//!
//! Both `dyecolorgroupinfo.pabgb` and `dyecolorgroupinfo.pabgh` must
//! be loaded together — the PABGH provides the explicit (key, offset)
//! index that locates each row.
//!
//! See [`crate::dye_color_group_info`] for the row schema.

use std::collections::HashMap;
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{error, write_str_to_buf};
use super::paloc::CrimsonPalocHandle;
use crate::dye_color_group_info::{PaletteCondition, parse_dye_color_group_info_lossy};

/// Opaque handle exposing `(DyeColorGroupInfoKey, internal_name)`
/// lookups + the 109-position **logical-RGBA palette** for each
/// row, against the loaded `dyecolorgroupinfo.pabgb` + `.pabgh`.
///
/// See [`crate::dye_color_group_info`] for the BGRA-to-RGBA swap
/// rationale + the palette layout (positions 0-8 grayscale + 9-108
/// ten chromatic rows × ten columns).
pub struct CrimsonDyeColorGroupInfoHandle {
    by_key: HashMap<u32, String>,
    entries: Vec<(u32, String)>,
    /// Logical-RGBA palette per key (post-swap from on-disk BGRA).
    /// The bridge doesn't pin the record count, so a palette of a
    /// different size still resolves.
    palettes: HashMap<u32, Vec<[u8; 4]>>,
    /// Each palette position's unlock condition, parallel to `palettes`.
    conditions: HashMap<u32, Vec<PaletteCondition>>,
    /// PALOC key (decimal) of each row's display name.
    display_name_keys: HashMap<u32, String>,
}

impl CrimsonDyeColorGroupInfoHandle {
    fn from_bytes(pabgb: &[u8], pabgh: &[u8]) -> Self {
        let raw = parse_dye_color_group_info_lossy(pabgb, pabgh);
        let mut by_key: HashMap<u32, String> = HashMap::with_capacity(raw.len());
        let mut entries: Vec<(u32, String)> = Vec::with_capacity(raw.len());
        let mut palettes: HashMap<u32, Vec<[u8; 4]>> = HashMap::with_capacity(raw.len());
        let mut conditions = HashMap::with_capacity(raw.len());
        let mut display_name_keys = HashMap::with_capacity(raw.len());
        for e in raw {
            if let std::collections::hash_map::Entry::Vacant(v) = by_key.entry(e.key) {
                v.insert(e.name.clone());
                entries.push((e.key, e.name));
                palettes.insert(e.key, e.palette);
                conditions.insert(e.key, e.conditions);
                if let Some(k) = e.display_name_paloc_key {
                    display_name_keys.insert(e.key, k);
                }
            }
        }
        CrimsonDyeColorGroupInfoHandle { by_key, entries, palettes, conditions, display_name_keys }
    }
}

// ── Load / free ────────────────────────────────────────────────────────────

/// Parse `dyecolorgroupinfo.pabgb` + `.pabgh` from disk.
///
/// # Safety
/// `pabgb_path` and `pabgh_path` must be NUL-terminated UTF-8 strings.
/// `out_handle` must be non-null and writable for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_load_from_file(
    pabgb_path: *const c_char,
    pabgh_path: *const c_char,
    out_handle: *mut *mut CrimsonDyeColorGroupInfoHandle,
) -> i32 {
    if pabgb_path.is_null() || pabgh_path.is_null() || out_handle.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let pabgb_str = match unsafe { std::ffi::CStr::from_ptr(pabgb_path) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };
        let pabgh_str = match unsafe { std::ffi::CStr::from_ptr(pabgh_path) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };
        let pabgb: Vec<u8> = match std::fs::read(pabgb_str) {
            Ok(b) => b,
            Err(_) => return error::IO,
        };
        let pabgh: Vec<u8> = match std::fs::read(pabgh_str) {
            Ok(b) => b,
            Err(_) => return error::IO,
        };
        let handle = CrimsonDyeColorGroupInfoHandle::from_bytes(&pabgb, &pabgh);
        if let Err(code) = crate::c_abi::check_rows(&pabgb, Some(&pabgh[..]), handle.entries.len()) {
            return code;
        }
        unsafe { *out_handle = Box::into_raw(Box::new(handle)) };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Parse bytes already in memory.
///
/// # Safety
/// `pabgb` / `pabgh` may be null iff the corresponding `_len` is 0.
/// `out_handle` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_load_from_bytes(
    pabgb: *const u8,
    pabgb_len: usize,
    pabgh: *const u8,
    pabgh_len: usize,
    out_handle: *mut *mut CrimsonDyeColorGroupInfoHandle,
) -> i32 {
    if out_handle.is_null() {
        return error::NULL_ARG;
    }
    if (pabgb.is_null() && pabgb_len != 0) || (pabgh.is_null() && pabgh_len != 0) {
        return error::NULL_ARG;
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let pabgb_slice: &[u8] = if pabgb_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(pabgb, pabgb_len) }
        };
        let pabgh_slice: &[u8] = if pabgh_len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(pabgh, pabgh_len) }
        };
        let handle = CrimsonDyeColorGroupInfoHandle::from_bytes(pabgb_slice, pabgh_slice);
        if let Err(code) = crate::c_abi::check_rows(pabgb_slice, Some(pabgh_slice), handle.entries.len()) {
            return code;
        }
        unsafe { *out_handle = Box::into_raw(Box::new(handle)) };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Free a handle returned by either loader.
///
/// # Safety
/// `handle` must be null or a pointer previously returned by one of the
/// loaders and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_free(
    handle: *mut CrimsonDyeColorGroupInfoHandle,
) {
    if handle.is_null() {
        return;
    }
    unsafe {
        let _ = Box::from_raw(handle);
    }
}

// ── Scalar getters ─────────────────────────────────────────────────────────

/// Number of color-group rows in the table.
///
/// # Safety
/// `handle` and `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_entry_count(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    out_count: *mut u32,
) -> i32 {
    if handle.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_count = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        unsafe { *out_count = h.entries.len() as u32 };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

// ── Lookup ─────────────────────────────────────────────────────────────────

/// Look up the internal name for a given `DyeColorGroupInfoKey (u32)`.
/// Writes the UTF-8 result (NUL-terminated) into `buf`; two-call pattern.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_lookup_name(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    color_group_key: u32,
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
        let Some(name) = h.by_key.get(&color_group_key) else {
            return error::NOT_FOUND;
        };
        write_str_to_buf(name, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

// ── Enumeration ────────────────────────────────────────────────────────────

/// Get the `(key, internal_name)` pair at insertion index `idx`. Index
/// matches PABGH on-disk order.
///
/// # Safety
/// `handle`, `out_key`, `required` must be non-null; `buf` may be null
/// iff `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_get_entry(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    idx: u32,
    out_key: *mut u32,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || out_key.is_null() || required.is_null() {
        return error::NULL_ARG;
    }
    if buf.is_null() && buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe {
        *out_key = 0;
        *required = 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some((key, name)) = h.entries.get(idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_key = *key };
        write_str_to_buf(name, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

// ── Palette accessors (dye picker UX) ─────────────────────────────────────
//
// The save's `_dyeColorR/G/B` u8 scalars index into the 109-position
// palette stored on the theme row. These three functions let the C#
// editor render the theme's palette as a visual grid, write a chosen
// position's RGB back to the save, and reverse-look-up which cell a
// currently-applied dye came from.
//
// **Logical RGBA order**: on-disk bytes are BGRA; the parser swaps to
// (R, G, B, A) so the values returned here match the save's u8 fields
// directly. See [`crate::dye_color_group_info`] for the rationale.

/// Number of palette positions for `color_group_key` (the ABI doesn't
/// pin the count; a palette of a different size reports its own).
///
/// Returns [`error::NOT_FOUND`] if the key isn't in the table.
///
/// # Safety
/// `handle` must be live; `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_palette_size(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    color_group_key: u32,
    out_count: *mut u32,
) -> i32 {
    if handle.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_count = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(palette) = h.palettes.get(&color_group_key) else {
            return error::NOT_FOUND;
        };
        unsafe { *out_count = palette.len() as u32 };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Logical RGBA at `position_idx` inside `color_group_key`'s palette.
/// The four output bytes are in `(R, G, B, A)` order, ready to write
/// straight into the save's `_dyeColorR/G/B/A` u8 scalars.
///
/// Returns [`error::NOT_FOUND`] for an unknown key,
/// [`error::OUT_OF_RANGE`] when `position_idx` is past the palette.
///
/// # Safety
/// `handle` must be live; the four output pointers must be non-null
/// and writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_palette_at(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    color_group_key: u32,
    position_idx: u32,
    out_r: *mut u8,
    out_g: *mut u8,
    out_b: *mut u8,
    out_a: *mut u8,
) -> i32 {
    if handle.is_null()
        || out_r.is_null()
        || out_g.is_null()
        || out_b.is_null()
        || out_a.is_null()
    {
        return error::NULL_ARG;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(palette) = h.palettes.get(&color_group_key) else {
            return error::NOT_FOUND;
        };
        let Some(rgba) = palette.get(position_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe {
            *out_r = rgba[0];
            *out_g = rgba[1];
            *out_b = rgba[2];
            *out_a = rgba[3];
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Reverse lookup — find the palette position that matches the given
/// `(r, g, b)`. Returns [`error::NOT_FOUND`] when no position is an
/// exact match (e.g. the save's RGB was set by a tool like Cheat
/// Engine off-grid), [`error::NOT_FOUND`] when the key is unknown.
/// Alpha is not part of the match (every observed position uses
/// `0xFF`). The first matching position wins; no current palette repeats
/// an RGB, so the answer is unique.
///
/// The C# editor uses this to highlight which palette cell a
/// currently-applied dye came from in its picker grid.
///
/// # Safety
/// `handle` must be live; `out_position` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_position_for_rgb(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    color_group_key: u32,
    r: u8,
    g: u8,
    b: u8,
    out_position: *mut u32,
) -> i32 {
    if handle.is_null() || out_position.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_position = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(palette) = h.palettes.get(&color_group_key) else {
            return error::NOT_FOUND;
        };
        for (i, rgba) in palette.iter().enumerate() {
            if rgba[0] == r && rgba[1] == g && rgba[2] == b {
                unsafe { *out_position = i as u32 };
                return error::OK;
            }
        }
        error::NOT_FOUND
    }))
    .unwrap_or(error::PANIC)
}

/// The `KnowledgeKey` that unlocks palette position `position` of
/// `color_group_key`: the key of the color record's inlined
/// `CheckKnowledge(<knowledge>)` (2.06). A color is known when that key is in
/// the save's `KnowledgeSaveData._list`.
///
/// On 2.06 positions 0–8 need the row's `Knowledge_Grey_DyeColor_<n>` and
/// positions 9–108 come in five blocks of 20 needing
/// `Knowledge_<Theme>_DyeColor_<1..5>` (see `crate::dye_color_group_info`).
///
/// Returns:
/// - `OK` with the key;
/// - `NOT_FOUND` for an unknown group, or a color with no condition (`00`);
/// - `OUT_OF_RANGE` for a position past the palette;
/// - `UNSUPPORTED_VERSION` for a pre-2.06 record, whose condition is a
///   `ConditionInfoKey` this bridge does not resolve, or a condition it does
///   not decode.
///
/// # Safety
/// `handle` and `out_knowledge_key` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_palette_knowledge_at(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    color_group_key: u32,
    position: u32,
    out_knowledge_key: *mut u32,
) -> i32 {
    if handle.is_null() || out_knowledge_key.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_knowledge_key = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(conditions) = h.conditions.get(&color_group_key) else {
            return error::NOT_FOUND;
        };
        match conditions.get(position as usize) {
            None => error::OUT_OF_RANGE,
            Some(PaletteCondition::Knowledge(k)) => {
                unsafe { *out_knowledge_key = *k };
                error::OK
            }
            Some(PaletteCondition::None) => error::NOT_FOUND,
            Some(PaletteCondition::ConditionInfoKey(_) | PaletteCondition::Unknown) => {
                error::UNSUPPORTED_VERSION
            }
        }
    }))
    .unwrap_or(error::PANIC)
}

/// The theme's localized display name ("Hernandian Dye", "埃爾南德染劑"),
/// from the row's trailer: PALOC `(color_group_key << 32) | 0x231`. The
/// language is the PALOC handle's. The three `Dem` rows all read
/// "Demenissian Dye", so keep the internal name to tell them apart.
/// Two-call pattern.
///
/// # Safety
/// `handle`, `paloc` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_dye_color_group_info_lookup_display_name(
    handle: *const CrimsonDyeColorGroupInfoHandle,
    paloc: *const CrimsonPalocHandle,
    color_group_key: u32,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || paloc.is_null() || required.is_null() {
        return error::NULL_ARG;
    }
    if buf.is_null() && buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe { *required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let p = unsafe { &*paloc };
        let Some(key) = h.display_name_keys.get(&color_group_key) else {
            return error::NOT_FOUND;
        };
        let Some(name) = p.lookup_str(key) else {
            return error::NOT_FOUND;
        };
        write_str_to_buf(name, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}


#[cfg(test)]
mod tests {
    //! Live-install integration test. Pins all 10 (key → name) mappings
    //! and exercises the lookup + enumeration +
    //! NULL-arg paths.

    use crate::binary::gamedata_layout;
    use super::*;
    use std::ffi::CString;
    use std::path::PathBuf;
    use std::ptr;

    /// (key, expected internal name) — all 10 rows, same set as the
    /// parser test pins.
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
        let pabgb_file = dir.files.iter().find(|f| f.name == gamedata_layout::body("dyecolorgroupinfo"))?;
        let pabgh_file = dir.files.iter().find(|f| f.name == gamedata_layout::header("dyecolorgroupinfo"))?;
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

    fn read_string_result(
        rc_first: i32,
        first_required: usize,
        run_fill: impl FnOnce(*mut u8, usize, *mut usize) -> i32,
    ) -> String {
        assert_eq!(rc_first, error::BUFFER_TOO_SMALL);
        let mut buf = vec![0u8; first_required];
        let mut req2: usize = 0;
        let rc = run_fill(buf.as_mut_ptr(), buf.len(), &mut req2);
        assert_eq!(rc, error::OK);
        std::str::from_utf8(&buf[..req2 - 1]).unwrap().to_owned()
    }

    #[test]
    fn c_abi_dye_color_group_info_live() {
        let Some((pabgb, pabgh)) = extract_pair() else {
            eprintln!("skipping c_abi_dye_color_group_info_live: no game install");
            return;
        };
        let mut h: *mut CrimsonDyeColorGroupInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_dye_color_group_info_load_from_bytes(
                pabgb.as_ptr(),
                pabgb.len(),
                pabgh.as_ptr(),
                pabgh.len(),
                &mut h,
            )
        };
        assert_eq!(rc, error::OK);
        assert!(!h.is_null());

        let mut count: u32 = 0;
        assert_eq!(
            unsafe { crimson_dye_color_group_info_entry_count(h, &mut count) },
            error::OK
        );
        assert!(count >= 5, "expected >=5 dye color groups, got {count}");

        for &(key, expected) in KNOWN {
            let mut req: usize = 0;
            let rc_size = unsafe {
                crimson_dye_color_group_info_lookup_name(
                    h, key, ptr::null_mut(), 0, &mut req,
                )
            };
            let got = read_string_result(rc_size, req, |b, n, r| unsafe {
                crimson_dye_color_group_info_lookup_name(h, key, b, n, r)
            });
            assert_eq!(got, expected, "DyeColorGroupInfoKey 0x{key:08x} mismatch");
        }

        // Negative — unknown key.
        let mut req: usize = 0;
        let rc = unsafe {
            crimson_dye_color_group_info_lookup_name(
                h,
                u32::MAX,
                ptr::null_mut(),
                0,
                &mut req,
            )
        };
        assert_eq!(rc, error::NOT_FOUND);

        // Enumeration round-trips through the entries vector.
        for i in 0..count {
            let mut key: u32 = 0;
            let mut req: usize = 0;
            let rc_size = unsafe {
                crimson_dye_color_group_info_get_entry(
                    h, i, &mut key, ptr::null_mut(), 0, &mut req,
                )
            };
            let name = read_string_result(rc_size, req, |b, n, r| unsafe {
                crimson_dye_color_group_info_get_entry(h, i, &mut key, b, n, r)
            });
            assert!(!name.is_empty(), "entry {i} has empty name");
            assert_ne!(key, 0, "entry {i} has zero key");
        }

        // OUT_OF_RANGE past the end.
        let mut k: u32 = 0;
        let mut r: usize = 0;
        assert_eq!(
            unsafe {
                crimson_dye_color_group_info_get_entry(
                    h, count, &mut k, ptr::null_mut(), 0, &mut r,
                )
            },
            error::OUT_OF_RANGE,
        );

        unsafe { crimson_dye_color_group_info_free(h) };
    }

    #[test]
    fn c_abi_dye_color_group_info_null_args() {
        let mut h: *mut CrimsonDyeColorGroupInfoHandle = ptr::null_mut();
        assert_eq!(
            unsafe {
                crimson_dye_color_group_info_load_from_bytes(
                    ptr::null(),
                    16,
                    ptr::null(),
                    0,
                    &mut h,
                )
            },
            error::NULL_ARG,
        );
        assert_eq!(
            unsafe {
                crimson_dye_color_group_info_load_from_bytes(
                    [0u8; 1].as_ptr(),
                    1,
                    [0u8; 1].as_ptr(),
                    1,
                    ptr::null_mut(),
                )
            },
            error::NULL_ARG,
        );
        let mut req: usize = 0;
        assert_eq!(
            unsafe {
                crimson_dye_color_group_info_lookup_name(
                    ptr::null(),
                    0,
                    ptr::null_mut(),
                    0,
                    &mut req,
                )
            },
            error::NULL_ARG,
        );
    }

    #[test]
    fn c_abi_dye_color_group_info_empty_bytes_yields_empty_handle() {
        let mut h: *mut CrimsonDyeColorGroupInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_dye_color_group_info_load_from_bytes(
                ptr::null(),
                0,
                ptr::null(),
                0,
                &mut h,
            )
        };
        assert_eq!(rc, error::OK);
        assert!(!h.is_null());
        let mut count: u32 = 0;
        assert_eq!(
            unsafe { crimson_dye_color_group_info_entry_count(h, &mut count) },
            error::OK
        );
        assert_eq!(count, 0);
        unsafe { crimson_dye_color_group_info_free(h) };
    }

    /// Pin the palette accessors against the slot103 ground truth:
    /// every observed save RGB (6 Hernand reds + 5 Pororin olives,
    /// from `_probe_item_dye_data_with_mercenary_resolution`) must
    /// reverse-resolve to its exact gradient position, and the
    /// forward lookup must return the same RGB. Pins the BGRA byte
    /// order: if a patch reorders bytes or shifts positions, this test
    /// fires first.
    #[test]
    fn c_abi_dye_color_group_info_palette_pins_slot103_observations() {
        let Some((pabgb, pabgh)) = crate::dye_color_group_info::extract_pair_for_tests() else {
            eprintln!("skipping: no game install");
            return;
        };
        let mut h: *mut CrimsonDyeColorGroupInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_dye_color_group_info_load_from_bytes(
                pabgb.as_ptr(), pabgb.len(),
                pabgh.as_ptr(), pabgh.len(),
                &mut h,
            )
        };
        assert_eq!(rc, error::OK);

        // (color_group_key, position_idx, expected_r, expected_g, expected_b)
        // from the dye_gradient_vs_slot103_rgbs probe + the BGRA swap.
        const HER: u32 = 0xc88211f5;
        const POR: u32 = 0x2a85f874;
        let cases: &[(u32, u32, u8, u8, u8)] = &[
            (HER, 17, 0xf2, 0x21, 0x21),
            (HER, 43, 0xa6, 0x57, 0x57),
            (HER, 22, 0xd9, 0x85, 0x85),
            (HER, 21, 0xd9, 0x99, 0x99),
            (HER, 70, 0x59, 0x44, 0x44),
            (HER, 44, 0xa6, 0x48, 0x48),
            (POR, 62, 0x73, 0x6e, 0x3f),
            (POR, 85, 0x40, 0x39, 0x13),
            (POR, 73, 0x59, 0x54, 0x2a),
            (POR, 66, 0x73, 0x6a, 0x15),
            (POR, 55, 0x8c, 0x85, 0x30),
        ];

        // Floor at >=50 so a patch with a slightly different palette size
        // doesn't false-fail.
        let mut size: u32 = 0;
        assert_eq!(
            unsafe { crimson_dye_color_group_info_palette_size(h, HER, &mut size) },
            error::OK,
        );
        assert!(size >= 50, "Her palette too small ({size})");
        assert_eq!(
            unsafe { crimson_dye_color_group_info_palette_size(h, POR, &mut size) },
            error::OK,
        );
        assert!(size >= 50, "Por palette too small ({size})");

        for &(key, idx, r, g, b) in cases {
            // Forward: position_idx → (R, G, B, A)
            let (mut or, mut og, mut ob, mut oa) = (0u8, 0u8, 0u8, 0u8);
            let rc = unsafe {
                crimson_dye_color_group_info_palette_at(
                    h, key, idx, &mut or, &mut og, &mut ob, &mut oa,
                )
            };
            assert_eq!(rc, error::OK, "palette_at(0x{key:08x}, {idx})");
            assert_eq!(
                (or, og, ob, oa),
                (r, g, b, 0xFF),
                "palette_at(0x{key:08x}, {idx}) RGB mismatch",
            );

            // Reverse: (R, G, B) → position_idx
            let mut pos: u32 = u32::MAX;
            let rc = unsafe {
                crimson_dye_color_group_info_position_for_rgb(h, key, r, g, b, &mut pos)
            };
            assert_eq!(rc, error::OK, "position_for_rgb(0x{key:08x}, {r:02x}{g:02x}{b:02x})");
            assert_eq!(pos, idx, "round-trip position mismatch");
        }

        // OOR position
        let (mut a, mut b, mut c, mut d) = (0u8, 0u8, 0u8, 0u8);
        assert_eq!(
            unsafe {
                crimson_dye_color_group_info_palette_at(
                    h, HER, 9999, &mut a, &mut b, &mut c, &mut d,
                )
            },
            error::OUT_OF_RANGE,
        );

        // Unknown key
        assert_eq!(
            unsafe { crimson_dye_color_group_info_palette_size(h, u32::MAX, &mut size) },
            error::NOT_FOUND,
        );
        let mut pos: u32 = 0;
        assert_eq!(
            unsafe {
                crimson_dye_color_group_info_position_for_rgb(h, HER, 0, 0, 0, &mut pos)
            },
            error::NOT_FOUND,
            "RGB (0,0,0) shouldn't be reachable in Hernand palette",
        );

        unsafe { crimson_dye_color_group_info_free(h) };
    }

    /// 2.06: which knowledge unlocks each color, and the theme names.
    /// `Her_Color_Group_I`: positions 0–8 need `Knowledge_Grey_DyeColor_1`
    /// (1001287), then five blocks of 20 need `Knowledge_Her_DyeColor_1..5`
    /// (1000297..=1000301).
    #[test]
    fn c_abi_dye_color_group_info_palette_knowledge_live() {
        use crate::c_abi::paloc::{crimson_paloc_free, crimson_paloc_load_from_bytes};
        let Some((pabgb, pabgh)) = crate::dye_color_group_info::extract_pair_for_tests() else {
            eprintln!("skipping: no game install");
            return;
        };
        let mut h: *mut CrimsonDyeColorGroupInfoHandle = ptr::null_mut();
        assert_eq!(
            unsafe { crimson_dye_color_group_info_load_from_bytes(pabgb.as_ptr(), pabgb.len(), pabgh.as_ptr(), pabgh.len(), &mut h) },
            error::OK
        );
        const HER: u32 = 0xc882_11f5;
        let knowledge = |group: u32, pos: u32| -> Result<u32, i32> {
            let mut k = 0u32;
            match unsafe { crimson_dye_color_group_info_palette_knowledge_at(h, group, pos, &mut k) } {
                error::OK => Ok(k),
                rc => Err(rc),
            }
        };
        // The parsers read the latest patch only, so UNSUPPORTED_VERSION here is
        // drift (condition bytecode the reader does not know), not an old
        // install; skipping on it would hide exactly the drift this test
        // exists to catch.
        assert_ne!(
            knowledge(HER, 0),
            Err(error::UNSUPPORTED_VERSION),
            "palette conditions no longer read as CheckKnowledge: drift"
        );
        for pos in 0..9 {
            assert_eq!(knowledge(HER, pos), Ok(1_001_287), "Her position {pos}");
        }
        for (block, key) in (1_000_297u32..=1_000_301).enumerate() {
            for pos in 9 + 20 * block as u32..29 + 20 * block as u32 {
                assert_eq!(knowledge(HER, pos), Ok(key), "Her position {pos}");
            }
        }
        assert_eq!(knowledge(HER, 109), Err(error::OUT_OF_RANGE));
        assert_eq!(knowledge(0xdead_beef, 0), Err(error::NOT_FOUND));

        // Every row: 109 colors, 6 distinct keys, 60 across the table.
        let h_ref = unsafe { &*h };
        let mut all = std::collections::HashSet::new();
        for (key, name) in &h_ref.entries {
            let keys: std::collections::HashSet<u32> = (0..109).map(|p| knowledge(*key, p).expect(name)).collect();
            assert_eq!(keys.len(), 6, "{name}");
            all.extend(keys);
        }
        assert_eq!(all.len(), 6 * h_ref.entries.len(), "rows share no knowledge");

        // Display names, PALOC (key << 32) | 0x231.
        let Some(pal) = gamedata_layout::paloc_bytes("0020", "eng") else {
            unsafe { crimson_dye_color_group_info_free(h) };
            return;
        };
        let mut ph: *mut CrimsonPalocHandle = ptr::null_mut();
        assert_eq!(unsafe { crimson_paloc_load_from_bytes(pal.as_ptr(), pal.len(), &mut ph) }, error::OK);
        let name = |group: u32| -> Option<String> {
            let mut req = 0usize;
            if unsafe { crimson_dye_color_group_info_lookup_display_name(h, ph, group, ptr::null_mut(), 0, &mut req) }
                != error::BUFFER_TOO_SMALL
            {
                return None;
            }
            let mut buf = vec![0u8; req];
            assert_eq!(
                unsafe { crimson_dye_color_group_info_lookup_display_name(h, ph, group, buf.as_mut_ptr(), buf.len(), &mut req) },
                error::OK
            );
            Some(String::from_utf8(buf[..req - 1].to_vec()).unwrap())
        };
        assert_eq!(name(HER).as_deref(), Some("Hernandian Dye"));
        assert_eq!(name(0x0018_35e0).as_deref(), Some("Pailunese Dye"), "Kwe_Color_Group_I");
        assert_eq!(name(0xdc27_4476).as_deref(), Some("Demenissian Dye"), "Dem_Color_Group_I");
        for (key, n) in &h_ref.entries {
            assert!(name(*key).is_some(), "{n} has no display name");
        }
        unsafe {
            crimson_paloc_free(ph);
            crimson_dye_color_group_info_free(h);
        }
    }

    #[test]
    fn c_abi_dye_color_group_info_load_bad_path_returns_io() {
        let bad = CString::new("Z:\\definitely\\does\\not\\exist.pabgb").unwrap();
        let bad2 = CString::new("Z:\\definitely\\does\\not\\exist.pabgh").unwrap();
        let mut h: *mut CrimsonDyeColorGroupInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_dye_color_group_info_load_from_file(
                bad.as_ptr(),
                bad2.as_ptr(),
                &mut h,
            )
        };
        assert_eq!(rc, error::IO);
        assert!(h.is_null());
    }
}

#[cfg(test)]
mod synthetic_tests {
    //! The bridge over a hand-built table: no install needed.

    use super::super::part_prefab_dye_slot_info::synthetic_tests::{bad_path, c_path, text};
    use super::*;
    use crate::c_abi::paloc::{crimson_paloc_free, crimson_paloc_load_from_bytes};
    use crate::dye_color_group_info::test_rows::{color, rest};
    use crate::test_synthetic::{lp, row, table_206, table_legacy};
    use std::ffi::CString;
    use std::ptr;

    const HILL: u32 = 0xc000_0001;
    const LAKE: u32 = 5;
    const OLD: u32 = 6;

    /// `HILL`: a gated color, a free one, and the first color again with
    /// another gate. `LAKE`: a trailer without a PALOC key. `OLD`: colors in
    /// the records before 2.06, each with a `ConditionInfoKey`. `LAKE` repeats
    /// on a later row.
    fn table() -> (Vec<u8>, Vec<u8>) {
        let hill = [
            color([10, 20, 30, 255], Some(1_001_287)),
            color([40, 50, 60, 128], None),
            color([10, 20, 30, 255], Some(9)),
        ];
        let lake = [color([1, 2, 3, 255], None)];
        let old = [vec![3, 2, 1, 255, 0xef, 0x63, 0x0f, 0], vec![6, 5, 4, 255, 0xf5, 0x63, 0x0f, 0]];
        table_206(
            &[
                row(HILL as u64, "Hill_Color_Group_I", rest(HILL, &hill, "777")),
                row(LAKE as u64, "Lake_Color_Group_I", rest(LAKE, &lake, "")),
                row(OLD as u64, "Old_Color_Group_I", rest(OLD, &old, "888")),
                row(LAKE as u64, "Lake_Repeat", rest(LAKE, &hill, "777")),
            ],
            2,
            4,
        )
    }

    fn load((body, header): &(Vec<u8>, Vec<u8>)) -> (i32, *mut CrimsonDyeColorGroupInfoHandle) {
        let mut h = ptr::dangling_mut();
        let rc = unsafe {
            crimson_dye_color_group_info_load_from_bytes(
                body.as_ptr(), body.len(), header.as_ptr(), header.len(), &mut h,
            )
        };
        (rc, h)
    }

    fn num(get: impl Fn(*mut u32) -> i32) -> (i32, u32) {
        let mut v = u32::MAX;
        let rc = get(&mut v);
        (rc, v)
    }

    #[test]
    fn names_enumerate_in_table_order_and_a_repeated_key_keeps_its_first_row() {
        let (rc, h) = load(&table());
        assert_eq!(rc, error::OK);
        unsafe {
            assert_eq!(num(|o| crimson_dye_color_group_info_entry_count(h, o)), (error::OK, 3));
            let entry = |i| {
                let key = std::cell::Cell::new(u32::MAX);
                let name = text(|b, n, r| crimson_dye_color_group_info_get_entry(h, i, key.as_ptr(), b, n, r));
                (key.get(), name)
            };
            assert_eq!(entry(0), (HILL, Ok("Hill_Color_Group_I".into())));
            assert_eq!(entry(1), (LAKE, Ok("Lake_Color_Group_I".into())));
            assert_eq!(entry(2), (OLD, Ok("Old_Color_Group_I".into())));
            assert_eq!(entry(3), (0, Err(error::OUT_OF_RANGE)));
            let name = |k| text(|b, n, r| crimson_dye_color_group_info_lookup_name(h, k, b, n, r));
            assert_eq!(name(LAKE).as_deref(), Ok("Lake_Color_Group_I"));
            assert_eq!(name(99), Err(error::NOT_FOUND));
            assert_eq!(num(|o| crimson_dye_color_group_info_palette_size(h, LAKE, o)), (error::OK, 1));
            crimson_dye_color_group_info_free(h);
        }
    }

    #[test]
    fn a_row_with_an_unreadable_palette_keeps_its_name() {
        let good = rest(LAKE, &[color([1, 2, 3, 255], None)], "777");
        let cut = good[..8].to_vec();
        let (rc, h) = load(&table_206(&[row(9, "Cut_Group", cut), row(LAKE as u64, "Lake", good)], 2, 4));
        assert_eq!(rc, error::OK);
        unsafe {
            assert_eq!(num(|o| crimson_dye_color_group_info_entry_count(h, o)), (error::OK, 2));
            let key = std::cell::Cell::new(0);
            let name = text(|b, n, r| crimson_dye_color_group_info_get_entry(h, 0, key.as_ptr(), b, n, r));
            assert_eq!((key.get(), name.as_deref()), (9, Ok("Cut_Group")));
            assert_eq!(num(|o| crimson_dye_color_group_info_palette_size(h, 9, o)), (error::OK, 0));
            crimson_dye_color_group_info_free(h);
        }
    }

    #[test]
    fn palette_reads_as_rgba_and_reverse_looks_up_the_first_match() {
        let (_, h) = load(&table());
        unsafe {
            let size = |k| num(|o| crimson_dye_color_group_info_palette_size(h, k, o));
            assert_eq!([size(HILL), size(99)], [(error::OK, 3), (error::NOT_FOUND, 0)]);
            let at = |k, i| {
                let mut c = [0xAAu8; 4];
                let p = c.as_mut_ptr();
                let rc = crimson_dye_color_group_info_palette_at(h, k, i, p, p.add(1), p.add(2), p.add(3));
                (rc, c)
            };
            assert_eq!(at(HILL, 0), (error::OK, [10, 20, 30, 255]));
            assert_eq!(at(HILL, 1), (error::OK, [40, 50, 60, 128]));
            assert_eq!(at(OLD, 1), (error::OK, [4, 5, 6, 255]));
            assert_eq!(at(HILL, 3).0, error::OUT_OF_RANGE);
            assert_eq!(at(99, 0).0, error::NOT_FOUND);

            let find = |k, [r, g, b]: [u8; 3]| {
                num(|o| crimson_dye_color_group_info_position_for_rgb(h, k, r, g, b, o))
            };
            assert_eq!(find(HILL, [10, 20, 30]), (error::OK, 0));
            assert_eq!(find(HILL, [40, 50, 60]), (error::OK, 1));
            // The stored byte order is not a match, nor is one channel off.
            assert_eq!(find(HILL, [30, 20, 10]), (error::NOT_FOUND, 0));
            assert_eq!(find(HILL, [40, 50, 61]), (error::NOT_FOUND, 0));
            assert_eq!(find(99, [10, 20, 30]), (error::NOT_FOUND, 0));
            crimson_dye_color_group_info_free(h);
        }
    }

    #[test]
    fn a_color_reports_the_knowledge_that_unlocks_it() {
        let (_, h) = load(&table());
        let at = |k, i| num(|o| unsafe { crimson_dye_color_group_info_palette_knowledge_at(h, k, i, o) });
        assert_eq!([at(HILL, 0), at(HILL, 2)], [(error::OK, 1_001_287), (error::OK, 9)]);
        assert_eq!(at(HILL, 1), (error::NOT_FOUND, 0), "a color without a condition");
        assert_eq!(at(HILL, 3), (error::OUT_OF_RANGE, 0));
        assert_eq!(at(99, 0), (error::NOT_FOUND, 0));
        assert_eq!(at(OLD, 0), (error::UNSUPPORTED_VERSION, 0), "a ConditionInfoKey is not a KnowledgeKey");
        unsafe { crimson_dye_color_group_info_free(h) };
    }

    #[test]
    fn display_name_comes_from_the_trailer_key_in_the_paloc() {
        // One PALOC entry: u64 id, key, value; then the entry count.
        let paloc = [&[0u8; 8][..], &lp("777"), &lp("Hill Dye"), &1u32.to_le_bytes()].concat();
        let mut p = ptr::null_mut();
        assert_eq!(unsafe { crimson_paloc_load_from_bytes(paloc.as_ptr(), paloc.len(), &mut p) }, error::OK);
        let (_, h) = load(&table());
        unsafe {
            let name = |k| text(|b, n, r| crimson_dye_color_group_info_lookup_display_name(h, p, k, b, n, r));
            assert_eq!(name(HILL).as_deref(), Ok("Hill Dye"));
            assert_eq!(name(LAKE), Err(error::NOT_FOUND), "no key in the trailer");
            assert_eq!(name(OLD), Err(error::NOT_FOUND), "a key the PALOC lacks");
            assert_eq!(name(99), Err(error::NOT_FOUND));

            let mut need = 0usize;
            let nb = ptr::null_mut();
            for (h, p, len, r) in [
                (ptr::null(), p.cast_const(), 0, &raw mut need),
                (h.cast_const(), ptr::null(), 0, &raw mut need),
                (h.cast_const(), p.cast_const(), 0, ptr::null_mut()),
                (h.cast_const(), p.cast_const(), 4, &raw mut need),
            ] {
                let rc = crimson_dye_color_group_info_lookup_display_name(h, p, HILL, nb, len, r);
                assert_eq!(rc, error::NULL_ARG);
            }
            crimson_dye_color_group_info_free(h);
            crimson_paloc_free(p);
        }
    }

    #[test]
    fn load_reads_the_pair_and_tells_failures_apart() {
        let null = ptr::null_mut();
        // The layout before 2.06 has a header without names.
        assert_eq!(load(&table_legacy(&[row(5, "Lake", rest(5, &[], "1"))], 2, 4)), (error::BODY_PARSE, null));

        let dir = tempfile::tempdir().unwrap();
        let (body, header) = table();
        let (bp, hp, junk) = (dir.path().join("t.body"), dir.path().join("t.header"), dir.path().join("junk"));
        std::fs::write(&bp, body).unwrap();
        std::fs::write(&hp, header).unwrap();
        std::fs::write(&junk, [0xFFu8; 9]).unwrap();
        let load = |b: &CString, hd: &CString| {
            let mut h = ptr::dangling_mut();
            let rc = unsafe { crimson_dye_color_group_info_load_from_file(b.as_ptr(), hd.as_ptr(), &mut h) };
            (rc, h)
        };
        let (b, hd) = (c_path(&bp), c_path(&hp));
        let (rc, h) = load(&b, &hd);
        assert_eq!(rc, error::OK);
        assert_eq!(num(|o| unsafe { crimson_dye_color_group_info_entry_count(h, o) }), (error::OK, 3));
        unsafe { crimson_dye_color_group_info_free(h) };
        assert_eq!(load(&bad_path(), &hd), (error::INVALID_PATH, null));
        assert_eq!(load(&b, &bad_path()), (error::INVALID_PATH, null));
        assert_eq!(load(&b, &c_path(&dir.path().join("none"))), (error::IO, null));
        assert_eq!(load(&b, &c_path(&junk)), (error::BODY_PARSE, null));
    }

    #[test]
    fn every_entry_point_refuses_null_pointers() {
        let (_, live) = load(&table());
        let live = live.cast_const();
        let (mut w, mut c, mut need) = (0u32, 0u8, 0usize);
        let p = CString::new("x").unwrap();
        let mut out = ptr::null_mut();
        let nb = ptr::null_mut::<u8>();
        unsafe {
            for (h, w) in [(ptr::null(), &raw mut w), (live, ptr::null_mut())] {
                assert_eq!(crimson_dye_color_group_info_entry_count(h, w), error::NULL_ARG);
                assert_eq!(crimson_dye_color_group_info_palette_size(h, HILL, w), error::NULL_ARG);
                assert_eq!(crimson_dye_color_group_info_position_for_rgb(h, HILL, 1, 2, 3, w), error::NULL_ARG);
                assert_eq!(crimson_dye_color_group_info_palette_knowledge_at(h, HILL, 0, w), error::NULL_ARG);
                assert_eq!(crimson_dye_color_group_info_get_entry(h, 0, w, nb, 0, &mut need), error::NULL_ARG);
            }
            // Each channel pointer is required.
            let c = &raw mut c;
            for null_at in 0..4 {
                let o = [0, 1, 2, 3].map(|i| if i == null_at { nb } else { c });
                assert_eq!(
                    crimson_dye_color_group_info_palette_at(live, HILL, 0, o[0], o[1], o[2], o[3]),
                    error::NULL_ARG
                );
            }
            assert_eq!(crimson_dye_color_group_info_palette_at(ptr::null(), HILL, 0, c, c, c, c), error::NULL_ARG);
            for (len, r) in [(0, ptr::null_mut()), (8, &raw mut need)] {
                assert_eq!(crimson_dye_color_group_info_lookup_name(live, HILL, nb, len, r), error::NULL_ARG);
                assert_eq!(crimson_dye_color_group_info_get_entry(live, 0, &mut w, nb, len, r), error::NULL_ARG);
            }
            for (b, hd, o) in [
                (ptr::null(), p.as_ptr(), &raw mut out),
                (p.as_ptr(), ptr::null(), &raw mut out),
                (p.as_ptr(), p.as_ptr(), ptr::null_mut()),
            ] {
                assert_eq!(crimson_dye_color_group_info_load_from_file(b, hd, o), error::NULL_ARG);
            }
            crimson_dye_color_group_info_free(live.cast_mut());
            crimson_dye_color_group_info_free(ptr::null_mut());
        }
    }
}
