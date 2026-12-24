//! An inline condition inside an iteminfo row: `00` for none, or `01`
//! followed by a condition's compiled bytecode, the same bytecode a
//! `conditioninfo` row carries after its leading `00 00`.
//!
//! The bytecode does not say how long it is: each condition function has its
//! own argument layout. A row that holds one is read by trying each length
//! until the rest of the row parses ([`read_item_probed`]). Outside such a
//! probe, [`InlineCondition::read_from`] fails on a condition with bytecode.

use std::cell::RefCell;
use std::io::{self, Write};

use crate::binary::{BinaryRead, BinaryReadTracked, BinaryWrite, FieldRange, check_remaining};

/// Longest bytecode the probe tries.
pub const MAX_INLINE_CONDITION: usize = 1024;

/// Most reads one probe may spend. A wrong length can send the read through
/// bytes that look like another condition, and each one multiplies the search.
const MAX_ATTEMPTS: usize = 200_000;

/// `None` for no condition, or the bytecode after the `01` tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineCondition<'a>(pub Option<&'a [u8]>);

/// The bytecode lengths the current probe attempt assigns, in the order the
/// row's conditions are read.
#[derive(Default)]
struct Probe {
    lengths: Vec<usize>,
    next: usize,
    missing: bool,
}

thread_local! {
    static PROBE: RefCell<Probe> = RefCell::default();
}

fn take_length() -> Option<usize> {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        let len = p.lengths.get(p.next).copied();
        match len {
            Some(_) => p.next += 1,
            None => p.missing = true,
        }
        len
    })
}

fn read_condition<'a>(data: &'a [u8], offset: &mut usize) -> io::Result<InlineCondition<'a>> {
    let at = *offset;
    match u8::read_from(data, offset)? {
        0 => Ok(InlineCondition(None)),
        1 => {
            let len = take_length().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("inline condition at {at}: its length is found only by reading the whole row"),
                )
            })?;
            check_remaining(data, *offset, len)?;
            let code = &data[*offset..*offset + len];
            *offset += len;
            Ok(InlineCondition(Some(code)))
        }
        t => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("inline condition at {at}: tag {t:#04x} (expected 0 or 1)"),
        )),
    }
}

impl<'a> BinaryRead<'a> for InlineCondition<'a> {
    fn read_from(data: &'a [u8], offset: &mut usize) -> io::Result<Self> {
        read_condition(data, offset)
    }
}

impl<'a> BinaryReadTracked<'a> for InlineCondition<'a> {
    fn read_tracked(
        data: &'a [u8],
        offset: &mut usize,
        path: &mut String,
        ranges: &mut Vec<FieldRange>,
    ) -> io::Result<Self> {
        let start = *offset;
        let v = read_condition(data, offset)?;
        ranges.push(FieldRange { path: path.clone(), start, end: *offset, ty: "InlineCondition" });
        Ok(v)
    }
}

impl BinaryWrite for InlineCondition<'_> {
    fn write_to(&self, w: &mut dyn Write) -> io::Result<()> {
        match self.0 {
            None => w.write_all(&[0]),
            Some(code) => {
                w.write_all(&[1])?;
                w.write_all(code)
            }
        }
    }
}

/// Read one row with `read`, which starts at `start` and returns the value and
/// the position after it. A row without a condition is read once. For each
/// condition with bytecode, lengths 1 to [`MAX_INLINE_CONDITION`] are tried in
/// order (depth first when a row holds several), and the first assignment
/// whose read succeeds and that `accept` takes for the end position is kept.
/// `accept` is not consulted for a row without a condition.
pub(crate) fn read_item_probed<T>(
    start: usize,
    read: impl Fn(&mut usize) -> io::Result<T>,
    accept: impl Fn(usize) -> bool,
) -> io::Result<(T, usize)> {
    let attempt = |lengths: &[usize]| {
        PROBE.with(|p| *p.borrow_mut() = Probe { lengths: lengths.to_vec(), next: 0, missing: false });
        let mut off = start;
        let r = read(&mut off);
        let missing = PROBE.with(|p| std::mem::take(&mut *p.borrow_mut()).missing);
        (r.map(|v| (v, off)), missing)
    };
    let (first, missing) = attempt(&[]);
    if !missing {
        return first;
    }
    let first_err = first.err().unwrap_or_else(|| io::Error::other("inline condition probe"));
    let mut lengths = Vec::new();
    let mut budget = MAX_ATTEMPTS;
    search(&mut lengths, &attempt, &accept, &mut budget).ok_or_else(|| {
        io::Error::new(
            first_err.kind(),
            format!("{first_err}; no bytecode length up to {MAX_INLINE_CONDITION} reads the row"),
        )
    })
}

fn search<T>(
    lengths: &mut Vec<usize>,
    attempt: &impl Fn(&[usize]) -> (io::Result<(T, usize)>, bool),
    accept: &impl Fn(usize) -> bool,
    budget: &mut usize,
) -> Option<(T, usize)> {
    for len in 1..=MAX_INLINE_CONDITION {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        lengths.push(len);
        match attempt(lengths) {
            (Ok((v, end)), _) if accept(end) => return Some((v, end)),
            (Err(_), true) => {
                if let Some(found) = search(lengths, attempt, accept, budget) {
                    return Some(found);
                }
            }
            _ => {}
        }
        lengths.pop();
    }
    None
}

#[cfg(feature = "python")]
impl crate::python_traits::ToPyValue for InlineCondition<'_> {
    fn to_py_value(&self, py: pyo3::Python<'_>) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
        use pyo3::IntoPyObject;
        Ok(match self.0 {
            None => py.None(),
            Some(code) => pyo3::types::PyBytes::new(py, code).into_pyobject(py)?.into_any().unbind(),
        })
    }
}

#[cfg(feature = "python")]
impl crate::python_traits::WritePyValue for InlineCondition<'_> {
    fn write_from_py(w: &mut Vec<u8>, obj: &pyo3::Bound<'_, pyo3::PyAny>) -> pyo3::PyResult<()> {
        use pyo3::types::PyAnyMethods;
        if obj.is_none() {
            w.push(0);
        } else {
            let code: Vec<u8> = obj.extract()?;
            w.push(1);
            w.extend_from_slice(&code);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A toy row: a condition, then a u32 that must read 7, then the end.
    fn read_toy(data: &[u8], off: &mut usize) -> io::Result<Option<usize>> {
        let c = InlineCondition::read_from(data, off)?;
        let v = u32::read_from(data, off)?;
        if v != 7 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not 7"));
        }
        Ok(c.0.map(<[u8]>::len))
    }

    #[test]
    fn no_condition_reads_once() {
        let b = [0, 7, 0, 0, 0];
        let (v, end) = read_item_probed(0, |o| read_toy(&b, o), |_| false).unwrap();
        assert_eq!((v, end), (None, 5));
    }

    #[test]
    fn bytecode_length_is_probed_against_the_row_end() {
        let b = [1, 9, 9, 9, 7, 0, 0, 0];
        assert!(read_toy(&b, &mut 0).is_err(), "a plain read cannot know the length");
        let (v, end) = read_item_probed(0, |o| read_toy(&b, o), |e| e == b.len()).unwrap();
        assert_eq!((v, end), (Some(3), 8));
        let mut out = Vec::new();
        InlineCondition(Some(&b[1..4])).write_to(&mut out).unwrap();
        assert_eq!(out, b[..4]);
    }

    #[test]
    fn unreadable_row_is_an_error() {
        let b = [1, 9, 9, 9, 8, 0, 0, 0];
        assert!(read_item_probed(0, |o| read_toy(&b, o), |e| e == b.len()).is_err());
        assert!(InlineCondition::read_from(&[2], &mut 0).is_err());
    }

    /// The tracked read records one range over the tag and the bytecode.
    #[test]
    fn tracked_read_covers_tag_and_bytecode() {
        let b = [0xEE, 1, 5, 6, 0xEE];
        let read = |o: &mut usize| {
            let mut ranges = Vec::new();
            let c = InlineCondition::read_tracked(&b, o, &mut "p.cond".to_owned(), &mut ranges)?;
            Ok((c, ranges))
        };
        let ((c, ranges), end) = read_item_probed(1, read, |end| end == 4).unwrap();
        assert_eq!((c, end), (InlineCondition(Some(&[5, 6])), 4));
        let r = &ranges[0];
        assert_eq!((ranges.len(), r.path.as_str(), r.start, r.end, r.ty), (1, "p.cond", 1, 4, "InlineCondition"));
    }

    /// Bytecode is probed up to `MAX_INLINE_CONDITION` bytes and no further.
    #[test]
    fn bytecode_longer_than_the_limit_is_an_error() {
        let row = |len: usize| [&[1u8][..], &vec![9; len], &[7, 0, 0, 0]].concat();
        let read = |b: &[u8]| read_item_probed(0, |o| read_toy(b, o), |e| e == b.len()).map(|v| v.0);
        assert_eq!(read(&row(MAX_INLINE_CONDITION)).unwrap(), Some(MAX_INLINE_CONDITION));
        let e = read(&row(MAX_INLINE_CONDITION + 1)).unwrap_err();
        assert!(e.to_string().contains("no bytecode length up to 1024"), "{e}");
    }

    /// Each wrong length that lands on a `01` byte costs a whole search of the
    /// next condition; the budget covers rows with several of those.
    #[test]
    fn second_condition_is_found_after_costly_wrong_lengths() {
        let first = [1, 1, 1, 1, 1, 9];
        let second = [5, 9, 9];
        let row = [&[1u8][..], &first, &[1], &second, &[7, 0, 0, 0]].concat();
        let read = |o: &mut usize| {
            let a = InlineCondition::read_from(&row, o)?;
            let b = InlineCondition::read_from(&row, o)?;
            // The code of the second condition opens with 5.
            if !b.0.is_some_and(|code| code[0] == 5) || u32::read_from(&row, o)? != 7 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "not the row"));
            }
            Ok((a, b))
        };
        let (got, end) = read_item_probed(0, read, |e| e == row.len()).unwrap();
        assert_eq!((got, end), ((InlineCondition(Some(&first)), InlineCondition(Some(&second))), row.len()));
    }

    /// Bytes that look like conditions everywhere would branch without end; the
    /// search gives up after its budget of reads.
    #[test]
    fn hostile_nesting_stops_at_the_read_budget() {
        let b = vec![1u8; 4096];
        let reads = std::cell::Cell::new(0usize);
        let read = |o: &mut usize| -> io::Result<()> {
            reads.set(reads.get() + 1);
            for _ in 0..4 {
                InlineCondition::read_from(&b, o)?;
            }
            Err(io::Error::new(io::ErrorKind::InvalidData, "never a row"))
        };
        assert!(read_item_probed(0, read, |_| true).is_err());
        assert_eq!(reads.get(), 1 + MAX_ATTEMPTS, "the first read, then the budget");
    }
}
