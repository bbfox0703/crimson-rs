use std::io::{self, Write};

use super::trie::{TrieEncoding, TrieStringBuffer};
use super::{BinaryRead, BinaryWrite, check_remaining};
use crate::binary_struct;
use crate::crypto::checksum;

// ── Enums ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Compression {
    None = 0,
    // 1 is partial compression, carried by `PackMetaFile::is_partial`.
    Lz4 = 2,
    Zlib = 3,
    QuickLz = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CryptoType {
    None = 0,
    Ice = 1,
    Aes = 2,
    ChaCha20 = 3,
}

// ── Structs ────────────────────────────────────────────────────────────────

binary_struct! {
    pub struct PackEncryptInfo {
        pub unknown0: u8,
        pub encrypt_info: [u8; 3],
    }
}

binary_struct! {
    pub struct PackMetaHeader {
        pub checksum: u32,
        pub count: u16,
        pub unknown0: u16,
        pub encrypt_info: PackEncryptInfo,
    }
}

binary_struct! {
    pub struct PackMetaChunk {
        pub id: u32,
        pub checksum: u32,
        pub size: u32,
    }
}

binary_struct! {
    pub struct PackMetaDirectory {
        pub name_checksum: u32,
        pub name_offset: i32,
        pub file_start_index: u32,
        pub file_count: u32,
    }
}

// Raw file entry as stored in the binary format.
// The `flags` byte encodes both compression (bits 0-3) and crypto (bits 4-7).
// `extension_index` (2.04+) picks the file's extension out of the PAMT's
// extension table; through 2.03 the byte was always 0 and names kept theirs.
binary_struct! {
    pub struct PackMetaFileRaw {
        pub name_offset: u32,
        pub chunk_offset: u32,
        pub compressed_size: u32,
        pub uncompressed_size: u32,
        pub chunk_id: u16,
        pub flags: u8,
        pub extension_index: u8,
    }
}

/// Decoded file entry with separated compression and crypto fields.
#[derive(Debug)]
pub struct PackMetaFile {
    pub name_offset: u32,
    pub chunk_offset: u32,
    pub compressed_size: u32,
    pub uncompressed_size: u32,
    pub chunk_id: u16,
    pub flags: u8,
    pub extension_index: u8,
    // Decoded from flags
    pub compression: Compression,
    pub crypto: CryptoType,
    pub is_partial: bool,
}

impl PackMetaFile {
    /// Decode the flags. A compression nibble of 5..=15 or a crypto nibble of
    /// 4..=15 is an error: reading it as "none" would turn format drift into
    /// garbage output instead of a failure.
    fn from_raw(raw: PackMetaFileRaw) -> io::Result<Self> {
        let raw_compression = raw.flags & 0x0F;
        let raw_crypto = raw.flags >> 4;
        if raw_compression > 4 || raw_crypto > 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown PAMT file flags {:#04x} (compression {raw_compression}, crypto {raw_crypto})", raw.flags),
            ));
        }

        let (compression, is_partial) = if raw_compression == 1 {
            (Compression::None, true)
        } else {
            (
                match raw_compression {
                    0 => Compression::None,
                    2 => Compression::Lz4,
                    3 => Compression::Zlib,
                    _ => Compression::QuickLz,
                },
                false,
            )
        };

        let crypto = match raw_crypto {
            0 => CryptoType::None,
            1 => CryptoType::Ice,
            2 => CryptoType::Aes,
            _ => CryptoType::ChaCha20,
        };

        Ok(PackMetaFile {
            name_offset: raw.name_offset,
            chunk_offset: raw.chunk_offset,
            compressed_size: raw.compressed_size,
            uncompressed_size: raw.uncompressed_size,
            chunk_id: raw.chunk_id,
            flags: raw.flags,
            extension_index: raw.extension_index,
            compression,
            crypto,
            is_partial,
        })
    }
}

// ── Resolved directory ─────────────────────────────────────────────────────

#[derive(Debug)]
pub struct ResolvedDirectory {
    pub path: String,
    pub raw: PackMetaDirectory,
    pub files: Vec<ResolvedFile>,
}

#[derive(Debug)]
pub struct ResolvedFile {
    pub name: String,
    pub file: PackMetaFile,
}

// ── Top-level PAMT ─────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct PackMeta {
    pub header: PackMetaHeader,
    pub chunks: Vec<PackMetaChunk>,
    pub directories: Vec<ResolvedDirectory>,
    /// Raw directory names trie buffer (for roundtrip).
    pub dir_names_buffer: Vec<u8>,
    /// Raw file names trie buffer (for roundtrip).
    pub file_names_buffer: Vec<u8>,
    /// Raw directory entries (for roundtrip ordering).
    pub raw_directories: Vec<PackMetaDirectory>,
    /// Raw file entries (for roundtrip ordering).
    pub raw_files: Vec<PackMetaFileRaw>,
    /// Raw extension table, NUL-separated with entry 0 the empty string
    /// (`"\0.xml\0.dds\0"`). `None` in a ≤ 2.03 PAMT, which has no such
    /// section and spells its tries with absolute parent offsets.
    pub extensions_buffer: Option<Vec<u8>>,
}

/// The entries of a PAMT extension table.
fn split_extensions(buffer: &[u8]) -> io::Result<Vec<&str>> {
    let Some(body) = buffer.strip_suffix(&[0]) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PAMT extension table is not NUL-terminated",
        ));
    };
    body.split(|&b| b == 0)
        .map(|e| std::str::from_utf8(e).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)))
        .collect()
}

impl PackMeta {
    /// Parse a PAMT from raw bytes.
    ///
    /// Always validates the post-header data using its own computed checksum.
    /// If `expected_crc` is provided (from the PAPGT entry), it also validates against that.
    pub fn parse(data: &[u8], expected_crc: Option<u32>) -> io::Result<Self> {
        let mut offset = 0;
        let header = PackMetaHeader::read_from(data, &mut offset)?;

        if header.unknown0 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "PackMetaHeader.unknown0 expected 0, got {}",
                    header.unknown0
                ),
            ));
        }

        // Everything after the header is checksummed
        let post_header_data = &data[offset..];

        // Validate against header's own checksum
        checksum::validate_checksum(post_header_data, header.checksum)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

        // If a PAPGT-provided CRC is given, validate against that too
        if let Some(expected) = expected_crc {
            checksum::validate_checksum(post_header_data, expected)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        }

        // Read chunks
        let mut chunks = Vec::with_capacity(header.count as usize);
        for _ in 0..header.count {
            chunks.push(PackMetaChunk::read_from(data, &mut offset)?);
        }

        // Read directory names trie buffer
        check_remaining(data, offset, 4)?;
        let dir_buf_len = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        check_remaining(data, offset, dir_buf_len)?;
        let dir_names_buffer = data[offset..offset + dir_buf_len].to_vec();
        offset += dir_buf_len;

        // Read file names trie buffer
        check_remaining(data, offset, 4)?;
        let file_buf_len =
            u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        check_remaining(data, offset, file_buf_len)?;
        let file_names_buffer = data[offset..offset + file_buf_len].to_vec();
        offset += file_buf_len;

        // Read directories
        check_remaining(data, offset, 4)?;
        let dir_count = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        // A count from the file can reserve at most what the remaining bytes
        // could hold (16 B per directory), not 64 GiB.
        let mut raw_directories = Vec::with_capacity(dir_count.min((data.len() - offset) / 16));
        for _ in 0..dir_count {
            raw_directories.push(PackMetaDirectory::read_from(data, &mut offset)?);
        }

        // Read files
        check_remaining(data, offset, 4)?;
        let file_count = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        let mut raw_files = Vec::with_capacity(file_count.min((data.len() - offset) / 20));
        for _ in 0..file_count {
            raw_files.push(PackMetaFileRaw::read_from(data, &mut offset)?);
        }

        // 2.04+: an extension table closes the file, and its presence is what
        // says the tries use relative parents.
        let extensions_buffer = if offset == data.len() {
            None
        } else {
            check_remaining(data, offset, 4)?;
            let len = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
            check_remaining(data, offset, len)?;
            let buffer = data[offset..offset + len].to_vec();
            offset += len;
            if offset != data.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} trailing bytes after the PAMT", data.len() - offset),
                ));
            }
            Some(buffer)
        };
        let extensions = match &extensions_buffer {
            Some(buffer) => split_extensions(buffer)?,
            None => vec![""],
        };
        let trie_encoding = if extensions_buffer.is_some() {
            TrieEncoding::RelativeParent
        } else {
            TrieEncoding::AbsoluteParent
        };

        // Resolve names
        let mut dir_trie = TrieStringBuffer::with_encoding(dir_names_buffer.clone(), trie_encoding);
        let mut file_trie =
            TrieStringBuffer::with_encoding(file_names_buffer.clone(), trie_encoding);

        let chunk_map: std::collections::HashMap<u32, &PackMetaChunk> =
            chunks.iter().map(|c| (c.id, c)).collect();

        let mut directories = Vec::with_capacity(raw_directories.len());
        for dir in &raw_directories {
            let dir_path = dir_trie.get_string(dir.name_offset)?;

            // Validate directory name checksum
            let computed = checksum::calculate_checksum(dir_path.as_bytes());
            if computed != dir.name_checksum {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Directory name checksum mismatch for '{}': expected {:#010x}, got {:#010x}",
                        dir_path, dir.name_checksum, computed
                    ),
                ));
            }

            let start = dir.file_start_index as usize;
            let end = start + dir.file_count as usize;
            if end > raw_files.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Directory '{}' file range {}..{} exceeds file count {}",
                        dir_path,
                        start,
                        end,
                        raw_files.len()
                    ),
                ));
            }

            let mut resolved_files = Vec::with_capacity(dir.file_count as usize);
            for raw_file in &raw_files[start..end] {
                let Some(extension) = extensions.get(raw_file.extension_index as usize) else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "PackMetaFile.extension_index {} exceeds the {} table entries",
                            raw_file.extension_index,
                            extensions.len()
                        ),
                    ));
                };

                if !chunk_map.contains_key(&(raw_file.chunk_id as u32)) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("File references unknown chunk_id {}", raw_file.chunk_id),
                    ));
                }

                let chunk = chunk_map[&(raw_file.chunk_id as u32)];
                // u64: a u32 sum can wrap in release builds.
                if u64::from(raw_file.chunk_offset) + u64::from(raw_file.compressed_size) > u64::from(chunk.size) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "File data exceeds chunk bounds: offset {} + size {} > chunk size {}",
                            raw_file.chunk_offset, raw_file.compressed_size, chunk.size
                        ),
                    ));
                }

                let file_name = file_trie.get_string(raw_file.name_offset as i32)? + extension;
                let file = PackMetaFile::from_raw(PackMetaFileRaw {
                    name_offset: raw_file.name_offset,
                    chunk_offset: raw_file.chunk_offset,
                    compressed_size: raw_file.compressed_size,
                    uncompressed_size: raw_file.uncompressed_size,
                    chunk_id: raw_file.chunk_id,
                    flags: raw_file.flags,
                    extension_index: raw_file.extension_index,
                })?;

                resolved_files.push(ResolvedFile {
                    name: file_name,
                    file,
                });
            }

            directories.push(ResolvedDirectory {
                path: dir_path,
                raw: PackMetaDirectory {
                    name_checksum: dir.name_checksum,
                    name_offset: dir.name_offset,
                    file_start_index: dir.file_start_index,
                    file_count: dir.file_count,
                },
                files: resolved_files,
            });
        }

        Ok(PackMeta {
            header,
            chunks,
            directories,
            dir_names_buffer,
            file_names_buffer,
            raw_directories,
            raw_files,
            extensions_buffer,
        })
    }

    /// Everything the header's checksum covers.
    fn post_header_bytes(&self) -> io::Result<Vec<u8>> {
        let mut post_header = Vec::new();

        // Chunks
        for chunk in &self.chunks {
            chunk.write_to(&mut post_header)?;
        }

        // Directory names buffer
        (self.dir_names_buffer.len() as u32).write_to(&mut post_header)?;
        post_header.write_all(&self.dir_names_buffer)?;

        // File names buffer
        (self.file_names_buffer.len() as u32).write_to(&mut post_header)?;
        post_header.write_all(&self.file_names_buffer)?;

        // Directories
        (self.raw_directories.len() as u32).write_to(&mut post_header)?;
        for dir in &self.raw_directories {
            dir.write_to(&mut post_header)?;
        }

        // Files
        (self.raw_files.len() as u32).write_to(&mut post_header)?;
        for file in &self.raw_files {
            file.write_to(&mut post_header)?;
        }

        // Extension table
        if let Some(extensions) = &self.extensions_buffer {
            (extensions.len() as u32).write_to(&mut post_header)?;
            post_header.write_all(extensions)?;
        }

        Ok(post_header)
    }

    /// Serialize back to bytes with the stored checksum (byte-exact
    /// roundtrip; the round-trip tests use it). Writers of edited data use
    /// [`Self::to_bytes_with_checksum`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let post_header = self.post_header_bytes()?;

        // Build full output
        let mut out = Vec::new();

        // The header keeps its stored checksum, which covers the bytes after
        // it; parse validates it, and a writer of edited data recomputes it.
        self.header.write_to(&mut out)?;
        out.write_all(&post_header)?;

        Ok(out)
    }

    /// Serialize to bytes with a freshly computed checksum.
    /// Use this when creating a new PAMT from scratch.
    pub fn to_bytes_with_checksum(&self) -> io::Result<Vec<u8>> {
        let post_header = self.post_header_bytes()?;

        let computed_checksum = checksum::calculate_checksum(&post_header);

        let mut out = Vec::new();
        let header = PackMetaHeader {
            checksum: computed_checksum,
            count: self.header.count,
            unknown0: self.header.unknown0,
            encrypt_info: PackEncryptInfo {
                unknown0: self.header.encrypt_info.unknown0,
                encrypt_info: self.header.encrypt_info.encrypt_info,
            },
        };
        header.write_to(&mut out)?;
        out.write_all(&post_header)?;

        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(flags: u8) -> PackMetaFileRaw {
        PackMetaFileRaw {
            name_offset: 0,
            chunk_offset: 0,
            compressed_size: 0,
            uncompressed_size: 0,
            chunk_id: 0,
            flags,
            extension_index: 0,
        }
    }

    /// Unknown compression / crypto nibbles are errors, not "none".
    #[test]
    fn unknown_file_flags_are_errors() {
        assert_eq!(PackMetaFile::from_raw(raw(0x32)).unwrap().crypto, CryptoType::ChaCha20);
        assert_eq!(PackMetaFile::from_raw(raw(0x32)).unwrap().compression, Compression::Lz4);
        assert!(PackMetaFile::from_raw(raw(0x05)).is_err(), "compression 5");
        assert!(PackMetaFile::from_raw(raw(0x40)).is_err(), "crypto 4");
    }

    /// The parts of a PAMT, written out field by field.
    struct Parts {
        unknown0: u16,
        chunks: Vec<[u32; 3]>,
        dir_trie: Vec<u8>,
        file_trie: Vec<u8>,
        /// Name checksum, name offset, first file, file count.
        dirs: Vec<(u32, i32, u32, u32)>,
        /// Name offset, chunk offset, packed size, size; chunk id, flags,
        /// extension index.
        files: Vec<([u32; 4], u16, u8, u8)>,
        extensions: Option<Vec<u8>>,
    }

    const KEY_INFO: [u8; 4] = [50, 2, 14, 97];

    fn with_header(unknown0: u16, chunk_count: u16, body: &[u8]) -> Vec<u8> {
        let mut out = checksum::calculate_checksum(body).to_le_bytes().to_vec();
        out.extend(chunk_count.to_le_bytes());
        out.extend(unknown0.to_le_bytes());
        out.extend(KEY_INFO);
        out.extend(body);
        out
    }

    impl Parts {
        fn body(&self) -> Vec<u8> {
            let counted = |b: &[u8]| [&(b.len() as u32).to_le_bytes(), b].concat();
            let mut out: Vec<u8> = self.chunks.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            out.extend(counted(&self.dir_trie));
            out.extend(counted(&self.file_trie));
            out.extend((self.dirs.len() as u32).to_le_bytes());
            for (sum, name, first, count) in &self.dirs {
                out.extend(sum.to_le_bytes());
                out.extend(name.to_le_bytes());
                out.extend(first.to_le_bytes());
                out.extend(count.to_le_bytes());
            }
            out.extend((self.files.len() as u32).to_le_bytes());
            for (words, chunk, flags, extension) in &self.files {
                out.extend(words.iter().flat_map(|v| v.to_le_bytes()));
                out.extend(chunk.to_le_bytes());
                out.extend([*flags, *extension]);
            }
            if let Some(e) = &self.extensions {
                out.extend(counted(e));
            }
            out
        }

        fn bytes(&self) -> Vec<u8> {
            with_header(self.unknown0, self.chunks.len() as u16, &self.body())
        }
    }

    /// Two chunks and two directories, `ui` with two files and `ui/map` with
    /// one, in the 2.04 layout: relative parents and an extension table.
    fn parts_204() -> Parts {
        Parts {
            unknown0: 0,
            chunks: vec![[0, 0xAAAA, 100], [7, 0xBBBB, 50]],
            dir_trie: b"\x00\x02ui\x04\x04/map".to_vec(),
            file_trie: b"\x00\x04icon\x06\x02_b\x00\x04tile".to_vec(),
            dirs: vec![
                (checksum::calculate_checksum(b"ui"), 0, 0, 2),
                (checksum::calculate_checksum(b"ui/map"), 4, 2, 1),
            ],
            files: vec![([0, 0, 40, 90], 0, 0x32, 1), ([6, 40, 60, 60], 0, 0x00, 0), ([10, 0, 50, 80], 7, 0x31, 2)],
            extensions: Some(b"\0.xml\0.dds\0".to_vec()),
        }
    }

    /// The same content in the layout through 2.03: absolute `i32` parents, and
    /// names that carry their extension.
    fn parts_203() -> Parts {
        let node = |parent: i32, text: &str| [&parent.to_le_bytes(), &[text.len() as u8][..], text.as_bytes()].concat();
        let mut p = parts_204();
        p.dir_trie = [node(-1, "ui"), node(0, "/map")].concat();
        p.dirs[1].1 = 7;
        p.file_trie = [node(-1, "icon"), node(0, ".xml"), node(0, "_b"), node(-1, "tile.dds")].concat();
        for (file, name) in p.files.iter_mut().zip([9, 18, 25]) {
            file.0[0] = name;
            file.3 = 0;
        }
        p.extensions = None;
        p
    }

    /// Both layouts resolve to the same directories and files, and write back
    /// byte for byte.
    #[test]
    fn both_layouts_resolve_names_and_round_trip() {
        for parts in [parts_204(), parts_203()] {
            let data = parts.bytes();
            let stored = u32::from_le_bytes(data[..4].try_into().unwrap());
            let pamt = PackMeta::parse(&data, Some(stored)).unwrap();
            assert_eq!(pamt.header.encrypt_info.unknown0, 50);
            assert_eq!(pamt.header.encrypt_info.encrypt_info, [2, 14, 97]);
            let names: Vec<_> = pamt
                .directories
                .iter()
                .map(|d| (d.path.as_str(), d.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>()))
                .collect();
            assert_eq!(names, [("ui", vec!["icon.xml", "icon_b"]), ("ui/map", vec!["tile.dds"])]);
            let tile = &pamt.directories[1].files[0].file;
            assert_eq!((tile.chunk_id, tile.chunk_offset, tile.compressed_size, tile.uncompressed_size), (7, 0, 50, 80));
            assert!(tile.is_partial);
            assert_eq!(pamt.extensions_buffer, parts.extensions);
            assert_eq!(pamt.to_bytes().unwrap(), data);
            assert_eq!(pamt.to_bytes_with_checksum().unwrap(), data);
        }
    }

    /// An edit makes the stored checksum stale; the checksumming writer covers
    /// the edited bytes and the result parses with the edit in it.
    #[test]
    fn edited_pamt_needs_the_checksumming_writer() {
        let mut pamt = PackMeta::parse(&parts_204().bytes(), None).unwrap();
        pamt.raw_files[0].uncompressed_size = 91;
        assert!(PackMeta::parse(&pamt.to_bytes().unwrap(), None).is_err());
        let edited = PackMeta::parse(&pamt.to_bytes_with_checksum().unwrap(), None).unwrap();
        assert_eq!(edited.directories[0].files[0].file.uncompressed_size, 91);
    }

    /// The low nibble names the compression (1 being partial compression) and
    /// the high one the cipher.
    #[test]
    fn file_flags_decode() {
        let compressions = [
            (Compression::None, false),
            (Compression::None, true),
            (Compression::Lz4, false),
            (Compression::Zlib, false),
            (Compression::QuickLz, false),
        ];
        let ciphers = [CryptoType::None, CryptoType::Ice, CryptoType::Aes, CryptoType::ChaCha20];
        for (c, (compression, partial)) in (0u8..).zip(compressions) {
            for (k, crypto) in (0u8..).zip(ciphers) {
                let f = PackMetaFile::from_raw(raw(k << 4 | c)).unwrap();
                assert_eq!((f.compression, f.is_partial, f.crypto), (compression, partial, crypto), "{:#04x}", f.flags);
            }
        }
    }

    /// Every check on a PAMT that is intact as far as its checksum goes, named
    /// by the message it gives.
    #[test]
    fn inconsistent_pamt_is_refused() {
        type Edit = fn(&mut Parts);
        let cases: [(&str, Edit); 11] = [
            ("unknown0 expected 0, got 3", |p| p.unknown0 = 3),
            ("checksum mismatch for 'ui/map'", |p| p.dirs[1].0 ^= 1),
            ("file range 2..4 exceeds file count 3", |p| p.dirs[1].3 = 2),
            ("extension_index 3 exceeds the 3 table entries", |p| p.files[0].3 = 3),
            ("unknown chunk_id 5", |p| p.files[2].1 = 5),
            ("offset 41 + size 60 > chunk size 100", |p| p.files[1].0[1] = 41),
            // The sum wraps to 59 in 32 bits.
            ("offset 4294967295 + size 60 > chunk size 100", |p| p.files[1].0[1] = u32::MAX),
            ("unknown PAMT file flags 0x05", |p| p.files[0].2 = 5),
            ("not NUL-terminated", |p| p.extensions = Some(b"\0.xml\0.dds".to_vec())),
            ("invalid utf-8", |p| p.extensions = Some(b"\0.x\xFF\0.dds\0".to_vec())),
            ("trie offset 99 out of bounds", |p| p.dirs[0].1 = 99),
        ];
        for (needle, edit) in cases {
            let mut parts = parts_204();
            edit(&mut parts);
            let err = PackMeta::parse(&parts.bytes(), None).unwrap_err();
            assert!(err.to_string().contains(needle), "{err} should mention {needle:?}");
        }

        let mut long = parts_204().body();
        long.extend([0, 0]);
        let err = PackMeta::parse(&with_header(0, 2, &long), None).unwrap_err();
        assert!(err.to_string().contains("2 trailing bytes"), "{err}");
    }

    /// The body must match the header's checksum, and the PAPGT's when the
    /// caller has one.
    #[test]
    fn checksums_are_verified() {
        let mut data = parts_204().bytes();
        let stored = u32::from_le_bytes(data[..4].try_into().unwrap());
        let err = PackMeta::parse(&data, Some(stored ^ 1)).unwrap_err();
        assert!(err.to_string().contains("Checksum mismatch"), "{err}");
        *data.last_mut().unwrap() ^= 1;
        let err = PackMeta::parse(&data, None).unwrap_err();
        assert!(err.to_string().contains("Checksum mismatch"), "{err}");
    }

    /// A body cut at any length is an error even when its checksum is right.
    #[test]
    fn truncated_pamt_is_an_error_at_every_length() {
        for parts in [parts_204(), parts_203()] {
            let body = parts.body();
            for cut in 0..body.len() {
                assert!(PackMeta::parse(&with_header(0, 2, &body[..cut]), None).is_err(), "cut at {cut}");
            }
            let data = parts.bytes();
            for cut in 0..12 {
                assert!(PackMeta::parse(&data[..cut], None).is_err(), "header cut at {cut}");
            }
        }
    }
}
