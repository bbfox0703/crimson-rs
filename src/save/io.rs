//! Top-level save read / write: decrypt + decompress on load,
//! compress + encrypt + reseal on write.

use std::fmt;
use std::io;

use super::crypto::{chacha20_xor, derive_key, hmac_sha256, verify_hmac};
use super::header::{HEADER_SIZE, NONCE_LEN, PAYLOAD_OFFSET, SaveHeader};

/// A parsed save file.
///
/// `header` is the 128-byte file header (preserved byte-perfectly except
/// for the dynamic fields). `body` is the decompressed payload — this is
/// the editable, format-specific blob that the higher-level parser reads.
#[derive(Debug, Clone)]
pub struct Save {
    pub header: SaveHeader,
    pub body: Vec<u8>,
    /// Result of HMAC verification at load time. The body is still returned
    /// even if `hmac_ok` is `false`, matching the behavior of the original
    /// Python loader (which raises a warning rather than failing).
    pub hmac_ok: bool,
}

/// Errors specific to save loading / saving.
#[derive(Debug)]
pub enum SaveError {
    Io(io::Error),
    /// File is too small to hold the header.
    TooSmall { len: usize, need: usize },
    /// Magic at offset 0 is not `b"SAVE"`.
    BadMagic([u8; 4]),
    /// `payload_size` field points past the end of the file.
    PayloadOutOfRange { offset: usize, size: u32, file_len: usize },
    /// `version` field in the header isn't one we know how to key.
    UnsupportedVersion(u16),
    /// LZ4 decompressed length didn't match the header's `uncomp_size`.
    DecompressSizeMismatch { expected: u32, actual: usize },
    /// LZ4 reported a decode error.
    Lz4(lz4_flex::block::DecompressError),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Io(e) => write!(f, "io error: {e}"),
            SaveError::TooSmall { len, need } => {
                write!(f, "file too small: {len} bytes, need at least {need}")
            }
            SaveError::BadMagic(m) => write!(f, "bad magic: {m:?}"),
            SaveError::PayloadOutOfRange { offset, size, file_len } => write!(
                f,
                "payload [{offset}..{}] exceeds file size {file_len}",
                offset + *size as usize
            ),
            SaveError::UnsupportedVersion(v) => write!(f, "unsupported save version: {v}"),
            SaveError::DecompressSizeMismatch { expected, actual } => write!(
                f,
                "lz4 decompressed {actual} bytes, header claims {expected}"
            ),
            SaveError::Lz4(e) => write!(f, "lz4 decompress error: {e}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<io::Error> for SaveError {
    fn from(value: io::Error) -> Self {
        SaveError::Io(value)
    }
}

impl Save {
    /// Parse a save from the full file bytes.
    ///
    /// Returns the decoded body even when HMAC verification fails (see
    /// [`Save::hmac_ok`]). Returns an error only for structural issues.
    pub fn parse(file_bytes: &[u8]) -> Result<Self, SaveError> {
        if file_bytes.len() < HEADER_SIZE {
            return Err(SaveError::TooSmall {
                len: file_bytes.len(),
                need: HEADER_SIZE,
            });
        }
        if &file_bytes[0..4] != b"SAVE" {
            return Err(SaveError::BadMagic([
                file_bytes[0],
                file_bytes[1],
                file_bytes[2],
                file_bytes[3],
            ]));
        }

        let mut hdr_buf = [0u8; HEADER_SIZE];
        hdr_buf.copy_from_slice(&file_bytes[..HEADER_SIZE]);
        let header = SaveHeader::from_bytes(hdr_buf).map_err(SaveError::Io)?;

        let version = header.version();
        let key = derive_key(version).ok_or(SaveError::UnsupportedVersion(version))?;

        let payload_size = header.payload_size() as usize;
        let payload_end = PAYLOAD_OFFSET
            .checked_add(payload_size)
            .ok_or(SaveError::PayloadOutOfRange {
                offset: PAYLOAD_OFFSET,
                size: header.payload_size(),
                file_len: file_bytes.len(),
            })?;
        if payload_end > file_bytes.len() {
            return Err(SaveError::PayloadOutOfRange {
                offset: PAYLOAD_OFFSET,
                size: header.payload_size(),
                file_len: file_bytes.len(),
            });
        }

        let nonce = header.nonce();
        let stored_hmac = header.hmac();

        // ChaCha20 decrypt in place. After this `compressed` holds the
        // post-decryption (pre-decompression) blob.
        let mut compressed = file_bytes[PAYLOAD_OFFSET..payload_end].to_vec();
        chacha20_xor(&mut compressed, &key, &nonce)?;

        let hmac_ok = verify_hmac(&key, &compressed, &stored_hmac);

        let uncomp_size = header.uncompressed_size() as usize;
        // The header's size is untrusted: lz4_flex zero-fills that many bytes
        // before decoding, so refuse a size the payload cannot expand to.
        if uncomp_size > crate::binary::paz::lz4_max_output(compressed.len()) {
            return Err(SaveError::DecompressSizeMismatch {
                expected: header.uncompressed_size(),
                actual: 0,
            });
        }
        let body = lz4_flex::block::decompress(&compressed, uncomp_size)
            .map_err(SaveError::Lz4)?;

        if body.len() != uncomp_size {
            return Err(SaveError::DecompressSizeMismatch {
                expected: header.uncompressed_size(),
                actual: body.len(),
            });
        }

        Ok(Save { header, body, hmac_ok })
    }

    /// Serialize the save back to bytes, using the supplied nonce.
    ///
    /// Re-runs LZ4 compression on `self.body`, computes a fresh HMAC and
    /// nonce-derived ciphertext, and updates the header's `uncomp_size`,
    /// `payload_size`, `nonce`, and `hmac` fields. All other header bytes
    /// (magic, version, flags, the two padding regions) are preserved
    /// from the in-memory header.
    ///
    /// Pass the original header's `nonce()` to keep the nonce. The file
    /// still differs from the game's, because lz4_flex compresses
    /// differently, but it decodes back to the same body.
    pub fn write_with_nonce(&self, nonce: [u8; NONCE_LEN]) -> Result<Vec<u8>, SaveError> {
        let key = derive_key(self.header.version())
            .ok_or(SaveError::UnsupportedVersion(self.header.version()))?;

        // LZ4 block compression with lz4_flex's standard compressor (no
        // size prefix). Its output differs from the game's compressor;
        // only the decompressed body is the same.
        let compressed = lz4_flex::block::compress(&self.body);

        let tag = hmac_sha256(&key, &compressed);
        let mut encrypted = compressed.clone();
        chacha20_xor(&mut encrypted, &key, &nonce)?;

        let mut header = self.header.clone();
        header.set_uncompressed_size(self.body.len() as u32);
        header.set_payload_size(compressed.len() as u32);
        header.set_nonce(nonce);
        header.set_hmac(tag);

        let mut out = Vec::with_capacity(HEADER_SIZE + encrypted.len());
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(&encrypted);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_synthetic::save_file;

    /// Long enough that LZ4 finds matches, so a wrong size is not hidden by
    /// an all-literal block.
    fn sample_body() -> Vec<u8> {
        (0..600u32).map(|i| (i / 7) as u8).collect()
    }

    /// The parsed error and its message for `file` after `edit`.
    fn error_of(edit: impl FnOnce(&mut Vec<u8>)) -> (SaveError, String) {
        let mut file = save_file(&sample_body());
        edit(&mut file);
        let e = Save::parse(&file).unwrap_err();
        let text = e.to_string();
        (e, text)
    }

    #[test]
    fn structural_errors_name_what_is_wrong() {
        let (e, text) = error_of(|f| f.truncate(127));
        assert!(matches!(e, SaveError::TooSmall { len: 127, need: 128 }), "{e:?}");
        assert_eq!(text, "file too small: 127 bytes, need at least 128");

        let (e, text) = error_of(|f| f[..4].copy_from_slice(b"SAVX"));
        assert!(matches!(e, SaveError::BadMagic([b'S', b'A', b'V', b'X'])), "{e:?}");
        assert!(text.starts_with("bad magic"), "{text}");

        let (e, text) = error_of(|f| f[4] = 3);
        assert!(matches!(e, SaveError::UnsupportedVersion(3)), "{e:?}");
        assert_eq!(text, "unsupported save version: 3");

        let len = save_file(&sample_body()).len();
        let (e, text) = error_of(|f| f.truncate(len - 1));
        assert!(
            matches!(e, SaveError::PayloadOutOfRange { offset: 128, size, file_len }
                if size as usize == len - 128 && file_len == len - 1),
            "{e:?}"
        );
        assert_eq!(text, format!("payload [128..{len}] exceeds file size {}", len - 1));
    }

    /// The header's uncompressed size is checked against what the payload can
    /// expand to before anything is allocated, and against what it did expand
    /// to afterwards.
    #[test]
    fn wrong_uncompressed_size_is_refused() {
        let set = |v: u32| move |f: &mut Vec<u8>| f[0x12..0x16].copy_from_slice(&v.to_le_bytes());
        let (e, _) = error_of(set(u32::MAX));
        assert!(matches!(e, SaveError::DecompressSizeMismatch { expected: u32::MAX, actual: 0 }), "{e:?}");

        let (e, text) = error_of(set(601));
        assert!(matches!(e, SaveError::DecompressSizeMismatch { expected: 601, actual: 600 }), "{e:?}");
        assert_eq!(text, "lz4 decompressed 600 bytes, header claims 601");

        let (e, text) = error_of(set(599));
        assert!(matches!(e, SaveError::Lz4(_)), "{e:?}");
        assert!(text.starts_with("lz4 decompress error"), "{text}");
    }

    /// A nonce whose block counter overflows inside the payload surfaces as
    /// the io error, on read and on write.
    #[test]
    fn counter_overflow_is_an_io_error() {
        let (e, text) = error_of(|f| f[0x1A..0x1E].fill(0xFF));
        assert!(matches!(e, SaveError::Io(_)), "{e:?}");
        assert!(text.starts_with("io error: ") && text.contains("block counter"), "{text}");

        let save = Save::parse(&save_file(&sample_body())).unwrap();
        assert!(matches!(save.write_with_nonce([0xFF; 16]), Err(SaveError::Io(_))));
    }

    /// Damage the decompressor does not notice still yields the body, with
    /// the HMAC reported as bad.
    #[test]
    fn hmac_mismatch_still_returns_the_body() {
        let mut file = save_file(&sample_body());
        file[0x2A] ^= 1;
        let save = Save::parse(&file).unwrap();
        assert!(!save.hmac_ok);
        assert_eq!(save.body, sample_body());
        // Writing it again seals it with a good one.
        let resealed = Save::parse(&save.write_with_nonce(save.header.nonce()).unwrap()).unwrap();
        assert!(resealed.hmac_ok);
    }

    /// Writing replaces the sizes, nonce and HMAC and keeps every other header
    /// byte; both known versions read back under their own key.
    #[test]
    fn write_keeps_the_unknown_header_bytes() {
        for version in [1u16, 2] {
            let mut raw = [0x3Cu8; HEADER_SIZE];
            raw[..4].copy_from_slice(b"SAVE");
            raw[4..6].copy_from_slice(&version.to_le_bytes());
            let save =
                Save { header: SaveHeader::from_bytes(raw).unwrap(), body: sample_body(), hmac_ok: true };
            let file = save.write_with_nonce([5; 16]).unwrap();
            assert_eq!((&file[..0x12], &file[0x4A..0x80]), (&raw[..0x12], &raw[0x4A..0x80]));
            let back = Save::parse(&file).unwrap();
            assert!(back.hmac_ok);
            assert_eq!(back.body, sample_body());
            assert_eq!((back.header.nonce(), back.header.uncompressed_size()), ([5; 16], 600));
            assert_eq!(back.header.payload_size() as usize, file.len() - HEADER_SIZE);

            // The other version's key does not open it.
            let mut other = file.clone();
            other[4..6].copy_from_slice(&(3 - version).to_le_bytes());
            assert!(Save::parse(&other).map_or(true, |s| !s.hmac_ok));
        }
        let mut raw = [0u8; HEADER_SIZE];
        raw[..4].copy_from_slice(b"SAVE");
        let save = Save { header: SaveHeader::from_bytes(raw).unwrap(), body: vec![], hmac_ok: true };
        assert!(matches!(save.write_with_nonce([0; 16]), Err(SaveError::UnsupportedVersion(0))));
    }
}
