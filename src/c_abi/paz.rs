//! PAZ archive extraction — C ABI surface.
//!
//! Wraps [`crate::binary::paz::extract_file`] so native callers can
//! pull a single file out of a Crimson Desert PAZ archive group
//! without going through Python. [`crimson_paz_extract_file`] is
//! one-shot: it parses the PAMT, locates the requested file by directory + name,
//! decrypts (ChaCha20 when applicable), decompresses (LZ4 / zlib /
//! none), and writes the bytes back through the standard two-call
//! "query size, then fill buffer" pattern.
//!
//! Use case driving this: the C# editor wants to load PALOC
//! localization tables at startup. PALOC files in a Steam install
//! live at `<group>/<group>.paz` and are referenced by the group's
//! `0.pamt`. Once extracted, the bytes get fed straight into
//! [`super::paloc::crimson_paloc_load_from_bytes`].
//!
//! Partial-compression entries (`is_partial`) are supported, including the
//! per-mip variant the worldmap SDFs use (`crate::binary::paz`); a file the
//! decoder still cannot read surfaces as `BODY_PARSE`, the same code as any
//! other extraction failure.
//!
//! The free functions parse the PAMT on every call. For many files from
//! one group, [`crimson_paz_open`] parses it once and
//! [`crimson_paz_handle_extract_file`] / [`crimson_paz_handle_list_dir`]
//! work from the handle.
//!
//! Not exposed here: full PAMT enumeration across every directory in one
//! call. [`crimson_paz_list_dir`] covers per-directory listing — chain it
//! with the directory-name list a caller already has for a full walk.

use std::collections::HashMap;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::error;
use crate::binary::pamt::{PackMeta, ResolvedDirectory};
use crate::binary::paz;

/// NPC-portrait filename prefixes (lowercase ASCII), matched
/// case-insensitively by [`is_npc_portrait_name`]. Each prefix is one
/// bucket of the game's portrait taxonomy:
///
/// - `cd_portraitimage_character_` — named-NPC bucket of the older
///   installs; kept so those still list.
/// - `cd_portraitimage_chracter_` — named-NPC bucket of the newer
///   installs. The typo ("chracter") is shipped — Demian / Kliff /
///   Oongka all live under it. Keep both spellings.
/// - `cd_portraitimage_nhm_` — Hernandese NPCs (soldiers, sheriffs,
///   wandering mercenaries, tournament champions).
/// - `cd_portraitimage_nom_` — Omeyan NPCs (Tomaso soldiers,
///   mercenaries).
/// - `cd_portraitimage_muscan_` — One-off `muscan_boss` portrait.
/// - `cd_mercenary_portrait_` — Recruitable mercenary companions
///   (NPCs the player can hire).
///
/// Explicitly excluded — these are "portrait-like" but NOT NPC head-
/// shots, so they don't belong in this list: `cd_portraitimage_animal_`,
/// `cd_portraitimage_riding_`, `cd_portrait_petimage_`, `cd_portrait_wagon_`,
/// `cd_image_portrait_` (XML metadata), `cd_knowledgeimage_*`.
const NPC_PORTRAIT_PREFIXES: &[&str] = &[
    "cd_portraitimage_character_",
    "cd_portraitimage_chracter_",
    "cd_portraitimage_nhm_",
    "cd_portraitimage_nom_",
    "cd_portraitimage_muscan_",
    "cd_mercenary_portrait_",
];

/// Filter predicate for NPC portrait DDS entries.
///
/// Match rules: filename ends with `.dds` (case-insensitive) AND
/// begins with one of [`NPC_PORTRAIT_PREFIXES`] (case-insensitive).
/// The token between prefix and suffix must be non-empty — a bare
/// `<prefix>.dds` wouldn't resolve to anything useful and is rejected.
///
/// ASCII-only compares throughout — no UTF-8 lowercasing alloc.
/// Separable from the PAMT-scanning C ABI so the filter logic can
/// be unit-tested without a live game install.
fn is_npc_portrait_name(name: &str) -> bool {
    const SUFFIX: &str = ".dds";
    if !name
        .get(name.len().saturating_sub(SUFFIX.len())..)
        .is_some_and(|s| s.eq_ignore_ascii_case(SUFFIX))
    {
        return false;
    }
    for prefix in NPC_PORTRAIT_PREFIXES {
        // Require a non-empty token: name strictly longer than prefix + suffix.
        if name.len() <= prefix.len() + SUFFIX.len() {
            continue;
        }
        if name
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return true;
        }
    }
    false
}

/// Extract a single file from a Crimson Desert pack group.
///
/// `pamt_path` is the absolute path to `0.pamt` inside a group folder
/// (e.g. `D:\\…\\Crimson Desert\\0020\\0.pamt`). The `.paz` chunks are
/// expected to sit alongside it in the same parent directory.
/// `directory` is the in-archive directory path
/// (e.g. `gamedata/stringtable/binary__`); `file_name` is the leaf
/// (e.g. `localizationstring_eng.paloc`). All three are NUL-terminated
/// UTF-8 strings.
///
/// Two-call shape:
/// - First call with `out_buf = null, out_buf_len = 0` returns
///   `BUFFER_TOO_SMALL` and sets `*out_required` to the uncompressed
///   file size.
/// - Allocate, call again with that buffer to receive the bytes and
///   `OK`. `*out_required` is set to the bytes written.
///
/// Returns:
/// - `OK` on successful extraction.
/// - `BUFFER_TOO_SMALL` when `out_buf_len < required`. `*out_required`
///   carries the needed size.
/// - `NOT_FOUND` when `directory` or `file_name` isn't in the PAMT.
/// - `IO` when the PAMT can't be read from disk.
/// - `BODY_PARSE` when the PAMT bytes don't parse, or extraction fails
///   downstream: a missing or short `.paz`, bad checksum, unsupported
///   crypto, decompression error.
/// - `NULL_ARG` on any null pointer; `INVALID_PATH` on bad UTF-8.
///
/// # Safety
/// All four string pointers must be non-null and NUL-terminated UTF-8.
/// `out_required` must point at writable memory; `out_buf` may be null
/// iff `out_buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_extract_file(
    pamt_path: *const c_char,
    directory: *const c_char,
    file_name: *const c_char,
    out_buf: *mut u8,
    out_buf_len: usize,
    out_required: *mut usize,
) -> i32 {
    if pamt_path.is_null()
        || directory.is_null()
        || file_name.is_null()
        || out_required.is_null()
    {
        return error::NULL_ARG;
    }
    if out_buf.is_null() && out_buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe { *out_required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        // ── String inputs ───────────────────────────────────────────────
        let pamt_str = match unsafe { CStr::from_ptr(pamt_path) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };
        let dir_str = match unsafe { CStr::from_ptr(directory) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };
        let name_str = match unsafe { CStr::from_ptr(file_name) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };

        // ── Load + parse the PAMT ──────────────────────────────────────
        let pamt_bytes = match std::fs::read(pamt_str) {
            Ok(b) => b,
            Err(_) => return error::IO,
        };
        let pamt = match PackMeta::parse(&pamt_bytes, None) {
            Ok(p) => p,
            Err(_) => return error::BODY_PARSE,
        };

        // ── Resolve directory + file ───────────────────────────────────
        let Some(dir) = pamt.directories.iter().find(|d| d.path == dir_str) else {
            return error::NOT_FOUND;
        };
        let Some(file) = dir.files.iter().find(|f| f.name == name_str) else {
            return error::NOT_FOUND;
        };

        // The group directory hosts the .paz chunks; resolve it from the
        // PAMT file's parent.
        let group_dir = match Path::new(pamt_str).parent() {
            Some(p) => p.to_path_buf(),
            None => return error::INVALID_PATH,
        };

        // ── Extract (decrypt + decompress) ─────────────────────────────
        let extracted = match paz::extract_file(
            &group_dir,
            file,
            dir_str,
            &pamt.header.encrypt_info.encrypt_info,
        ) {
            Ok(b) => b,
            // An extract_file error means "couldn't get the bytes";
            // surface it as BODY_PARSE (the user-visible difference
            // between "missing crypto support" and "bad checksum" isn't
            // actionable at the editor level).
            Err(_) => return error::BODY_PARSE,
        };

        let needed = extracted.len();
        unsafe { *out_required = needed };
        if out_buf_len < needed {
            return error::BUFFER_TOO_SMALL;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(extracted.as_ptr(), out_buf, needed);
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// List every NPC portrait DDS file in a PAZ group's PAMT.
///
/// Background: Crimson Desert ships per-NPC portrait textures as DDS
/// files under `ui/texture/image/portraitimage/` (named-story NPCs,
/// anonymous Hernandese / Omeyan NPCs, boss portraits) plus
/// `ui/texture/image/portraitimage/` and adjacent folders for
/// recruitable mercenaries. The naming differs across patches — see
/// [`NPC_PORTRAIT_PREFIXES`] for the full per-bucket breakdown the
/// filter accepts.
///
/// `pamt_path` is the absolute path to `0.pamt` inside a group folder
/// (the portraits live under `0012/`). The function
/// filters by filename — not directory — so it tolerates Pearl Abyss
/// moving paths around in future patches. NUL-terminated UTF-8.
///
/// Non-NPC "portrait" assets — animal / riding / pet / wagon images,
/// knowledge thumbnails — are filtered out. See the prefix table for
/// the full exclusion list.
///
/// Output format: `<directory>/<filename>` strings concatenated
/// back-to-back, each followed by a single NUL byte. The caller walks
/// the buffer by stepping over each substring's terminating NUL until
/// `*out_required` bytes have been consumed. `*out_count` reports the
/// number of entries regardless of buffer size, so the caller can
/// pre-allocate a `Vec<String>` (or equivalent) before parsing.
///
/// Two-call shape (same as [`crimson_paz_extract_file`]):
/// - First call with `out_buf = null, out_buf_len = 0` returns
///   `BUFFER_TOO_SMALL` (or `OK` if the table has zero matches) and
///   populates `*out_required` and `*out_count`.
/// - Allocate `*out_required` bytes, call again. Returns `OK` on
///   success; `*out_required` is the bytes written (== total list size).
///
/// Returns:
/// - `OK` on success. When the PAMT contains zero portraits, both
///   `*out_required` and `*out_count` are 0 and the function returns
///   `OK` immediately (no `BUFFER_TOO_SMALL` round-trip needed).
/// - `BUFFER_TOO_SMALL` when there are matches but `out_buf_len <
///   *out_required`. The caller should re-allocate and retry.
/// - `IO` when the PAMT file can't be read from disk.
/// - `BODY_PARSE` when the PAMT bytes don't parse.
/// - `NULL_ARG` on any null pointer (including null `out_buf` with
///   non-zero `out_buf_len`); `INVALID_PATH` on bad UTF-8.
///
/// Note: this is a one-shot scan — each call reparses the PAMT. For
/// a large PAMT like 0012's that's fast (a few ms) but not free. Callers
/// that need repeated access should cache the returned list themselves.
///
/// # Safety
/// `pamt_path` must be non-null and NUL-terminated UTF-8.
/// `out_required` and `out_count` must point at writable memory.
/// `out_buf` may be null iff `out_buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_list_npc_portraits(
    pamt_path: *const c_char,
    out_buf: *mut u8,
    out_buf_len: usize,
    out_required: *mut usize,
    out_count: *mut u32,
) -> i32 {
    if pamt_path.is_null() || out_required.is_null() || out_count.is_null() {
        return error::NULL_ARG;
    }
    if out_buf.is_null() && out_buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe {
        *out_required = 0;
        *out_count = 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let pamt_str = match unsafe { CStr::from_ptr(pamt_path) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };

        let pamt_bytes = match std::fs::read(pamt_str) {
            Ok(b) => b,
            Err(_) => return error::IO,
        };
        let pamt = match PackMeta::parse(&pamt_bytes, None) {
            Ok(p) => p,
            Err(_) => return error::BODY_PARSE,
        };

        // Single pass: collect "<dir>/<name>" paths and tally bytes
        // needed. We materialise the Strings up front rather than
        // emitting straight into the caller's buffer because we need
        // to populate `*out_required` even when the buffer is too
        // small (or null on the sizing call).
        let mut entries: Vec<String> = Vec::new();
        let mut serialised_bytes: usize = 0;
        for dir in &pamt.directories {
            for f in &dir.files {
                if !is_npc_portrait_name(&f.name) {
                    continue;
                }
                // Empty directory path (root) shouldn't happen for
                // PAZ-packed assets, but if it ever does, omit the
                // leading slash so we don't emit "/name".
                let path = if dir.path.is_empty() {
                    f.name.clone()
                } else {
                    format!("{}/{}", dir.path, f.name)
                };
                serialised_bytes += path.len() + 1; // trailing NUL
                entries.push(path);
            }
        }

        unsafe {
            *out_count = entries.len() as u32;
            *out_required = serialised_bytes;
        }

        // Zero-match fast path: nothing to copy, signal OK directly
        // so a caller probing an empty group doesn't have to do the
        // BUFFER_TOO_SMALL round-trip.
        if serialised_bytes == 0 {
            return error::OK;
        }
        if out_buf_len < serialised_bytes {
            return error::BUFFER_TOO_SMALL;
        }

        let mut cursor: usize = 0;
        for path in &entries {
            unsafe {
                std::ptr::copy_nonoverlapping(path.as_ptr(), out_buf.add(cursor), path.len());
                *out_buf.add(cursor + path.len()) = 0;
            }
            cursor += path.len() + 1;
        }
        debug_assert_eq!(cursor, serialised_bytes);
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// One entry in the [`crimson_paz_list_dir`] result array — a single
/// file in a PAMT directory.
///
/// Layout is `repr(C)` and stable. Filenames are NUL-padded UTF-8 in
/// a fixed 256-byte buffer; the longest names seen in the PAMTs are
/// ~72 chars (the `worldmapimage_skill_knowledge_*` family in
/// `0012/`), so 256 is comfortable headroom. The `name_truncated`
/// flag (widened to u32 for layout) is set if the underlying PAMT
/// filename didn't fit so callers can detect breakage rather than
/// silently feeding a truncated path back to
/// [`crimson_paz_extract_file`].
///
/// | Offset | Field | Type | Purpose |
/// |---:|---|---|---|
/// |   0 | `name` | `[u8; 256]` | NUL-terminated UTF-8 filename, zero-padded |
/// | 256 | `compressed_size` | u32 | Bytes the file occupies inside the `.paz` chunk |
/// | 260 | `uncompressed_size` | u32 | Bytes after decompression — what `crimson_paz_extract_file` will return |
/// | 264 | `is_partial` | u32 | 1 if partial-compression layout (header(128) + LZ4-with-prefix-dict / identity); 0 otherwise |
/// | 268 | `name_truncated` | u32 | 1 if the source filename exceeded 256 bytes and was truncated to fit |
///
/// Total size: 272 bytes, 4-byte aligned. C# / C++ side can `Span<T>`
/// cast a fresh `byte[]` straight into a `CrimsonPazFileEntry[]`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CrimsonPazFileEntry {
    pub name: [u8; 256],
    pub compressed_size: u32,
    pub uncompressed_size: u32,
    pub is_partial: u32,
    pub name_truncated: u32,
}

// Sanity guard: size + layout are part of the C ABI surface.
const _: () = assert!(std::mem::size_of::<CrimsonPazFileEntry>() == 272);
const _: () = assert!(std::mem::align_of::<CrimsonPazFileEntry>() == 4);

/// Copy `name` into the fixed buffer, NUL-terminating + zero-padding
/// the trailing bytes. Returns `true` when truncation happened.
fn fill_name_buf(buf: &mut [u8; 256], name: &str) -> bool {
    let src = name.as_bytes();
    if src.len() < 256 {
        buf[..src.len()].copy_from_slice(src);
        buf[src.len()..].fill(0);
        false
    } else {
        // Reserve last byte for the NUL terminator. Truncation is
        // a real risk for callers — flag it.
        buf[..255].copy_from_slice(&src[..255]);
        buf[255] = 0;
        true
    }
}

/// List every file in a single PAMT directory, with the metadata a
/// caller needs to drive [`crimson_paz_extract_file`] (filename) and
/// pre-size its output buffer (uncompressed size). Built for the C#
/// editor's world-map basemap workflow:
///
/// 1. Call `crimson_paz_list_dir(pamt_path = "…/0015/0.pamt",
///    directory = "leveldata/rootlevel/terrain/color")` to enumerate
///    the terrain color tiles.
/// 2. For each entry, call `crimson_paz_extract_file` with
///    `(pamt_path, directory, entry.name)` to pull the DDS bytes.
/// 3. Decode + cache locally; composite client-side.
///
/// `pamt_path` is the absolute path to `0.pamt` inside a group folder
/// (e.g. `D:\\…\\Crimson Desert\\0015\\0.pamt`). `directory` is the
/// in-archive directory path (e.g. `leveldata/rootlevel/terrain/color`).
/// Both NUL-terminated UTF-8.
///
/// **Two-call shape** (record-array variant, same as
/// [`super::all_items::crimson_save_list_all_items`]):
///
/// - First call with `out_entries = null, capacity_entries = 0`
///   populates `*out_count_entries`. Returns `BUFFER_TOO_SMALL`
///   (unless the directory has zero files, in which case returns
///   `OK`).
/// - Allocate `*out_count_entries` records, call again. Returns `OK`
///   on success.
///
/// **Note**: each call re-parses the PAMT. Callers walking many
/// directories of one group use [`crimson_paz_handle_list_dir`] on a
/// [`crimson_paz_open`] handle instead.
///
/// Return codes:
/// - `OK` — list written. `*out_count_entries` is populated.
/// - `BUFFER_TOO_SMALL` — `capacity_entries < *out_count_entries`.
///   `*out_count_entries` is populated so the caller can allocate
///   and re-call.
/// - `NOT_FOUND` — `directory` isn't in the PAMT.
/// - `IO` — the PAMT file can't be read from disk.
/// - `BODY_PARSE` — the PAMT bytes don't parse.
/// - `NULL_ARG` — any required pointer is null (see Safety).
/// - `INVALID_PATH` — bad UTF-8 in `pamt_path` or `directory`.
///
/// # Safety
/// `pamt_path` and `directory` must be non-null and NUL-terminated
/// UTF-8. `out_count_entries` must point at writable memory.
/// `out_entries` may be null iff `capacity_entries == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_list_dir(
    pamt_path: *const c_char,
    directory: *const c_char,
    out_entries: *mut CrimsonPazFileEntry,
    capacity_entries: usize,
    out_count_entries: *mut usize,
) -> i32 {
    if pamt_path.is_null() || directory.is_null() || out_count_entries.is_null() {
        return error::NULL_ARG;
    }
    if out_entries.is_null() && capacity_entries != 0 {
        return error::NULL_ARG;
    }
    unsafe { *out_count_entries = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let pamt_str = match unsafe { CStr::from_ptr(pamt_path) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };
        let dir_str = match unsafe { CStr::from_ptr(directory) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };

        let pamt_bytes = match std::fs::read(pamt_str) {
            Ok(b) => b,
            Err(_) => return error::IO,
        };
        let pamt = match PackMeta::parse(&pamt_bytes, None) {
            Ok(p) => p,
            Err(_) => return error::BODY_PARSE,
        };

        let Some(dir) = pamt.directories.iter().find(|d| d.path == dir_str) else {
            return error::NOT_FOUND;
        };
        unsafe { write_dir_entries(dir, out_entries, capacity_entries, out_count_entries) }
    }))
    .unwrap_or(error::PANIC)
}

/// Write `dir`'s files into the caller's record array (the
/// [`crimson_paz_list_dir`] contract): the count always, the records when
/// they fit.
///
/// # Safety
/// `out_count_entries` must be writable; `out_entries` must be writable
/// for `capacity_entries` records, or null with `capacity_entries == 0`.
unsafe fn write_dir_entries(
    dir: &ResolvedDirectory,
    out_entries: *mut CrimsonPazFileEntry,
    capacity_entries: usize,
    out_count_entries: *mut usize,
) -> i32 {
    unsafe { *out_count_entries = dir.files.len() };
    if dir.files.is_empty() {
        return error::OK;
    }
    if capacity_entries < dir.files.len() {
        return error::BUFFER_TOO_SMALL;
    }
    for (idx, f) in dir.files.iter().enumerate() {
        let mut name = [0u8; 256];
        let truncated = fill_name_buf(&mut name, &f.name);
        let entry = CrimsonPazFileEntry {
            name,
            compressed_size: f.file.compressed_size,
            uncompressed_size: f.file.uncompressed_size,
            is_partial: u32::from(f.file.is_partial),
            name_truncated: u32::from(truncated),
        };
        unsafe { out_entries.add(idx).write(entry) };
    }
    error::OK
}

// ── Open PAMT handle ───────────────────────────────────────────────────────

/// A pack group's `0.pamt`, parsed once, for many extractions and listings.
///
/// The free functions above read and parse the PAMT on every call; a caller
/// pulling thousands of files from one group (the icons in `0012`) opens a
/// handle instead. The handle also keeps the file its last size query
/// extracted, so the two-call pattern decompresses each file once.
pub struct CrimsonPazHandle {
    group_dir: PathBuf,
    pamt: PackMeta,
    /// Directory path → index into `pamt.directories`; the first directory
    /// with a path wins, as in [`crimson_paz_extract_file`].
    dirs: HashMap<String, usize>,
    /// `(directory index, file index, bytes)` of the last extraction that
    /// did not fit the caller's buffer, taken by the call that fills it.
    pending: Mutex<Option<(usize, usize, Vec<u8>)>>,
}

impl CrimsonPazHandle {
    /// `(directory index, file index)` of a file, first match in each.
    fn locate(&self, dir: &str, name: &str) -> Option<(usize, usize)> {
        let &d = self.dirs.get(dir)?;
        let f = self.pamt.directories[d].files.iter().position(|f| f.name == name)?;
        Some((d, f))
    }
}

/// Open a pack group's `0.pamt` (same path rules as
/// [`crimson_paz_extract_file`]) and parse it once.
///
/// On `OK`, `*out_handle` owns the parsed manifest; extract with
/// [`crimson_paz_handle_extract_file`], list with
/// [`crimson_paz_handle_list_dir`], release with [`crimson_paz_close`].
/// The `.paz` chunks are opened per extraction, so the handle holds no file
/// open. Returns `IO` when the PAMT cannot be read, `BODY_PARSE` when it
/// does not parse, `INVALID_PATH` on bad UTF-8 or a path with no parent.
///
/// # Safety
/// `pamt_path` must be NUL-terminated UTF-8; `out_handle` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_open(
    pamt_path: *const c_char,
    out_handle: *mut *mut CrimsonPazHandle,
) -> i32 {
    if pamt_path.is_null() || out_handle.is_null() {
        return error::NULL_ARG;
    }
    unsafe { *out_handle = std::ptr::null_mut() };
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(pamt_str) = unsafe { CStr::from_ptr(pamt_path) }.to_str() else {
            return error::INVALID_PATH;
        };
        let Some(group_dir) = Path::new(pamt_str).parent().map(Path::to_path_buf) else {
            return error::INVALID_PATH;
        };
        let Ok(pamt_bytes) = std::fs::read(pamt_str) else {
            return error::IO;
        };
        let Ok(pamt) = PackMeta::parse(&pamt_bytes, None) else {
            return error::BODY_PARSE;
        };
        let mut dirs = HashMap::with_capacity(pamt.directories.len());
        for (i, d) in pamt.directories.iter().enumerate() {
            dirs.entry(d.path.clone()).or_insert(i);
        }
        let handle = CrimsonPazHandle { group_dir, pamt, dirs, pending: Mutex::new(None) };
        unsafe { *out_handle = Box::into_raw(Box::new(handle)) };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Release a handle from [`crimson_paz_open`]. Null is a no-op.
///
/// # Safety
/// `handle` must be null or a live handle from [`crimson_paz_open`], not
/// used again after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_close(handle: *mut CrimsonPazHandle) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

/// Extract one file through an open handle: [`crimson_paz_extract_file`]
/// without reading or parsing the PAMT again.
///
/// Same two-call shape and return codes as [`crimson_paz_extract_file`]
/// (`NOT_FOUND` for a directory or file the manifest lacks, `BODY_PARSE`
/// when the bytes cannot be extracted), minus `IO`. A size query that
/// returns `BUFFER_TOO_SMALL` keeps the extracted bytes on the handle, and
/// the next call for the same file copies them instead of decompressing
/// again. Calls from several threads are safe; each holds the handle's lock
/// only to take or leave those bytes.
///
/// # Safety
/// `handle` must be live. `directory` and `file_name` must be
/// NUL-terminated UTF-8; `out_required` must be writable; `out_buf` may be
/// null iff `out_buf_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_handle_extract_file(
    handle: *const CrimsonPazHandle,
    directory: *const c_char,
    file_name: *const c_char,
    out_buf: *mut u8,
    out_buf_len: usize,
    out_required: *mut usize,
) -> i32 {
    if handle.is_null() || directory.is_null() || file_name.is_null() || out_required.is_null() {
        return error::NULL_ARG;
    }
    if out_buf.is_null() && out_buf_len != 0 {
        return error::NULL_ARG;
    }
    unsafe { *out_required = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let (Ok(dir_str), Ok(name_str)) = (
            unsafe { CStr::from_ptr(directory) }.to_str(),
            unsafe { CStr::from_ptr(file_name) }.to_str(),
        ) else {
            return error::INVALID_PATH;
        };
        let Some((d, f)) = h.locate(dir_str, name_str) else {
            return error::NOT_FOUND;
        };
        let pending = {
            let mut slot = h.pending.lock().unwrap_or_else(|e| e.into_inner());
            match slot.take() {
                Some((pd, pf, bytes)) if (pd, pf) == (d, f) => Some(bytes),
                other => {
                    *slot = other;
                    None
                }
            }
        };
        let bytes = match pending {
            Some(b) => b,
            None => {
                let dir = &h.pamt.directories[d];
                match paz::extract_file(
                    &h.group_dir,
                    &dir.files[f],
                    &dir.path,
                    &h.pamt.header.encrypt_info.encrypt_info,
                ) {
                    Ok(b) => b,
                    Err(_) => return error::BODY_PARSE,
                }
            }
        };
        let needed = bytes.len();
        unsafe { *out_required = needed };
        if out_buf_len < needed {
            *h.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((d, f, bytes));
            return error::BUFFER_TOO_SMALL;
        }
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, needed) };
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// List one directory through an open handle: [`crimson_paz_list_dir`]
/// without reading or parsing the PAMT again. Same record layout, two-call
/// shape and return codes, minus `IO`.
///
/// # Safety
/// `handle` must be live; `directory` must be NUL-terminated UTF-8;
/// `out_count_entries` must be writable; `out_entries` may be null iff
/// `capacity_entries == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paz_handle_list_dir(
    handle: *const CrimsonPazHandle,
    directory: *const c_char,
    out_entries: *mut CrimsonPazFileEntry,
    capacity_entries: usize,
    out_count_entries: *mut usize,
) -> i32 {
    if handle.is_null() || directory.is_null() || out_count_entries.is_null() {
        return error::NULL_ARG;
    }
    if out_entries.is_null() && capacity_entries != 0 {
        return error::NULL_ARG;
    }
    unsafe { *out_count_entries = 0 };
    catch_unwind(AssertUnwindSafe(|| {
        let h = unsafe { &*handle };
        let Ok(dir_str) = unsafe { CStr::from_ptr(directory) }.to_str() else {
            return error::INVALID_PATH;
        };
        let Some(&d) = h.dirs.get(dir_str) else {
            return error::NOT_FOUND;
        };
        unsafe {
            write_dir_entries(&h.pamt.directories[d], out_entries, capacity_entries, out_count_entries)
        }
    }))
    .unwrap_or(error::PANIC)
}

#[cfg(test)]
mod tests {
    //! Live-install integration tests. Skip cleanly when the Steam
    //! install isn't present (same pattern as `test_paloc_parse` in
    //! lib.rs).

    use crate::binary::gamedata_layout;
    use super::*;
    use std::ffi::CString;
    use std::path::PathBuf;
    use std::ptr;

    fn find_pamt() -> Option<PathBuf> {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        // Group 0020 hosts the English PALOC.
        let p = game_root.join("0020").join("0.pamt");
        p.is_file().then_some(p)
    }

    /// Two-call extraction helper — returns the file's bytes (sans
    /// trailing buffer slack).
    fn extract_via_abi(pamt: &CStr, dir: &CStr, name: &CStr) -> Result<Vec<u8>, i32> {
        let mut needed: usize = 0;
        let rc = unsafe {
            crimson_paz_extract_file(
                pamt.as_ptr(),
                dir.as_ptr(),
                name.as_ptr(),
                ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        if rc == error::NOT_FOUND
            || rc == error::IO
            || rc == error::BODY_PARSE
        {
            return Err(rc);
        }
        assert_eq!(rc, error::BUFFER_TOO_SMALL, "first call should query size");
        let mut buf = vec![0u8; needed];
        let rc = unsafe {
            crimson_paz_extract_file(
                pamt.as_ptr(),
                dir.as_ptr(),
                name.as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut needed,
            )
        };
        if rc != error::OK {
            return Err(rc);
        }
        buf.truncate(needed);
        Ok(buf)
    }

    #[test]
    fn c_abi_paz_extract_eng_paloc() {
        let Some(pamt_path) = find_pamt() else {
            eprintln!("skipping c_abi_paz_extract_eng_paloc: no 0020/0.pamt in game install");
            return;
        };
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        // One blob per language through 2.00, per-namespace files from
        // 2.01 on. Extract whatever the install ships and sum —
        // the whole-language total is what the >10k assertion is about.
        let Some((dir_path, names)) = gamedata_layout::paloc_files("0020", "eng") else {
            panic!("no English paloc in 0020/0.pamt");
        };
        let dir = CString::new(dir_path).unwrap();

        let mut total: u32 = 0;
        for file_name in &names {
            let name = CString::new(file_name.as_str()).unwrap();
            let bytes = extract_via_abi(&pamt, &dir, &name).unwrap_or_else(|rc| {
                panic!("{file_name} must extract cleanly from 0020/0.pamt (rc={rc})")
            });

            // Sanity: the extracted bytes should parse as a real PALOC.
            // Use the C ABI loader to prove the extract → load round-trip
            // works without going through any Rust-only API.
            let mut handle: *mut super::super::paloc::CrimsonPalocHandle = ptr::null_mut();
            let rc = unsafe {
                super::super::paloc::crimson_paloc_load_from_bytes(
                    bytes.as_ptr(),
                    bytes.len(),
                    &mut handle,
                )
            };
            assert_eq!(rc, error::OK, "extracted PALOC {file_name} must parse");
            assert!(!handle.is_null());

            let mut count: u32 = 0;
            assert_eq!(
                unsafe { super::super::paloc::crimson_paloc_entry_count(handle, &mut count) },
                error::OK
            );
            total += count;

            unsafe { super::super::paloc::crimson_paloc_free(handle) };
        }

        assert!(
            total > 10_000,
            "English PALOC should have >10k entries across {} file(s), got {total}",
            names.len()
        );
    }

    #[test]
    fn c_abi_paz_extract_not_found_directory() {
        let Some(pamt_path) = find_pamt() else {
            return;
        };
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let dir = CString::new("not/a/real/directory").unwrap();
        let name = CString::new("anything.bin").unwrap();
        let err = extract_via_abi(&pamt, &dir, &name).unwrap_err();
        assert_eq!(err, error::NOT_FOUND);
    }

    #[test]
    fn c_abi_paz_extract_not_found_file_in_real_dir() {
        let Some(pamt_path) = find_pamt() else {
            return;
        };
        let pamt = CString::new(pamt_path.to_str().unwrap()).unwrap();
        // Real directory, nonsensical file name.
        let dir = CString::new("gamedata/stringtable/binary__").unwrap();
        let name = CString::new("nonexistent_xyzzy_42.paloc").unwrap();
        let err = extract_via_abi(&pamt, &dir, &name).unwrap_err();
        assert_eq!(err, error::NOT_FOUND);
    }

    #[test]
    fn c_abi_paz_extract_bad_pamt_path_returns_io() {
        let pamt = CString::new("Z:\\definitely\\does\\not\\exist\\0.pamt").unwrap();
        let dir = CString::new("x").unwrap();
        let name = CString::new("y").unwrap();
        let mut needed: usize = 0;
        let rc = unsafe {
            crimson_paz_extract_file(
                pamt.as_ptr(),
                dir.as_ptr(),
                name.as_ptr(),
                ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        assert_eq!(rc, error::IO);
    }

    /// End-to-end check that the C ABI extracts partial-compressed
    /// icons (the bulk of `0012/ui/texture/icon/`). Picks one of the
    /// LZ4-compressed entries (so we exercise the prefix-dict decoder,
    /// not just the identity case) and validates the standard DDS magic.
    #[test]
    fn c_abi_paz_extract_partial_dds_icon() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0012").join("0.pamt");
        if !pamt_path.is_file() {
            eprintln!(
                "skipping c_abi_paz_extract_partial_dds_icon: no {}",
                pamt_path.display()
            );
            return;
        }
        // Pick a partial DDS where compressed_size < uncompressed_size
        // (real LZ4 work, not the identity fast path). Use a font atlas
        // from 0012/ui/fonts/imagefont/ — the entries there are partial
        // compressed and small enough to keep the test quick.
        let pamt_bytes = std::fs::read(&pamt_path).expect("read 0.pamt");
        let pamt = PackMeta::parse(&pamt_bytes, None).expect("parse 0.pamt");
        let mut pick: Option<(String, String, u32, u32)> = None;
        for d in &pamt.directories {
            if d.path != "ui/fonts/imagefont" {
                continue;
            }
            for f in &d.files {
                if !f.file.is_partial {
                    continue;
                }
                if !f.name.to_ascii_lowercase().ends_with(".dds") {
                    continue;
                }
                if f.file.compressed_size >= f.file.uncompressed_size {
                    continue;
                }
                pick = Some((
                    d.path.clone(),
                    f.name.clone(),
                    f.file.compressed_size,
                    f.file.uncompressed_size,
                ));
                break;
            }
            if pick.is_some() {
                break;
            }
        }
        let Some((dir_str, name_str, c_size, u_size)) = pick else {
            eprintln!("skipping: no LZ4-compressed partial DDS found under ui/fonts/imagefont");
            return;
        };
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let dir_c = CString::new(dir_str.clone()).unwrap();
        let name_c = CString::new(name_str.clone()).unwrap();
        let bytes = extract_via_abi(&pamt_c, &dir_c, &name_c).unwrap_or_else(|rc| {
            panic!(
                "extract failed for {}/{} (c={}, u={}): rc={}",
                dir_str, name_str, c_size, u_size, rc
            )
        });
        assert_eq!(
            bytes.len(),
            u_size as usize,
            "extracted size must match PAMT uncompressed_size"
        );
        assert_eq!(
            &bytes[..4],
            b"DDS ",
            "partial-compressed icon must round-trip to a valid DDS"
        );
    }

    // ── Portrait listing ───────────────────────────────────────────────

    #[test]
    fn portrait_filter_matches_expected() {
        // Each recognised prefix (real filenames from the 0012 PAMT).
        assert!(is_npc_portrait_name("cd_portraitimage_chracter_demian.dds"));
        assert!(is_npc_portrait_name("cd_portraitimage_chracter_kliff.dds"));
        assert!(is_npc_portrait_name(
            "cd_portraitimage_nhm_hernand_soldiers_onehandbow_53219.dds"
        ));
        assert!(is_npc_portrait_name(
            "cd_portraitimage_nom_tomaso_soldiers_dualdagger_53778.dds"
        ));
        assert!(is_npc_portrait_name("cd_portraitimage_muscan_boss.dds"));
        assert!(is_npc_portrait_name("cd_mercenary_portrait_54632.dds"));
        // The older installs' spelling is accepted too.
        assert!(is_npc_portrait_name("cd_portraitimage_character_ogre_xxx.dds"));

        // Case insensitivity — both prefix and suffix.
        assert!(is_npc_portrait_name("CD_PortraitImage_NHM_TEST_01.DDS"));
        assert!(is_npc_portrait_name("CD_Mercenary_Portrait_HERO_01.DDS"));

        // ── Explicitly excluded non-NPC "portrait-like" assets ──
        assert!(!is_npc_portrait_name("cd_portraitimage_animal_wolf_01.dds"));
        assert!(!is_npc_portrait_name("cd_portraitimage_riding_horse_01.dds"));
        assert!(!is_npc_portrait_name("cd_portrait_petimage_falcon.dds"));
        assert!(!is_npc_portrait_name("cd_portrait_wagon_01.dds"));
        assert!(!is_npc_portrait_name("cd_image_portrait_meta.dds"));
        assert!(!is_npc_portrait_name(
            "cd_knowledgeimage_knowledge_world.dds"
        ));

        // Unrelated UI assets.
        assert!(!is_npc_portrait_name("cd_iteminfo_potion.dds"));
        assert!(!is_npc_portrait_name("ItemIcon_sword.dds"));

        // Right prefix, wrong suffix.
        assert!(!is_npc_portrait_name("cd_portraitimage_nhm_token.png"));
        assert!(!is_npc_portrait_name("cd_mercenary_portrait_token.png"));

        // Empty stem ("<prefix>.dds") is rejected — no resolvable token.
        for prefix in NPC_PORTRAIT_PREFIXES {
            let name = format!("{prefix}.dds");
            assert!(
                !is_npc_portrait_name(&name),
                "empty-stem name {name} must be rejected"
            );
        }

        // Degenerate inputs.
        assert!(!is_npc_portrait_name(""));
        assert!(!is_npc_portrait_name(".dds"));
    }

    /// Two-call helper for `crimson_paz_list_npc_portraits`.
    /// Returns the parsed `Vec<String>` plus the raw count the function
    /// reports, so tests can assert they agree.
    fn list_portraits_via_abi(pamt: &CStr) -> Result<(Vec<String>, u32), i32> {
        let mut required: usize = 0;
        let mut count: u32 = 0;
        let rc = unsafe {
            crimson_paz_list_npc_portraits(
                pamt.as_ptr(),
                ptr::null_mut(),
                0,
                &mut required,
                &mut count,
            )
        };
        // Zero matches: function short-circuits to OK on the first call.
        if rc == error::OK {
            return Ok((Vec::new(), count));
        }
        if rc != error::BUFFER_TOO_SMALL {
            return Err(rc);
        }
        let mut buf = vec![0u8; required];
        let rc = unsafe {
            crimson_paz_list_npc_portraits(
                pamt.as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
                &mut count,
            )
        };
        if rc != error::OK {
            return Err(rc);
        }
        // Parse the NUL-terminated list back into Strings.
        let mut entries = Vec::with_capacity(count as usize);
        let mut start = 0usize;
        for (i, b) in buf[..required].iter().enumerate() {
            if *b == 0 {
                entries.push(std::str::from_utf8(&buf[start..i]).unwrap().to_string());
                start = i + 1;
            }
        }
        assert_eq!(start, required, "buffer must end exactly on a NUL");
        assert_eq!(entries.len() as u32, count, "parsed entries must match count");
        Ok((entries, count))
    }

    /// Live-install probe: 0012/0.pamt should expose >100 NPC portrait
    /// DDS entries. Verifies the listing shape end-to-end and that at
    /// least one entry round-trips through `crimson_paz_extract_file`
    /// to a valid DDS (or surfaces `BODY_PARSE` cleanly — a
    /// partial-compression variant the decoder cannot read is a
    /// limitation, not a listing bug).
    #[test]
    fn c_abi_paz_list_npc_portraits_live() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0012").join("0.pamt");
        if !pamt_path.is_file() {
            eprintln!(
                "skipping c_abi_paz_list_character_portraits_live: no {}",
                pamt_path.display()
            );
            return;
        }
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let (entries, count) = list_portraits_via_abi(&pamt_c)
            .expect("listing must succeed on a real 0012/0.pamt");
        assert_eq!(entries.len() as u32, count);
        assert!(
            count >= 100,
            "0012 in 1.06+ must contain at least ~100 NPC portrait DDS entries, got {count}"
        );

        // Every reported entry must obey the filter contract: filename
        // (last path segment) matches one of the recognised NPC prefixes
        // and ends with .dds.
        for path in &entries {
            let (_, file) = path
                .rsplit_once('/')
                .unwrap_or((path.as_str(), path.as_str()));
            assert!(
                is_npc_portrait_name(file),
                "listed entry {path} fails the NPC portrait filter"
            );
        }

        // Probe extraction on the first entry. We don't *require* it to
        // succeed: a partial-compression variant the decoder cannot
        // read surfaces as BODY_PARSE. We DO require it to surface as
        // one of {OK, BODY_PARSE} — never as IO or NOT_FOUND (which
        // would mean the listing emitted a fake path).
        let probe = &entries[0];
        let (dir_str, name_str) = probe
            .rsplit_once('/')
            .expect("listed entry should be <dir>/<file>");
        let dir_c = CString::new(dir_str).unwrap();
        let name_c = CString::new(name_str).unwrap();
        match extract_via_abi(&pamt_c, &dir_c, &name_c) {
            Ok(bytes) => {
                assert_eq!(
                    &bytes[..4],
                    b"DDS ",
                    "extracted portrait {probe} must be a valid DDS"
                );
            }
            Err(rc) => {
                assert_eq!(
                    rc, error::BODY_PARSE,
                    "extraction of listed portrait {probe} should be OK or BODY_PARSE, got rc={rc}"
                );
                eprintln!(
                    "note: portrait {probe} hit BODY_PARSE — likely the chunked partial-compression variant"
                );
            }
        }
    }

    /// Cross-version probe: scan every group in the live install for
    /// any filename containing "portrait" / "face" / "headicon", then
    /// bucket the hits by (directory, three-segment prefix) so we can
    /// see at a glance whether Pearl Abyss has reorganised NPC asset
    /// naming. Used as the "On a new game patch" diagnostic referenced
    /// by `scripts/CLAUDE.md` — run with `--nocapture` and compare
    /// against the taxonomy in [`NPC_PORTRAIT_PREFIXES`].
    ///
    /// `#[ignore]` so it doesn't run in the default test suite — this
    /// is investigative tooling, not a regression gate.
    #[test]
    #[ignore = "investigation only — run with --nocapture when probing a new game version"]
    fn _scan_all_groups_for_portrait_like_names() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let entries = match std::fs::read_dir(&game_root) {
            Ok(e) => e,
            Err(_) => {
                eprintln!("skipping: no {}", game_root.display());
                return;
            }
        };
        let mut groups: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            // Match `NNNN` group directories.
            if name.len() == 4 && name.chars().all(|c| c.is_ascii_digit()) {
                groups.push(name);
            }
        }
        groups.sort();
        for group in &groups {
            let pamt_path = game_root.join(group).join("0.pamt");
            if !pamt_path.is_file() {
                continue;
            }
            let Ok(bytes) = std::fs::read(&pamt_path) else { continue };
            let Ok(pamt) = PackMeta::parse(&bytes, None) else {
                eprintln!("group {group}: PAMT parse failed");
                continue;
            };
            let mut hits: Vec<(String, String)> = Vec::new();
            for d in &pamt.directories {
                for f in &d.files {
                    let lower = f.name.to_ascii_lowercase();
                    if lower.contains("portrait")
                        || lower.contains("npcface")
                        || lower.contains("npc_face")
                        || lower.contains("characterface")
                        || lower.contains("character_face")
                        || lower.contains("headicon")
                    {
                        hits.push((d.path.clone(), f.name.clone()));
                    }
                }
            }
            if !hits.is_empty() {
                eprintln!("group {group}: {} portrait-like hit(s)", hits.len());
                // Bucket by (directory, three-segment prefix) so we
                // see distinct naming conventions, not one line per
                // file. E.g. "cd_portraitimage_nhm" or
                // "cd_mercenary_portrait".
                use std::collections::BTreeMap;
                let mut buckets: BTreeMap<(String, String), usize> = BTreeMap::new();
                for (d, n) in &hits {
                    let token: String = n.split('_').take(3).collect::<Vec<_>>().join("_");
                    *buckets.entry((d.clone(), token)).or_insert(0) += 1;
                }
                for ((d, token), count) in &buckets {
                    eprintln!("    [{count:>4}]  {d}/{token}_*");
                }
            }
        }
    }

    #[test]
    fn c_abi_paz_list_npc_portraits_bad_path_returns_io() {
        let pamt = CString::new("Z:\\definitely\\does\\not\\exist\\0.pamt").unwrap();
        let mut required: usize = 0;
        let mut count: u32 = 0;
        let rc = unsafe {
            crimson_paz_list_npc_portraits(
                pamt.as_ptr(),
                ptr::null_mut(),
                0,
                &mut required,
                &mut count,
            )
        };
        assert_eq!(rc, error::IO);
        assert_eq!(required, 0);
        assert_eq!(count, 0);
    }

    #[test]
    fn c_abi_paz_list_npc_portraits_null_args() {
        let pamt = CString::new("anything").unwrap();
        let mut required: usize = 0;
        let mut count: u32 = 0;

        // Each required pointer in turn must trigger NULL_ARG.
        for case in 0..3 {
            let rc = unsafe {
                crimson_paz_list_npc_portraits(
                    if case == 0 { ptr::null() } else { pamt.as_ptr() },
                    ptr::null_mut(),
                    0,
                    if case == 1 { ptr::null_mut() } else { &mut required },
                    if case == 2 { ptr::null_mut() } else { &mut count },
                )
            };
            assert_eq!(rc, error::NULL_ARG, "case {case} must be NULL_ARG");
        }

        // Null buffer with non-zero length is NULL_ARG.
        let rc = unsafe {
            crimson_paz_list_npc_portraits(
                pamt.as_ptr(),
                ptr::null_mut(),
                64,
                &mut required,
                &mut count,
            )
        };
        assert_eq!(rc, error::NULL_ARG);
    }

    // ── List-directory tests ───────────────────────────────────────────

    #[test]
    fn list_dir_record_layout_is_stable() {
        // Size + alignment are part of the C ABI surface.
        assert_eq!(std::mem::size_of::<CrimsonPazFileEntry>(), 272);
        assert_eq!(std::mem::align_of::<CrimsonPazFileEntry>(), 4);

        let e = CrimsonPazFileEntry {
            name: [0u8; 256], compressed_size: 0, uncompressed_size: 0,
            is_partial: 0, name_truncated: 0,
        };
        let base = (&e as *const CrimsonPazFileEntry).addr();
        let off_u8 = |p: *const u8| (p as usize) - base;
        let off_u32 = |p: *const u32| (p as usize) - base;
        assert_eq!(off_u8(e.name.as_ptr()),       0);
        assert_eq!(off_u32(&e.compressed_size),   256);
        assert_eq!(off_u32(&e.uncompressed_size), 260);
        assert_eq!(off_u32(&e.is_partial),        264);
        assert_eq!(off_u32(&e.name_truncated),    268);
    }

    #[test]
    fn fill_name_buf_normal_case() {
        let mut buf = [0xFFu8; 256];
        let truncated = fill_name_buf(&mut buf, "terrain_-5_-5_color_c.dds");
        assert!(!truncated);
        // Bytes 0..25 are the filename; byte 25 onwards are zero.
        assert_eq!(&buf[..25], b"terrain_-5_-5_color_c.dds");
        for b in &buf[25..] {
            assert_eq!(*b, 0, "trailing bytes must be zero-padded");
        }
    }

    #[test]
    fn fill_name_buf_truncation() {
        let long = "x".repeat(300);
        let mut buf = [0u8; 256];
        let truncated = fill_name_buf(&mut buf, &long);
        assert!(truncated);
        // First 255 bytes are 'x'; byte 255 is the NUL terminator.
        assert_eq!(&buf[..255], &[b'x'; 255]);
        assert_eq!(buf[255], 0);
    }

    /// Two-call helper for [`crimson_paz_list_dir`].
    fn list_dir_via_abi(
        pamt: &CStr,
        dir: &CStr,
    ) -> Result<Vec<CrimsonPazFileEntry>, i32> {
        let mut count: usize = 0;
        let rc = unsafe {
            crimson_paz_list_dir(pamt.as_ptr(), dir.as_ptr(), ptr::null_mut(), 0, &mut count)
        };
        if rc == error::OK && count == 0 {
            return Ok(Vec::new());
        }
        if rc != error::BUFFER_TOO_SMALL {
            return Err(rc);
        }
        let mut entries = vec![CrimsonPazFileEntry {
            name: [0u8; 256], compressed_size: 0, uncompressed_size: 0,
            is_partial: 0, name_truncated: 0,
        }; count];
        let rc = unsafe {
            crimson_paz_list_dir(
                pamt.as_ptr(), dir.as_ptr(),
                entries.as_mut_ptr(), entries.len(),
                &mut count,
            )
        };
        if rc != error::OK {
            return Err(rc);
        }
        entries.truncate(count);
        Ok(entries)
    }

    fn entry_name(e: &CrimsonPazFileEntry) -> &str {
        let len = e.name.iter().position(|&b| b == 0).unwrap_or(e.name.len());
        std::str::from_utf8(&e.name[..len]).unwrap()
    }

    /// Live: the 0015 terrain color directory holds the world-map
    /// basemap working set (at least 700 tiles). Pins the tile naming
    /// and that the dominant uncompressed tile size is 174,904 bytes.
    #[test]
    fn c_abi_paz_list_dir_terrain_color_live() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0015").join("0.pamt");
        if !pamt_path.is_file() {
            eprintln!("skipping: no {}", pamt_path.display());
            return;
        }
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let dir_c = CString::new("leveldata/rootlevel/terrain/color").unwrap();
        let entries = list_dir_via_abi(&pamt_c, &dir_c).expect("list must succeed");
        eprintln!("0015 terrain/color count = {}", entries.len());
        assert!(
            entries.len() >= 700,
            "expected ~785 color tiles, got {}", entries.len(),
        );
        // Every tile name should match `terrain_X_Y_color_c.dds`. Size
        // varies across tiles: the dominant case is 174,904 bytes
        // (matches our 512×512 BC1 estimate) but some edge / corner
        // tiles are smaller (e.g. terrain_-1_19_color_c.dds = 43,832 B).
        // Asserting "plausible DDS size" rather than a hard equality.
        let mut size_hist: std::collections::BTreeMap<u32, u32> = Default::default();
        for e in &entries {
            assert_eq!(e.name_truncated, 0, "name truncated unexpectedly");
            assert!(
                e.uncompressed_size > 1024,
                "tile {} only {} bytes — suspicious",
                entry_name(e), e.uncompressed_size,
            );
            *size_hist.entry(e.uncompressed_size).or_insert(0) += 1;
            let n = entry_name(e);
            assert!(n.starts_with("terrain_"), "weird name: {n}");
            assert!(n.ends_with("_color_c.dds"), "weird name: {n}");
        }
        eprintln!("size histogram:");
        for (size, count) in &size_hist {
            eprintln!("  {size} B: {count} tiles");
        }
        // Dominant size should be 174904 (BC1 512² + headers + mips).
        let dominant = size_hist.iter().max_by_key(|(_, c)| *c).unwrap();
        assert_eq!(
            *dominant.0, 174904,
            "expected the dominant tile size to be 174904 B (BC1 512²)",
        );
    }

    /// End-to-end pinning: list a directory, extract the first entry,
    /// verify the DDS magic + size matches what list_dir reported.
    /// Proves the round-trip C# editors will use.
    #[test]
    fn c_abi_paz_list_dir_then_extract_global_colormap() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0015").join("0.pamt");
        if !pamt_path.is_file() {
            eprintln!("skipping: no {}", pamt_path.display());
            return;
        }
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let dir_c = CString::new("leveldata/rootlevel/terrain/global").unwrap();
        let entries = list_dir_via_abi(&pamt_c, &dir_c).expect("list");
        // global_colormap.dds plus the region/tint maps.
        assert!(entries.len() >= 4, "expected ≥4 global terrain files, got {}", entries.len());
        let colormap = entries.iter()
            .find(|e| entry_name(e) == "global_colormap.dds")
            .expect("global_colormap.dds must be listed");
        assert_eq!(colormap.uncompressed_size, 5_592_560);

        // Round-trip: feed list_dir's reported name back into extract_file.
        let name_c = CString::new("global_colormap.dds").unwrap();
        let bytes = extract_via_abi(&pamt_c, &dir_c, &name_c).expect("extract");
        assert_eq!(bytes.len(), colormap.uncompressed_size as usize);
        assert_eq!(&bytes[..4], b"DDS ", "must be a valid DDS");
    }

    #[test]
    fn c_abi_paz_list_dir_not_found() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0015").join("0.pamt");
        if !pamt_path.is_file() {
            eprintln!("skipping: no {}", pamt_path.display());
            return;
        }
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let dir_c = CString::new("not/a/real/dir").unwrap();
        let err = list_dir_via_abi(&pamt_c, &dir_c).unwrap_err();
        assert_eq!(err, error::NOT_FOUND);
    }

    #[test]
    fn c_abi_paz_list_dir_bad_pamt_path_returns_io() {
        let pamt = CString::new("Z:\\does\\not\\exist\\0.pamt").unwrap();
        let dir = CString::new("x").unwrap();
        let mut count: usize = 0;
        let rc = unsafe {
            crimson_paz_list_dir(pamt.as_ptr(), dir.as_ptr(), ptr::null_mut(), 0, &mut count)
        };
        assert_eq!(rc, error::IO);
    }

    #[test]
    fn c_abi_paz_list_dir_null_args() {
        let pamt = CString::new("anything").unwrap();
        let dir = CString::new("x").unwrap();
        let mut count: usize = 0;
        for case in 0..3 {
            let rc = unsafe {
                crimson_paz_list_dir(
                    if case == 0 { ptr::null() } else { pamt.as_ptr() },
                    if case == 1 { ptr::null() } else { dir.as_ptr() },
                    ptr::null_mut(),
                    0,
                    if case == 2 { ptr::null_mut() } else { &mut count },
                )
            };
            assert_eq!(rc, error::NULL_ARG, "case {case}");
        }
        // Null buffer with non-zero capacity is also NULL_ARG.
        let rc = unsafe {
            crimson_paz_list_dir(pamt.as_ptr(), dir.as_ptr(), ptr::null_mut(), 16, &mut count)
        };
        assert_eq!(rc, error::NULL_ARG);
    }

    /// Buffer-too-small with an undersized capacity must still
    /// populate `*out_count_entries` so the caller can re-allocate.
    #[test]
    fn c_abi_paz_list_dir_buffer_too_small_populates_count() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        let pamt_path = game_root.join("0015").join("0.pamt");
        if !pamt_path.is_file() {
            eprintln!("skipping: no {}", pamt_path.display());
            return;
        }
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let dir_c = CString::new("leveldata/rootlevel/terrain/color").unwrap();

        // Cap at 1 entry — known to be undersized.
        let mut entry = CrimsonPazFileEntry {
            name: [0u8; 256], compressed_size: 0, uncompressed_size: 0,
            is_partial: 0, name_truncated: 0,
        };
        let mut count: usize = 0;
        let rc = unsafe {
            crimson_paz_list_dir(pamt_c.as_ptr(), dir_c.as_ptr(), &mut entry, 1, &mut count)
        };
        assert_eq!(rc, error::BUFFER_TOO_SMALL);
        assert!(count > 1, "real count must be reported even on BUFFER_TOO_SMALL");
    }

    #[test]
    fn c_abi_paz_extract_null_args() {
        let pamt = CString::new("anything").unwrap();
        let dir = CString::new("x").unwrap();
        let name = CString::new("y").unwrap();
        let mut needed: usize = 0;

        // Each pointer in turn must trigger NULL_ARG.
        for case in 0..4 {
            let rc = unsafe {
                crimson_paz_extract_file(
                    if case == 0 { ptr::null() } else { pamt.as_ptr() },
                    if case == 1 { ptr::null() } else { dir.as_ptr() },
                    if case == 2 { ptr::null() } else { name.as_ptr() },
                    ptr::null_mut(),
                    0,
                    if case == 3 { ptr::null_mut() } else { &mut needed },
                )
            };
            assert_eq!(rc, error::NULL_ARG, "case {case} must be NULL_ARG");
        }

        // Null buffer with non-zero length is also NULL_ARG.
        let rc = unsafe {
            crimson_paz_extract_file(
                pamt.as_ptr(),
                dir.as_ptr(),
                name.as_ptr(),
                ptr::null_mut(),
                16,
                &mut needed,
            )
        };
        assert_eq!(rc, error::NULL_ARG);
    }

    fn icon_pamt() -> Option<PathBuf> {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert"));
        let p = game_root.join("0012").join("0.pamt");
        p.is_file().then_some(p)
    }

    /// Two-call extraction through a handle.
    fn extract_via_handle(h: *const CrimsonPazHandle, dir: &CStr, name: &CStr) -> Result<Vec<u8>, i32> {
        let mut needed = 0usize;
        let rc = unsafe {
            crimson_paz_handle_extract_file(h, dir.as_ptr(), name.as_ptr(), ptr::null_mut(), 0, &mut needed)
        };
        if rc != error::BUFFER_TOO_SMALL {
            return Err(rc);
        }
        let mut buf = vec![0u8; needed];
        let rc = unsafe {
            crimson_paz_handle_extract_file(h, dir.as_ptr(), name.as_ptr(), buf.as_mut_ptr(), buf.len(), &mut needed)
        };
        if rc != error::OK {
            return Err(rc);
        }
        buf.truncate(needed);
        Ok(buf)
    }

    /// On the icon group: files spread over every directory extract through
    /// one handle byte-identical to `crimson_paz_extract_file`, listings match
    /// `crimson_paz_list_dir`, and a missing file or directory is `NOT_FOUND`.
    #[test]
    fn c_abi_paz_handle_matches_one_shot_calls() {
        let Some(pamt_path) = icon_pamt() else {
            eprintln!("skipping c_abi_paz_handle_matches_one_shot_calls: no 0012/0.pamt");
            return;
        };
        let pamt_c = CString::new(pamt_path.to_str().unwrap()).unwrap();
        let mut h: *mut CrimsonPazHandle = ptr::null_mut();
        assert_eq!(unsafe { crimson_paz_open(pamt_c.as_ptr(), &mut h) }, error::OK);
        let handle = unsafe { &*h };

        // Up to 48 files under 1 MiB, spread over the whole manifest.
        let all: Vec<(&str, &str)> = handle
            .pamt
            .directories
            .iter()
            .flat_map(|d| d.files.iter().map(move |f| (d, f)))
            .filter(|(_, f)| f.file.uncompressed_size < 1 << 20)
            .map(|(d, f)| (d.path.as_str(), f.name.as_str()))
            .collect();
        assert!(all.len() > 1000, "0012 lists {} small files", all.len());
        let step = all.len() / 48;
        let picked: Vec<(&str, &str)> = all.iter().step_by(step).take(48).copied().collect();
        let mut partial = 0;
        for &(dir, name) in &picked {
            let (dir_c, name_c) = (CString::new(dir).unwrap(), CString::new(name).unwrap());
            let one_shot = extract_via_abi(&pamt_c, &dir_c, &name_c)
                .unwrap_or_else(|rc| panic!("{dir}/{name}: one-shot rc={rc}"));
            let through = extract_via_handle(h, &dir_c, &name_c)
                .unwrap_or_else(|rc| panic!("{dir}/{name}: handle rc={rc}"));
            assert!(one_shot == through, "{dir}/{name}: handle bytes differ");
            let (d, f) = handle.locate(dir, name).unwrap();
            partial += usize::from(handle.pamt.directories[d].files[f].file.is_partial);
        }
        println!("{} files byte-identical through one handle ({partial} partial)", picked.len());

        // A size query for one file, then a fill for another: the kept bytes
        // belong to the first and must not be handed to the second.
        let (a_dir, a_name) = picked[0];
        let (b_dir, b_name) = picked[1];
        let (a_dir_c, a_name_c) = (CString::new(a_dir).unwrap(), CString::new(a_name).unwrap());
        let (b_dir_c, b_name_c) = (CString::new(b_dir).unwrap(), CString::new(b_name).unwrap());
        let mut need_a = 0usize;
        assert_eq!(
            unsafe { crimson_paz_handle_extract_file(h, a_dir_c.as_ptr(), a_name_c.as_ptr(), ptr::null_mut(), 0, &mut need_a) },
            error::BUFFER_TOO_SMALL
        );
        let b = extract_via_handle(h, &b_dir_c, &b_name_c).unwrap();
        assert!(b == extract_via_abi(&pamt_c, &b_dir_c, &b_name_c).unwrap(), "interleaved fill");
        let a = extract_via_handle(h, &a_dir_c, &a_name_c).unwrap();
        assert_eq!(a.len(), need_a);

        // Listings.
        for dir in [picked[0].0, picked[picked.len() - 1].0] {
            let dir_c = CString::new(dir).unwrap();
            let list = |handle_api: bool| {
                let mut n = 0usize;
                let call = |out: *mut CrimsonPazFileEntry, cap: usize, n: &mut usize| unsafe {
                    if handle_api {
                        crimson_paz_handle_list_dir(h, dir_c.as_ptr(), out, cap, n)
                    } else {
                        crimson_paz_list_dir(pamt_c.as_ptr(), dir_c.as_ptr(), out, cap, n)
                    }
                };
                assert_eq!(call(ptr::null_mut(), 0, &mut n), error::BUFFER_TOO_SMALL);
                let mut v = vec![
                    CrimsonPazFileEntry { name: [0; 256], compressed_size: 0, uncompressed_size: 0, is_partial: 0, name_truncated: 0 };
                    n
                ];
                assert_eq!(call(v.as_mut_ptr(), v.len(), &mut n), error::OK);
                v.iter()
                    .map(|e| (e.name, e.compressed_size, e.uncompressed_size, e.is_partial, e.name_truncated))
                    .collect::<Vec<_>>()
            };
            assert!(list(true) == list(false), "{dir}: listings differ");
        }

        let missing = CString::new("definitely_missing.dds").unwrap();
        let dir_c = CString::new(picked[0].0).unwrap();
        let no_dir = CString::new("no/such/directory").unwrap();
        let mut needed = 7usize;
        for (d, f) in [(&dir_c, &missing), (&no_dir, &missing)] {
            let rc = unsafe { crimson_paz_handle_extract_file(h, d.as_ptr(), f.as_ptr(), ptr::null_mut(), 0, &mut needed) };
            assert_eq!(rc, error::NOT_FOUND);
            assert_eq!(needed, 0);
            assert_eq!(extract_via_abi(&pamt_c, d, f), Err(error::NOT_FOUND));
        }
        let mut n = 0usize;
        assert_eq!(
            unsafe { crimson_paz_handle_list_dir(h, no_dir.as_ptr(), ptr::null_mut(), 0, &mut n) },
            error::NOT_FOUND
        );
        unsafe { crimson_paz_close(h) };
    }

    #[test]
    fn c_abi_paz_handle_open_errors_and_null_args() {
        let mut h: *mut CrimsonPazHandle = ptr::null_mut();
        let bad = CString::new(r"Z:\definitely\missing\0.pamt").unwrap();
        assert_eq!(unsafe { crimson_paz_open(bad.as_ptr(), &mut h) }, error::IO);
        assert!(h.is_null());
        assert_eq!(unsafe { crimson_paz_open(ptr::null(), &mut h) }, error::NULL_ARG);
        assert_eq!(unsafe { crimson_paz_open(bad.as_ptr(), ptr::null_mut()) }, error::NULL_ARG);

        let x = CString::new("x").unwrap();
        let mut needed = 0usize;
        let mut n = 0usize;
        assert_eq!(
            unsafe { crimson_paz_handle_extract_file(ptr::null(), x.as_ptr(), x.as_ptr(), ptr::null_mut(), 0, &mut needed) },
            error::NULL_ARG
        );
        assert_eq!(
            unsafe { crimson_paz_handle_list_dir(ptr::null(), x.as_ptr(), ptr::null_mut(), 0, &mut n) },
            error::NULL_ARG
        );
        unsafe { crimson_paz_close(ptr::null_mut()) };
    }

    // ── Synthetic pack groups ─────────────────────────────────────────

    use crate::binary::pamt::{Compression, CryptoType};
    use crate::binary::paz::PackGroupBuilder;

    const NOT_UTF8: &CStr = c"\xFF";

    /// Incompressible-looking bytes of a given length.
    fn payload(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|i| (i as u8).wrapping_mul(31) ^ seed).collect()
    }

    /// An encrypted, compressed pack group in a temp directory, and the path to
    /// its `0.pamt`.
    fn synthetic_group(files: &[(&str, &str, &[u8])]) -> (tempfile::TempDir, CString) {
        let dir = tempfile::tempdir().unwrap();
        let mut b = PackGroupBuilder::new(dir.path(), Compression::Lz4, CryptoType::ChaCha20, [2, 14, 97], 1 << 20);
        for (d, name, data) in files {
            b.add_file(d, name, data).unwrap();
        }
        b.finish().unwrap();
        let pamt = CString::new(dir.path().join("0.pamt").to_str().unwrap()).unwrap();
        (dir, pamt)
    }

    fn open(pamt: &CStr) -> *mut CrimsonPazHandle {
        let mut h = ptr::null_mut();
        assert_eq!(unsafe { crimson_paz_open(pamt.as_ptr(), &mut h) }, error::OK);
        assert!(!h.is_null());
        h
    }

    /// Two-call listing through a handle, or its error.
    fn list_via_handle(h: *const CrimsonPazHandle, dir: &CStr) -> Result<Vec<CrimsonPazFileEntry>, i32> {
        let mut n = 0usize;
        let rc = unsafe { crimson_paz_handle_list_dir(h, dir.as_ptr(), ptr::null_mut(), 0, &mut n) };
        if rc != error::BUFFER_TOO_SMALL {
            return Err(rc);
        }
        let mut v = vec![
            CrimsonPazFileEntry { name: [0xAA; 256], compressed_size: 0, uncompressed_size: 0, is_partial: 9, name_truncated: 9 };
            n
        ];
        assert_eq!(unsafe { crimson_paz_handle_list_dir(h, dir.as_ptr(), v.as_mut_ptr(), n, &mut n) }, error::OK);
        Ok(v)
    }

    /// Every file comes back whole through the one-shot call and through a
    /// handle; what the group lacks is `NOT_FOUND` with a size of 0.
    #[test]
    fn synthetic_group_extracts_both_ways() {
        let (a, b, c) = (payload(5000, 1), payload(17, 2), vec![9u8; 3000]);
        let (_dir, pamt) =
            synthetic_group(&[("ui/icon", "a.dds", &a), ("ui/icon", "b.xml", &b), ("ui", "c.bin", &c)]);
        let h = open(&pamt);
        for (d, name, data) in [(c"ui/icon", c"a.dds", &a), (c"ui/icon", c"b.xml", &b), (c"ui", c"c.bin", &c)] {
            assert_eq!(extract_via_abi(&pamt, d, name).as_ref(), Ok(data), "{name:?}");
            assert_eq!(extract_via_handle(h, d, name).as_ref(), Ok(data), "{name:?}");
        }
        for (d, name) in [(c"ui", c"a.dds"), (c"ui/icons", c"a.dds"), (c"", c"a.dds")] {
            assert_eq!(extract_via_abi(&pamt, d, name), Err(error::NOT_FOUND));
            let mut needed = 7usize;
            let rc = unsafe { crimson_paz_handle_extract_file(h, d.as_ptr(), name.as_ptr(), ptr::null_mut(), 0, &mut needed) };
            assert_eq!((rc, needed), (error::NOT_FOUND, 0));
        }
        unsafe { crimson_paz_close(h) };
    }

    /// A buffer one byte short is left alone and the size reported; a larger
    /// one is filled up to the file's size.
    #[test]
    fn synthetic_extract_respects_the_buffer_length() {
        let data = payload(100, 5);
        let (_dir, pamt) = synthetic_group(&[("d", "f.bin", &data)]);
        let h = open(&pamt);
        let one_shot = |buf: &mut [u8], needed: &mut usize| unsafe {
            crimson_paz_extract_file(pamt.as_ptr(), c"d".as_ptr(), c"f.bin".as_ptr(), buf.as_mut_ptr(), buf.len(), needed)
        };
        let handle = |buf: &mut [u8], needed: &mut usize| unsafe {
            crimson_paz_handle_extract_file(h, c"d".as_ptr(), c"f.bin".as_ptr(), buf.as_mut_ptr(), buf.len(), needed)
        };
        for extract in [&one_shot as &dyn Fn(&mut [u8], &mut usize) -> i32, &handle] {
            let mut needed = 0usize;
            let mut short = [0xEE; 99];
            assert_eq!(extract(&mut short, &mut needed), error::BUFFER_TOO_SMALL);
            assert_eq!((needed, short), (100, [0xEE; 99]));
            let mut long = [0xEE; 103];
            assert_eq!(extract(&mut long, &mut needed), error::OK);
            assert_eq!(needed, 100);
            assert_eq!((&long[..100], &long[100..]), (&data[..], &[0xEE; 3][..]));
        }
        unsafe { crimson_paz_close(h) };
    }

    /// The bytes of a size query stay on the handle for the call that fills the
    /// buffer: it works with the chunk gone, also after another file was
    /// extracted in between, and it uses them up.
    #[test]
    fn handle_keeps_the_bytes_of_a_size_query() {
        let (a, b) = (payload(300, 1), payload(200, 2));
        let (dir, pamt) = synthetic_group(&[("d", "a.bin", &a), ("d", "b.bin", &b)]);
        let h = open(&pamt);
        let extract = |name: &CStr, buf: &mut [u8]| {
            let mut needed = 0usize;
            let out = if buf.is_empty() { ptr::null_mut() } else { buf.as_mut_ptr() };
            let rc = unsafe {
                crimson_paz_handle_extract_file(h, c"d".as_ptr(), name.as_ptr(), out, buf.len(), &mut needed)
            };
            (rc, needed)
        };
        let mut buf = [0u8; 300];
        assert_eq!(extract(c"a.bin", &mut []), (error::BUFFER_TOO_SMALL, 300));
        assert_eq!(extract(c"b.bin", &mut buf), (error::OK, 200));
        assert_eq!(buf[..200], b);

        std::fs::remove_file(dir.path().join("0.paz")).unwrap();
        assert_eq!(extract(c"b.bin", &mut buf), (error::BODY_PARSE, 0), "nothing kept for b.bin");
        assert_eq!(extract(c"a.bin", &mut buf), (error::OK, 300));
        assert_eq!(buf, a[..]);
        assert_eq!(extract(c"a.bin", &mut buf), (error::BODY_PARSE, 0), "the kept bytes are used up");
        unsafe { crimson_paz_close(h) };
        assert_eq!(extract_via_abi(&pamt, c"d", c"a.bin"), Err(error::BODY_PARSE));
    }

    /// Both listings report the manifest's names and sizes, in its order, and
    /// write nothing into an array that is too short.
    #[test]
    fn synthetic_listing_reports_names_and_sizes() {
        let (_dir, pamt) = synthetic_group(&[
            ("d", "zeros.bin", &[0; 5000]),
            ("d", "tiny", b"xyz"),
            ("other", "elsewhere.bin", b"1"),
        ]);
        let h = open(&pamt);
        let entries = list_via_handle(h, c"d").unwrap();
        assert_eq!(entries.iter().map(entry_name).collect::<Vec<_>>(), ["zeros.bin", "tiny"]);
        assert!(entries[0].name[9..].iter().all(|&b| b == 0), "zero-padded");
        assert_eq!(entries.iter().map(|e| e.uncompressed_size).collect::<Vec<_>>(), [5000, 3]);
        assert!(entries[0].compressed_size < 200, "LZ4 packs the zeros");
        // An LZ4 block of 3 literals: one token byte and the literals.
        assert_eq!(entries[1].compressed_size, 4);
        assert!(entries.iter().all(|e| e.is_partial == 0 && e.name_truncated == 0));

        let one_shot = list_dir_via_abi(&pamt, c"d").unwrap();
        let fields = |v: &[CrimsonPazFileEntry]| -> Vec<_> {
            v.iter().map(|e| (e.name, e.compressed_size, e.uncompressed_size, e.is_partial, e.name_truncated)).collect()
        };
        assert_eq!(fields(&one_shot), fields(&entries));

        let mut short = [CrimsonPazFileEntry { compressed_size: 0xEEEE, ..entries[1] }];
        let mut n = 0usize;
        let rc = unsafe { crimson_paz_handle_list_dir(h, c"d".as_ptr(), short.as_mut_ptr(), 1, &mut n) };
        assert_eq!((rc, n, short[0].compressed_size), (error::BUFFER_TOO_SMALL, 2, 0xEEEE));
        assert_eq!(list_via_handle(h, c"missing").err(), Some(error::NOT_FOUND));
        assert_eq!(list_dir_via_abi(&pamt, c"missing").err(), Some(error::NOT_FOUND));
        unsafe { crimson_paz_close(h) };
    }

    /// A directory without files lists as `OK` with a count of 0. A partial
    /// entry (compression 1) is marked, a zlib one (compression 3) is not.
    #[test]
    fn synthetic_listing_of_an_empty_directory_and_a_partial_entry() {
        let (dir, pamt) = synthetic_group(&[("a", "one.bin", b"1234"), ("b", "two.bin", b"5678"), ("b", "zlib.bin", b"9")]);
        let path = dir.path().join("0.pamt");
        let mut manifest = PackMeta::parse(&std::fs::read(&path).unwrap(), None).unwrap();
        manifest.raw_directories[0].file_count = 0;
        manifest.raw_files[1].flags = 0x01;
        manifest.raw_files[2].flags = 0x03;
        std::fs::write(&path, manifest.to_bytes_with_checksum().unwrap()).unwrap();

        let h = open(&pamt);
        let mut n = 9usize;
        let rc = unsafe { crimson_paz_handle_list_dir(h, c"a".as_ptr(), ptr::null_mut(), 0, &mut n) };
        assert_eq!((rc, n), (error::OK, 0));
        assert_eq!(list_via_handle(h, c"b").unwrap().iter().map(|e| e.is_partial).collect::<Vec<_>>(), [1, 0]);
        unsafe { crimson_paz_close(h) };
    }

    /// Of two directories with one path the first is used, through a handle as
    /// through the one-shot call.
    #[test]
    fn synthetic_repeated_directory_resolves_to_the_first() {
        let (dir, pamt) = synthetic_group(&[("a", "one.bin", b"1234"), ("b", "two.bin", b"5678")]);
        let path = dir.path().join("0.pamt");
        let mut manifest = PackMeta::parse(&std::fs::read(&path).unwrap(), None).unwrap();
        manifest.raw_directories[1].name_checksum = manifest.raw_directories[0].name_checksum;
        manifest.raw_directories[1].name_offset = manifest.raw_directories[0].name_offset;
        std::fs::write(&path, manifest.to_bytes_with_checksum().unwrap()).unwrap();

        let h = open(&pamt);
        for (name, expected) in [(c"one.bin", Ok(b"1234".to_vec())), (c"two.bin", Err(error::NOT_FOUND))] {
            assert_eq!(extract_via_abi(&pamt, c"a", name), expected);
            assert_eq!(extract_via_handle(h, c"a", name), expected);
        }
        unsafe { crimson_paz_close(h) };
    }

    /// The portrait list is `<directory>/<file>` strings, each closed by a NUL,
    /// from every directory; a file in the root has no leading slash.
    #[test]
    fn synthetic_portraits_are_listed_from_every_directory() {
        let (_dir, pamt) = synthetic_group(&[
            ("", "cd_portraitimage_nhm_guard.dds", b"1"),
            ("ui/a", "cd_portraitimage_chracter_hero.dds", b"1"),
            ("ui/a", "cd_portraitimage_animal_cat.dds", b"1"),
            ("ui/b", "CD_Mercenary_Portrait_Smith.DDS", b"1"),
        ]);
        let expected = "cd_portraitimage_nhm_guard.dds\0ui/a/cd_portraitimage_chracter_hero.dds\0ui/b/CD_Mercenary_Portrait_Smith.DDS\0";
        let list = |buf: &mut [u8]| {
            let (mut needed, mut count) = (0usize, 0u32);
            let rc = unsafe {
                crimson_paz_list_npc_portraits(pamt.as_ptr(), buf.as_mut_ptr(), buf.len(), &mut needed, &mut count)
            };
            (rc, needed, count)
        };
        let size = expected.len();
        let mut short = vec![0xEE; size - 1];
        assert_eq!(list(&mut short), (error::BUFFER_TOO_SMALL, size, 3));
        assert!(short.iter().all(|&b| b == 0xEE));
        for spare in [0, 1] {
            let mut buf = vec![0xEE; size + spare];
            assert_eq!(list(&mut buf), (error::OK, size, 3));
            assert_eq!((&buf[..size], &buf[size..]), (expected.as_bytes(), &[0xEE][..spare]));
        }
    }

    #[test]
    fn synthetic_group_without_portraits_lists_as_empty() {
        let (_dir, pamt) = synthetic_group(&[("ui", "cd_portraitimage_nhm_.dds", b"1")]);
        assert_eq!(list_portraits_via_abi(&pamt), Ok((Vec::new(), 0)));
    }

    /// Every entry point tells a path that is not UTF-8, one that cannot be
    /// read, and a manifest that does not parse apart.
    #[test]
    fn bad_paths_and_manifests_have_their_own_codes() {
        let dir = tempfile::tempdir().unwrap();
        let damaged = dir.path().join("0.pamt");
        std::fs::write(&damaged, [0x55; 64]).unwrap();
        let damaged = CString::new(damaged.to_str().unwrap()).unwrap();
        let missing = CString::new(dir.path().join("1.pamt").to_str().unwrap()).unwrap();

        for (path, code) in [(NOT_UTF8, error::INVALID_PATH), (&missing, error::IO), (&damaged, error::BODY_PARSE)] {
            let (mut size, mut count) = (7usize, 7u32);
            assert_eq!(extract_via_abi_code(path, c"d", c"f"), code, "extract {path:?}");
            let rc = unsafe { crimson_paz_list_dir(path.as_ptr(), c"d".as_ptr(), ptr::null_mut(), 0, &mut size) };
            assert_eq!((rc, size), (code, 0), "list {path:?}");
            size = 7;
            let rc = unsafe {
                crimson_paz_list_npc_portraits(path.as_ptr(), ptr::null_mut(), 0, &mut size, &mut count)
            };
            assert_eq!((rc, size, count), (code, 0, 0), "portraits {path:?}");
            let mut h = ptr::dangling_mut::<CrimsonPazHandle>();
            assert_eq!(unsafe { crimson_paz_open(path.as_ptr(), &mut h) }, code, "open {path:?}");
            assert!(h.is_null());
        }
        // An empty path has no parent directory to find the chunks in.
        let mut h = ptr::null_mut();
        assert_eq!(unsafe { crimson_paz_open(c"".as_ptr(), &mut h) }, error::INVALID_PATH);

        let (_dir, pamt) = synthetic_group(&[("d", "f", b"x")]);
        assert_eq!(extract_via_abi_code(&pamt, NOT_UTF8, c"f"), error::INVALID_PATH);
        assert_eq!(extract_via_abi_code(&pamt, c"d", NOT_UTF8), error::INVALID_PATH);
        assert_eq!(list_dir_via_abi(&pamt, NOT_UTF8).err(), Some(error::INVALID_PATH));
        let h = open(&pamt);
        assert_eq!(extract_via_handle(h, NOT_UTF8, c"f"), Err(error::INVALID_PATH));
        assert_eq!(extract_via_handle(h, c"d", NOT_UTF8), Err(error::INVALID_PATH));
        assert_eq!(list_via_handle(h, NOT_UTF8).err(), Some(error::INVALID_PATH));

        // A length without a buffer.
        let mut n = 0usize;
        let rc = unsafe { crimson_paz_handle_extract_file(h, c"d".as_ptr(), c"f".as_ptr(), ptr::null_mut(), 1, &mut n) };
        assert_eq!(rc, error::NULL_ARG);
        let rc = unsafe { crimson_paz_handle_list_dir(h, c"d".as_ptr(), ptr::null_mut(), 1, &mut n) };
        assert_eq!(rc, error::NULL_ARG);
        unsafe { crimson_paz_close(h) };
    }

    /// The code of a size query; an error leaves the size at 0.
    fn extract_via_abi_code(pamt: &CStr, dir: &CStr, name: &CStr) -> i32 {
        let mut needed = 7usize;
        let rc = unsafe {
            crimson_paz_extract_file(pamt.as_ptr(), dir.as_ptr(), name.as_ptr(), ptr::null_mut(), 0, &mut needed)
        };
        assert_eq!(needed, 0);
        rc
    }
}
