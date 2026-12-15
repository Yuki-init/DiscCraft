//! The clock of a program or transport stream of recordings joined end to end (M6.776, GitHub #68).
//!
//! Camcorder files put together with `copy /b`, an HDV tape captured over several takes and a recorder's file over a
//! channel change hold recordings whose clocks (ISO/IEC 13818-1 2.4.3.6: the PES packets' time stamps) know nothing of
//! each other: in the middle of the file the time goes back to the start, or somewhere else. Read by their time stamps
//! alone, the recordings' pictures came one between the other, in the length of the longest.
//!
//! [`run_on`] gives such a file's index with the time stamps of one clock that runs on over the joints: each recording
//! starts where the last picture of the one before it ends. Every other stream's times move with the pictures of the
//! recording they are of, so the sound stays where it was beside its pictures. M6.784: which recording a unit is of is
//! told by where it is in the file, as the times of one recording's end and the next one's start may be near each other.

use std::cell::Cell;
use std::fs;

use craft_media::mpegts::{Codec, File, Format, Kind, PictureInfo, Unit};
use craft_media::{ByteSource, ReadSeekSource};

/// The times of a stream that are for showing its pictures, not for decoding them, go back by no more than this (90 kHz)
/// within a recording, more than one in [`OFTEN`] of them.
const BACK: i64 = 45_000;
const OFTEN: usize = 20;
/// And on by no more than this: what is longer is no gap in a recording (ffmpeg's threshold too).
const ON: i64 = 10 * 90_000;
/// One of the recordings in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    /// Its first unit in the video stream.
    unit: usize,
    /// When its first picture is shown and when its last one ends, by its own clock.
    from: i64,
    to: i64,
    /// What its clock is behind the one that runs on.
    by: i64,
}

/// When a unit is decoded: its own time stamp, else its presentation time (2.4.3.7: the same when it is not stated).
fn decoded(unit: &Unit) -> Option<i64> {
    unit.dts.or(unit.pts)
}

/// What tells where a stream's clock is set anew (M6.784).
struct Clock {
    /// Whether its times go on from each unit to the next one, but for a few.
    goes_on: bool,
    /// Whether some are stated beside when the unit is shown: they are decoding times, and never go back.
    states: bool,
    /// How long a unit is.
    step: i64,
}

impl Clock {
    fn new(times: &[Option<i64>], states: bool) -> Self {
        let (mut count, mut back, mut last) = (0_usize, 0_usize, None);
        for time in times.iter().flatten() {
            count = count.saturating_add(1);
            back = back.saturating_add(usize::from(last.is_some_and(|last| time <= last)));
            last = Some(time);
        }
        Self {
            goes_on: back.saturating_mul(OFTEN) <= count,
            states,
            step: usual_step(times.iter().flatten().copied().collect()),
        }
    }

    /// Whether the clock was set anew, and by how much it looks, between the units at the times `before` (the last ones
    /// since it was) and the next one at `time`.
    fn anew(&self, before: &[i64], time: i64) -> Option<By> {
        let last = before.iter().max()?;
        if time < last.saturating_sub(BACK) || time > last.saturating_add(ON) {
            return Some(By::Much);
        }
        // (Without decoding times, a picture that is shown before the one it follows comes where none was.)
        let is_taken = || {
            let is_near = |one: &i64| one.saturating_sub(time).saturating_abs() < self.step / 2;
            before.iter().any(is_near)
        };
        (self.goes_on && time <= *last && (self.states || is_taken())).then_some(By::Little)
    }

    /// Whether the unit at `next` goes on from those at `before`, so that the one between them, whose time is off by
    /// `by`, is not the first of another recording.
    fn goes_on_from(&self, before: &[i64], by: By, next: i64) -> bool {
        // A recording that starts just before the one before it would have gone on does so too with its second unit,
        // but that much sooner.
        let sooner =
            |last: &i64| next <= last.saturating_add(self.step).saturating_add(self.step / 2);
        self.anew(before, next).is_none()
            && (by == By::Much || !before.iter().max().is_some_and(sooner))
    }
}

/// By how much a time is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Little,
    Much,
}

/// The units (decoding times, in decoding order; `states`: some are stated beside when the unit is shown) at which the
/// clock is set anew, and those whose time alone is wrong (a damaged packet: the unit after it goes on from the one
/// before it).
pub(crate) fn joints(times: &[Option<i64>], states: bool) -> (Vec<usize>, Vec<usize>) {
    /// More units than any is shown after the one it follows.
    const HELD: usize = 32;
    let clock = Clock::new(times, states);
    let mut joints = Vec::new();
    let mut strays = Vec::new();
    let mut before: Vec<i64> = Vec::new();
    let mut units = times
        .iter()
        .enumerate()
        .filter_map(|(number, time)| Some((number, (*time)?)))
        .peekable();
    while let Some((number, time)) = units.next() {
        if let Some(by) = clock.anew(&before, time) {
            if units
                .peek()
                .is_some_and(|(_, next)| clock.goes_on_from(&before, by, *next))
            {
                strays.push(number);
                continue;
            }
            joints.push(number);
            before.clear();
        }
        if before.len() >= HELD {
            // (The latest one is among the last ones.)
            let _ = before.remove(0);
        }
        before.push(time);
    }
    (joints, strays)
}

/// [`joints`] for the units of a video stream.
fn joints_and_strays(units: &[Unit]) -> (Vec<usize>, Vec<usize>) {
    let times: Vec<Option<i64>> = units.iter().map(decoded).collect();
    joints(&times, units.iter().any(|unit| unit.dts.is_some()))
}

/// The units of a video stream at which its clock is set anew ([`joints`]).
pub(crate) fn joints_of(units: &[Unit]) -> Vec<usize> {
    joints_and_strays(units).0
}

/// How long a picture is shown: the usual distance between two of the times (sorted here).
pub(crate) fn usual_step(mut times: Vec<i64>) -> i64 {
    times.sort_unstable();
    let mut steps: Vec<i64> = times
        .array_windows::<2>()
        .map(|[one, next]| next.saturating_sub(*one))
        .filter(|step| *step > 0)
        .collect();
    let middle = steps.len() / 2;
    if steps.is_empty() {
        return 3003;
    }
    *steps.select_nth_unstable(middle).1
}

/// The recordings of a video stream's units starting at `starts` (the first at 0); empty when one has no time.
fn pieces(units: &[Unit], starts: &[usize]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::with_capacity(starts.len());
    for (number, &unit) in starts.iter().enumerate() {
        let end = starts
            .get(number.saturating_add(1))
            .copied()
            .unwrap_or(units.len());
        let shown: Vec<i64> = units
            .get(unit..end)
            .unwrap_or_default()
            .iter()
            .filter_map(|unit| unit.pts)
            .collect();
        let (Some(from), Some(last)) = (shown.iter().min().copied(), shown.iter().max().copied())
        else {
            return Vec::new();
        };
        let to = last.saturating_add(usual_step(shown));
        let by = pieces.last().map_or(0, |before| {
            before.to.saturating_add(before.by).saturating_sub(from)
        });
        pieces.push(Piece { unit, from, to, by });
    }
    pieces
}

/// Moves the times of a stream other than the pictures': each unit by what the recording it is of is moved, those after
/// the first starting at its units `starts`.
fn follow(units: &mut [Unit], pieces: &[Piece], starts: &[usize]) {
    for (number, unit) in units.iter_mut().enumerate() {
        let piece = starts.partition_point(|start| *start <= number);
        moved(unit, pieces.get(piece).map_or(0, |piece| piece.by));
    }
}

/// A file that notes where it is read first.
struct Noted<'a> {
    source: &'a ReadSeekSource<fs::File>,
    at: Cell<Option<u64>>,
}

impl ByteSource for Noted<'_> {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        if self.at.get().is_none() {
            self.at.set(Some(offset));
        }
        self.source.read_at(offset, buf)
    }
}

/// Where in the file unit `unit` of stream `stream` starts: where reading it begins.
fn place(
    source: &ReadSeekSource<fs::File>,
    file: &File,
    (stream, unit): (usize, usize),
) -> Option<u64> {
    let noted = Noted {
        source,
        at: Cell::new(None),
    };
    let _ = file.read_unit(&noted, stream, unit).ok()?;
    noted.at.get()
}

/// The units of the sound stream `stream` at which the recordings start whose pictures start at the units `joints` of the
/// video ([`recordings`]).
pub(crate) fn joints_beside(
    source: &ReadSeekSource<fs::File>,
    file: &File,
    stream: usize,
    joints: &[usize],
) -> Vec<usize> {
    let video = video(file).filter(|_| !joints.is_empty());
    video.map_or_else(Vec::new, |video| {
        starts_beside(source, file, (video, stream), joints)
    })
}

/// The units of stream `stream` at which the recordings after the first start, whose pictures start at the units
/// `joints` of stream `video`. Between one's last picture in the file and the next one's first there may be sound of
/// both: it is the next one's from where its times are the furthest from going on.
fn starts_beside(
    source: &ReadSeekSource<fs::File>,
    file: &File,
    (video, stream): (usize, usize),
    joints: &[usize],
) -> Vec<usize> {
    let units = file
        .streams
        .get(stream)
        .map_or(&[][..], |stream| &stream.units);
    // The first unit that is not before this place in the file.
    let first_from = |from: Option<u64>| {
        let (mut low, mut high) = (0, units.len());
        while low < high {
            let middle = low.midpoint(high);
            if place(source, file, (stream, middle)) < from {
                low = middle.saturating_add(1);
            } else {
                high = middle;
            }
        }
        low
    };
    let times: Vec<Option<i64>> = units.iter().map(decoded).collect();
    let length = crate::ts_audio::usual_length(&times);
    joints
        .iter()
        .map(|joint| {
            let last = place(source, file, (video, joint.saturating_sub(1)));
            let next = place(source, file, (video, *joint));
            furthest_off(&times, (first_from(last), first_from(next)), length)
        })
        .collect()
}

/// The unit from `from` to `to` (with it) whose time (90 kHz) is the furthest from going on from the last one before it
/// that has one, units being `length` long; `to` when none is off by more than half a unit.
fn furthest_off(times: &[Option<i64>], (from, to): (usize, usize), length: i64) -> usize {
    let mut last = times
        .iter()
        .enumerate()
        .take(from)
        .rev()
        .find_map(|(number, time)| Some((number, (*time)?)));
    let (mut found, mut most) = (to, length / 2);
    for (number, time) in times
        .iter()
        .enumerate()
        .take(to.saturating_add(1))
        .skip(from)
    {
        let Some(time) = *time else {
            continue;
        };
        if let Some((before, earlier)) = last {
            let units = i64::try_from(number.saturating_sub(before)).unwrap_or(i64::MAX);
            let due = earlier.saturating_add(length.saturating_mul(units));
            let off = time.saturating_sub(due).saturating_abs();
            if off > most {
                (found, most) = (number, off);
            }
        }
        last = Some((number, time));
    }
    found
}

fn moved(unit: &mut Unit, by: i64) {
    unit.pts = unit.pts.map(|time| time.saturating_add(by));
    unit.dts = unit.dts.map(|time| time.saturating_add(by));
}

/// The video stream whose clock the others follow.
fn video(file: &File) -> Option<usize> {
    file.find(Kind::Video, |codec| {
        matches!(codec, Codec::Mpeg2Video | Codec::H264)
    })
    .or_else(|| file.find(Kind::Video, |_| true))
}

/// Whether the clock of the pictures of `file` is set anew somewhere.
pub(crate) fn is_set_anew(file: &File) -> bool {
    video(file)
        .and_then(|video| file.streams.get(video))
        .is_some_and(|stream| !joints_of(&stream.units).is_empty())
}

/// The units of the video stream of `file` at which the recordings after the first start. Where there are any, a time
/// that is wrong is made none.
pub(crate) fn recordings(file: &mut File) -> Vec<usize> {
    let Some(stream) = video(file).and_then(|video| file.streams.get_mut(video)) else {
        return Vec::new();
    };
    let (joints, strays) = joints_and_strays(&stream.units);
    if !joints.is_empty() {
        for stray in strays {
            if let Some(unit) = stream.units.get_mut(stray) {
                unit.pts = None;
                unit.dts = None;
            }
        }
    }
    joints
}

/// M6.783: gives the pictures of the program stream `file` (MPEG-1 or MPEG-2 video) that do not say when they are shown
/// their times: a packet says when the first picture that starts in it is shown only (2.7.5), and small pictures share
/// one. `joints` are the units the recordings after the first start at. The answer is whether there are such pictures.
pub(crate) fn fill_in(file: &mut File, joints: &[usize]) -> bool {
    if !matches!(file.format, Format::Ps { .. }) {
        return false;
    }
    let Some(stream) = video(file).and_then(|video| file.streams.get_mut(video)) else {
        return false;
    };
    let mut rest = &mut stream.units[..];
    let mut are_some = false;
    for from in joints.iter().rev() {
        let (before, recording) = rest.split_at_mut((*from).min(rest.len()));
        are_some |= fill_in_recording(recording);
        rest = before;
    }
    fill_in_recording(rest) || are_some
}

/// [`fill_in`] for the units of one recording.
fn fill_in_recording(units: &mut [Unit]) -> bool {
    let is_short = |unit: &Unit| unit.pts.is_none() && unit.picture.is_some();
    if !units.iter().any(is_short) {
        return false;
    }
    let pictures: Vec<(Option<PictureInfo>, Option<i64>)> =
        units.iter().map(|unit| (unit.picture, unit.pts)).collect();
    for (unit, (shown, decoded)) in units.iter_mut().zip(filled_in(&pictures)) {
        if unit.pts.is_none() {
            (unit.pts, unit.dts) = (shown, decoded);
        }
    }
    true
}

/// When the pictures of a recording (in decoding order, with the times stated, 90 kHz) are shown and decoded. In the
/// order they are shown (their temporal references count from the start of their group), the time between two that say
/// theirs is shared out by the fields each is shown for.
fn filled_in(pictures: &[(Option<PictureInfo>, Option<i64>)]) -> Vec<(Option<i64>, Option<i64>)> {
    let mut group = 0_usize;
    let mut order: Vec<((usize, u16), usize)> = Vec::with_capacity(pictures.len());
    for (number, (picture, _)) in pictures.iter().enumerate() {
        if let Some(picture) = picture {
            group += usize::from(picture.gop);
            order.push(((group, picture.temporal_reference), number));
        }
    }
    order.sort_unstable();
    // How many fields are shown before each picture, and before those whose time is known.
    let mut fields = 0_i64;
    let mut places: Vec<(usize, i64)> = Vec::with_capacity(order.len());
    let mut known: Vec<(i64, i64)> = Vec::new();
    for (_, number) in order {
        let Some((picture, stated)) = pictures.get(number) else {
            continue;
        };
        places.push((number, fields));
        known.extend(stated.map(|time| (fields, time)));
        let repeats = picture.is_some_and(|picture| picture.repeat_first_field);
        fields = fields.saturating_add(if repeats { 3 } else { 2 });
    }
    // How long a field is between two of them, in thousandths of 90 kHz.
    let length = |one: (i64, i64), next: (i64, i64)| {
        let time = next.1.saturating_sub(one.1).saturating_mul(1000);
        time.checked_div(next.0.saturating_sub(one.0))
    };
    let mut lengths: Vec<i64> = known
        .array_windows::<2>()
        .filter_map(|[one, next]| length(*one, *next))
        .filter(|length| *length > 0)
        .collect();
    let middle = lengths.len() / 2;
    let usual = if lengths.is_empty() {
        None
    } else {
        Some(*lengths.select_nth_unstable(middle).1)
    };
    let mut shown: Vec<Option<i64>> = pictures.iter().map(|(_, stated)| *stated).collect();
    for (number, at) in places {
        let (Some(time @ None), Some(usual)) = (shown.get_mut(number), usual) else {
            continue;
        };
        let from = |(fields, time): (i64, i64), length: i64| {
            let on = at.saturating_sub(fields).saturating_mul(length);
            time.saturating_add(on.div_euclid(1000))
        };
        let next = known.partition_point(|(fields, _)| *fields < at);
        let before = next.checked_sub(1).and_then(|before| known.get(before));
        *time = match (before, known.get(next)) {
            // (Where pictures are missing, or the references count in another way, nothing is said.)
            (Some(before), Some(next)) => length(*before, *next)
                .filter(|length| (usual / 2..=usual.saturating_mul(2)).contains(length))
                .map(|length| from(*before, length)),
            (Some(one), None) | (None, Some(one)) => Some(from(*one, usual)),
            (None, None) => None,
        };
    }
    // An I or P picture is decoded when the one before it is shown (2.4.3.7), a B picture when it is shown itself.
    let mut anchor: Option<i64> = None;
    pictures
        .iter()
        .zip(shown)
        .map(|((picture, _), shown)| {
            if !picture.is_some_and(|picture| matches!(picture.coding_type, 1 | 2)) {
                return (shown, None);
            }
            let decoded = anchor.filter(|anchor| shown.is_some_and(|shown| *anchor <= shown));
            anchor = shown;
            (shown, decoded)
        })
        .collect()
}

/// The index `file` of what is read through `source`, the recordings after the first in which start at the units `joints`
/// of its video stream ([`recordings`]), with a clock that runs on; `None` when it runs on as it is (or there is no video
/// to follow).
pub(crate) fn run_on(
    source: &ReadSeekSource<fs::File>,
    file: &File,
    joints: &[usize],
) -> Option<File> {
    if joints.is_empty() {
        return None;
    }
    let video = video(file)?;
    let starts: Vec<usize> = std::iter::once(0).chain(joints.iter().copied()).collect();
    let beside: Vec<Vec<usize>> = (0..file.streams.len())
        .map(|stream| {
            if stream == video {
                Vec::new()
            } else {
                starts_beside(source, file, (video, stream), joints)
            }
        })
        .collect();
    let mut file = file.clone();
    let pieces = pieces(&file.streams.get(video)?.units, &starts);
    if pieces.is_empty() {
        return None;
    }
    for (number, (stream, beside)) in file.streams.iter_mut().zip(&beside).enumerate() {
        if number == video {
            for (at, unit) in stream.units.iter_mut().enumerate() {
                let piece = pieces
                    .partition_point(|piece| piece.unit <= at)
                    .saturating_sub(1);
                moved(unit, pieces.get(piece).map_or(0, |piece| piece.by));
            }
        } else {
            follow(&mut stream.units, &pieces, beside);
        }
    }
    Some(file)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::{filled_in, furthest_off, joints, usual_step};
    use craft_media::mpegts::PictureInfo;

    fn all(times: &[i64]) -> Vec<Option<i64>> {
        times.iter().copied().map(Some).collect()
    }

    #[test]
    fn the_clock_set_anew_is_found() {
        // Decoding times a frame apart, then the clock back at its start, then far ahead.
        let mut times: Vec<i64> = (0..50).map(|frame| 90_000 + frame * 3600).collect();
        assert_eq!(joints(&all(&times), true), (vec![], vec![]));
        times.extend((0..50).map(|frame| 90_000 + frame * 3600));
        times.extend((0..50).map(|frame| 9_000_000 + frame * 3600));
        assert_eq!(joints(&all(&times), true), (vec![50, 100], vec![]));
        // Units without a time (a frame's second field) start nothing.
        let mut fields = all(&times);
        for unit in (1..fields.len()).step_by(2) {
            if let Some(time) = fields.get_mut(unit) {
                *time = None;
            }
        }
        assert_eq!(joints(&fields, true), (vec![50, 100], vec![]));
        // Back by a quarter of a second, by a picture, by half of one, and not at all.
        let near: Vec<i64> = (0..50)
            .chain(44..94)
            .chain(93..120)
            .chain(120..140)
            .map(|frame| frame * 3600)
            .collect();
        let half = (0..20).map(|frame| 139 * 3600 + 1800 + frame * 3600);
        let near: Vec<i64> = near.into_iter().chain(half).collect();
        assert_eq!(joints(&all(&near), true), (vec![50, 100], vec![]));
        assert_eq!(joints(&all(&near), false), (vec![50, 100], vec![]));
        let half: Vec<i64> = (0..20).chain((0..20).map(|frame| 19 + frame)).collect();
        let half: Vec<i64> = half
            .iter()
            .enumerate()
            .map(|(at, frame)| frame * 3600 - if at < 20 { 0 } else { 1800 })
            .collect();
        assert_eq!(joints(&all(&half), true), (vec![20], vec![]));
        assert_eq!(joints(&[], true), (vec![], vec![]));
    }

    #[test]
    fn gaps_reordering_and_a_single_wrong_time_are_no_joint() {
        // Four seconds lost.
        let times: Vec<i64> = (0..20)
            .map(|frame| frame * 3600)
            .chain((0..20).map(|frame| 432_000 + frame * 3600))
            .collect();
        assert_eq!(joints(&all(&times), true), (vec![], vec![]));
        // Presentation times, of most: the B pictures are shown before the one they follow.
        let shown: Vec<i64> = (0..30)
            .flat_map(|group| [3, 1, 2].map(|at| (group * 3 + at) * 3600))
            .collect();
        assert_eq!(joints(&all(&shown), true), (vec![], vec![]));
        // Only a few B pictures, and nothing but presentation times.
        let shown: Vec<i64> = (0..30).chain([31, 30]).chain(32..60).collect();
        let shown: Vec<i64> = shown.iter().map(|frame| frame * 3600).collect();
        assert_eq!(joints(&all(&shown), false), (vec![], vec![]));
        // One time far off among good ones.
        let mut times: Vec<i64> = (0..20).map(|frame| 900_000 + frame * 3600).collect();
        if let Some(time) = times.get_mut(7) {
            *time = 77;
        }
        assert_eq!(joints(&all(&times), true), (vec![], vec![7]));
    }

    #[test]
    fn the_next_recordings_sound_starts_where_its_times_do_not_go_on() {
        // Frames of 2880, whose times go back by 1.5 of them at the eighth, between the fifth and the tenth.
        let mut times: Vec<i64> = (0..8).map(|frame| frame * 2880).collect();
        times.extend((0..8).map(|frame| 8 * 2880 - 4320 + frame * 2880));
        let mut times = all(&times);
        assert_eq!(furthest_off(&times, (5, 10), 2880), 8);
        assert_eq!(furthest_off(&times, (8, 8), 2880), 8);
        // Nothing of it is there yet, or all.
        assert_eq!(furthest_off(&times, (2, 6), 2880), 6);
        assert_eq!(furthest_off(&times, (9, 12), 2880), 12);
        // Frames that do not say when they are heard are counted.
        for frame in [1, 3, 5, 7, 9, 11] {
            times[frame] = None;
        }
        assert_eq!(furthest_off(&times, (5, 10), 2880), 8);
        // On by a little.
        let mut gap: Vec<i64> = (0..6).map(|frame| frame * 2880).collect();
        gap.extend((0..6).map(|frame| 20_000 + frame * 2880));
        assert_eq!(furthest_off(&all(&gap), (3, 9), 2880), 6);
        assert_eq!(furthest_off(&[], (0, 0), 2880), 0);
        assert_eq!(furthest_off(&[None, None], (0, 5), 0), 5);
    }

    /// Pictures (type, temporal reference, whether a group starts with it, repeat_first_field) with the times stated.
    type Coded = (u8, u16, bool, bool);

    fn pictures(list: &[(Coded, Option<i64>)]) -> Vec<(Option<PictureInfo>, Option<i64>)> {
        list.iter()
            .map(
                |&((coding_type, temporal_reference, gop, repeat_first_field), time)| {
                    let picture = PictureInfo {
                        coding_type,
                        temporal_reference,
                        gop,
                        repeat_first_field,
                        ..PictureInfo::default()
                    };
                    (Some(picture), time)
                },
            )
            .collect()
    }

    #[test]
    fn pictures_that_do_not_say_when_they_are_shown_are_given_their_times() {
        // Two groups, I B B P B B each, with every third picture's time.
        let group = [
            (1, 2, true, false),
            (3, 0, false, false),
            (3, 1, false, false),
            (2, 5, false, false),
            (3, 3, false, false),
            (3, 4, false, false),
        ];
        let mut list = Vec::new();
        for (number, start) in [(0, 0), (6, 21_600)] {
            for (at, picture) in group.iter().enumerate() {
                let time = start + i64::from(picture.1) * 3600;
                list.push((*picture, ((number + at) % 3 == 0).then_some(time)));
            }
        }
        let times = filled_in(&pictures(&list));
        let shown: Vec<i64> = times
            .iter()
            .map(|(shown, _)| shown.unwrap() / 3600)
            .collect();
        assert_eq!(shown, [2, 0, 1, 5, 3, 4, 8, 6, 7, 11, 9, 10]);
        let decoded: Vec<_> = times.iter().map(|(_, decoded)| *decoded).collect();
        assert_eq!(decoded[3], Some(7200));
        assert_eq!(decoded[6], Some(18_000));
        assert_eq!((decoded[0], decoded[1]), (None, None));
        // Film with fields repeated: pictures shown for three fields and two in turn.
        let film: Vec<(Coded, Option<i64>)> = (0..9_u16)
            .map(|at| {
                let fields = i64::from(at / 2 * 5 + at % 2 * 3);
                let time = (at % 4 == 0).then_some(fields * 1500);
                ((2, at, at == 0, at % 2 == 0), time)
            })
            .collect();
        let shown: Vec<i64> = filled_in(&pictures(&film))
            .iter()
            .map(|(shown, _)| shown.unwrap() / 1500)
            .collect();
        assert_eq!(shown, [0, 3, 5, 8, 10, 13, 15, 18, 20]);
        // With pictures missing between two times, those in between say nothing; without any times, none does.
        let gap = |time: Option<i64>| {
            let all = [Some(0), Some(3600), Some(7200), time, Some(90_000)];
            let list: Vec<(Coded, Option<i64>)> = (0..5_u16)
                .zip(all)
                .map(|(at, time)| ((2, at, at == 0, false), time))
                .collect();
            filled_in(&pictures(&list))
        };
        assert_eq!(gap(None)[3].0, None);
        assert_eq!(gap(Some(10_800))[3].0, Some(10_800));
        let none = filled_in(&pictures(&[
            ((1, 0, true, false), None),
            ((2, 1, false, false), None),
        ]));
        assert_eq!(none, [(None, None), (None, None)]);
        assert!(filled_in(&[]).is_empty());
    }

    #[test]
    fn a_picture_is_shown_as_long_as_most_are() {
        assert_eq!(usual_step(vec![7200, 0, 3600, 10_800, 100_000]), 3600);
        assert_eq!(usual_step(vec![5]), 3003);
        assert_eq!(usual_step(vec![]), 3003);
    }
}
