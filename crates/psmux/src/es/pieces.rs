//! The frames of a sound stream that comes in pieces (a container's samples or packets, or the parts a file is read in):
//! one may go on from a piece into the next, and the times are those of the pieces.

use std::ops::Range;

/// What of the pieces taken so far is not done with.
#[derive(Debug, Default)]
pub struct Pieces {
    bytes: Vec<u8>,
    /// Where each of the pieces in `bytes` starts, and its time until a frame has it.
    starts: Vec<(usize, Option<i64>)>,
}

impl Pieces {
    /// How many bytes wait for the rest of their frame.
    #[must_use]
    pub fn held(&self) -> usize {
        self.bytes.len()
    }

    /// Forgets what waits.
    pub fn clear(&mut self) {
        self.bytes.clear();
        self.starts.clear();
    }

    /// Takes `piece`, which is heard at `time` when it names one, and gives the whole frames there are so far: each with
    /// the time of its piece when it is the first one that starts in it. `whole` tells where the whole frames in some
    /// bytes are, and how many of those bytes need not be looked at again when more come.
    pub fn take(
        &mut self,
        piece: &[u8],
        time: Option<i64>,
        whole: impl FnOnce(&[u8]) -> (Vec<Range<usize>>, usize),
    ) -> Vec<(Option<i64>, Vec<u8>)> {
        self.starts.push((self.bytes.len(), time));
        self.bytes.extend_from_slice(piece);
        let (frames, used) = whole(&self.bytes);
        let mut out = Vec::with_capacity(frames.len());
        for range in frames {
            let before = self
                .starts
                .partition_point(|(start, _)| *start <= range.start);
            let its = before.checked_sub(1);
            let its = its.and_then(|piece| self.starts.get_mut(piece));
            let time = its.and_then(|(_, time)| time.take());
            out.push((time, self.bytes.get(range).unwrap_or_default().to_vec()));
        }
        // The pieces that go on behind what is done with.
        let gone = self.starts.partition_point(|(start, _)| *start <= used);
        let _ = self.starts.drain(..gone.saturating_sub(1));
        for (start, _) in &mut self.starts {
            *start = start.saturating_sub(used);
        }
        let _ = self.bytes.drain(..used.min(self.bytes.len()));
        out
    }
}
