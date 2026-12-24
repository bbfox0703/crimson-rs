use std::io::{self, Write};

use super::trie::read_cstring;
use super::{BinaryRead, BinaryWrite, check_remaining};
use crate::binary_struct;
use crate::crypto::checksum;

// i32 is used for group_names_buffer length prefix

// ── Language flags ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageType(pub u16);

#[allow(dead_code)]
impl LanguageType {
    pub const KOR: u16 = 1 << 0;
    pub const ENG: u16 = 1 << 1;
    pub const JPN: u16 = 1 << 2;
    pub const RUS: u16 = 1 << 3;
    pub const TUR: u16 = 1 << 4;
    pub const SPA_ES: u16 = 1 << 5;
    pub const SPA_MX: u16 = 1 << 6;
    pub const FRE: u16 = 1 << 7;
    pub const GER: u16 = 1 << 8;
    pub const ITA: u16 = 1 << 9;
    pub const POL: u16 = 1 << 10;
    pub const POR_BR: u16 = 1 << 11;
    pub const ZHO_TW: u16 = 1 << 12;
    pub const ZHO_CN: u16 = 1 << 13;
    pub const ARA: u16 = 1 << 14;
    pub const ALL: u16 = 0x7FFF;
}

impl<'a> BinaryRead<'a> for LanguageType {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        Ok(LanguageType(u16::read_from(data, offset)?))
    }
}

impl BinaryWrite for LanguageType {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        self.0.write_to(w)
    }
}

// ── Structs ────────────────────────────────────────────────────────────────

binary_struct! {
    pub struct PackGroupTreeMetaHeader {
        pub unknown0: u32,
        pub checksum: u32,
        pub entry_count: u8,
        pub unknown1: u8,
        pub unknown2: u16,
    }
}

binary_struct! {
    pub struct PackGroupTreeMetaEntry {
        pub is_optional: u8,
        pub language: LanguageType,
        pub always_zero: u8,
        pub group_name_offset: u32,
        pub pack_meta_checksum: u32,
    }
}

// ── Resolved entry (with group name string) ────────────────────────────────

#[derive(Debug)]
pub struct ResolvedEntry {
    pub group_name: String,
    pub entry: PackGroupTreeMetaEntry,
}

// ── Top-level PAPGT ────────────────────────────────────────────────────────

/// Length of the signature-sized trailer closing a 2.04+ PAPGT.
pub const PAPGT_TRAILER_SIZE: usize = 64;

/// Layout of a 2.04+ PAPGT:
///
/// ```text
/// u16 unknown0, u8 entry_count, u8 unknown1 (2)
/// entries, group names buffer   (unchanged)
/// [u8; 64] trailer
/// ```
///
/// This layout has no Jenkins checksum. The trailer is high-entropy and no
/// plain hash of the body, and `meta/0.papk` sits next to it, so it is treated
/// as a signature: it is carried verbatim, and it cannot be recomputed here.
/// Told apart from the older layout by its section lengths adding up exactly.
fn is_signed_layout(data: &[u8]) -> bool {
    let Some(&entry_count) = data.get(2) else {
        return false;
    };
    let names_len_at = 4 + entry_count as usize * 12;
    let Some(names_len) = data.get(names_len_at..names_len_at + 4) else {
        return false;
    };
    let names_len = u32::from_le_bytes(names_len.try_into().unwrap()) as usize;
    names_len_at + 4 + names_len + PAPGT_TRAILER_SIZE == data.len()
}

#[derive(Debug)]
pub struct PackGroupTreeMeta {
    /// 2.04+ fills `unknown0` (low 16 bits), `entry_count` and `unknown1`;
    /// `checksum` and `unknown2` are ≤ 2.03 fields and stay 0.
    pub header: PackGroupTreeMetaHeader,
    pub entries: Vec<ResolvedEntry>,
    /// Raw group names buffer (for roundtrip writing).
    pub group_names_buffer: Vec<u8>,
    /// The 2.04+ closing trailer; `None` in a ≤ 2.03 PAPGT. Editing the entries
    /// does not refresh it — see [`Self::add_entry`].
    pub trailer: Option<[u8; PAPGT_TRAILER_SIZE]>,
}

impl PackGroupTreeMeta {
    /// Create a new empty PAPGT.
    #[allow(dead_code)]
    pub fn new() -> Self {
        PackGroupTreeMeta {
            header: PackGroupTreeMetaHeader {
                unknown0: 0,
                checksum: 0,
                entry_count: 0,
                unknown1: 0,
                unknown2: 0,
            },
            entries: Vec::new(),
            group_names_buffer: Vec::new(),
            trailer: None,
        }
    }

    /// Parse a PAPGT from raw bytes (the entire file contents), either layout.
    pub fn parse(data: &[u8]) -> io::Result<Self> {
        let mut offset = 0;
        let header;
        let mut trailer = None;
        if is_signed_layout(data) {
            header = PackGroupTreeMetaHeader {
                unknown0: u16::from_le_bytes([data[0], data[1]]) as u32,
                checksum: 0,
                entry_count: data[2],
                unknown1: data[3],
                unknown2: 0,
            };
            offset = 4;
            let tail = &data[data.len() - PAPGT_TRAILER_SIZE..];
            trailer = Some(tail.try_into().unwrap());
        } else {
            header = PackGroupTreeMetaHeader::read_from(data, &mut offset)?;

            // Everything after the header is checksummed
            let post_header_data = &data[offset..];
            checksum::validate_checksum(post_header_data, header.checksum)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        }

        // Read entries
        let mut raw_entries = Vec::with_capacity(header.entry_count as usize);
        for _ in 0..header.entry_count {
            raw_entries.push(PackGroupTreeMetaEntry::read_from(data, &mut offset)?);
        }

        // Read group names buffer: i32 length prefix + data
        check_remaining(data, offset, 4)?;
        // A negative i32 is an error: cast to usize it would be huge, and its
        // bounds check could wrap and then panic in the slice.
        let buf_len = usize::try_from(i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "negative PAPGT name buffer length"))?;
        offset += 4;
        check_remaining(data, offset, buf_len)?;
        let group_names_buffer = data[offset..offset + buf_len].to_vec();
        // The name buffer ends the checksummed layout. Bytes after it would
        // pass the checksum but be dropped by `to_bytes`, so they are an
        // error rather than lost on write-back. (The signed layout's length
        // is checked by `is_signed_layout`.)
        let end = offset + buf_len;
        if trailer.is_none() && end != data.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} bytes after the PAPGT name buffer", data.len() - end),
            ));
        }

        // Resolve group names
        let mut entries = Vec::with_capacity(raw_entries.len());
        for entry in raw_entries {
            let group_name = read_cstring(&group_names_buffer, entry.group_name_offset as usize)?;
            entries.push(ResolvedEntry { group_name, entry });
        }

        Ok(PackGroupTreeMeta {
            header,
            entries,
            group_names_buffer,
            trailer,
        })
    }

    /// Add or update an entry in this PAPGT (upsert), placed at the front.
    ///
    /// Mod entries are inserted at position 0 so they take priority over
    /// original game entries (matches other mod loaders' behavior).
    /// If an entry with the same `group_name` already exists, it is updated
    /// and moved to the front.
    /// Call `to_bytes()` afterwards to get the serialized form with recalculated checksum.
    ///
    /// A 2.04+ PAPGT keeps its old [`Self::trailer`], which no longer matches
    /// the edited entries; whether the game accepts that is not established.
    ///
    /// Errors on a name with a NUL byte (the buffer is
    /// NUL-separated, so it would split the name) or when the entry count
    /// would pass the u8 the header stores it in.
    pub fn add_entry(
        &mut self,
        group_name: &str,
        pack_meta_checksum: u32,
        is_optional: u8,
        language: u16,
    ) -> io::Result<()> {
        if group_name.as_bytes().contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "group name contains a NUL byte"));
        }
        let replacing = self.entries.iter().any(|e| e.group_name == group_name);
        if !replacing && self.entries.len() >= u8::MAX as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a PAPGT holds at most 255 groups"));
        }
        // Remove existing entry with the same group name (if any)
        self.entries.retain(|e| e.group_name != group_name);

        // Prepend the group name to the front of the names buffer
        let name_bytes = group_name.as_bytes();
        let insert_len = name_bytes.len() + 1; // +1 for null terminator
        let mut new_buffer = Vec::with_capacity(insert_len + self.group_names_buffer.len());
        new_buffer.extend_from_slice(name_bytes);
        new_buffer.push(0); // null terminator
        new_buffer.extend_from_slice(&self.group_names_buffer);
        self.group_names_buffer = new_buffer;

        // Shift all existing entries' group_name_offset forward
        for entry in &mut self.entries {
            entry.entry.group_name_offset += insert_len as u32;
        }

        self.entries.insert(
            0,
            ResolvedEntry {
                group_name: group_name.to_string(),
                entry: PackGroupTreeMetaEntry {
                    is_optional,
                    language: LanguageType(language),
                    always_zero: 0,
                    group_name_offset: 0, // at the front of the buffer
                    pack_meta_checksum,
                },
            },
        );

        self.header.entry_count = self.entries.len() as u8;
        Ok(())
    }

    /// Serialize back to bytes (roundtrip).
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        // First, serialize the post-header data
        let mut post_header = Vec::new();

        for resolved in &self.entries {
            resolved.entry.write_to(&mut post_header)?;
        }

        // Write group names buffer with i32 length prefix
        (self.group_names_buffer.len() as i32).write_to(&mut post_header)?;
        post_header.write_all(&self.group_names_buffer)?;

        if let Some(trailer) = &self.trailer {
            let mut out = Vec::with_capacity(4 + post_header.len() + PAPGT_TRAILER_SIZE);
            out.extend_from_slice(&(self.header.unknown0 as u16).to_le_bytes());
            out.push(self.header.entry_count);
            out.push(self.header.unknown1);
            out.write_all(&post_header)?;
            out.write_all(trailer)?;
            return Ok(out);
        }

        // Now build the full output with recalculated checksum
        let computed_checksum = checksum::calculate_checksum(&post_header);

        let mut out = Vec::new();
        // Write header with updated checksum
        let header = PackGroupTreeMetaHeader {
            checksum: computed_checksum,
            ..PackGroupTreeMetaHeader {
                unknown0: self.header.unknown0,
                checksum: computed_checksum,
                entry_count: self.header.entry_count,
                unknown1: self.header.unknown1,
                unknown2: self.header.unknown2,
            }
        };
        header.write_to(&mut out)?;
        out.write_all(&post_header)?;

        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A negative name-buffer length in the old layout is an error, not a
    /// wrapped bounds check that then panics.
    #[test]
    fn negative_name_buffer_length_is_an_error() {
        let mut data = vec![0u8; 12]; // old layout: header with 0 entries
        data.extend_from_slice(&(-1i32).to_le_bytes());
        let _ = PackGroupTreeMeta::parse(&data); // must not panic
    }

    fn signed_papgt() -> Vec<u8> {
        let mut data = vec![0xc9, 0x16, 2, 2];
        for (name_offset, checksum) in [(0u32, 0x11u32), (5, 0x22)] {
            data.extend_from_slice(&[0, 0xff, 0x7f, 0]);
            data.extend_from_slice(&name_offset.to_le_bytes());
            data.extend_from_slice(&checksum.to_le_bytes());
        }
        data.extend_from_slice(&10u32.to_le_bytes());
        data.extend_from_slice(b"0000\x000001\x00");
        data.extend_from_slice(&[0xAB; PAPGT_TRAILER_SIZE]);
        data
    }

    #[test]
    fn signed_layout_roundtrips() {
        let data = signed_papgt();
        let papgt = PackGroupTreeMeta::parse(&data).unwrap();
        assert_eq!(papgt.header.unknown0, 0x16c9);
        assert_eq!(papgt.entries.len(), 2);
        assert_eq!(papgt.entries[1].group_name, "0001");
        assert_eq!(papgt.entries[1].entry.pack_meta_checksum, 0x22);
        assert_eq!(papgt.trailer, Some([0xAB; PAPGT_TRAILER_SIZE]));
        assert_eq!(papgt.to_bytes().unwrap(), data);
    }

    #[test]
    fn signed_layout_survives_add_entry() {
        let mut papgt = PackGroupTreeMeta::parse(&signed_papgt()).unwrap();
        papgt.add_entry("0036", 0x33, 0, LanguageType::ALL).unwrap();
        let reparsed = PackGroupTreeMeta::parse(&papgt.to_bytes().unwrap()).unwrap();
        assert_eq!(reparsed.entries.len(), 3);
        assert_eq!(reparsed.entries[0].group_name, "0036");
        assert_eq!(reparsed.entries[2].group_name, "0001");
    }

    /// Extra bytes after the name buffer pass the checksum but would be
    /// dropped on write-back, so they are refused.
    #[test]
    fn checksummed_layout_refuses_trailing_bytes() {
        let mut papgt = PackGroupTreeMeta::new();
        papgt.add_entry("0000", 0x11, 0, LanguageType::ALL).unwrap();
        let mut data = papgt.to_bytes().unwrap();
        data.push(0x7A);
        let sum = checksum::calculate_checksum(&data[12..]);
        data[4..8].copy_from_slice(&sum.to_le_bytes());
        let err = PackGroupTreeMeta::parse(&data).unwrap_err();
        assert!(err.to_string().contains("after the PAPGT name buffer"), "{err}");
    }

    #[test]
    fn checksummed_layout_roundtrips() {
        let mut papgt = PackGroupTreeMeta::new();
        papgt.add_entry("0000", 0x11, 0, LanguageType::ALL).unwrap();
        let data = papgt.to_bytes().unwrap();
        let reparsed = PackGroupTreeMeta::parse(&data).unwrap();
        assert_eq!(reparsed.trailer, None);
        assert_eq!(reparsed.entries[0].group_name, "0000");
        assert_eq!(reparsed.to_bytes().unwrap(), data);
    }

    #[test]
    fn garbage_is_still_a_checksum_error() {
        let err = PackGroupTreeMeta::parse(&[0x55; 40]).unwrap_err();
        assert!(err.to_string().to_lowercase().contains("checksum"), "{err}");
    }

    /// The layout through 2.03, written out field by field: groups `0000` and
    /// `0001`.
    fn checksummed_papgt() -> Vec<u8> {
        let mut body = Vec::new();
        for (optional, language, name_offset, checksum) in [(0u8, 0x7FFFu16, 0u32, 0x11u32), (1, 2, 5, 0x22)] {
            body.push(optional);
            body.extend(language.to_le_bytes());
            body.push(0);
            body.extend(name_offset.to_le_bytes());
            body.extend(checksum.to_le_bytes());
        }
        body.extend(10i32.to_le_bytes());
        body.extend(b"0000\x000001\x00");
        checksummed(2, &body)
    }

    fn checksummed(entry_count: u8, body: &[u8]) -> Vec<u8> {
        let mut out = 0x0102_0304u32.to_le_bytes().to_vec();
        out.extend(checksum::calculate_checksum(body).to_le_bytes());
        out.extend([entry_count, 5, 6, 0]);
        out.extend(body);
        out
    }

    #[test]
    fn checksummed_layout_reads_every_field() {
        let data = checksummed_papgt();
        let papgt = PackGroupTreeMeta::parse(&data).unwrap();
        let h = &papgt.header;
        assert_eq!((h.unknown0, h.entry_count, h.unknown1, h.unknown2), (0x0102_0304, 2, 5, 6));
        let e = &papgt.entries[1];
        assert_eq!((e.group_name.as_str(), e.entry.is_optional, e.entry.pack_meta_checksum), ("0001", 1, 0x22));
        assert_eq!(e.entry.language, LanguageType(LanguageType::ENG));
        assert_eq!(papgt.to_bytes().unwrap(), data);
    }

    /// Adding a group that is already listed replaces its entry and moves it to
    /// the front; the others keep their names although the buffer grew.
    #[test]
    fn add_entry_replaces_a_group_of_the_same_name() {
        let mut papgt = PackGroupTreeMeta::parse(&checksummed_papgt()).unwrap();
        papgt.add_entry("0001", 0x99, 0, LanguageType::KOR).unwrap();
        let papgt = PackGroupTreeMeta::parse(&papgt.to_bytes().unwrap()).unwrap();
        let entries: Vec<_> = papgt
            .entries
            .iter()
            .map(|e| (e.group_name.as_str(), e.entry.pack_meta_checksum, e.entry.is_optional, e.entry.language.0))
            .collect();
        assert_eq!(entries, [("0001", 0x99, 0, 1), ("0000", 0x11, 0, 0x7FFF)]);
    }

    /// The names are NUL-separated and the count is a `u8`: a name with a NUL
    /// and a 256th group are refused and leave the PAPGT as it is, while
    /// replacing one of 255 groups still works.
    #[test]
    fn add_entry_refuses_what_the_format_cannot_hold() {
        let mut papgt = PackGroupTreeMeta::new();
        assert_eq!(papgt.add_entry("a\0b", 1, 0, 0).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(papgt.entries.is_empty() && papgt.group_names_buffer.is_empty());
        for i in 0..255 {
            papgt.add_entry(&format!("{i:04}"), i, 0, LanguageType::ALL).unwrap();
        }
        let full = papgt.to_bytes().unwrap();
        assert_eq!(papgt.add_entry("0255", 1, 0, 0).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(papgt.to_bytes().unwrap(), full);
        papgt.add_entry("0007", 0xABCD, 0, LanguageType::ALL).unwrap();
        let papgt = PackGroupTreeMeta::parse(&papgt.to_bytes().unwrap()).unwrap();
        assert_eq!(papgt.entries.len(), 255);
        assert_eq!((papgt.entries[0].group_name.as_str(), papgt.entries[0].entry.pack_meta_checksum), ("0007", 0xABCD));
    }

    /// Lengths and offsets that do not fit the data are errors although the
    /// checksum is right.
    #[test]
    fn inconsistent_papgt_is_an_error() {
        let err = PackGroupTreeMeta::parse(&checksummed(0, &(-1i32).to_le_bytes())).unwrap_err();
        assert!(err.to_string().contains("negative PAPGT name buffer length"), "{err}");

        let body = checksummed_papgt()[12..].to_vec();
        for cut in 0..body.len() {
            assert!(PackGroupTreeMeta::parse(&checksummed(2, &body[..cut])).is_err(), "cut at {cut}");
        }
        let data = checksummed_papgt();
        for cut in 0..12 {
            assert!(PackGroupTreeMeta::parse(&data[..cut]).is_err(), "header cut at {cut}");
        }

        let mut bad_name = body;
        bad_name[4] = 10; // one past the last name
        assert_eq!(
            PackGroupTreeMeta::parse(&checksummed(2, &bad_name)).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
