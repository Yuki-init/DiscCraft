//! The decoded picture buffer of an H.264 stream (ITU-T H.264 C.2, with the times the PES packets say) and the marking of
//! its reference pictures (8.2.5): never more pictures than the stream and its level say.

use super::super::Severity::{Error, Warning};
use super::avc::{Avc, Coded, MOST_BETWEEN, SAME, frames_allowed};
use super::found::Found;
use super::h264::Sps;

impl Avc {
    /// Checks the pictures a decoder keeps; a line that says how many.
    pub(super) fn check_kept(&self, found: &mut Found) -> String {
        let times = self.decoded();
        let mut kept = Kept::default();
        let (mut most, mut late) = (0, 0);
        // B pictures one after another, the most of them, and those of them that others refer to.
        let (mut between, mut longest, mut inner) = (0, 0, 0);
        for (at, (coded, time)) in self.coded.iter().zip(&times).enumerate() {
            let Some(sps) = self.sps(coded) else {
                continue;
            };
            let held = kept.decode(coded, sps, (*time, time + self.shown_after(coded)));
            most = most.max(held);
            let missing = kept.missing.take();
            let mut say = |key, message: String| {
                found.add(Error, ("level", key), || self.place(at), || message);
            };
            if let Some(number) = missing {
                say(
                    "gap",
                    format!("its frame_num is {number}, not the next one"),
                );
            }
            let allowed = frames_allowed(sps);
            let (reordered, said) = sps.limits.map_or((allowed, allowed), |limits| {
                (limits.reordered, limits.kept.max(1))
            });
            if held > said as usize {
                say(
                    "kept",
                    format!("a decoder keeps {held} pictures; the stream says {said}"),
                );
            }
            if coded.number > 0 {
                continue;
            }
            let behind = self.late_before(at);
            late = late.max(behind);
            if behind > reordered as usize {
                say(
                    "reordered",
                    format!(
                        "{behind} pictures before it are shown after it; the stream says {reordered}"
                    ),
                );
            }
            let b = coded.picture.header.kind == 1;
            between = if b { between + 1 } else { 0 };
            longest = longest.max(between);
            if between == MOST_BETWEEN + 1 {
                found.add(
                    Warning,
                    ("level", "between"),
                    || self.place(at),
                    || format!("more than {MOST_BETWEEN} B pictures one after another"),
                );
            }
            inner += usize::from(b && coded.picture.reference);
        }
        let references = self.sets.sps.iter().map(|sps| sps.references).max();
        format!(
            "a decoder keeps {most} pictures at the most (up to {} to refer to) and up to {late} decoded ahead of one shown before them; {longest} B pictures one after another at the most, {inner} that others refer to",
            references.unwrap_or(0)
        )
    }

    /// How many of the frames decoded just before the one at `at` are shown after it.
    fn late_before(&self, at: usize) -> usize {
        let Some((before, own)) = self
            .coded
            .get(..=at)
            .and_then(|coded| coded.split_last())
            .map(|(own, before)| (before, own))
        else {
            return 0;
        };
        (before.iter().rev())
            .filter(|before| before.number == 0)
            .take(32)
            .filter(|before| before.pts > own.pts)
            .count()
    }
}

/// A frame (or a field without its other one) that a decoder has.
#[derive(Debug, Clone, Copy)]
struct Held {
    frame_num: u32,
    /// Which of its fields others may refer to: 1 the top one, 2 the bottom one.
    fields: u8,
    long: Option<u32>,
    shown: f64,
}

#[derive(Default)]
struct Kept {
    held: Vec<Held>,
    /// The last reference picture's `frame_num`.
    last: Option<u32>,
    /// A `frame_num` that is not behind the one before it.
    missing: Option<u32>,
}

impl Kept {
    /// Decodes a picture at the first of the times, to be shown at the second; how many are kept then.
    fn decode(&mut self, coded: &Coded, sps: &Sps, (now, shown): (f64, f64)) -> usize {
        let picture = &coded.picture;
        let header = &picture.header;
        let most = 1_u32 << sps.frame_num_bits.min(16);
        let second = coded.number > 0;
        if picture.idr && !second {
            for held in &mut self.held {
                held.fields = 0;
            }
        } else if let Some(last) = self.last
            && header.frame_num != last
            && header.frame_num != (last + 1) % most
            && !sps.gaps
        {
            self.missing = Some(header.frame_num);
        }
        if picture.reference && !picture.idr {
            if header.operations.is_empty() {
                self.slide(sps, second, (header.frame_num, most));
            } else {
                self.operate(coded, most);
            }
        }
        self.held
            .retain(|held| held.fields != 0 || held.shown > now + SAME);
        if picture.reference {
            self.last = Some(header.frame_num);
        }
        self.store(coded, shown, shown > now + SAME)
    }

    /// Stores the decoded picture (C.2.4), which is shown at `shown`, `later` than now; how many are kept then.
    fn store(&mut self, coded: &Coded, shown: f64, later: bool) -> usize {
        let header = &coded.picture.header;
        let fields = match header.field {
            _ if !coded.picture.reference => 0,
            None => 3,
            Some(false) => 1,
            Some(true) => 2,
        };
        let first = (self.held.last_mut())
            .filter(|held| coded.number > 0 && held.frame_num == header.frame_num);
        if let Some(first) = first {
            first.fields |= fields;
        } else if coded.picture.reference || later {
            self.held.push(Held {
                frame_num: header.frame_num,
                fields,
                long: header.long_term.then_some(0),
                shown,
            });
        }
        self.held.len()
    }

    /// The sliding window (8.2.5.3).
    fn slide(&mut self, sps: &Sps, second: bool, (frame_num, most): (u32, u32)) {
        let references = self.held.iter().filter(|held| held.fields != 0).count();
        if second || references < sps.references.max(1) as usize {
            return;
        }
        let oldest = (self.held.iter_mut())
            .filter(|held| held.fields != 0 && held.long.is_none())
            .min_by_key(|held| wrapped(held, frame_num, most));
        if let Some(oldest) = oldest {
            oldest.fields = 0;
        }
    }

    /// The marking operations (8.2.5.4).
    fn operate(&mut self, coded: &Coded, most: u32) {
        let header = &coded.picture.header;
        let names = Names {
            frame_num: header.frame_num,
            most,
            field: header.field,
        };
        let own = i64::from(header.frame_num);
        let current = if header.field.is_some() {
            own * 2 + 1
        } else {
            own
        };
        for &(operation, one, two) in &header.operations {
            let short = current - i64::from(one) - 1;
            for held in &mut self.held {
                match operation {
                    1 => held.fields &= !names.fields(held, short, false),
                    2 => held.fields &= !names.fields(held, one.into(), true),
                    3 if names.fields(held, short, false) != 0 => held.long = Some(two),
                    3 if held.long == Some(two) => held.fields = 0,
                    // (`max_long_term_frame_idx_plus1`.)
                    4 if held.long.is_some_and(|long| long >= one) => held.fields = 0,
                    5 => held.fields = 0,
                    _ => {}
                }
            }
        }
    }
}

/// `FrameNumWrap` (8.2.4.1) of `held` for a picture numbered `frame_num`, of `most` numbers.
fn wrapped(held: &Held, frame_num: u32, most: u32) -> i64 {
    let own = i64::from(held.frame_num);
    if held.frame_num > frame_num {
        own - i64::from(most)
    } else {
        own
    }
}

/// What the numbers in a picture's marking operations mean (8.2.4.1).
struct Names {
    frame_num: u32,
    most: u32,
    field: Option<bool>,
}

impl Names {
    /// The fields of `held` that `number` means, a long-term one's or not.
    fn fields(&self, held: &Held, number: i64, long: bool) -> u8 {
        let frame = match (held.long, long) {
            (Some(index), true) => i64::from(index),
            (None, false) => wrapped(held, self.frame_num, self.most),
            _ => return 0,
        };
        let Some(bottom) = self.field else {
            return if frame == number { 3 } else { 0 };
        };
        let own = 1 + u8::from(bottom);
        match number - frame * 2 {
            1 => own,
            0 => 3 - own,
            _ => 0,
        }
    }
}
