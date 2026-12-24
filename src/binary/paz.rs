use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::pamt::*;
use super::trie::{MAX_TRIE_STRING, build_trie_buffer};
use crate::crypto::chacha20;
use crate::crypto::checksum;

// ── Compression ───────────────────────────────────────────────────────────

pub fn compress(data: &[u8], compression: Compression) -> io::Result<Vec<u8>> {
    match compression {
        Compression::None => Ok(data.to_vec()),
        Compression::Lz4 => Ok(lz4_flex::block::compress(data)),
        Compression::Zlib => {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(data)?;
            encoder.finish()
        }
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("compression {:?} not supported for creation", compression),
        )),
    }
}

/// Largest output an LZ4 block of `input_len` bytes can decode to. A
/// sequence of 1 token byte plus up to 254 length bytes encodes at most
/// 255 bytes per input byte, plus the trailing literals.
pub(crate) fn lz4_max_output(input_len: usize) -> usize {
    input_len.saturating_mul(255).saturating_add(64)
}

/// Largest output a zlib stream of `input_len` bytes can inflate to
/// (deflate's maximum ratio is about 1032:1).
fn zlib_max_output(input_len: usize) -> usize {
    input_len.saturating_mul(1032).saturating_add(64)
}

/// Decompress `data` to exactly `uncompressed_size` bytes. The size comes
/// from the PAMT, an untrusted file, so it is checked before anything is
/// allocated (a size the input cannot possibly expand to is an error, not a
/// multi-GB allocation that aborts the process) and the output must match it
/// exactly; a short or long stream is an error.
pub fn decompress(
    data: &[u8],
    compression: Compression,
    uncompressed_size: usize,
) -> io::Result<Vec<u8>> {
    let size_error = |what: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{compression:?}: {what} (declared {uncompressed_size} bytes, input {} bytes)", data.len()),
        )
    };
    let out = match compression {
        Compression::None => data.to_vec(),
        Compression::Lz4 => {
            if uncompressed_size > lz4_max_output(data.len()) {
                return Err(size_error("declared size is more than LZ4 can expand to"));
            }
            lz4_flex::block::decompress(data, uncompressed_size)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        }
        Compression::Zlib => {
            use std::io::Read;
            if uncompressed_size > zlib_max_output(data.len()) {
                return Err(size_error("declared size is more than zlib can expand to"));
            }
            // One byte past the declared size tells an over-long stream apart
            // without inflating a decompression bomb to the end.
            let mut decoder = flate2::read::ZlibDecoder::new(data).take(uncompressed_size as u64 + 1);
            let mut out = Vec::with_capacity(uncompressed_size);
            decoder.read_to_end(&mut out)?;
            out
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("decompression {:?} not supported", compression),
            ));
        }
    };
    if out.len() != uncompressed_size {
        return Err(size_error(&format!("produced {} bytes", out.len())));
    }
    Ok(out)
}

/// Partial-compression scheme used by Pearl Abyss PAZ archives when
/// `raw_compression == 1`. The on-disk payload is one of:
///
/// 1. **Identity** — when LZ4 yielded no gain, the engine stores the file
///    verbatim and sets `compressed_size == uncompressed_size`. The
///    bytes ARE the file; no decoder needed.
/// 2. **Header + LZ4(prefix dict)** — the first `PARTIAL_HEADER_BYTES`
///    (128) bytes are stored verbatim, then the remainder is one LZ4
///    block. The decoder uses those 128 bytes as a prefix dictionary
///    so back-references can reach into the header. Covers the item
///    icons under `0012/ui/texture/icon/`.
/// 3. **DDS per-mip table** — for DDS textures the engine can encode
///    each mip level independently. The on-disk size of mip *i* is
///    stored as a u32 in the DDS reserved area at `0x20 + 4*i` (11
///    slots, mips 0..10). A non-zero slot smaller than that mip's raw
///    size means LZ4-compressed; equal means raw; `0` means "all
///    remaining mips are stored raw, sequentially". Covers the
///    worldmap SDF tiles and large diffuse textures the simpler rule
///    misses. Strategy + offsets reverse-engineered by NattKh in the
///    CrimsonForge modding tool — see `core/compression_engine.py`
///    `_decompress_type1_dds_per_mip_sizes`.
///
/// **Not handled**: the PAR-container layout used by `.pam` /
/// `.pamlod` / `.pac` mesh assets in 0009/0015 (per-section LZ4 blocks
/// indexed by an 8-slot table at offset 0x10). Those return an
/// `InvalidData` error here so the caller can distinguish them from
/// outright PAZ corruption.
const PARTIAL_HEADER_BYTES: usize = 128;
/// Largest DDS side the per-mip decoder accepts (Direct3D's limit is 16,384).
const MAX_DDS_DIMENSION: usize = 32_768;
/// Most mip levels it accepts (a 32,768 px side needs 16).
const MAX_DDS_MIPS: usize = 32;

pub(crate) fn decompress_partial(
    decrypted: &[u8],
    uncompressed_size: usize,
) -> io::Result<Vec<u8>> {
    if decrypted.len() == uncompressed_size {
        // Identity case — the engine declined LZ4 because the file
        // doesn't compress (already-block-compressed BC formats, etc.).
        return Ok(decrypted.to_vec());
    }
    if decrypted.len() <= PARTIAL_HEADER_BYTES
        || uncompressed_size <= PARTIAL_HEADER_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "partial PAZ entry too short for header({})+lz4: decrypted={} u_size={}",
                PARTIAL_HEADER_BYTES,
                decrypted.len(),
                uncompressed_size,
            ),
        ));
    }

    // Every strategy below decodes LZ4, which cannot expand past
    // `lz4_max_output`; refuse a declared size beyond that before any
    // strategy allocates it.
    if uncompressed_size > lz4_max_output(decrypted.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "partial PAZ entry declares {uncompressed_size} bytes, more than {} input bytes can expand to",
                decrypted.len()
            ),
        ));
    }

    // Strategy 2 — header(128) + LZ4(rest) with the header as a prefix
    // dictionary. Cheap to try first because no DDS parsing is required.
    if let Some(out) = try_partial_header_lz4(decrypted, uncompressed_size) {
        return Ok(out);
    }
    // Strategy 3 — DDS-only per-mip layout.
    if let Some(out) = try_partial_dds_per_mip(decrypted, uncompressed_size) {
        return Ok(out);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "partial PAZ entry uses an unrecognised layout (decrypted={}, u_size={})",
            decrypted.len(),
            uncompressed_size
        ),
    ))
}

fn try_partial_header_lz4(decrypted: &[u8], uncompressed_size: usize) -> Option<Vec<u8>> {
    let dict = &decrypted[..PARTIAL_HEADER_BYTES];
    let body = lz4_flex::block::decompress_with_dict(
        &decrypted[PARTIAL_HEADER_BYTES..],
        uncompressed_size - PARTIAL_HEADER_BYTES,
        dict,
    )
    .ok()?;
    if body.len() + PARTIAL_HEADER_BYTES != uncompressed_size {
        return None;
    }
    let mut out = Vec::with_capacity(uncompressed_size);
    out.extend_from_slice(dict);
    out.extend_from_slice(&body);
    Some(out)
}

/// Per-mip DDS layout: the DDS reserved area carries up to 11 u32 slots
/// giving each mip's on-disk byte length. A non-zero slot smaller than
/// the mip's raw size means that mip is LZ4-compressed; equal means
/// raw; zero means "the remaining mips are stored raw, sequentially".
fn try_partial_dds_per_mip(decrypted: &[u8], uncompressed_size: usize) -> Option<Vec<u8>> {
    let info = DdsInfo::parse(decrypted)?;
    if info.expected_total_size()? != uncompressed_size {
        return None;
    }
    if info.mip_count == 0 {
        return None;
    }
    let raw_mip_sizes: Vec<usize> = (0..info.mip_count)
        .map(|lvl| {
            let mw = (info.width >> lvl).max(1);
            let mh = (info.height >> lvl).max(1);
            info.mip_payload_size(mw, mh)
        })
        .collect::<Option<Vec<_>>>()?;

    // Up to 11 slots at offset 0x20.
    let max_explicit = info.mip_count.min(11);
    let mut reserved = [0u32; 11];
    for (i, slot) in reserved.iter_mut().enumerate().take(max_explicit) {
        let off = 0x20 + i * 4;
        *slot = u32::from_le_bytes(decrypted[off..off + 4].try_into().ok()?);
    }
    // Sanity: every explicit value must fit its expected raw size (LZ4
    // never produces larger output in this pipeline). Bail if not, so
    // we don't munge non-per-mip layouts.
    for (i, &value) in reserved.iter().enumerate().take(max_explicit) {
        if value == 0 {
            continue;
        }
        if value as usize > raw_mip_sizes[i] + 16 {
            return None;
        }
    }

    let body = &decrypted[info.data_offset..];
    let mut pos = 0usize;
    let mut out = Vec::with_capacity(uncompressed_size);
    out.extend_from_slice(&decrypted[..info.data_offset]);

    for lvl in 0..info.mip_count {
        let on_disk = if lvl < max_explicit { reserved[lvl] as usize } else { 0 };
        if on_disk == 0 {
            // Trailing raw mips — the body holds the remaining mip
            // levels stored sequentially without further compression.
            for r in raw_mip_sizes.iter().take(info.mip_count).skip(lvl) {
                if pos + r > body.len() {
                    return None;
                }
                out.extend_from_slice(&body[pos..pos + r]);
                pos += r;
            }
            break;
        }

        if pos + on_disk > body.len() {
            return None;
        }
        let chunk = &body[pos..pos + on_disk];
        pos += on_disk;
        let expected_raw = raw_mip_sizes[lvl];
        if on_disk == expected_raw {
            out.extend_from_slice(chunk);
        } else {
            let decoded = lz4_flex::block::decompress(chunk, expected_raw).ok()?;
            if decoded.len() != expected_raw {
                return None;
            }
            out.extend_from_slice(&decoded);
        }
    }

    if pos != body.len() {
        // Leftover body bytes mean we picked the wrong strategy.
        return None;
    }
    if out.len() != uncompressed_size {
        return None;
    }
    Some(out)
}

/// Minimal DDS header reader, just enough for the per-mip partial
/// decompressor: width, height, mip count, header length, and per-mip
/// raw byte size given (width, height). Covers the formats observed
/// in the game's PAZ archives (DXT1/3/5, DX10-wrapped BC1..BC7,
/// packed RGB(A), single-channel luminance, DX10 RGBA8 / R8 / R16F /
/// etc).
#[derive(Debug, Clone, Copy)]
struct DdsInfo {
    width: usize,
    height: usize,
    mip_count: usize,
    data_offset: usize,
    /// Distinguishes between block-compressed (BC*/DXT*), packed BPP,
    /// or DX10 DXGI codes.
    body: DdsBody,
}

#[derive(Debug, Clone, Copy)]
enum DdsBody {
    /// 8-byte 4×4 blocks: BC1 / DXT1 / BC4.
    Block8,
    /// 16-byte 4×4 blocks: BC2/3/5/6/7 / DXT3 / DXT5.
    Block16,
    /// Plain pixels at N bits each.
    PixelsBpp(usize),
}

impl DdsInfo {
    fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < 128 || &data[..4] != b"DDS " {
            return None;
        }
        // The standard header is 124 bytes after the 4-byte magic;
        // dwSize at offset 4 should be 124.
        let flags = u32::from_le_bytes(data[8..12].try_into().ok()?);
        let height = u32::from_le_bytes(data[12..16].try_into().ok()?) as usize;
        let width = u32::from_le_bytes(data[16..20].try_into().ok()?) as usize;
        let mip_count = if flags & 0x00020000 != 0 {
            u32::from_le_bytes(data[28..32].try_into().ok()?) as usize
        } else {
            1
        };
        // Pixel format at offset 0x4C.
        let pf_flags = u32::from_le_bytes(data[80..84].try_into().ok()?);
        let fourcc = &data[84..88];
        let bpp = u32::from_le_bytes(data[88..92].try_into().ok()?) as usize;

        const DDPF_ALPHAPIXELS: u32 = 0x1;
        const DDPF_FOURCC: u32 = 0x4;
        const DDPF_RGB: u32 = 0x40;
        const DDPF_LUMINANCE: u32 = 0x20000;
        let _ = DDPF_ALPHAPIXELS;

        let mut data_offset = 128usize;
        let body = if pf_flags & DDPF_FOURCC != 0 {
            match fourcc {
                b"DXT1" => DdsBody::Block8,
                b"DXT3" | b"DXT5" | b"BC5U" | b"ATI2" => DdsBody::Block16,
                b"BC4U" | b"ATI1" => DdsBody::Block8,
                b"DX10" => {
                    if data.len() < 148 {
                        return None;
                    }
                    data_offset = 148;
                    let dxgi = u32::from_le_bytes(data[128..132].try_into().ok()?);
                    dxgi_body(dxgi)?
                }
                _ => return None,
            }
        } else if pf_flags & (DDPF_RGB | DDPF_LUMINANCE) != 0 {
            DdsBody::PixelsBpp(bpp)
        } else {
            return None;
        };
        // The header is untrusted: bound what drives the size arithmetic, the
        // allocations and the per-mip loop. Direct3D caps a
        // texture at 16,384 px a side, which needs 15 mip levels.
        if width > MAX_DDS_DIMENSION || height > MAX_DDS_DIMENSION || mip_count > MAX_DDS_MIPS {
            return None;
        }
        if let DdsBody::PixelsBpp(bpp) = body
            && bpp > 128
        {
            return None;
        }
        Some(DdsInfo {
            width,
            height,
            mip_count,
            data_offset,
            body,
        })
    }

    fn mip_payload_size(self, width: usize, height: usize) -> Option<usize> {
        match self.body {
            DdsBody::Block8 => {
                let bw = width.div_ceil(4).max(1);
                let bh = height.div_ceil(4).max(1);
                bw.checked_mul(bh)?.checked_mul(8)
            }
            DdsBody::Block16 => {
                let bw = width.div_ceil(4).max(1);
                let bh = height.div_ceil(4).max(1);
                bw.checked_mul(bh)?.checked_mul(16)
            }
            DdsBody::PixelsBpp(bpp) => {
                if bpp == 0 || bpp % 8 != 0 {
                    return None;
                }
                width.checked_mul(height)?.checked_mul(bpp / 8)
            }
        }
    }

    fn expected_total_size(self) -> Option<usize> {
        let mut total = self.data_offset;
        let (mut w, mut h) = (self.width.max(1), self.height.max(1));
        let mips = self.mip_count.max(1);
        for _ in 0..mips {
            total = total.checked_add(self.mip_payload_size(w, h)?)?;
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
        Some(total)
    }
}

/// DX10 DXGI_FORMAT → DdsBody. Codes per
/// https://learn.microsoft.com/en-us/windows/win32/api/dxgiformat/ne-dxgiformat-dxgi_format
/// trimmed to the formats the game ships.
fn dxgi_body(dxgi: u32) -> Option<DdsBody> {
    Some(match dxgi {
        // RGBA8 / BGRA8 32-bit
        28..=31 | 87..=91 => DdsBody::PixelsBpp(32),
        // R10G10B10A2
        24 | 25 => DdsBody::PixelsBpp(32),
        // R16G16B16A16_FLOAT
        10 => DdsBody::PixelsBpp(64),
        // R32G32B32A32_FLOAT
        2 => DdsBody::PixelsBpp(128),
        // R16_FLOAT
        54 | 55 => DdsBody::PixelsBpp(16),
        // R32_FLOAT
        41 | 43 => DdsBody::PixelsBpp(32),
        // R8_UNORM / R8_UINT
        61 | 62 => DdsBody::PixelsBpp(8),
        // Block-compressed
        70..=72 => DdsBody::Block8,   // BC1
        73..=78 => DdsBody::Block16,  // BC2 + BC3
        79..=81 => DdsBody::Block8,   // BC4
        82..=84 => DdsBody::Block16,  // BC5
        94..=96 => DdsBody::Block16,  // BC6H
        97..=99 => DdsBody::Block16,  // BC7
        _ => return None,
    })
}

// ── File processing ───────────────────────────────────────────────────────

/// Process a single file: compress then optionally encrypt.
/// Returns (processed_data, flags_byte).
pub fn process_file(
    data: &[u8],
    compression: Compression,
    crypto: CryptoType,
    encrypt_info: &[u8; 3],
    file_path: &str,
) -> io::Result<(Vec<u8>, u8)> {
    let compressed = compress(data, compression)?;

    let processed = match crypto {
        CryptoType::ChaCha20 => chacha20::encrypt_pack_entry(&compressed, encrypt_info, file_path)?,
        CryptoType::None => compressed,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("crypto {:?} not supported for creation", crypto),
            ));
        }
    };

    let flags = compression as u8 | ((crypto as u8) << 4);
    Ok((processed, flags))
}

/// Refuse a path the PAMT cannot store: a trie node holds at most 255 bytes,
/// which below the first directory segment include the `/` before it; a whole
/// path is bounded by what the reader accepts; and NUL separates the entries of
/// the extension table.
fn check_pamt_path(dir_path: &str, file_name: &str) -> io::Result<()> {
    let refuse = |what: &str| {
        Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{dir_path:?} / {file_name:?}: {what}")))
    };
    if file_name.len() > 255 || dir_path.split('/').enumerate().any(|(i, s)| s.len() + usize::from(i > 0) > 255) {
        return refuse("a path segment is longer than 255 bytes, its leading / included");
    }
    if dir_path.len() > MAX_TRIE_STRING {
        return refuse("the directory path is too long");
    }
    if dir_path.contains('\0') || file_name.contains('\0') {
        return refuse("the path holds a NUL character");
    }
    Ok(())
}

// ── Pack Group Builder (streaming to disk) ────────────────────────────────

/// Metadata for a file that has been added to a chunk (no data kept in memory).
struct FileMeta {
    dir_path: String,
    file_name: String,
    chunk_id: u16,
    chunk_offset: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    flags: u8,
}

/// Metadata for a completed chunk written to disk.
struct ChunkMeta {
    id: u32,
    checksum: u32,
    size: u32,
}

/// Builds a pack group by streaming .paz files to disk.
///
/// Only file metadata is kept in memory; compressed data is written
/// to `{output_dir}/{chunk_id}.paz` immediately.
pub struct PackGroupBuilder {
    output_dir: PathBuf,
    compression: Compression,
    crypto: CryptoType,
    encrypt_info: [u8; 3],
    max_chunk_size: u64,
    // Completed chunks
    finished_chunks: Vec<ChunkMeta>,
    // Current chunk being built (in memory, flushed when full)
    current_chunk_id: u32,
    current_chunk_data: Vec<u8>,
    // All file metadata (kept for PAMT generation)
    file_metas: Vec<FileMeta>,
}

impl PackGroupBuilder {
    pub fn new(
        output_dir: &Path,
        compression: Compression,
        crypto: CryptoType,
        encrypt_info: [u8; 3],
        max_chunk_size: u64,
    ) -> Self {
        PackGroupBuilder {
            output_dir: output_dir.to_path_buf(),
            compression,
            crypto,
            encrypt_info,
            max_chunk_size,
            finished_chunks: Vec::new(),
            current_chunk_id: 0,
            current_chunk_data: Vec::new(),
            file_metas: Vec::new(),
        }
    }

    /// Add a file by providing its raw (uncompressed, unencrypted) data.
    /// The data is compressed/encrypted and appended to the current .paz chunk.
    /// If the chunk exceeds max_chunk_size, it is flushed to disk first.
    pub fn add_file(&mut self, dir_path: &str, file_name: &str, data: &[u8]) -> io::Result<()> {
        check_pamt_path(dir_path, file_name)?;
        let full_path = if dir_path.is_empty() {
            file_name.to_string()
        } else {
            format!("{}/{}", dir_path, file_name)
        };

        let (processed, flags) = process_file(
            data,
            self.compression,
            self.crypto,
            &self.encrypt_info,
            &full_path,
        )?;

        // The PAMT stores these as u32 / u16; a value past those is refused
        // rather than silently truncated. The sizes are checked before the
        // flush, so a refused file does not start a chunk.
        let compressed_size = u32::try_from(processed.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a file past 4 GiB compressed"))?;
        let uncompressed_size = u32::try_from(data.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a file past 4 GiB"))?;

        // Flush current chunk if adding this file would exceed max_chunk_size.
        // An empty file never does, even behind one file over the limit: a
        // chunk opened for it would hold nothing and not be written.
        if compressed_size > 0
            && !self.current_chunk_data.is_empty()
            && self.current_chunk_data.len() as u64 + u64::from(compressed_size) > self.max_chunk_size
        {
            self.flush_current_chunk()?;
        }

        let chunk_offset = u32::try_from(self.current_chunk_data.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a .paz chunk past 4 GiB"))?;
        let chunk_id = u16::try_from(self.current_chunk_id).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "more than 65,536 .paz chunks"))?;
        self.current_chunk_data.extend_from_slice(&processed);

        self.file_metas.push(FileMeta {
            dir_path: dir_path.to_string(),
            file_name: file_name.to_string(),
            chunk_id,
            chunk_offset,
            compressed_size,
            uncompressed_size,
            flags,
        });

        Ok(())
    }

    /// Add a file by reading it from a path on disk.
    /// Avoids the caller needing to load the file into memory themselves
    /// (though we still load it here for compression).
    pub fn add_file_from_path(
        &mut self,
        dir_path: &str,
        file_name: &str,
        file_path: &Path,
    ) -> io::Result<()> {
        let data = std::fs::read(file_path)?;
        self.add_file(dir_path, file_name, &data)
    }

    /// Write the current in-progress chunk to disk and start the next one.
    fn flush_current_chunk(&mut self) -> io::Result<()> {
        let crc = checksum::calculate_checksum(&self.current_chunk_data);
        let size = u32::try_from(self.current_chunk_data.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a .paz chunk past 4 GiB"))?;

        // Write to disk
        let paz_path = self
            .output_dir
            .join(format!("{}.paz", self.current_chunk_id));
        std::fs::write(&paz_path, &self.current_chunk_data)?;

        self.finished_chunks.push(ChunkMeta {
            id: self.current_chunk_id,
            checksum: crc,
            size,
        });

        self.current_chunk_data.clear();
        self.current_chunk_id += 1;

        Ok(())
    }

    /// Finish building: flush remaining data, write 0.pamt, return PAMT bytes.
    pub fn finish(mut self) -> io::Result<Vec<u8>> {
        if self.file_metas.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no files were added",
            ));
        }

        // Flush any remaining chunk data. A group of empty files still needs
        // the chunk they name.
        if !self.current_chunk_data.is_empty() || self.finished_chunks.is_empty() {
            self.flush_current_chunk()?;
        }

        // Build PAMT from metadata
        let pamt_bytes = self.build_pamt()?;

        // Write 0.pamt to disk
        let pamt_path = self.output_dir.join("0.pamt");
        std::fs::write(&pamt_path, &pamt_bytes)?;

        Ok(pamt_bytes)
    }

    fn build_pamt(&self) -> io::Result<Vec<u8>> {
        // Collect directories and their files
        let mut dir_order: Vec<String> = Vec::new();
        let mut dir_files: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::new();

        for (i, meta) in self.file_metas.iter().enumerate() {
            if !dir_files.contains_key(&meta.dir_path) {
                dir_order.push(meta.dir_path.clone());
                dir_files.insert(meta.dir_path.clone(), Vec::new());
            }
            dir_files.get_mut(&meta.dir_path).unwrap().push(i);
        }

        dir_order.sort();

        // Build trie buffers
        let dir_strs: Vec<&str> = dir_order.iter().map(|s| s.as_str()).collect();
        let (dir_names_buffer, dir_offsets) = build_trie_buffer(&dir_strs);

        // File names in directory-sorted order
        let mut ordered_file_indices: Vec<usize> = Vec::new();
        for dir in &dir_order {
            ordered_file_indices.extend_from_slice(&dir_files[dir]);
        }

        // The trie holds stems; each file names its extension by table index.
        let mut extensions: Vec<&str> = vec![""];
        let mut file_names: Vec<&str> = Vec::with_capacity(ordered_file_indices.len());
        let mut extension_indices: Vec<u8> = Vec::with_capacity(ordered_file_indices.len());
        for &i in &ordered_file_indices {
            let name = self.file_metas[i].file_name.as_str();
            let (stem, extension) = match name.rfind('.') {
                Some(dot) if dot > 0 => name.split_at(dot),
                _ => (name, ""),
            };
            let index = match extensions.iter().position(|e| *e == extension) {
                Some(index) => index,
                None => {
                    extensions.push(extension);
                    extensions.len() - 1
                }
            };
            file_names.push(stem);
            extension_indices.push(u8::try_from(index).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a PAMT holds at most 256 distinct file extensions",
                )
            })?);
        }
        let (file_names_buffer, file_name_offsets) = build_trie_buffer(&file_names);
        // Name offsets are stored as i32.
        if dir_names_buffer.len().max(file_names_buffer.len()) > i32::MAX as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "more than 2 GiB of file names"));
        }
        let mut extensions_buffer = extensions.join("\0").into_bytes();
        extensions_buffer.push(0);

        // PAMT chunks
        let pamt_chunks: Vec<PackMetaChunk> = self
            .finished_chunks
            .iter()
            .map(|c| PackMetaChunk {
                id: c.id,
                checksum: c.checksum,
                size: c.size,
            })
            .collect();

        // Directories and files
        let mut raw_directories: Vec<PackMetaDirectory> = Vec::new();
        let mut raw_files: Vec<PackMetaFileRaw> = Vec::new();
        let mut file_index: u32 = 0;

        for (dir_idx, dir) in dir_order.iter().enumerate() {
            let dir_file_indices = &dir_files[dir];
            let file_count = dir_file_indices.len() as u32;

            raw_directories.push(PackMetaDirectory {
                name_checksum: checksum::calculate_checksum(dir.as_bytes()),
                name_offset: dir_offsets[dir_idx],
                file_start_index: file_index,
                file_count,
            });

            for (local_idx, &global_idx) in dir_file_indices.iter().enumerate() {
                let meta = &self.file_metas[global_idx];
                raw_files.push(PackMetaFileRaw {
                    name_offset: file_name_offsets[file_index as usize + local_idx] as u32,
                    chunk_offset: meta.chunk_offset,
                    compressed_size: meta.compressed_size,
                    uncompressed_size: meta.uncompressed_size,
                    chunk_id: meta.chunk_id,
                    flags: meta.flags,
                    extension_index: extension_indices[file_index as usize + local_idx],
                });
            }

            file_index += file_count;
        }

        let pamt = PackMeta {
            header: PackMetaHeader {
                checksum: 0,
                count: u16::try_from(pamt_chunks.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "more than 65,535 .paz chunks"))?,
                unknown0: 0, // seen in real files, always the same, maybe a version or magic?
                // The key the files were encrypted with: extraction derives the
                // ChaCha20 key from this header, so it must name the key the
                // builder used. Live PAMTs pair [2, 14, 97] with 50 and
                // [0, 0, 0] with 0.
                encrypt_info: PackEncryptInfo {
                    unknown0: if self.encrypt_info == [0, 0, 0] { 0 } else { 50 },
                    encrypt_info: self.encrypt_info,
                },
            },
            chunks: pamt_chunks,
            directories: Vec::new(),
            dir_names_buffer,
            file_names_buffer,
            raw_directories,
            raw_files,
            extensions_buffer: Some(extensions_buffer),
        };

        pamt.to_bytes_with_checksum()
    }
}

// ── File extraction from existing archives ───────────────────────────────

/// Extract a single file from a pack group archive.
///
/// Reads the compressed/encrypted data from the `.paz` chunk file,
/// decrypts if needed, then decompresses.
///
/// - `group_dir`: path to the group folder (e.g., `game_dir/0008`)
/// - `file`: the resolved file entry from PAMT
/// - `dir_path`: full directory path (for ChaCha20 nonce derivation)
/// - `encrypt_info`: 3-byte encryption info from the PAMT header
pub fn extract_file(
    group_dir: &Path,
    file: &super::pamt::ResolvedFile,
    dir_path: &str,
    encrypt_info: &[u8; 3],
) -> io::Result<Vec<u8>> {
    use std::io::Read;

    let paz_path = group_dir.join(format!("{}.paz", file.file.chunk_id));
    let mut fh = std::fs::File::open(&paz_path)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {}", paz_path.display(), e)))?;

    // Seek to the file's offset within the chunk
    std::io::Seek::seek(
        &mut fh,
        std::io::SeekFrom::Start(file.file.chunk_offset as u64),
    )?;

    // Read the compressed/encrypted data. The size comes from the PAMT: check
    // it against the chunk file before allocating.
    let chunk_len = fh.metadata()?.len();
    let end = u64::from(file.file.chunk_offset) + u64::from(file.file.compressed_size);
    if end > chunk_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: entry {}..{end} runs past the chunk ({chunk_len} bytes)",
                paz_path.display(),
                file.file.chunk_offset
            ),
        ));
    }
    let mut raw = vec![0u8; file.file.compressed_size as usize];
    fh.read_exact(&mut raw)?;

    // Decrypt if needed
    let decrypted = match file.file.crypto {
        CryptoType::ChaCha20 => {
            let full_path = if dir_path.is_empty() {
                file.name.clone()
            } else {
                format!("{}/{}", dir_path, file.name)
            };
            chacha20::decrypt_pack_entry(&raw, encrypt_info, &full_path)?
        }
        CryptoType::None => raw,
        other => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("crypto {:?} not supported for extraction", other),
            ));
        }
    };

    if file.file.is_partial {
        return decompress_partial(&decrypted, file.file.uncompressed_size as usize);
    }
    decompress(
        &decrypted,
        file.file.compression,
        file.file.uncompressed_size as usize,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn make_tempdir() -> tempfile::TempDir {
        tempdir().expect("failed to create temp dir")
    }

    #[test]
    fn test_compress_decompress_none() {
        let data = b"hello world";
        let compressed = compress(data, Compression::None).unwrap();
        assert_eq!(compressed, data);
        let decompressed = decompress(&compressed, Compression::None, data.len()).unwrap();
        assert_eq!(decompressed, data);
    }

    // ── Partial-compression decoder ───────────────────────────────────

    #[test]
    fn partial_identity_roundtrips() {
        // When compressed_size == uncompressed_size, the engine stored
        // the file verbatim. The decoder must return exactly those
        // bytes, untouched.
        let mut payload = Vec::with_capacity(256);
        payload.extend_from_slice(b"DDS ");
        payload.extend(std::iter::repeat_n(0u8, 124));
        payload.extend((0..128u8).cycle().take(128));
        let out = decompress_partial(&payload, payload.len()).unwrap();
        assert_eq!(out, payload);
    }

    #[test]
    fn partial_header_plus_lz4_roundtrips() {
        // Build a synthetic partial-compressed payload: a 128-byte
        // verbatim header followed by an LZ4 block that, when decoded
        // with the header as a prefix dictionary, reproduces the
        // original tail. Validates that decompress_partial uses
        // decompress_with_dict the right way.
        let mut header = vec![0u8; 128];
        for (i, b) in header.iter_mut().enumerate() {
            *b = i as u8;
        }
        // Tail that repeats the header twice + a fresh literal block.
        let mut tail = Vec::new();
        tail.extend_from_slice(&header);
        tail.extend_from_slice(&header);
        tail.extend_from_slice(b"hello partial PAZ\0");
        let uncompressed_size = header.len() + tail.len();

        let encoded_tail = lz4_flex::block::compress_with_dict(&tail, &header);
        let mut on_disk = header.clone();
        on_disk.extend_from_slice(&encoded_tail);

        let decoded = decompress_partial(&on_disk, uncompressed_size).unwrap();
        let mut expected = header.clone();
        expected.extend_from_slice(&tail);
        assert_eq!(decoded, expected);
    }

    #[test]
    fn partial_too_short_returns_error() {
        // Decrypted payload shorter than the 128-byte header carve-out
        // is malformed.
        let err = decompress_partial(&[1, 2, 3, 4], 4096).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn partial_per_mip_synthetic_roundtrips() {
        // Build a synthetic 8×8 BC1 (DXT1) DDS with two mip levels and
        // pack it as a per-mip partial entry:
        //   - mip 0 (8×8 BC1 = 32 bytes) → LZ4-compressed
        //   - mip 1 (4×4 BC1 = 8 bytes)  → raw (slot == raw size)
        //   - mip 2+ (none — mip_count = 2)
        let mut header = [0u8; 128];
        header[..4].copy_from_slice(b"DDS ");
        header[4..8].copy_from_slice(&124u32.to_le_bytes()); // dwSize
        header[8..12].copy_from_slice(&0x00021007u32.to_le_bytes()); // caps + h + w + pf + mipcount
        header[12..16].copy_from_slice(&8u32.to_le_bytes()); // height
        header[16..20].copy_from_slice(&8u32.to_le_bytes()); // width
        header[28..32].copy_from_slice(&2u32.to_le_bytes()); // mip count
        header[76..80].copy_from_slice(&32u32.to_le_bytes()); // pf dwSize
        header[80..84].copy_from_slice(&0x4u32.to_le_bytes()); // pf flags = DDPF_FOURCC
        header[84..88].copy_from_slice(b"DXT1");

        // Mip 0: 32 bytes of recognisable pattern; compressible.
        let mip0: Vec<u8> = (0..32).map(|i| (i as u8) & 0x0F).collect();
        let mip0_lz4 = lz4_flex::block::compress(&mip0);
        // Mip 1: 8 bytes of distinct data; stored raw.
        let mip1: Vec<u8> = (0..8).map(|i| 0xA0 + i as u8).collect();

        // Per-mip slots at offset 0x20.
        header[0x20..0x24].copy_from_slice(&(mip0_lz4.len() as u32).to_le_bytes());
        header[0x24..0x28].copy_from_slice(&(mip1.len() as u32).to_le_bytes());

        let mut on_disk = Vec::from(&header[..]);
        on_disk.extend_from_slice(&mip0_lz4);
        on_disk.extend_from_slice(&mip1);

        let uncompressed_size = header.len() + mip0.len() + mip1.len();
        let decoded = decompress_partial(&on_disk, uncompressed_size).unwrap();

        let mut expected = Vec::from(&header[..]);
        expected.extend_from_slice(&mip0);
        expected.extend_from_slice(&mip1);
        assert_eq!(decoded.len(), expected.len());
        // Body must match byte-for-byte. The header is allowed to differ
        // only in the per-mip slots, which the decoder leaves untouched.
        assert_eq!(&decoded[128..], &expected[128..]);
    }

    #[test]
    fn partial_per_mip_trailing_raw_synthetic() {
        // Build a 16×16 BC1 DDS with 3 mips where only mip 0 is
        // LZ4-compressed; mip 1 and mip 2 fall under the "trailing raw"
        // rule (slot == 0).
        let mut header = [0u8; 128];
        header[..4].copy_from_slice(b"DDS ");
        header[4..8].copy_from_slice(&124u32.to_le_bytes());
        header[8..12].copy_from_slice(&0x00021007u32.to_le_bytes());
        header[12..16].copy_from_slice(&16u32.to_le_bytes());
        header[16..20].copy_from_slice(&16u32.to_le_bytes());
        header[28..32].copy_from_slice(&3u32.to_le_bytes());
        header[76..80].copy_from_slice(&32u32.to_le_bytes());
        header[80..84].copy_from_slice(&0x4u32.to_le_bytes());
        header[84..88].copy_from_slice(b"DXT1");

        // Raw sizes for BC1: 16×16 → 4×4 blocks × 8 = 128 bytes
        //                   8×8  → 2×2 blocks × 8 = 32 bytes
        //                   4×4  → 1×1 blocks × 8 = 8 bytes
        let mip0: Vec<u8> = (0..128).map(|i| (i as u8) & 0x07).collect();
        let mip1: Vec<u8> = (0..32).map(|i| 0x80 ^ (i as u8)).collect();
        let mip2: Vec<u8> = (0..8).map(|i| 0xF0 | (i as u8 & 0xF)).collect();
        let mip0_lz4 = lz4_flex::block::compress(&mip0);

        header[0x20..0x24].copy_from_slice(&(mip0_lz4.len() as u32).to_le_bytes());
        // slot[1] and slot[2] are zero → "remaining mips are raw".

        let mut on_disk = Vec::from(&header[..]);
        on_disk.extend_from_slice(&mip0_lz4);
        on_disk.extend_from_slice(&mip1);
        on_disk.extend_from_slice(&mip2);

        let uncompressed_size = 128 + 128 + 32 + 8;
        let decoded = decompress_partial(&on_disk, uncompressed_size).unwrap();

        let mut expected = Vec::from(&header[..]);
        expected.extend_from_slice(&mip0);
        expected.extend_from_slice(&mip1);
        expected.extend_from_slice(&mip2);
        assert_eq!(decoded.len(), expected.len());
        assert_eq!(&decoded[128..], &expected[128..]);
    }

    #[test]
    fn partial_garbled_lz4_returns_error() {
        // 128-byte header is fine, but the "LZ4" body is nonsense
        // bytes that won't decode to the claimed uncompressed_size.
        let mut on_disk = vec![0u8; 128];
        on_disk.extend_from_slice(&[0xFFu8; 64]);
        let err = decompress_partial(&on_disk, 200_000).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    /// Live-install smoke check: walk a handful of partial-compressed
    /// DDS files spanning every supported sub-format — icons (identity
    /// + header-LZ4) and worldmap SDFs (per-mip table).
    ///
    /// Each must round-trip through `extract_file` to bytes that start
    /// with the DDS magic and match the PAMT-declared length. Skips
    /// cleanly when the game isn't installed.
    #[test]
    fn live_install_extracts_partial_icons() {
        let game = std::env::var_os("CRIMSON_GAME_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(
                    r"D:\SteamLibrary\steamapps\common\Crimson Desert",
                )
            });
        let group_dir = game.join("0012");
        let pamt_path = group_dir.join("0.pamt");
        let Ok(pamt_bytes) = std::fs::read(&pamt_path) else {
            eprintln!(
                "skipping live_install_extracts_partial_icons: no {}",
                pamt_path.display()
            );
            return;
        };
        let pamt = PackMeta::parse(&pamt_bytes, None).expect("0012/0.pamt parses");

        let mut checked_identity = 0usize;
        let mut checked_lz4 = 0usize;
        let mut checked_per_mip = 0usize;
        for d in &pamt.directories {
            let is_icon = d.path.starts_with("ui/texture/icon");
            let is_worldmap = d.path.starts_with("ui/texture/image/worldmap");
            if !is_icon && !is_worldmap {
                continue;
            }
            for f in &d.files {
                if !f.file.is_partial {
                    continue;
                }
                if !f.name.to_ascii_lowercase().ends_with(".dds") {
                    continue;
                }
                let want_identity = f.file.compressed_size == f.file.uncompressed_size;
                if is_icon {
                    if (want_identity && checked_identity >= 4)
                        || (!want_identity && checked_lz4 >= 4)
                    {
                        continue;
                    }
                } else {
                    // Worldmap exercises strategy 3 (per-mip).
                    if checked_per_mip >= 4 {
                        continue;
                    }
                }
                let out = extract_file(
                    &group_dir,
                    f,
                    &d.path,
                    &pamt.header.encrypt_info.encrypt_info,
                )
                .unwrap_or_else(|e| {
                    panic!("extract {}/{} failed: {}", d.path, f.name, e)
                });
                assert_eq!(
                    out.len(),
                    f.file.uncompressed_size as usize,
                    "{}/{} size mismatch",
                    d.path,
                    f.name
                );
                assert_eq!(
                    &out[..4],
                    b"DDS ",
                    "{}/{} should be a valid DDS",
                    d.path,
                    f.name
                );
                if is_icon {
                    if want_identity {
                        checked_identity += 1;
                    } else {
                        checked_lz4 += 1;
                    }
                } else {
                    checked_per_mip += 1;
                }
            }
            if checked_identity >= 4 && checked_lz4 >= 4 && checked_per_mip >= 4 {
                return;
            }
        }
        eprintln!(
            "live_install_extracts_partial_icons: identity={} lz4={} per_mip={}",
            checked_identity, checked_lz4, checked_per_mip,
        );
    }


    #[test]
    fn test_compress_decompress_lz4() {
        let data = b"hello world hello world hello world";
        let compressed = compress(data, Compression::Lz4).unwrap();
        let decompressed = decompress(&compressed, Compression::Lz4, data.len()).unwrap();
        assert_eq!(decompressed, data.as_ref());
    }

    #[test]
    fn test_compress_decompress_zlib() {
        let data = b"hello world hello world hello world";
        let compressed = compress(data, Compression::Zlib).unwrap();
        let decompressed = decompress(&compressed, Compression::Zlib, data.len()).unwrap();
        assert_eq!(decompressed, data.as_ref());
    }

    /// The declared size comes from the PAMT. A size the input cannot expand
    /// to is refused before allocating, and the output must match it exactly.
    #[test]
    fn test_decompress_checks_the_declared_size() {
        let data = vec![7u8; 4096];
        for c in [Compression::Lz4, Compression::Zlib] {
            let z = compress(&data, c).unwrap();
            assert!(decompress(&z, c, 1 << 40).is_err(), "{c:?}: huge size");
            assert!(decompress(&z, c, data.len() - 1).is_err(), "{c:?}: short size");
            assert!(decompress(&z, c, data.len() + 1).is_err(), "{c:?}: long size");
            assert_eq!(decompress(&z, c, data.len()).unwrap(), data);
        }
        assert!(decompress(&data, Compression::None, data.len() + 1).is_err());
        assert!(decompress_partial(&[0u8; 200], 1 << 40).is_err());
    }

    /// A DDS header with a huge mip count or size is not decoded per mip; it
    /// would drive a 2^32-step loop and wrapping size arithmetic.
    #[test]
    fn test_dds_header_bounds() {
        let mut h = vec![0u8; 148];
        h[..4].copy_from_slice(b"DDS ");
        h[8..12].copy_from_slice(&0x0002_0000u32.to_le_bytes()); // mipmap count present
        h[12..16].copy_from_slice(&64u32.to_le_bytes());
        h[16..20].copy_from_slice(&64u32.to_le_bytes());
        h[28..32].copy_from_slice(&7u32.to_le_bytes());
        h[80..84].copy_from_slice(&0x4u32.to_le_bytes()); // FOURCC
        h[84..88].copy_from_slice(b"DXT1");
        assert!(DdsInfo::parse(&h).is_some());
        h[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(DdsInfo::parse(&h).is_none(), "mip count");
        h[28..32].copy_from_slice(&7u32.to_le_bytes());
        h[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(DdsInfo::parse(&h).is_none(), "width");
    }

    /// A pack encrypted with a non-default key extracts back through its own
    /// PAMT: the header names the key the builder used. Also covers ChaCha20
    /// and LZ4 together.
    #[test]
    fn test_pack_group_builder_chacha20_round_trip() {
        let dir = make_tempdir();
        let key = [7u8, 33, 101];
        let mut builder = PackGroupBuilder::new(dir.path(), Compression::Lz4, CryptoType::ChaCha20, key, 1_000_000);
        let data: Vec<u8> = (0..5000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        builder.add_file("ui/icons", "a.dds", &data).unwrap();
        let pamt_bytes = builder.finish().unwrap();
        let pamt = PackMeta::parse(&pamt_bytes, None).unwrap();
        assert_eq!(pamt.header.encrypt_info.encrypt_info, key);
        let d = &pamt.directories[0];
        let out = extract_file(dir.path(), &d.files[0], &d.path, &pamt.header.encrypt_info.encrypt_info).unwrap();
        assert_eq!(out, data);
    }

    /// A path segment over 255 bytes is refused instead of truncating the
    /// trie length byte.
    #[test]
    fn test_pack_group_builder_refuses_long_names() {
        let dir = make_tempdir();
        let mut builder = PackGroupBuilder::new(dir.path(), Compression::None, CryptoType::None, [0, 0, 0], 1_000_000);
        assert!(builder.add_file("ui", &"x".repeat(256), b"data").is_err());
        assert!(builder.add_file(&"d".repeat(300), "a.txt", b"data").is_err());
        assert!(builder.add_file("ui", &"x".repeat(255), b"data").is_ok());
    }

    #[test]
    fn test_pack_group_builder_basic() {
        let dir = make_tempdir();
        let mut builder = PackGroupBuilder::new(
            dir.path(),
            Compression::None,
            CryptoType::None,
            [0, 0, 0],
            1_000_000,
        );

        builder
            .add_file("textures", "test.dds", b"fake texture data")
            .unwrap();
        builder
            .add_file("textures", "test2.dds", b"more texture data")
            .unwrap();
        builder
            .add_file("models", "mesh.obj", b"fake mesh data")
            .unwrap();

        let pamt_bytes = builder.finish().unwrap();

        // .paz and .pamt should exist on disk
        assert!(dir.path().join("0.paz").exists());
        assert!(dir.path().join("0.pamt").exists());

        // PAMT should be parseable
        let pamt = PackMeta::parse(&pamt_bytes, None).unwrap();
        assert_eq!(pamt.directories.len(), 2);
        assert_eq!(pamt.chunks.len(), 1);

        let dir_names: Vec<&str> = pamt.directories.iter().map(|d| d.path.as_str()).collect();
        assert!(dir_names.contains(&"models"));
        assert!(dir_names.contains(&"textures"));

        let total_files: usize = pamt.directories.iter().map(|d| d.files.len()).sum();
        assert_eq!(total_files, 3);
    }

    #[test]
    fn test_pack_group_builder_chunk_splitting() {
        let dir = make_tempdir();
        let mut builder = PackGroupBuilder::new(
            dir.path(),
            Compression::None,
            CryptoType::None,
            [0, 0, 0],
            50, // very small max chunk size
        );

        builder.add_file("dir", "file1.dat", &[0u8; 30]).unwrap();
        builder.add_file("dir", "file2.dat", &[1u8; 30]).unwrap();
        builder.add_file("dir", "file3.dat", &[2u8; 30]).unwrap();

        let pamt_bytes = builder.finish().unwrap();

        // Should have multiple .paz files
        assert!(dir.path().join("0.paz").exists());
        assert!(dir.path().join("1.paz").exists());

        let pamt = PackMeta::parse(&pamt_bytes, None).unwrap();
        assert_eq!(pamt.directories.len(), 1);
        assert_eq!(pamt.directories[0].files.len(), 3);
        assert!(pamt.chunks.len() >= 2);
    }

    #[test]
    fn test_pack_group_builder_deep_paths() {
        // Matches the game's 0008 pack group structure
        let dir = make_tempdir();
        let mut builder = PackGroupBuilder::new(
            dir.path(),
            Compression::None,
            CryptoType::None,
            [0, 0, 0],
            1_000_000,
        );

        builder.add_file("gamedata", "f1.bin", b"d1").unwrap();
        builder
            .add_file("gamedata/binary__", "f2.bin", b"d2")
            .unwrap();
        builder
            .add_file("gamedata/binary__/client", "f3.bin", b"d3")
            .unwrap();
        builder
            .add_file("gamedata/binary__/client/bin", "f4.bin", b"d4")
            .unwrap();
        builder
            .add_file("gamedata/binary__/misc", "f5.bin", b"d5")
            .unwrap();
        builder
            .add_file("gamedata/binary__/misc/bin", "f6.bin", b"d6")
            .unwrap();
        builder
            .add_file("gamedata/binarygimmickchart__", "f7.bin", b"d7")
            .unwrap();
        builder
            .add_file("gamedata/binarygimmickchart__/bin", "f8.bin", b"d8")
            .unwrap();

        let pamt_bytes = builder.finish().unwrap();
        let pamt = PackMeta::parse(&pamt_bytes, None).unwrap();

        // All 8 directories should be present and resolved correctly
        assert_eq!(pamt.directories.len(), 8);
        let dir_names: Vec<&str> = pamt.directories.iter().map(|d| d.path.as_str()).collect();
        assert!(dir_names.contains(&"gamedata"));
        assert!(dir_names.contains(&"gamedata/binary__"));
        assert!(dir_names.contains(&"gamedata/binary__/client"));
        assert!(dir_names.contains(&"gamedata/binary__/client/bin"));
        assert!(dir_names.contains(&"gamedata/binary__/misc"));
        assert!(dir_names.contains(&"gamedata/binary__/misc/bin"));
        assert!(dir_names.contains(&"gamedata/binarygimmickchart__"));
        assert!(dir_names.contains(&"gamedata/binarygimmickchart__/bin"));

        // Verify the radix trie structure: "gamedata" at root, "/binary" shared
        let buf = &pamt.dir_names_buffer;
        assert_eq!(buf[0], 0);
        let len0 = buf[1] as usize;
        assert_eq!(&buf[2..2 + len0], b"gamedata");

        // Second entry should be "/binary" (shared prefix of "binary__" and "binarygimmickchart__")
        let off1 = 2 + len0;
        assert_eq!(buf[off1] as usize, off1);
        let len1 = buf[off1 + 1] as usize;
        assert_eq!(&buf[off1 + 2..off1 + 2 + len1], b"/binary");
    }

    #[test]
    fn test_pack_group_builder_splits_extensions() {
        let dir = make_tempdir();
        let mut builder = PackGroupBuilder::new(
            dir.path(),
            Compression::None,
            CryptoType::None,
            [0, 0, 0],
            1_000_000,
        );

        let names = ["a.xml", "aidialog.dlc_01.paloc", "b.xml", "noextension", ".hidden"];
        for name in names {
            builder.add_file("data", name, b"payload").unwrap();
        }

        let pamt_bytes = builder.finish().unwrap();
        let pamt = PackMeta::parse(&pamt_bytes, None).unwrap();

        assert_eq!(
            pamt.extensions_buffer.as_deref(),
            Some(&b"\0.xml\0.paloc\0"[..])
        );
        let resolved: Vec<(&str, u8)> = pamt.directories[0]
            .files
            .iter()
            .map(|f| (f.name.as_str(), f.file.extension_index))
            .collect();
        assert_eq!(
            resolved,
            [
                ("a.xml", 1),
                ("aidialog.dlc_01.paloc", 2),
                ("b.xml", 1),
                ("noextension", 0),
                (".hidden", 0),
            ]
        );
        assert_eq!(pamt.to_bytes().unwrap(), pamt_bytes);
    }

    /// Every group of the live install, and of each DLC tree if there is one:
    /// the PAMT parses and writes back byte-identically, and the PAPGT names
    /// its checksum.
    #[test]
    fn live_install_pamt_and_papgt_roundtrip() {
        use crate::binary::papgt::PackGroupTreeMeta;

        let game_root = crate::binary::gamedata_layout::game_root();
        if !game_root.join("meta").join("0.papgt").is_file() {
            eprintln!("no game install at {}; skipping", game_root.display());
            return;
        }
        let mut roots = vec![game_root.clone()];
        if let Ok(dlcs) = std::fs::read_dir(game_root.join("dlc")) {
            roots.extend(dlcs.flatten().map(|e| e.path()));
        }

        for root in roots {
            let papgt_bytes = std::fs::read(root.join("meta").join("0.papgt")).unwrap();
            let papgt = PackGroupTreeMeta::parse(&papgt_bytes).unwrap();
            assert_eq!(papgt.to_bytes().unwrap(), papgt_bytes);
            assert!(!papgt.entries.is_empty());

            for entry in &papgt.entries {
                let path = root.join(&entry.group_name).join("0.pamt");
                // Optional groups (voice languages) need not be installed.
                let Ok(bytes) = std::fs::read(&path) else {
                    assert_ne!(entry.entry.is_optional, 0, "{}", path.display());
                    continue;
                };
                let pamt = PackMeta::parse(&bytes, Some(entry.entry.pack_meta_checksum))
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert_eq!(pamt.to_bytes().unwrap(), bytes, "{}", path.display());
                assert_eq!(pamt.to_bytes_with_checksum().unwrap(), bytes);
            }
        }
    }

    #[test]
    fn test_pack_group_builder_with_compression() {
        let dir = make_tempdir();
        let mut builder = PackGroupBuilder::new(
            dir.path(),
            Compression::Lz4,
            CryptoType::None,
            [0, 0, 0],
            1_000_000,
        );

        let data = vec![0xABu8; 1000]; // repetitive data compresses well
        builder.add_file("data", "big.bin", &data).unwrap();

        let pamt_bytes = builder.finish().unwrap();
        let pamt = PackMeta::parse(&pamt_bytes, None).unwrap();

        let file = &pamt.directories[0].files[0];
        assert_eq!(file.file.uncompressed_size, 1000);
        assert!(file.file.compressed_size < 1000); // should actually compress
        assert_eq!(file.file.compression, Compression::Lz4);
    }

    // ── Per-mip layout ────────────────────────────────────────────────

    /// A DDS header: `mips` levels of a `side` x `side` texture. `fourcc` is
    /// set when non-empty, otherwise the format is `bpp` bits of plain RGB.
    fn dds_header(side: u32, mips: u32, fourcc: &[u8], bpp: u32) -> Vec<u8> {
        let mut h = vec![0u8; 128];
        h[..4].copy_from_slice(b"DDS ");
        let mut put = |at: usize, v: u32| h[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(4, 124);
        put(8, 0x0002_1007);
        put(12, side);
        put(16, side);
        put(28, mips);
        put(80, if fourcc.is_empty() { 0x40 } else { 0x4 });
        put(88, bpp);
        h[84..84 + fourcc.len()].copy_from_slice(fourcc);
        h
    }

    /// [`dds_header`] with the DX10 extension naming a DXGI format.
    fn dx10_header(side: u32, mips: u32, dxgi: u32) -> Vec<u8> {
        let mut h = dds_header(side, mips, b"DX10", 0);
        h.extend_from_slice(&dxgi.to_le_bytes());
        h.extend_from_slice(&[0; 16]);
        h
    }

    /// Pack `mips` behind `header` as the per-mip layout: every level its own
    /// LZ4 block, its packed size in the header slot. Returns the packed entry
    /// and what it decodes to.
    fn pack_per_mip(mut header: Vec<u8>, mips: &[Vec<u8>]) -> (Vec<u8>, Vec<u8>) {
        let packed: Vec<Vec<u8>> = mips.iter().map(|m| lz4_flex::block::compress(m)).collect();
        for (i, p) in packed.iter().enumerate() {
            header[0x20 + i * 4..0x24 + i * 4].copy_from_slice(&(p.len() as u32).to_le_bytes());
        }
        ([&header[..], &packed.concat()].concat(), [&header[..], &mips.concat()].concat())
    }

    /// The size of a mip level follows from the pixel format. The bits per
    /// pixel are DXGI's own, so a format put in the wrong class does not decode.
    #[test]
    fn partial_per_mip_knows_each_pixel_format() {
        let dxgi: &[(&[u32], usize)] = &[
            (&[2], 128),
            (&[10], 64),
            (&[24, 25, 28, 29, 31, 41, 43, 87, 91], 32),
            (&[54, 55], 16),
            (&[61, 62], 8),
            (&[70, 71, 72, 79, 80, 81], 4),
            (&[73, 74, 77, 78, 82, 83, 84, 94, 95, 96, 97, 98, 99], 8),
        ];
        let fourcc: [(&[u8], usize); 7] =
            [(b"DXT1", 4), (b"BC4U", 4), (b"ATI1", 4), (b"DXT3", 8), (b"DXT5", 8), (b"BC5U", 8), (b"ATI2", 8)];
        let mut cases: Vec<(String, Vec<u8>, usize)> = Vec::new();
        for (codes, bpp) in dxgi {
            cases.extend(codes.iter().map(|&c| (format!("DXGI {c}"), dx10_header(64, 2, c), *bpp)));
        }
        cases.extend(fourcc.map(|(f, bpp)| (String::from_utf8_lossy(f).into_owned(), dds_header(64, 2, f, 0), bpp)));
        cases.extend([8, 16, 24, 32].map(|bpp| (format!("RGB {bpp}"), dds_header(64, 2, b"", bpp as u32), bpp)));
        for (name, header, bpp) in cases {
            let mips = [vec![0x11; 64 * 64 * bpp / 8], vec![0x22; 32 * 32 * bpp / 8]];
            let (packed, plain) = pack_per_mip(header, &mips);
            let out = decompress_partial(&packed, plain.len()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(out == plain, "{name}: wrong bytes");
        }
    }

    /// Block formats store at least one 4x4 block per level, down to 1x1.
    #[test]
    fn partial_per_mip_rounds_small_levels_up_to_a_block() {
        let sizes = [2048, 512, 128, 32, 8, 8, 8]; // 64 px down to 1 px, 8-byte blocks
        let mips: Vec<Vec<u8>> = sizes.iter().map(|&n| vec![0x33; n]).collect();
        let mut header = dds_header(64, 7, b"DXT1", 0);
        let mip0 = lz4_flex::block::compress(&mips[0]);
        header[0x20..0x24].copy_from_slice(&(mip0.len() as u32).to_le_bytes());
        // The other slots stay 0: those levels follow raw.
        let packed = [&header[..], &mip0, &mips[1..].concat()].concat();
        let plain = [&header[..], &mips.concat()].concat();
        assert!(decompress_partial(&packed, plain.len()).unwrap() == plain);
    }

    /// Width and height shrink separately.
    #[test]
    fn partial_per_mip_reads_textures_that_are_not_square() {
        let mut header = dds_header(64, 3, b"DXT5", 0);
        header[12..16].copy_from_slice(&16u32.to_le_bytes());
        // 16x4, 8x2 and 4x1 blocks of 16 bytes.
        let (packed, plain) = pack_per_mip(header, &[vec![1; 1024], vec![2; 256], vec![3; 64]]);
        assert!(decompress_partial(&packed, plain.len()).unwrap() == plain);
    }

    /// An LZ4 block of data without repeats is a little longer than the data;
    /// such a level still decodes.
    #[test]
    fn partial_per_mip_takes_levels_that_lz4_makes_longer() {
        let (packed, plain) = pack_per_mip(dds_header(8, 2, b"DXT1", 0), &[(0..32).collect(), (100..108).collect()]);
        assert_eq!((packed[0x20], packed[0x24]), (34, 9), "both slots exceed the 32 and 8 bytes of the levels");
        assert!(decompress_partial(&packed, plain.len()).unwrap() == plain);
    }

    /// The header has 11 size slots; the twelfth level has none and is raw.
    #[test]
    fn partial_per_mip_uses_all_eleven_slots() {
        // 2048 px down to 1 px in 8-byte blocks; the last three are one block.
        let mips: Vec<Vec<u8>> = [9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 0]
            .iter()
            .enumerate()
            .map(|(level, &log2_blocks)| vec![level as u8; 8 << (2 * log2_blocks)])
            .collect();
        let (mut packed, mut plain) = pack_per_mip(dds_header(2048, 12, b"DXT1", 0), &mips[..11]);
        packed.extend(&mips[11]);
        plain.extend(&mips[11]);
        assert!(decompress_partial(&packed, plain.len()).unwrap() == plain);
    }

    /// Without the header's mip-count flag the texture is one level, whatever
    /// the count field holds.
    #[test]
    fn dds_level_count_needs_its_flag() {
        let mut header = dds_header(64, 5, b"DXT1", 0);
        assert_eq!(DdsInfo::parse(&header).unwrap().mip_count, 5);
        header[8..12].copy_from_slice(&0x1007u32.to_le_bytes());
        let info = DdsInfo::parse(&header).unwrap();
        assert_eq!((info.mip_count, info.expected_total_size()), (1, Some(128 + 2048)));
    }

    /// The header and LZ4 layout must give exactly the declared size.
    #[test]
    fn partial_header_plus_lz4_of_another_length_is_an_error() {
        let header = [7u8; 128];
        let packed = [&header[..], &lz4_flex::block::compress_with_dict(&[7; 400], &header)].concat();
        assert_eq!(decompress_partial(&packed, 528).unwrap(), [7; 528]);
        for size in [527, 529] {
            assert_eq!(decompress_partial(&packed, size).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }

    /// Entries that nearly are the per-mip layout are refused, not decoded into
    /// a file of the right length with wrong bytes.
    #[test]
    fn partial_per_mip_refuses_what_does_not_add_up() {
        let mips = [vec![0x11; 2048], vec![0x22; 512]];
        let (good, plain) = pack_per_mip(dds_header(64, 2, b"DXT1", 0), &mips);
        assert!(decompress_partial(&good, plain.len()).is_ok());

        type Edit = fn(&mut Vec<u8>);
        let cases: [(&str, Edit); 14] = [
            ("not a DDS", |d| d[0] = b'X'),
            ("unknown FourCC", |d| d[84..88].copy_from_slice(b"ABCD")),
            ("unknown DXGI code", |d| {
                d[84..88].copy_from_slice(b"DX10");
                d[128..132].copy_from_slice(&5u32.to_le_bytes());
            }),
            ("DX10 header cut", |d| {
                d[84..88].copy_from_slice(b"DX10");
                d.truncate(140);
            }),
            ("no pixel format flags", |d| d[80..84].fill(0)),
            ("plain pixels of 0 bits", |d| d[80] = 0x40),
            ("plain pixels of 4 bits", |d| {
                d[80] = 0x40;
                d[88] = 4;
            }),
            ("plain pixels of 136 bits", |d| {
                d[80] = 0x40;
                d[88] = 136;
            }),
            ("another size", |d| d[12] = 32),
            ("one more level", |d| d[28] = 3),
            ("level larger than its raw size", |d| d[0x20..0x24].copy_from_slice(&2100u32.to_le_bytes())),
            ("level past the data", |d| d[0x24..0x28].copy_from_slice(&500u32.to_le_bytes())),
            ("raw levels past the data", |d| d[0x24..0x28].fill(0)),
            ("bytes left over", |d| d.push(0)),
        ];
        for (what, edit) in cases {
            let mut bad = good.clone();
            edit(&mut bad);
            let err = decompress_partial(&bad, plain.len()).err().unwrap_or_else(|| panic!("{what}: decoded"));
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{what}: {err}");
        }

        // 12 bits a pixel has no whole byte size, whatever the levels hold.
        let (odd, plain_odd) = pack_per_mip(dds_header(64, 2, b"", 12), &[vec![1; 64 * 64], vec![2; 32 * 32]]);
        assert!(decompress_partial(&odd, plain_odd.len()).is_err(), "plain pixels of 12 bits");

        // Levels whose LZ4 block holds another length than the level has.
        let (short, _) = pack_per_mip(dds_header(64, 2, b"DXT1", 0), &[mips[0].clone(), vec![0x22; 511]]);
        assert!(decompress_partial(&short, plain.len()).is_err(), "level one byte short");

        // A header that counts no levels has no per-mip layout: this one adds
        // up as a single level that is not there.
        let none = [&dds_header(64, 0, b"DXT1", 0)[..], &[0xFF; 64]].concat();
        assert!(decompress_partial(&none, 128 + 2048).is_err(), "no levels");
    }

    // ── Codec and cipher limits ───────────────────────────────────────

    /// QuickLZ is recognised in a PAMT but has no codec here; the ciphers
    /// other than ChaCha20 likewise.
    #[test]
    fn unsupported_codecs_say_so() {
        assert_eq!(compress(b"x", Compression::QuickLz).unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(decompress(b"x", Compression::QuickLz, 1).unwrap_err().kind(), io::ErrorKind::Unsupported);
        for crypto in [CryptoType::Ice, CryptoType::Aes] {
            let err = process_file(b"x", Compression::None, crypto, &[0; 3], "a").unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Unsupported, "{crypto:?}");
        }
    }

    #[test]
    fn damaged_streams_are_errors() {
        assert_eq!(decompress(&[0xF0], Compression::Lz4, 20).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(decompress(b"not zlib", Compression::Zlib, 20).is_err());
    }

    /// The PAMT flags byte: compression in the low nibble, cipher in the high.
    #[test]
    fn process_file_reports_the_flags_it_used() {
        let flags = |c, k| process_file(b"payload", c, k, &[1, 2, 3], "d/f.bin").unwrap().1;
        assert_eq!(flags(Compression::None, CryptoType::None), 0x00);
        assert_eq!(flags(Compression::Lz4, CryptoType::None), 0x02);
        assert_eq!(flags(Compression::Zlib, CryptoType::ChaCha20), 0x33);
    }

    // ── Builder and extraction ────────────────────────────────────────

    fn builder(dir: &Path, max_chunk_size: u64) -> PackGroupBuilder {
        PackGroupBuilder::new(dir, Compression::None, CryptoType::None, [0, 0, 0], max_chunk_size)
    }

    /// Files spread over several chunks extract back to their own bytes, one in
    /// the archive root included.
    #[test]
    fn extracts_every_file_from_a_chunked_group() {
        let dir = make_tempdir();
        let source = dir.path().join("source.txt");
        std::fs::write(&source, b"read from disk").unwrap();
        let mut b = PackGroupBuilder::new(dir.path(), Compression::Zlib, CryptoType::ChaCha20, [2, 14, 97], 40);
        b.add_file_from_path("", "root.txt", &source).unwrap();
        let mut expected = vec![(String::new(), "root.txt".to_string(), b"read from disk".to_vec())];
        for i in 0..6u8 {
            let data: Vec<u8> = (0..30).map(|j| i.wrapping_mul(37) ^ j).collect();
            let (d, f) = (format!("dir{}", i % 2), format!("f{i}.bin"));
            b.add_file(&d, &f, &data).unwrap();
            expected.push((d, f, data));
        }
        let missing = b.add_file_from_path("", "gone.txt", &dir.path().join("gone.txt")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let pamt = PackMeta::parse(&b.finish().unwrap(), None).unwrap();

        // The PAMT describes the chunk files next to it.
        assert!(pamt.chunks.len() > 1);
        for c in &pamt.chunks {
            let paz = std::fs::read(dir.path().join(format!("{}.paz", c.id))).unwrap();
            assert_eq!((c.size as usize, c.checksum), (paz.len(), checksum::calculate_checksum(&paz)));
        }
        for (d, name, data) in &expected {
            let resolved = pamt.directories.iter().find(|x| x.path == *d).unwrap();
            let file = resolved.files.iter().find(|f| f.name == *name).unwrap();
            let out = extract_file(dir.path(), file, d, &pamt.header.encrypt_info.encrypt_info).unwrap();
            assert_eq!(out, *data, "{d}/{name}");
        }
        assert_eq!(pamt.directories.iter().map(|d| d.files.len()).sum::<usize>(), expected.len());
    }

    /// A chunk may be exactly `max_chunk_size` long; the next byte starts
    /// another.
    #[test]
    fn chunk_is_filled_up_to_the_limit() {
        let dir = make_tempdir();
        let mut b = builder(dir.path(), 10);
        for (name, len) in [("a", 4), ("b", 6), ("c", 1)] {
            b.add_file("d", name, &vec![1; len]).unwrap();
        }
        let pamt = PackMeta::parse(&b.finish().unwrap(), None).unwrap();
        assert_eq!(pamt.chunks.iter().map(|c| (c.id, c.size)).collect::<Vec<_>>(), [(0, 10), (1, 1)]);
    }

    /// Build a one-file group, rewrite its flags byte, and extract the file.
    fn extract_with_flags(dir: &Path, stored: &[u8], size: u32, flags: u8) -> io::Result<Vec<u8>> {
        let mut b = builder(dir, 1 << 20);
        b.add_file("ui", "a.dds", stored).unwrap();
        let mut pamt = PackMeta::parse(&b.finish().unwrap(), None).unwrap();
        pamt.raw_files[0].flags = flags;
        pamt.raw_files[0].uncompressed_size = size;
        let pamt = PackMeta::parse(&pamt.to_bytes_with_checksum().unwrap(), None).unwrap();
        extract_file(dir, &pamt.directories[0].files[0], "ui", &[0, 0, 0])
    }

    /// Compression 1 goes through the partial decoder, and a cipher with no
    /// implementation is named.
    #[test]
    fn extraction_follows_the_flags_byte() {
        let dir = make_tempdir();
        let (packed, plain) = pack_per_mip(dds_header(64, 1, b"DXT5", 0), &[vec![7; 4096]]);
        let size = plain.len() as u32;
        assert!(extract_with_flags(dir.path(), &packed, size, 0x01).unwrap() == plain);
        for (flags, name) in [(0x10, "Ice"), (0x20, "Aes")] {
            let err = extract_with_flags(dir.path(), &packed, size, flags).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Unsupported);
            assert!(err.to_string().contains(name), "{err}");
        }
    }

    /// A chunk that is missing or shorter than the PAMT says is an error that
    /// names the file.
    #[test]
    fn extraction_reports_a_missing_or_short_chunk() {
        let dir = make_tempdir();
        let mut b = builder(dir.path(), 1 << 20);
        b.add_file("d", "a.bin", &[1; 10]).unwrap();
        b.add_file("d", "b.bin", &[2; 10]).unwrap();
        let pamt = PackMeta::parse(&b.finish().unwrap(), None).unwrap();
        let files = &pamt.directories[0].files;
        let paz = dir.path().join("0.paz");

        std::fs::write(&paz, [1; 19]).unwrap();
        assert_eq!(extract_file(dir.path(), &files[0], "d", &[0; 3]).unwrap(), [1; 10]);
        let err = extract_file(dir.path(), &files[1], "d", &[0; 3]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("10..20 runs past the chunk (19 bytes)"), "{err}");

        std::fs::remove_file(&paz).unwrap();
        let err = extract_file(dir.path(), &files[0], "d", &[0; 3]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(err.to_string().contains("0.paz"), "{err}");
    }

    /// Pack `files` as `(dir, name, data)` and read every one back.
    fn assert_group_reads_back(max_chunk_size: u64, files: &[(&str, &str, &[u8])]) {
        for compression in [Compression::None, Compression::Lz4, Compression::Zlib] {
            let dir = make_tempdir();
            let mut b = PackGroupBuilder::new(dir.path(), compression, CryptoType::ChaCha20, [2, 14, 97], max_chunk_size);
            for (d, name, data) in files {
                b.add_file(d, name, data).unwrap();
            }
            let pamt = PackMeta::parse(&b.finish().unwrap(), None).unwrap();
            for (d, name, data) in files {
                let resolved = pamt.directories.iter().find(|x| x.path == *d).unwrap();
                let file = resolved.files.iter().find(|f| f.name == *name).unwrap();
                let out = extract_file(dir.path(), file, d, &[2, 14, 97]).unwrap();
                assert!(out == *data, "{d}/{name} with {compression:?}");
            }
        }
    }

    /// An empty file takes no room, so it never opens a chunk of its own; a
    /// group with nothing else gets one empty chunk for its files to name.
    #[test]
    fn empty_files_read_back() {
        let big = [7u8; 100];
        assert_group_reads_back(10, &[("d", "big.bin", &big), ("d", "none.bin", b"")]);
        assert_group_reads_back(10, &[("d", "none.bin", b""), ("d", "big.bin", &big), ("d", "more.bin", &big)]);
        assert_group_reads_back(10, &[("d", "a.bin", b""), ("e", "b.bin", b"")]);
    }

    #[test]
    fn unusual_names_read_back() {
        let long = format!("top/{}", "d".repeat(254));
        assert_group_reads_back(
            1 << 20,
            &[("資料/é", "日.txt", b"1"), ("資料/è", "旦.txt", b"2"), ("/lead", "x.txt", b"3"), (&long, "y.txt", b"4")],
        );
    }

    /// Paths the name tries or the extension table cannot hold are refused
    /// when they are added, and leave the group as it was.
    #[test]
    fn builder_refuses_paths_a_pamt_cannot_hold() {
        let dir = make_tempdir();
        let mut b = builder(dir.path(), 1 << 20);
        b.add_file("d", "a.bin", b"x").unwrap();
        // A segment below the first shares its length byte with a `/`.
        let below = format!("top/{}", "d".repeat(255));
        let too_long = vec!["d"; 2049].join("/");
        for (d, name) in [(below.as_str(), "a"), (too_long.as_str(), "a"), ("d", "a.b\0c"), ("d\0", "a")] {
            let err = b.add_file(d, name, b"x").unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        let longest = vec!["d"; 2048].join("/");
        b.add_file(&longest, "a", b"x").unwrap();
        let pamt = PackMeta::parse(&b.finish().unwrap(), None).unwrap();
        assert_eq!(pamt.directories.iter().map(|d| d.files.len()).sum::<usize>(), 2);
    }

    /// A group needs a file, and its extension table has 256 entries of which
    /// the first is the empty one.
    #[test]
    fn builder_refuses_what_a_pamt_cannot_hold() {
        let dir = make_tempdir();
        assert_eq!(builder(dir.path(), 100).finish().unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(!dir.path().join("0.pamt").exists());

        let with_extensions = |n: usize| {
            let mut b = builder(dir.path(), 1 << 20);
            for i in 0..n {
                b.add_file("d", &format!("f.e{i}"), b"x").unwrap();
            }
            b.finish()
        };
        let pamt = PackMeta::parse(&with_extensions(255).unwrap(), None).unwrap();
        assert_eq!(pamt.directories[0].files[254].name, "f.e254");
        assert_eq!(with_extensions(256).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}
