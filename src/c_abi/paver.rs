//! `meta/0.paver` reader — C ABI surface.
//!
//! Exposes the game-install version stamp parsed by
//! [`crate::binary::paver::Paver`] so downstream consumers
//! (CrimsonAtomtic, modding tools) can decide whether the install's
//! game-data schema matches the parser's expectations before they
//! attempt to load `iteminfo.pabgb` / save body / etc.
//!
//! Two entry points: [`crimson_paver_read_from_file`] takes a path
//! (either the `.paver` file directly or the game-install root, with
//! `meta/0.paver` auto-appended); [`crimson_paver_read_from_bytes`]
//! parses the bytes the caller already has in memory (10 bytes, or longer
//! with the 2.04+ DLC list).
//!
//! Both surfaces return the four version components via out-pointers
//! and write nothing on failure. See [`crate::binary::paver`] for the
//! layout decode.

use std::ffi::CStr;
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use super::error;
use crate::binary::paver::{
    COMPATIBLE_GAMEDATA_MINORS, PARSER_MIN_GAMEDATA_PATCH, PARSER_TARGET_GAMEDATA_MAJOR,
    PARSER_TARGET_GAMEDATA_MINOR, Paver,
};

/// Parse `meta/0.paver` from disk into the four version components.
///
/// `path` accepts two shapes for caller convenience:
///
/// - **The file itself**: `…\Crimson Desert\meta\0.paver`.
/// - **The install root directory**: `…\Crimson Desert\`. The function
///   detects this case via `is_dir()` and auto-appends `meta/0.paver`.
///
/// Returns:
///
/// - `OK` — all four `out_*` written.
/// - `NULL_ARG` — any pointer is null.
/// - `INVALID_PATH` — `path` is not valid UTF-8.
/// - `NOT_FOUND` — the resolved path doesn't exist.
/// - `IO` — read failed for any other reason (permissions, etc).
/// - `BODY_PARSE` — the file is neither the 10-byte stamp nor a 2.04+ stamp
///   with a DLC list (whose `build` is taken from its end).
/// - `PANIC` — internal panic (should never happen).
///
/// # Safety
/// `path` must be a NUL-terminated UTF-8 string. Each `out_*` must
/// point to a writable instance of its type. The function writes to
/// the `out_*` pointers only on `OK`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paver_read_from_file(
    path: *const c_char,
    out_major: *mut u16,
    out_minor: *mut u16,
    out_patch: *mut u16,
    out_build: *mut u32,
) -> i32 {
    if path.is_null()
        || out_major.is_null()
        || out_minor.is_null()
        || out_patch.is_null()
        || out_build.is_null()
    {
        return error::NULL_ARG;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let path_str = match unsafe { CStr::from_ptr(path) }.to_str() {
            Ok(s) => s,
            Err(_) => return error::INVALID_PATH,
        };
        let mut resolved = PathBuf::from(path_str);
        // Auto-append meta/0.paver when the caller hands us the
        // install-root directory. This is the common case from the
        // C# side, which already has a "game install path" property
        // and shouldn't need a separate `meta/0.paver` join.
        if resolved.is_dir() {
            resolved.push("meta");
            resolved.push("0.paver");
        }
        let paver = match Paver::from_file(&resolved) {
            Ok(p) => p,
            Err(e) => {
                return match e.kind() {
                    std::io::ErrorKind::NotFound => error::NOT_FOUND,
                    // What `Paver::from_bytes` returns for a short or unknown stamp.
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData => error::BODY_PARSE,
                    _ => error::IO,
                };
            }
        };
        unsafe {
            *out_major = paver.major;
            *out_minor = paver.minor;
            *out_patch = paver.patch;
            *out_build = paver.build;
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// Parse a paver buffer already in memory (e.g. when the caller pulled
/// the file through some other mechanism). Both the 10-byte stamp and the
/// longer 2.04 one with a DLC list are read; any other length or layout is
/// `BODY_PARSE`.
///
/// Returns the same code set as [`crimson_paver_read_from_file`]
/// minus the IO codes.
///
/// # Safety
/// `data` may be null iff `data_len == 0`. Each `out_*` must point to
/// a writable instance of its type. The function writes to the
/// `out_*` pointers only on `OK`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_paver_read_from_bytes(
    data: *const u8,
    data_len: usize,
    out_major: *mut u16,
    out_minor: *mut u16,
    out_patch: *mut u16,
    out_build: *mut u32,
) -> i32 {
    if out_major.is_null()
        || out_minor.is_null()
        || out_patch.is_null()
        || out_build.is_null()
    {
        return error::NULL_ARG;
    }
    if data.is_null() && data_len != 0 {
        return error::NULL_ARG;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let slice = unsafe { super::slice_from_raw_or_empty(data, data_len) };
        let paver = match Paver::from_bytes(slice) {
            Ok(p) => p,
            Err(_) => return error::BODY_PARSE,
        };
        unsafe {
            *out_major = paver.major;
            *out_minor = paver.minor;
            *out_patch = paver.patch;
            *out_build = paver.build;
        }
        error::OK
    }))
    .unwrap_or(error::PANIC)
}

/// The Crimson Desert gamedata `major` version this build's parsers target.
///
/// Companion to [`crimson_parser_target_gamedata_minor`]: the
/// `minor` resets on a major bump (1.18 → 2.00 is `18` → `0`), so a
/// minor-only check cannot identify a schema on its own. A consumer that
/// wants a sound gate compares the install's `meta/0.paver` `(major, minor)`
/// against this and the minor bridge.
///
/// Infallible — returns the compile-time constant
/// [`crate::binary::paver::PARSER_TARGET_GAMEDATA_MAJOR`] directly (no error
/// code, no out-pointer).
#[unsafe(no_mangle)]
pub extern "C" fn crimson_parser_target_gamedata_major() -> u16 {
    PARSER_TARGET_GAMEDATA_MAJOR
}

/// The Crimson Desert gamedata `minor` version this build's parsers target.
///
/// This is the **single source of truth** for downstream compatibility checks:
/// instead of hard-coding (and re-bumping) a `ParserTargetMinor` constant every
/// patch, the consumer reads it from the DLL once and compares it against the
/// install's `meta/0.paver` minor (via [`crimson_paver_read_from_file`]).
///
/// Infallible — returns the compile-time constant
/// [`crate::binary::paver::PARSER_TARGET_GAMEDATA_MINOR`] directly (no error
/// code, no out-pointer). The current value is documented Rust-side; bump the
/// Rust constant on a new patch and every consumer follows automatically.
#[unsafe(no_mangle)]
pub extern "C" fn crimson_parser_target_gamedata_minor() -> u16 {
    PARSER_TARGET_GAMEDATA_MINOR
}

/// The lowest gamedata `patch` this build's parsers read on the target
/// `(major, minor)`.
///
/// A patch-level update can change a layout without moving the minor (2.04.08
/// did), so a gate on `(major, minor)` alone can accept an install that does
/// not parse. When the install's minor equals [`crimson_parser_target_gamedata_minor`], also
/// require its `patch` (from [`crimson_paver_read_from_file`]) to be at least
/// this. `0` means any patch of the target minor.
///
/// Infallible — returns the compile-time constant
/// [`crate::binary::paver::PARSER_MIN_GAMEDATA_PATCH`].
#[unsafe(no_mangle)]
pub extern "C" fn crimson_parser_min_gamedata_patch() -> u16 {
    PARSER_MIN_GAMEDATA_PATCH
}

/// `1` when this build's parsers read gamedata `major.minor.patch` (from
/// [`crimson_paver_read_from_file`]), else `0`: the full gate (target major,
/// a compatible minor, and the patch floor on the target minor) in one call,
/// so a consumer does not re-implement it from the constants.
#[unsafe(no_mangle)]
pub extern "C" fn crimson_parser_supports(major: u16, minor: u16, patch: u16) -> u8 {
    u8::from(crate::binary::paver::parser_supports(major, minor, patch))
}

/// Write the full allow-list of gamedata `minor` versions this build's parsers
/// can load into `out_buf`, and the count into `out_count`.
///
/// This is the set form of [`crimson_parser_target_gamedata_minor`] — the
/// consumer's `CompatibleMinors` / `IsCompatibleWithParser` derive from it
/// (`out_buf` contains `minor` ⇒ compatible). The target minor is always
/// present in the set.
///
/// First-call sizing (same pattern as the other buffer-filling surfaces): pass
/// `out_buf = null`, `cap = 0` to learn the count via `out_count`, then call
/// again with a buffer of at least that many `u16`s.
///
/// Returns:
/// - `OK` — `out_count` written; when `cap >= count`, `out_buf[0..count]` filled.
/// - `BUFFER_TOO_SMALL` — `cap < count`; `out_count` still written so the caller
///   can resize and retry.
/// - `NULL_ARG` — `out_count` is null, or `out_buf` is null with `cap > 0`.
///
/// # Safety
/// `out_count` must point to a writable `usize`. When `cap > 0`, `out_buf` must
/// point to at least `cap` writable `u16`s. The function writes `out_buf` only
/// when `cap >= count`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn crimson_parser_compatible_gamedata_minors(
    out_buf: *mut u16,
    cap: usize,
    out_count: *mut usize,
) -> i32 {
    if out_count.is_null() || (out_buf.is_null() && cap != 0) {
        return error::NULL_ARG;
    }
    let minors = COMPATIBLE_GAMEDATA_MINORS;
    unsafe {
        *out_count = minors.len();
    }
    if cap < minors.len() {
        return error::BUFFER_TOO_SMALL;
    }
    if !out_buf.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(minors.as_ptr(), out_buf, minors.len());
        }
    }
    error::OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::path::PathBuf;
    use std::ptr;

    const PAVER_1_08_LIVE: [u8; 10] =
        [0x01, 0x00, 0x08, 0x00, 0x00, 0x00, 0x3e, 0xb0, 0x39, 0xdc];
    const PAVER_1_09_LIVE: [u8; 10] =
        [0x01, 0x00, 0x09, 0x00, 0x00, 0x00, 0x24, 0x48, 0xf3, 0xbb];

    #[test]
    fn read_from_bytes_happy_path() {
        let mut major = 0u16;
        let mut minor = 0u16;
        let mut patch = 0u16;
        let mut build = 0u32;
        let rc = unsafe {
            crimson_paver_read_from_bytes(
                PAVER_1_08_LIVE.as_ptr(),
                PAVER_1_08_LIVE.len(),
                &mut major,
                &mut minor,
                &mut patch,
                &mut build,
            )
        };
        assert_eq!(rc, error::OK);
        assert_eq!((major, minor, patch, build), (1, 8, 0, 0xdc39b03e));
    }

    #[test]
    fn read_from_bytes_happy_path_1_09() {
        let mut major = 0u16;
        let mut minor = 0u16;
        let mut patch = 0u16;
        let mut build = 0u32;
        let rc = unsafe {
            crimson_paver_read_from_bytes(
                PAVER_1_09_LIVE.as_ptr(),
                PAVER_1_09_LIVE.len(),
                &mut major,
                &mut minor,
                &mut patch,
                &mut build,
            )
        };
        assert_eq!(rc, error::OK);
        assert_eq!((major, minor, patch, build), (1, 9, 0, 0xbbf34824));
    }

    #[test]
    fn read_from_bytes_short_buffer_body_parse() {
        let mut major = 0u16;
        let mut minor = 0u16;
        let mut patch = 0u16;
        let mut build = 0u32;
        let bytes = [0x01, 0x00, 0x08];
        let rc = unsafe {
            crimson_paver_read_from_bytes(
                bytes.as_ptr(),
                bytes.len(),
                &mut major,
                &mut minor,
                &mut patch,
                &mut build,
            )
        };
        assert_eq!(rc, error::BODY_PARSE);
        // Outputs must be untouched on failure.
        assert_eq!((major, minor, patch, build), (0, 0, 0, 0));
    }

    #[test]
    fn read_from_bytes_null_out_pointers_null_arg() {
        let mut a = 0u16;
        let mut b = 0u16;
        let mut c = 0u16;
        let rc = unsafe {
            crimson_paver_read_from_bytes(
                PAVER_1_08_LIVE.as_ptr(),
                PAVER_1_08_LIVE.len(),
                &mut a,
                &mut b,
                &mut c,
                ptr::null_mut(),
            )
        };
        assert_eq!(rc, error::NULL_ARG);
    }

    #[test]
    fn read_from_file_via_install_root_auto_appends_meta_paver() {
        let game_root = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert")
            });
        if !game_root.is_dir() {
            return;
        }
        let path_c = CString::new(game_root.to_string_lossy().as_bytes()).unwrap();
        let mut major = 0u16;
        let mut minor = 0u16;
        let mut patch = 0u16;
        let mut build = 0u32;
        let rc = unsafe {
            crimson_paver_read_from_file(
                path_c.as_ptr(),
                &mut major,
                &mut minor,
                &mut patch,
                &mut build,
            )
        };
        assert_eq!(rc, error::OK);
        // Assert the live install's (major, minor) matches the parser's
        // target — i.e. the dev box is on the patch this build supports. Both
        // halves drive off the constants, so the single Rust bump keeps this
        // test honest (no separate edit).
        assert_eq!(
            major, PARSER_TARGET_GAMEDATA_MAJOR,
            "live game install major should match PARSER_TARGET_GAMEDATA_MAJOR in this test environment",
        );
        assert_eq!(
            minor, PARSER_TARGET_GAMEDATA_MINOR,
            "live game install minor should match PARSER_TARGET_GAMEDATA_MINOR in this test environment",
        );
        // A patch-level layout move raises the floor, and
        // an install below it fails here. The floor is 0 right after a minor
        // bump, which makes this check trivially true until it moves.
        #[allow(clippy::absurd_extreme_comparisons)]
        let at_or_above_floor = patch >= PARSER_MIN_GAMEDATA_PATCH;
        assert!(
            at_or_above_floor,
            "live game install patch {patch} is below PARSER_MIN_GAMEDATA_PATCH {PARSER_MIN_GAMEDATA_PATCH}",
        );
    }

    #[test]
    fn parser_min_gamedata_patch_returns_constant() {
        assert_eq!(
            crimson_parser_min_gamedata_patch(),
            PARSER_MIN_GAMEDATA_PATCH
        );
    }

    #[test]
    fn parser_target_gamedata_major_returns_constant() {
        assert_eq!(
            crimson_parser_target_gamedata_major(),
            PARSER_TARGET_GAMEDATA_MAJOR
        );
    }

    #[test]
    fn parser_target_gamedata_minor_returns_constant() {
        assert_eq!(
            crimson_parser_target_gamedata_minor(),
            PARSER_TARGET_GAMEDATA_MINOR
        );
    }

    #[test]
    fn compatible_minors_includes_target() {
        assert!(
            COMPATIBLE_GAMEDATA_MINORS.contains(&PARSER_TARGET_GAMEDATA_MINOR),
            "the target minor must always be in the compatible set",
        );
    }

    #[test]
    fn compatible_minors_first_call_sizing_then_fill() {
        // Sizing call: null buffer / cap 0 reports the count via `out_count`.
        // The set always has the target minor, so cap 0 < count ⇒
        // BUFFER_TOO_SMALL (same convention as the other buffer surfaces — the
        // caller reads the count and resizes regardless of the rc).
        let mut count: usize = 0;
        let rc = unsafe {
            crimson_parser_compatible_gamedata_minors(ptr::null_mut(), 0, &mut count)
        };
        assert_eq!(count, COMPATIBLE_GAMEDATA_MINORS.len());
        assert!(count >= 1, "target minor is always present");
        assert_eq!(rc, error::BUFFER_TOO_SMALL);

        // Second call with an exact-size buffer: OK, filled with the allow-list.
        let mut buf = vec![0u16; count];
        let mut c2: usize = 0;
        let rc = unsafe {
            crimson_parser_compatible_gamedata_minors(buf.as_mut_ptr(), buf.len(), &mut c2)
        };
        assert_eq!(rc, error::OK);
        assert_eq!(c2, count);
        assert_eq!(buf.as_slice(), COMPATIBLE_GAMEDATA_MINORS);

        // Over-size buffer is also OK (cap >= count).
        let mut big = vec![0u16; count + 3];
        let mut c3: usize = 0;
        let rc = unsafe {
            crimson_parser_compatible_gamedata_minors(big.as_mut_ptr(), big.len(), &mut c3)
        };
        assert_eq!(rc, error::OK);
        assert_eq!(c3, count);
        assert_eq!(&big[..count], COMPATIBLE_GAMEDATA_MINORS);
    }

    #[test]
    fn compatible_minors_null_out_count_is_null_arg() {
        let mut buf = [0u16; 4];
        let rc = unsafe {
            crimson_parser_compatible_gamedata_minors(buf.as_mut_ptr(), buf.len(), ptr::null_mut())
        };
        assert_eq!(rc, error::NULL_ARG);
    }

    #[test]
    fn read_from_file_missing_path_returns_not_found() {
        let path_c = CString::new(r"Z:\definitely-not-a-real-path\meta\0.paver").unwrap();
        let mut major = 0u16;
        let mut minor = 0u16;
        let mut patch = 0u16;
        let mut build = 0u32;
        let rc = unsafe {
            crimson_paver_read_from_file(
                path_c.as_ptr(),
                &mut major,
                &mut minor,
                &mut patch,
                &mut build,
            )
        };
        assert_eq!(rc, error::NOT_FOUND);
    }

    /// The return code and the four outputs, which start as recognisable
    /// values.
    fn read_file(path: &CStr) -> (i32, u16, u16, u16, u32) {
        let (mut major, mut minor, mut patch, mut build) = (901, 902, 903, 904);
        let rc = unsafe {
            crimson_paver_read_from_file(path.as_ptr(), &mut major, &mut minor, &mut patch, &mut build)
        };
        (rc, major, minor, patch, build)
    }

    /// The install root and the stamp's own path read the same stamp, and a
    /// 2.04+ stamp takes its build from behind the DLC list.
    #[test]
    fn read_from_file_takes_the_root_or_the_file() {
        let root = tempfile::tempdir().unwrap();
        let meta = root.path().join("meta");
        std::fs::create_dir(&meta).unwrap();
        let file = meta.join("0.paver");
        let c = |p: &std::path::Path| CString::new(p.to_str().unwrap()).unwrap();

        std::fs::write(&file, PAVER_1_09_LIVE).unwrap();
        for path in [root.path(), &file] {
            assert_eq!(read_file(&c(path)), (error::OK, 1, 9, 0, 0xbbf34824));
        }

        let mut dlc_stamp = vec![2, 0, 7, 0, 3, 0, 1, 0, 0, 0];
        dlc_stamp.extend(crate::test_synthetic::lp("dlc_xx"));
        dlc_stamp.extend([9, 0, 0, 0, 0x44, 0x33, 0x22, 0x11]);
        std::fs::write(&file, dlc_stamp).unwrap();
        assert_eq!(read_file(&c(root.path())), (error::OK, 2, 7, 3, 0x1122_3344));
    }

    /// Each failure has its own code and leaves the outputs alone.
    #[test]
    fn read_from_file_failures_leave_the_outputs() {
        let root = tempfile::tempdir().unwrap();
        let root_c = CString::new(root.path().to_str().unwrap()).unwrap();
        let untouched = |rc| (rc, 901, 902, 903, 904);
        assert_eq!(read_file(c"\xFF"), untouched(error::INVALID_PATH));
        assert_eq!(read_file(&root_c), untouched(error::NOT_FOUND), "no meta/0.paver");

        let stamp = root.path().join("meta").join("0.paver");
        std::fs::create_dir_all(&stamp).unwrap();
        assert_eq!(read_file(&root_c), untouched(error::IO), "a directory cannot be read as a file");
        std::fs::remove_dir(&stamp).unwrap();
        std::fs::write(&stamp, &PAVER_1_08_LIVE[..9]).unwrap();
        assert_eq!(read_file(&root_c), untouched(error::BODY_PARSE), "nine bytes");
        std::fs::write(&stamp, [&PAVER_1_08_LIVE[..], &[0xEE; 6]].concat()).unwrap();
        assert_eq!(read_file(&root_c), untouched(error::BODY_PARSE), "six unknown bytes behind the stamp");
    }

    #[test]
    fn null_arguments_are_refused() {
        let (mut a, mut b, mut c, mut d) = (0u16, 0u16, 0u16, 0u32);
        let (n16, n32) = (ptr::null_mut(), ptr::null_mut());
        let path = c"x".as_ptr();
        unsafe {
            assert_eq!(crimson_paver_read_from_file(ptr::null(), &mut a, &mut b, &mut c, &mut d), error::NULL_ARG);
            assert_eq!(crimson_paver_read_from_file(path, n16, &mut b, &mut c, &mut d), error::NULL_ARG);
            assert_eq!(crimson_paver_read_from_file(path, &mut a, n16, &mut c, &mut d), error::NULL_ARG);
            assert_eq!(crimson_paver_read_from_file(path, &mut a, &mut b, n16, &mut d), error::NULL_ARG);
            assert_eq!(crimson_paver_read_from_file(path, &mut a, &mut b, &mut c, n32), error::NULL_ARG);
            // Null data with a length is a mistake; without one it is an empty
            // stamp.
            assert_eq!(crimson_paver_read_from_bytes(ptr::null(), 10, &mut a, &mut b, &mut c, &mut d), error::NULL_ARG);
            assert_eq!(crimson_paver_read_from_bytes(ptr::null(), 0, &mut a, &mut b, &mut c, &mut d), error::BODY_PARSE);
        }
    }

    /// The one-call gate: the target version passes, and another major or an
    /// unlisted minor does not.
    #[test]
    fn parser_supports_is_one_or_zero() {
        let (major, minor) = (PARSER_TARGET_GAMEDATA_MAJOR, PARSER_TARGET_GAMEDATA_MINOR);
        assert_eq!(crimson_parser_supports(major, minor, PARSER_MIN_GAMEDATA_PATCH), 1);
        assert_eq!(crimson_parser_supports(major + 1, minor, PARSER_MIN_GAMEDATA_PATCH), 0);
        assert_eq!(crimson_parser_supports(major, u16::MAX, PARSER_MIN_GAMEDATA_PATCH), 0);
    }
}
