//! M6.1027: the H.264 encoder's streams, kept to what a Blu-ray player's buffer holds at the maximum bit rate.
//!
//! The encoder (craft-video's) lets its quantiser fall to almost nothing in pictures that cost nothing, such as black. When
//! there is suddenly much in them without a cut (a film that fades in from black), the next pictures are coded with that
//! quantiser and take several times the maximum rate: 57 Mbit of a buffer of 30 in a second. The player gets them late, and
//! the picture stands still. Nothing the encoder can be told keeps it from that, so what it made is looked over: the groups
//! of pictures that do not fit are encoded again, all at one quantiser, the finest at which they do (it is looked for with a
//! few trials; the same size in two passes looked a little worse). A stream that fits stays as it is.
//!
//! M6.1159: the same for a picture that is larger than the level allows one to be ([`Buffer::room`]): a photograph full of
//! detail, which a slideshow's encoder makes as fine as there is room in the buffer, or the first picture of a scene.
//!
//! The new groups take the old ones' place in the file. They are never larger; the rest is zeros, which may stand before any
//! start code (ITU-T H.264 B.1), and belongs to no access unit.

use std::ops::Range;

use super::AccessUnit;
use crate::TranscodeError;
use crate::h264_hrd::{BIT_RATE, CPB_SIZE, nals};

/// The bits left free of the buffer by the groups that are encoded again.
const SPARE: i64 = 500_000;
/// The bytes an access unit gets on its way onto the disc, at most (the messages of [`crate::h264_hrd`]).
const MESSAGES: i64 = 64;
/// The most groups that are encoded again together: some seconds of the video.
const MOST_GROUPS: usize = 8;
/// The groups before the ones that do not fit are encoded again, too, while these would have to get smaller than that.
const SMALLER: f64 = 0.85;
/// The quantiser of the first trial, and how many there are at most.
const FIRST_TRIAL: u8 = 26;
const TRIALS: usize = 8;
/// Groups that could be no larger than that many times their size are fine enough: it is what a step of the quantiser makes.
const ENOUGH: f64 = 1.12;
/// The coarsest quantiser there is.
const COARSEST: u8 = 51;

/// A player's buffer, and how fast it is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Buffer {
    /// Bits.
    size: i64,
    /// Bits a second.
    rate: i64,
    /// The bytes an access unit gets on its way onto the disc, at most.
    added: i64,
    /// The macroblocks of a frame of H.264; 0 for MPEG-2, whose levels have no limit for a picture alone.
    blocks: i64,
    /// How long after its first field an interlaced stream's frame has its second one (90 kHz); 0 for frames.
    field: i64,
}

/// The most bits a second of time is for the pictures of level 4.1 (ITU-T H.264 A.3.1 d, A.3.3 j): 384 samples of each of
/// 245,760 macroblocks, compressed to a half at the least.
const LEVEL_RATE: i64 = 384 * 8 * 245_760 / 2;

/// The most bytes the first picture of a stream at level 4.1 has that is a frame of `width` by `height` (A.3.1 c, A.3.3 i).
pub(super) fn largest_first(width: u32, height: u32) -> i64 {
    blocks(width, height) * 384 / 2
}

/// The macroblocks of a frame; for a small one as many as take the least time between pictures (1/172 s).
fn blocks(width: u32, height: u32) -> i64 {
    let across = |size: u32| i64::from(size.div_ceil(16));
    (across(width) * across(height)).max(245_760 / 172)
}

impl Buffer {
    /// The buffer of a stream of at most `kbps`. Of an interlaced stream's frame, the second field's bits may come no earlier
    /// than half a frame after the first one's: `field` is how long that is (90 kHz).
    pub(super) fn new(kbps: u32, field: Option<i64>, (width, height): (u32, u32)) -> Self {
        let most = i64::from(BIT_RATE);
        let late = field.map_or(0, |field| field.saturating_mul(most) / 90_000);
        Self {
            size: i64::from(CPB_SIZE).saturating_sub(late),
            rate: i64::from(kbps).saturating_mul(1000).clamp(1, most),
            added: MESSAGES,
            blocks: blocks(width, height),
            field: field.unwrap_or(0).max(0),
        }
    }

    /// M6.1030: the buffer of `bits` of an MPEG-2 stream of at most `kbps`. Its encoder fills it to the last bit, counted in
    /// pictures: the times here are rounded, so it gets as much more as comes in a few of their ticks.
    pub(super) fn of_mpeg2(bits: u64, kbps: u32) -> Self {
        let all = Self::new(kbps, None, (0, 0));
        let size = i64::try_from(bits).unwrap_or(i64::MAX);
        Self {
            size: size.saturating_add(all.rate / 90_000 * 8),
            added: 0,
            blocks: 0,
            ..all
        }
    }

    /// The same buffer, whatever a picture alone has.
    pub(super) fn alone(self) -> Self {
        Self { blocks: 0, ..self }
    }

    /// The bits of an access unit.
    fn bits(self, unit: &AccessUnit) -> i64 {
        (i64::from(unit.len) + self.added) * 8
    }

    /// M6.1159: how much of their size (1: all of it) the level allows the pictures of an access unit of `len` bytes, the first
    /// `first` of them its first field's if it is two (0: it is a frame). Each may be as large as the time since the picture
    /// before it allows: `passed` is the time since the access unit before (`None`: there is none), `behind_two` whether that
    /// one was two fields, the second of which came later.
    fn room(self, passed: Option<i64>, behind_two: bool, (len, first): (u32, u32)) -> f64 {
        if self.blocks == 0 {
            return f64::MAX;
        }
        let most = |time: i64| time.clamp(0, 90_000) * LEVEL_RATE / 90_000;
        let of = |bytes: u32, most: i64| most as f64 / ((i64::from(bytes) + self.added) * 8) as f64;
        let parts = if first > 0 { 2 } else { 1 };
        let own = passed.map_or(self.blocks * 384 * 4 / parts, |passed| {
            most(passed.saturating_sub(if behind_two { self.field } else { 0 }))
        });
        if first == 0 {
            return of(len, own);
        }
        of(first, own).min(of(len.saturating_sub(first), most(self.field)))
    }

    /// M6.1159: the bytes of the first field of each of `units` that was coded as two pictures, a field each (0: as a frame), as
    /// far as it matters: of those that are too large if it came right behind a second field, and of those before them.
    /// `read` gets the bytes of one.
    pub(super) fn firsts(
        self,
        units: &[AccessUnit],
        read: &mut dyn FnMut(&AccessUnit) -> Option<Vec<u8>>,
    ) -> Vec<u32> {
        let mut firsts = vec![0; units.len()];
        if self.field == 0 {
            return firsts;
        }
        let large = |unit: &AccessUnit| self.room(Some(self.field), false, (unit.len, 0)) < 1.0;
        for (number, unit) in units.iter().enumerate() {
            let next = units.get(number.saturating_add(1));
            if (large(unit) || next.is_some_and(large))
                && let Some(first) = firsts.get_mut(number)
            {
                *first = read(unit).map_or(0, |data| first_field(&data));
            }
        }
        firsts
    }
}

/// The bytes of the first picture of the access units `unit` (Annex B) of a frame's two fields; 0 for a frame.
fn first_field(unit: &[u8]) -> u32 {
    let nals = nals(unit, false);
    let mut delimiters = nals.iter().filter(|nal| nal.kind == 9);
    let second = delimiters.nth(1).map_or(0, |nal| nal.from);
    u32::try_from(second).unwrap_or(0)
}

/// Groups of pictures encoded again: their bytes, and their access units in them, and the bytes of each one's first field
/// ([`Buffer::firsts`]).
pub(super) struct Made {
    pub(super) data: Vec<u8>,
    pub(super) units: Vec<AccessUnit>,
    pub(super) firsts: Vec<u32>,
}

impl Made {
    pub(super) fn of(data: Vec<u8>, units: Vec<AccessUnit>) -> Self {
        let firsts = units
            .iter()
            .map(|unit| bytes(&data, unit).map_or(0, first_field));
        Self {
            firsts: firsts.collect(),
            units,
            data,
        }
    }
}

/// The bytes of `unit` in its stream `data`.
pub(super) fn bytes<'a>(data: &'a [u8], unit: &AccessUnit) -> Option<&'a [u8]> {
    let start = usize::try_from(unit.offset).ok()?;
    data.get(start..start.checked_add(usize::try_from(unit.len).ok()?)?)
}

/// Encodes the pictures of a range again, at a quantiser.
pub(super) type Encode<'a> =
    dyn FnMut(Range<usize>, u8) -> Result<Option<Made>, TranscodeError> + 'a;
/// Puts bytes in the place of those of a range of the stream.
pub(super) type Put<'a> = dyn FnMut(Range<u64>, &[u8]) -> Result<(), TranscodeError> + 'a;

/// The access units of a stream, the bytes of their first fields ([`Buffer::firsts`]; none: they are all frames), and the buffer
/// they go through.
#[derive(Clone, Copy)]
struct Stream<'a> {
    units: &'a [AccessUnit],
    firsts: &'a [u32],
    buffer: Buffer,
}

/// The sizes (bits) of access units, and how much of them the level allows all of them.
struct Sizes {
    bits: Vec<i64>,
    room: f64,
}

/// A unit that is not all there when it is decoded, or is too large by itself.
struct Late {
    unit: usize,
    /// The last unit before it (or itself) that the buffer was full for.
    full: usize,
}

/// Whether the buffer holds `units`, whose first fields have `firsts` bytes ([`Buffer::firsts`]; none: they are all frames).
pub(super) fn fits(units: &[AccessUnit], firsts: &[u32], buffer: Buffer) -> bool {
    let stream = Stream {
        units,
        firsts,
        buffer,
    };
    late(stream, 0).is_none()
}

/// The bits that come between the access unit before `unit` and it.
fn coming(units: &[AccessUnit], unit: usize, buffer: Buffer) -> i64 {
    let time = |unit: usize| units.get(unit).map_or(0, |unit| unit.dts);
    let Some(before) = unit.checked_sub(1) else {
        return 0;
    };
    let passed = time(unit).saturating_sub(time(before)).clamp(0, 90_000);
    passed.saturating_mul(buffer.rate) / 90_000
}

/// The first unit, from `from` on, that comes late or is too large.
fn late(stream: Stream<'_>, from: usize) -> Option<Late> {
    let Stream { units, buffer, .. } = stream;
    let mut held = buffer.size;
    let mut full = 0;
    for (number, unit) in units.iter().enumerate() {
        let before = held.saturating_add(coming(units, number, buffer));
        if before >= buffer.size {
            full = number;
        }
        let size = buffer.bits(unit);
        held = before.min(buffer.size).saturating_sub(size);
        if stream.room(number) < 1.0 && number >= from {
            // (Its own group alone has to get smaller.)
            return Some(Late {
                unit: number,
                full: number,
            });
        }
        if held < 0 {
            if number >= from {
                return Some(Late { unit: number, full });
            }
            // The player waits for it.
            held = 0;
        }
    }
    None
}

impl Stream<'_> {
    /// The bytes of the first field of unit `unit` (0: it is a frame).
    fn first(&self, unit: usize) -> u32 {
        self.firsts.get(unit).copied().unwrap_or(0)
    }

    /// How much of its size the level allows unit `unit` ([`Buffer::room`]).
    fn room(&self, unit: usize) -> f64 {
        let of = |unit: usize| self.units.get(unit);
        let before = unit.checked_sub(1);
        let passed = before.and_then(|before| of(unit)?.dts.checked_sub(of(before)?.dts));
        let behind_two = before.is_some_and(|before| self.first(before) > 0);
        let len = of(unit).map_or(0, |unit| unit.len);
        self.buffer
            .room(passed, behind_two, (len, self.first(unit)))
    }

    /// The sizes of `made`, whose first fields have `firsts` bytes, in the place of the units from `start` on.
    fn sizes(&self, start: usize, made: &[AccessUnit], firsts: &[u32]) -> Sizes {
        // (The unit before them is the stream's.)
        let lead = start.saturating_sub(1)..start;
        let own = |unit: &AccessUnit| unit.clone();
        let units = self.units.get(lead.clone()).unwrap_or_default().iter();
        let units: Vec<AccessUnit> = units.chain(made).map(own).collect();
        let behind = firsts.iter().copied().chain(std::iter::repeat(0));
        let firsts: Vec<u32> = lead
            .clone()
            .map(|unit| self.first(unit))
            .chain(behind.take(made.len()))
            .collect();
        let placed = Stream {
            units: &units,
            firsts: &firsts,
            buffer: self.buffer,
        };
        let rooms = (lead.len()..units.len()).map(|unit| placed.room(unit));
        Sizes {
            bits: made.iter().map(|unit| self.buffer.bits(unit)).collect(),
            room: rooms.fold(f64::MAX, f64::min),
        }
    }

    /// The sizes of the units `range` as they are.
    fn own_sizes(&self, range: &Range<usize>) -> Sizes {
        let units = self.units.get(range.clone()).unwrap_or_default();
        let firsts: Vec<u32> = range.clone().map(|unit| self.first(unit)).collect();
        self.sizes(range.start, units, &firsts)
    }

    /// The units that start a group of pictures nothing before is shown after, as [`crate::hd`] makes all of them: the
    /// pictures before one are those of the units before it. The first is 0.
    fn groups(&self) -> Vec<usize> {
        let mut shown = i64::MIN;
        let mut groups = Vec::new();
        for (number, unit) in self.units.iter().enumerate() {
            if unit.keyframe && shown < unit.pts {
                groups.push(number);
            }
            shown = shown.max(unit.pts);
        }
        groups
    }

    /// What is in the buffer when `unit` was decoded (all of it when it is the one before the first).
    fn held_after(&self, unit: Option<usize>) -> i64 {
        let Some(last) = unit else {
            return self.buffer.size;
        };
        let mut held = self.buffer.size;
        for (number, unit) in self.units.iter().enumerate().take(last.saturating_add(1)) {
            let before = held.saturating_add(coming(self.units, number, self.buffer));
            held = before
                .min(self.buffer.size)
                .saturating_sub(self.buffer.bits(unit))
                .max(0);
        }
        held
    }

    /// What the buffer has to hold when `unit` is decoded for none from it on to come late, as far as the buffer itself is
    /// large enough.
    fn wanted(&self, unit: usize) -> i64 {
        let mut missing = 0_i64;
        let mut wanted = 0_i64;
        for (number, own) in self.units.iter().enumerate().skip(unit) {
            if number > unit {
                missing = missing.saturating_sub(coming(self.units, number, self.buffer));
                if missing <= 0 {
                    break;
                }
            }
            missing = missing.saturating_add(self.buffer.bits(own));
            wanted = wanted.max(missing);
            if wanted >= self.buffer.size {
                break;
            }
        }
        wanted
    }

    /// How much of their size the access units of `sizes` (in the place of the stream's `range`) may have (1: all of it) for the
    /// buffer to hold them and leave what those behind them want, for them to be no larger than the old ones, and for the
    /// level to allow each of them.
    fn share(&self, range: &Range<usize>, sizes: &Sizes) -> f64 {
        let held = self.held_after(range.start.checked_sub(1));
        // (No more than two thirds: a group that wants more is one to encode again itself.)
        let behind = if range.end < self.units.len() {
            let wanted = self.wanted(range.end).min(self.buffer.size / 3 * 2);
            wanted.saturating_sub(coming(self.units, range.end, self.buffer))
        } else {
            0
        };
        let old: i64 = self
            .units
            .get(range.clone())
            .unwrap_or_default()
            .iter()
            .map(|unit| self.buffer.bits(unit))
            .sum();
        let holds = |share: f64| {
            let mut held = held;
            let mut all = 0_i64;
            for (number, size) in range.clone().zip(&sizes.bits) {
                // `as` saturates.
                let size = (*size as f64 * share) as i64;
                let before = held.saturating_add(coming(self.units, number, self.buffer));
                held = before.min(self.buffer.size).saturating_sub(size);
                all = all.saturating_add(size);
                if held < SPARE {
                    return false;
                }
            }
            held >= SPARE.max(behind) && all <= old
        };
        let (mut low, mut high) = (0.0, sizes.room.min(8.0));
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if holds(middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        low
    }

    /// The groups to encode again for `late`, as the units they are: those up to it that have to get smaller, as many as it
    /// takes for them to lose little, and those behind it that want almost all of the buffer.
    fn stretch(&self, groups: &[usize], late: &Late) -> Option<Range<usize>> {
        let of = |unit: usize| {
            groups
                .partition_point(|start| *start <= unit)
                .checked_sub(1)
        };
        let start = |group: usize| groups.get(group).copied().unwrap_or(self.units.len());
        let (mut first, mut end) = (of(late.unit)?, of(late.unit)?.saturating_add(1));
        while end < groups.len()
            && end.saturating_sub(first) < MOST_GROUPS
            && self.wanted(start(end)) > self.buffer.size / 3 * 2
        {
            end = end.saturating_add(1);
        }
        let earliest = of(late.full)?;
        while first > earliest && end.saturating_sub(first) < MOST_GROUPS {
            let range = start(first)..start(end);
            if self.share(&range, &self.own_sizes(&range)) >= SMALLER {
                break;
            }
            first = first.saturating_sub(1);
        }
        // Two IDR pictures in a row tell themselves apart (`idr_pic_id`, 7.4.3); those of two encoders do not.
        while first > 0 && start(first).saturating_sub(start(first.saturating_sub(1))) < 2 {
            first = first.saturating_sub(1);
        }
        while end < groups.len() && start(end).saturating_sub(start(end.saturating_sub(1))) < 2 {
            end = end.saturating_add(1);
        }
        Some(start(first)..start(end))
    }

    /// The pictures of the units `range` again, at the finest quantiser at which they fit, and which that is (`first`: the one
    /// to try first); when they do at none, at the coarsest. `None` when they did not come out as they have to be.
    fn made(
        &self,
        range: &Range<usize>,
        first: u8,
        encode: &mut Encode<'_>,
    ) -> Result<Option<(u8, Made)>, TranscodeError> {
        // The coarsest quantiser known to be too fine, and the finest one known to do.
        let mut fine = 0_u8;
        let mut best: Option<(u8, Made)> = None;
        let mut next = first;
        // How many steps of the quantiser halve the size, more or less, and the trial before.
        let mut halves = 6.0;
        let mut before: Option<(u8, f64)> = None;
        for left in (0..TRIALS).rev() {
            let tried = next;
            let Some(made) = encode(range.clone(), tried)? else {
                return Ok(None);
            };
            let apart = range.end == self.units.len()
                || made.units.last().is_some_and(|unit| !unit.keyframe);
            if made.units.len() != range.len() || !apart {
                return Ok(None);
            }
            let sizes = self.sizes(range.start, &made.units, &made.firsts);
            let share = self.share(range, &sizes).max(0.001);
            if let Some((other, other_share)) = before {
                let halved = (share / other_share).log2().abs();
                if halved > 0.05 {
                    halves = (f64::from(tried.abs_diff(other)) / halved).clamp(3.0, 14.0);
                }
            }
            before = Some((tried, share));
            let steps = share.log2() * halves;
            // `as` saturates.
            if share >= 1.0 || tried == COARSEST {
                best = Some((tried, made));
                if share < ENOUGH {
                    break;
                }
                next = tried.saturating_sub(steps.max(1.0) as u8);
            } else {
                fine = tried;
                next = tried.saturating_add((-steps).ceil().max(1.0) as u8);
                if left == 1 && best.is_none() {
                    next = COARSEST;
                }
            }
            // (The finest one known to do is always above the coarsest known not to.)
            let coarse = best.as_ref().map(|(quantiser, _)| *quantiser);
            let last = coarse.map_or(COARSEST, |coarse| coarse.saturating_sub(1));
            next = next.min(last).max(fine.saturating_add(1));
            if next > last {
                break;
            }
        }
        Ok(best)
    }
}

/// Encodes the groups of pictures of a stream of `units` again that `buffer` does not hold ([`Encode`]), and puts them in the
/// place of the old ones ([`Put`]): whether there were any. `units` always says what is in the stream, after an error too;
/// `firsts` are the bytes of their first fields ([`Buffer::firsts`]).
pub(super) fn keep(
    units: &mut Vec<AccessUnit>,
    mut firsts: Vec<u32>,
    buffer: Buffer,
    encode: &mut Encode<'_>,
    put: &mut Put<'_>,
) -> Result<bool, TranscodeError> {
    let mut changed = false;
    let mut from = 0;
    let mut quantiser = FIRST_TRIAL;
    firsts.resize(units.len(), 0);
    loop {
        let stream = Stream {
            units,
            firsts: &firsts,
            buffer,
        };
        let Some(late) = late(stream, from) else {
            break;
        };
        let groups = stream.groups();
        // (Every stream made here starts with a group, and there is one at least.)
        let Some(range) = stream
            .stretch(&groups, &late)
            .filter(|range| range.end > late.unit)
        else {
            break;
        };
        from = range.end;
        let Some((found, made)) = stream.made(&range, quantiser, encode)? else {
            continue;
        };
        // (The next ones are often like them.)
        quantiser = found;
        let old = units.get(range.clone()).unwrap_or_default();
        let Some(place) = old.first().map(|unit| unit.offset) else {
            break;
        };
        let end = old
            .iter()
            .map(|unit| unit.offset.saturating_add(unit.len.into()))
            .max()
            .unwrap_or(place);
        let length = u64::try_from(made.data.len()).unwrap_or(u64::MAX);
        if length > end.saturating_sub(place) {
            continue;
        }
        put(place..end, &made.data)?;
        let moved = made.units.into_iter().map(|unit| AccessUnit {
            offset: unit.offset.saturating_add(place),
            ..unit
        });
        let _ = units.splice(range.clone(), moved);
        let _ = firsts.splice(range, made.firsts);
        changed = true;
    }
    Ok(changed)
}

/// M6.1030: the first of `units`, from the one `from` on, that `buffer` does not hold ([`super::late_groups`]).
pub(super) fn late_groups(
    units: &[AccessUnit],
    buffer: Buffer,
    from: usize,
) -> Option<super::LateGroups> {
    let stream = Stream {
        units,
        firsts: &[],
        buffer,
    };
    let late = late(stream, from)?;
    let groups = stream.stretch(&stream.groups(), &late);
    Some(super::LateGroups {
        since: late.full,
        unit: late.unit,
        groups: groups.unwrap_or(late.unit..late.unit),
    })
}

/// M6.1030: how much of their size the units `range` of `units` may have for `buffer` to hold them ([`super::share_in_time`]).
pub(super) fn share_in_time(units: &[AccessUnit], buffer: Buffer, range: &Range<usize>) -> f64 {
    let stream = Stream {
        units,
        firsts: &[],
        buffer,
    };
    stream.share(range, &stream.own_sizes(range))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// 40 Mbit/s.
    const BUFFER: Buffer = Buffer {
        size: 30_000_000,
        rate: 40_000_000,
        added: MESSAGES,
        blocks: 120 * 68,
        field: 0,
    };

    /// [`super::fits`] for frames.
    fn fits(units: &[AccessUnit], buffer: Buffer) -> bool {
        super::fits(units, &[], buffer)
    }

    /// [`super::late`] for frames.
    fn late(units: &[AccessUnit], buffer: Buffer, from: usize) -> Option<Late> {
        let firsts = &[];
        super::late(
            Stream {
                units,
                firsts,
                buffer,
            },
            from,
        )
    }
    /// A picture of 23.976 a second, 90 kHz.
    const PICTURE: i64 = 3_754;

    /// How many bytes the pictures of a title take at the quantiser 26; every six steps halve it.
    struct Title {
        pictures: Vec<u32>,
        /// The numbers of the pictures its groups start with.
        groups: Vec<usize>,
    }

    impl Title {
        /// The pictures of each group.
        fn ranges(&self) -> Vec<Range<usize>> {
            let starts = self.groups.iter().copied();
            let ends = starts.clone().skip(1).chain([self.pictures.len()]);
            starts.zip(ends).map(|(start, end)| start..end).collect()
        }

        fn units(&self, range: Range<usize>, quantiser: u8) -> Vec<AccessUnit> {
            let mut offset = 0;
            range
                .clone()
                .map(|picture| {
                    let size = f64::from(self.pictures[picture])
                        * 2_f64.powf((26.0 - f64::from(quantiser)) / 6.0);
                    let unit = AccessUnit {
                        offset,
                        len: size as u32,
                        pts: picture as i64 * PICTURE,
                        dts: (picture as i64 - 1) * PICTURE,
                        keyframe: self.groups.contains(&picture),
                    };
                    offset += u64::from(unit.len);
                    unit
                })
                .collect()
        }
    }

    /// What was encoded again, and the stream: its units, and each byte's quantiser (0: none).
    struct Kept {
        tried: Vec<(Range<usize>, u8)>,
        units: Vec<AccessUnit>,
        data: Vec<u8>,
        changed: bool,
    }

    /// `title`, whose groups were encoded at the quantisers `at`, kept to `buffer`.
    fn kept(title: &Title, at: &[u8], buffer: Buffer) -> Kept {
        let mut units: Vec<AccessUnit> = Vec::new();
        let mut data = Vec::new();
        for (group, quantiser) in title.ranges().into_iter().zip(at) {
            for unit in title.units(group, *quantiser) {
                let offset = data.len() as u64;
                data.extend(vec![*quantiser; unit.len as usize]);
                units.push(AccessUnit { offset, ..unit });
            }
        }
        let mut tried = Vec::new();
        let changed = keep(
            &mut units,
            Vec::new(),
            buffer,
            &mut |pictures, quantiser| {
                tried.push((pictures.clone(), quantiser));
                let units = title.units(pictures, quantiser);
                let size = units.iter().map(|unit| unit.len as usize).sum();
                Ok(Some(Made::of(vec![quantiser; size], units)))
            },
            &mut |place, new| {
                let place = place.start as usize..place.end as usize;
                data[place.clone()].fill(0);
                data[place.start..place.start + new.len()].copy_from_slice(new);
                Ok(())
            },
        )
        .unwrap();
        Kept {
            tried,
            units,
            data,
            changed,
        }
    }

    /// Groups of 24 pictures, `sizes` bytes each (every picture the same).
    fn title(sizes: &[u32]) -> Title {
        Title {
            pictures: sizes.iter().flat_map(|size| [*size; 24]).collect(),
            groups: (0..sizes.len()).map(|group| group * 24).collect(),
        }
    }

    /// The quantiser of each of the stream's groups; that of every byte of their units is the same.
    fn quantisers(kept: &Kept, title: &Title) -> Vec<u8> {
        let of = |unit: &AccessUnit| {
            let bytes = &kept.data[unit.offset as usize..][..unit.len as usize];
            assert!(bytes.iter().all(|byte| *byte == bytes[0]));
            bytes[0]
        };
        let groups = title.ranges().into_iter();
        groups
            .map(|group| {
                let all: Vec<u8> = kept.units[group].iter().map(of).collect();
                assert!(all.iter().all(|quantiser| *quantiser == all[0]));
                all[0]
            })
            .collect()
    }

    #[test]
    fn a_stream_that_fits_stays_as_it_is() {
        // 40 Mbit in each second, and once 60.
        let title = title(&[200_000, 310_000, 200_000]);
        let kept = kept(&title, &[26; 3], BUFFER);
        assert!(!kept.changed && kept.tried.is_empty());
        assert_eq!(quantisers(&kept, &title), [26; 3]);
    }

    #[test]
    fn a_group_that_does_not_fit_is_made_at_the_finest_quantiser_that_does() {
        // Black, then 19 Mbit at the quantiser 26, but 154 Mbit at 8.
        let title = title(&[100, 100, 100_000, 100_000, 100_000]);
        let at = [1, 1, 8, 26, 26];
        assert!(late(&title.units(48..72, 8), BUFFER, 0).is_some());
        let kept = kept(&title, &at, BUFFER);
        assert!(kept.changed && fits(&kept.units, BUFFER));
        assert!(kept.tried.iter().all(|(pictures, _)| *pictures == (48..72)));
        assert!(kept.tried.len() < 5, "{:?}", kept.tried);
        let found = quantisers(&kept, &title);
        assert_eq!((&found[..2], &found[3..]), (&at[..2], &at[3..]));
        // One step finer would not do.
        let mut finer = kept.units.clone();
        let _ = finer.splice(48..72, title.units(48..72, found[2] - 1));
        let share = {
            let stream = Stream {
                units: &finer,
                firsts: &[],
                buffer: BUFFER,
            };
            stream.share(&(48..72), &stream.own_sizes(&(48..72)))
        };
        assert!(share < 1.0, "{share} at {}", found[2] - 1);
        // The old bytes that are left over are zeros.
        let end = kept.units[71].offset as usize + kept.units[71].len as usize;
        let next = kept.units[72].offset as usize;
        assert!(end < next && kept.data[end..next].iter().all(|byte| *byte == 0));
        // Each picture has its own times.
        let whole = title.units(0..120, 26);
        assert!(kept.units.iter().zip(&whole).all(|(unit, own)| (
            unit.pts,
            unit.dts,
            unit.keyframe
        ) == (
            own.pts,
            own.dts,
            own.keyframe
        )));
    }

    #[test]
    fn the_groups_around_share_what_is_missing() {
        // 46 Mbit in each second at 40 Mbit/s: the buffer is empty after five.
        let title = title(&[240_000; 12]);
        let kept = kept(&title, &[26; 12], BUFFER);
        assert!(kept.changed && fits(&kept.units, BUFFER));
        let found = quantisers(&kept, &title);
        // (A step is an eighth of the size.)
        assert!(
            found.iter().all(|quantiser| (26..=28).contains(quantiser)),
            "{found:?}"
        );
    }

    #[test]
    fn what_never_fits_is_made_as_small_as_it_gets_once() {
        // 480 Mbit in a second at 26, 27 at 51; and at 5 Mbit/s.
        let title = title(&[100, 2_500_000, 2_500_000, 2_500_000, 2_500_000, 100]);
        let slow = Buffer {
            rate: 5_000_000,
            ..BUFFER
        };
        let kept = kept(&title, &[26; 6], slow);
        assert!(kept.changed && !fits(&kept.units, slow));
        assert_eq!(quantisers(&kept, &title)[1..5], [51; 4]);
        assert!(kept.tried.len() < 12, "{:?}", kept.tried);
    }

    /// M6.1159: slides of photographs full of detail, whose first pictures the buffer holds.
    #[test]
    fn a_picture_is_no_larger_than_its_level_allows() {
        let mut pictures = vec![2_000; 96];
        // 1,566,720 bytes are the most for the stream's first picture, and 1,968,236 for another one.
        (pictures[0], pictures[24]) = (1_700_000, 1_900_000);
        (pictures[48], pictures[72]) = (2_100_000, 1_000_000);
        let title = Title {
            pictures,
            groups: vec![0, 24, 48, 72],
        };
        let units = title.units(0..96, 26);
        assert!(fits(&units, BUFFER.alone()));
        let found = late(&units, BUFFER, 0).map(|late| (late.unit, late.full));
        assert_eq!(found, Some((0, 0)));
        let found = late(&units, BUFFER, 1).map(|late| (late.unit, late.full));
        assert_eq!(found, Some((48, 48)));
        let kept = kept(&title, &[26; 4], BUFFER);
        assert!(kept.changed && fits(&kept.units, BUFFER));
        assert_eq!(quantisers(&kept, &title), [27, 26, 27, 26]);
        assert_eq!(largest_first(1920, 1080), 1_566_720);
        assert_eq!(largest_first(1280, 720), 691_200);
    }

    /// M6.1159: a frame coded as two pictures has its second field half a frame later, and the frame behind it half the time.
    #[test]
    fn a_picture_behind_a_second_field_has_half_the_time() {
        let buffer = Buffer::new(40_000, Some(1_501), (1920, 1080));
        // A frame of 29.97 a second may have 1,574,700 bytes, a picture half a frame behind another 786,956.
        let delimiter = [0, 0, 0, 1, 9, 0x10];
        let frame = |len: usize| [&delimiter[..], &vec![0xFF; len - 6]].concat();
        let fields = |first: usize, second: usize| [frame(first), frame(second)].concat();
        let late = |coded: &[Vec<u8>]| {
            let data = coded.concat();
            let mut offset = 0;
            let units: Vec<AccessUnit> = (0..)
                .zip(coded)
                .map(|(number, unit)| {
                    let len = unit.len() as u32;
                    offset += u64::from(len);
                    AccessUnit {
                        offset: offset - u64::from(len),
                        len,
                        pts: number * 3_003,
                        dts: number * 3_003,
                        keyframe: true,
                    }
                })
                .collect();
            let mut read = 0;
            let firsts = buffer.firsts(&units, &mut |unit| {
                read += 1;
                bytes(&data, unit).map(<[u8]>::to_vec)
            });
            let made = Made::of(data.clone(), units.clone());
            let of = |firsts: &[u32]| {
                let units = &units;
                let stream = Stream {
                    units,
                    firsts,
                    buffer,
                };
                super::late(stream, 0).map(|late| late.unit)
            };
            // (What is not looked at does not matter.)
            assert_eq!(of(&firsts), of(&made.firsts));
            (of(&firsts), read)
        };
        let small = fields(50_000, 40_000);
        assert_eq!(late(&[small.clone(), small.clone()]), (None, 0));
        assert_eq!(late(&[frame(90_000), frame(1_500_000)]), (None, 2));
        assert_eq!(late(&[small.clone(), frame(1_500_000)]), (Some(1), 2));
        assert_eq!(late(&[small.clone(), frame(780_000)]), (None, 0));
        // Each field by itself.
        assert_eq!(late(&[small.clone(), fields(780_000, 700_000)]), (None, 2));
        assert_eq!(late(&[small, fields(900_000, 100_000)]), (Some(1), 2));
        let first = frame(90_000);
        assert_eq!(
            late(&[first.clone(), fields(1_500_000, 780_000)]),
            (None, 2)
        );
        assert_eq!(late(&[first, fields(100_000, 800_000)]), (Some(1), 2));
        // The stream's first: half a frame's 1,566,720.
        assert_eq!(late(&[fields(780_000, 780_000)]), (None, 1));
        assert_eq!(late(&[fields(790_000, 100)]), (Some(0), 1));
    }

    #[test]
    fn two_encoders_idr_pictures_never_follow_each_other() {
        let buffer = BUFFER.alone();
        // 32 Mbit in the first picture of a group, behind a group of one picture.
        let mut pictures = vec![100; 73];
        pictures[25] = 4_000_000;
        let behind = Title {
            pictures: pictures.clone(),
            groups: vec![0, 24, 25, 49],
        };
        let found = kept(&behind, &[26; 4], buffer);
        assert!(found.changed && fits(&found.units, buffer));
        assert_eq!(quantisers(&found, &behind), [26, 27, 27, 26]);
        // And in a group of one picture.
        let alone = Title {
            pictures,
            groups: vec![0, 25, 26, 50],
        };
        let found = kept(&alone, &[26; 4], buffer);
        assert!(found.changed && fits(&found.units, buffer));
        assert_eq!(quantisers(&found, &alone), [26, 27, 27, 26]);
    }

    #[test]
    fn a_stream_that_is_not_made_again_stays_as_it_is() {
        let title = title(&[100, 700_000, 700_000, 100]);
        let mut units = title.units(0..96, 26);
        let before = units.clone();
        let mut tries = 0;
        let changed = keep(
            &mut units,
            Vec::new(),
            BUFFER,
            &mut |_, _| {
                tries += 1;
                Ok(None)
            },
            &mut |_, _| Err(TranscodeError::Stopped),
        );
        assert!(!changed.unwrap() && units == before);
        assert!((1..=2).contains(&tries));
    }

    #[test]
    fn a_frames_second_field_comes_half_a_frame_later() {
        let full = (1920, 1080);
        let whole = Buffer::new(40_000, None, full);
        assert_eq!(whole, BUFFER);
        let fields = Buffer::new(40_000, Some(1_501), full);
        assert_eq!(fields.size, 30_000_000 - 667_111);
        // (More than a Blu-ray's video may have is not filled faster.)
        assert_eq!(Buffer::new(60_000, None, full), BUFFER);
        // 29.6 Mbit at once (more than the level allows a picture).
        let unit = AccessUnit {
            offset: 0,
            len: 3_700_000,
            pts: 0,
            dts: 0,
            keyframe: true,
        };
        let units = [unit];
        assert!(fits(&units, whole.alone()) && !fits(&units, whole));
        assert!(!fits(&units, fields.alone()));
    }
}
