use std::io::{self, Write};

use super::{BinaryRead, BinaryReadTracked, BinaryWrite, FieldRange, pop_path, push_index};

impl<'a> BinaryRead<'a> for [f32; 3] {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        Ok([
            f32::read_from(data, offset)?,
            f32::read_from(data, offset)?,
            f32::read_from(data, offset)?,
        ])
    }
}

impl BinaryWrite for [f32; 3] {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        for v in self {
            v.write_to(w)?;
        }
        Ok(())
    }
}

impl<'a> BinaryRead<'a> for [u32; 2] {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        Ok([u32::read_from(data, offset)?, u32::read_from(data, offset)?])
    }
}

impl BinaryWrite for [u32; 2] {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        for v in self {
            v.write_to(w)?;
        }
        Ok(())
    }
}

impl<'a> BinaryRead<'a> for [u32; 4] {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        Ok([
            u32::read_from(data, offset)?,
            u32::read_from(data, offset)?,
            u32::read_from(data, offset)?,
            u32::read_from(data, offset)?,
        ])
    }
}

impl BinaryWrite for [u32; 4] {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        for v in self {
            v.write_to(w)?;
        }
        Ok(())
    }
}

// ── 12 × u16 (Crimson Desert ItemInfo `inventory_info_list`) ───────────────
//
// The item's inventory slots, stored at the item end. Each element is an
// `InventoryKey` (u16); 0xFF marks an unused slot. The item layout is
// described in `src/item_info/item.rs`.

impl<'a> BinaryRead<'a> for [u16; 12] {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        let mut out = [0u16; 12];
        for slot in out.iter_mut() {
            *slot = u16::read_from(data, offset)?;
        }
        Ok(out)
    }
}

impl BinaryWrite for [u16; 12] {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        for v in self {
            v.write_to(w)?;
        }
        Ok(())
    }
}

impl<'a> BinaryRead<'a> for [u8; 3] {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        super::check_remaining(data, *offset, 3)?;
        let arr = [data[*offset], data[*offset + 1], data[*offset + 2]];
        *offset += 3;
        Ok(arr)
    }
}

impl BinaryWrite for [u8; 3] {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        w.write_all(self)
    }
}


// ── Fixed-size array tracked reads ──────────────────────────────────────────
// Each element is reported as `<path>[i]` so the byte layout is preserved.

impl<'a> BinaryReadTracked<'a> for [f32; 3] {
    fn read_tracked(
        data: &'a [u8],
        offset: &mut usize,
        path: &mut String,
        ranges: &mut Vec<FieldRange>,
    ) -> io::Result<Self> {
        let mut out = [0f32; 3];
        for (i, slot) in out.iter_mut().enumerate() {
            let saved = push_index(path, i);
            *slot = f32::read_tracked(data, offset, path, ranges)?;
            pop_path(path, saved);
        }
        Ok(out)
    }
}

impl<'a> BinaryReadTracked<'a> for [u32; 4] {
    fn read_tracked(
        data: &'a [u8],
        offset: &mut usize,
        path: &mut String,
        ranges: &mut Vec<FieldRange>,
    ) -> io::Result<Self> {
        let mut out = [0u32; 4];
        for (i, slot) in out.iter_mut().enumerate() {
            let saved = push_index(path, i);
            *slot = u32::read_tracked(data, offset, path, ranges)?;
            pop_path(path, saved);
        }
        Ok(out)
    }
}

impl<'a> BinaryReadTracked<'a> for [u32; 2] {
    fn read_tracked(
        data: &'a [u8],
        offset: &mut usize,
        path: &mut String,
        ranges: &mut Vec<FieldRange>,
    ) -> io::Result<Self> {
        let mut out = [0u32; 2];
        for (i, slot) in out.iter_mut().enumerate() {
            let saved = push_index(path, i);
            *slot = u32::read_tracked(data, offset, path, ranges)?;
            pop_path(path, saved);
        }
        Ok(out)
    }
}

impl<'a> BinaryReadTracked<'a> for [u16; 12] {
    fn read_tracked(
        data: &'a [u8],
        offset: &mut usize,
        path: &mut String,
        ranges: &mut Vec<FieldRange>,
    ) -> io::Result<Self> {
        let mut out = [0u16; 12];
        for (i, slot) in out.iter_mut().enumerate() {
            let saved = push_index(path, i);
            *slot = u16::read_tracked(data, offset, path, ranges)?;
            pop_path(path, saved);
        }
        Ok(out)
    }
}

impl<'a> BinaryReadTracked<'a> for [u8; 3] {
    fn read_tracked(
        data: &'a [u8],
        offset: &mut usize,
        path: &mut String,
        ranges: &mut Vec<FieldRange>,
    ) -> io::Result<Self> {
        let mut out = [0u8; 3];
        for (i, slot) in out.iter_mut().enumerate() {
            let saved = push_index(path, i);
            *slot = u8::read_tracked(data, offset, path, ranges)?;
            pop_path(path, saved);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::binary::codec_check::{check, framed};

    /// Fixed arrays are their elements back to back with no count, and every
    /// element is its own leaf.
    #[test]
    fn fixed_arrays_are_elements_back_to_back() {
        let floats = framed(&[0, 0, 0x80, 0x3F, 0, 0, 0, 0xC0, 0, 0, 0, 0x3F]);
        let v: [f32; 3] = check(&floats, &[("row[0]", 4, "f32"), ("row[1]", 4, "f32"), ("row[2]", 4, "f32")]);
        assert_eq!(v, [1.0, -2.0, 0.5]);

        let v: [u32; 2] = check(&framed(&[1, 0, 0, 0, 0, 1, 0, 0]), &[("row[0]", 4, "u32"), ("row[1]", 4, "u32")]);
        assert_eq!(v, [1, 256]);

        let v: [u32; 4] = check(
            &framed(&[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 4]),
            &[("row[0]", 4, "u32"), ("row[1]", 4, "u32"), ("row[2]", 4, "u32"), ("row[3]", 4, "u32")],
        );
        assert_eq!(v, [1, 2, 3, 0x0400_0000]);

        let v: [u8; 3] = check(&framed(&[9, 8, 7]), &[("row[0]", 1, "u8"), ("row[1]", 1, "u8"), ("row[2]", 1, "u8")]);
        assert_eq!(v, [9, 8, 7]);

        // Twelve inventory slots, the last eight unused.
        let mut bytes = vec![1, 0, 2, 0, 3, 0, 0, 4];
        bytes.extend([0xFF, 0].repeat(8));
        let paths: Vec<String> = (0..12).map(|i| format!("row[{i}]")).collect();
        let leaves: Vec<_> = paths.iter().map(|p| (p.as_str(), 2, "u16")).collect();
        let v: [u16; 12] = check(&framed(&bytes), &leaves);
        assert_eq!(v, [1, 2, 3, 0x0400, 255, 255, 255, 255, 255, 255, 255, 255]);
    }
}
