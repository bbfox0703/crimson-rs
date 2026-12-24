//! Hand-built inputs for tests that must run without the game or the private
//! fixtures: static-info tables in both row-head layouts, and save files.
//!
//! The builders write the documented formats directly (`binary::static_header`,
//! `save::body::decoder`) and call no encoder of the crate, so a test that
//! decodes their output checks the decoder against an independent writer. The
//! one exception is [`save_file`], whose compression, cipher and HMAC come from
//! `Save::write_with_nonce`.
//!
//! Test-only.

use crate::save::{HEADER_SIZE, Save, SaveHeader};

// ── Static-info tables ─────────────────────────────────────────────────────

/// One row of a table: key, name, and the row's bytes after its head.
pub(crate) struct Row<'a> {
    pub key: u64,
    pub name: &'a str,
    pub rest: Vec<u8>,
}

pub(crate) fn row(key: u64, name: &str, rest: impl Into<Vec<u8>>) -> Row<'_> {
    Row { key, name, rest: rest.into() }
}

fn key_bytes(key: u64, width: usize) -> Vec<u8> {
    let mut b = key.to_le_bytes().to_vec();
    b.resize(width.max(8), 0);
    b.truncate(width);
    b
}

/// `(body, header)` in the 2.06 layout: names and sizes in the header, every
/// body row opening `[key][u32 row index]`.
pub(crate) fn table_206(rows: &[Row], count_width: usize, key_width: usize) -> (Vec<u8>, Vec<u8>) {
    let mut body = Vec::new();
    let mut header = key_bytes(rows.len() as u64, count_width);
    for (i, r) in rows.iter().enumerate() {
        let offset = body.len() as u32;
        body.extend(key_bytes(r.key, key_width));
        body.extend((i as u32).to_le_bytes());
        body.extend(&r.rest);
        header.extend(key_bytes(r.key, key_width));
        header.extend(lp(r.name));
        header.extend(offset.to_le_bytes());
        header.extend((body.len() as u32 - offset).to_le_bytes());
    }
    (body, header)
}

/// `(body, header)` in the 2.04 to 2.05.01 layout: header `(key, offset)`,
/// every body row opening `[u32 len][name][key]`.
pub(crate) fn table_legacy(rows: &[Row], count_width: usize, key_width: usize) -> (Vec<u8>, Vec<u8>) {
    let mut body = Vec::new();
    let mut header = key_bytes(rows.len() as u64, count_width);
    for r in rows {
        header.extend(key_bytes(r.key, key_width));
        header.extend((body.len() as u32).to_le_bytes());
        body.extend(lp(r.name));
        body.extend(key_bytes(r.key, key_width));
        body.extend(&r.rest);
    }
    (body, header)
}

/// `[u32 len][bytes]`, no terminator.
pub(crate) fn lp(s: &str) -> Vec<u8> {
    let mut b = (s.len() as u32).to_le_bytes().to_vec();
    b.extend(s.as_bytes());
    b
}

// ── Save bodies ────────────────────────────────────────────────────────────

/// A schema field: `(name, type name, meta_kind, meta_size)`. Kinds: 0 / 2
/// scalar, 1 inline bytes, 3 dynamic array, 4 / 5 object locator, 6 / 7 object
/// list.
pub(crate) type FieldSpec = (&'static str, &'static str, u16, u16);

/// A schema type: its name and fields. Its class index is its position.
pub(crate) type TypeSpec<'a> = (&'static str, &'a [FieldSpec]);

/// The payload of one present field. A field an [`Obj`] does not name is absent.
#[derive(Clone)]
pub(crate) enum Val {
    /// A scalar's bytes.
    Raw(Vec<u8>),
    /// Inline bytes: element count, then the data.
    Inline(u32, Vec<u8>),
    /// A dynamic array: element count, then the data.
    Array(u32, Vec<u8>),
    /// A locator with its child inline. Kind 5 gets the `0x01` wrapper prefix.
    Child(Obj),
    /// An object list.
    List(Vec<Obj>),
    /// Bytes written as they are, whatever the field kind.
    Verbatim(Vec<u8>),
}

/// An object: its type, and its present fields by name.
#[derive(Clone)]
pub(crate) struct Obj {
    pub type_name: &'static str,
    pub fields: Vec<(&'static str, Val)>,
}

pub(crate) fn obj(type_name: &'static str, fields: Vec<(&'static str, Val)>) -> Obj {
    Obj { type_name, fields }
}

pub(crate) fn u8v(v: u8) -> Val {
    Val::Raw(vec![v])
}
pub(crate) fn u16v(v: u16) -> Val {
    Val::Raw(v.to_le_bytes().to_vec())
}
pub(crate) fn u32v(v: u32) -> Val {
    Val::Raw(v.to_le_bytes().to_vec())
}
pub(crate) fn u64v(v: u64) -> Val {
    Val::Raw(v.to_le_bytes().to_vec())
}
/// A `u32` dynamic array.
pub(crate) fn u32s(v: &[u32]) -> Val {
    Val::Array(v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect())
}

/// The class index of `name` in `schema`.
pub(crate) fn class_index(schema: &[TypeSpec], name: &str) -> usize {
    schema.iter().position(|t| t.0 == name).unwrap_or_else(|| panic!("no type {name} in the test schema"))
}

/// The field index of `field` in type `name`.
pub(crate) fn field_index(schema: &[TypeSpec], name: &str, field: &str) -> usize {
    schema[class_index(schema, name)]
        .1
        .iter()
        .position(|f| f.0 == field)
        .unwrap_or_else(|| panic!("no field {name}.{field} in the test schema"))
}

fn mask(schema: &[TypeSpec], o: &Obj) -> Vec<u8> {
    let n = schema[class_index(schema, o.type_name)].1.len();
    let mut m = vec![0u8; n.div_ceil(8).max(1)];
    for (name, _) in &o.fields {
        let i = field_index(schema, o.type_name, name);
        m[i / 8] |= 1 << (i % 8);
    }
    m
}

/// The fields of `o` in schema order, with one `0x01` byte for every absent
/// array and list. `out` is the whole body so far: wrappers store absolute
/// offsets.
fn put_fields(out: &mut Vec<u8>, schema: &[TypeSpec], o: &Obj) {
    for &(name, _, kind, size) in schema[class_index(schema, o.type_name)].1 {
        let Some((_, val)) = o.fields.iter().find(|(n, _)| *n == name) else {
            if matches!(kind, 3 | 6 | 7) {
                out.push(1);
            }
            continue;
        };
        match val {
            Val::Raw(b) => {
                assert_eq!(b.len(), size as usize, "{}.{name} is {size} bytes wide", o.type_name);
                out.extend(b);
            }
            Val::Inline(n, b) => {
                out.extend(n.to_le_bytes());
                out.extend(b);
            }
            Val::Array(n, b) => {
                out.push(0);
                out.extend(n.to_le_bytes());
                out.extend(b);
            }
            Val::Child(c) => {
                if kind == 5 {
                    out.push(1);
                }
                put_wrapped(out, schema, c);
            }
            Val::List(items) => {
                out.push(0);
                out.extend(&(items.len() as u32).to_le_bytes()[..3]);
                out.extend([0u8; 14]);
                for c in items {
                    put_wrapped(out, schema, c);
                }
            }
            Val::Verbatim(b) => out.extend(b),
        }
    }
}

/// Locator wrapper, then the child payload `[u32 0][fields][u32 size]`.
fn put_wrapped(out: &mut Vec<u8>, schema: &[TypeSpec], o: &Obj) {
    let m = mask(schema, o);
    out.extend((m.len() as u16).to_le_bytes());
    out.extend(&m);
    out.extend((class_index(schema, o.type_name) as u16).to_le_bytes());
    out.push(0);
    out.extend(u32::MAX.to_le_bytes());
    out.extend(u32::MAX.to_le_bytes());
    out.extend((out.len() as u32 + 4).to_le_bytes());
    let start = out.len();
    out.extend(0u32.to_le_bytes());
    put_fields(out, schema, o);
    out.extend(((out.len() - start) as u32).to_le_bytes());
}

/// The prefix and the schema section of a body.
pub(crate) fn schema_bytes(schema: &[TypeSpec]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFF, 0x04, 0x00];
    out.extend([0u8; 10]);
    out.extend(1u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((schema.len() as u16).to_le_bytes());
    for (name, fields) in schema {
        out.extend(lp(name));
        out.extend((fields.len() as u16).to_le_bytes());
        for (fname, tname, kind, size) in *fields {
            out.extend(lp(fname));
            out.extend(lp(tname));
            out.extend(kind.to_le_bytes());
            out.extend(size.to_le_bytes());
            out.extend(0u32.to_le_bytes());
        }
    }
    out
}

/// A decompressed save body holding `blocks` as its top-level blocks, laid out
/// back to back the way the game writes them.
pub(crate) fn body(schema: &[TypeSpec], blocks: &[Obj]) -> Vec<u8> {
    let mut out = schema_bytes(schema);
    let toc = out.len();
    out.resize(toc + 12 + blocks.len() * 20, 0);
    out[toc + 4..toc + 8].copy_from_slice(&(blocks.len() as u32).to_le_bytes());
    for (i, b) in blocks.iter().enumerate() {
        let start = out.len();
        let m = mask(schema, b);
        out.extend((m.len() as u16).to_le_bytes());
        out.extend(&m);
        out.extend(0u32.to_le_bytes());
        put_fields(&mut out, schema, b);
        let entry = toc + 12 + i * 20;
        let size = (out.len() - start) as u32;
        out[entry..entry + 4].copy_from_slice(&(class_index(schema, b.type_name) as u32).to_le_bytes());
        out[entry + 12..entry + 16].copy_from_slice(&(start as u32).to_le_bytes());
        out[entry + 16..entry + 20].copy_from_slice(&size.to_le_bytes());
    }
    let end = out.len() as u32;
    out[toc + 8..toc + 12].copy_from_slice(&end.to_le_bytes());
    out
}

/// A `.save` file (format version 2) around `body`, with a valid HMAC.
pub(crate) fn save_file(body: &[u8]) -> Vec<u8> {
    let mut header = [0u8; HEADER_SIZE];
    header[..4].copy_from_slice(b"SAVE");
    header[4..6].copy_from_slice(&2u16.to_le_bytes());
    Save { header: SaveHeader::from_bytes(header).unwrap(), body: body.to_vec(), hmac_ok: true }
        .write_with_nonce([7; 16])
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::{Body, FieldValue, ScalarValue};

    const SCHEMA: &[TypeSpec] = &[
        (
            "RootSaveData",
            &[
                ("_id", "uint32_t", 0, 4),
                ("_absentList", "ItemSaveData", 6, 0),
                ("_items", "ItemSaveData", 6, 0),
                ("_child", "ItemSaveData", 5, 0),
                ("_text", "char", 1, 1),
                ("_last", "uint16_t", 0, 2),
            ],
        ),
        ("ItemSaveData", &[("_itemKey", "uint32_t", 0, 4), ("_absent", "uint32_t", 3, 4), ("_keys", "uint32_t", 3, 4)]),
    ];

    /// The builders agree with the parser: every byte is decoded, the values
    /// come back, and the encoder reproduces the hand-built bytes.
    #[test]
    fn synthetic_save_decodes_and_round_trips() {
        let item = |k| obj("ItemSaveData", vec![("_itemKey", u32v(k)), ("_keys", u32s(&[k, 9]))]);
        let root = obj(
            "RootSaveData",
            vec![
                ("_id", u32v(77)),
                ("_items", Val::List(vec![item(1), item(2)])),
                ("_child", Val::Child(item(3))),
                ("_text", Val::Inline(2, b"hi".to_vec())),
                ("_last", u16v(0x1234)),
            ],
        );
        let raw = body(SCHEMA, &[root, item(4)]);
        let save = Save::parse(&save_file(&raw)).unwrap();
        assert!(save.hmac_ok);
        assert_eq!(save.body, raw);

        let parsed = Body::parse(&raw).unwrap();
        let blocks = parsed.decode_blocks(&raw);
        assert_eq!(blocks.len(), 2);
        assert!(blocks.iter().all(|b| b.undecoded_ranges.is_empty() && b.trailing_pad.is_empty()));
        assert!(matches!(blocks[0].fields[0].value, FieldValue::Scalar(ScalarValue::U32(77))));
        assert!(blocks[0].fields[1].absent_marker);
        let FieldValue::ObjectList { elements, .. } = &blocks[0].fields[2].value else { panic!("not a list") };
        assert!(matches!(elements[1].fields[0].value, FieldValue::Scalar(ScalarValue::U32(2))));
        assert_eq!(parsed.write(&raw, &blocks).unwrap(), raw);
    }

    /// Both table layouts read back to the same rows.
    #[test]
    fn synthetic_tables_match_the_header_reader() {
        let rows = [row(5, "Alpha", [1, 2, 3]), row(9, "Beta", [])];
        let (body, header) = table_206(&rows, 2, 4);
        let legacy = crate::binary::static_header::to_legacy_layout(&body, &header).unwrap();
        assert_eq!((legacy.body, legacy.header), table_legacy(&rows, 2, 4));
    }
}
