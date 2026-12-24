//! Decompressed save body parser.
//!
//! The body has three sequential sections, in this order:
//!
//! 1. **Prefix** (14 bytes from offset 0). The first 4 bytes are the magic
//!    `0xFF 0xFF 0x04 0x00`. The remaining 10 bytes are preserved verbatim
//!    for byte-perfect round-trip but not interpreted here.
//!
//! 2. **Schema** (from offset 0x0E). A self-describing table of types, each
//!    with named fields and a 3-tuple `(meta_kind, meta_size, meta_aux)`
//!    that tells the field decoder how to read instances of that type from
//!    the data section. See [`schema`].
//!
//! 3. **TOC + data**. After the schema, a 12-byte TOC header plus 20-byte
//!    entries point into the data section. Each entry names a class index
//!    into the schema's types array plus a `(data_offset, data_size)`
//!    region inside the body. See [`toc`].
//!
//! The per-entry field decoder (turning a `(class_index, data_offset)` pair
//! into structured records like inventory items or character stats) lives
//! in [`decoder`] and the typed output in [`object`]. Use
//! [`Body::decode_blocks`] to run it.

mod decoder;
mod encoder;
mod object;
mod schema;
mod toc;

use std::io;

pub use encoder::{encode_body, encode_top_level_block};
pub use object::{
    DecodedField, FieldKind, FieldValue, ObjectBlock, ObjectLocatorWrapper, ScalarValue,
    scalar_from_bytes, scalar_tag,
};
#[cfg(feature = "c_abi")]
pub(crate) use decoder::decode_one_list_element_bytes;
#[cfg(feature = "c_abi")]
pub(crate) use encoder::{blocks_fully_decoded, encode_scalar};
#[cfg(feature = "c_abi")]
pub(crate) use schema::{FieldDef, TypeDef};
#[cfg(feature = "c_abi")]
pub(crate) use object::{ABSENT_MARKER, absent_kind_has_marker};
pub(crate) use schema::Schema;
pub(crate) use toc::Toc;

/// Bytes 0..4 of a decompressed save body.
pub const BODY_MAGIC: [u8; 4] = [0xFF, 0xFF, 0x04, 0x00];

/// Bytes 0..0x0E of a decompressed save body. The first 4 bytes are
/// [`BODY_MAGIC`]; the next 10 bytes are an opaque header we preserve
/// verbatim for byte-perfect round-trip.
pub const PREFIX_SIZE: usize = 0x0E;

/// A parsed save body: schema + TOC. Holds enough info to enumerate the
/// per-section data but does not decode individual objects.
#[derive(Debug, Clone)]
pub struct Body {
    /// Raw 14 bytes from offset 0. Includes the magic.
    pub prefix: [u8; PREFIX_SIZE],
    pub schema: Schema,
    pub toc: Toc,
}

impl Body {
    /// Parse the schema + TOC portion of a decompressed save body.
    ///
    /// The body's data section is **not** decoded by this call; that is
    /// [`Body::decode_blocks`]. Errors are structural (bad magic, truncated
    /// header).
    pub fn parse(raw: &[u8]) -> io::Result<Self> {
        if raw.len() < PREFIX_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "body too small for prefix",
            ));
        }
        if raw[..4] != BODY_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("bad body magic: {:02X?}", &raw[..4]),
            ));
        }

        let mut prefix = [0u8; PREFIX_SIZE];
        prefix.copy_from_slice(&raw[..PREFIX_SIZE]);

        let schema = Schema::parse(raw)?;
        let toc = Toc::parse(raw, schema.schema_end)?;

        Ok(Body { prefix, schema, toc })
    }

    /// Decode every TOC entry whose `class_index` resolves to a schema
    /// type. The returned blocks are independent of `self` — they own
    /// their decoded data. `raw` must be the same bytes [`Body::parse`]
    /// was called with.
    pub fn decode_blocks(&self, raw: &[u8]) -> Vec<ObjectBlock> {
        decoder::decode_blocks(raw, &self.schema, &self.toc)
    }

    /// Re-emit the body as bytes, recomputing the TOC offsets from the
    /// supplied `blocks`. `raw` must be the original body the schema was
    /// parsed from — only the prefix + schema region (`raw[0..schema_end]`)
    /// is reused verbatim; the TOC header + entries + data section are
    /// recomputed from scratch.
    ///
    /// For unmodified blocks (round-trip), the output equals `raw`
    /// byte-for-byte. For mutated blocks (after a length-changing edit)
    /// the data section grows / shrinks accordingly and TOC offsets +
    /// `stream_size` reflect the new layout.
    pub fn write(&self, raw: &[u8], blocks: &[ObjectBlock]) -> io::Result<Vec<u8>> {
        if raw.len() < self.schema.schema_end {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "raw len {} < schema_end {}",
                    raw.len(),
                    self.schema.schema_end
                ),
            ));
        }
        encoder::encode_body(self, &raw[..self.schema.schema_end], blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_synthetic::{TypeSpec, body, obj, schema_bytes, u32v};

    const SCHEMA: &[TypeSpec] = &[
        ("RootSaveData", &[("_id", "uint32_t", 0, 4), ("_list", "ItemSaveData", 6, 0)]),
        ("EmptySaveData", &[]),
        ("ItemSaveData", &[("_itemKey", "ItemKey", 0, 4)]),
    ];

    /// The schema names each type before its fields, so the names line up with
    /// the fields that follow them, and the TOC starts where it ends.
    #[test]
    fn schema_and_toc_read_back() {
        let raw = body(SCHEMA, &[obj("ItemSaveData", vec![("_itemKey", u32v(5))])]);
        let parsed = Body::parse(&raw).unwrap();
        assert_eq!(parsed.prefix[..], raw[..PREFIX_SIZE]);
        let s = &parsed.schema;
        assert_eq!((s.header_tag, s.header_zero, s.type_count, s.root_type.as_str()), (1, 0, 3, "RootSaveData"));
        assert_eq!(s.schema_end, schema_bytes(SCHEMA).len());
        let found: Vec<(u32, &str, Vec<_>)> = s
            .types
            .iter()
            .map(|t| {
                let fields = t.fields.iter();
                let fields = fields.map(|f| (f.name.as_str(), f.type_name.as_str(), f.meta_kind, f.meta_size));
                (t.index, t.name.as_str(), fields.collect())
            })
            .collect();
        let expected: Vec<_> = (0u32..).zip(SCHEMA).map(|(i, (name, fields))| (i, *name, fields.to_vec())).collect();
        assert_eq!(found, expected);
        let id = &s.types[0].fields[0];
        assert_eq!(id.end_offset - id.start_offset, 4 + 3 + 4 + 8 + 2 + 2 + 4);

        assert_eq!((parsed.toc.toc_count, parsed.toc.stream_size as usize), (1, raw.len()));
        let e = &parsed.toc.entries[0];
        assert_eq!((e.class_index, e.entry_offset), (2, s.schema_end + 12));
        assert_eq!((e.data_offset + e.data_size) as usize, raw.len());
    }

    /// A body cut anywhere before the end of its TOC is an error, never a
    /// panic or a shorter table.
    #[test]
    fn truncated_body_is_an_error() {
        let raw = body(SCHEMA, &[obj("ItemSaveData", vec![("_itemKey", u32v(5))])]);
        let toc_header_end = schema_bytes(SCHEMA).len() + 12;
        for len in 0..toc_header_end {
            assert_eq!(Body::parse(&raw[..len]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof, "{len} bytes");
        }
        for len in toc_header_end..toc_header_end + 20 {
            assert_eq!(Body::parse(&raw[..len]).unwrap_err().kind(), io::ErrorKind::InvalidData, "{len} bytes");
        }
        assert!(Body::parse(&raw[..toc_header_end + 20]).is_ok());
    }

    #[test]
    fn wrong_magic_is_refused() {
        let mut raw = body(SCHEMA, &[]);
        raw[2] = 5;
        let err = Body::parse(&raw).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("[FF, FF, 05, 00]"), "{err}");
    }

    /// One corrupt byte in a name is replaced; the rest of the schema reads.
    #[test]
    fn invalid_utf8_in_a_name_is_replaced() {
        let mut raw = body(SCHEMA, &[]);
        // Prefix (14), schema header (6), root name length (4).
        raw[24] = 0xFF;
        let parsed = Body::parse(&raw).unwrap();
        assert_eq!(parsed.schema.types[0].name, "\u{FFFD}ootSaveData");
        assert_eq!(parsed.schema.types[2].name, "ItemSaveData");
    }
}
