//! The contract the table bridges share, checked on hand-built tables.
//!
//! Every bridge is the same six functions over a different table: load, free,
//! count, look a name up by key, list a row by index. One harness checks that
//! contract; [`bridge_tests!`] instantiates it per bridge with what differs —
//! the count and key widths, the longest name the parser takes, and whether
//! the file loader is given the header path or finds the header next to the
//! body. What a single table adds (group keys, relation lists, PALOC chains)
//! follows after the instances.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;
use std::ptr;

use super::error;
use super::paloc::{CrimsonPalocHandle, crimson_paloc_free, crimson_paloc_load_from_bytes};
use crate::test_synthetic::{Row, lp, row, table_206, table_legacy};

type Rows = Vec<(u32, String)>;
type LoadPair<H> = unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut *mut H) -> i32;
type LoadBody<H> = unsafe extern "C" fn(*const u8, usize, *mut *mut H) -> i32;
type LoadPairFiles<H> = unsafe extern "C" fn(*const c_char, *const c_char, *mut *mut H) -> i32;
type LoadBodyFile<H> = unsafe extern "C" fn(*const c_char, *mut *mut H) -> i32;
type Lookup<H> = unsafe extern "C" fn(*const H, u32, *mut u8, usize, *mut usize) -> i32;
type GetEntry<H> = unsafe extern "C" fn(*const H, u32, *mut u32, *mut u8, usize, *mut usize) -> i32;
type DisplayName<H> =
    unsafe extern "C" fn(*const H, *const CrimsonPalocHandle, u32, u32, *mut u8, usize, *mut usize) -> i32;
type MergeDlc<H> = unsafe extern "C" fn(*mut H, *const u8, usize, *const u8, usize, *mut u32) -> i32;
type EntrySource<H> = unsafe extern "C" fn(*const H, u32, *mut u32) -> i32;

/// One bridge: its table's shape and its C functions.
struct Bridge<H> {
    count_width: usize,
    key_width: usize,
    /// The longest name the parser keeps; `None` when a 2.06 header's names
    /// are taken as they are.
    max_name: Option<usize>,
    /// The core parser behind the bridge, `(body, header)` to rows.
    parse: fn(&[u8], &[u8]) -> Rows,
    load: LoadPair<H>,
    free: unsafe extern "C" fn(*mut H),
    entry_count: unsafe extern "C" fn(*const H, *mut u32) -> i32,
    lookup: Lookup<H>,
    get_entry: GetEntry<H>,
}

/// A live handle, freed on drop.
struct Loaded<H> {
    h: *mut H,
    free: unsafe extern "C" fn(*mut H),
}

impl<H> Drop for Loaded<H> {
    fn drop(&mut self) {
        unsafe { (self.free)(self.h) }
    }
}

/// A non-null pointer no call may leave in an output it has to reset.
fn junk<T>() -> *mut T {
    ptr::dangling_mut::<T>()
}

/// Call a two-call string getter both ways and return the string, or the
/// error. Checks the sizing contract: `required` counts the NUL, one byte less
/// is refused, and the string ends in a NUL. An error leaves `required` 0.
fn read_string(mut call: impl FnMut(*mut u8, usize, *mut usize) -> i32) -> Result<String, i32> {
    let mut required = usize::MAX;
    let rc = call(ptr::null_mut(), 0, &mut required);
    if rc != error::BUFFER_TOO_SMALL {
        assert_ne!(rc, error::OK, "a zero-length buffer cannot hold the NUL");
        assert_eq!(required, 0, "required after error {rc}");
        return Err(rc);
    }
    let mut buf = vec![0xAAu8; required];
    let mut again = 0;
    assert_eq!(call(buf.as_mut_ptr(), required - 1, &mut again), error::BUFFER_TOO_SMALL);
    assert_eq!(again, required);
    assert_eq!(call(buf.as_mut_ptr(), required, &mut again), error::OK);
    assert_eq!(again, required);
    let s = CStr::from_bytes_with_nul(&buf).expect("one NUL, at the end").to_str().unwrap();
    Ok(s.to_owned())
}

impl<H> Bridge<H> {
    fn load(&self, body: &[u8], header: &[u8]) -> Result<Loaded<H>, i32> {
        self.finish(|out| unsafe { (self.load)(body.as_ptr(), body.len(), header.as_ptr(), header.len(), out) })
    }

    /// Run a loader. An error must reset the handle to null.
    fn finish(&self, call: impl FnOnce(*mut *mut H) -> i32) -> Result<Loaded<H>, i32> {
        let mut h = junk::<H>();
        let rc = call(&mut h);
        if rc != error::OK {
            assert!(h.is_null(), "handle left set after error {rc}");
            return Err(rc);
        }
        assert!(!h.is_null() && h != junk::<H>());
        Ok(Loaded { h, free: self.free })
    }

    fn name(&self, l: &Loaded<H>, key: u32) -> Result<String, i32> {
        read_string(|b, n, r| unsafe { (self.lookup)(l.h, key, b, n, r) })
    }

    fn entry(&self, l: &Loaded<H>, idx: u32) -> Result<(u32, String), i32> {
        let mut key = 0xDEAD_BEEF;
        let name = read_string(|b, n, r| unsafe { (self.get_entry)(l.h, idx, &mut key, b, n, r) });
        if name.is_err() {
            assert_eq!(key, 0, "out_key after an error");
        }
        Ok((key, name?))
    }

    /// Every row the handle lists.
    fn rows(&self, l: &Loaded<H>) -> Rows {
        let mut count = u32::MAX;
        assert_eq!(unsafe { (self.entry_count)(l.h, &mut count) }, error::OK);
        (0..count).map(|i| self.entry(l, i).unwrap()).collect()
    }

    /// Three keys that use the whole key width.
    fn keys(&self) -> [u32; 3] {
        match self.key_width {
            1 => [0x40, 0xF3, 0x07],
            2 => [0x4243, 0xFFF3, 0x0007],
            _ => [1_000_001, 0xFFF3_4567, 7],
        }
    }

    fn table(&self, rows: &[Row]) -> (Vec<u8>, Vec<u8>) {
        table_206(rows, self.count_width, self.key_width)
    }

    fn legacy(&self, rows: &[Row]) -> (Vec<u8>, Vec<u8>) {
        table_legacy(rows, self.count_width, self.key_width)
    }
}

/// The rest of a row: the asset path that opens a `gimmickinfo` row, then
/// zeros. Long enough for every table that reads fields out of it.
fn rest() -> Vec<u8> {
    let mut b = vec![0];
    b.extend(lp("/object/a.prefab"));
    b.extend([0; 48]);
    b
}

fn owned(rows: &[(u32, &str)]) -> Rows {
    rows.iter().map(|&(k, n)| (k, n.to_owned())).collect()
}

// ── Checks every bridge passes ─────────────────────────────────────────────

fn resolves_rows<H>(b: &Bridge<H>) {
    let [k0, k1, k2] = b.keys();
    let (body, header) =
        b.table(&[row(k0.into(), "Alpha_Row", rest()), row(k1.into(), "Beta Ⅲ", rest()), row(k2.into(), "C", rest())]);
    let l = b.load(&body, &header).unwrap();
    assert_eq!(b.rows(&l), owned(&[(k0, "Alpha_Row"), (k1, "Beta Ⅲ"), (k2, "C")]), "header order, keys widened");
    for (key, name) in [(k0, "Alpha_Row"), (k1, "Beta Ⅲ"), (k2, "C")] {
        assert_eq!(b.name(&l, key).as_deref(), Ok(name));
    }
    assert_eq!(b.name(&l, 8), Err(error::NOT_FOUND));
    if b.key_width < 4 {
        assert_eq!(b.name(&l, k0 | 1 << (8 * b.key_width)), Err(error::NOT_FOUND), "a wide key is not masked");
    }
    assert_eq!(b.entry(&l, 3), Err(error::OUT_OF_RANGE));
}

fn first_row_of_a_repeated_key_wins<H>(b: &Bridge<H>) {
    let [k0, k1, _] = b.keys();
    let (body, header) =
        b.table(&[row(k0.into(), "First_Row", rest()), row(k1.into(), "Other_Row", rest()), row(k0.into(), "Late_Row", rest())]);
    let l = b.load(&body, &header).unwrap();
    assert_eq!(b.rows(&l), owned(&[(k0, "First_Row"), (k1, "Other_Row")]));
    assert_eq!(b.name(&l, k0).as_deref(), Ok("First_Row"));
}

/// A table that does not read is an error, never `OK` with nothing in it; a
/// table without rows is not an error.
fn unreadable_table_is_an_error<H>(b: &Bridge<H>) {
    let [k0, k1, _] = b.keys();
    let rows = [row(k0.into(), "Alpha_Row", rest()), row(k1.into(), "Beta_Row", rest())];
    let (body, header) = b.table(&rows);
    let refused = |body: &[u8], header: &[u8], why: &str| {
        assert_eq!(b.load(body, header).err(), Some(error::BODY_PARSE), "{why}");
    };
    let mut other_key = header.clone();
    other_key[b.count_width] ^= 1;
    refused(&body, &other_key, "header key disagrees with the body row");
    refused(&body[..body.len() - 1], &header, "body cut short");
    refused(&body, &header[..header.len() - 1], "header cut short");
    refused(&body, &[], "no header");
    let (old_body, old_header) = b.legacy(&rows);
    refused(&old_body, &old_header, "the pre-2.06 layout");

    let (body, header) = b.table(&[]);
    assert_eq!(b.rows(&b.load(&body, &header).unwrap()), []);
    let empty = b.finish(|out| unsafe { (b.load)(ptr::null(), 0, ptr::null(), 0, out) }).unwrap();
    assert_eq!(b.rows(&empty), []);
}

fn name_length_limit<H>(b: &Bridge<H>) {
    let [k0, k1, k2] = b.keys();
    let limit = b.max_name.unwrap_or(300);
    let (longest, over) = ("n".repeat(limit), "n".repeat(limit + 1));
    let (body, header) =
        b.table(&[row(k0.into(), &longest, rest()), row(k1.into(), &over, rest()), row(k2.into(), "", rest())]);
    let l = b.load(&body, &header).unwrap();
    let mut expected = owned(&[(k0, &longest)]);
    if b.max_name.is_none() {
        expected.extend(owned(&[(k1, &over), (k2, "")]));
    }
    assert_eq!(b.rows(&l), expected);

    if b.max_name.is_some() {
        let (body, header) = b.table(&[row(k0.into(), &over, rest())]);
        assert_eq!(b.load(&body, &header).err(), Some(error::BODY_PARSE), "rows listed, none kept");
    }
}

fn null_arguments_are_refused<H>(b: &Bridge<H>) {
    let [k0, ..] = b.keys();
    let (body, header) = b.table(&[row(k0.into(), "Alpha_Row", rest())]);
    let l = b.load(&body, &header).unwrap();
    let (n, hn) = (body.len(), header.len());
    let (body, header) = (body.as_ptr(), header.as_ptr());
    let (mut out, mut key, mut req, mut byte) = (ptr::null_mut::<H>(), 0u32, 0usize, 0u8);
    unsafe {
        assert_eq!((b.load)(body, n, header, hn, ptr::null_mut()), error::NULL_ARG);
        assert_eq!((b.load)(ptr::null(), n, header, hn, &mut out), error::NULL_ARG);
        assert_eq!((b.load)(body, n, ptr::null(), hn, &mut out), error::NULL_ARG);
        assert!(out.is_null());

        assert_eq!((b.entry_count)(ptr::null(), &mut key), error::NULL_ARG);
        assert_eq!((b.entry_count)(l.h, ptr::null_mut()), error::NULL_ARG);

        assert_eq!((b.lookup)(ptr::null(), k0, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!((b.lookup)(l.h, k0, &mut byte, 1, ptr::null_mut()), error::NULL_ARG);
        assert_eq!((b.lookup)(l.h, k0, ptr::null_mut(), 1, &mut req), error::NULL_ARG);

        assert_eq!((b.get_entry)(ptr::null(), 0, &mut key, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!((b.get_entry)(l.h, 0, ptr::null_mut(), &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!((b.get_entry)(l.h, 0, &mut key, &mut byte, 1, ptr::null_mut()), error::NULL_ARG);
        assert_eq!((b.get_entry)(l.h, 0, &mut key, ptr::null_mut(), 1, &mut req), error::NULL_ARG);
        // Freeing null does nothing.
        (b.free)(ptr::null_mut());
    }
}

/// The core parser of a table read through its index: the same rows from
/// either layout, and a damaged row costs that row alone.
fn index_parser<H>(b: &Bridge<H>) {
    let [k0, k1, k2] = b.keys();
    let rows = [row(k0.into(), "Alpha_Row", rest()), row(k1.into(), "Beta Ⅲ", rest()), row(k2.into(), "C", rest())];
    let all = owned(&[(k0, "Alpha_Row"), (k1, "Beta Ⅲ"), (k2, "C")]);
    let without_middle = owned(&[(k0, "Alpha_Row"), (k2, "C")]);
    let (body, header) = b.table(&rows);
    assert_eq!((b.parse)(&body, &header), all, "2.06 layout");
    let (body, header) = b.legacy(&rows);
    assert_eq!((b.parse)(&body, &header), all, "pre-2.06 layout");

    let entry = b.count_width + b.key_width + 4;
    let offset_at = entry + b.key_width;
    let mut other_key = header.clone();
    other_key[entry] ^= 1;
    assert_eq!((b.parse)(&body, &other_key), without_middle, "index key disagrees with the row");
    let mut past_end = header.clone();
    past_end[offset_at..offset_at + 4].copy_from_slice(&(body.len() as u32).to_le_bytes());
    assert_eq!((b.parse)(&body, &past_end), without_middle, "offset at the end of the body");
    let start = u32::from_le_bytes(header[offset_at..offset_at + 4].try_into().unwrap()) as usize;
    let mut long_name = body.clone();
    long_name[start..start + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!((b.parse)(&long_name, &header), without_middle, "name length past the body");

    let (one_body, mut one_header) = b.legacy(&rows[..1]);
    let at = b.count_width + b.key_width;
    one_header[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!((b.parse)(&one_body, &one_header), [], "offset far past the body");

    assert_eq!((b.parse)(&body, &header[..header.len() - 1]), [], "index cut short");
    let mut long = header.clone();
    long.push(0);
    assert_eq!((b.parse)(&body, &long), [], "a byte after the index");
    assert_eq!((b.parse)(&body, &header[..1]), [], "no whole count");
}

/// The core parser of a table read through its 2.06 header or, without one, by
/// scanning the body: the header lists rows the scan rules refuse.
fn header_or_scan_parser<H>(b: &Bridge<H>) {
    let rows = [row(0xFFFF_1234, "a,b", rest()), row(1_000_001, "Alpha_Row", rest())];
    let (body, header) = b.table(&rows);
    assert_eq!((b.parse)(&body, &header), owned(&[(0xFFFF_1234, "a,b"), (1_000_001, "Alpha_Row")]));
    let (body, header) = b.legacy(&rows);
    assert_eq!((b.parse)(&body, &header), owned(&[(1_000_001, "Alpha_Row")]));
}

// ── Loading from disk ──────────────────────────────────────────────────────

fn c_path(p: &Path) -> CString {
    CString::new(p.to_str().unwrap()).unwrap()
}

/// A path no `CStr::to_str` accepts.
fn not_utf8() -> CString {
    CString::new([b'a', 0xFF]).unwrap()
}

fn loads_a_pair_of_files<H>(b: &Bridge<H>, load: LoadPairFiles<H>) {
    let [k0, k1, _] = b.keys();
    let (body, header) = b.table(&[row(k0.into(), "Alpha_Row", rest()), row(k1.into(), "Beta_Row", rest())]);
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, bytes: &[u8]| {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        c_path(&p)
    };
    let (bp, hp) = (file("t.staticinfobody", &body), file("t.staticinfoheader", &header));
    let short = file("short.staticinfobody", &body[..body.len() - 1]);
    let missing = c_path(&dir.path().join("missing"));
    let bad = not_utf8();
    let run = |bp: &CStr, hp: &CStr| b.finish(|out| unsafe { load(bp.as_ptr(), hp.as_ptr(), out) });

    let l = run(&bp, &hp).unwrap();
    assert_eq!(b.rows(&l), owned(&[(k0, "Alpha_Row"), (k1, "Beta_Row")]));
    assert_eq!(run(&missing, &hp).err(), Some(error::IO));
    assert_eq!(run(&bp, &missing).err(), Some(error::IO));
    assert_eq!(run(&bad, &hp).err(), Some(error::INVALID_PATH));
    assert_eq!(run(&bp, &bad).err(), Some(error::INVALID_PATH));
    assert_eq!(run(&short, &hp).err(), Some(error::BODY_PARSE));
    let mut out = ptr::null_mut();
    unsafe {
        assert_eq!(load(ptr::null(), hp.as_ptr(), &mut out), error::NULL_ARG);
        assert_eq!(load(bp.as_ptr(), ptr::null(), &mut out), error::NULL_ARG);
        assert_eq!(load(bp.as_ptr(), hp.as_ptr(), ptr::null_mut()), error::NULL_ARG);
    }
}

fn loads_a_file_with_its_sibling_header<H>(b: &Bridge<H>, load: LoadBodyFile<H>) {
    // The scan refuses this key and name, so the row shows the header was read.
    let rows = [row(0xFFFF_1234, "a,b", rest())];
    let expected = owned(&[(0xFFFF_1234, "a,b")]);
    let (body, header) = b.table(&rows);
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let run = |p: &Path| {
        let p = c_path(p);
        b.finish(|out| unsafe { load(p.as_ptr(), out) })
    };
    for (bn, hn) in [("t.staticinfobody", "t.staticinfoheader"), ("t.pabgb", "t.pabgh")] {
        std::fs::write(path(bn), &body).unwrap();
        assert_eq!(run(&path(bn)).err(), Some(error::BODY_PARSE), "{bn} without its header has no names");
        std::fs::write(path(hn), &header).unwrap();
        assert_eq!(b.rows(&run(&path(bn)).unwrap()), expected, "{bn}");
        std::fs::write(path(hn), &header[..header.len() - 1]).unwrap();
        assert_eq!(run(&path(bn)).err(), Some(error::BODY_PARSE), "{bn} with a header that does not match");
    }
    // A header that is there but cannot be read is not "no header".
    std::fs::write(path("d.pabgb"), &body).unwrap();
    std::fs::create_dir(path("d.pabgh")).unwrap();
    assert_eq!(run(&path("d.pabgb")).err(), Some(error::IO));

    let (old_body, _) = b.legacy(&[row(1_000_001, "Alpha_Row", rest())]);
    std::fs::write(path("old.pabgb"), &old_body).unwrap();
    assert_eq!(b.rows(&run(&path("old.pabgb")).unwrap()), owned(&[(1_000_001, "Alpha_Row")]), "names in the body");

    assert_eq!(run(&path("missing.pabgb")).err(), Some(error::IO));
    let bad = not_utf8();
    assert_eq!(b.finish(|out| unsafe { load(bad.as_ptr(), out) }).err(), Some(error::INVALID_PATH));
    let mut out = ptr::null_mut();
    unsafe {
        assert_eq!(load(ptr::null(), &mut out), error::NULL_ARG);
        assert_eq!(load(bad.as_ptr(), ptr::null_mut()), error::NULL_ARG);
    }
}

/// The loader without a header reads a body that carries its names, and
/// refuses a 2.06 body, which has none.
fn loads_a_body_alone<H>(b: &Bridge<H>, load: LoadBody<H>) {
    let rows = [row(1_000_001, "Alpha_Row", rest()), row(1_000_002, "Beta_Row", rest()), row(1_000_001, "Late_Row", rest())];
    let run = |body: &[u8]| b.finish(|out| unsafe { load(body.as_ptr(), body.len(), out) });
    let l = run(&b.legacy(&rows).0).unwrap();
    assert_eq!(b.rows(&l), owned(&[(1_000_001, "Alpha_Row"), (1_000_002, "Beta_Row")]));
    assert_eq!(b.name(&l, 1_000_001).as_deref(), Ok("Alpha_Row"));
    assert_eq!(run(&b.table(&rows).0).err(), Some(error::BODY_PARSE));
}

// ── The bridges ────────────────────────────────────────────────────────────

macro_rules! rows {
    ($entries:expr) => {
        $entries.into_iter().map(|e| (e.key, e.name)).collect()
    };
}

macro_rules! bridge_tests {
    (
        $module:ident: $src:ident::$Handle:ident,
        widths = ($cw:expr, $kw:expr), max_name = $max:expr,
        parse = $parse:expr,
        load = $load:ident,
        free = $free:ident,
        entry_count = $count:ident,
        lookup = $lookup:ident,
        get_entry = $get:ident,
        $kind:ident = $file:ident,
        $(scan = $scan:ident,)?
    ) => {
        mod $module {
            use super::*;
            use crate::$src;
            use crate::c_abi::$src as abi;

            pub(super) fn bridge() -> Bridge<abi::$Handle> {
                Bridge {
                    count_width: $cw,
                    key_width: $kw,
                    max_name: $max,
                    parse: $parse,
                    load: abi::$load,
                    free: abi::$free,
                    entry_count: abi::$count,
                    lookup: abi::$lookup,
                    get_entry: abi::$get,
                }
            }

            #[test]
            fn rows_resolve_by_key_and_by_index() {
                resolves_rows(&bridge());
            }

            #[test]
            fn first_row_of_a_repeated_key_wins() {
                super::first_row_of_a_repeated_key_wins(&bridge());
            }

            #[test]
            fn unreadable_table_is_an_error() {
                super::unreadable_table_is_an_error(&bridge());
            }

            #[test]
            fn names_are_kept_up_to_the_limit() {
                name_length_limit(&bridge());
            }

            #[test]
            fn null_arguments_are_refused() {
                super::null_arguments_are_refused(&bridge());
            }

            bridge_tests!(@$kind $file $($scan)?);
        }
    };
    (@pair_files $file:ident) => {
        #[test]
        fn parser_reads_both_layouts_and_skips_damaged_rows() {
            index_parser(&bridge());
        }

        #[test]
        fn loads_a_pair_of_files() {
            super::loads_a_pair_of_files(&bridge(), abi::$file);
        }
    };
    (@sibling_file $file:ident $scan:ident) => {
        #[test]
        fn parser_takes_rows_from_the_header_or_scans() {
            header_or_scan_parser(&bridge());
        }

        #[test]
        fn loads_a_file_with_its_sibling_header() {
            super::loads_a_file_with_its_sibling_header(&bridge(), abi::$file);
        }

        #[test]
        fn loads_a_body_alone() {
            super::loads_a_body_alone(&bridge(), abi::$scan);
        }
    };
}

bridge_tests! {
    region_info: region_info::CrimsonRegionInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(region_info::parse_region_info_lossy(b, h)),
    load = crimson_region_info_load_from_bytes,
    free = crimson_region_info_free,
    entry_count = crimson_region_info_entry_count,
    lookup = crimson_region_info_lookup_string_key,
    get_entry = crimson_region_info_get_entry,
    pair_files = crimson_region_info_load_from_file,
}

bridge_tests! {
    trigger_region_info: trigger_region_info::CrimsonTriggerRegionInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(trigger_region_info::parse_trigger_region_info_lossy(b, h)),
    load = crimson_trigger_region_info_load_from_bytes,
    free = crimson_trigger_region_info_free,
    entry_count = crimson_trigger_region_info_entry_count,
    lookup = crimson_trigger_region_info_lookup_string_key,
    get_entry = crimson_trigger_region_info_get_entry,
    pair_files = crimson_trigger_region_info_load_from_file,
}

bridge_tests! {
    craft_tool_info: craft_tool_info::CrimsonCraftToolInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(craft_tool_info::parse_craft_tool_info_lossy(b, h)),
    load = crimson_craft_tool_info_load_from_bytes,
    free = crimson_craft_tool_info_free,
    entry_count = crimson_craft_tool_info_entry_count,
    lookup = crimson_craft_tool_info_lookup_string_key,
    get_entry = crimson_craft_tool_info_get_entry,
    pair_files = crimson_craft_tool_info_load_from_file,
}

bridge_tests! {
    craft_tool_group_info: craft_tool_group_info::CrimsonCraftToolGroupInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(craft_tool_group_info::parse_craft_tool_group_info_lossy(b, h)),
    load = crimson_craft_tool_group_info_load_from_bytes,
    free = crimson_craft_tool_group_info_free,
    entry_count = crimson_craft_tool_group_info_entry_count,
    lookup = crimson_craft_tool_group_info_lookup_string_key,
    get_entry = crimson_craft_tool_group_info_get_entry,
    pair_files = crimson_craft_tool_group_info_load_from_file,
}

bridge_tests! {
    item_group_info: item_group_info::CrimsonItemGroupInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(item_group_info::parse_item_group_info_lossy(b, h)),
    load = crimson_item_group_info_load_from_bytes,
    free = crimson_item_group_info_free,
    entry_count = crimson_item_group_info_entry_count,
    lookup = crimson_item_group_info_lookup_string_key,
    get_entry = crimson_item_group_info_get_entry,
    pair_files = crimson_item_group_info_load_from_file,
}

bridge_tests! {
    gameplay_variable_info: gameplay_variable_info::CrimsonGamePlayVariableInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(gameplay_variable_info::parse_gameplay_variable_info_lossy(b, h)),
    load = crimson_gameplay_variable_info_load_from_bytes,
    free = crimson_gameplay_variable_info_free,
    entry_count = crimson_gameplay_variable_info_entry_count,
    lookup = crimson_gameplay_variable_info_lookup_string_key,
    get_entry = crimson_gameplay_variable_info_get_entry,
    pair_files = crimson_gameplay_variable_info_load_from_file,
}

bridge_tests! {
    game_advice_info: game_advice_info::CrimsonGameAdviceInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(game_advice_info::parse_game_advice_info_lossy(b, h)),
    load = crimson_game_advice_info_load_from_bytes,
    free = crimson_game_advice_info_free,
    entry_count = crimson_game_advice_info_entry_count,
    lookup = crimson_game_advice_info_lookup_string_key,
    get_entry = crimson_game_advice_info_get_entry,
    pair_files = crimson_game_advice_info_load_from_file,
}

bridge_tests! {
    game_advice_group_info: game_advice_group_info::CrimsonGameAdviceGroupInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(game_advice_group_info::parse_game_advice_group_info_lossy(b, h)),
    load = crimson_game_advice_group_info_load_from_bytes,
    free = crimson_game_advice_group_info_free,
    entry_count = crimson_game_advice_group_info_entry_count,
    lookup = crimson_game_advice_group_info_lookup_string_key,
    get_entry = crimson_game_advice_group_info_get_entry,
    pair_files = crimson_game_advice_group_info_load_from_file,
}

bridge_tests! {
    reserve_slot_info: reserve_slot_info::CrimsonReserveSlotInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(reserve_slot_info::parse_reserve_slot_info_lossy(b, h)),
    load = crimson_reserve_slot_info_load_from_bytes,
    free = crimson_reserve_slot_info_free,
    entry_count = crimson_reserve_slot_info_entry_count,
    lookup = crimson_reserve_slot_info_lookup_string_key,
    get_entry = crimson_reserve_slot_info_get_entry,
    pair_files = crimson_reserve_slot_info_load_from_file,
}

bridge_tests! {
    global_game_event_info: global_game_event_info::CrimsonGlobalGameEventInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(global_game_event_info::parse_global_game_event_info_lossy(b, h)),
    load = crimson_global_game_event_info_load_from_bytes,
    free = crimson_global_game_event_info_free,
    entry_count = crimson_global_game_event_info_entry_count,
    lookup = crimson_global_game_event_info_lookup_string_key,
    get_entry = crimson_global_game_event_info_get_entry,
    pair_files = crimson_global_game_event_info_load_from_file,
}

bridge_tests! {
    global_game_event_group_info: global_game_event_group_info::CrimsonGlobalGameEventGroupInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(global_game_event_group_info::parse_global_game_event_group_info_lossy(b, h)),
    load = crimson_global_game_event_group_info_load_from_bytes,
    free = crimson_global_game_event_group_info_free,
    entry_count = crimson_global_game_event_group_info_entry_count,
    lookup = crimson_global_game_event_group_info_lookup_string_key,
    get_entry = crimson_global_game_event_group_info_get_entry,
    pair_files = crimson_global_game_event_group_info_load_from_file,
}

bridge_tests! {
    house_info: house_info::CrimsonHouseInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(house_info::parse_house_info_lossy(b, h)),
    load = crimson_house_info_load_from_bytes,
    free = crimson_house_info_free,
    entry_count = crimson_house_info_entry_count,
    lookup = crimson_house_info_lookup_string_key,
    get_entry = crimson_house_info_get_entry,
    pair_files = crimson_house_info_load_from_file,
}

bridge_tests! {
    royal_supply_info: royal_supply_info::CrimsonRoyalSupplyInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(royal_supply_info::parse_royal_supply_info_lossy(b, h)),
    load = crimson_royal_supply_info_load_from_bytes,
    free = crimson_royal_supply_info_free,
    entry_count = crimson_royal_supply_info_entry_count,
    lookup = crimson_royal_supply_info_lookup_string_key,
    get_entry = crimson_royal_supply_info_get_entry,
    pair_files = crimson_royal_supply_info_load_from_file,
}

bridge_tests! {
    store_info: store_info::CrimsonStoreInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(store_info::parse_store_info_lossy(b, h)),
    load = crimson_store_info_load_from_bytes,
    free = crimson_store_info_free,
    entry_count = crimson_store_info_entry_count,
    lookup = crimson_store_info_lookup_string_key,
    get_entry = crimson_store_info_get_entry,
    pair_files = crimson_store_info_load_from_file,
}

bridge_tests! {
    mercenary_info: mercenary_info::CrimsonMercenaryInfoHandle,
    widths = (2, 1), max_name = Some(64),
    parse = |b, h| rows!(mercenary_info::parse_mercenary_info_lossy(b, h)),
    load = crimson_mercenary_info_load_from_bytes,
    free = crimson_mercenary_info_free,
    entry_count = crimson_mercenary_info_entry_count,
    lookup = crimson_mercenary_info_lookup_string_key,
    get_entry = crimson_mercenary_info_get_entry,
    pair_files = crimson_mercenary_info_load_from_file,
}

bridge_tests! {
    faction_info: faction_info::CrimsonFactionInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(faction_info::parse_faction_info_lossy(b, h)),
    load = crimson_faction_info_load_from_bytes,
    free = crimson_faction_info_free,
    entry_count = crimson_faction_info_entry_count,
    lookup = crimson_faction_info_lookup_string_key,
    get_entry = crimson_faction_info_get_entry,
    pair_files = crimson_faction_info_load_from_file,
}

bridge_tests! {
    faction_node_info: faction_node_info::CrimsonFactionNodeInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(faction_node_info::parse_faction_node_info_lossy(b, h)),
    load = crimson_factionnode_load_from_bytes,
    free = crimson_factionnode_free,
    entry_count = crimson_factionnode_entry_count,
    lookup = crimson_factionnode_lookup_string_key,
    get_entry = crimson_factionnode_get_entry,
    pair_files = crimson_factionnode_load_from_file,
}

bridge_tests! {
    faction_relation_group_info: faction_relation_group_info::CrimsonFactionRelationGroupInfoHandle,
    widths = (2, 2), max_name = Some(128),
    parse = |b, h| rows!(faction_relation_group_info::parse_faction_relation_group_info_lossy(b, h)),
    load = crimson_factionrelationgroup_load_from_bytes,
    free = crimson_factionrelationgroup_free,
    entry_count = crimson_factionrelationgroup_entry_count,
    lookup = crimson_factionrelationgroup_lookup_string_key,
    get_entry = crimson_factionrelationgroup_get_entry,
    pair_files = crimson_factionrelationgroup_load_from_file,
}

bridge_tests! {
    faction_spawn_data_info: faction_spawn_data_info::CrimsonFactionSpawnDataInfoHandle,
    widths = (2, 4), max_name = Some(128),
    parse = |b, h| rows!(faction_spawn_data_info::parse_faction_spawn_data_info_lossy(b, h)),
    load = crimson_factionspawndatainfo_load_from_bytes,
    free = crimson_factionspawndatainfo_free,
    entry_count = crimson_factionspawndatainfo_entry_count,
    lookup = crimson_factionspawndatainfo_lookup_string_key,
    get_entry = crimson_factionspawndatainfo_get_entry,
    pair_files = crimson_factionspawndatainfo_load_from_file,
}

bridge_tests! {
    quest_info_with_pabgh: quest_info::CrimsonQuestInfoHandle,
    widths = (4, 4), max_name = Some(256),
    parse = |b, h| rows!(quest_info::parse_quest_info_via_pabgh(h, b)),
    load = crimson_questinfo_load_from_bytes_with_pabgh,
    free = crimson_questinfo_free,
    entry_count = crimson_questinfo_entry_count,
    lookup = crimson_questinfo_lookup_string_key,
    get_entry = crimson_questinfo_get_entry,
    pair_files = crimson_questinfo_load_from_file_with_pabgh,
}

bridge_tests! {
    stage_info_with_pabgh: stage_info::CrimsonStageInfoHandle,
    widths = (4, 4), max_name = Some(256),
    parse = |b, h| rows!(stage_info::parse_stage_info_via_pabgh(h, b)),
    load = crimson_stageinfo_load_from_bytes_with_pabgh,
    free = crimson_stageinfo_free,
    entry_count = crimson_stageinfo_entry_count,
    lookup = crimson_stageinfo_lookup_string_key,
    get_entry = crimson_stageinfo_get_entry,
    pair_files = crimson_stageinfo_load_from_file_with_pabgh,
}

bridge_tests! {
    mission_info: mission_info::CrimsonMissionInfoHandle,
    widths = (2, 4), max_name = None,
    parse = |b, h| rows!(mission_info::parse_mission_info_lossy_with_header(b, h)),
    load = crimson_missioninfo_load_from_bytes_with_header,
    free = crimson_missioninfo_free,
    entry_count = crimson_missioninfo_entry_count,
    lookup = crimson_missioninfo_lookup_string_key,
    get_entry = crimson_missioninfo_get_entry,
    sibling_file = crimson_missioninfo_load_from_file,
    scan = crimson_missioninfo_load_from_bytes,
}

bridge_tests! {
    quest_info: quest_info::CrimsonQuestInfoHandle,
    widths = (4, 4), max_name = None,
    parse = |b, h| rows!(quest_info::parse_quest_info_lossy_with_header(b, h)),
    load = crimson_questinfo_load_from_bytes_with_header,
    free = crimson_questinfo_free,
    entry_count = crimson_questinfo_entry_count,
    lookup = crimson_questinfo_lookup_string_key,
    get_entry = crimson_questinfo_get_entry,
    sibling_file = crimson_questinfo_load_from_file,
    scan = crimson_questinfo_load_from_bytes,
}

bridge_tests! {
    quest_gauge_info: quest_gauge_info::CrimsonQuestGaugeInfoHandle,
    widths = (2, 4), max_name = None,
    parse = |b, h| rows!(quest_gauge_info::parse_quest_gauge_info_lossy_with_header(b, h)),
    load = crimson_questgaugeinfo_load_from_bytes_with_header,
    free = crimson_questgaugeinfo_free,
    entry_count = crimson_questgaugeinfo_entry_count,
    lookup = crimson_questgaugeinfo_lookup_string_key,
    get_entry = crimson_questgaugeinfo_get_entry,
    sibling_file = crimson_questgaugeinfo_load_from_file,
    scan = crimson_questgaugeinfo_load_from_bytes,
}

bridge_tests! {
    stage_info: stage_info::CrimsonStageInfoHandle,
    widths = (4, 4), max_name = None,
    parse = |b, h| rows!(stage_info::parse_stage_info_lossy_with_header(b, h)),
    load = crimson_stageinfo_load_from_bytes_with_header,
    free = crimson_stageinfo_free,
    entry_count = crimson_stageinfo_entry_count,
    lookup = crimson_stageinfo_lookup_string_key,
    get_entry = crimson_stageinfo_get_entry,
    sibling_file = crimson_stageinfo_load_from_file,
    scan = crimson_stageinfo_load_from_bytes,
}

bridge_tests! {
    knowledge_info: knowledge_info::CrimsonKnowledgeInfoHandle,
    widths = (2, 4), max_name = None,
    parse = |b, h| rows!(knowledge_info::parse_knowledge_info_lossy_with_header(b, h)),
    load = crimson_knowledgeinfo_load_from_bytes_with_header,
    free = crimson_knowledgeinfo_free,
    entry_count = crimson_knowledgeinfo_entry_count,
    lookup = crimson_knowledgeinfo_lookup_string_key,
    get_entry = crimson_knowledgeinfo_get_entry,
    sibling_file = crimson_knowledgeinfo_load_from_file,
    scan = crimson_knowledgeinfo_load_from_bytes,
}

bridge_tests! {
    gimmick_info: gimmick_info::CrimsonGimmickInfoHandle,
    widths = (2, 4), max_name = None,
    parse = |b, h| rows!(gimmick_info::parse_gimmick_info_lossy_with_header(b, h)),
    load = crimson_gimmickinfo_load_from_bytes_with_header,
    free = crimson_gimmickinfo_free,
    entry_count = crimson_gimmickinfo_entry_count,
    lookup = crimson_gimmickinfo_lookup_string_key,
    get_entry = crimson_gimmickinfo_get_entry,
    sibling_file = crimson_gimmickinfo_load_from_file,
    scan = crimson_gimmickinfo_load_from_bytes,
}

bridge_tests! {
    sub_level_info: sub_level_info::CrimsonSubLevelInfoHandle,
    widths = (2, 4), max_name = None,
    parse = |b, h| rows!(sub_level_info::parse_sub_level_info_lossy_with_header(b, h)),
    load = crimson_sublevelinfo_load_from_bytes_with_header,
    free = crimson_sublevelinfo_free,
    entry_count = crimson_sublevelinfo_entry_count,
    lookup = crimson_sublevelinfo_lookup_string_key,
    get_entry = crimson_sublevelinfo_get_entry,
    sibling_file = crimson_sublevelinfo_load_from_file,
    scan = crimson_sublevelinfo_load_from_bytes,
}

// ── Body scans ─────────────────────────────────────────────────────────────

/// What a table's body scan takes for a row head, beyond the rules every scan
/// shares.
struct ScanRules {
    parse: fn(&[u8]) -> Rows,
    /// The highest key byte, inclusive.
    max_key_byte: u32,
    min_name: usize,
    needs_underscore: bool,
    letter_first: bool,
    apostrophe: bool,
}

fn check_scan(table: &str, r: &ScanRules) {
    const KEY: u32 = 1_000_001;
    // Between two good rows, so an accepted candidate also has to hand the
    // scan back at the right place.
    let scan = |key: u32, name: &[u8], rest: &[u8]| {
        let mut body = vec![0xEE; 7];
        let mut put = |key: u32, name: &[u8], rest: &[u8]| {
            body.extend((name.len() as u32).to_le_bytes());
            body.extend(name);
            body.extend(key.to_le_bytes());
            body.extend(rest);
        };
        put(11_111_111, b"Before_Row", &self::rest());
        put(key, name, rest);
        put(11_222_222, b"After_Row", &self::rest());
        let mut rows = (r.parse)(&body);
        assert_eq!(rows.first(), Some(&(11_111_111, "Before_Row".to_owned())), "{table}");
        assert_eq!(rows.pop(), Some((11_222_222, "After_Row".to_owned())), "{table}");
        rows.remove(0);
        rows
    };
    let check = |accepted: bool, key: u32, name: &str, why: &str| {
        let expected = if accepted { owned(&[(key, name)]) } else { Vec::new() };
        assert_eq!(scan(key, name.as_bytes(), &rest()), expected, "{table}: {why}");
    };
    check(true, KEY, "Some_Row 2", "word characters and spaces");
    check(true, KEY, "Tower_Ⅲ", "UTF-8 letters");
    check(true, KEY, &format!("N_{}", "x".repeat(126)), "128 bytes");
    check(false, KEY, &format!("N_{}", "x".repeat(127)), "129 bytes");
    check(false, 0, "Some_Row", "key 0");
    check(true, (r.max_key_byte << 24) | 5, "Some_Row", "the highest key byte");
    check(false, ((r.max_key_byte + 1) << 24) | 5, "Some_Row", "a key byte past the range");
    check(false, KEY, "Some_Row,2", "punctuation");
    check(r.apostrophe, KEY, "King's_Row", "an apostrophe");
    check(!r.needs_underscore, KEY, "SomeRow", "no underscore");
    check(!r.letter_first, KEY, "1st_Row", "a digit first");
    check(r.min_name <= 2, KEY, "N_", "2 bytes");
    check(true, KEY, "N_1", "3 bytes");
    assert_eq!(scan(KEY, b"Bad_\xFF\xFE", &rest()), [], "{table}: not UTF-8");
    // The scan goes on right after a head, so a short row does not hide the next.
    let short = &rest()[..rest().len() - 48];
    assert_eq!(scan(KEY, b"Short_Row", short), owned(&[(KEY, "Short_Row")]), "{table}: a short row");
    let mut no_zero = rest();
    no_zero[0] = 1;
    assert_eq!(scan(KEY, b"Some_Row", &no_zero), [], "{table}: the byte after the key is not 0");

    assert_eq!((r.parse)(&[]), []);
    let cut = [&8u32.to_le_bytes()[..], b"Some_Row", &KEY.to_le_bytes()].concat();
    assert_eq!((r.parse)(&cut), [], "{table}: the body ends with the key");
}

#[test]
fn body_scans_apply_their_tables_rules() {
    let loose = |parse| ScanRules {
        parse,
        max_key_byte: 0,
        min_name: 2,
        needs_underscore: true,
        letter_first: false,
        apostrophe: false,
    };
    check_scan("missioninfo", &loose(|b| rows!(crate::mission_info::parse_mission_info_lossy(b))));
    check_scan("questinfo", &ScanRules { min_name: 3, ..loose(|b| rows!(crate::quest_info::parse_quest_info_lossy(b))) });
    check_scan(
        "stageinfo",
        &ScanRules { max_key_byte: 0x7F, ..loose(|b| rows!(crate::stage_info::parse_stage_info_lossy(b))) },
    );
    check_scan(
        "questgaugeinfo",
        &ScanRules { letter_first: true, ..loose(|b| rows!(crate::quest_gauge_info::parse_quest_gauge_info_lossy(b))) },
    );
    check_scan(
        "sublevelinfo",
        &ScanRules {
            letter_first: true,
            needs_underscore: false,
            ..loose(|b| rows!(crate::sub_level_info::parse_sub_level_info_lossy(b)))
        },
    );
    check_scan(
        "knowledgeinfo",
        &ScanRules {
            max_key_byte: 0x7F,
            letter_first: true,
            apostrophe: true,
            ..loose(|b| rows!(crate::knowledge_info::parse_knowledge_info_lossy(b)))
        },
    );
    check_scan(
        "gimmickinfo",
        &ScanRules {
            max_key_byte: 0x0F,
            letter_first: true,
            ..loose(|b| rows!(crate::gimmick_info::parse_gimmick_info_lossy(b)))
        },
    );
}

// ── PALOC chains ───────────────────────────────────────────────────────────

/// `hashlittle` of [`HASHED_NAME`], from the worked example in
/// `docs/save-editor-keys-plan.md`.
const NAME_HASH: u64 = 1_891_183_967;
const HASHED_NAME: &str = "Mission_Intro_Tutorial_I";

/// A bare PALOC file: `[u64 id][key][value]` per string, then the count.
fn paloc(strings: &[(u64, &str)]) -> Loaded<CrimsonPalocHandle> {
    let mut b = Vec::new();
    for (key, value) in strings {
        b.extend([0; 8]);
        b.extend(lp(&key.to_string()));
        b.extend(lp(value));
    }
    b.extend((strings.len() as u32).to_le_bytes());
    let mut h = ptr::null_mut();
    assert_eq!(unsafe { crimson_paloc_load_from_bytes(b.as_ptr(), b.len(), &mut h) }, error::OK);
    Loaded { h, free: crimson_paloc_free }
}

/// A one-shot title lookup: `hi` is the high word of the row's PALOC key, the
/// namespace argument the low word.
fn check_display_name<H>(b: &Bridge<H>, display: DisplayName<H>, hi: u64) {
    const KEY: u32 = 1_000_157;
    let (body, header) = b.table(&[row(KEY.into(), HASHED_NAME, rest()), row(9, "Untitled_Row", rest())]);
    let l = b.load(&body, &header).unwrap();
    let p = paloc(&[(hi << 32 | 0x101, "Unfamiliar Lands"), (hi << 32 | 0x490, "Terres inconnues")]);
    let get = |key, ns| read_string(|buf, n, r| unsafe { display(l.h, p.h, key, ns, buf, n, r) });
    assert_eq!(get(KEY, 0x101).as_deref(), Ok("Unfamiliar Lands"));
    assert_eq!(get(KEY, 0x490).as_deref(), Ok("Terres inconnues"));
    assert_eq!(get(KEY, 0x102), Err(error::NOT_FOUND), "nothing in that namespace");
    assert_eq!(get(9, 0x101), Err(error::NOT_FOUND), "a row without a title");
    assert_eq!(get(10, 0x101), Err(error::NOT_FOUND), "no such row");

    let (mut req, mut byte) = (0usize, 0u8);
    unsafe {
        assert_eq!(display(ptr::null(), p.h, KEY, 0x101, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(display(l.h, ptr::null(), KEY, 0x101, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(display(l.h, p.h, KEY, 0x101, &mut byte, 1, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(display(l.h, p.h, KEY, 0x101, ptr::null_mut(), 1, &mut req), error::NULL_ARG);
    }
}

#[test]
fn titles_resolve_through_the_name_hash() {
    use super::{knowledge_info as k, mission_info as m, quest_info as q, stage_info as s};
    check_display_name(&mission_info::bridge(), m::crimson_missioninfo_lookup_display_name, NAME_HASH);
    check_display_name(&quest_info::bridge(), q::crimson_questinfo_lookup_display_name, NAME_HASH);
    check_display_name(&stage_info::bridge(), s::crimson_stageinfo_lookup_display_name, NAME_HASH);
    check_display_name(&knowledge_info::bridge(), k::crimson_knowledgeinfo_lookup_display_name, NAME_HASH);
}

/// A gimmick's label is keyed by the gimmick key itself, not by its name.
#[test]
fn gimmick_labels_resolve_by_key() {
    use super::gimmick_info::crimson_gimmickinfo_lookup_display_name;
    check_display_name(&gimmick_info::bridge(), crimson_gimmickinfo_lookup_display_name, 1_000_157);
}

// ── DLC tables ─────────────────────────────────────────────────────────────

fn check_dlc_merge<H>(b: &Bridge<H>, merge: MergeDlc<H>, source: EntrySource<H>) {
    let table = |rows: &[(u32, &str)]| {
        let rows: Vec<Row> = rows.iter().map(|&(k, n)| row(k.into(), n, rest())).collect();
        b.table(&rows)
    };
    let (body, header) = table(&[(1, "Base_One"), (2, "Base_Two")]);
    let l = b.load(&body, &header).unwrap();
    let add = |body: &[u8], header: &[u8]| {
        let mut added = u32::MAX;
        let rc = unsafe { merge(l.h, body.as_ptr(), body.len(), header.as_ptr(), header.len(), &mut added) };
        (rc, added)
    };
    let source_of = |idx| {
        let mut s = u32::MAX;
        (unsafe { source(l.h, idx, &mut s) }, s)
    };

    let (dlc_body, dlc_header) = table(&[(2, "Dlc_Two"), (3, "Dlc_Three")]);
    assert_eq!(add(&dlc_body, &[]), (error::BODY_PARSE, 0), "a body has no names without its header");
    assert_eq!(add(&dlc_body[1..], &dlc_header), (error::BODY_PARSE, 0), "header of another body");
    assert_eq!(b.rows(&l).len(), 2, "a refused merge adds nothing");

    assert_eq!(add(&dlc_body, &dlc_header), (error::OK, 1));
    // The same table again adds nothing, and uses no source number up.
    assert_eq!(add(&dlc_body, &dlc_header), (error::OK, 0));
    let (second_body, second_header) = table(&[(4, "More_Four")]);
    assert_eq!(add(&second_body, &second_header), (error::OK, 1));

    assert_eq!(b.rows(&l), owned(&[(1, "Base_One"), (2, "Base_Two"), (3, "Dlc_Three"), (4, "More_Four")]));
    assert_eq!(b.name(&l, 2).as_deref(), Ok("Base_Two"), "a shared key keeps the base row");
    assert_eq!(b.name(&l, 3).as_deref(), Ok("Dlc_Three"));
    let sources: Vec<_> = (0..4).map(source_of).collect();
    assert_eq!(sources, [(error::OK, 0), (error::OK, 0), (error::OK, 1), (error::OK, 2)]);
    assert_eq!(source_of(4), (error::OUT_OF_RANGE, 0));

    let (p, n, hp, hn) = (dlc_body.as_ptr(), dlc_body.len(), dlc_header.as_ptr(), dlc_header.len());
    let mut out = 0u32;
    unsafe {
        assert_eq!(merge(ptr::null_mut(), p, n, hp, hn, &mut out), error::NULL_ARG);
        assert_eq!(merge(l.h, ptr::null(), n, hp, hn, &mut out), error::NULL_ARG);
        assert_eq!(merge(l.h, p, n, ptr::null(), hn, &mut out), error::NULL_ARG);
        assert_eq!(merge(l.h, p, n, hp, hn, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(source(ptr::null(), 0, &mut out), error::NULL_ARG);
        assert_eq!(source(l.h, 0, ptr::null_mut()), error::NULL_ARG);
    }
}

#[test]
fn dlc_rows_merge_after_the_base_rows() {
    use super::{faction_info as f, faction_node_info as n, knowledge_info as k};
    check_dlc_merge(
        &faction_info::bridge(),
        f::crimson_faction_info_merge_dlc_from_bytes,
        f::crimson_faction_info_entry_source,
    );
    check_dlc_merge(
        &faction_node_info::bridge(),
        n::crimson_factionnode_merge_dlc_from_bytes,
        n::crimson_factionnode_entry_source,
    );
    check_dlc_merge(
        &knowledge_info::bridge(),
        k::crimson_knowledgeinfo_merge_dlc_from_bytes,
        k::crimson_knowledgeinfo_entry_source,
    );
}

/// A DLC table that lists rows of which none reads is an error, not a DLC that
/// adds nothing; one that lists no rows is the latter. Knowledge is not here:
/// it takes its rows from the header alone, so listed rows always read.
#[test]
fn dlc_table_whose_rows_do_not_read_is_refused() {
    use super::{faction_info as f, faction_node_info as n};
    use crate::test_synthetic::table_206;
    fn check<H>(b: &Bridge<H>, merge: MergeDlc<H>) {
        let base = b.table(&[row(1, "Base_One", rest())]);
        let l = b.load(&base.0, &base.1).unwrap();
        let add = |(body, header): &(Vec<u8>, Vec<u8>)| {
            let mut added = u32::MAX;
            let rc = unsafe { merge(l.h, body.as_ptr(), body.len(), header.as_ptr(), header.len(), &mut added) };
            (rc, added)
        };
        // A row of its key alone, without the row index that follows it.
        let key_only = {
            let (mut body, mut header) = table_206(&[row(2, "Dlc_Two", [])], 2, 4);
            body.truncate(4);
            let size_at = header.len() - 4;
            header[size_at] = 4;
            (body, header)
        };
        assert_eq!(add(&key_only), (error::BODY_PARSE, 0));
        assert_eq!(b.rows(&l), owned(&[(1, "Base_One")]));
        assert_eq!(add(&table_206(&[], 2, 4)), (error::OK, 0), "no rows listed");
    }
    check(&faction_info::bridge(), f::crimson_faction_info_merge_dlc_from_bytes);
    check(&faction_node_info::bridge(), n::crimson_factionnode_merge_dlc_from_bytes);
}

/// One DLC faction too short for its group keys refuses the whole DLC table.
#[test]
fn dlc_faction_row_without_group_keys_is_refused() {
    let b = faction_info::bridge();
    let (body, header) = b.table(&[row(1, "Faction_Base", faction_rest(10, 20))]);
    let l = b.load(&body, &header).unwrap();
    let mut short = faction_rest(12, 22);
    short.pop();
    let (body, header) = b.table(&[row(2, "Faction_Dlc", faction_rest(12, 22)), row(3, "Faction_Short", short)]);
    let mut added = u32::MAX;
    let rc = unsafe {
        super::faction_info::crimson_faction_info_merge_dlc_from_bytes(
            l.h, body.as_ptr(), body.len(), header.as_ptr(), header.len(), &mut added,
        )
    };
    assert_eq!((rc, added), (error::BODY_PARSE, 0));
    assert_eq!(b.rows(&l), owned(&[(1, "Faction_Base")]));
}

// ── What single tables add ─────────────────────────────────────────────────

/// A `faction` row's rest: 3 bytes, the group key, the relation group key.
fn faction_rest(group: u16, relation: u16) -> Vec<u8> {
    let mut b = vec![0, 2, 1];
    b.extend(group.to_le_bytes());
    b.extend(relation.to_le_bytes());
    b
}

#[test]
fn faction_group_keys_and_group_names() {
    use super::faction_info::*;
    let b = faction_info::bridge();
    let (body, header) = b.table(&[
        row(1_000_000, "Faction_Graymane", faction_rest(16_965, 16_963)),
        row(1_000_095, "Faction_Loner", faction_rest(0, 16_966)),
        row(1_000_096, "Faction_Nameless", faction_rest(500, 16_966)),
    ]);
    let l = b.load(&body, &header).unwrap();
    let groups = |key| {
        let (mut g, mut r) = (1u16, 1u16);
        (unsafe { crimson_faction_info_lookup_group_keys(l.h, key, &mut g, &mut r) }, g, r)
    };
    assert_eq!(groups(1_000_000), (error::OK, 16_965, 16_963));
    assert_eq!(groups(1_000_095), (error::OK, 0, 16_966), "no group is not an error");
    assert_eq!(groups(5), (error::NOT_FOUND, 0, 0));

    // 0x214 under the group key, and under 0, which no group has.
    let p = paloc(&[((16_965 << 32) | 0x214, "Greymanes"), (0x214, "Nobody")]);
    let faction = |key| read_string(|s, n, r| unsafe { crimson_faction_info_lookup_display_name(l.h, p.h, key, s, n, r) });
    assert_eq!(faction(1_000_000).as_deref(), Ok("Greymanes"));
    assert_eq!(faction(1_000_095), Err(error::NOT_FOUND), "a faction without a group");
    assert_eq!(faction(1_000_096), Err(error::NOT_FOUND), "a group without a name");
    assert_eq!(faction(5), Err(error::NOT_FOUND));
    let group = |key| read_string(|s, n, r| unsafe { crimson_faction_info_lookup_group_display_name(p.h, key, s, n, r) });
    assert_eq!(group(16_965).as_deref(), Ok("Greymanes"));
    assert_eq!(group(0), Err(error::NOT_FOUND));

    let (mut key, mut req, mut byte) = (0u16, 0usize, 0u8);
    unsafe {
        assert_eq!(crimson_faction_info_lookup_group_keys(ptr::null(), 5, &mut key, &mut 0), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_group_keys(l.h, 5, ptr::null_mut(), &mut key), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_group_keys(l.h, 5, &mut key, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_display_name(ptr::null(), p.h, 5, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_display_name(l.h, ptr::null(), 5, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_display_name(l.h, p.h, 5, ptr::null_mut(), 1, &mut req), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_group_display_name(ptr::null(), 5, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(crimson_faction_info_lookup_group_display_name(p.h, 5, ptr::null_mut(), 1, &mut req), error::NULL_ARG);
    }
}

/// The group keys sit at fixed offsets, so one row too short for them means the
/// layout moved: the table is refused rather than read as "no group".
#[test]
fn faction_row_without_group_keys_refuses_the_table() {
    let b = faction_info::bridge();
    let mut short = faction_rest(16_965, 16_963);
    short.pop();
    let (body, header) = b.table(&[row(1, "Faction_Whole", faction_rest(1, 2)), row(2, "Faction_Short", short)]);
    assert_eq!(b.load(&body, &header).err(), Some(error::BODY_PARSE));
    // Nor are they read out of the row that follows.
    let mut short = faction_rest(16_965, 16_963);
    short.pop();
    let (body, header) = b.table(&[row(1, "Faction_Short", short), row(2, "Faction_Whole", faction_rest(1, 2))]);
    assert_eq!(b.load(&body, &header).err(), Some(error::BODY_PARSE));
}

/// A merged row brings its own fields, not its name alone.
#[test]
fn merged_faction_rows_carry_their_fields() {
    use super::faction_info::*;
    use super::faction_node_info::*;
    let b = faction_info::bridge();
    let (body, header) = b.table(&[row(1, "Faction_Base", faction_rest(10, 20))]);
    let l = b.load(&body, &header).unwrap();
    let (body, header) =
        b.table(&[row(1, "Faction_Base", faction_rest(11, 21)), row(2, "Faction_Dlc", faction_rest(12, 22))]);
    let (mut added, mut g, mut r) = (0u32, 0u16, 0u16);
    unsafe {
        let (p, n, hp, hn) = (body.as_ptr(), body.len(), header.as_ptr(), header.len());
        assert_eq!(crimson_faction_info_merge_dlc_from_bytes(l.h, p, n, hp, hn, &mut added), error::OK);
        for (key, groups) in [(1, (10, 20)), (2, (12, 22))] {
            assert_eq!(crimson_faction_info_lookup_group_keys(l.h, key, &mut g, &mut r), error::OK);
            assert_eq!((g, r), groups, "faction {key}");
        }
    }

    let b = faction_node_info::bridge();
    let node = |knowledge: u8| [&[0; 8][..], &[knowledge, 0, 0, 0]].concat();
    let (body, header) = b.table(&[row(1, "Node_Base", node(10))]);
    let l = b.load(&body, &header).unwrap();
    let (body, header) = b.table(&[row(1, "Node_Base", node(11)), row(2, "Node_Dlc", node(12))]);
    let mut k = 0u32;
    unsafe {
        let (p, n, hp, hn) = (body.as_ptr(), body.len(), header.as_ptr(), header.len());
        assert_eq!(crimson_factionnode_merge_dlc_from_bytes(l.h, p, n, hp, hn, &mut added), error::OK);
        for (key, knowledge) in [(1, 10), (2, 12)] {
            assert_eq!(crimson_factionnode_lookup_knowledge_key(l.h, key, &mut k), error::OK);
            assert_eq!(k, knowledge, "node {key}");
        }
    }
}

#[test]
fn faction_node_is_named_by_its_knowledge() {
    use super::faction_node_info::*;
    let b = faction_node_info::bridge();
    let node = |knowledge: u32| {
        let mut rest = vec![0xAA; 8];
        rest.extend(knowledge.to_le_bytes());
        rest
    };
    const TITLED: u32 = 0xc123_4567;
    let (body, header) = b.table(&[
        row(TITLED as u64, "Node_Titled", node(1_000_016)),
        row(2, "Node_Unknown_Knowledge", node(77)),
        row(3, "Node_Untitled", node(1_000_017)),
        row(4, "Node_Short", vec![0; 11]),
    ]);
    let l = b.load(&body, &header).unwrap();
    let knowledge = |key| {
        let mut k = u32::MAX;
        (unsafe { crimson_factionnode_lookup_knowledge_key(l.h, key, &mut k) }, k)
    };
    assert_eq!(knowledge(TITLED), (error::OK, 1_000_016));
    assert_eq!(knowledge(4), (error::NOT_FOUND, 0), "a row too short for the key");
    assert_eq!(knowledge(5), (error::NOT_FOUND, 0));

    let kb = knowledge_info::bridge();
    let (body, header) = kb.table(&[row(1_000_016, HASHED_NAME, rest()), row(1_000_017, "Knowledge_Untitled", rest())]);
    let k = kb.load(&body, &header).unwrap();
    // The title is at 0x490; 0x101 is another table's namespace.
    let p = paloc(&[(NAME_HASH << 32 | 0x101, "Wrong"), (NAME_HASH << 32 | 0x490, "Old Mill")]);
    let place =
        |key| read_string(|s, n, r| unsafe { crimson_factionnode_lookup_display_name(l.h, k.h, p.h, key, s, n, r) });
    assert_eq!(place(TITLED).as_deref(), Ok("Old Mill"));
    assert_eq!(place(2), Err(error::NOT_FOUND), "knowledge row missing");
    assert_eq!(place(3), Err(error::NOT_FOUND), "no title for the knowledge");
    assert_eq!(place(4), Err(error::NOT_FOUND));
    assert_eq!(place(5), Err(error::NOT_FOUND), "no such node");

    let (mut key, mut req, mut byte) = (0u32, 0usize, 0u8);
    unsafe {
        assert_eq!(crimson_factionnode_lookup_knowledge_key(ptr::null(), 1, &mut key), error::NULL_ARG);
        assert_eq!(crimson_factionnode_lookup_knowledge_key(l.h, 1, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(crimson_factionnode_lookup_display_name(l.h, ptr::null(), p.h, 1, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(crimson_factionnode_lookup_display_name(l.h, k.h, ptr::null(), 1, &mut byte, 1, &mut req), error::NULL_ARG);
        assert_eq!(crimson_factionnode_lookup_display_name(l.h, k.h, p.h, 1, ptr::null_mut(), 1, &mut req), error::NULL_ARG);
    }
}

#[test]
fn relation_groups_answer_by_list() {
    use super::faction_relation_group_info::*;
    let b = faction_relation_group_info::bridge();
    let lists = |lists: [&[u16]; 4]| {
        let mut rest = vec![0];
        for l in lists {
            rest.extend((l.len() as u32).to_le_bytes());
            rest.extend(l.iter().flat_map(|k| k.to_le_bytes()));
        }
        rest
    };
    let (body, header) = b.table(&[
        row(0x4243, "Heroes", lists([&[], &[0x4245, 0x4247], &[], &[0x4244]])),
        row(0x4244, "Friends", lists([&[0x4245], &[], &[0x4247], &[0x4243]])),
    ]);
    let l = b.load(&body, &header).unwrap();
    let relation = |x, y| {
        let mut t = u32::MAX;
        (unsafe { crimson_factionrelationgroup_lookup_relation(l.h, x, y, &mut t) }, t)
    };
    assert_eq!(relation(0x4243, 0x4247), (error::OK, 1), "War");
    assert_eq!(relation(0x4243, 0x4244), (error::OK, 3), "BloodAlly");
    assert_eq!(relation(0x4244, 0x4245), (error::OK, 0), "Neutral");
    assert_eq!(relation(0x4244, 0x4247), (error::OK, 2), "Agreement");
    assert_eq!(relation(0x4243, 0x4243), (error::NOT_FOUND, 0), "a group does not list itself");
    assert_eq!(relation(0x4247, 0x4243), (error::NOT_FOUND, 0), "no such row");

    let count = |key| {
        let mut n = u32::MAX;
        (unsafe { crimson_factionrelationgroup_lookup_related_count(l.h, key, &mut n) }, n)
    };
    assert_eq!(count(0x4243), (error::OK, 3));
    assert_eq!(count(0x4247), (error::NOT_FOUND, 0));
    let related = |key, idx| {
        let mut k = u32::MAX;
        (unsafe { crimson_factionrelationgroup_lookup_related_at(l.h, key, idx, &mut k) }, k)
    };
    let walked: Vec<_> = (0..3).map(|i| related(0x4243, i)).collect();
    assert_eq!(walked, [(error::OK, 0x4245), (error::OK, 0x4247), (error::OK, 0x4244)], "list order");
    assert_eq!(related(0x4243, 3), (error::OUT_OF_RANGE, 0));
    assert_eq!(related(0x4247, 0), (error::NOT_FOUND, 0));

    let mut out = 0u32;
    unsafe {
        assert_eq!(crimson_factionrelationgroup_lookup_relation(ptr::null(), 1, 2, &mut out), error::NULL_ARG);
        assert_eq!(crimson_factionrelationgroup_lookup_relation(l.h, 1, 2, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(crimson_factionrelationgroup_lookup_related_count(ptr::null(), 1, &mut out), error::NULL_ARG);
        assert_eq!(crimson_factionrelationgroup_lookup_related_count(l.h, 1, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(crimson_factionrelationgroup_lookup_related_at(ptr::null(), 1, 0, &mut out), error::NULL_ARG);
        assert_eq!(crimson_factionrelationgroup_lookup_related_at(l.h, 1, 0, ptr::null_mut()), error::NULL_ARG);
    }
}

/// The rest of a `globalgameevent` row: a byte, the group key, zeros to 0x1F,
/// then (with a title) the `PalocStringRef` whose digits are the PALOC key.
fn event_rest(key: u16, group: u16, title: Option<&str>) -> Vec<u8> {
    let mut b = vec![1];
    b.extend(group.to_le_bytes());
    b.resize(0x1F, 0);
    if let Some(digits) = title {
        b.extend(0x0002_C12Cu32.to_le_bytes());
        b.push(0);
        b.extend(key.to_le_bytes());
        b.extend([0, 0]);
        b.extend(lp(digits));
    }
    b.resize(0x60, 0);
    b
}

#[test]
fn global_game_event_group_and_title_keys() {
    use super::global_game_event_info::*;
    let b = global_game_event_info::bridge();
    let (body, header) = b.table(&[
        row(0x4258, "Drought_North", event_rest(0x4258, 0x4240, Some("72945724555969"))),
        row(0x4308, "Supply_North", event_rest(0x4308, 0x4241, None)),
    ]);
    let l = b.load(&body, &header).unwrap();
    let group = |key| {
        let mut g = u32::MAX;
        (unsafe { crimson_global_game_event_info_lookup_group_key(l.h, key, &mut g) }, g)
    };
    let title = |key| {
        let mut t = u64::MAX;
        (unsafe { crimson_global_game_event_info_lookup_paloc_key(l.h, key, &mut t) }, t)
    };
    assert_eq!(group(0x4258), (error::OK, 0x4240));
    assert_eq!(group(0x4308), (error::OK, 0x4241));
    assert_eq!(group(0x4240), (error::NOT_FOUND, 0));
    assert_eq!(title(0x4258), (error::OK, 72_945_724_555_969));
    assert_eq!(title(0x4308), (error::OK, 0), "an event without a title is not an error");
    assert_eq!(title(0x4240), (error::NOT_FOUND, 0));

    let (mut g, mut t) = (0u32, 0u64);
    unsafe {
        assert_eq!(crimson_global_game_event_info_lookup_group_key(ptr::null(), 0x4258, &mut g), error::NULL_ARG);
        assert_eq!(crimson_global_game_event_info_lookup_group_key(l.h, 0x4258, ptr::null_mut()), error::NULL_ARG);
        assert_eq!(crimson_global_game_event_info_lookup_paloc_key(ptr::null(), 0x4258, &mut t), error::NULL_ARG);
        assert_eq!(crimson_global_game_event_info_lookup_paloc_key(l.h, 0x4258, ptr::null_mut()), error::NULL_ARG);
    }
}
