//! `partprefabdyeslotinfo.pabgb` bridge — C ABI surface.
//!
//! Resolves `PartPrefabKey (u32)` — gamedata key identifying a
//! dyeable prefab (an item's wearable mesh):
//!
//! - `lookup_slot_count(prefab_key)` — the row's sub-mesh count (not its
//!   dye slot count; that is the popcount of `lookup_dye_slot_bits`).
//! - `lookup_prefab_name(prefab_key)` — the prefab internal name.
//! - `lookup_slot_default_material(prefab_key, slot_idx, mat_idx)` —
//!   the per-slot default material that the editor can pre-populate
//!   in its dye dropdowns.
//! - `lookup_slot_mat_indices` / `lookup_slot_mask` — raw 3-byte arrays
//!   for advanced UI / debugging. The mask is **12 bytes on 2.01+**, so
//!   `lookup_slot_mask` is a partial read there; `lookup_slot_mask_full`
//!   returns the whole field via the sized-buffer pattern.
//! - `lookup_slot_active_channels` / `lookup_slot_dye_slot_bits` /
//!   `lookup_dye_slot_bits` / `lookup_dye_slot_material` /
//!   `lookup_slot_extra_layer_dye_slot_bits` — the 2.01+ mask decoded:
//!   one flag per dye slot number (the `mat_indices` values, and the
//!   save's `_dyeSlotNo`).
//! - `lookup_slot_tail_name` — next sub-prefab name (or, for the
//!   LAST slot in a row, the full `.pac` asset path).
//! - `lookup_slot_extra_layer_count` / `..._extra_layer_material` /
//!   `..._extra_layer_mask` / `..._extra_layer_flag` — the second
//!   per-slot dye layer ("expanded dyeable equipment"; 0 layers on most
//!   slots, 1 on gear that has it).
//!
//! The cross-reference between an `_itemKey` and its `PartPrefabKey`
//! is NOT in this file. [`super::item_part_prefab`] resolves it: an item's
//! `.prefab` lists `.pac` meshes, and each mesh's row key is the checksum of
//! its lower-case path.
//!
//! See [`crate::part_prefab_dye_slot_info`] for the row + slot schema.

use std::collections::HashMap;
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{error, write_str_to_buf};
use crate::part_prefab_dye_slot_info::{
    PartPrefabDyeSlotInfoEntry, parse_part_prefab_dye_slot_info_lossy,
};

/// Opaque handle.
pub struct CrimsonPartPrefabDyeSlotInfoHandle {
    by_key: HashMap<u32, PartPrefabDyeSlotInfoEntry>,
    entries: Vec<PartPrefabDyeSlotInfoEntry>,
}

impl CrimsonPartPrefabDyeSlotInfoHandle {
    fn from_bytes(pabgb: &[u8], pabgh: &[u8]) -> Self {
        let raw = parse_part_prefab_dye_slot_info_lossy(pabgb, pabgh);
        let mut by_key: HashMap<u32, PartPrefabDyeSlotInfoEntry> =
            HashMap::with_capacity(raw.len());
        let mut entries: Vec<PartPrefabDyeSlotInfoEntry> = Vec::with_capacity(raw.len());
        for e in raw {
            if let std::collections::hash_map::Entry::Vacant(v) = by_key.entry(e.key) {
                v.insert(e.clone());
                entries.push(e);
            }
        }
        CrimsonPartPrefabDyeSlotInfoHandle { by_key, entries }
    }
}

// ── Load / free ────────────────────────────────────────────────────────────

/// Parse from disk.
///
/// # Safety
/// Both path arguments must be NUL-terminated UTF-8. `out_handle` must
/// be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_load_from_file(
    pabgb_path: *const c_char,
    pabgh_path: *const c_char,
    out_handle: *mut *mut CrimsonPartPrefabDyeSlotInfoHandle,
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
        let handle = CrimsonPartPrefabDyeSlotInfoHandle::from_bytes(&pabgb, &pabgh);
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
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_load_from_bytes(
    pabgb: *const u8,
    pabgb_len: usize,
    pabgh: *const u8,
    pabgh_len: usize,
    out_handle: *mut *mut CrimsonPartPrefabDyeSlotInfoHandle,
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
        let handle = CrimsonPartPrefabDyeSlotInfoHandle::from_bytes(
            pabgb_slice,
            pabgh_slice,
        );
        if let Err(code) = crate::c_abi::check_rows(pabgb_slice, Some(pabgh_slice), handle.entries.len()) {
            return code;
        }
        unsafe { *out_handle = Box::into_raw(Box::new(handle)) };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Free a handle.
///
/// # Safety
/// `handle` must be null or a pointer previously returned by one of the
/// loaders and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_free(
    handle: *mut CrimsonPartPrefabDyeSlotInfoHandle,
) {
    if handle.is_null() {
        return;
    }
    unsafe {
        let _ = Box::from_raw(handle);
    }
}

// ── Scalar getters ─────────────────────────────────────────────────────────

/// Total number of prefab rows.
///
/// # Safety
/// `handle` and `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_entry_count(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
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

/// Number of slots on the mesh row identified by `prefab_key`: one per
/// sub-mesh. **Not** the number of dye slots: that is the popcount of
/// [`crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits`], and the two
/// often differ.
///
/// # Safety
/// `handle` and `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_count(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    out_count: *mut u32,
) -> i32 {
    if handle.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_count = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        unsafe { *out_count = row.slot_count() };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Prefab internal name (e.g. `"cd_phm_00_lb_00_0054"`).
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_prefab_name(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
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
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        write_str_to_buf(&row.prefab_name, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

// ── Per-slot getters ───────────────────────────────────────────────────────

/// Default material name for `slot_idx`'s `mat_idx` channel
/// (`mat_idx ∈ {0, 1, 2}`). Often empty; common non-empty values are
/// `"cloth"` / `"leather"` / `"metal"`.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_default_material(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    mat_idx: u32,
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
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        if mat_idx >= 3 {
            return error::OUT_OF_RANGE;
        }
        let src = slot.default_materials[mat_idx as usize].as_str();
        write_str_to_buf(src, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

/// Tail name — next sub-prefab for non-final slots, full `.pac` path
/// for the last slot.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_tail_name(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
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
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        write_str_to_buf(&slot.tail_name, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

/// Read the 3 material-index bytes into `out_indices[0..3]`.
///
/// # Safety
/// `handle` and `out_indices` must be non-null; `out_indices` must
/// point to 3 writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    out_indices: *mut u8,
) -> i32 {
    if handle.is_null() || out_indices.is_null() {
        return error::NULL_ARG;
    }
    unsafe { std::ptr::write_bytes(out_indices, 0, 3) };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe {
            std::ptr::copy_nonoverlapping(slot.mat_indices.as_ptr(), out_indices, 3);
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Read the first 3 mask bytes into `out_mask[0..3]`.
///
/// **A partial read.** The mask is 12 bytes, one flag per dye slot number,
/// so these first 3 bytes are the flags of dye slots 0, 1 and 2, not of the
/// slot's three channels (the 3-byte shape dates from a per-channel mask).
/// Per-channel flags come from
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_active_channels`], which
/// takes the same 3-byte out-param. The whole field is
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_mask_full`] or, as bits,
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits`]. Kept
/// unchanged so existing callers don't break.
///
/// # Safety
/// `handle` and `out_mask` must be non-null; `out_mask` must point to
/// 3 writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_mask(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    out_mask: *mut u8,
) -> i32 {
    if handle.is_null() || out_mask.is_null() {
        return error::NULL_ARG;
    }
    unsafe { std::ptr::write_bytes(out_mask, 0, 3) };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe {
            std::ptr::copy_nonoverlapping(slot.mask.as_ptr(), out_mask, 3);
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Read a slot's **complete** mask into `buf` (12 bytes; the parser reads
/// 2.01+ only), sized-buffer style.
///
/// Prefer this over [`crimson_part_prefab_dye_slot_info_lookup_slot_mask`],
/// which only ever copies the first 3 bytes.
///
/// Two-call: pass `buf_len = 0` to learn the width via `*required`, then
/// call again with a buffer that big. `BUFFER_TOO_SMALL` (with `*required`
/// set) means the field is wider than the buffer — including if a patch
/// widens it, which is why this takes a length instead of a fixed-size
/// out-param.
///
/// Byte `n` is the flag of dye slot number `n` (the values in
/// `mat_indices` and the save's `_dyeSlotNo`). See
/// [`crate::part_prefab_dye_slot_info::PartPrefabDyeSlot::mask`].
///
/// # Safety
/// `handle` and `required` must be non-null. `buf` may be null only when
/// `buf_len` is 0; otherwise it must point to `buf_len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || required.is_null() || (buf.is_null() && buf_len != 0) {
        return error::NULL_ARG;
    }
    unsafe { *required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        write_bytes_to_buf(&slot.mask, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

// ── Dye slot numbers (2.01+) ───────────────────────────────────────────────
//
// Each `mat_indices` byte is the dye slot number (0..12, 0xFF = unused) of
// one material channel, and the 12-byte mask has one flag per dye slot
// number. The save's `ItemDyeSaveData._dyeSlotNo` stores the same numbers.
// See `crate::part_prefab_dye_slot_info::PartPrefabDyeSlot::mask`.

/// Which of `slot_idx`'s three material channels are dyeable, one byte
/// (0 or 1) per channel into `out_flags[0..3]`: channel `ch` is active when
/// `mat_indices[ch] != 0xFF` and `mask[mat_indices[ch]] != 0`.
///
/// Same out-param shape as
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_mask`], which does not
/// answer this question (it reads raw mask bytes). The channel's dye
/// slot number, the value to write into `_dyeSlotNo`, is
/// `mat_indices[ch]` ([`crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices`]).
///
/// # Safety
/// `handle` and `out_flags` must be non-null; `out_flags` must point to
/// 3 writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_active_channels(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    out_flags: *mut u8,
) -> i32 {
    if handle.is_null() || out_flags.is_null() {
        return error::NULL_ARG;
    }
    unsafe { std::ptr::write_bytes(out_flags, 0, 3) };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let flags = slot.active_channels();
        unsafe {
            std::ptr::copy_nonoverlapping(flags.as_ptr(), out_flags, 3);
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// `slot_idx`'s mask as bits: bit `n` of `*out_bits` is set when dye slot
/// number `n` is dyeable on this slot. Every set bit is one of the slot's
/// `mat_indices`.
///
/// # Safety
/// `handle` and `out_bits` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    out_bits: *mut u32,
) -> i32 {
    if handle.is_null() || out_bits.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_bits = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_bits = slot.dye_slot_bits() };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// The prefab's dye slots: bit `n` of `*out_bits` is set when any slot or
/// extra layer of the prefab enables dye slot number `n`. These are the
/// `_dyeSlotNo` values the dye editor offers for the item, one
/// `ItemDyeSaveData` element per number; the popcount is the number of dye
/// slots. Not the same as
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_count`], which counts
/// sub-meshes.
///
/// # Safety
/// `handle` and `out_bits` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    out_bits: *mut u32,
) -> i32 {
    if handle.is_null() || out_bits.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_bits = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        unsafe { *out_bits = row.dye_slot_bits() };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Default material name (`"cloth"` / `"leather"` / `"metal"` / …) of dye
/// slot number `dye_slot_no` on the prefab: the name of any primary-layer
/// channel whose `mat_indices` entry is `dye_slot_no`. Empty string when
/// those channels carry no name. `OUT_OF_RANGE` when no channel of the
/// prefab uses that number.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_dye_slot_material(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    dye_slot_no: u32,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || required.is_null() || (buf.is_null() && buf_len != 0) {
        return error::NULL_ARG;
    }
    unsafe { *required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(name) = u8::try_from(dye_slot_no)
            .ok()
            .and_then(|n| row.dye_slot_material(n))
        else {
            return error::OUT_OF_RANGE;
        };
        write_str_to_buf(name, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

/// Extra layer `layer_idx`'s mask on `slot_idx` as bits, indexed by dye slot
/// number like [`crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits`]
/// (the layer's channels use the slot's `mat_indices`).
///
/// # Safety
/// `handle` and `out_bits` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_dye_slot_bits(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    layer_idx: u32,
    out_bits: *mut u32,
) -> i32 {
    if handle.is_null() || out_bits.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_bits = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let Some(layer) = slot.extra_layers.get(layer_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_bits = layer.dye_slot_bits() };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

// ── Per-slot extra-layer getters ────────────────────────────────────────────
//
// "Expanded dyeable equipment" gives some slots a **second** material/dye
// layer (see `crate::part_prefab_dye_slot_info::DyeExtraLayer`). These getters
// expose it alongside the primary-layer getters above. `extra_layer_count` is
// 0 on most slots and 1 on gear that has the second layer.

/// Number of extra (secondary) dye layers on `slot_idx`. 0 on most slots;
/// 1 on gear with an expanded dye layer.
///
/// # Safety
/// `handle` and `out_count` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_count(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    out_count: *mut u32,
) -> i32 {
    if handle.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_count = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_count = slot.extra_layers.len() as u32 };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Default material name for extra layer `layer_idx`'s `mat_idx` channel
/// (`mat_idx ∈ {0, 1, 2}`) on `slot_idx`. Same value shape as the primary
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_default_material`] —
/// common non-empty values are `"cloth"` / `"leather"` / `"metal"`.
///
/// # Safety
/// `handle` and `required` must be non-null; `buf` may be null iff
/// `buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_material(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    layer_idx: u32,
    mat_idx: u32,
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
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let Some(layer) = slot.extra_layers.get(layer_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        if mat_idx >= 3 {
            return error::OUT_OF_RANGE;
        }
        write_str_to_buf(
            layer.default_materials[mat_idx as usize].as_str(),
            buf,
            buf_len,
            required,
        )
    }))
    .unwrap_or(error::PANIC)
}

/// Read the first 3 of extra layer `layer_idx`'s mask bytes on `slot_idx`
/// into `out_mask[0..3]`. Same partial-read caveat as
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_mask`] — prefer
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full`].
///
/// # Safety
/// `handle` and `out_mask` must be non-null; `out_mask` must point to
/// 3 writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    layer_idx: u32,
    out_mask: *mut u8,
) -> i32 {
    if handle.is_null() || out_mask.is_null() {
        return error::NULL_ARG;
    }
    unsafe { std::ptr::write_bytes(out_mask, 0, 3) };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let Some(layer) = slot.extra_layers.get(layer_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe {
            std::ptr::copy_nonoverlapping(layer.mask.as_ptr(), out_mask, 3);
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Read an extra layer's **complete** mask into `buf` (12 bytes; the parser
/// reads 2.01+ only), sized-buffer style. Full-width companion to
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask`];
/// same two-call contract as
/// [`crimson_part_prefab_dye_slot_info_lookup_slot_mask_full`].
///
/// # Safety
/// `handle` and `required` must be non-null. `buf` may be null only when
/// `buf_len` is 0; otherwise it must point to `buf_len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    layer_idx: u32,
    buf: *mut u8,
    buf_len: usize,
    required: *mut usize,
) -> i32 {
    if handle.is_null() || required.is_null() || (buf.is_null() && buf_len != 0) {
        return error::NULL_ARG;
    }
    unsafe { *required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let Some(layer) = slot.extra_layers.get(layer_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        write_bytes_to_buf(&layer.mask, buf, buf_len, required)
    }))
    .unwrap_or(error::PANIC)
}

/// Read extra layer `layer_idx`'s trailing flag byte on `slot_idx`.
///
/// # Safety
/// `handle` and `out_flag` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_flag(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    prefab_key: u32,
    slot_idx: u32,
    layer_idx: u32,
    out_flag: *mut u8,
) -> i32 {
    if handle.is_null() || out_flag.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_flag = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(row) = h.by_key.get(&prefab_key) else {
            return error::NOT_FOUND;
        };
        let Some(slot) = row.slots.get(slot_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        let Some(layer) = slot.extra_layers.get(layer_idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_flag = layer.flag };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

// ── Enumeration ────────────────────────────────────────────────────────────

/// Read the prefab key at insertion index `idx` (PABGH on-disk order).
///
/// # Safety
/// `handle` and `out_key` must be non-null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_part_prefab_dye_slot_info_get_entry_key(
    handle: *const CrimsonPartPrefabDyeSlotInfoHandle,
    idx: u32,
    out_key: *mut u32,
) -> i32 {
    if handle.is_null() || out_key.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_key = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Some(entry) = h.entries.get(idx as usize) else {
            return error::OUT_OF_RANGE;
        };
        unsafe { *out_key = entry.key };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Sized-buffer writer for a raw byte field (no NUL terminator — unlike
/// [`write_str_to_buf`], the caller gets an exact-length blob).
///
/// Always sets `*required` to the field's true width, so the standard
/// two-call flow works: call once with `buf_len = 0` to size, then again
/// with a buffer that big. A field that widens in a future patch reports
/// the new width and returns `BUFFER_TOO_SMALL` rather than silently
/// truncating, as the fixed 3-byte `..._mask` getters do on the 12-byte
/// mask.
fn write_bytes_to_buf(src: &[u8], buf: *mut u8, buf_len: usize, required: *mut usize) -> i32 {
    unsafe { *required = src.len() };
    if buf_len < src.len() {
        return error::BUFFER_TOO_SMALL;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr(), buf, src.len());
    }
    error::OK
}


#[cfg(test)]
mod tests {
    //! Live-install integration test. Pins a row-count floor and a handful
    //! of (key, prefab_name, slot_count) tuples; exercises per-slot
    //! getters on the multi-slot known row.

    use crate::binary::gamedata_layout;
    use super::*;
    use std::path::PathBuf;
    use std::ptr;

    /// (key, expected prefab_name, expected slot_count), pinned from the
    /// live install.
    const KNOWN: &[(u32, &str, u32)] = &[
        (0xc7bbaada, "cd_phm_00_lb_00_0054", 1),
        (0xfbad5654, "cd_phm_00_hel_0057_02_inside", 2),
        (0xddb61e2e, "cd_phm_00_vest_0051_01", 4),
        (0x4905cceb, "cd_phm_00_lb_0002", 1),
        (0xf8042604, "cd_phm_00_lb_00_0342_belt", 3),
        (0xd5394f4c, "cd_phm_00_hand_belt_0245_01", 5),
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
        let pabgb_file = dir
            .files
            .iter()
            .find(|f| f.name == gamedata_layout::body("partprefabdyeslotinfo"))?;
        let pabgh_file = dir
            .files
            .iter()
            .find(|f| f.name == gamedata_layout::header("partprefabdyeslotinfo"))?;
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
    fn c_abi_part_prefab_dye_slot_info_live() {
        let Some((pabgb, pabgh)) = extract_pair() else {
            eprintln!("skipping c_abi_part_prefab_dye_slot_info_live: no game install");
            return;
        };
        let mut h: *mut CrimsonPartPrefabDyeSlotInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_part_prefab_dye_slot_info_load_from_bytes(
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
            unsafe { crimson_part_prefab_dye_slot_info_entry_count(h, &mut count) },
            error::OK
        );
        assert!(count >= 900, "expected >=900 prefabs, got {count}");

        for &(key, expected_name, expected_count) in KNOWN {
            // slot_count check.
            let mut got_count: u32 = 0;
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_count(
                        h,
                        key,
                        &mut got_count,
                    )
                },
                error::OK,
                "lookup_slot_count(0x{key:08x})",
            );
            assert_eq!(got_count, expected_count, "key 0x{key:08x} slot_count");

            // prefab_name check.
            let mut req: usize = 0;
            let rc_size = unsafe {
                crimson_part_prefab_dye_slot_info_lookup_prefab_name(
                    h,
                    key,
                    ptr::null_mut(),
                    0,
                    &mut req,
                )
            };
            let got_name = read_string_result(rc_size, req, |b, n, r| unsafe {
                crimson_part_prefab_dye_slot_info_lookup_prefab_name(h, key, b, n, r)
            });
            assert_eq!(got_name, expected_name, "key 0x{key:08x} prefab_name");
        }

        // Per-slot detail on the known multi-slot vest row.
        let vest = 0xddb61e2eu32; // slot_count=4
        // Slot 0's tail_name should be a CString — could be empty or a
        // next-prefab name. Slot 3 (last) should end with ".pac".
        let mut req: usize = 0;
        let rc_size = unsafe {
            crimson_part_prefab_dye_slot_info_lookup_slot_tail_name(
                h,
                vest,
                3,
                ptr::null_mut(),
                0,
                &mut req,
            )
        };
        let tail = read_string_result(rc_size, req, |b, n, r| unsafe {
            crimson_part_prefab_dye_slot_info_lookup_slot_tail_name(h, vest, 3, b, n, r)
        });
        assert!(
            tail.ends_with(".pac"),
            "vest row last slot tail should end in .pac, got {tail:?}",
        );

        // At least one of the vest row's slots has a known material name.
        let mut any_known = false;
        for slot_idx in 0..4 {
            for mat_idx in 0..3 {
                let mut req: usize = 0;
                let rc_size = unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_default_material(
                        h,
                        vest,
                        slot_idx,
                        mat_idx,
                        ptr::null_mut(),
                        0,
                        &mut req,
                    )
                };
                // Empty material names round-trip cleanly (required=1 for the NUL).
                if req <= 1 {
                    continue;
                }
                let mat = read_string_result(rc_size, req, |b, n, r| unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_default_material(
                        h, vest, slot_idx, mat_idx, b, n, r,
                    )
                });
                if matches!(mat.as_str(), "cloth" | "leather" | "metal") {
                    any_known = true;
                    break;
                }
            }
        }
        assert!(any_known, "vest row should expose at least one cloth/leather/metal default material");

        // mat_indices + mask checks.
        let mut idxs = [0u8; 3];
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices(
                    h,
                    vest,
                    0,
                    idxs.as_mut_ptr(),
                )
            },
            error::OK
        );
        let mut mask = [0u8; 3];
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask(
                    h,
                    vest,
                    0,
                    mask.as_mut_ptr(),
                )
            },
            error::OK
        );

        // Full-width mask: two-call sizing, then the bytes (12, the only
        // width this parser reads).
        let mut need: usize = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    h,
                    vest,
                    0,
                    ptr::null_mut(),
                    0,
                    &mut need,
                )
            },
            error::BUFFER_TOO_SMALL,
            "sizing call must report BUFFER_TOO_SMALL"
        );
        assert!(need == 12 || need == 3, "unexpected mask width {need}");
        let mut full = vec![0u8; need];
        let mut need2: usize = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    h,
                    vest,
                    0,
                    full.as_mut_ptr(),
                    full.len(),
                    &mut need2,
                )
            },
            error::OK
        );
        assert_eq!(need2, need);
        // The legacy 3-byte getter is exactly the head of the full field.
        assert_eq!(&full[..3], &mask[..], "3-byte getter must match mask[0..3]");
        assert!(
            full.iter().all(|&b| b <= 1),
            "mask bytes are 0/1 flags, got {full:?}"
        );
        // An undersized buffer reports the true width and writes nothing.
        let mut small = vec![0xAAu8; need - 1];
        let mut need3: usize = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    h,
                    vest,
                    0,
                    small.as_mut_ptr(),
                    small.len(),
                    &mut need3,
                )
            },
            error::BUFFER_TOO_SMALL
        );
        assert_eq!(need3, need);
        assert!(small.iter().all(|&b| b == 0xAA), "must not partially write");
        // Unknown key / out-of-range slot behave like the other getters.
        let mut need4: usize = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    h,
                    u32::MAX,
                    0,
                    ptr::null_mut(),
                    0,
                    &mut need4,
                )
            },
            error::NOT_FOUND
        );
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    h,
                    vest,
                    9_999,
                    ptr::null_mut(),
                    0,
                    &mut need4,
                )
            },
            error::OUT_OF_RANGE
        );

        // Negatives.
        let mut c: u32 = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_count(h, u32::MAX, &mut c)
            },
            error::NOT_FOUND
        );
        let mut idxs2 = [0u8; 3];
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices(
                    h,
                    vest,
                    99,
                    idxs2.as_mut_ptr(),
                )
            },
            error::OUT_OF_RANGE
        );

        // mat_idx ≥ 3 is OUT_OF_RANGE.
        let mut req: usize = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_default_material(
                    h,
                    vest,
                    0,
                    3,
                    ptr::null_mut(),
                    0,
                    &mut req,
                )
            },
            error::OUT_OF_RANGE
        );

        // Extra-layer getters. The vest row has 0 extra layers on slot 0;
        // the cloak 0x54534e48 has a slot with 1 extra layer whose materials
        // include "leather". The cloak check is guarded so an install
        // without that key doesn't fail.
        let mut xc: u32 = 99;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_count(
                    h, vest, 0, &mut xc,
                )
            },
            error::OK
        );
        assert_eq!(xc, 0, "1.12 vest slot 0 should have 0 extra layers");

        let cloak = 0x54534e48u32;
        let mut probe: u32 = 0;
        let cloak_present = unsafe {
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_count(
                h, cloak, 0, &mut probe,
            )
        } == error::OK;
        if cloak_present {
            let mut sc: u32 = 0;
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_count(h, cloak, &mut sc)
            };
            let mut layered_slot: Option<u32> = None;
            let mut found_leather = false;
            for s in 0..sc {
                let mut n: u32 = 0;
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_count(
                        h, cloak, s, &mut n,
                    )
                };
                if n >= 1 {
                    layered_slot = Some(s);
                    for m in 0..3 {
                        let mut req: usize = 0;
                        let rc_size = unsafe {
                            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_material(
                                h, cloak, s, 0, m, ptr::null_mut(), 0, &mut req,
                            )
                        };
                        if req <= 1 {
                            continue;
                        }
                        let mat = read_string_result(rc_size, req, |b, nn, r| unsafe {
                            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_material(
                                h, cloak, s, 0, m, b, nn, r,
                            )
                        });
                        if mat == "leather" {
                            found_leather = true;
                        }
                    }
                }
            }
            let s = layered_slot.expect("1.13 cloak 0x54534e48 should have a slot with an extra layer");
            assert!(
                found_leather,
                "1.13 cloak 0x54534e48 extra layer should expose a 'leather' material",
            );
            // mask + flag getters on the extra layer return OK.
            let mut xmask = [0u8; 3];
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask(
                        h,
                        cloak,
                        s,
                        0,
                        xmask.as_mut_ptr(),
                    )
                },
                error::OK
            );
            // Full-width extra-layer mask, same two-call contract.
            let mut xneed: usize = 0;
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full(
                        h,
                        cloak,
                        s,
                        0,
                        ptr::null_mut(),
                        0,
                        &mut xneed,
                    )
                },
                error::BUFFER_TOO_SMALL
            );
            assert!(xneed == 12 || xneed == 3, "unexpected mask width {xneed}");
            let mut xfull = vec![0u8; xneed];
            let mut xneed2: usize = 0;
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full(
                        h,
                        cloak,
                        s,
                        0,
                        xfull.as_mut_ptr(),
                        xfull.len(),
                        &mut xneed2,
                    )
                },
                error::OK
            );
            assert_eq!(xneed2, xneed);
            assert_eq!(&xfull[..3], &xmask[..], "3-byte getter must match head");
            let mut xflag: u8 = 0;
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_flag(
                        h, cloak, s, 0, &mut xflag,
                    )
                },
                error::OK
            );
            // layer_idx past the extra-layer count is OUT_OF_RANGE.
            let mut xf2: u8 = 0;
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_flag(
                        h, cloak, s, 99, &mut xf2,
                    )
                },
                error::OUT_OF_RANGE
            );
        }

        unsafe { crimson_part_prefab_dye_slot_info_free(h) };
    }

    #[test]
    fn c_abi_part_prefab_dye_slot_info_null_args() {
        let mut h: *mut CrimsonPartPrefabDyeSlotInfoHandle = ptr::null_mut();
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_load_from_bytes(
                    ptr::null(),
                    16,
                    ptr::null(),
                    0,
                    &mut h,
                )
            },
            error::NULL_ARG,
        );
        let mut c: u32 = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_count(
                    ptr::null(),
                    0,
                    &mut c,
                )
            },
            error::NULL_ARG,
        );
        // Sized-buffer getters: null handle, null `required`, and a null
        // `buf` paired with a non-zero `buf_len` all have to be rejected
        // before anything dereferences them.
        let mut need: usize = 0;
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    ptr::null(),
                    0,
                    0,
                    ptr::null_mut(),
                    0,
                    &mut need,
                )
            },
            error::NULL_ARG,
        );
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full(
                    ptr::null(),
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    0,
                    &mut need,
                )
            },
            error::NULL_ARG,
        );
    }

    /// (key, slot_idx, mat_indices, slot dye-slot bits, active channels,
    /// prefab dye-slot bits), pinned from the live install. The first
    /// two were dyed in-game on 1.10: the private fixture save `1.10/
    /// broken_save_after_length_change/base_sample` holds items 121013
    /// (dye entries `_dyeSlotNo` 0, 1, 2) and 131013 (0, 1) on exactly these
    /// prefabs — see `item_part_prefab::tests::dye_slot_no_is_a_prefab_dye_slot_in_the_1_10_fixture`.
    /// The third reads all-zero through the legacy 3-byte getter.
    /// (key, slot_idx, mat_indices, slot bits, active channels, prefab bits).
    type DyeSlotPin = (u32, u32, [u8; 3], u32, [u8; 3], u32);
    const DYE_SLOT_PINS: &[DyeSlotPin] = &[
        // cd_phm_00_hand_0011, one slot, three dye slots.
        (0x8dfa1dd5, 0, [1, 2, 0], 0b111, [1, 1, 1], 0b111),
        // cd_phm_00_foot_0005, channel 2 unused.
        (0x5cfb1da4, 0, [0, 1, 0xFF], 0b11, [1, 1, 0], 0b11),
        // cd_phm_00_lb_00_0054: dye slots 3 and 11, so mask[0..3] is zero.
        (0xc7bbaada, 0, [11, 11, 3], (1 << 3) | (1 << 11), [1, 1, 1], (1 << 3) | (1 << 11)),
        // cd_phm_00_lb_acc_0008_03, slot 1 of 2.
        (0x54bbd875, 1, [0xFF, 4, 9], (1 << 4) | (1 << 9), [0, 1, 1], 1 | (1 << 4) | (1 << 9)),
    ];

    /// The mask is one flag per dye slot number: pins the rule on every
    /// live slot and on the rows above.
    #[test]
    fn c_abi_part_prefab_dye_slot_numbers_live() {
        let Some((pabgb, pabgh)) = extract_pair() else {
            eprintln!("skipping c_abi_part_prefab_dye_slot_numbers_live: no game install");
            return;
        };
        let mut h: *mut CrimsonPartPrefabDyeSlotInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_part_prefab_dye_slot_info_load_from_bytes(
                pabgb.as_ptr(),
                pabgb.len(),
                pabgh.as_ptr(),
                pabgh.len(),
                &mut h,
            )
        };
        assert_eq!(rc, error::OK);
        let handle = unsafe { &*h };

        // Every set mask bit is one of the slot's dye slot numbers, extra
        // layers included.
        let (mut slots, mut legacy_zero, mut active_any, mut conflicts) = (0, 0, 0, 0);
        for e in &handle.entries {
            let mut name_of: HashMap<u8, &str> = HashMap::new();
            for s in &e.slots {
                slots += 1;
                // Range first: shifting by an out-of-range number would
                // overflow before the message could say which row.
                assert!(
                    s.mat_indices.iter().all(|&n| n < 12 || n == 0xFF),
                    "0x{:08x}: dye slot number out of range {:?}",
                    e.key,
                    s.mat_indices
                );
                let used = s
                    .mat_indices
                    .iter()
                    .filter(|&&n| n != 0xFF)
                    .fold(0u32, |a, &n| a | (1 << n));
                assert_eq!(
                    s.dye_slot_bits() & !used,
                    0,
                    "0x{:08x} {}: mask bit outside mat_indices {:?}",
                    e.key,
                    e.prefab_name,
                    s.mat_indices
                );
                for l in &s.extra_layers {
                    assert_eq!(l.dye_slot_bits() & !used, 0, "0x{:08x}: extra layer bit", e.key);
                }
                let active = s.active_channels();
                if s.mask[..3].iter().all(|&b| b == 0) && s.dye_slot_bits() != 0 {
                    legacy_zero += 1;
                }
                if active.iter().any(|&b| b != 0) {
                    active_any += 1;
                }
                // Active channels and the mask agree in both directions.
                let from_active = (0..3)
                    .filter(|&ch| active[ch] != 0)
                    .fold(0u32, |a, ch| a | 1u32.checked_shl(u32::from(s.mat_indices[ch])).expect("dye slot number"));
                assert_eq!(from_active, s.dye_slot_bits(), "0x{:08x}", e.key);
                for (ch, &n) in s.mat_indices.iter().enumerate() {
                    let m = s.default_materials[ch].as_str();
                    if n == 0xFF || m.is_empty() {
                        continue;
                    }
                    if *name_of.entry(n).or_insert(m) != m {
                        conflicts += 1;
                    }
                }
            }
        }
        println!(
            "{slots} slots: {active_any} with an active channel, {legacy_zero} that the \
             legacy 3-byte getter reads as zero; {conflicts} dye-slot material conflicts"
        );
        // One material name per (prefab, dye slot number).
        assert_eq!(conflicts, 0, "a dye slot number carries two material names");

        for &(key, slot_idx, mi, slot_bits, active, row_bits) in DYE_SLOT_PINS {
            let mut got_mi = [0u8; 3];
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices(h, key, slot_idx, got_mi.as_mut_ptr())
                },
                error::OK
            );
            assert_eq!(got_mi, mi, "0x{key:08x} slot {slot_idx} mat_indices");
            let mut bits = 0u32;
            assert_eq!(
                unsafe { crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits(h, key, slot_idx, &mut bits) },
                error::OK
            );
            assert_eq!(bits, slot_bits, "0x{key:08x} slot {slot_idx} dye-slot bits");
            let mut flags = [9u8; 3];
            assert_eq!(
                unsafe {
                    crimson_part_prefab_dye_slot_info_lookup_slot_active_channels(h, key, slot_idx, flags.as_mut_ptr())
                },
                error::OK
            );
            assert_eq!(flags, active, "0x{key:08x} slot {slot_idx} active channels");
            assert_eq!(
                unsafe { crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits(h, key, &mut bits) },
                error::OK
            );
            assert_eq!(bits, row_bits, "0x{key:08x} prefab dye-slot bits");
        }

        // The legacy getter reads zero where the active channels don't.
        let mut legacy = [9u8; 3];
        assert_eq!(
            unsafe { crimson_part_prefab_dye_slot_info_lookup_slot_mask(h, 0xc7bbaada, 0, legacy.as_mut_ptr()) },
            error::OK
        );
        assert_eq!(legacy, [0, 0, 0]);

        // Material per dye slot number, and the error for an unused number.
        let material = |key: u32, n: u32| -> Result<String, i32> {
            let mut need = 0usize;
            let rc = unsafe {
                crimson_part_prefab_dye_slot_info_lookup_dye_slot_material(h, key, n, ptr::null_mut(), 0, &mut need)
            };
            if rc != error::BUFFER_TOO_SMALL {
                return Err(rc);
            }
            let mut buf = vec![0u8; need];
            let rc = unsafe {
                crimson_part_prefab_dye_slot_info_lookup_dye_slot_material(h, key, n, buf.as_mut_ptr(), buf.len(), &mut need)
            };
            assert_eq!(rc, error::OK);
            Ok(String::from_utf8(buf[..need - 1].to_vec()).unwrap())
        };
        assert_eq!(material(0x54bbd875, 0).as_deref(), Ok("metal"));
        assert_eq!(material(0x54bbd875, 4).as_deref(), Ok("leather"));
        assert_eq!(material(0x54bbd875, 9).as_deref(), Ok("cloth"));
        assert_eq!(material(0x54bbd875, 5), Err(error::OUT_OF_RANGE));
        assert_eq!(material(0x54bbd875, 300), Err(error::OUT_OF_RANGE));
        assert_eq!(material(0x12345678, 0), Err(error::NOT_FOUND));

        // Out-of-range slot / layer.
        let mut bits = 0u32;
        assert_eq!(
            unsafe { crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits(h, 0x8dfa1dd5, 9, &mut bits) },
            error::OUT_OF_RANGE
        );
        assert_eq!(
            unsafe {
                crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_dye_slot_bits(h, 0x8dfa1dd5, 0, 0, &mut bits)
            },
            error::OUT_OF_RANGE
        );
        unsafe { crimson_part_prefab_dye_slot_info_free(h) };
    }

    #[test]
    fn c_abi_part_prefab_dye_slot_info_empty_bytes_yields_empty_handle() {
        let mut h: *mut CrimsonPartPrefabDyeSlotInfoHandle = ptr::null_mut();
        let rc = unsafe {
            crimson_part_prefab_dye_slot_info_load_from_bytes(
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
            unsafe { crimson_part_prefab_dye_slot_info_entry_count(h, &mut count) },
            error::OK
        );
        assert_eq!(count, 0);
        unsafe { crimson_part_prefab_dye_slot_info_free(h) };
    }
}

#[cfg(test)]
pub(crate) mod synthetic_tests {
    //! The bridge over a hand-built table: no install needed.

    use super::*;
    use crate::part_prefab_dye_slot_info::test_rows::{layer, rest, slot};
    use crate::test_synthetic::{row, table_206, table_legacy};
    use std::ffi::CString;
    use std::ptr;

    /// Run a two-call string getter: size it, check that a buffer one byte
    /// short is refused, then read. `Err` is the code of a failed lookup,
    /// which must report 0 required bytes.
    pub(crate) fn text(get: impl Fn(*mut u8, usize, *mut usize) -> i32) -> Result<String, i32> {
        let mut need = usize::MAX;
        let rc = get(ptr::null_mut(), 0, &mut need);
        if rc != error::BUFFER_TOO_SMALL {
            assert_eq!(need, 0);
            return Err(rc);
        }
        let mut buf = vec![0xAAu8; need];
        assert_eq!(get(buf.as_mut_ptr(), need - 1, &mut need), error::BUFFER_TOO_SMALL);
        assert_eq!(get(buf.as_mut_ptr(), buf.len(), &mut need), error::OK);
        assert_eq!((need, buf.pop()), (buf.len() + 1, Some(0)));
        Ok(String::from_utf8(buf).unwrap())
    }

    /// A path that is not UTF-8.
    pub(crate) fn bad_path() -> CString {
        CString::new([0xFFu8, 0xFE]).unwrap()
    }

    pub(crate) fn c_path(p: &std::path::Path) -> CString {
        CString::new(p.to_str().unwrap()).unwrap()
    }

    const VEST: u32 = 0xc000_0001;
    const GLOVE: u32 = 5;

    /// `VEST` has two slots, the first with an extra layer; its key repeats on
    /// a later row. `GLOVE` uses dye slots 3 and 11 alone.
    fn table() -> (Vec<u8>, Vec<u8>) {
        let vest = [
            slot(
                [0, 1, 0xFF],
                ["cloth", "leather", ""],
                &[1],
                &[layer(["silk", "", "metal"], &[0, 1, 9], 7)],
                "cd_test_vest_belt",
            ),
            slot([4, 4, 2], ["", "", ""], &[4], &[], "character/test/vest.pac"),
        ];
        let glove = slot([11, 11, 3], ["", "", "metal"], &[3, 11], &[], "character/test/glove.pac");
        table_206(
            &[
                row(VEST as u64, "", rest("cd_test_vest", &vest)),
                row(GLOVE as u64, "", rest("cd_test_glove", std::slice::from_ref(&glove))),
                row(VEST as u64, "", rest("cd_test_repeat", std::slice::from_ref(&glove))),
            ],
            2,
            4,
        )
    }

    fn load((body, header): &(Vec<u8>, Vec<u8>)) -> (i32, *mut CrimsonPartPrefabDyeSlotInfoHandle) {
        let mut h = ptr::dangling_mut();
        let rc = unsafe {
            crimson_part_prefab_dye_slot_info_load_from_bytes(
                body.as_ptr(), body.len(), header.as_ptr(), header.len(), &mut h,
            )
        };
        (rc, h)
    }

    /// `(rc, value)` of a getter with a `u32` out-param that starts dirty.
    fn num(get: impl Fn(*mut u32) -> i32) -> (i32, u32) {
        let mut v = u32::MAX;
        let rc = get(&mut v);
        (rc, v)
    }

    /// `(rc, bytes)` of a 3-byte getter; the 4th byte must stay untouched.
    fn three(get: impl Fn(*mut u8) -> i32) -> (i32, [u8; 3]) {
        let mut v = [0xAAu8; 4];
        let rc = get(v.as_mut_ptr());
        assert_eq!(v[3], 0xAA);
        (rc, [v[0], v[1], v[2]])
    }

    #[test]
    fn rows_enumerate_in_table_order_and_a_repeated_key_keeps_its_first_row() {
        let (rc, h) = load(&table());
        assert_eq!(rc, error::OK);
        unsafe {
            assert_eq!(num(|o| crimson_part_prefab_dye_slot_info_entry_count(h, o)), (error::OK, 2));
            assert_eq!(num(|o| crimson_part_prefab_dye_slot_info_get_entry_key(h, 0, o)), (error::OK, VEST));
            assert_eq!(num(|o| crimson_part_prefab_dye_slot_info_get_entry_key(h, 1, o)), (error::OK, GLOVE));
            assert_eq!(num(|o| crimson_part_prefab_dye_slot_info_get_entry_key(h, 2, o)), (error::OUT_OF_RANGE, 0));
            let name = |k| text(|b, n, r| crimson_part_prefab_dye_slot_info_lookup_prefab_name(h, k, b, n, r));
            assert_eq!(name(VEST).as_deref(), Ok("cd_test_vest"));
            assert_eq!(name(GLOVE).as_deref(), Ok("cd_test_glove"));
            assert_eq!(name(6), Err(error::NOT_FOUND));
            let count = |k| num(|o| crimson_part_prefab_dye_slot_info_lookup_slot_count(h, k, o));
            assert_eq!([count(VEST), count(GLOVE)], [(error::OK, 2), (error::OK, 1)]);
            assert_eq!(count(6), (error::NOT_FOUND, 0));
            crimson_part_prefab_dye_slot_info_free(h);
        }
    }

    #[test]
    fn slot_strings_and_indices_read_per_slot() {
        let (_, h) = load(&table());
        unsafe {
            let mat = |k, s, m| {
                text(|b, n, r| crimson_part_prefab_dye_slot_info_lookup_slot_default_material(h, k, s, m, b, n, r))
            };
            assert_eq!([mat(VEST, 0, 0), mat(VEST, 0, 1), mat(VEST, 0, 2)], [Ok("cloth".into()), Ok("leather".into()), Ok("".into())]);
            assert_eq!(mat(VEST, 0, 3), Err(error::OUT_OF_RANGE));
            assert_eq!(mat(VEST, 2, 0), Err(error::OUT_OF_RANGE));
            assert_eq!(mat(6, 0, 0), Err(error::NOT_FOUND));

            let tail = |k, s| text(|b, n, r| crimson_part_prefab_dye_slot_info_lookup_slot_tail_name(h, k, s, b, n, r));
            assert_eq!(tail(VEST, 0).as_deref(), Ok("cd_test_vest_belt"));
            assert_eq!(tail(VEST, 1).as_deref(), Ok("character/test/vest.pac"));
            assert_eq!(tail(VEST, 2), Err(error::OUT_OF_RANGE));
            assert_eq!(tail(6, 0), Err(error::NOT_FOUND));

            let idx = |k, s| three(|o| crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices(h, k, s, o));
            assert_eq!(idx(VEST, 0), (error::OK, [0, 1, 0xFF]));
            assert_eq!(idx(VEST, 1), (error::OK, [4, 4, 2]));
            assert_eq!(idx(VEST, 2), (error::OUT_OF_RANGE, [0; 3]));
            assert_eq!(idx(6, 0), (error::NOT_FOUND, [0; 3]));
            crimson_part_prefab_dye_slot_info_free(h);
        }
    }

    /// The 3-byte getter shows the flags of dye slots 0 to 2 alone, so a slot
    /// that uses 3 and 11 reads all zero there. The channel flags, the bits
    /// and the 12-byte getter all see it.
    #[test]
    fn the_three_byte_mask_misses_what_the_other_mask_getters_show() {
        let (_, h) = load(&table());
        unsafe {
            let short = |k, s| three(|o| crimson_part_prefab_dye_slot_info_lookup_slot_mask(h, k, s, o));
            assert_eq!(short(VEST, 0), (error::OK, [0, 1, 0]));
            assert_eq!(short(GLOVE, 0), (error::OK, [0, 0, 0]));
            assert_eq!(short(GLOVE, 1), (error::OUT_OF_RANGE, [0; 3]));
            assert_eq!(short(6, 0), (error::NOT_FOUND, [0; 3]));

            let active = |k, s| three(|o| crimson_part_prefab_dye_slot_info_lookup_slot_active_channels(h, k, s, o));
            assert_eq!(active(GLOVE, 0), (error::OK, [1, 1, 1]));
            assert_eq!(active(VEST, 0), (error::OK, [0, 1, 0]));
            assert_eq!(active(VEST, 1), (error::OK, [1, 1, 0]));
            assert_eq!(active(VEST, 2), (error::OUT_OF_RANGE, [0; 3]));
            assert_eq!(active(6, 0), (error::NOT_FOUND, [0; 3]));

            let bits = |k, s| num(|o| crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits(h, k, s, o));
            assert_eq!(bits(GLOVE, 0), (error::OK, (1 << 3) | (1 << 11)));
            assert_eq!(bits(VEST, 1), (error::OK, 1 << 4));
            assert_eq!(bits(VEST, 2), (error::OUT_OF_RANGE, 0));
            assert_eq!(bits(6, 0), (error::NOT_FOUND, 0));

            let full = |k, s, buf: &mut [u8]| {
                let mut need = usize::MAX;
                let rc = crimson_part_prefab_dye_slot_info_lookup_slot_mask_full(
                    h, k, s, buf.as_mut_ptr(), buf.len(), &mut need,
                );
                (rc, need)
            };
            let mut buf = [0xAAu8; 13];
            assert_eq!(full(GLOVE, 0, &mut buf[..11]), (error::BUFFER_TOO_SMALL, 12));
            assert_eq!(buf, [0xAA; 13]);
            assert_eq!(full(GLOVE, 0, &mut buf), (error::OK, 12));
            assert_eq!(buf, [0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0xAA]);
            assert_eq!(full(GLOVE, 1, &mut buf), (error::OUT_OF_RANGE, 0));
            assert_eq!(full(6, 0, &mut buf), (error::NOT_FOUND, 0));
            crimson_part_prefab_dye_slot_info_free(h);
        }
    }

    #[test]
    fn prefab_level_lookups_union_slots_and_extra_layers() {
        let (_, h) = load(&table());
        unsafe {
            let bits = |k| num(|o| crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits(h, k, o));
            // Slot 0 enables 1, its layer 0, 1 and 9, slot 1 enables 4.
            assert_eq!(bits(VEST), (error::OK, 0b10_0001_0011));
            assert_eq!(bits(6), (error::NOT_FOUND, 0));

            let mat = |k, no| {
                text(|b, n, r| crimson_part_prefab_dye_slot_info_lookup_dye_slot_material(h, k, no, b, n, r))
            };
            assert_eq!(mat(VEST, 0).as_deref(), Ok("cloth"));
            assert_eq!(mat(VEST, 1).as_deref(), Ok("leather"));
            assert_eq!(mat(VEST, 4).as_deref(), Ok(""));
            assert_eq!(mat(VEST, 9), Err(error::OUT_OF_RANGE));
            // 256 does not wrap to dye slot 0.
            assert_eq!(mat(VEST, 256), Err(error::OUT_OF_RANGE));
            assert_eq!(mat(6, 0), Err(error::NOT_FOUND));
            crimson_part_prefab_dye_slot_info_free(h);
        }
    }

    #[test]
    fn extra_layer_getters_read_the_layer_and_check_every_index() {
        let (_, h) = load(&table());
        unsafe {
            let count = |k, s| num(|o| crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_count(h, k, s, o));
            assert_eq!([count(VEST, 0), count(VEST, 1)], [(error::OK, 1), (error::OK, 0)]);
            let mat = |k, s, l, m| {
                text(|b, n, r| {
                    crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_material(h, k, s, l, m, b, n, r)
                })
            };
            assert_eq!([mat(VEST, 0, 0, 0), mat(VEST, 0, 0, 1), mat(VEST, 0, 0, 2)], [Ok("silk".into()), Ok("".into()), Ok("metal".into())]);
            assert_eq!(mat(VEST, 0, 0, 3), Err(error::OUT_OF_RANGE));

            let bits = |k, s, l| {
                num(|o| crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_dye_slot_bits(h, k, s, l, o))
            };
            let short =
                |k, s, l| three(|o| crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask(h, k, s, l, o));
            let full = |k, s, l| {
                let (mut buf, mut need) = ([0xAAu8; 12], usize::MAX);
                let rc = crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full(
                    h, k, s, l, buf.as_mut_ptr(), buf.len(), &mut need,
                );
                (rc, need, buf)
            };
            let flag = |k, s, l| {
                let mut f = 0xAAu8;
                (crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_flag(h, k, s, l, &mut f), f)
            };
            assert_eq!(bits(VEST, 0, 0), (error::OK, 0b10_0000_0011));
            assert_eq!(short(VEST, 0, 0), (error::OK, [1, 1, 0]));
            assert_eq!(full(VEST, 0, 0), (error::OK, 12, [1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0]));
            assert_eq!(flag(VEST, 0, 0), (error::OK, 7));

            // An unknown key, a slot past the row, a layer past the slot.
            assert_eq!(count(6, 0), (error::NOT_FOUND, 0));
            assert_eq!(count(VEST, 2), (error::OUT_OF_RANGE, 0));
            for (k, s, l, rc) in [
                (6, 0, 0, error::NOT_FOUND),
                (VEST, 2, 0, error::OUT_OF_RANGE),
                (VEST, 0, 1, error::OUT_OF_RANGE),
                (VEST, 1, 0, error::OUT_OF_RANGE),
            ] {
                assert_eq!(mat(k, s, l, 0), Err(rc));
                assert_eq!(bits(k, s, l), (rc, 0));
                assert_eq!(short(k, s, l), (rc, [0; 3]));
                assert_eq!(full(k, s, l), (rc, 0, [0xAA; 12]));
                assert_eq!(flag(k, s, l), (rc, 0));
            }
            crimson_part_prefab_dye_slot_info_free(h);
        }
    }

    #[test]
    fn a_table_that_does_not_read_is_an_error_not_an_empty_handle() {
        // The layout before 2.06: a header without names.
        let old = table_legacy(&[row(1, "", rest("cd_test", &[slot([0; 3], [""; 3], &[], &[], "a.pac")]))], 2, 4);
        assert_eq!(load(&old), (error::BODY_PARSE, ptr::null_mut()));
        // A readable header over rows of another shape.
        let drifted = table_206(&[row(1, "", vec![9u8; 40])], 2, 4);
        assert_eq!(load(&drifted), (error::BODY_PARSE, ptr::null_mut()));
    }

    #[test]
    fn load_from_file_reads_the_pair_and_tells_bad_paths_apart() {
        let dir = tempfile::tempdir().unwrap();
        let (body, header) = table();
        let (bp, hp, junk) = (dir.path().join("t.body"), dir.path().join("t.header"), dir.path().join("junk"));
        std::fs::write(&bp, body).unwrap();
        std::fs::write(&hp, header).unwrap();
        std::fs::write(&junk, [0xFFu8; 9]).unwrap();
        let load = |b: &CString, hd: &CString| {
            let mut h = ptr::dangling_mut();
            let rc = unsafe { crimson_part_prefab_dye_slot_info_load_from_file(b.as_ptr(), hd.as_ptr(), &mut h) };
            (rc, h)
        };
        let (b, hd, missing) = (c_path(&bp), c_path(&hp), c_path(&dir.path().join("none")));
        let (rc, h) = load(&b, &hd);
        assert_eq!(rc, error::OK);
        assert_eq!(num(|o| unsafe { crimson_part_prefab_dye_slot_info_entry_count(h, o) }), (error::OK, 2));
        unsafe { crimson_part_prefab_dye_slot_info_free(h) };

        let null = ptr::null_mut();
        assert_eq!(load(&bad_path(), &hd), (error::INVALID_PATH, null));
        assert_eq!(load(&b, &bad_path()), (error::INVALID_PATH, null));
        assert_eq!(load(&missing, &hd), (error::IO, null));
        assert_eq!(load(&b, &missing), (error::IO, null));
        assert_eq!(load(&b, &c_path(&junk)), (error::BODY_PARSE, null));
        let mut h = ptr::null_mut();
        unsafe {
            assert_eq!(crimson_part_prefab_dye_slot_info_load_from_file(ptr::null(), hd.as_ptr(), &mut h), error::NULL_ARG);
            assert_eq!(crimson_part_prefab_dye_slot_info_load_from_file(b.as_ptr(), ptr::null(), &mut h), error::NULL_ARG);
            assert_eq!(crimson_part_prefab_dye_slot_info_load_from_file(b.as_ptr(), hd.as_ptr(), ptr::null_mut()), error::NULL_ARG);
        }
    }

    /// A null handle, a null out-param, and a null buffer with a length are
    /// all refused, on every getter.
    #[test]
    fn every_getter_refuses_null_pointers() {
        use super::{
            crimson_part_prefab_dye_slot_info_entry_count as entry_count,
            crimson_part_prefab_dye_slot_info_get_entry_key as entry_key,
            crimson_part_prefab_dye_slot_info_lookup_dye_slot_bits as prefab_bits,
            crimson_part_prefab_dye_slot_info_lookup_dye_slot_material as dye_material,
            crimson_part_prefab_dye_slot_info_lookup_prefab_name as prefab_name,
            crimson_part_prefab_dye_slot_info_lookup_slot_active_channels as active,
            crimson_part_prefab_dye_slot_info_lookup_slot_count as slot_count,
            crimson_part_prefab_dye_slot_info_lookup_slot_default_material as material,
            crimson_part_prefab_dye_slot_info_lookup_slot_dye_slot_bits as slot_bits,
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_count as layer_count,
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_dye_slot_bits as layer_bits,
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_flag as layer_flag,
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask as layer_mask,
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_mask_full as layer_mask_full,
            crimson_part_prefab_dye_slot_info_lookup_slot_extra_layer_material as layer_material,
            crimson_part_prefab_dye_slot_info_lookup_slot_mask as mask,
            crimson_part_prefab_dye_slot_info_lookup_slot_mask_full as mask_full,
            crimson_part_prefab_dye_slot_info_lookup_slot_mat_indices as mat_indices,
            crimson_part_prefab_dye_slot_info_lookup_slot_tail_name as tail,
        };
        let (_, live) = load(&table());
        let live = live.cast_const();
        let rc = unsafe {
            crimson_part_prefab_dye_slot_info_load_from_bytes(ptr::null(), 0, ptr::null(), 0, ptr::null_mut())
        };
        assert_eq!(rc, error::NULL_ARG);
        let (mut w, mut b, mut need) = (0u32, [0u8; 3], 0usize);
        let (nb, nw) = (ptr::null_mut::<u8>(), ptr::null_mut::<u32>());
        unsafe {
            for (h, o, w) in [(ptr::null(), b.as_mut_ptr(), &raw mut w), (live, nb, nw)] {
                let codes = [
                    entry_count(h, w),
                    entry_key(h, 0, w),
                    slot_count(h, VEST, w),
                    prefab_bits(h, VEST, w),
                    slot_bits(h, VEST, 0, w),
                    layer_count(h, VEST, 0, w),
                    layer_bits(h, VEST, 0, 0, w),
                    mat_indices(h, VEST, 0, o),
                    mask(h, VEST, 0, o),
                    active(h, VEST, 0, o),
                    layer_mask(h, VEST, 0, 0, o),
                    layer_flag(h, VEST, 0, 0, o),
                ];
                assert_eq!(codes, [error::NULL_ARG; 12]);
            }
            // The buffer getters: no handle, no `required`, a length without a buffer.
            for (h, len, r) in [(ptr::null(), 0, &raw mut need), (live, 0, ptr::null_mut()), (live, 8, &raw mut need)] {
                let codes = [
                    prefab_name(h, VEST, nb, len, r),
                    material(h, VEST, 0, 0, nb, len, r),
                    tail(h, VEST, 0, nb, len, r),
                    mask_full(h, VEST, 0, nb, len, r),
                    dye_material(h, VEST, 0, nb, len, r),
                    layer_material(h, VEST, 0, 0, 0, nb, len, r),
                    layer_mask_full(h, VEST, 0, 0, nb, len, r),
                ];
                assert_eq!(codes, [error::NULL_ARG; 7]);
            }
            crimson_part_prefab_dye_slot_info_free(live.cast_mut());
            crimson_part_prefab_dye_slot_info_free(ptr::null_mut());
        }
    }
}
