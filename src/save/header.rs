//! `.save` file header (128 bytes).
//!
//! The header is parsed and serialized as a raw 128-byte buffer with typed
//! accessors. This preserves the unknown padding regions byte-perfectly,
//! which is required for round-trip even when none of the editable fields
//! change.

use std::io::{self, Write};

use crate::binary::{BinaryRead, BinaryWrite};

pub const HEADER_SIZE: usize = 0x80;

pub const MAGIC_OFFSET: usize = 0x00;
pub const VERSION_OFFSET: usize = 0x04;
pub const FLAGS_OFFSET: usize = 0x06;
pub const UNCOMP_SIZE_OFFSET: usize = 0x12;
pub const PAYLOAD_SIZE_OFFSET: usize = 0x16;
pub const NONCE_OFFSET: usize = 0x1A;
pub const HMAC_OFFSET: usize = 0x2A;
pub const PAYLOAD_OFFSET: usize = 0x80;

pub const MAGIC: &[u8; 4] = b"SAVE";

pub const NONCE_LEN: usize = 16;
pub const HMAC_LEN: usize = 32;

/// 128-byte `.save` header. Holds the raw bytes for round-trip and exposes
/// the dynamic fields via typed accessors.
#[derive(Debug, Clone)]
pub struct SaveHeader {
    raw: [u8; HEADER_SIZE],
}

impl SaveHeader {
    /// Construct from raw bytes; validates magic but not HMAC.
    pub fn from_bytes(bytes: [u8; HEADER_SIZE]) -> io::Result<Self> {
        if &bytes[MAGIC_OFFSET..MAGIC_OFFSET + 4] != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad magic: expected 'SAVE'",
            ));
        }
        Ok(Self { raw: bytes })
    }

    pub fn as_bytes(&self) -> &[u8; HEADER_SIZE] {
        &self.raw
    }

    pub fn version(&self) -> u16 {
        u16::from_le_bytes(self.raw[VERSION_OFFSET..VERSION_OFFSET + 2].try_into().unwrap())
    }

    pub fn flags(&self) -> u16 {
        u16::from_le_bytes(self.raw[FLAGS_OFFSET..FLAGS_OFFSET + 2].try_into().unwrap())
    }

    pub fn uncompressed_size(&self) -> u32 {
        u32::from_le_bytes(
            self.raw[UNCOMP_SIZE_OFFSET..UNCOMP_SIZE_OFFSET + 4]
                .try_into()
                .unwrap(),
        )
    }

    pub fn payload_size(&self) -> u32 {
        u32::from_le_bytes(
            self.raw[PAYLOAD_SIZE_OFFSET..PAYLOAD_SIZE_OFFSET + 4]
                .try_into()
                .unwrap(),
        )
    }

    pub fn nonce(&self) -> [u8; NONCE_LEN] {
        self.raw[NONCE_OFFSET..NONCE_OFFSET + NONCE_LEN]
            .try_into()
            .unwrap()
    }

    pub fn hmac(&self) -> [u8; HMAC_LEN] {
        self.raw[HMAC_OFFSET..HMAC_OFFSET + HMAC_LEN]
            .try_into()
            .unwrap()
    }

    pub fn set_uncompressed_size(&mut self, v: u32) {
        self.raw[UNCOMP_SIZE_OFFSET..UNCOMP_SIZE_OFFSET + 4].copy_from_slice(&v.to_le_bytes());
    }

    pub fn set_payload_size(&mut self, v: u32) {
        self.raw[PAYLOAD_SIZE_OFFSET..PAYLOAD_SIZE_OFFSET + 4].copy_from_slice(&v.to_le_bytes());
    }

    pub fn set_nonce(&mut self, v: [u8; NONCE_LEN]) {
        self.raw[NONCE_OFFSET..NONCE_OFFSET + NONCE_LEN].copy_from_slice(&v);
    }

    pub fn set_hmac(&mut self, v: [u8; HMAC_LEN]) {
        self.raw[HMAC_OFFSET..HMAC_OFFSET + HMAC_LEN].copy_from_slice(&v);
    }
}

impl<'a> BinaryRead<'a> for SaveHeader {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        if data.len() < *offset + HEADER_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "not enough bytes for save header",
            ));
        }
        let buf: [u8; HEADER_SIZE] = data[*offset..*offset + HEADER_SIZE]
            .try_into()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "header slice length"))?;
        *offset += HEADER_SIZE;
        Self::from_bytes(buf)
    }
}

impl BinaryWrite for SaveHeader {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        w.write_all(&self.raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header whose every byte after the magic is distinct from its
    /// neighbours, so a field read from the wrong place shows.
    fn numbered() -> [u8; HEADER_SIZE] {
        let mut raw: [u8; HEADER_SIZE] = std::array::from_fn(|i| i as u8);
        raw[..4].copy_from_slice(MAGIC);
        raw
    }

    #[test]
    fn fields_read_from_their_documented_offsets() {
        let h = SaveHeader::from_bytes(numbered()).unwrap();
        assert_eq!((h.version(), h.flags()), (0x0504, 0x0706));
        assert_eq!((h.uncompressed_size(), h.payload_size()), (0x1514_1312, 0x1918_1716));
        assert_eq!(h.nonce(), std::array::from_fn(|i| 0x1A + i as u8));
        assert_eq!(h.hmac(), std::array::from_fn(|i| 0x2A + i as u8));
    }

    /// The setters touch their own bytes only; the unknown regions stay.
    #[test]
    fn setters_leave_the_unknown_regions_alone() {
        let mut h = SaveHeader::from_bytes(numbered()).unwrap();
        h.set_uncompressed_size(0xA1A2_A3A4);
        h.set_payload_size(0xB1B2_B3B4);
        h.set_nonce([0xCC; NONCE_LEN]);
        h.set_hmac([0xDD; HMAC_LEN]);
        let mut expected = numbered();
        expected[0x12..0x16].copy_from_slice(&[0xA4, 0xA3, 0xA2, 0xA1]);
        expected[0x16..0x1A].copy_from_slice(&[0xB4, 0xB3, 0xB2, 0xB1]);
        expected[0x1A..0x2A].fill(0xCC);
        expected[0x2A..0x4A].fill(0xDD);
        assert_eq!(h.as_bytes(), &expected);
    }

    #[test]
    fn read_advances_past_the_header_and_write_restores_it() {
        let data = [&[9, 9][..], &numbered(), &[8]].concat();
        let mut offset = 2;
        let h = SaveHeader::read_from(&data, &mut offset).unwrap();
        assert_eq!(offset, 2 + HEADER_SIZE);
        let mut out = Vec::new();
        h.write_to(&mut out).unwrap();
        assert_eq!(out, numbered());

        let mut offset = 4;
        let err = SaveHeader::read_from(&data, &mut offset).unwrap_err();
        assert_eq!((err.kind(), offset), (io::ErrorKind::UnexpectedEof, 4));
    }

    #[test]
    fn wrong_magic_is_refused() {
        let mut raw = numbered();
        raw[3] = b'X';
        assert_eq!(SaveHeader::from_bytes(raw).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
