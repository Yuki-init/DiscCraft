//! A file's access units read without reading far past each (M6.1013).
//!
//! craft-media reads a megabyte of a program stream from where a unit starts, however small the unit is: to take the
//! pictures and the sound out of 2.4 GB of files, 120 GB were read. The file it is given here ends a little after the
//! unit. A unit that is not whole in that is read from the whole file, as before.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io;

use craft_media::mpegts::{File, Result};
use craft_media::source::ByteSource;

/// How far after the units of a stream those of the others may go on before the next unit is there, beside as much again
/// as the units themselves take.
const BETWEEN_UNITS: u64 = 128 * 1024;

/// A file up to a place in it, noting where it is read first.
struct UpTo<'a, S: ?Sized> {
    /// `None`: nothing can be read, only noted.
    source: Option<&'a S>,
    end: u64,
    first: Cell<Option<u64>>,
}

impl<S: ByteSource + ?Sized> ByteSource for UpTo<'_, S> {
    fn len(&self) -> u64 {
        self.end
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if self.first.get().is_none() {
            self.first.set(Some(offset));
        }
        let after = u64::try_from(buf.len())
            .ok()
            .and_then(|length| offset.checked_add(length));
        match self.source {
            Some(source) if after.is_some_and(|after| after <= self.end) => {
                source.read_at(offset, buf)
            }
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

/// A file read in blocks, of which the last few are kept (M6.1127): units that come many times a second, as teletext's do,
/// are in the same ones, and [`NearUnits`] reads far more than each.
pub(crate) struct Blocks<S> {
    source: S,
    /// Where each begins, and its bytes: the one used last is the first.
    kept: RefCell<VecDeque<(u64, Vec<u8>)>>,
}

/// The size of a block: not more than twice what is read for a unit that stands alone.
const BLOCK: u64 = 256 * 1024;
/// The most blocks kept.
const KEPT: usize = 4;

impl<S> Blocks<S> {
    pub(crate) fn new(source: S) -> Self {
        Self {
            source,
            kept: RefCell::default(),
        }
    }
}

impl<S: ByteSource> ByteSource for Blocks<S> {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let end = || io::Error::from(io::ErrorKind::UnexpectedEof);
        let mut kept = self.kept.borrow_mut();
        let (mut at, mut rest) = (offset, buf);
        while !rest.is_empty() {
            let start = at - at % BLOCK;
            let known = kept.iter().position(|(first, _)| *first == start);
            let block = match known.and_then(|place| kept.remove(place)) {
                Some((_, block)) => block,
                None => {
                    let length = self.source.len().saturating_sub(start).min(BLOCK);
                    let mut block = vec![0; usize::try_from(length).map_err(|_| end())?];
                    self.source.read_at(start, &mut block)?;
                    block
                }
            };
            let within = usize::try_from(at - start).map_err(|_| end())?;
            let there = block.get(within..).unwrap_or_default();
            let count = there.len().min(rest.len());
            if count == 0 {
                return Err(end());
            }
            let (now, later) = rest.split_at_mut(count);
            now.copy_from_slice(there.get(..count).ok_or_else(end)?);
            rest = later;
            at += count as u64;
            kept.push_front((start, block));
            kept.truncate(KEPT);
        }
        Ok(())
    }
}

/// Where unit `unit` of stream `stream` of `file`, which has `length` bytes, is in it: where reading it would begin.
pub(crate) fn place_of(file: &File, length: u64, stream: usize, unit: usize) -> Option<u64> {
    let nothing = UpTo::<[u8]> {
        source: None,
        end: length,
        first: Cell::new(None),
    };
    let _ = file.read_unit(&nothing, stream, unit);
    nothing.first.get()
}

/// The units of stream `stream` of a file, quickest one after another.
pub struct NearUnits<'a, S: ?Sized> {
    source: &'a S,
    file: &'a File,
    stream: usize,
    /// The unit read last, and where in the file reading it began.
    last: Option<(usize, u64)>,
}

impl<'a, S: ByteSource + ?Sized> NearUnits<'a, S> {
    /// The units of stream `stream` of `file`, whose bytes are `source`.
    pub const fn new(source: &'a S, file: &'a File, stream: usize) -> Self {
        Self {
            source,
            file,
            stream,
            last: None,
        }
    }

    /// Unit `unit`, as [`File::read_unit`] gives it.
    ///
    /// # Errors
    ///
    /// Those of [`File::read_unit`].
    pub fn read(&mut self, unit: usize) -> Result<Vec<u8>> {
        if let Some(bytes) = self.read_near(unit) {
            return Ok(bytes);
        }
        self.last = None;
        self.file.read_unit(self.source, self.stream, unit)
    }

    /// The unit from about where it is; `None` when it is not whole there.
    fn read_near(&mut self, unit: usize) -> Option<Vec<u8>> {
        let size = self.file.streams.get(self.stream)?.units.get(unit)?.size;
        let length = self.source.len();
        if self.last.is_none_or(|(last, _)| last > unit) {
            let place = place_of(self.file, length, self.stream, unit)?;
            self.last = Some((unit, place));
        }
        let end = self.end_of(unit)?;
        if end >= length {
            return None;
        }
        let near = UpTo {
            source: Some(self.source),
            end,
            first: Cell::new(None),
        };
        let bytes = self.file.read_unit(&near, self.stream, unit).ok()?;
        self.last = Some((unit, near.first.get()?));
        (u32::try_from(bytes.len()) == Ok(size)).then_some(bytes)
    }

    /// Where in the file unit `unit` has ended in an ordinary file, told from the place of one at or before it.
    fn end_of(&self, unit: usize) -> Option<u64> {
        let (last, at) = self.last?;
        let units = &self.file.streams.get(self.stream)?.units;
        let sizes = units.get(last..=unit)?;
        let bytes: u64 = sizes.iter().map(|unit| u64::from(unit.size)).sum();
        at.checked_add(bytes.checked_mul(2)?)?
            .checked_add(BETWEEN_UNITS)
    }
}

/// Unit `unit` of stream `stream` of `file`, whose bytes are `source`, as [`File::read_unit`] gives it
/// ([`NearUnits`], for one of them).
///
/// # Errors
///
/// Those of [`File::read_unit`].
pub fn read_unit<S: ByteSource + ?Sized>(
    source: &S,
    file: &File,
    stream: usize,
    unit: usize,
) -> Result<Vec<u8>> {
    NearUnits::new(source, file, stream).read(unit)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    /// A file, and how many bytes of it were read.
    struct Counted(Vec<u8>, Cell<usize>);

    impl ByteSource for Counted {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            self.1.set(self.1.get() + buf.len());
            self.0.read_at(offset, buf)
        }
    }

    /// M6.1127: what is read in blocks is what the file holds, and each block is read once while its units are.
    #[test]
    fn units_near_one_another_are_read_once() {
        let length = usize::try_from(BLOCK).unwrap() * 3 + 1_000;
        let bytes: Vec<u8> = (0..length).map(|at| (at % 251) as u8).collect();
        let blocks = Blocks::new(Counted(bytes.clone(), Cell::new(0)));
        let last = length - 130_000;
        for at in (0..last).step_by(2_900).chain([last]) {
            let mut read = vec![0; 130_000];
            blocks.read_at(at as u64, &mut read).unwrap();
            assert!(read == bytes[at..at + 130_000], "{at}");
        }
        assert_eq!(blocks.source.1.get(), length);
        let mut whole = vec![0; length];
        blocks.read_at(0, &mut whole).unwrap();
        assert!(whole == bytes);
        assert!(blocks.read_at(length as u64 - 1, &mut [0; 2]).is_err());
        assert!(blocks.read_at(u64::MAX, &mut [0]).is_err());
    }
}
