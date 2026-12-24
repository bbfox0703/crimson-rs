use std::collections::HashMap;
use std::io;

/// How a trie node names its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrieEncoding {
    /// Through 2.03: `i32` LE absolute offset of the parent, -1 for a root.
    AbsoluteParent,
    /// 2.04+: ULEB128 distance back from this node's start to its parent,
    /// 0 for a root.
    RelativeParent,
}

/// Longest parent chain a name may have. Real names are a handful of
/// segments deep; this only stops a crafted loop or chain.
const MAX_TRIE_DEPTH: usize = 4096;
/// Longest name a chain may resolve to. Real archive paths are a few hundred
/// bytes at most.
pub(super) const MAX_TRIE_STRING: usize = 4096;
/// Intermediate nodes are cached only up to this length (directory prefixes
/// are short), so cache memory stays a small multiple of the buffer even for
/// a crafted deep chain.
const MAX_CACHED_PREFIX: usize = 512;

/// Trie-encoded string buffer used by PAMT files.
///
/// Each entry at a given offset consists of:
///   - parent reference, see [`TrieEncoding`]
///   - string_length: u8
///   - string_data: [u8; string_length]
///
/// To reconstruct a full string, recursively resolve parent entries
/// and concatenate: parent_string + current_string.
#[derive(Debug)]
pub struct TrieStringBuffer {
    data: Vec<u8>,
    encoding: TrieEncoding,
    cache: HashMap<i32, String>,
}

impl TrieStringBuffer {
    /// A buffer in the ≤ 2.03 [`TrieEncoding::AbsoluteParent`] layout.
    #[cfg(test)]
    pub fn new(data: Vec<u8>) -> Self {
        Self::with_encoding(data, TrieEncoding::AbsoluteParent)
    }

    pub fn with_encoding(data: Vec<u8>, encoding: TrieEncoding) -> Self {
        TrieStringBuffer {
            data,
            encoding,
            cache: HashMap::new(),
        }
    }

    /// The parent's offset (-1 for a root) and where the string length sits.
    fn read_parent(&self, offset: i32) -> io::Result<(i32, usize)> {
        let out_of_bounds = || {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "trie offset {} out of bounds (buf len {})",
                    offset,
                    self.data.len()
                ),
            )
        };
        let o = usize::try_from(offset).map_err(|_| out_of_bounds())?;
        match self.encoding {
            TrieEncoding::AbsoluteParent => {
                let raw = self.data.get(o..o + 4).ok_or_else(out_of_bounds)?;
                Ok((i32::from_le_bytes(raw.try_into().unwrap()), o + 4))
            }
            TrieEncoding::RelativeParent => {
                let mut pos = o;
                let mut distance = 0u64;
                let mut shift = 0;
                loop {
                    let byte = *self.data.get(pos).ok_or_else(out_of_bounds)?;
                    pos += 1;
                    distance |= u64::from(byte & 0x7F) << shift;
                    if byte & 0x80 == 0 {
                        break;
                    }
                    shift += 7;
                    if shift > 28 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("trie parent distance at offset {offset} is too long"),
                        ));
                    }
                }
                if distance == 0 {
                    return Ok((-1, pos));
                }
                if distance > o as u64 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("trie parent distance {distance} at offset {offset} underflows"),
                    ));
                }
                Ok((offset - distance as i32, pos))
            }
        }
    }

    /// The full string at `offset`: its ancestors' parts, root first, then
    /// its own. Walks the parent chain in a loop rather than recursively, so a
    /// crafted buffer cannot overflow the stack: a parent that
    /// points back at itself (possible in the absolute encoding), a chain
    /// longer than the buffer could hold (every node takes at least 2 bytes)
    /// or than [`MAX_TRIE_DEPTH`], or a name over [`MAX_TRIE_STRING`] is an
    /// error.
    pub fn get_string(&mut self, offset: i32) -> io::Result<String> {
        if offset == -1 {
            return Ok(String::new());
        }
        if let Some(cached) = self.cache.get(&offset) {
            return Ok(cached.clone());
        }

        let max_chain = (self.data.len() / 2 + 1).min(MAX_TRIE_DEPTH);
        let mut chain: Vec<(i32, String)> = Vec::new();
        let mut prefix = String::new();
        let mut cur = offset;
        while cur != -1 {
            if let Some(cached) = self.cache.get(&cur) {
                prefix = cached.clone();
                break;
            }
            if chain.len() >= max_chain {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("trie parent chain from offset {offset} loops or runs past the buffer"),
                ));
            }
            let (next_offset, len_at) = self.read_parent(cur)?;
            let string_length = *self.data.get(len_at).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("trie offset {} out of bounds (buf len {})", cur, self.data.len()),
                )
            })? as usize;
            let start = len_at + 1;
            let part = self.data.get(start..start + string_length).ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "trie string data out of bounds")
            })?;
            let part = std::str::from_utf8(part)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
                .to_string();
            chain.push((cur, part));
            cur = next_offset;
        }

        let total = prefix.len() + chain.iter().map(|(_, p)| p.len()).sum::<usize>();
        if total > MAX_TRIE_STRING {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("trie name at offset {offset} is {total} bytes long"),
            ));
        }

        // Rebuild from the root side, caching the short prefixes on the way
        // and the requested name itself.
        let mut value = prefix;
        for (node, part) in chain.into_iter().rev() {
            value.push_str(&part);
            if node == offset || value.len() <= MAX_CACHED_PREFIX {
                self.cache.insert(node, value.clone());
            }
        }
        Ok(value)
    }

    /// Returns the raw buffer data (for roundtrip writing).
    #[allow(dead_code)]
    pub fn raw_data(&self) -> &[u8] {
        &self.data
    }
}

// ── Trie Buffer Builder ──────────────────────────────────────────────────

/// Build a trie-encoded string buffer from a list of strings.
///
/// Returns `(buffer, offsets)` where `offsets[i]` is the trie offset for `strings[i]`;
/// the empty string has no node and gets -1, the way the game stores a
/// directory with an empty path.
///
/// Matches the game's native 2.04 format ([`TrieEncoding::RelativeParent`]):
/// 1. Split paths on `/` into directory segments
/// 2. Non-root segments get `/` prepended
/// 3. Siblings at each level are radix-compressed (prefix sharing by whole characters)
///
/// For example, `"gamedata/binary__"` and `"gamedata/binarygimmickchart__"`:
/// - Root segment `"gamedata"` is shared
/// - Children `"/binary__"` and `"/binarygimmickchart__"` share `"/binary"`
/// - Split into: `"/binary"` → `"__"` and `"gimmickchart__"`
pub fn build_trie_buffer(strings: &[&str]) -> (Vec<u8>, Vec<i32>) {
    if strings.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // Phase 1: Build segment-level trie (split on "/")
    let mut seg_root = SegNode {
        children: Vec::new(),
        terminal_indices: Vec::new(),
    };

    for (i, s) in strings.iter().enumerate() {
        let segments: Vec<&str> = if s.is_empty() {
            vec![]
        } else {
            s.split('/').collect()
        };
        seg_insert(&mut seg_root, &segments, i);
    }

    // Phase 2: Serialize with radix compression among siblings
    let mut buffer = Vec::new();
    let mut offsets = vec![-1i32; strings.len()];

    emit_nodes(&seg_root, &mut buffer, &mut offsets);

    (buffer, offsets)
}

// ── Segment trie (phase 1) ───────────────────────────────────────────────

struct SegNode {
    children: Vec<(String, SegNode)>, // (segment_name, child)
    terminal_indices: Vec<usize>,
}

/// Frees the levels below one at a time: the derived drop would recurse once
/// per directory level.
impl Drop for SegNode {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some((_, mut child)) = pending.pop() {
            pending.append(&mut child.children);
        }
    }
}

fn seg_insert(mut node: &mut SegNode, segments: &[&str], string_index: usize) {
    for segment in segments {
        let at = match node.children.iter().position(|(name, _)| name == segment) {
            Some(at) => at,
            None => {
                let child = SegNode { children: Vec::new(), terminal_indices: Vec::new() };
                node.children.push((segment.to_string(), child));
                node.children.len() - 1
            }
        };
        node = &mut node.children[at].1;
    }
    node.terminal_indices.push(string_index);
}

// ── Sibling radix compression + serialization (phase 2) ─────────────────

/// A node in the sibling radix trie.
/// Each node either completes a segment (has `seg_idx`) or is an
/// intermediate shared-prefix node.
struct SibRadix {
    fragment: String,
    children: Vec<SibRadix>,
    /// Index into the parent SegNode's children, if this completes a segment.
    seg_idx: Option<usize>,
}

/// Bytes `a` and `b` share, in whole characters: each node's text has to be
/// UTF-8 of its own.
fn common_prefix_len(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum()
}

fn sib_radix_insert(node: &mut SibRadix, remaining: &str, seg_idx: usize) {
    if remaining.is_empty() {
        node.seg_idx = Some(seg_idx);
        return;
    }

    for i in 0..node.children.len() {
        let prefix_len = common_prefix_len(&node.children[i].fragment, remaining);
        if prefix_len == 0 {
            continue;
        }

        if prefix_len == node.children[i].fragment.len() {
            sib_radix_insert(&mut node.children[i], &remaining[prefix_len..], seg_idx);
            return;
        }

        // Partial match — split
        let shared = node.children[i].fragment[..prefix_len].to_string();
        let child_tail = node.children[i].fragment[prefix_len..].to_string();
        let new_tail = &remaining[prefix_len..];

        let mut old_child = node.children.swap_remove(i);
        old_child.fragment = child_tail;

        let mut split = SibRadix {
            fragment: shared,
            children: vec![old_child],
            seg_idx: None,
        };
        sib_radix_insert(&mut split, new_tail, seg_idx);
        node.children.push(split);
        return;
    }

    node.children.push(SibRadix {
        fragment: remaining.to_string(),
        children: vec![],
        seg_idx: Some(seg_idx),
    });
}

/// A radix node still to be written: the node, its parent's offset, and the
/// siblings its `seg_idx` points into.
type PendingNode<'a> = (SibRadix, i32, &'a [(String, SegNode)]);

/// Write the trie depth-first: a node, then the directory level under the
/// segment it completes, then its radix continuations. A stack instead of
/// recursion, so a deep path cannot overflow the call stack.
fn emit_nodes(root: &SegNode, buffer: &mut Vec<u8>, offsets: &mut [i32]) {
    let mut pending: Vec<PendingNode> = Vec::new();
    push_level(&root.children, -1, true, &mut pending);

    while let Some((node, parent_offset, siblings)) = pending.pop() {
        let my_offset = buffer.len() as i32;
        let distance = if parent_offset < 0 {
            0
        } else {
            (my_offset - parent_offset) as u32
        };
        write_uleb128(distance, buffer);
        let frag_bytes = node.fragment.as_bytes();
        buffer.push(frag_bytes.len() as u8);
        buffer.extend_from_slice(frag_bytes);

        for child in node.children.into_iter().rev() {
            pending.push((child, my_offset, siblings));
        }
        if let Some(ci) = node.seg_idx {
            let seg_node = &siblings[ci].1;
            for &idx in &seg_node.terminal_indices {
                offsets[idx] = my_offset;
            }
            push_level(&seg_node.children, my_offset, false, &mut pending);
        }
    }
}

/// Radix-compress one directory level and queue its nodes, the first on top.
fn push_level<'a>(
    siblings: &'a [(String, SegNode)],
    parent_offset: i32,
    is_root_level: bool,
    pending: &mut Vec<PendingNode<'a>>,
) {
    let mut radix_root = SibRadix {
        fragment: String::new(),
        children: Vec::new(),
        seg_idx: None,
    };
    for (ci, (seg_name, _)) in siblings.iter().enumerate() {
        let fragment = if is_root_level {
            seg_name.clone()
        } else {
            format!("/{seg_name}")
        };
        sib_radix_insert(&mut radix_root, &fragment, ci);
    }

    for child in radix_root.children.into_iter().rev() {
        pending.push((child, parent_offset, siblings));
    }
    // A path starting with `/` has an empty first segment, which gets no node:
    // what is under it starts with its own `/`.
    if let Some(ci) = radix_root.seg_idx {
        push_level(&siblings[ci].1.children, parent_offset, false, pending);
    }
}

fn write_uleb128(mut value: u32, buffer: &mut Vec<u8>) {
    while value >= 0x80 {
        buffer.push((value & 0x7F) as u8 | 0x80);
        value >>= 7;
    }
    buffer.push(value as u8);
}

/// Read a null-terminated C string from a buffer at the given offset.
/// Used by PAPGT for group name resolution.
pub fn read_cstring(buffer: &[u8], offset: usize) -> io::Result<String> {
    let start = offset;
    let mut end = start;
    while end < buffer.len() && buffer[end] != 0 {
        end += 1;
    }
    if end >= buffer.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "unterminated C string",
        ));
    }
    std::str::from_utf8(&buffer[start..end])
        .map(|s| s.to_string())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cstring_read() {
        let buf = b"hello\0world\0";
        assert_eq!(read_cstring(buf, 0).unwrap(), "hello");
        assert_eq!(read_cstring(buf, 6).unwrap(), "world");
    }

    #[test]
    fn test_trie_single_entry() {
        // Entry at offset 0: next_offset=-1, length=5, data="hello"
        let mut buf = Vec::new();
        buf.extend_from_slice(&(-1i32).to_le_bytes()); // next_offset
        buf.push(5); // length
        buf.extend_from_slice(b"hello"); // data
        let mut trie = TrieStringBuffer::new(buf);
        assert_eq!(trie.get_string(0).unwrap(), "hello");
    }

    /// A parent that points back at itself, or a long chain, is an error, not
    /// a recursion that overflows the stack and aborts the process.
    #[test]
    fn test_trie_parent_loop_is_an_error() {
        // Absolute encoding: the node at 0 names itself as its parent.
        let mut buf = 0i32.to_le_bytes().to_vec();
        buf.push(1);
        buf.push(b'a');
        let err = TrieStringBuffer::new(buf).get_string(0).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");

        // Two nodes naming each other.
        let mut buf = 6i32.to_le_bytes().to_vec();
        buf.extend_from_slice(&[1, b'a']);
        buf.extend_from_slice(&0i32.to_le_bytes());
        buf.extend_from_slice(&[1, b'b']);
        assert!(TrieStringBuffer::new(buf).get_string(0).is_err());
    }

    /// A chain as deep as allowed resolves without recursion; one link more
    /// is an error, not a stack overflow.
    #[test]
    fn test_trie_deep_chain_resolves() {
        let build = |depth: usize| {
            let mut buf = Vec::with_capacity(depth * 6);
            let mut parent = -1i32;
            for _ in 0..depth {
                let at = buf.len() as i32;
                buf.extend_from_slice(&parent.to_le_bytes());
                buf.extend_from_slice(&[1, b'x']);
                parent = at;
            }
            (buf, parent)
        };
        let (buf, leaf) = build(MAX_TRIE_DEPTH);
        assert_eq!(TrieStringBuffer::new(buf).get_string(leaf).unwrap().len(), MAX_TRIE_DEPTH);
        let (buf, leaf) = build(MAX_TRIE_DEPTH + 1);
        assert!(TrieStringBuffer::new(buf).get_string(leaf).is_err());
    }

    #[test]
    fn test_build_trie_empty() {
        let (buf, offsets) = build_trie_buffer(&[]);
        assert!(buf.is_empty());
        assert!(offsets.is_empty());
    }

    #[test]
    fn test_build_trie_single() {
        let strings = ["hello"];
        let (buf, offsets) = build_trie_buffer(&strings);
        assert_eq!(offsets.len(), 1);
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert_eq!(trie.get_string(offsets[0]).unwrap(), "hello");
    }

    #[test]
    fn test_build_trie_shared_prefix() {
        let strings = ["path/dir1", "path/dir2", "path/dir1/sub"];
        let (buf, offsets) = build_trie_buffer(&strings);
        assert_eq!(offsets.len(), 3);
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert_eq!(trie.get_string(offsets[0]).unwrap(), "path/dir1");
        assert_eq!(trie.get_string(offsets[1]).unwrap(), "path/dir2");
        assert_eq!(trie.get_string(offsets[2]).unwrap(), "path/dir1/sub");
    }

    #[test]
    fn test_build_trie_no_shared_prefix() {
        let strings = ["alpha", "beta", "gamma"];
        let (buf, offsets) = build_trie_buffer(&strings);
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        for (i, s) in strings.iter().enumerate() {
            assert_eq!(trie.get_string(offsets[i]).unwrap(), *s);
        }
    }

    #[test]
    fn test_build_trie_deep_paths() {
        let strings = ["a/b/c/d", "a/b/c/e", "a/b/f"];
        let (buf, offsets) = build_trie_buffer(&strings);
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        for (i, s) in strings.iter().enumerate() {
            assert_eq!(trie.get_string(offsets[i]).unwrap(), *s);
        }
    }

    #[test]
    fn test_build_radix_trie_game_compatible() {
        // Verify the radix trie matches the game's format: byte-level prefix sharing
        let strings = [
            "gamedata",
            "gamedata/binary__",
            "gamedata/binary__/client",
            "gamedata/binary__/client/bin",
            "gamedata/binary__/misc",
            "gamedata/binarygimmickchart__",
        ];
        let (buf, offsets) = build_trie_buffer(&strings);
        let mut trie = TrieStringBuffer::with_encoding(buf.clone(), TrieEncoding::RelativeParent);

        // All strings should roundtrip correctly
        for (i, s) in strings.iter().enumerate() {
            assert_eq!(trie.get_string(offsets[i]).unwrap(), *s, "string[{}]", i);
        }

        // Verify structure: "gamedata/binary" should be shared between
        // "binary__" and "binarygimmickchart__"
        // Entry 0 should be "gamedata", a root
        assert_eq!(buf[0], 0);
        let len0 = buf[1] as usize;
        assert_eq!(&buf[2..2 + len0], b"gamedata");

        // Entry 1 should be "/binary", its parent one whole entry back
        let off1 = 2 + len0;
        assert_eq!(buf[off1] as usize, off1);
        let len1 = buf[off1 + 1] as usize;
        assert_eq!(&buf[off1 + 2..off1 + 2 + len1], b"/binary");
    }

    #[test]
    fn test_trie_chained() {
        // Entry at offset 0: next_offset=-1, length=4, data="path"
        // Entry at offset 9: next_offset=0, length=5, data="/file"
        let mut buf = Vec::new();
        // Entry 0
        buf.extend_from_slice(&(-1i32).to_le_bytes());
        buf.push(4);
        buf.extend_from_slice(b"path");
        // Entry 1 at offset 9
        buf.extend_from_slice(&(0i32).to_le_bytes());
        buf.push(5);
        buf.extend_from_slice(b"/file");
        let mut trie = TrieStringBuffer::new(buf);
        assert_eq!(trie.get_string(0).unwrap(), "path");
        assert_eq!(trie.get_string(9).unwrap(), "path/file");
    }

    #[test]
    fn test_trie_relative_parent() {
        // The head of a live 2.04 `0008/0.pamt` directory trie.
        let buf = b"\x00\x08gamedata\x0a\x01/\x03\x06binary\x08\x04/bin".to_vec();
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert_eq!(trie.get_string(0).unwrap(), "gamedata");
        assert_eq!(trie.get_string(10).unwrap(), "gamedata/");
        assert_eq!(trie.get_string(13).unwrap(), "gamedata/binary");
        assert_eq!(trie.get_string(21).unwrap(), "gamedata/binary/bin");
        assert_eq!(trie.get_string(-1).unwrap(), "");
    }

    #[test]
    fn test_trie_relative_multibyte_distance() {
        let mut buf = vec![0u8, 200];
        buf.extend_from_slice(&[b'a'; 200]);
        let child = buf.len() as i32;
        buf.extend_from_slice(&[0xCA, 0x01, 1, b'b']); // ULEB128 202
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert_eq!(trie.get_string(child).unwrap().len(), 201);
    }

    #[test]
    fn test_trie_relative_rejects_a_parent_before_the_buffer() {
        let buf = vec![0x05, 1, b'x'];
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert!(trie.get_string(0).is_err());
    }

    #[test]
    fn test_build_trie_empty_string_has_no_node() {
        let strings = ["", "a/b"];
        let (buf, offsets) = build_trie_buffer(&strings);
        assert_eq!(offsets[0], -1);
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert_eq!(trie.get_string(offsets[0]).unwrap(), "");
        assert_eq!(trie.get_string(offsets[1]).unwrap(), "a/b");
    }

    /// One [`TrieEncoding::RelativeParent`] node with a one-byte distance.
    fn node(distance: u8, text: &str) -> Vec<u8> {
        [&[distance, text.len() as u8], text.as_bytes()].concat()
    }

    /// What a damaged buffer can hold where a node should be. Each is an error
    /// of its own kind: missing bytes, or bytes that cannot be a node.
    #[test]
    fn test_trie_damaged_nodes_are_errors() {
        use TrieEncoding::{AbsoluteParent, RelativeParent};
        use io::ErrorKind::{InvalidData, UnexpectedEof};
        let root = (-1i32).to_le_bytes();
        for (what, encoding, buf, offset, kind) in [
            ("negative offset", AbsoluteParent, node(0, "a"), -2, UnexpectedEof),
            ("offset past the end", RelativeParent, node(0, "a"), 3, UnexpectedEof),
            ("parent field cut", AbsoluteParent, root[..3].to_vec(), 0, UnexpectedEof),
            ("no length byte", AbsoluteParent, root.to_vec(), 0, UnexpectedEof),
            ("text cut", RelativeParent, vec![0, 3, b'a', b'b'], 0, UnexpectedEof),
            ("text not UTF-8", RelativeParent, vec![0, 1, 0xFF], 0, InvalidData),
            ("distance cut", RelativeParent, vec![0x80, 0x80], 0, UnexpectedEof),
            ("distance over 32 bits", RelativeParent, vec![0x80, 0x80, 0x80, 0x80, 0x80, 1, 0], 0, InvalidData),
            // Six bytes that add up to 0, which would pass for a root.
            ("padded distance over 32 bits", RelativeParent, vec![0x80, 0x80, 0x80, 0x80, 0x80, 0, 1, b'a'], 0, InvalidData),
        ] {
            let err = TrieStringBuffer::with_encoding(buf, encoding).get_string(offset).unwrap_err();
            assert_eq!(err.kind(), kind, "{what}: {err}");
        }
    }

    /// Names stop at [`MAX_TRIE_STRING`]: 16 links of 255 bytes resolve, 17 are
    /// refused, also when the first 16 come out of the cache.
    #[test]
    fn test_trie_name_length_is_bounded() {
        let text = "n".repeat(255);
        let mut buf = node(0, &text);
        for _ in 1..17 {
            // ULEB128 of 257, then 258: the nodes after the first hold a
            // two-byte distance.
            let distance: [u8; 2] = if buf.len() == 257 { [0x81, 0x02] } else { [0x82, 0x02] };
            buf.extend(distance);
            buf.push(255);
            buf.extend(text.as_bytes());
        }
        let last = buf.len() as i32 - 258;
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        assert_eq!(trie.get_string(last - 258).unwrap().len(), 16 * 255);
        assert_eq!(trie.get_string(last).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// A name reads the same whether its ancestors were resolved before it or
    /// not.
    #[test]
    fn test_trie_resolution_order_does_not_matter() {
        let buf = [node(0, "ui"), node(4, "/icon"), node(7, "_b"), node(11, "_c")].concat();
        let names = [(0, "ui"), (4, "ui/icon"), (11, "ui/icon_b"), (15, "ui/icon_c")];
        for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 3, 0, 1]] {
            let mut trie = TrieStringBuffer::with_encoding(buf.clone(), TrieEncoding::RelativeParent);
            for i in order.into_iter().chain(order) {
                assert_eq!(trie.get_string(names[i].0).unwrap(), names[i].1, "order {order:?}");
            }
        }
        assert_eq!(TrieStringBuffer::new(buf.clone()).raw_data(), buf);
    }

    /// The deepest path a reader accepts builds on a small stack.
    #[test]
    fn test_build_trie_deep_path_needs_little_stack() {
        let build = || {
            let path = "/".repeat(MAX_TRIE_STRING);
            let (buf, offsets) = build_trie_buffer(&[&path]);
            let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
            assert_eq!(trie.get_string(offsets[0]).unwrap(), path);
        };
        std::thread::Builder::new().stack_size(128 << 10).spawn(build).unwrap().join().unwrap();
    }

    /// Every built name reads back, whatever its characters and slashes.
    #[test]
    fn test_build_trie_reads_back_unusual_names() {
        let cases: [&[&str]; 5] = [
            // Siblings that differ in the second or third byte of a character.
            &["é", "è", "日", "旦", "本日", "本旦"],
            &["d/é.x", "d/è.x", "d/éa"],
            // Leading, doubled and trailing slashes.
            &["/a", "/a/b", "/ab", "a"],
            &["/", "//", "", "x"],
            &["a/", "a//b", "a", "//a"],
        ];
        for names in cases {
            let (buf, offsets) = build_trie_buffer(names);
            let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
            let read: Vec<String> = offsets.iter().map(|&o| trie.get_string(o).unwrap()).collect();
            assert_eq!(read, names);
        }
    }

    /// Siblings that are prefixes of one another, in every insertion order,
    /// and a repeated name.
    #[test]
    fn test_build_trie_names_that_are_prefixes_of_others() {
        for strings in [
            ["d/icon_large", "d/icon", "d/ic", "d/icon_small", "d/icon"],
            ["d/ic", "d/icon", "d/icon_large", "d/icon", "d/icon_small"],
            ["d/icon", "d/icon_small", "d/icon", "d/icon_large", "d/ic"],
        ] {
            let (buf, offsets) = build_trie_buffer(&strings);
            // "d", "/ic", "on", "_", "large", "small": each fragment once.
            assert_eq!(buf.len(), 6 * 2 + "d/icon_largesmall".len(), "{strings:?}");
            let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
            for (offset, s) in offsets.iter().zip(strings) {
                assert_eq!(trie.get_string(*offset).unwrap(), s);
            }
        }
    }

    /// Distances of 128 and more take a multi-byte ULEB128.
    #[test]
    fn test_build_trie_writes_long_distances() {
        let far: Vec<String> = (0..100).map(|i| format!("root/{}{i}", char::from(b'a' + i % 26))).collect();
        let strings: Vec<&str> = far.iter().map(String::as_str).collect();
        let (buf, offsets) = build_trie_buffer(&strings);
        assert!(buf.len() > 256);
        let mut trie = TrieStringBuffer::with_encoding(buf, TrieEncoding::RelativeParent);
        for (offset, s) in offsets.iter().zip(&strings) {
            assert_eq!(trie.get_string(*offset).unwrap(), *s);
        }
    }

    #[test]
    fn test_cstring_read_errors() {
        assert_eq!(read_cstring(b"a\0\0", 2).unwrap(), "");
        assert_eq!(read_cstring(b"abc", 0).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(read_cstring(b"abc\0", 9).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(read_cstring(b"\xFF\0", 0).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// 127 is the last distance that fits one ULEB128 byte. A root node of `n`
    /// characters is `n + 2` bytes, which is its child's distance.
    #[test]
    fn test_build_trie_distance_width_changes_at_128() {
        for (n, distance) in [(125, &[0x7F][..]), (126, &[0x80, 0x01][..])] {
            let (buf, offsets) = build_trie_buffer(&[&format!("{}/a", "x".repeat(n))]);
            assert_eq!(offsets, [n as i32 + 2]);
            assert_eq!(buf[n + 2..], [distance, &[2], b"/a"].concat());
        }
    }
}
