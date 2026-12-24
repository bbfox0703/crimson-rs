use std::io;

use chacha20_crate::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};

use super::checksum;

/// Hardcoded base key for pack entry encryption.
const PACK_ENTRY_BASE_KEY: [u8; 32] = [
    0x0E, 0x0F, 0x0C, 0x0D, 0x04, 0x05, 0x06, 0x07, 0x02, 0x03, 0x00, 0x01, 0x08, 0x09, 0x0A, 0x0B,
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
];

/// Decrypt a pack entry using ChaCha20.
///
/// - `data`: the encrypted file data
/// - `group_encrypt_info`: 3-byte encryption info from the PAMT header
/// - `entry_path`: full virtual path of the file (e.g., "path/to/file.ext")
///
/// The nonce is derived from the filename (after the last '/') checksum,
/// and the key is derived by XOR-ing the base key with the nonce and
/// the XOR of the 3 encrypt_info bytes.
///
/// Errors when the 32-bit block counter, which starts at the filename's hash,
/// would pass 2^32 inside `data`: how the game handles that boundary is not
/// known.
pub fn decrypt_pack_entry(data: &[u8], group_encrypt_info: &[u8; 3], entry_path: &str) -> io::Result<Vec<u8>> {
    let filename = entry_path.rsplit('/').next().unwrap_or(entry_path);
    let counter = checksum::calculate_checksum(filename.as_bytes());

    // Build 16-byte nonce: counter repeated 4 times
    let counter_bytes = counter.to_le_bytes();
    let mut nonce_16 = [0u8; 16];
    for i in 0..4 {
        nonce_16[i * 4..(i + 1) * 4].copy_from_slice(&counter_bytes);
    }

    // Derive key
    let k = group_encrypt_info[0] ^ group_encrypt_info[1] ^ group_encrypt_info[2];
    let mut key = PACK_ENTRY_BASE_KEY;
    for i in 0..32 {
        key[i] ^= nonce_16[i % 16] ^ k;
    }

    // Python's ChaCha20 nonce is 16 bytes: first 4 = counter (LE), last 12 = nonce
    let initial_counter = u32::from_le_bytes(nonce_16[0..4].try_into().unwrap());
    let nonce: [u8; 12] = nonce_16[4..16].try_into().unwrap();

    let mut cipher = chacha20_crate::ChaCha20::new(&key.into(), &nonce.into());
    // Seek to the initial counter position (each block is 64 bytes)
    cipher.seek(initial_counter as u64 * 64);

    if u64::from(initial_counter) + (data.len() as u64).div_ceil(64) > 1 << 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ChaCha20 32-bit block counter would pass 2^32 within this data",
        ));
    }
    let mut output = data.to_vec();
    // The crate's checked call also refuses the block numbered 2^32 - 1, which
    // needs no wrap; the check above is the exact limit.
    cipher.unchecked_apply_keystream(&mut output);
    Ok(output)
}

/// Encrypt a pack entry using ChaCha20 (same operation as decrypt for a stream cipher).
pub fn encrypt_pack_entry(data: &[u8], group_encrypt_info: &[u8; 3], entry_path: &str) -> io::Result<Vec<u8>> {
    decrypt_pack_entry(data, group_encrypt_info, entry_path)
}

#[cfg(test)]
mod tests {
    /// Regression vector for the pack-entry cipher (key derivation from the
    /// group's encrypt_info and the filename hash, then ChaCha20). It pins
    /// the output that extraction from the live install agrees with; any
    /// change to the derivation breaks it.
    #[test]
    fn pack_entry_known_answer() {
        let out = super::decrypt_pack_entry(b"crimson-rs chacha20 kat", &[2, 14, 97], "gamedata/ui/icon.dds").unwrap();
        assert_eq!(
            out,
            [
                0x40, 0xe0, 0xcd, 0x2b, 0x1b, 0x83, 0xf3, 0x72, 0x25, 0x6e, 0xc7, 0x7d, 0x6d, 0x5e, 0x91, 0x44, 0x7c, 0x72,
                0x65, 0xbb, 0x40, 0x2b, 0xa9,
            ]
        );
        // Encryption is the same operation: it round-trips.
        let back = super::encrypt_pack_entry(&out, &[2, 14, 97], "gamedata/ui/icon.dds").unwrap();
        assert_eq!(back, b"crimson-rs chacha20 kat");
        // Only the filename after the last '/' feeds the nonce.
        assert_eq!(super::decrypt_pack_entry(b"crimson-rs chacha20 kat", &[2, 14, 97], "other/icon.dds").unwrap(), out);
    }

    /// The filename's hash is the first block's counter, and this name hashes
    /// to 5 below 2^32. Data that stays clear of the wrap is processed; data
    /// that would run past it is an error, not a panic inside the cipher.
    #[test]
    fn data_past_the_block_counter_is_an_error() {
        let path = "data/file8443640.dat";
        assert_eq!(crate::crypto::checksum::calculate_checksum(b"file8443640.dat"), 0xFFFF_FFFB);
        let four_blocks = vec![0x5A; 4 * 64];
        let out = super::encrypt_pack_entry(&four_blocks, &[0, 0, 0], path).unwrap();
        assert_ne!(out, four_blocks);
        assert_eq!(super::decrypt_pack_entry(&out, &[0, 0, 0], path).unwrap(), four_blocks);
        // The fifth block has the last counter value; its bytes come from
        // OpenSSL's ChaCha20 with the same key and nonce.
        let five = super::encrypt_pack_entry(&[0x5A; 5 * 64], &[0, 0, 0], path).unwrap();
        assert_eq!(five[..4 * 64], out);
        assert_eq!(
            five[4 * 64..],
            [
                0x92, 0xaa, 0x3a, 0xbd, 0x0c, 0x1a, 0x96, 0x24, 0xf9, 0x22, 0xc4, 0x1e, 0xce, 0x6f, 0x05, 0xc9,
                0x16, 0xd0, 0x8d, 0x76, 0xfa, 0x1b, 0x54, 0xa9, 0x68, 0xb6, 0xc6, 0x44, 0xc4, 0xfb, 0x23, 0x8c,
                0x06, 0x10, 0x49, 0xd4, 0x24, 0xa2, 0x17, 0xb8, 0x25, 0xad, 0x85, 0xa0, 0xe7, 0xb6, 0xb3, 0xe9,
                0x4c, 0x8a, 0x0c, 0x31, 0xe5, 0x02, 0xd5, 0x50, 0x94, 0x3a, 0x3f, 0x22, 0x32, 0xc0, 0xf4, 0xec,
            ]
        );
        assert_eq!(super::decrypt_pack_entry(&five[..4 * 64 + 1], &[0, 0, 0], path).unwrap(), [0x5A; 4 * 64 + 1]);
        let err = super::decrypt_pack_entry(&[0x5A; 5 * 64 + 1], &[0, 0, 0], path).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
    }
}
