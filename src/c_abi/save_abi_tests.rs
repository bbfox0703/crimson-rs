//! The `crimson_save_*` surface driven the way a native caller drives it, on
//! hand-built saves: load, read, edit, write, reload.
//!
//! The expected result of an edit is never read back from the code under
//! test. Each test applies the edit to the [`Obj`] model as well, and
//! `test_synthetic::body` lays the edited model out from scratch; the body in
//! the written file must equal that byte for byte. One comparison therefore
//! covers the edited value, every relocated offset and everything the edit
//! must leave alone.

use super::*;
use crate::test_synthetic::*;
use std::ffi::CString;
use std::path::Path;
use std::ptr::{null, null_mut};

// ── Test saves ─────────────────────────────────────────────────────────────

const CHARACTER: &[FieldSpec] = &[
    ("_characterKey", "CharacterKey", 0, 4),
    ("_isAlive", "bool", 0, 1),
    ("_u8", "uint8_t", 0, 1),
    ("_u16", "uint16_t", 2, 2),
    ("_u64", "uint64_t", 0, 8),
    ("_i8", "int8_t", 0, 1),
    ("_i16", "int16_t", 0, 2),
    ("_i32", "int32_t", 0, 4),
    ("_i64", "int64_t", 0, 8),
    ("_f32", "float", 0, 4),
    ("_f64", "double_float", 0, 8),
    ("_position", "float3", 0, 12),
    ("_absentPosition", "float3", 0, 12),
    ("_absentList", "SocketSaveData", 6, 0),
    ("_rotation", "quaternion", 0, 16),
    ("_absentRotation", "quaternion", 0, 16),
    ("_uuid", "uint4", 0, 16),
    ("_absentUuid", "uint4", 0, 16),
    ("_transform", "Transform", 0, 40),
    ("_name", "char", 1, 1),
    ("_absentName", "char", 1, 1),
    ("_wide", "uint16_t", 1, 2),
    ("_tags", "uint32_t", 3, 4),
    ("_absentTags", "uint32_t", 3, 4),
    ("_ids", "uint64_t", 3, 8),
    ("_party", "CharacterKey", 3, 4),
    ("_mount", "MountSaveData", 5, 0),
    ("_absentMount", "MountSaveData", 5, 0),
    ("_absentKey", "CharacterKey", 0, 4),
    ("_last", "uint32_t", 0, 4),
];

const MOUNT: &[FieldSpec] = &[
    ("_characterKey", "CharacterKey", 0, 4),
    ("_level", "uint32_t", 0, 4),
    ("_name", "char", 1, 1),
    ("_tags", "uint32_t", 3, 4),
];

const INVENTORY: &[FieldSpec] = &[("_inventorylist", "InventoryElementSaveData", 6, 0)];

const CONTAINER: &[FieldSpec] = &[
    ("_inventoryKey", "InventoryKey", 0, 2),
    ("_varyExpandSlotCount", "uint16_t", 0, 2),
    ("_itemList", "ItemSaveData", 6, 0),
];

const ITEM: &[FieldSpec] = &[
    ("_itemNo", "ItemNo", 0, 8),
    ("_itemKey", "ItemKey", 0, 4),
    ("_slotNo", "uint16_t", 0, 2),
    ("_stackCount", "uint64_t", 0, 8),
    ("_transferredItemKey", "ItemKey", 0, 4),
    ("_isLocked", "bool", 0, 1),
    ("_isNewMark", "bool", 0, 1),
    ("_socketList", "SocketSaveData", 6, 0),
    ("_charge", "ChargeSaveData", 4, 0),
];

const SOCKET: &[FieldSpec] = &[("_index", "uint8_t", 0, 1), ("_gems", "uint32_t", 3, 4)];
const CHARGE: &[FieldSpec] = &[("_owner", "CharacterKey", 0, 4), ("_charges", "uint32_t", 0, 4)];

const SCHEMA: &[TypeSpec] = &[
    ("CharacterStatusSaveData", CHARACTER),
    ("MountSaveData", MOUNT),
    ("InventorySaveData", INVENTORY),
    ("InventoryElementSaveData", CONTAINER),
    ("ItemSaveData", ITEM),
    ("SocketSaveData", SOCKET),
    ("ChargeSaveData", CHARGE),
];

const CHAR_BLOCK: u32 = 0;
const INV_BLOCK: u32 = 1;
const TAIL_BLOCK: u32 = 2;

fn f32s(v: &[f32]) -> Val {
    Val::Raw(v.iter().flat_map(|x| x.to_le_bytes()).collect())
}

fn socket(index: u8, gems: &[u32]) -> Obj {
    obj("SocketSaveData", vec![("_index", u8v(index)), ("_gems", u32s(gems))])
}

fn character() -> Obj {
    obj(
        "CharacterStatusSaveData",
        vec![
            ("_characterKey", u32v(1001)),
            // The game writes true as 0x01 or 0xFF.
            ("_isAlive", u8v(0xFF)),
            ("_u8", u8v(200)),
            ("_u16", u16v(60_000)),
            ("_u64", u64v(1 << 40)),
            ("_i8", Val::Raw(vec![0xFE])),
            ("_i16", Val::Raw((-300i16).to_le_bytes().to_vec())),
            ("_i32", Val::Raw((-70_000i32).to_le_bytes().to_vec())),
            ("_i64", Val::Raw((-5_000_000_000i64).to_le_bytes().to_vec())),
            ("_f32", f32s(&[1.5])),
            ("_f64", Val::Raw((-0.25f64).to_le_bytes().to_vec())),
            ("_position", f32s(&[1.0, -2.5, 3.25])),
            ("_rotation", f32s(&[0.0, 0.5, -0.5, 1.0])),
            ("_uuid", Val::Raw([0x12345678u32, 1, 2, 0xFFFFFFFF].iter().flat_map(|x| x.to_le_bytes()).collect())),
            ("_transform", Val::Raw((0..40).collect())),
            ("_name", Val::Inline(5, b"Bryn!".to_vec())),
            ("_wide", Val::Inline(2, vec![1, 0, 2, 0])),
            ("_tags", u32s(&[7, 8, 9])),
            ("_ids", Val::Array(2, [5u64, 1 << 33].iter().flat_map(|x| x.to_le_bytes()).collect())),
            ("_party", u32s(&[1002, 1003])),
            (
                "_mount",
                Val::Child(obj(
                    "MountSaveData",
                    vec![
                        ("_characterKey", u32v(1004)),
                        ("_level", u32v(12)),
                        ("_name", Val::Inline(3, b"Ash".to_vec())),
                        ("_tags", u32s(&[4])),
                    ],
                )),
            ),
            ("_last", u32v(0xCAFE)),
        ],
    )
}

fn item(no: u64, key: u32) -> Obj {
    obj(
        "ItemSaveData",
        vec![
            ("_itemNo", u64v(no)),
            ("_itemKey", u32v(key)),
            ("_slotNo", u16v(no as u16)),
            ("_stackCount", u64v(10 * no)),
        ],
    )
}

/// An item using every optional part, with a socket list and an inline child.
fn full_item() -> Obj {
    let mut i = item(3, 5003);
    set(&mut i, "_transferredItemKey", u32v(777));
    set(&mut i, "_isLocked", u8v(1));
    set(&mut i, "_isNewMark", u8v(0xFF));
    set(&mut i, "_socketList", Val::List(vec![socket(0, &[90]), socket(1, &[])]));
    let charge = obj("ChargeSaveData", vec![("_owner", u32v(1005)), ("_charges", u32v(2))]);
    set(&mut i, "_charge", Val::Child(charge));
    i
}

fn container(key: u16, items: Vec<Obj>) -> Obj {
    obj("InventoryElementSaveData", vec![("_inventoryKey", u16v(key)), ("_itemList", Val::List(items))])
}

/// A character, an inventory of two containers with items and one whose list
/// is absent, and a sparse character behind it whose offsets move whenever
/// the inventory changes length.
fn blocks() -> Vec<Obj> {
    let bare = obj("InventoryElementSaveData", vec![("_inventoryKey", u16v(9))]);
    vec![
        character(),
        obj(
            "InventorySaveData",
            vec![(
                "_inventorylist",
                Val::List(vec![container(2, vec![item(1, 5001), item(2, 5002), full_item()]), bare, container(5, vec![item(4, 5004)])]),
            )],
        ),
        obj(
            "CharacterStatusSaveData",
            vec![
                ("_characterKey", u32v(1006)),
                ("_absentList", Val::List(vec![socket(6, &[1, 2])])),
                ("_absentMount", Val::Child(obj("MountSaveData", vec![("_level", u32v(3))]))),
                ("_last", u32v(0xBEEF)),
            ],
        ),
    ]
}

// ── Editing the model ──────────────────────────────────────────────────────

fn set(o: &mut Obj, name: &'static str, val: Val) {
    unset(o, name);
    o.fields.push((name, val));
}

fn unset(o: &mut Obj, name: &str) {
    o.fields.retain(|(n, _)| *n != name);
}

fn list<'a>(o: &'a mut Obj, name: &str) -> &'a mut Vec<Obj> {
    match &mut o.fields.iter_mut().find(|(n, _)| *n == name).unwrap().1 {
        Val::List(l) => l,
        _ => panic!("{name} is not a list in the model"),
    }
}

fn child<'a>(o: &'a mut Obj, name: &str) -> &'a mut Obj {
    match &mut o.fields.iter_mut().find(|(n, _)| *n == name).unwrap().1 {
        Val::Child(c) => c,
        _ => panic!("{name} is not a child in the model"),
    }
}

fn items(model: &mut [Obj], container: usize) -> &mut Vec<Obj> {
    list(&mut list(&mut model[INV_BLOCK as usize], "_inventorylist")[container], "_itemList")
}

/// `body(schema, model)`, with the wrapper sentinels of the one all-absent
/// element of `class` zeroed: the empty-element builder documents them as
/// zero, while the model writes the game's `0xFFFFFFFF`.
fn body_with_shell(schema: &[TypeSpec], model: &[Obj], class: &str) -> Vec<u8> {
    let mut raw = body(schema, model);
    let idx = class_index(schema, class);
    let mbc = schema[idx].1.len().div_ceil(8).max(1);
    let mut wrapper = (mbc as u16).to_le_bytes().to_vec();
    wrapper.extend(vec![0; mbc]);
    wrapper.extend((idx as u16).to_le_bytes());
    wrapper.push(0);
    let sentinels = wrapper.len();
    wrapper.extend([0xFF; 8]);
    let at: Vec<usize> = (0..raw.len() - wrapper.len()).filter(|&i| raw[i..].starts_with(&wrapper)).collect();
    assert_eq!(at.len(), 1, "one empty {class} in the model");
    raw[at[0] + sentinels..at[0] + sentinels + 8].fill(0);
    raw
}

// ── Driving the ABI ────────────────────────────────────────────────────────

/// A live handle, freed on drop.
struct Loaded(*mut CrimsonSaveHandle);

impl Drop for Loaded {
    fn drop(&mut self) {
        unsafe { crimson_save_free(self.0) };
    }
}

fn c_path(p: &Path) -> CString {
    CString::new(p.to_str().unwrap()).unwrap()
}

fn try_load(file: &[u8]) -> Result<Loaded, i32> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("save.save");
    std::fs::write(&path, file).unwrap();
    let sentinel = std::ptr::dangling_mut::<CrimsonSaveHandle>();
    let mut h = sentinel;
    match unsafe { crimson_save_load_from_file(c_path(&path).as_ptr(), &mut h) } {
        error::OK => Ok(Loaded(h)),
        code => {
            assert_eq!(h, sentinel, "a failed load does not write out_handle");
            Err(code)
        }
    }
}

fn load_body(raw: &[u8]) -> Loaded {
    try_load(&save_file(raw)).unwrap_or_else(|code| panic!("load failed with {code}"))
}

fn load(schema: &[TypeSpec], model: &[Obj]) -> Loaded {
    load_body(&body(schema, model))
}

/// Write the save out and return the file's bytes.
fn written(h: &Loaded) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.save");
    assert_eq!(unsafe { crimson_save_write_to_file(h.0, c_path(&path).as_ptr()) }, error::OK);
    std::fs::read(&path).unwrap()
}

fn json(h: &Loaded, block: u32) -> String {
    let mut need = 0;
    assert_eq!(unsafe { crimson_save_get_block_json(h.0, block, null_mut(), 0, &mut need) }, error::BUFFER_TOO_SMALL);
    let mut buf = vec![0xAAu8; need];
    assert_eq!(unsafe { crimson_save_get_block_json(h.0, block, buf.as_mut_ptr(), need, null_mut()) }, error::OK);
    assert_eq!(buf.pop(), Some(0), "NUL-terminated");
    String::from_utf8(buf).unwrap()
}

/// The first `"value"` of the field called `name`.
fn json_value<'a>(json: &'a str, name: &str) -> &'a str {
    let at = json.find(&format!("\"name\":\"{name}\"")).unwrap_or_else(|| panic!("no {name}"));
    let rest = &json[at..];
    let from = rest.find("\"value\":\"").unwrap() + 9;
    &rest[from..from + rest[from..].find('"').unwrap()]
}

/// The written file verifies and holds exactly `expected`, and the handle
/// reads like a fresh load of it.
#[track_caller]
fn assert_body(h: &Loaded, expected: &[u8]) {
    let file = written(h);
    let save = Save::parse(&file).unwrap();
    assert!(save.hmac_ok, "the written save verifies");
    assert!(save.body == expected, "the written body differs from the expected layout");
    let fresh = try_load(&file).unwrap_or_else(|c| panic!("reload failed with {c}"));
    let n = count(h);
    assert_eq!(count(&fresh), n);
    for i in 0..n {
        assert_eq!(json(h, i), json(&fresh, i), "block {i} reads as it does after a reload");
    }
}

#[track_caller]
fn assert_saved(h: &Loaded, model: &[Obj]) {
    assert_body(h, &body(SCHEMA, model));
}

fn count(h: &Loaded) -> u32 {
    let mut n = 0;
    assert_eq!(unsafe { crimson_save_get_block_count(h.0, &mut n) }, error::OK);
    n
}

fn version(h: &Loaded) -> u64 {
    let mut v = u64::MAX;
    assert_eq!(unsafe { crimson_save_get_mutation_version(h.0, &mut v) }, error::OK);
    v
}

fn field(class: &str, name: &str) -> u32 {
    field_index(SCHEMA, class, name) as u32
}

fn char_field(name: &str) -> u32 {
    field("CharacterStatusSaveData", name)
}

fn item_field(name: &str) -> u32 {
    field("ItemSaveData", name)
}

fn step(class: &str, name: &str, element_idx: u32) -> CrimsonPathStep {
    CrimsonPathStep { field_idx: field(class, name), element_idx }
}

fn to_container(i: u32) -> [CrimsonPathStep; 1] {
    [step("InventorySaveData", "_inventorylist", i)]
}

fn to_item(container: u32, item: u32) -> [CrimsonPathStep; 2] {
    [step("InventorySaveData", "_inventorylist", container), step("InventoryElementSaveData", "_itemList", item)]
}

fn to_mount() -> [CrimsonPathStep; 1] {
    [step("CharacterStatusSaveData", "_mount", 0)]
}

fn item_list() -> u32 {
    field("InventoryElementSaveData", "_itemList")
}

fn set_scalar(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, bytes: &[u8]) -> i32 {
    unsafe { crimson_save_set_scalar_field_path(h.0, block, path.as_ptr(), path.len(), f, bytes.as_ptr(), bytes.len()) }
}

fn set_present(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, bytes: Option<&[u8]>) -> i32 {
    let (flag, b) = bytes.map_or((0, &[][..]), |b| (1, b));
    unsafe {
        crimson_save_set_scalar_field_present(h.0, block, path.as_ptr(), path.len(), f, flag, b.as_ptr(), b.len())
    }
}

fn remove(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, el: u32) -> i32 {
    unsafe { crimson_save_list_remove_element(h.0, block, path.as_ptr(), path.len(), f, el) }
}

fn clone_el(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, src: u32, dst: u32) -> i32 {
    unsafe { crimson_save_list_clone_element(h.0, block, path.as_ptr(), path.len(), f, src, dst) }
}

fn insert(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, at: u32, bytes: &[u8]) -> i32 {
    unsafe {
        crimson_save_list_insert_element(h.0, block, path.as_ptr(), path.len(), f, at, bytes.as_ptr(), bytes.len())
    }
}

fn set_u32s(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, v: &[u32]) -> i32 {
    unsafe {
        crimson_save_dynamic_array_set_u32_elements(h.0, block, path.as_ptr(), path.len(), f, v.as_ptr(), v.len())
    }
}

fn set_inline(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, v: &[u8]) -> i32 {
    unsafe { crimson_save_set_inline_bytes_field(h.0, block, path.as_ptr(), path.len(), f, v.as_ptr(), v.len()) }
}

fn list_present(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32, flag: i32) -> i32 {
    unsafe { crimson_save_set_object_list_present(h.0, block, path.as_ptr(), path.len(), f, flag) }
}

/// Copy `src.0[src.1][src.2][src.3]` into the list `dst.0[dst.1][dst.2]` at `at`.
type ListAt<'a> = (&'a Loaded, u32, &'a [CrimsonPathStep], u32);
fn transplant(dst: ListAt, at: u32, src: ListAt, el: u32) -> i32 {
    unsafe {
        crimson_save_transplant_list_element(
            dst.0.0, dst.1, dst.2.as_ptr(), dst.2.len(), dst.3, at,
            src.0.0, src.1, src.2.as_ptr(), src.2.len(), src.3, el,
        )
    }
}

fn empty_element(h: &Loaded, class: u32) -> Vec<u8> {
    let mut need = 0;
    assert_eq!(unsafe { crimson_save_make_empty_element_bytes(h.0, class, null_mut(), 0, &mut need) }, error::BUFFER_TOO_SMALL);
    let mut buf = vec![0xAA; need];
    assert_eq!(
        unsafe { crimson_save_make_empty_element_bytes(h.0, class, buf.as_mut_ptr(), need - 1, null_mut()) },
        error::BUFFER_TOO_SMALL
    );
    assert_eq!(
        unsafe { crimson_save_make_empty_element_bytes(h.0, class, buf.as_mut_ptr(), need, null_mut()) },
        error::OK
    );
    buf
}

fn begin(h: &Loaded) -> i32 {
    unsafe { crimson_save_begin_deferred_redecode(h.0) }
}
fn end(h: &Loaded) -> i32 {
    unsafe { crimson_save_end_deferred_redecode(h.0) }
}
fn abort(h: &Loaded) -> i32 {
    unsafe { crimson_save_abort_deferred_redecode(h.0) }
}

// ── Load, header, write ────────────────────────────────────────────────────

#[test]
fn getters_report_the_header_and_the_tables() {
    let raw = body(SCHEMA, &blocks());
    let mut file = save_file(&raw);
    file[6..8].copy_from_slice(&0x0102u16.to_le_bytes());
    let h = try_load(&file).unwrap_or_else(|c| panic!("{c}"));

    let u16_of = |f: unsafe extern "C" fn(*const CrimsonSaveHandle, *mut u16) -> i32| {
        let mut v = 0;
        assert_eq!(unsafe { f(h.0, &mut v) }, error::OK);
        assert_eq!(unsafe { f(null(), &mut v) }, error::NULL_ARG);
        assert_eq!(unsafe { f(h.0, null_mut()) }, error::NULL_ARG);
        v
    };
    assert_eq!(u16_of(crimson_save_get_version), 2);
    assert_eq!(u16_of(crimson_save_get_flags), 0x0102);

    let u32_of = |f: unsafe extern "C" fn(*const CrimsonSaveHandle, *mut u32) -> i32| {
        let mut v = 0;
        assert_eq!(unsafe { f(h.0, &mut v) }, error::OK);
        v
    };
    assert_eq!(u32_of(crimson_save_get_payload_size) as usize, file.len() - 128);
    assert_eq!(u32_of(crimson_save_get_uncompressed_size) as usize, raw.len());
    assert_eq!(u32_of(crimson_save_get_schema_type_count), 7);
    assert_eq!(u32_of(crimson_save_get_toc_entry_count), 3);
    assert_eq!(u32_of(crimson_save_get_block_count), 3);
}

/// Saving an unedited save reproduces the file: same nonce, same body.
#[test]
fn unedited_save_is_written_back_unchanged() {
    let file = save_file(&body(SCHEMA, &blocks()));
    let h = try_load(&file).unwrap_or_else(|c| panic!("{c}"));
    assert!(written(&h) == file);
}

#[test]
fn load_reports_what_is_wrong_with_the_file() {
    let good = save_file(&body(SCHEMA, &blocks()));
    let patched = |at: usize, bytes: &[u8]| {
        let mut f = good.clone();
        f[at..at + bytes.len()].copy_from_slice(bytes);
        f
    };
    let payload = (good.len() - 128) as u32;
    for (what, file, code) in [
        ("shorter than the header", good[..127].to_vec(), error::TOO_SMALL),
        ("magic", patched(0, b"EVAS"), error::BAD_MAGIC),
        ("version", patched(4, &9u16.to_le_bytes()), error::UNSUPPORTED_VERSION),
        ("payload past the file", patched(0x16, &(payload + 1).to_le_bytes()), error::PAYLOAD_OUT_OF_RANGE),
        ("uncompressed size", patched(0x12, &u32::MAX.to_le_bytes()), error::DECOMPRESS),
        ("garbled payload", patched(0x80, &[!good[0x80]; 32]), error::DECOMPRESS),
        ("body magic", save_file(&[0; 64]), error::BODY_PARSE),
    ] {
        assert_eq!(try_load(&file).err(), Some(code), "{what}");
    }

    let mut h = null_mut();
    let missing = c_path(&tempfile::tempdir().unwrap().path().join("missing.save"));
    unsafe {
        assert_eq!(crimson_save_load_from_file(missing.as_ptr(), &mut h), error::IO);
        assert_eq!(crimson_save_load_from_file(c"\xff\xfe".as_ptr(), &mut h), error::INVALID_PATH);
        assert_eq!(crimson_save_load_from_file(null(), &mut h), error::NULL_ARG);
        assert_eq!(crimson_save_load_from_file(missing.as_ptr(), null_mut()), error::NULL_ARG);
        crimson_save_free(null_mut());
    }
    assert!(h.is_null());
}

/// A save whose HMAC does not verify still loads, but is written only while
/// the caller allows the re-seal.
#[test]
fn unverified_save_is_written_only_with_the_opt_in() {
    let raw = body(SCHEMA, &blocks());
    let mut file = save_file(&raw);
    file[0x2A] ^= 1;
    let h = try_load(&file).unwrap_or_else(|c| panic!("{c}"));
    let mut ok = -1;
    assert_eq!(unsafe { crimson_save_get_hmac_ok(h.0, &mut ok) }, error::OK);
    assert_eq!(ok, 0);

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.save");
    let write = || unsafe { crimson_save_write_to_file(h.0, c_path(&out).as_ptr()) };
    assert_eq!(write(), error::HMAC_UNVERIFIED);
    for (allow, code) in [(1, error::OK), (0, error::HMAC_UNVERIFIED)] {
        assert_eq!(unsafe { crimson_save_set_allow_hmac_rewrap(h.0, allow) }, error::OK);
        std::fs::remove_file(&out).ok();
        assert_eq!(write(), code);
        assert_eq!(out.exists(), code == error::OK);
        if code == error::OK {
            let back = Save::parse(&std::fs::read(&out).unwrap()).unwrap();
            assert!(back.hmac_ok && back.body == raw);
        }
    }
    assert_eq!(unsafe { crimson_save_set_allow_hmac_rewrap(null_mut(), 1) }, error::NULL_ARG);
}

#[test]
fn failed_write_reports_it_and_leaves_no_temporary_file() {
    let h = load(SCHEMA, &blocks());
    let dir = tempfile::tempdir().unwrap();
    // The target is a non-empty directory, so the final rename cannot succeed.
    let taken = dir.path().join("taken");
    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("keep"), b"x").unwrap();
    unsafe {
        assert_eq!(crimson_save_write_to_file(h.0, c_path(&taken).as_ptr()), error::WRITE_FAILED);
        let nowhere = c_path(&dir.path().join("no-such-dir").join("s.save"));
        assert_eq!(crimson_save_write_to_file(h.0, nowhere.as_ptr()), error::WRITE_FAILED);
        assert_eq!(crimson_save_write_to_file(h.0, c"\xff".as_ptr()), error::INVALID_PATH);
        assert_eq!(crimson_save_write_to_file(h.0, null()), error::NULL_ARG);
        assert_eq!(crimson_save_write_to_file(null(), nowhere.as_ptr()), error::NULL_ARG);
    }
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["taken"]);
}

// ── Reading blocks ─────────────────────────────────────────────────────────

#[test]
fn block_info_and_class_name_describe_each_toc_entry() {
    let raw = body(SCHEMA, &blocks());
    let h = load_body(&raw);
    let toc = schema_bytes(SCHEMA).len();
    let mut end = toc + 12 + 3 * 20;
    for (i, (class, name, present)) in
        [(0, "CharacterStatusSaveData", 22), (2, "InventorySaveData", 1), (0, "CharacterStatusSaveData", 4)].into_iter().enumerate()
    {
        let mut info = CrimsonBlockInfo::default();
        assert_eq!(unsafe { crimson_save_get_block_info(h.0, i as u32, &mut info) }, error::OK);
        assert_eq!((info.class_index, info.fields_present, info.fields_decoded), (class, present, present), "block {i}");
        assert_eq!(info.data_offset as usize, end, "blocks are laid out back to back");
        end += info.data_size as usize;

        let mut need = 0;
        let mut buf = [0xAAu8; 64];
        let get = |buf: *mut u8, len, need: *mut usize| unsafe {
            crimson_save_get_block_class_name(h.0, i as u32, buf, len, need)
        };
        assert_eq!(get(null_mut(), 0, &mut need), error::BUFFER_TOO_SMALL);
        assert_eq!(need, name.len() + 1);
        assert_eq!(get(buf.as_mut_ptr(), name.len(), null_mut()), error::BUFFER_TOO_SMALL);
        assert_eq!(buf[0], 0xAA, "a short buffer is left alone");
        assert_eq!(get(buf.as_mut_ptr(), need, null_mut()), error::OK);
        assert_eq!(CStr::from_bytes_until_nul(&buf).unwrap().to_str().unwrap(), name);
    }
    assert_eq!(end, raw.len());

    let mut info = CrimsonBlockInfo::default();
    unsafe {
        assert_eq!(crimson_save_get_block_info(h.0, 3, &mut info), error::OUT_OF_RANGE);
        assert_eq!(crimson_save_get_block_class_name(h.0, 3, null_mut(), 0, null_mut()), error::OUT_OF_RANGE);
        assert_eq!(crimson_save_get_block_json(h.0, 3, null_mut(), 0, null_mut()), error::OUT_OF_RANGE);
        assert_eq!(crimson_save_get_block_class_name(null(), 0, null_mut(), 0, null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_get_block_json(null(), 0, null_mut(), 0, null_mut()), error::NULL_ARG);
    }
}

/// The whole document for a block with an escaped name, an absent list and a
/// list of two elements, written out from the documented shape.
#[test]
fn block_json_matches_the_documented_shape() {
    const S: &[TypeSpec] = &[
        ("Root", &[("_a\"\\\n\r\t\u{1}", "uint32_t", 0, 4), ("_none", "Kid", 6, 0), ("_kids", "Kid", 7, 0)]),
        ("Kid", &[("_k", "uint8_t", 0, 1)]),
    ];
    let kids = vec![obj("Kid", vec![("_k", u8v(5))]), obj("Kid", vec![])];
    let h = load(S, &[obj("Root", vec![(S[0].1[0].0, u32v(77)), ("_kids", Val::List(kids))])]);

    let b = schema_bytes(S).len() + 12 + 20;
    let field = |i: u32, name: &str, ty: &str, kind: u32, size: u32, present: bool, rest: String| {
        format!(
            r#"{{"field_index":{i},"name":"{name}","type_name":"{ty}","meta_kind":{kind},"meta_size":{size},"meta_aux":0,"present":{present},{rest}}}"#
        )
    };
    let kid = |off: usize, size: usize, mask: &str, f: String| {
        format!(
            r#"{{"class_index":1,"class_name":"Kid","data_offset":{off},"data_size":{size},"mask_bytes_hex":"{mask}","trailing_pad_hex":"","fields":[{f}],"undecoded_ranges":[]}}"#
        )
    };
    let tail = r#""note":"","child":null,"elements":null"#;
    // Block header 7 bytes, `_a` 4, marker 1, list header 18, then a wrapper
    // of 18 and a payload of 8 plus the element's fields.
    let first = kid(
        b + 30,
        27,
        "01",
        field(0, "_k", "uint8_t", 0, 1, true, format!(
            r#""kind":"fixed_prefix","scalar_tag":"u8","value":"5 <u8>","start":{},"end":{},{tail}"#, b + 52, b + 53
        )),
    );
    let second = kid(
        b + 57,
        26,
        "00",
        field(0, "_k", "uint8_t", 0, 1, false, format!(
            r#""kind":"absent","scalar_tag":"u8","value":"(absent)","start":0,"end":0,{tail}"#
        )),
    );
    let fields = [
        field(0, r#"_a\"\\\n\r\t\u0001"#, "uint32_t", 0, 4, true, format!(
            r#""kind":"fixed_prefix","scalar_tag":"u32","value":"77 <u32>","start":{},"end":{},{tail}"#, b + 7, b + 11
        )),
        field(1, "_none", "Kid", 6, 0, false, format!(
            r#""kind":"absent","value":"(absent)","start":{},"end":{},{tail}"#, b + 11, b + 12
        )),
        field(2, "_kids", "Kid", 7, 0, true, format!(
            r#""kind":"object_list","value":"[2 elements, variant=zero1_count_u24]","start":{},"end":{},"note":"zero1_count_u24","child":null,"elements":[{first},{second}]"#,
            b + 12, b + 83
        )),
    ];
    assert_eq!(
        json(&h, 0),
        format!(
            r#"{{"class_index":0,"class_name":"Root","data_offset":{b},"data_size":83,"mask_bytes_hex":"05","trailing_pad_hex":"","fields":[{}],"undecoded_ranges":[]}}"#,
            fields.join(",")
        )
    );
}

#[test]
fn block_json_formats_every_value_kind() {
    let h = load(SCHEMA, &blocks());
    let j = json(&h, CHAR_BLOCK);
    for (name, value) in [
        ("_characterKey", "1001 <u32>"),
        ("_isAlive", "true <bool>"),
        ("_u8", "200 <u8>"),
        ("_u16", "60000 <u16>"),
        ("_u64", "1099511627776 <u64>"),
        ("_i8", "-2 <i8>"),
        ("_i16", "-300 <i16>"),
        ("_i32", "-70000 <i32>"),
        ("_i64", "-5000000000 <i64>"),
        ("_f32", "1.5 <f32>"),
        ("_f64", "-0.25 <f64>"),
        ("_position", "[1, -2.5, 3.25] <f32x3>"),
        ("_absentPosition", "(absent)"),
        ("_absentList", "(absent)"),
        ("_rotation", "[0, 0.5, -0.5, 1] <f32x4>"),
        ("_uuid", "[0x12345678, 0x00000001, 0x00000002, 0xffffffff] <u32x4>"),
        ("_transform", "40 bytes <bytes>"),
        ("_name", "<5 items, 5 bytes>"),
        ("_wide", "<2 items, 4 bytes>"),
        ("_tags", "[7, 8, 9] <u32_dynamic_array, generic>"),
        ("_ids", "[5, 8589934592] <u64_dynamic_array, generic>"),
    ] {
        assert_eq!(json_value(&j, name), value, "{name}");
    }
    assert!(json_value(&j, "_mount").starts_with("-> MountSaveData (offset "));
    assert!(json_value(&j, "_mount").ends_with(") inline -> 4 fields"));
    assert_eq!(json_value(&j[j.find("\"name\":\"_mount\"").unwrap()..], "_level"), "12 <u32>", "the child is nested");
}

/// The long-array and long-payload forms of the display string.
#[test]
fn long_arrays_are_cut_short_in_the_display_string() {
    let bytes: Vec<u8> = (0..14u64).flat_map(|i| i.to_le_bytes()).collect();
    assert_eq!(
        format_dynamic_array(14, &bytes, "generic", 8),
        "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, … (2 more)] <u64_dynamic_array, generic>"
    );
    let hex = "ab".repeat(24);
    assert_eq!(
        format_dynamic_array(2, &[0xAB; 32], "compact", 16),
        format!("<2 items, 32 bytes, compact, hex={hex}…>")
    );
    // Bytes that are not `count` whole elements are shown raw.
    for size in [4, 8] {
        let bytes = vec![0xCD; size as usize + 1];
        assert_eq!(
            format_dynamic_array(1, &bytes, "generic", size),
            format!("<1 items, {} bytes, generic, hex={}>", size + 1, "cd".repeat(size as usize + 1))
        );
    }
}

// ── Enumeration ────────────────────────────────────────────────────────────

/// Two-call enumeration: `(records, version)`.
fn inventory(h: &Loaded) -> (Vec<CrimsonInventoryItemRecord>, u64) {
    let (mut n, mut v) = (usize::MAX, u64::MAX);
    let rc = unsafe { crimson_save_list_inventory_items(h.0, null_mut(), 0, &mut n, &mut v) };
    assert_eq!(rc, if n == 0 { error::OK } else { error::BUFFER_TOO_SMALL });
    let mut out = Vec::with_capacity(n);
    if n > 0 {
        assert_eq!(
            unsafe { crimson_save_list_inventory_items(h.0, out.as_mut_ptr(), n - 1, &mut n, null_mut()) },
            error::BUFFER_TOO_SMALL
        );
        assert_eq!(unsafe { crimson_save_list_inventory_items(h.0, out.as_mut_ptr(), n, &mut n, null_mut()) }, error::OK);
        unsafe { out.set_len(n) };
    }
    (out, v)
}

#[test]
fn inventory_records_carry_each_slot_and_its_path() {
    let h = load(SCHEMA, &blocks());
    let (records, v) = inventory(&h);
    assert_eq!(v, 0);
    // (container, item, inventory key, item key, transferred, slot, flags, item no, stack)
    let rows: Vec<_> = records
        .iter()
        .map(|r| {
            assert_eq!(r.block_idx, INV_BLOCK);
            (
                (r.inventory_element_idx, r.item_element_idx, r.inventory_key),
                (r.item_key, r.transferred_item_key, r.slot_no, r.flags, r.item_no, r.stack_count),
            )
        })
        .collect();
    let both = inventory_item_flags::LOCKED | inventory_item_flags::NEW_MARK;
    assert_eq!(
        rows,
        [
            ((0, 0, 2), (5001, 0, 1, 0, 1, 10)),
            ((0, 1, 2), (5002, 0, 2, 0, 2, 20)),
            ((0, 2, 2), (5003, 777, 3, both, 3, 30)),
            ((2, 0, 5), (5004, 0, 4, 0, 4, 40)),
        ]
    );
    // The indices address that slot in the setters, and the version follows.
    let r = records[3];
    let path = to_item(r.inventory_element_idx, r.item_element_idx);
    assert_eq!(set_scalar(&h, r.block_idx, &path, item_field("_stackCount"), &99u64.to_le_bytes()), error::OK);
    let (after, v) = inventory(&h);
    assert_eq!((after[3].stack_count, v), (99, 1));
}

/// Keys and slot numbers widened to u32 read the same; a cleared flag, an
/// absent container list and a save without an inventory add nothing.
#[test]
fn inventory_records_accept_widened_keys_and_skip_absent_lists() {
    const WIDE: &[TypeSpec] = &[
        ("InventorySaveData", &[("_version", "uint32_t", 0, 4), ("_inventorylist", "InventoryElementSaveData", 6, 0)]),
        ("InventoryElementSaveData", &[("_inventoryKey", "InventoryKey", 0, 4), ("_itemList", "ItemSaveData", 6, 0)]),
        ("ItemSaveData", &[("_itemKey", "ItemKey", 0, 4), ("_slotNo", "uint32_t", 0, 4), ("_isLocked", "bool", 0, 1)]),
    ];
    let it = obj("ItemSaveData", vec![("_itemKey", u32v(6001)), ("_slotNo", u32v(70_000)), ("_isLocked", u8v(0))]);
    let keyless = obj("InventoryElementSaveData", vec![("_itemList", Val::List(vec![it.clone()]))]);
    let keyed = obj("InventoryElementSaveData", vec![("_inventoryKey", u32v(80_000)), ("_itemList", Val::List(vec![it]))]);
    let h = load(
        WIDE,
        &[
            obj("InventorySaveData", vec![]),
            obj("InventorySaveData", vec![("_version", u32v(1)), ("_inventorylist", Val::List(vec![keyless, keyed]))]),
        ],
    );
    let (r, _) = inventory(&h);
    let rows: Vec<_> = r.iter().map(|r| (r.block_idx, r.inventory_element_idx, r.inventory_key, r.slot_no, r.flags)).collect();
    assert_eq!(rows, [(1, 0, 0, 70_000, 0), (1, 1, 80_000, 70_000, 0)]);

    let none = load(SCHEMA, &[character()]);
    assert!(inventory(&none).0.is_empty());
}

#[test]
fn character_refs_cover_scalars_arrays_children_and_list_elements() {
    let h = load(SCHEMA, &blocks());
    let list = |out: *mut CrimsonCharacterRefRecord, cap, n: &mut usize, v: *mut u64| unsafe {
        crimson_save_list_character_refs(h.0, out, cap, n, v)
    };
    let (mut n, mut v) = (0, u64::MAX);
    assert_eq!(list(null_mut(), 0, &mut n, &mut v), error::BUFFER_TOO_SMALL);
    assert_eq!((n, v), (6, 0));
    let mut out = vec![CrimsonCharacterRefRecord { block_idx: 9, character_key: 9, class_index: 9, reserved0: 9 }; n];
    assert_eq!(list(out.as_mut_ptr(), n - 1, &mut n, null_mut()), error::BUFFER_TOO_SMALL);
    assert_eq!(out[0].block_idx, 9, "a short buffer is left alone");
    assert_eq!(list(out.as_mut_ptr(), n, &mut n, null_mut()), error::OK);
    let rows: Vec<_> = out.iter().map(|r| (r.block_idx, r.class_index, r.character_key, r.reserved0)).collect();
    // Block and class are the top-level block's, whatever the depth.
    assert_eq!(rows, [(0, 0, 1001, 0), (0, 0, 1002, 0), (0, 0, 1003, 0), (0, 0, 1004, 0), (1, 2, 1005, 0), (2, 0, 1006, 0)]);

    let none = load(SCHEMA, &[obj("InventorySaveData", vec![])]);
    let mut n = 7;
    assert_eq!(unsafe { crimson_save_list_character_refs(none.0, null_mut(), 0, &mut n, null_mut()) }, error::OK);
    assert_eq!(n, 0);
}

#[test]
fn enumerators_refuse_null_arguments() {
    let h = load(SCHEMA, &blocks());
    let mut n = 0;
    let mut v = 0;
    unsafe {
        assert_eq!(crimson_save_list_inventory_items(null(), null_mut(), 0, &mut n, null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_list_inventory_items(h.0, null_mut(), 0, null_mut(), null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_list_inventory_items(h.0, null_mut(), 1, &mut n, null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_list_character_refs(null(), null_mut(), 0, &mut n, null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_list_character_refs(h.0, null_mut(), 0, null_mut(), null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_list_character_refs(h.0, null_mut(), 1, &mut n, null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_get_mutation_version(null(), &mut v), error::NULL_ARG);
        assert_eq!(crimson_save_get_mutation_version(h.0, null_mut()), error::NULL_ARG);
    }
}

// ── Scalar edits ───────────────────────────────────────────────────────────

#[test]
fn scalar_set_changes_that_value_and_nothing_else() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let key = 4242u32.to_le_bytes();
    assert_eq!(
        unsafe { crimson_save_set_scalar_field(h.0, TAIL_BLOCK, char_field("_characterKey"), key.as_ptr(), 4) },
        error::OK
    );
    set(&mut m[2], "_characterKey", u32v(4242));
    assert_eq!(json_value(&json(&h, TAIL_BLOCK), "_characterKey"), "4242 <u32>");
    assert_saved(&h, &m);

    // Through a list element's inline child, and through a locator.
    let mut path = to_item(0, 2).to_vec();
    path.push(step("ItemSaveData", "_charge", 0));
    assert_eq!(set_scalar(&h, INV_BLOCK, &path, field("ChargeSaveData", "_charges"), &8u32.to_le_bytes()), error::OK);
    set(child(&mut items(&mut m, 0)[2], "_charge"), "_charges", u32v(8));
    assert_eq!(set_scalar(&h, CHAR_BLOCK, &to_mount(), field("MountSaveData", "_level"), &13u32.to_le_bytes()), error::OK);
    set(child(&mut m[0], "_mount"), "_level", u32v(13));
    assert_saved(&h, &m);
    assert_eq!(version(&h), 3, "one bump per edit; reads and writes add none");
}

#[test]
fn vector_setters_pack_their_components_little_endian() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let c = CHAR_BLOCK;
    let f = char_field;
    let uuid = |v: [u32; 4]| Val::Raw(v.iter().flat_map(|x| x.to_le_bytes()).collect());
    unsafe {
        assert_eq!(crimson_save_set_float3_field_path(h.0, c, null(), 0, f("_position"), 9.0, 8.0, 7.0), error::OK);
        assert_eq!(crimson_save_set_float4_field_path(h.0, c, null(), 0, f("_rotation"), 6.0, 5.0, 4.0, 3.0), error::OK);
        assert_eq!(crimson_save_set_uint4_field_path(h.0, c, null(), 0, f("_uuid"), 10, 20, 30, 40), error::OK);
        assert_eq!(crimson_save_set_float3_field_present(h.0, c, null(), 0, f("_absentPosition"), 1, 1.0, 2.0, 3.0), error::OK);
        assert_eq!(crimson_save_set_float4_field_present(h.0, c, null(), 0, f("_absentRotation"), 1, 1.0, 2.0, 3.0, 4.0), error::OK);
        assert_eq!(crimson_save_set_uint4_field_present(h.0, c, null(), 0, f("_absentUuid"), 1, 1, 2, 3, 4), error::OK);
    }
    set(&mut m[0], "_position", f32s(&[9.0, 8.0, 7.0]));
    set(&mut m[0], "_rotation", f32s(&[6.0, 5.0, 4.0, 3.0]));
    set(&mut m[0], "_uuid", uuid([10, 20, 30, 40]));
    let without = m.clone();
    set(&mut m[0], "_absentPosition", f32s(&[1.0, 2.0, 3.0]));
    set(&mut m[0], "_absentRotation", f32s(&[1.0, 2.0, 3.0, 4.0]));
    set(&mut m[0], "_absentUuid", uuid([1, 2, 3, 4]));
    assert_saved(&h, &m);

    // Flag 0 takes the whole vector away and ignores the components.
    unsafe {
        assert_eq!(crimson_save_set_float3_field_present(h.0, c, null(), 0, f("_absentPosition"), 0, 1.0, 1.0, 1.0), error::OK);
        assert_eq!(crimson_save_set_float4_field_present(h.0, c, null(), 0, f("_absentRotation"), 0, 1.0, 1.0, 1.0, 1.0), error::OK);
        assert_eq!(crimson_save_set_uint4_field_present(h.0, c, null(), 0, f("_absentUuid"), 0, 1, 1, 1, 1), error::OK);
    }
    assert_saved(&h, &without);
}

/// Presence toggles before, between and after the arrays and markers of a
/// block, at the top level and in a list element.
#[test]
fn scalar_presence_toggles_insert_and_remove_the_bytes_in_schema_order() {
    let original = blocks();
    let mut m = original.clone();
    let h = load(SCHEMA, &m);
    let sparse: [(&'static str, Vec<u8>); 4] = [
        ("_isAlive", vec![1]),
        ("_u16", 513u16.to_le_bytes().to_vec()),
        ("_uuid", (0..16).collect()),
        ("_absentKey", 77u32.to_le_bytes().to_vec()),
    ];
    for (name, bytes) in &sparse {
        assert_eq!(set_present(&h, TAIL_BLOCK, &[], char_field(name), Some(bytes)), error::OK, "{name}");
        set(&mut m[2], name, Val::Raw(bytes.clone()));
        assert_saved(&h, &m);
    }
    let path = to_item(0, 1);
    assert_eq!(set_present(&h, INV_BLOCK, &path, item_field("_isLocked"), Some(&[1])), error::OK);
    set(&mut items(&mut m, 0)[1], "_isLocked", u8v(1));
    assert_saved(&h, &m);

    // Present again overwrites the value.
    assert_eq!(set_present(&h, TAIL_BLOCK, &[], char_field("_u16"), Some(&[9, 0])), error::OK);
    set(&mut m[2], "_u16", u16v(9));
    assert_saved(&h, &m);

    for (name, _) in &sparse {
        assert_eq!(set_present(&h, TAIL_BLOCK, &[], char_field(name), None), error::OK, "{name}");
    }
    assert_eq!(set_present(&h, INV_BLOCK, &path, item_field("_isLocked"), None), error::OK);
    assert_saved(&h, &original);
}

fn scalar_op(block_idx: u32, path: &[CrimsonPathStep], field_idx: u32, bytes: &[u8]) -> CrimsonScalarBatchOp {
    CrimsonScalarBatchOp {
        block_idx,
        field_idx,
        path: path.as_ptr(),
        path_len: path.len(),
        bytes: bytes.as_ptr(),
        bytes_len: bytes.len(),
    }
}

fn present_op(block_idx: u32, path: &[CrimsonPathStep], field_idx: u32, bytes: Option<&[u8]>) -> CrimsonScalarPresentBatchOp {
    CrimsonScalarPresentBatchOp {
        block_idx,
        field_idx,
        path: path.as_ptr(),
        path_len: path.len(),
        make_present: i32::from(bytes.is_some()),
        bytes: bytes.map_or(null(), <[u8]>::as_ptr),
        bytes_len: bytes.map_or(0, <[u8]>::len),
    }
}

fn remove_op(block_idx: u32, path: &[CrimsonPathStep], field_idx: u32, element_idx: u32) -> CrimsonListRemoveBatchOp {
    CrimsonListRemoveBatchOp { block_idx, field_idx, path: path.as_ptr(), path_len: path.len(), element_idx }
}

/// Run a batch and return `(code, failed op)`; the failed index is optional,
/// so a null pointer for it must work too.
macro_rules! batch {
    ($f:ident, $h:expr, $ops:expr) => {{
        let ops = &$ops[..];
        let mut failed = 12345usize;
        let rc = unsafe { $f($h.0, ops.as_ptr(), ops.len(), &mut failed) };
        (rc, failed)
    }};
}

#[test]
fn batches_apply_every_op_with_one_version_bump() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let (first, second) = (to_item(0, 0), to_item(2, 0));
    let bytes = [500u64.to_le_bytes(), 600u64.to_le_bytes()];
    let stack = item_field("_stackCount");
    let ops = [
        scalar_op(INV_BLOCK, &first, stack, &bytes[1]),
        scalar_op(INV_BLOCK, &second, stack, &bytes[1]),
        // The same target twice: the later op wins.
        scalar_op(INV_BLOCK, &first, stack, &bytes[0]),
        scalar_op(TAIL_BLOCK, &[], char_field("_last"), &[1, 0, 0, 0]),
    ];
    assert_eq!(batch!(crimson_save_set_scalar_fields_batch, h, ops), (error::OK, usize::MAX));
    set(&mut items(&mut m, 0)[0], "_stackCount", u64v(500));
    set(&mut items(&mut m, 2)[0], "_stackCount", u64v(600));
    set(&mut m[2], "_last", u32v(1));
    assert_saved(&h, &m);
    assert_eq!(version(&h), 1);

    let ops = [
        present_op(INV_BLOCK, &first, item_field("_isLocked"), Some(&[1])),
        present_op(INV_BLOCK, &second, item_field("_stackCount"), None),
        present_op(CHAR_BLOCK, &[], char_field("_absentKey"), Some(&[5, 0, 0, 0])),
    ];
    assert_eq!(batch!(crimson_save_set_scalar_fields_present_batch, h, ops), (error::OK, usize::MAX));
    set(&mut items(&mut m, 0)[0], "_isLocked", u8v(1));
    unset(&mut items(&mut m, 2)[0], "_stackCount");
    set(&mut m[0], "_absentKey", u32v(5));
    assert_saved(&h, &m);
    assert_eq!(version(&h), 2);

    let bag = to_container(0);
    let ops = [remove_op(INV_BLOCK, &bag, item_list(), 2), remove_op(INV_BLOCK, &bag, item_list(), 0)];
    assert_eq!(batch!(crimson_save_list_remove_elements_batch, h, ops), (error::OK, usize::MAX));
    items(&mut m, 0).remove(2);
    items(&mut m, 0).remove(0);
    assert_saved(&h, &m);
    assert_eq!(version(&h), 3);
}

/// The failed-op pointer is optional when every op applies, too, in and out
/// of a deferred batch.
#[test]
fn batches_run_without_a_failed_op_pointer() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let last = char_field("_last");
    let bag = to_container(0);
    for (deferred, value) in [(false, 1u32), (true, 2)] {
        if deferred {
            assert_eq!(begin(&h), error::OK);
        }
        let bytes = value.to_le_bytes();
        unsafe {
            let set = [scalar_op(TAIL_BLOCK, &[], last, &bytes)];
            assert_eq!(crimson_save_set_scalar_fields_batch(h.0, set.as_ptr(), 1, null_mut()), error::OK);
            let toggle = [present_op(CHAR_BLOCK, &[], char_field("_absentKey"), Some(&bytes))];
            assert_eq!(crimson_save_set_scalar_fields_present_batch(h.0, toggle.as_ptr(), 1, null_mut()), error::OK);
            let drop = [remove_op(INV_BLOCK, &bag, item_list(), 0)];
            assert_eq!(crimson_save_list_remove_elements_batch(h.0, drop.as_ptr(), 1, null_mut()), error::OK);
        }
        if deferred {
            assert_eq!(end(&h), error::OK);
        }
        set(&mut m[2], "_last", u32v(value));
        set(&mut m[0], "_absentKey", u32v(value));
        items(&mut m, 0).remove(0);
        assert_saved(&h, &m);
    }
}

/// The first bad op stops the batch, is reported by index, and undoes the
/// ops before it.
#[test]
fn failing_batch_changes_nothing_and_names_the_op() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    let path = to_item(0, 0);
    let bag = to_container(0);
    let (one, eight) = ([1u8], [1u8; 8]);
    let stack = item_field("_stackCount");
    let locked = item_field("_isLocked");

    let good = scalar_op(INV_BLOCK, &path, stack, &eight);
    let null_path = CrimsonScalarBatchOp { path: null(), ..good };
    let null_bytes = CrimsonScalarBatchOp { bytes: null(), ..good };
    for (bad, code) in [
        (scalar_op(INV_BLOCK, &path, stack, &one), error::LENGTH_MISMATCH),
        (scalar_op(INV_BLOCK, &path, locked, &one), error::NOT_SCALAR),
        (scalar_op(9, &[], 0, &one), error::OUT_OF_RANGE),
        (null_path, error::NULL_ARG),
        (null_bytes, error::NULL_ARG),
    ] {
        assert_eq!(batch!(crimson_save_set_scalar_fields_batch, h, [good, bad]), (code, 1));
        assert_eq!(unsafe { crimson_save_set_scalar_fields_batch(h.0, [bad].as_ptr(), 1, null_mut()) }, code);
    }

    let good = present_op(INV_BLOCK, &path, locked, Some(&one));
    let null_path = CrimsonScalarPresentBatchOp { path: null(), ..good };
    let null_bytes = CrimsonScalarPresentBatchOp { bytes: null(), ..good };
    for (bad, code) in [
        (present_op(INV_BLOCK, &path, stack, Some(&one)), error::LENGTH_MISMATCH),
        (present_op(INV_BLOCK, &bag, item_list(), None), error::NOT_SCALAR_FIELD_KIND),
        (null_path, error::NULL_ARG),
        (null_bytes, error::NULL_ARG),
    ] {
        assert_eq!(batch!(crimson_save_set_scalar_fields_present_batch, h, [good, bad]), (code, 1));
        assert_eq!(unsafe { crimson_save_set_scalar_fields_present_batch(h.0, [bad].as_ptr(), 1, null_mut()) }, code);
    }

    // The index that was valid before the first remove no longer is.
    let good = remove_op(INV_BLOCK, &bag, item_list(), 0);
    let null_path = CrimsonListRemoveBatchOp { path: null(), ..good };
    for (bad, code) in [
        (remove_op(INV_BLOCK, &bag, item_list(), 2), error::OUT_OF_RANGE),
        (remove_op(INV_BLOCK, &bag, 0, 0), error::NOT_SCALAR),
        (null_path, error::NULL_ARG),
    ] {
        assert_eq!(batch!(crimson_save_list_remove_elements_batch, h, [good, bad]), (code, 1));
    }
    assert_eq!(unsafe { crimson_save_list_remove_elements_batch(h.0, [null_path].as_ptr(), 1, null_mut()) }, error::NULL_ARG);

    assert_eq!(version(&h), 0);
    assert_saved(&h, &m);
}

#[test]
fn empty_and_null_batches() {
    let h = load(SCHEMA, &blocks());
    macro_rules! check {
        ($f:ident) => {
            let mut failed = 0usize;
            unsafe {
                assert_eq!($f(h.0, null(), 0, &mut failed), error::OK);
                assert_eq!(failed, usize::MAX);
                assert_eq!($f(h.0, null(), 0, null_mut()), error::OK);
                assert_eq!($f(h.0, null(), 1, &mut failed), error::NULL_ARG);
                assert_eq!($f(null_mut(), null(), 0, &mut failed), error::NULL_ARG);
            }
        };
    }
    check!(crimson_save_set_scalar_fields_batch);
    check!(crimson_save_set_scalar_fields_present_batch);
    check!(crimson_save_list_remove_elements_batch);
    assert_eq!(version(&h), 0, "an empty batch is not an edit");
}

// ── List edits ─────────────────────────────────────────────────────────────

#[test]
fn list_remove_and_clone_edit_the_list_and_relocate_the_rest() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let bag = to_container(0);
    // A clone of the item with nested wrappers goes to the front, in the
    // middle and at the end.
    for (src, dst) in [(2, 0), (3, 2), (4, 5)] {
        assert_eq!(clone_el(&h, INV_BLOCK, &bag, item_list(), src, dst), error::OK);
        let copy = items(&mut m, 0)[src as usize].clone();
        items(&mut m, 0).insert(dst as usize, copy);
        assert_saved(&h, &m);
    }
    assert_eq!(remove(&h, INV_BLOCK, &bag, item_list(), 1), error::OK);
    items(&mut m, 0).remove(1);
    assert_saved(&h, &m);
    // A whole container out of the outer list.
    assert_eq!(remove(&h, INV_BLOCK, &[], 0, 0), error::OK);
    list(&mut m[1], "_inventorylist").remove(0);
    assert_saved(&h, &m);
    assert_eq!(version(&h), 5);
}

#[test]
fn list_index_bounds() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    let bag = to_container(0);
    let shell = empty_element(&h, class_index(SCHEMA, "ItemSaveData") as u32);
    assert_eq!(remove(&h, INV_BLOCK, &bag, item_list(), 3), error::OUT_OF_RANGE);
    assert_eq!(clone_el(&h, INV_BLOCK, &bag, item_list(), 3, 0), error::OUT_OF_RANGE);
    assert_eq!(clone_el(&h, INV_BLOCK, &bag, item_list(), 0, 4), error::OUT_OF_RANGE);
    assert_eq!(insert(&h, INV_BLOCK, &bag, item_list(), 4, &shell), error::OUT_OF_RANGE);
    let here = (&h, INV_BLOCK, &bag[..], item_list());
    assert_eq!(transplant(here, 4, here, 0), error::OUT_OF_RANGE);
    assert_eq!(transplant(here, 0, here, 3), error::OUT_OF_RANGE);
    assert_saved(&h, &m);
    assert_eq!(version(&h), 0);
}

/// Wrapper `[u16 mask bytes][mask][u16 class][u8][u32][u32][u32]`, payload
/// `[u32 0][0x01 per absent array or list][u32 size]`, all zero otherwise.
#[test]
fn empty_element_bytes_follow_the_documented_layout() {
    let h = load(SCHEMA, &blocks());
    let expected = |class: u16, mbc: u16, markers: usize| {
        let mut b = mbc.to_le_bytes().to_vec();
        b.extend(vec![0; mbc as usize]);
        b.extend(class.to_le_bytes());
        b.extend([0; 13]);
        b.extend([0; 4]);
        b.extend(vec![1; markers]);
        b.extend((4 + markers as u32).to_le_bytes());
        b
    };
    assert_eq!(empty_element(&h, 4), expected(4, 2, 1), "ItemSaveData: 9 fields, one list");
    assert_eq!(empty_element(&h, 6), expected(6, 1, 0), "ChargeSaveData: scalars only");
    assert_eq!(empty_element(&h, 0), expected(0, 4, 5), "CharacterStatusSaveData: 30 fields, five arrays and lists");

    let mut need = 0;
    unsafe {
        assert_eq!(crimson_save_make_empty_element_bytes(h.0, 7, null_mut(), 0, &mut need), error::OUT_OF_RANGE);
        assert_eq!(crimson_save_make_empty_element_bytes(null(), 0, null_mut(), 0, &mut need), error::NULL_ARG);
    }
    // 128 fields is the most a 16-byte mask can hold.
    const F: FieldSpec = ("_f", "bool", 0, 1);
    let wide = load(&[("Root", &[F]), ("Fits", &[F; 128]), ("TooWide", &[F; 129])], &[obj("Root", vec![])]);
    assert_eq!(empty_element(&wide, 1), expected(1, 16, 0));
    assert_eq!(
        unsafe { crimson_save_make_empty_element_bytes(wide.0, 2, null_mut(), 0, null_mut()) },
        error::OUT_OF_RANGE
    );
}

#[test]
fn inserted_shell_is_an_all_absent_element_that_can_be_filled() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let bag = to_container(0);
    let shell = empty_element(&h, class_index(SCHEMA, "ItemSaveData") as u32);
    assert_eq!(insert(&h, INV_BLOCK, &bag, item_list(), 1, &shell), error::OK);
    items(&mut m, 0).insert(1, obj("ItemSaveData", vec![]));
    assert_body(&h, &body_with_shell(SCHEMA, &m, "ItemSaveData"));

    assert_eq!(set_present(&h, INV_BLOCK, &to_item(0, 1), item_field("_itemKey"), Some(&5005u32.to_le_bytes())), error::OK);
    let (records, _) = inventory(&h);
    assert_eq!(records.iter().map(|r| r.item_key).collect::<Vec<_>>(), [5001, 5005, 5002, 5003, 5004]);
}

#[test]
fn insert_refuses_bytes_of_the_wrong_class_or_shape() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    let bag = to_container(0);
    let socket_shell = empty_element(&h, class_index(SCHEMA, "SocketSaveData") as u32);
    assert_eq!(insert(&h, INV_BLOCK, &bag, item_list(), 0, &socket_shell), error::ELEMENT_CLASS_MISMATCH);
    for bad in [&socket_shell[..10], &[0xFF; 40], &[]] {
        assert_eq!(insert(&h, INV_BLOCK, &bag, item_list(), 0, bad), error::BODY_PARSE);
    }
    assert_eq!(
        unsafe { crimson_save_list_insert_element(h.0, INV_BLOCK, bag.as_ptr(), 1, item_list(), 0, null(), 4) },
        error::NULL_ARG
    );
    assert_saved(&h, &m);
}

/// Making an absent list present gives it one all-absent element; making it
/// absent again restores the original bytes.
#[test]
fn object_list_presence_round_trips() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    let path = to_item(0, 0);
    let sockets = item_field("_socketList");
    assert_eq!(list_present(&h, INV_BLOCK, &path, sockets, 1), error::OK);
    let mut with = m.clone();
    set(&mut items(&mut with, 0)[0], "_socketList", Val::List(vec![obj("SocketSaveData", vec![])]));
    let expected = body_with_shell(SCHEMA, &with, "SocketSaveData");
    assert_body(&h, &expected);
    // Already present: the elements stay.
    assert_eq!(list_present(&h, INV_BLOCK, &path, sockets, 1), error::OK);
    assert_body(&h, &expected);
    assert_eq!(list_present(&h, INV_BLOCK, &path, sockets, 0), error::OK);
    assert_saved(&h, &m);

    // Dropping a populated list leaves its marker. The element class of a
    // top-level list comes from the other block of the same class.
    let mut dropped = m.clone();
    unset(&mut items(&mut dropped, 0)[2], "_socketList");
    assert_eq!(list_present(&h, INV_BLOCK, &to_item(0, 2), sockets, 0), error::OK);
    assert_saved(&h, &dropped);
    assert_eq!(list_present(&h, CHAR_BLOCK, &[], char_field("_absentList"), 1), error::OK);
    set(&mut dropped[0], "_absentList", Val::List(vec![obj("SocketSaveData", vec![])]));
    assert_body(&h, &body_with_shell(SCHEMA, &dropped, "SocketSaveData"));
}

/// The element class is also found on an instance nested in a locator child.
#[test]
fn object_list_presence_learns_the_class_from_a_nested_instance() {
    const S: &[TypeSpec] = &[
        ("Holder", &[("_child", "Owner", 5, 0)]),
        ("Owner", &[("_id", "uint32_t", 0, 4), ("_list", "Kid", 6, 0)]),
        ("Kid", &[("_k", "uint8_t", 0, 1)]),
    ];
    let kids = Val::List(vec![obj("Kid", vec![("_k", u8v(4))])]);
    let full = obj("Owner", vec![("_id", u32v(1)), ("_list", kids)]);
    let mut m = [obj("Owner", vec![("_id", u32v(2))]), obj("Holder", vec![("_child", Val::Child(full))])];
    let h = load(S, &m);
    assert_eq!(list_present(&h, 0, &[], 1, 1), error::OK);
    set(&mut m[0], "_list", Val::List(vec![obj("Kid", vec![])]));
    assert_body(&h, &body_with_shell(S, &m, "Kid"));
}

#[test]
fn object_list_presence_refusals() {
    // No list of this field anywhere in the save tells its element class.
    let m = [obj("InventorySaveData", vec![("_inventorylist", Val::List(vec![container(1, vec![item(1, 5001)])]))])];
    let h = load(SCHEMA, &m);
    assert_eq!(list_present(&h, 0, &to_item(0, 0), item_field("_socketList"), 1), error::NOT_FOUND);
    for flag in [0, 1] {
        assert_eq!(list_present(&h, 0, &to_item(0, 0), item_field("_itemKey"), flag), error::NOT_OBJECT_LIST);
    }
    assert_saved(&h, &m);

    // An absent list written without its 0x01 marker. The model writes no
    // marker for an absent locator, so lay the save out with `_list` as a
    // locator and then declare it a list.
    const AS_LOCATOR: &[TypeSpec] = &[("Root", &[("_id", "uint32_t", 0, 4), ("_list", "Kid", 4, 0)]), ("Kid", &[("_k", "uint8_t", 0, 1)])];
    const AS_LIST: &[TypeSpec] = &[("Root", &[("_id", "uint32_t", 0, 4), ("_list", "Kid", 6, 0)]), ("Kid", &[("_k", "uint8_t", 0, 1)])];
    let kid = Val::List(vec![obj("Kid", vec![("_k", u8v(1))])]);
    let mut raw = body(AS_LOCATOR, &[obj("Root", vec![("_id", u32v(7))]), obj("Root", vec![("_id", u32v(8)), ("_list", kid)])]);
    let schema = schema_bytes(AS_LIST);
    raw[..schema.len()].copy_from_slice(&schema);
    let h = load_body(&raw);
    assert_eq!(json_value(&json(&h, 0), "_id"), "7 <u32>");
    assert_eq!(list_present(&h, 0, &[], 1, 1), error::MUTATION_INVALID);
    assert_body(&h, &raw);
}

// ── Transplant ─────────────────────────────────────────────────────────────

/// A list with no elements has an all-zero header. Whatever fills it writes the
/// count right after the 0x00 tag, so the save equals one written with that
/// element in place.
#[test]
fn filling_an_emptied_list_puts_the_count_after_the_tag() {
    use super::element_template::{crimson_save_export_element_template, crimson_save_list_insert_element_template};
    let bag = to_container(0);
    // The second container keeps an instance of the nested class the element
    // template needs to find in the target.
    let with = |items| {
        vec![obj("InventorySaveData", vec![("_inventorylist", Val::List(vec![container(7, items), container(8, vec![full_item()])]))])]
    };
    let full = with(vec![full_item()]);
    let src = load(SCHEMA, &full);
    let empty = with(vec![]);

    let emptied = || {
        let h = load(SCHEMA, &full);
        assert_eq!(remove(&h, 0, &bag, item_list(), 0), error::OK);
        assert_body(&h, &body(SCHEMA, &empty));
        h
    };
    for h in [emptied(), load(SCHEMA, &empty)] {
        assert_eq!(transplant((&h, 0, &bag, item_list()), 0, (&src, 0, &bag, item_list()), 0), error::OK);
        assert_saved(&h, &full);
    }
    for h in [emptied(), load(SCHEMA, &empty)] {
        let shell = empty_element(&h, class_index(SCHEMA, "ItemSaveData") as u32);
        assert_eq!(insert(&h, 0, &bag, item_list(), 0, &shell), error::OK);
        assert_body(&h, &body_with_shell(SCHEMA, &with(vec![obj("ItemSaveData", vec![])]), "ItemSaveData"));
    }
    let mut template = vec![0; 4096];
    let mut len = 0;
    assert_eq!(
        unsafe {
            crimson_save_export_element_template(
                src.0, 0, bag.as_ptr(), 1, item_list(), 0, template.as_mut_ptr(), template.len(), &mut len,
            )
        },
        error::OK
    );
    for h in [emptied(), load(SCHEMA, &empty)] {
        assert_eq!(
            unsafe {
                crimson_save_list_insert_element_template(
                    h.0, 0, bag.as_ptr(), 1, item_list(), 0, template.as_ptr(), len, null_mut(),
                )
            },
            error::OK
        );
        assert_saved(&h, &full);
    }
}

/// The classes of [`SCHEMA`] an item needs, numbered differently.
const OTHER_ORDER: &[TypeSpec] = &[
    ("InventorySaveData", INVENTORY),
    ("ChargeSaveData", CHARGE),
    ("SocketSaveData", SOCKET),
    ("ItemSaveData", ITEM),
    ("InventoryElementSaveData", CONTAINER),
];

fn small_save(items: Vec<Obj>) -> Vec<Obj> {
    vec![obj("InventorySaveData", vec![("_inventorylist", Val::List(vec![container(7, items)]))])]
}

/// The element arrives with every nested class index renumbered to the
/// target's schema, and the source is only read.
#[test]
fn transplant_renumbers_the_classes_of_the_whole_element() {
    let src = load(SCHEMA, &blocks());
    let dst = load(OTHER_ORDER, &small_save(vec![item(9, 5009)]));
    let bag = to_container(0);
    assert_eq!(transplant((&dst, 0, &bag, item_list()), 1, (&src, INV_BLOCK, &bag, item_list()), 2), error::OK);
    assert_body(&dst, &body(OTHER_ORDER, &small_save(vec![item(9, 5009), full_item()])));
    assert_saved(&src, &blocks());
    assert_eq!((version(&dst), version(&src)), (1, 0));
}

/// The element's bytes are laid out by the source's field definitions, so a
/// class the target declares differently is refused, at any depth, even where
/// the bytes would still decode.
#[test]
fn transplant_refuses_a_class_the_two_saves_define_differently() {
    let bag = to_container(0);
    let src = load(SCHEMA, &blocks());
    let redefined = |class: &str, fields: &'static [FieldSpec]| -> Vec<TypeSpec> {
        OTHER_ORDER.iter().map(|&(n, f)| (n, if n == class { fields } else { f })).collect()
    };
    let try_into = |schema: &[TypeSpec], el: u32| {
        let m = small_save(vec![]);
        let dst = load(schema, &m);
        let list = field_index(schema, "InventoryElementSaveData", "_itemList") as u32;
        let rc = transplant((&dst, 0, &bag, list), 0, (&src, INV_BLOCK, &bag, item_list()), el);
        if rc == error::OK {
            assert_eq!(version(&dst), 1);
        } else {
            assert_eq!(version(&dst), 0);
            assert_body(&dst, &body(schema, &m));
        }
        rc
    };

    // `ItemSaveData` with one field narrower, retyped, renamed, moved, added.
    fn item_with(edit: impl Fn(&mut Vec<FieldSpec>)) -> &'static [FieldSpec] {
        let mut f = ITEM.to_vec();
        edit(&mut f);
        f.leak()
    }
    let edits = [
        ("narrower", item_with(|f| f[3] = ("_stackCount", "uint32_t", 0, 4))),
        ("retyped", item_with(|f| f[1] = ("_itemKey", "float", 0, 4))),
        ("renamed", item_with(|f| f[1].0 = "_otherKey")),
        ("moved", item_with(|f| f.swap(5, 6))),
        ("added", item_with(|f| f.push(("_new", "uint8_t", 0, 1)))),
        ("removed", item_with(|f| f.truncate(8))),
    ];
    for (what, fields) in edits {
        assert_eq!(try_into(&redefined("ItemSaveData", fields), 0), error::MUTATION_INVALID, "{what}");
    }

    // The class of a nested list's elements and of an inline child count only
    // for an element that carries them.
    const NARROW_SOCKET: &[FieldSpec] = &[("_index", "uint8_t", 0, 1), ("_gems", "uint16_t", 3, 2)];
    const NARROW_CHARGE: &[FieldSpec] = &[("_owner", "CharacterKey", 0, 4), ("_charges", "uint16_t", 0, 2)];
    for schema in [redefined("SocketSaveData", NARROW_SOCKET), redefined("ChargeSaveData", NARROW_CHARGE)] {
        assert_eq!(try_into(&schema, 2), error::MUTATION_INVALID);
        assert_eq!(try_into(&schema, 0), error::OK);
    }
    // A class around the list is not part of the element.
    const WIDER_CONTAINER: &[FieldSpec] =
        &[("_new", "uint8_t", 0, 1), ("_inventoryKey", "InventoryKey", 0, 2), ("_itemList", "ItemSaveData", 6, 0)];
    assert_eq!(try_into(&redefined("InventoryElementSaveData", WIDER_CONTAINER), 2), error::OK);
}

#[test]
fn transplant_works_within_one_save() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let (from, to) = (to_container(0), to_container(2));
    assert_eq!(transplant((&h, INV_BLOCK, &to, item_list()), 0, (&h, INV_BLOCK, &from, item_list()), 2), error::OK);
    items(&mut m, 2).insert(0, full_item());
    assert_saved(&h, &m);
}

#[test]
fn transplant_refusals_leave_the_target_alone() {
    let src = load(SCHEMA, &blocks());
    let bag = to_container(0);
    let from = (&src, INV_BLOCK, &bag[..], item_list());

    // Without the class of the nested child, then of the nested list's
    // elements, then of the element itself.
    for class in ["ChargeSaveData", "SocketSaveData", "ItemSaveData"] {
        let schema: Vec<TypeSpec> =
            OTHER_ORDER.iter().map(|&(n, f)| (if n == class { "SomethingElse" } else { n }, f)).collect();
        let m = [obj("InventorySaveData", vec![("_inventorylist", Val::List(vec![container(7, vec![])]))])];
        let dst = load(&schema, &m);
        assert_eq!(transplant((&dst, 0, &bag, item_list()), 0, from, 2), error::TRANSPLANT_TYPE_MISSING, "{class}");
        assert_body(&dst, &body(&schema, &m));
    }

    // The same class names over a wider scalar: the element cannot be read back.
    const WIDER: &[FieldSpec] = &[
        ("_itemNo", "ItemNo", 0, 8),
        ("_itemKey", "ItemKey", 0, 4),
        ("_slotNo", "uint16_t", 0, 2),
        ("_stackCount", "uint64_t", 0, 16),
    ];
    let schema: Vec<TypeSpec> = OTHER_ORDER.iter().map(|&(n, f)| (n, if n == "ItemSaveData" { WIDER } else { f })).collect();
    let m = small_save(vec![obj("ItemSaveData", vec![("_itemKey", u32v(1))])]);
    let dst = load(&schema, &m);
    assert_eq!(transplant((&dst, 0, &bag, item_list()), 0, from, 0), error::MUTATION_INVALID);
    assert_eq!(version(&dst), 0);
    // A deferred batch refuses it at the call, and the batch stays usable.
    assert_eq!(begin(&dst), error::OK);
    assert_eq!(transplant((&dst, 0, &bag, item_list()), 0, from, 0), error::MUTATION_INVALID);
    assert_eq!(end(&dst), error::OK);
    assert_body(&dst, &body(&schema, &m));

    // Another class into a list, and fields that are no lists.
    let dst = load(SCHEMA, &blocks());
    let gems = to_item(0, 2);
    let into = (&dst, INV_BLOCK, &bag[..], item_list());
    assert_eq!(transplant(into, 0, (&src, INV_BLOCK, &gems, item_field("_socketList")), 0), error::ELEMENT_CLASS_MISMATCH);
    assert_eq!(transplant((&dst, INV_BLOCK, &bag, 0), 0, from, 0), error::NOT_OBJECT_LIST);
    assert_eq!(transplant(into, 0, (&src, INV_BLOCK, &bag, 0), 0), error::NOT_OBJECT_LIST);
    assert_eq!(transplant(into, 0, (&src, INV_BLOCK, &bag, 9), 0), error::OUT_OF_RANGE);
    assert_saved(&dst, &blocks());
}

// ── Dynamic arrays and inline bytes ────────────────────────────────────────

fn get_u32s(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32) -> Result<Vec<u32>, i32> {
    let get = |buf: *mut u32, len, need: *mut usize| unsafe {
        crimson_save_dynamic_array_get_u32_elements(h.0, block, path.as_ptr(), path.len(), f, buf, len, need)
    };
    let mut need = 0;
    match get(null_mut(), 0, &mut need) {
        error::BUFFER_TOO_SMALL => {}
        code => return Err(code),
    }
    let mut out = vec![0xAAAA_AAAA; need + 1];
    if need > 0 {
        assert_eq!(get(out.as_mut_ptr(), need - 1, null_mut()), error::BUFFER_TOO_SMALL);
    }
    assert_eq!(get(out.as_mut_ptr(), need, null_mut()), error::OK);
    assert_eq!(out.pop(), Some(0xAAAA_AAAA), "nothing past the count");
    Ok(out)
}

#[test]
fn u32_arrays_are_read_and_replaced() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let tags = char_field("_tags");
    assert_eq!(get_u32s(&h, CHAR_BLOCK, &[], tags), Ok(vec![7, 8, 9]));
    for new in [&[1, 2, 3, u32::MAX, 5][..], &[], &[6]] {
        assert_eq!(set_u32s(&h, CHAR_BLOCK, &[], tags, new), error::OK);
        set(&mut m[0], "_tags", u32s(new));
        assert_eq!(get_u32s(&h, CHAR_BLOCK, &[], tags).unwrap(), new);
        assert_saved(&h, &m);
    }
    let mount_tags = field("MountSaveData", "_tags");
    assert_eq!(set_u32s(&h, CHAR_BLOCK, &to_mount(), mount_tags, &[1, 2]), error::OK);
    set(child(&mut m[0], "_mount"), "_tags", u32s(&[1, 2]));
    assert_eq!(get_u32s(&h, CHAR_BLOCK, &to_mount(), mount_tags), Ok(vec![1, 2]));
    assert_saved(&h, &m);
}

fn get_inline(h: &Loaded, block: u32, path: &[CrimsonPathStep], f: u32) -> Result<Vec<u8>, i32> {
    let mut need = usize::MAX;
    let get = |buf: *mut u8, len, need: *mut usize| unsafe {
        crimson_save_get_inline_bytes_field(h.0, block, path.as_ptr(), path.len(), f, buf, len, need)
    };
    match get(null_mut(), 0, &mut need) {
        error::BUFFER_TOO_SMALL => {}
        error::OK => {
            assert_eq!(need, 0);
            return Ok(vec![]);
        }
        code => return Err(code),
    }
    let mut out = vec![0xAA; need + 1];
    assert_eq!(get(out.as_mut_ptr(), need - 1, &mut need), error::BUFFER_TOO_SMALL);
    assert_eq!(get(out.as_mut_ptr(), need, &mut need), error::OK);
    assert_eq!(out.pop(), Some(0xAA), "no terminator is written");
    Ok(out)
}

#[test]
fn inline_bytes_are_read_and_replaced() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let name = char_field("_name");
    assert_eq!(get_inline(&h, CHAR_BLOCK, &[], name).unwrap(), b"Bryn!");
    for new in [&b"A much longer name"[..], b"", b"\0\xff"] {
        assert_eq!(set_inline(&h, CHAR_BLOCK, &[], name, new), error::OK);
        set(&mut m[0], "_name", Val::Inline(new.len() as u32, new.to_vec()));
        assert_eq!(get_inline(&h, CHAR_BLOCK, &[], name).unwrap(), new);
        assert_saved(&h, &m);
    }
    // The count is in elements, and a partial element is refused.
    assert_eq!(set_inline(&h, CHAR_BLOCK, &[], char_field("_wide"), &[1, 2, 3, 4, 5, 6]), error::OK);
    set(&mut m[0], "_wide", Val::Inline(3, vec![1, 2, 3, 4, 5, 6]));
    assert_eq!(set_inline(&h, CHAR_BLOCK, &[], char_field("_wide"), &[1, 2, 3]), error::LENGTH_MISMATCH);
    // Absent reads as empty; writing makes it present.
    assert_eq!(get_inline(&h, CHAR_BLOCK, &[], char_field("_absentName")).unwrap(), b"");
    assert_eq!(set_inline(&h, CHAR_BLOCK, &[], char_field("_absentName"), b"new"), error::OK);
    set(&mut m[0], "_absentName", Val::Inline(3, b"new".to_vec()));
    assert_eq!(set_inline(&h, CHAR_BLOCK, &to_mount(), field("MountSaveData", "_name"), b"Cinder"), error::OK);
    set(child(&mut m[0], "_mount"), "_name", Val::Inline(6, b"Cinder".to_vec()));
    assert_saved(&h, &m);
}

// ── Deferred batches ───────────────────────────────────────────────────────

/// Every kind of edit inside one batch commits to the same bytes as the
/// edited model; reads see the edits before the commit.
#[test]
fn deferred_batch_commits_every_kind_of_edit() {
    let mut m = blocks();
    let h = load(SCHEMA, &m);
    let open = || {
        let mut v = -1;
        assert_eq!(unsafe { crimson_save_is_deferred_redecode_open(h.0, &mut v) }, error::OK);
        v
    };
    assert_eq!(open(), 0);
    assert_eq!(begin(&h), error::OK);
    assert_eq!(open(), 1);
    assert_eq!(begin(&h), error::BATCH_IN_PROGRESS);

    let bag = to_container(0);
    let c = CHAR_BLOCK;
    let key = 31u32.to_le_bytes();
    assert_eq!(unsafe { crimson_save_set_scalar_field(h.0, c, char_field("_characterKey"), key.as_ptr(), 4) }, error::OK);
    set(&mut m[0], "_characterKey", u32v(31));
    assert_eq!(clone_el(&h, INV_BLOCK, &bag, item_list(), 0, 3), error::OK);
    let copy = items(&mut m, 0)[0].clone();
    items(&mut m, 0).push(copy);
    assert_eq!(set_scalar(&h, INV_BLOCK, &to_item(0, 3), item_field("_itemNo"), &44u64.to_le_bytes()), error::OK);
    set(&mut items(&mut m, 0)[3], "_itemNo", u64v(44));
    // A scalar made present in the batch can be set in the same batch.
    assert_eq!(set_present(&h, c, &[], char_field("_absentKey"), Some(&[0; 4])), error::OK);
    assert_eq!(set_scalar(&h, c, &[], char_field("_absentKey"), &[]), error::LENGTH_MISMATCH);
    let path = to_item(0, 1);
    let (a, b) = (55u32.to_le_bytes(), 66u32.to_le_bytes());
    let ops = [scalar_op(c, &[], char_field("_absentKey"), &a), scalar_op(INV_BLOCK, &path, item_field("_itemKey"), &b)];
    assert_eq!(batch!(crimson_save_set_scalar_fields_batch, h, ops), (error::OK, usize::MAX));
    set(&mut m[0], "_absentKey", u32v(55));
    set(&mut items(&mut m, 0)[1], "_itemKey", u32v(66));
    assert_eq!(set_u32s(&h, c, &[], char_field("_tags"), &[1]), error::OK);
    set(&mut m[0], "_tags", u32s(&[1]));
    assert_eq!(set_inline(&h, c, &[], char_field("_name"), b"Z"), error::OK);
    set(&mut m[0], "_name", Val::Inline(1, b"Z".to_vec()));

    assert_eq!(json_value(&json(&h, c), "_characterKey"), "31 <u32>");
    let (records, seen) = inventory(&h);
    assert_eq!(records.iter().map(|r| (r.item_no, r.item_key)).collect::<Vec<_>>(), [(1, 5001), (2, 66), (3, 5003), (44, 5001), (4, 5004)]);
    let out = tempfile::tempdir().unwrap();
    let target = out.path().join("early.save");
    assert_eq!(unsafe { crimson_save_write_to_file(h.0, c_path(&target).as_ptr()) }, error::BATCH_IN_PROGRESS);
    assert!(!target.exists());

    assert_eq!(end(&h), error::OK);
    assert_eq!(open(), 0);
    assert!(version(&h) > seen, "a mid-batch snapshot is stale after the commit");
    assert_saved(&h, &m);
}

/// Before the commit a scalar made present already reads as the kind a decode
/// gives it: a suffix behind the last present list, array or child of the
/// block, a prefix in front of it.
#[test]
fn toggled_scalar_is_classified_by_what_follows_it() {
    let h = load(SCHEMA, &blocks());
    assert_eq!(begin(&h), error::OK);
    for (name, kind) in [("_isAlive", "fixed_prefix"), ("_uuid", "fixed_prefix"), ("_absentKey", "fixed_suffix")] {
        let bytes = vec![1; SCHEMA[0].1[char_field(name) as usize].3 as usize];
        assert_eq!(set_present(&h, TAIL_BLOCK, &[], char_field(name), Some(&bytes)), error::OK);
        let j = json(&h, TAIL_BLOCK);
        let field = &j[j.find(&format!("\"name\":\"{name}\"")).unwrap()..];
        let found = &field[field.find("\"kind\":\"").unwrap() + 8..];
        assert!(found.starts_with(kind), "{name}: {}", &found[..20]);
    }
    assert_eq!(abort(&h), error::OK);
}

/// Inside a batch the ops before a failing one stay, until abort undoes the
/// whole batch.
#[test]
fn deferred_abort_restores_the_save() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    assert_eq!((end(&h), abort(&h)), (error::BATCH_NOT_OPEN, error::BATCH_NOT_OPEN));
    assert_eq!((begin(&h), abort(&h)), (error::OK, error::OK));
    assert_eq!(version(&h), 0, "an abort that undoes nothing is not an edit");

    assert_eq!(begin(&h), error::OK);
    let one = 1u32.to_le_bytes();
    let ops = [
        scalar_op(TAIL_BLOCK, &[], char_field("_last"), &one),
        scalar_op(TAIL_BLOCK, &[], char_field("_absentList"), &one),
    ];
    assert_eq!(batch!(crimson_save_set_scalar_fields_batch, h, ops), (error::NOT_SCALAR, 1));
    assert_eq!(unsafe { crimson_save_set_scalar_fields_batch(h.0, ops.as_ptr(), 2, null_mut()) }, error::NOT_SCALAR);
    assert_eq!(json_value(&json(&h, TAIL_BLOCK), "_last"), "1 <u32>");
    assert_eq!(remove(&h, INV_BLOCK, &[], 0, 0), error::OK);
    let seen = version(&h);
    assert_eq!(abort(&h), error::OK);
    assert!(version(&h) > seen, "a mid-batch snapshot is stale after the abort");
    assert_saved(&h, &m);
}

#[test]
fn deferred_functions_refuse_null() {
    let mut v = 0;
    let h = load(SCHEMA, &blocks());
    unsafe {
        assert_eq!(crimson_save_begin_deferred_redecode(null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_end_deferred_redecode(null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_abort_deferred_redecode(null_mut()), error::NULL_ARG);
        assert_eq!(crimson_save_is_deferred_redecode_open(null(), &mut v), error::NULL_ARG);
        assert_eq!(crimson_save_is_deferred_redecode_open(h.0, null_mut()), error::NULL_ARG);
    }
}

// ── Addressing errors, shared by every path-taking function ────────────────

type PathCall = fn(*mut CrimsonSaveHandle, u32, *const CrimsonPathStep, usize, u32) -> i32;

/// Every function that takes `(block, path, field)`, with arguments that are
/// valid apart from the address.
const PATH_CALLS: &[(&str, PathCall)] = &[
    ("set_scalar_path", |h, b, p, n, f| unsafe { crimson_save_set_scalar_field_path(h, b, p, n, f, [0u8; 4].as_ptr(), 4) }),
    ("float3_path", |h, b, p, n, f| unsafe { crimson_save_set_float3_field_path(h, b, p, n, f, 0.0, 0.0, 0.0) }),
    ("float4_path", |h, b, p, n, f| unsafe { crimson_save_set_float4_field_path(h, b, p, n, f, 0.0, 0.0, 0.0, 0.0) }),
    ("uint4_path", |h, b, p, n, f| unsafe { crimson_save_set_uint4_field_path(h, b, p, n, f, 0, 0, 0, 0) }),
    ("scalar_present", |h, b, p, n, f| unsafe { crimson_save_set_scalar_field_present(h, b, p, n, f, 1, [0u8; 4].as_ptr(), 4) }),
    ("scalar_absent", |h, b, p, n, f| unsafe { crimson_save_set_scalar_field_present(h, b, p, n, f, 0, null(), 0) }),
    ("list_present", |h, b, p, n, f| unsafe { crimson_save_set_object_list_present(h, b, p, n, f, 1) }),
    ("list_absent", |h, b, p, n, f| unsafe { crimson_save_set_object_list_present(h, b, p, n, f, 0) }),
    ("list_remove", |h, b, p, n, f| unsafe { crimson_save_list_remove_element(h, b, p, n, f, 0) }),
    ("list_clone", |h, b, p, n, f| unsafe { crimson_save_list_clone_element(h, b, p, n, f, 0, 0) }),
    ("list_insert", |h, b, p, n, f| {
        // An empty ChargeSaveData: no arrays, so 26 fixed bytes.
        let mut el = [0u8; 26];
        (el[0], el[3], el[22]) = (1, 6, 4);
        unsafe { crimson_save_list_insert_element(h, b, p, n, f, 0, el.as_ptr(), el.len()) }
    }),
    ("transplant_target", |h, b, p, n, f| {
        let bag = to_container(0);
        let src = load(SCHEMA, &blocks());
        unsafe { crimson_save_transplant_list_element(h, b, p, n, f, 0, src.0, INV_BLOCK, bag.as_ptr(), 1, item_list(), 0) }
    }),
    ("transplant_source", |h, b, p, n, f| {
        let bag = to_container(0);
        let dst = load(SCHEMA, &blocks());
        unsafe { crimson_save_transplant_list_element(dst.0, INV_BLOCK, bag.as_ptr(), 1, item_list(), 0, h, b, p, n, f, 0) }
    }),
    ("array_set", |h, b, p, n, f| unsafe { crimson_save_dynamic_array_set_u32_elements(h, b, p, n, f, null(), 0) }),
    ("array_get", |h, b, p, n, f| unsafe { crimson_save_dynamic_array_get_u32_elements(h, b, p, n, f, null_mut(), 0, null_mut()) }),
    ("inline_set", |h, b, p, n, f| unsafe { crimson_save_set_inline_bytes_field(h, b, p, n, f, null(), 0) }),
    ("inline_get", |h, b, p, n, f| unsafe { crimson_save_get_inline_bytes_field(h, b, p, n, f, null_mut(), 0, &mut 0) }),
];

/// A bad address gives the same code from every function, in and out of a
/// deferred batch, and changes nothing.
#[test]
fn every_path_function_reports_a_bad_address_the_same_way() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    let at = |field_idx, element_idx| CrimsonPathStep { field_idx, element_idx };
    let through_scalar = [to_container(0)[0], at(0, 0)];
    let through_absent = [at(char_field("_absentMount"), 0)];
    let cases: [(&str, u32, &[CrimsonPathStep], u32, i32); 7] = [
        ("block", 3, &[], 0, error::OUT_OF_RANGE),
        ("path field", INV_BLOCK, &[at(1, 0)], 0, error::OUT_OF_RANGE),
        ("path element", INV_BLOCK, &[at(0, 3)], 0, error::OUT_OF_RANGE),
        ("leaf field", INV_BLOCK, &to_container(0), 3, error::OUT_OF_RANGE),
        ("leaf field behind a locator", CHAR_BLOCK, &to_mount(), 4, error::OUT_OF_RANGE),
        ("through a scalar", INV_BLOCK, &through_scalar, 0, error::NOT_NAVIGABLE),
        ("through an absent locator", CHAR_BLOCK, &through_absent, 0, error::NOT_NAVIGABLE),
    ];
    for deferred in [false, true] {
        if deferred {
            assert_eq!(begin(&h), error::OK);
        }
        for (name, call) in PATH_CALLS {
            for (what, block, path, leaf, code) in &cases {
                let rc = call(h.0, *block, path.as_ptr(), path.len(), *leaf);
                assert_eq!(rc, *code, "{name}, bad {what}, deferred={deferred}");
            }
            assert_eq!(call(h.0, 0, null(), 1, 0), error::NULL_ARG, "{name}: null path");
            assert_eq!(call(null_mut(), 0, null(), 0, 0), error::NULL_ARG, "{name}: null handle");
        }
        if deferred {
            assert_eq!(end(&h), error::OK);
        } else {
            assert_eq!(version(&h), 0);
        }
    }
    assert_saved(&h, &m);
}

/// What each function answers for a present field of each kind it does not
/// handle.
#[test]
fn every_path_function_refuses_a_field_of_the_wrong_kind() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    const LEAVES: [&str; 6] = ["_u64", "_name", "_ids", "_absentTags", "_mount", "_absentList"];
    use error::{BUFFER_TOO_SMALL as SMALL, LENGTH_MISMATCH as LEN, NOT_INLINE_BYTES as INL, NOT_OBJECT_LIST as LIST};
    use error::{NOT_SCALAR as SCA, NOT_SCALAR_FIELD_KIND as KIND, OK};
    // One column per leaf: 8-byte scalar, inline bytes, u64 array, absent
    // u32 array, locator, absent list. `None`: the call is valid there.
    let table: [(&str, [Option<i32>; 6]); 17] = [
        ("set_scalar_path", [Some(LEN), Some(SCA), Some(SCA), Some(SCA), Some(SCA), Some(SCA)]),
        ("float3_path", [Some(LEN), Some(SCA), Some(SCA), Some(SCA), Some(SCA), Some(SCA)]),
        ("float4_path", [Some(LEN), Some(SCA), Some(SCA), Some(SCA), Some(SCA), Some(SCA)]),
        ("uint4_path", [Some(LEN), Some(SCA), Some(SCA), Some(SCA), Some(SCA), Some(SCA)]),
        ("scalar_present", [Some(LEN), Some(KIND), Some(KIND), Some(KIND), Some(KIND), Some(KIND)]),
        ("scalar_absent", [None, Some(KIND), Some(KIND), Some(KIND), Some(KIND), Some(KIND)]),
        ("list_present", [Some(LIST), Some(LIST), Some(LIST), Some(LIST), Some(LIST), None]),
        ("list_absent", [Some(LIST), Some(LIST), Some(LIST), Some(LIST), Some(LIST), None]),
        ("list_remove", [Some(SCA); 6]),
        ("list_clone", [Some(SCA); 6]),
        ("list_insert", [Some(SCA); 6]),
        ("transplant_target", [Some(LIST); 6]),
        ("transplant_source", [Some(LIST); 6]),
        ("array_set", [Some(SCA), Some(SCA), Some(LEN), Some(SCA), Some(SCA), Some(SCA)]),
        ("array_get", [Some(SCA), Some(SCA), Some(LEN), Some(SCA), Some(SCA), Some(SCA)]),
        ("inline_set", [Some(INL), None, Some(INL), Some(INL), Some(INL), Some(INL)]),
        ("inline_get", [Some(INL), Some(SMALL), Some(INL), Some(INL), Some(INL), Some(INL)]),
    ];
    assert_eq!(table.map(|(n, _)| n).to_vec(), PATH_CALLS.iter().map(|(n, _)| *n).collect::<Vec<_>>());
    for ((name, codes), (_, call)) in table.iter().zip(PATH_CALLS) {
        for (leaf, code) in LEAVES.iter().zip(codes) {
            if let Some(code) = code {
                assert_eq!(call(h.0, CHAR_BLOCK, null(), 0, char_field(leaf)), *code, "{name} on {leaf}");
            }
        }
    }
    let zero = [0u8; 4];
    unsafe {
        assert_eq!(crimson_save_set_scalar_field(h.0, 0, char_field("_name"), zero.as_ptr(), 4), SCA);
        assert_eq!(crimson_save_set_scalar_field(h.0, 0, char_field("_u64"), zero.as_ptr(), 4), LEN);
    }
    assert_eq!(version(&h), 0);
    assert_saved(&h, &m);

    // The single-field setter answers the same inside a batch.
    assert_eq!(begin(&h), OK);
    assert_eq!(unsafe { crimson_save_set_scalar_field(h.0, 0, char_field("_name"), zero.as_ptr(), 4) }, SCA);
    assert_eq!(abort(&h), OK);
}

#[test]
fn setters_refuse_a_null_payload_with_a_length() {
    let h = load(SCHEMA, &blocks());
    let mut need = 0;
    unsafe {
        assert_eq!(crimson_save_set_scalar_field(null_mut(), 0, 0, null(), 0), error::NULL_ARG);
        assert_eq!(crimson_save_set_scalar_field(h.0, 0, 0, null(), 4), error::NULL_ARG);
        assert_eq!(crimson_save_set_scalar_field_path(h.0, 0, null(), 0, 0, null(), 4), error::NULL_ARG);
        assert_eq!(crimson_save_set_scalar_field_present(h.0, 0, null(), 0, 0, 1, null(), 4), error::NULL_ARG);
        assert_eq!(crimson_save_dynamic_array_set_u32_elements(h.0, 0, null(), 0, 0, null(), 1), error::NULL_ARG);
        assert_eq!(crimson_save_set_inline_bytes_field(h.0, 0, null(), 0, 0, null(), 1), error::NULL_ARG);
        assert_eq!(crimson_save_get_inline_bytes_field(h.0, 0, null(), 0, 0, null_mut(), 1, &mut need), error::NULL_ARG);
        assert_eq!(crimson_save_get_inline_bytes_field(h.0, 0, null(), 0, 0, null_mut(), 0, null_mut()), error::NULL_ARG);
        assert_eq!(
            crimson_save_transplant_list_element(h.0, 0, null(), 0, 0, 0, null(), 0, null(), 0, 0, 0),
            error::NULL_ARG
        );
    }
    assert_eq!(version(&h), 0);
}

// ── Damaged saves ──────────────────────────────────────────────────────────

/// A list header no layout explains: the block loads, says which bytes it
/// could not place, takes same-size edits, and refuses to be re-encoded.
#[test]
fn undecoded_bytes_are_reported_and_never_dropped() {
    let mut m = blocks();
    set(&mut m[1], "_inventorylist", Val::Verbatim(vec![7; 30]));
    let raw = body(SCHEMA, &m);
    let h = load_body(&raw);
    let mut info = CrimsonBlockInfo::default();
    assert_eq!(unsafe { crimson_save_get_block_info(h.0, INV_BLOCK, &mut info) }, error::OK);
    assert_eq!((info.fields_present, info.fields_decoded), (1, 0));
    let j = json(&h, INV_BLOCK);
    assert_eq!(json_value(&j, "_inventorylist"), "<unknown>");
    // The block header is a 1-byte mask with its length, and a u32.
    let at = info.data_offset + 7;
    assert!(j.ends_with(&format!("\"undecoded_ranges\":[[{at},{}]]}}", at + 30)), "{j}");
    assert!(inventory(&h).0.is_empty());

    let last = char_field("_last");
    assert_eq!(set_present(&h, TAIL_BLOCK, &[], last, None), error::MUTATION_INVALID);
    assert_eq!(version(&h), 0);
    // The commit of a batch refuses it as well and leaves the batch closed.
    assert_eq!(begin(&h), error::OK);
    assert_eq!(set_present(&h, TAIL_BLOCK, &[], last, None), error::OK);
    let seen = version(&h);
    assert_eq!(end(&h), error::MUTATION_INVALID);
    assert!(version(&h) > seen);
    assert_eq!(end(&h), error::BATCH_NOT_OPEN);
    assert_eq!(json_value(&json(&h, TAIL_BLOCK), "_last"), "48879 <u32>");
    assert_body(&h, &raw);

    assert_eq!(set_scalar(&h, TAIL_BLOCK, &[], last, &3u32.to_le_bytes()), error::OK);
    set(&mut m[2], "_last", u32v(3));
    assert_saved(&h, &m);
}

/// A locator to a class the schema lacks shows where it points and has no
/// child to descend into.
#[test]
fn locator_without_a_child_shows_its_target() {
    const S: &[TypeSpec] = &[("Root", &[("_child", "Kid", 4, 0)]), ("Kid", &[])];
    let mut raw = body(S, &[obj("Root", vec![("_child", Val::Child(obj("Kid", vec![])))])]);
    // Block header 7, then the wrapper: u16 mask length, one mask byte, class.
    let wrapper = schema_bytes(S).len() + 12 + 20 + 7;
    raw[wrapper + 3..wrapper + 5].copy_from_slice(&99u16.to_le_bytes());
    let h = load_body(&raw);
    assert_eq!(json_value(&json(&h, 0), "_child"), format!("-> <type_99> (offset {})", wrapper + 18));
    assert_eq!(set_scalar(&h, 0, &[CrimsonPathStep::default()], 0, &[0]), error::NOT_NAVIGABLE);
    assert_body(&h, &raw);
}

/// Several undecodable ranges are listed in order.
#[test]
fn undecoded_ranges_are_comma_separated() {
    let h = load(SCHEMA, &blocks());
    unsafe { (&mut (*h.0).blocks)[1].undecoded_ranges = vec![(1, 2), (5, 9)] };
    assert!(json(&h, INV_BLOCK).ends_with("\"undecoded_ranges\":[[1,2],[5,9]]}"));
}

/// A TOC entry of a class the schema lacks is counted, not decoded, and the
/// save refuses edits that would lose it.
#[test]
fn unknown_class_is_skipped_but_kept() {
    let mut raw = body(SCHEMA, &blocks());
    let entry = schema_bytes(SCHEMA).len() + 12 + 2 * 20;
    raw[entry..entry + 4].copy_from_slice(&99u32.to_le_bytes());
    let h = load_body(&raw);
    let mut toc = 0;
    assert_eq!(unsafe { crimson_save_get_toc_entry_count(h.0, &mut toc) }, error::OK);
    assert_eq!((toc, count(&h)), (3, 2));
    assert_eq!(remove(&h, INV_BLOCK, &[], 0, 0), error::MUTATION_INVALID);
    assert_body(&h, &raw);
}

/// A list whose header counts more elements than decode refuses every edit
/// that would rewrite the count.
#[test]
fn partially_decoded_list_is_not_edited() {
    const S: &[TypeSpec] = &[("Root", &[("_list", "Kid", 6, 0)]), ("Kid", &[("_k", "uint32_t", 0, 4)])];
    let root = obj("Root", vec![("_list", Val::List(vec![obj("Kid", vec![("_k", u32v(5))])]))]);
    let good = body(S, std::slice::from_ref(&root));
    let mut raw = good.clone();
    // The list follows the 7-byte block header; its count follows a tag byte.
    let count_at = schema_bytes(S).len() + 12 + 20 + 7 + 1;
    assert_eq!(raw[count_at], 1);
    raw[count_at] = 2;
    let h = load_body(&raw);
    let whole = load_body(&good);
    let shell = empty_element(&h, 1);
    let code = error::LIST_PARTIALLY_DECODED;
    assert_eq!(remove(&h, 0, &[], 0, 0), code);
    assert_eq!(clone_el(&h, 0, &[], 0, 0, 0), code);
    assert_eq!(insert(&h, 0, &[], 0, 0, &shell), code);
    assert_eq!(transplant((&h, 0, &[], 0), 0, (&whole, 0, &[], 0), 0), code);
    assert_eq!(batch!(crimson_save_list_remove_elements_batch, h, [remove_op(0, &[], 0, 0)]), (code, 0));
    assert_body(&h, &raw);
}

/// A presence mask too short for the schema has no bit to set for the fields
/// past its end.
#[test]
fn fields_past_a_short_mask_cannot_be_toggled() {
    // The same byte count for the schema with eight and with eleven fields: a
    // field costs 16 bytes plus its two names, made up for by the class name.
    const A: FieldSpec = ("_a", "u8", 0, 1);
    const PADDED: &str = "Root_____________________________________________________________";
    const SHORT: &[TypeSpec] = &[(PADDED, &[A; 8]), ("Kid", &[])];
    const LONG: &[TypeSpec] = &[
        ("Root", &[A, A, A, A, A, A, A, A, ("_s", "u8", 0, 1), ("_i", "u8", 1, 1), ("_l", "Kid", 6, 0)]),
        ("Kid", &[]),
    ];
    let mut raw = body(SHORT, &[obj(PADDED, vec![])]);
    let schema = schema_bytes(LONG);
    assert_eq!(schema.len(), schema_bytes(SHORT).len());
    raw[..schema.len()].copy_from_slice(&schema);
    let h = load_body(&raw);
    assert_eq!(set_present(&h, 0, &[], 8, Some(&[1])), error::OUT_OF_RANGE);
    assert_eq!(set_inline(&h, 0, &[], 9, b"x"), error::OUT_OF_RANGE);
    assert_eq!(list_present(&h, 0, &[], 10, 0), error::OUT_OF_RANGE);
    assert_body(&h, &raw);
}

/// A panic half-way through an edit reaches the caller only after the tree is
/// back as it was.
#[test]
fn panicking_edit_restores_the_tree() {
    let m = blocks();
    let h = load(SCHEMA, &m);
    let handle = unsafe { &mut *h.0 };
    let caught = catch_unwind(AssertUnwindSafe(|| {
        apply_length_changing_mutation(handle, |b| {
            b.clear();
            std::panic::panic_any("expected by the test")
        })
    }));
    assert!(caught.is_err());
    assert_eq!(version(&h), 0);
    assert_saved(&h, &m);
}

// ── Count slots ────────────────────────────────────────────────────────────

/// The object-list headers whose count sits at a fixed place, behind any
/// leading pad the decoder kept.
#[test]
fn list_count_is_patched_where_each_header_holds_it() {
    // (variant, fixed size, count offset, 0x010203 as written there)
    for (variant, size, at, bytes) in [
        ("zero1_count_u24", 18, 1, &[3u8, 2, 1][..]),
        ("zero4_count_u32", 18, 4, &[3, 2, 1, 0]),
        ("ones_then_count", 21, 4, &[3, 2, 1, 0]),
        ("one_count_u16be", 19, 1, &[2, 3]),
    ] {
        let count = if bytes.len() == 2 { 0x0203 } else { 0x010203 };
        for pad in 0..=3 {
            let mut hdr = vec![0xEE; pad + size];
            let mut want = hdr.clone();
            want[pad + at..pad + at + bytes.len()].copy_from_slice(bytes);
            assert_eq!(update_object_list_count_in_header(&mut hdr, variant, count), Ok(()));
            assert_eq!(hdr, want, "{variant}, pad {pad}");
        }
        assert_eq!(update_object_list_count_in_header(&mut vec![0; size - 1], variant, 1), Err(error::OUT_OF_RANGE));
    }
    // The count of a marker run sits 17 bytes before its end.
    assert_eq!(
        update_object_list_count_in_header(&mut [0; 16], "marker_run_plus_zeros", 1),
        Err(error::OUT_OF_RANGE)
    );
    let mut hdr = [0u8; 21];
    for (variant, count, code) in [
        ("zero1_count_u24", 0x100_0000, error::OUT_OF_RANGE),
        ("one_count_u16be", 0x1_0000, error::OUT_OF_RANGE),
        ("some_new_shape", 1, error::LIST_VARIANT_UNSUPPORTED),
    ] {
        assert_eq!(update_object_list_count_in_header(&mut hdr, variant, count), Err(code), "{variant}");
    }
    assert_eq!(hdr, [0; 21], "a refused count is not written");
}

#[test]
fn array_count_is_patched_where_each_header_holds_it() {
    for (variant, before, after) in [
        ("prefix_00xx0100", vec![0, 0, 6, 1, 0, 9, 9, 9, 9], vec![0, 0, 6, 1, 0, 0x34, 0x12, 0, 0]),
        ("marker_prefix", vec![1, 1, 0, 9, 9, 9, 9], vec![1, 1, 0, 0x34, 0x12, 0, 0]),
        ("compact", vec![0, 0, 9, 9, 0, 0], vec![0, 0, 0x34, 0x12, 0, 0]),
        ("generic", vec![0, 9, 9, 9, 9], vec![0, 0x34, 0x12, 0, 0]),
    ] {
        let mut hdr = before.clone();
        assert_eq!(update_dynamic_array_count_in_header(&mut hdr, variant, 0x1234), Ok(()));
        assert_eq!(hdr, after, "{variant}");
        assert_eq!(update_dynamic_array_count_in_header(&mut hdr[..4], variant, 1), Err(error::BODY_PARSE), "{variant} cut short");
        if variant != "marker_prefix" {
            let mut long = [&hdr[..], &[0]].concat();
            assert_eq!(update_dynamic_array_count_in_header(&mut long, variant, 1), Err(error::BODY_PARSE), "{variant} too long");
        }
        let big = update_dynamic_array_count_in_header(&mut hdr, variant, 0x1_0000);
        if variant == "generic" {
            assert_eq!((big, hdr), (Ok(()), vec![0, 0, 0, 1, 0]), "a full u32 count");
        } else {
            assert_eq!((big, hdr), (Err(error::OUT_OF_RANGE), after), "{variant}");
        }
    }
    assert_eq!(update_dynamic_array_count_in_header(&mut [1, 1], "marker_prefix", 1), Err(error::BODY_PARSE), "no 0x00");
    assert_eq!(update_dynamic_array_count_in_header(&mut [0; 9], "some_new_shape", 1), Err(error::BODY_PARSE));
}

// ── Shared table-bridge code ───────────────────────────────────────────────

/// The six functions `impl_name_only_bridge!` generates, on one of its
/// bridges.
#[test]
fn name_only_bridge_loads_and_resolves_a_table() {
    use crate::c_abi::item_group_info::*;
    // Key 7 is listed twice: the first row wins.
    let rows = [row(7, "Group_Seven", [1]), row(300, "Group_Threehundred", []), row(7, "Group_Again", [])];
    let (b, hd) = table_206(&rows, 2, 2);
    let dir = tempfile::tempdir().unwrap();
    let (bp, hp) = (dir.path().join("t.staticinfobody"), dir.path().join("t.staticinfoheader"));
    std::fs::write(&bp, &b).unwrap();
    std::fs::write(&hp, &hd).unwrap();
    let (bc, hc, missing) = (c_path(&bp), c_path(&hp), c_path(&dir.path().join("missing")));
    let bad = c"\xff";

    let (mut from_file, mut from_bytes, mut h) = (null_mut(), null_mut(), null_mut());
    unsafe {
        assert_eq!(crimson_item_group_info_load_from_file(bc.as_ptr(), hc.as_ptr(), &mut from_file), error::OK);
        assert_eq!(crimson_item_group_info_load_from_bytes(b.as_ptr(), b.len(), hd.as_ptr(), hd.len(), &mut from_bytes), error::OK);
    }
    for t in [from_file, from_bytes] {
        let mut n = 0;
        assert_eq!(unsafe { crimson_item_group_info_entry_count(t, &mut n) }, error::OK);
        assert_eq!(n, 2);
        for (i, key, name) in [(0, 7, "Group_Seven"), (1, 300, "Group_Threehundred")] {
            let (mut need, mut got_key) = (0, 0);
            let mut buf = [0xAAu8; 32];
            unsafe {
                assert_eq!(crimson_item_group_info_lookup_string_key(t, key, null_mut(), 0, &mut need), error::BUFFER_TOO_SMALL);
                assert_eq!(need, name.len() + 1);
                assert_eq!(crimson_item_group_info_lookup_string_key(t, key, buf.as_mut_ptr(), need, &mut need), error::OK);
                assert_eq!(CStr::from_bytes_until_nul(&buf).unwrap().to_str().unwrap(), name);
                buf = [0xAA; 32];
                assert_eq!(crimson_item_group_info_get_entry(t, i, &mut got_key, buf.as_mut_ptr(), 32, &mut need), error::OK);
            }
            assert_eq!((got_key, need), (key, name.len() + 1));
            assert_eq!(CStr::from_bytes_until_nul(&buf).unwrap().to_str().unwrap(), name);
        }
        let (mut need, mut key) = (9, 9);
        unsafe {
            assert_eq!(crimson_item_group_info_lookup_string_key(t, 8, null_mut(), 0, &mut need), error::NOT_FOUND);
            assert_eq!(crimson_item_group_info_get_entry(t, 2, &mut key, null_mut(), 0, &mut need), error::OUT_OF_RANGE);
            assert_eq!((key, need), (0, 0));
            assert_eq!(crimson_item_group_info_entry_count(t, null_mut()), error::NULL_ARG);
            assert_eq!(crimson_item_group_info_lookup_string_key(t, 7, null_mut(), 1, &mut need), error::NULL_ARG);
            assert_eq!(crimson_item_group_info_lookup_string_key(t, 7, null_mut(), 0, null_mut()), error::NULL_ARG);
            assert_eq!(crimson_item_group_info_get_entry(t, 0, null_mut(), null_mut(), 0, &mut need), error::NULL_ARG);
            assert_eq!(crimson_item_group_info_get_entry(t, 0, &mut key, null_mut(), 1, &mut need), error::NULL_ARG);
            crimson_item_group_info_free(t);
        }
    }
    unsafe {
        crimson_item_group_info_free(null_mut());
        for (body_path, header_path, code) in [
            (bad.as_ptr(), hc.as_ptr(), error::INVALID_PATH),
            (bc.as_ptr(), bad.as_ptr(), error::INVALID_PATH),
            (missing.as_ptr(), hc.as_ptr(), error::IO),
            (bc.as_ptr(), missing.as_ptr(), error::IO),
            // The body is no header.
            (bc.as_ptr(), bc.as_ptr(), error::BODY_PARSE),
            (null(), hc.as_ptr(), error::NULL_ARG),
            (bc.as_ptr(), null(), error::NULL_ARG),
        ] {
            assert_eq!(crimson_item_group_info_load_from_file(body_path, header_path, &mut h), code);
        }
        assert_eq!(crimson_item_group_info_load_from_file(bc.as_ptr(), hc.as_ptr(), null_mut()), error::NULL_ARG);
        let load = |b: *const u8, n, hd: *const u8, m, h: *mut _| crimson_item_group_info_load_from_bytes(b, n, hd, m, h);
        assert_eq!(load(b.as_ptr(), b.len(), hd.as_ptr(), hd.len() - 1, &mut h), error::BODY_PARSE);
        assert_eq!(load(null(), 1, hd.as_ptr(), hd.len(), &mut h), error::NULL_ARG);
        assert_eq!(load(b.as_ptr(), b.len(), null(), 1, &mut h), error::NULL_ARG);
        assert_eq!(load(b.as_ptr(), b.len(), hd.as_ptr(), hd.len(), null_mut()), error::NULL_ARG);
    }
    assert!(h.is_null());
}

/// `merge_dlc_ffi` and `entry_source_ffi`, through the character bridge.
#[test]
fn dlc_merge_adds_new_rows_and_records_their_source() {
    use crate::c_abi::character_info::*;
    let rest = vec![0u8; 64];
    let table = |rows: &[(u64, &'static str)]| {
        let rows: Vec<Row> = rows.iter().map(|&(k, n)| row(k, n, rest.clone())).collect();
        table_206(&rows, 2, 4)
    };
    let dir = tempfile::tempdir().unwrap();
    let base = table(&[(1, "Base_One"), (2, "Base_Two")]);
    let path = dir.path().join("c.staticinfobody");
    std::fs::write(&path, &base.0).unwrap();
    std::fs::write(path.with_extension("staticinfoheader"), &base.1).unwrap();
    let mut h = null_mut();
    assert_eq!(unsafe { crimson_characterinfo_load_from_file(c_path(&path).as_ptr(), &mut h) }, error::OK);
    let merge = |t: &(Vec<u8>, Vec<u8>)| {
        let mut added = 99;
        let rc = unsafe {
            crimson_characterinfo_merge_dlc_from_bytes(h, t.0.as_ptr(), t.0.len(), t.1.as_ptr(), t.1.len(), &mut added)
        };
        (rc, added)
    };
    let one = table(&[(2, "Dlc_Two"), (3, "Dlc_Three")]);
    assert_eq!(merge(&one), (error::OK, 1));
    // Adds nothing, so the next DLC is still number 2.
    assert_eq!(merge(&one), (error::OK, 0));
    assert_eq!(merge(&table(&[(4, "Dlc_Four")])), (error::OK, 1));
    let source = |i| {
        let mut s = 99;
        (unsafe { crimson_characterinfo_entry_source(h, i, &mut s) }, s)
    };
    assert_eq!([0, 1, 2, 3].map(source), [0, 0, 1, 2].map(|s| (error::OK, s)));
    assert_eq!(source(4), (error::OUT_OF_RANGE, 0));

    assert_eq!(merge(&(one.0.clone(), vec![])), (error::BODY_PARSE, 0), "no header");
    assert_eq!(merge(&(one.0.clone(), base.1.clone())), (error::BODY_PARSE, 0), "another table's header");
    // A listed row of its key alone, without the row index that follows it.
    let mut key_only = table_206(&[row(5, "Dlc_Five", [])], 2, 4);
    key_only.0.truncate(4);
    let size_at = key_only.1.len() - 4;
    key_only.1[size_at] = 4;
    assert_eq!(merge(&key_only), (error::BODY_PARSE, 0), "rows listed, none read");
    assert_eq!(merge(&table(&[])), (error::OK, 0), "no rows listed");
    assert_eq!(source(4), (error::OUT_OF_RANGE, 0), "nothing was added");
    let (mut added, mut s) = (0, 0);
    let (b, hd) = (one.0.as_ptr(), one.1.as_ptr());
    unsafe {
        assert_eq!(crimson_characterinfo_merge_dlc_from_bytes(null_mut(), b, 1, hd, 1, &mut added), error::NULL_ARG);
        assert_eq!(crimson_characterinfo_merge_dlc_from_bytes(h, b, 1, hd, 1, null_mut()), error::NULL_ARG);
        assert_eq!(crimson_characterinfo_merge_dlc_from_bytes(h, null(), 1, hd, 1, &mut added), error::NULL_ARG);
        assert_eq!(crimson_characterinfo_merge_dlc_from_bytes(h, b, 1, null(), 1, &mut added), error::NULL_ARG);
        assert_eq!(crimson_characterinfo_entry_source(null(), 0, &mut s), error::NULL_ARG);
        assert_eq!(crimson_characterinfo_entry_source(h, 0, null_mut()), error::NULL_ARG);
        crimson_characterinfo_free(h);
    }
}

/// The older `.pabgb` / `.pabgh` pair, a path with no extension, and a header
/// that exists but cannot be read.
#[test]
fn sibling_header_reads_legacy_names_and_surfaces_read_errors() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    std::fs::write(at("t.pabgh"), b"header").unwrap();
    assert_eq!(sibling_header(&at("t.pabgb")).unwrap().as_deref(), Some(&b"header"[..]));
    assert_eq!(sibling_header(&at("t")).unwrap(), None);
    std::fs::create_dir(at("d.pabgh")).unwrap();
    assert!(sibling_header(&at("d.pabgb")).is_err(), "a directory is not a missing header");
}
