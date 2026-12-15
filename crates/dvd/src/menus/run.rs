//! M6.1179: a moving DVD menu of a short loop has several plays one after the other, so that a player jumps back less
//! often. Some players take the clock's jump back for lateness when it is short: VLC 3 left out the pictures of every
//! second play of 8 seconds, and went through one of 5 in half its time; it plays loops of 10 seconds and more right. A
//! set-top player stands still for a moment at each jump.
//!
//! M6.1180: so does a Blu-ray's. There the player plays the menu's playlist again, and the pictures, the sound and the keys
//! stop for half a second to a second each time, however long the loop is: it gets more plays in a row than a DVD's.

use disccraft_project::{DiscKind, MenuLoops};
use disccraft_psmux::es::{LpcmStream, VideoStream};
use disccraft_transcode::hd::{AccessUnit, HdCodec, HdOptions};

use super::play::{DVD_BITRATE, frame_time};

/// A DVD's loop as long as this is played once between two jumps back (seconds), and a shorter one until it is.
const DVD_LONG_ENOUGH: u32 = 10;
/// The same of a Blu-ray's, and about how long the plays of a shorter one are together: 30 seconds are nearer to two plays
/// than to one when one has less than 20.
const BLURAY_LONG_ENOUGH: u32 = 20;
const BLURAY_TOGETHER: u32 = 30;
const SEQUENCE_END: [u8; 4] = [0, 0, 1, 0xB7];

/// The plays in a row of a loop of `part` frames at `rate` (numerator, denominator) on a disc of `kind`.
fn plays_in_a_row(kind: DiscKind, part: u64, (num, den): (u32, u32)) -> u64 {
    let den = u64::from(den.max(1));
    let frames = |seconds: u32| (u64::from(seconds) * u64::from(num) + den / 2) / den;
    let part = part.max(1);
    match kind {
        DiscKind::Dvd => frames(DVD_LONG_ENOUGH).div_ceil(part).max(1),
        DiscKind::BluRay if part >= frames(BLURAY_LONG_ENOUGH) => 1,
        DiscKind::BluRay => ((frames(BLURAY_TOGETHER) + part / 2) / part).max(1),
    }
}

/// How a menu's plays are on the disc: some once, then some that the player comes back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Run {
    /// The frames before the loop point, shown once.
    intro: u64,
    /// The frames from the loop point on: one loop.
    part: u64,
    /// The loops after the intro that are played once, so that those left over from a number of plays come first.
    before: u64,
    /// The loops between two jumps back.
    again: u64,
    /// How many times those are played.
    pub(super) loops: MenuLoops,
}

impl Run {
    /// Of a play of `frames` at `rate` (numerator, denominator) whose later plays start on the frame `loop_frame`, on a disc
    /// of `kind`. A menu that plays `loops` times shows so many plays, as before.
    pub(super) fn of(
        kind: DiscKind,
        loops: MenuLoops,
        frames: u64,
        loop_frame: Option<u64>,
        rate: (u32, u32),
    ) -> Self {
        let intro = loop_frame.filter(|start| *start < frames).unwrap_or(0);
        let part = (frames - intro).max(1);
        let plays = plays_in_a_row(kind, part, rate);
        let (before, again, loops) = match loops {
            MenuLoops::Once => (0, 1, MenuLoops::Once),
            MenuLoops::Times(times) if plays > 1 => {
                let times = u64::from(times);
                match u16::try_from(times / plays).unwrap_or(u16::MAX) {
                    // So few that the player need not come back at all.
                    0 | 1 => (0, times.max(1), MenuLoops::Once),
                    runs => (times % plays, plays, MenuLoops::Times(runs)),
                }
            }
            loops => (0, plays, loops),
        };
        Self {
            intro,
            part,
            before,
            again,
            loops,
        }
    }

    /// Whether any of it is there more than once.
    pub(super) fn repeats(self) -> bool {
        self.loops_there() > 1
    }

    /// The loops on the disc.
    fn loops_there(self) -> u64 {
        self.before.saturating_add(self.again)
    }

    /// The frames of one play.
    pub(super) fn one_play(self) -> u64 {
        self.intro.saturating_add(self.part)
    }

    /// The frames on the disc.
    pub(super) fn frames(self) -> u64 {
        self.part
            .saturating_mul(self.loops_there())
            .saturating_add(self.intro)
    }

    /// The frame the player comes back to: `None` when that is the first one.
    pub(super) fn back_to(self) -> Option<u64> {
        let frame = self
            .part
            .saturating_mul(self.before)
            .saturating_add(self.intro);
        (frame > 0).then_some(frame)
    }

    /// The frames of the play that are shown, in turn: the whole of it, then its loop again and again.
    pub(super) fn pieces(self) -> impl Iterator<Item = std::ops::Range<u64>> {
        let end = self.intro.saturating_add(self.part);
        (0..self.loops_there()).map(move |play| if play == 0 { 0..end } else { self.intro..end })
    }

    /// The frames on the disc a loop starts on, after the first one of all: each has a GOP of its own.
    pub(super) fn gop_starts(self) -> Vec<u64> {
        (0..self.loops_there())
            .map(|play| self.part.saturating_mul(play).saturating_add(self.intro))
            .filter(|frame| *frame > 0)
            .collect()
    }

    /// One play's MPEG-2 `video` (`data`), coded with a GOP that starts on the loop point's picture, as the disc has it.
    /// `None` when no GOP starts there.
    pub(super) fn video(self, data: &[u8], video: &VideoStream) -> Option<Vec<u8>> {
        let first = video.pictures.iter().map(|picture| picture.pts).min()?;
        let mut shown: Vec<_> = video.pictures.iter().collect();
        shown.sort_by_key(|picture| picture.pts);
        let from = shown.get(usize::try_from(self.intro).ok()?)?;
        if !(from.gop_start && from.closed_gop && from.has_sequence_header) || from.pts < first {
            return None;
        }
        let whole = data.strip_suffix(&SEQUENCE_END).unwrap_or(data);
        let part = whole.get(from.offset..)?;
        let later = usize::try_from(self.loops_there().checked_sub(1)?).ok()?;
        let length = part.len().checked_mul(later)?.checked_add(data.len())?;
        let mut all = Vec::with_capacity(length.checked_add(SEQUENCE_END.len())?);
        all.extend_from_slice(whole);
        for _ in 0..later {
            all.extend_from_slice(part);
        }
        all.extend_from_slice(&SEQUENCE_END);
        Some(all)
    }

    /// One play's HD video (`data`, its access units `units`), coded with a group that starts on the loop point's picture, as
    /// the disc has it. `None` when a play cannot come right after another: no group starts there, or the player's buffer is
    /// too empty at its end.
    pub(super) fn units(
        self,
        (data, units): (&[u8], &[AccessUnit]),
        options: &HdOptions,
    ) -> Option<(Vec<u8>, Vec<AccessUnit>)> {
        let rate = (options.fps_num, options.fps_den);
        let time = |frame: u64| frame_time(frame, rate, 90_000);
        let start = time(self.intro)?;
        // (A time stamp is rounded.)
        let from = units
            .iter()
            .position(|unit| unit.keyframe && unit.pts.abs_diff(start) <= 1)?;
        let (before, part) = units.split_at_checked(from)?;
        let closed = before.iter().all(|unit| unit.pts < start)
            && part.iter().all(|unit| unit.pts.saturating_add(1) >= start);
        // Two IDR pictures in a row have to tell themselves apart (`idr_pic_id`, ITU-T H.264 7.4.3).
        let apart =
            options.codec != HdCodec::H264 || part.last().is_some_and(|last| !last.keyframe);
        if !(closed && apart) {
            return None;
        }
        // (MPEG-2 video may end with a sequence end, which is the end of all the plays'.)
        let whole = match options.codec {
            HdCodec::Mpeg2 => data.strip_suffix(&SEQUENCE_END).unwrap_or(data),
            _ => data,
        };
        let begin = usize::try_from(part.first()?.offset).ok()?;
        let again = whole.get(begin..)?;
        let mut all = whole.to_vec();
        let mut there = units.to_vec();
        if let Some(last) = there.last_mut() {
            let cut = data.len().checked_sub(whole.len())?;
            last.len = last.len.checked_sub(u32::try_from(cut).ok()?)?;
        }
        let part: Vec<AccessUnit> = there.get(from..)?.to_vec();
        for play in 1..self.loops_there() {
            let later = time(self.part.checked_mul(play)?)?;
            let moved = u64::try_from(all.len().checked_sub(begin)?).ok()?;
            for unit in &part {
                there.push(AccessUnit {
                    offset: unit.offset.checked_add(moved)?,
                    pts: unit.pts.checked_add(later)?,
                    dts: unit.dts.checked_add(later)?,
                    ..unit.clone()
                });
            }
            all.extend_from_slice(again);
        }
        let fits = disccraft_transcode::hd::data_fits_the_buffer(&all, &there, options)
            && disccraft_transcode::hd::late_groups(&there, options, 0).is_none();
        fits.then_some((all, there))
    }

    /// One play's 16-bit `sound`, of the length of its pictures, as the disc has it: each loop's after the one before
    /// without a break, also where the menu's `seconds` end a moment before its last picture does and the sound with them
    /// (but for a menu whose sound would be more than a frame ahead of its pictures at the end).
    pub(super) fn sound(self, sound: &LpcmStream, rate: (u32, u32), seconds: f64) -> LpcmStream {
        let sample = usize::from(sound.channels) * 2;
        // The bytes before a frame.
        let at = |frame: u64| {
            let samples = frame_time(frame, rate, sound.sample_rate).unwrap_or(0);
            usize::try_from(samples)
                .unwrap_or(0)
                .saturating_mul(sample)
                .min(MOST_SOUND)
        };
        let mut play = sound.data.clone();
        let whole = at(self.intro.saturating_add(self.part));
        play.resize(whole, 0);
        // `as` saturates, and a menu is minutes at most.
        let told =
            ((seconds * f64::from(sound.sample_rate)).round() as usize).saturating_mul(sample);
        let silent = |from: &usize| play.iter().skip(*from).all(|byte| *byte == 0);
        let later = usize::try_from(self.loops_there().saturating_sub(1)).unwrap_or(usize::MAX);
        let together = |from: &usize| (whole - *from).saturating_mul(later) <= at(1);
        let end = Some(told)
            .filter(|told| *told > 0 && *told < whole)
            .filter(|told| silent(told) && together(told))
            .unwrap_or(whole);
        let part = play.get(at(self.intro)..end).unwrap_or_default();
        let total = at(self.frames());
        let mut data = Vec::with_capacity(total);
        data.extend_from_slice(play.get(..end).unwrap_or_default());
        for _ in 1..self.loops_there() {
            data.extend_from_slice(part);
        }
        data.resize(total.next_multiple_of(sound.frame_bytes.max(1)), 0);
        LpcmStream {
            data,
            ..sound.clone()
        }
    }
}

/// Whether a player's buffer holds the MPEG-2 `video` of standard definition when it is filled no faster than its sequence
/// header says.
pub(super) fn fits_main_level(video: &VideoStream) -> bool {
    // Bits; of 27 MHz.
    const BUFFER: i64 = 112 * 16 * 1024;
    let rate = i64::from(DVD_BITRATE.1);
    let mut held = BUFFER;
    let mut last = None;
    for picture in &video.pictures {
        let passed = last.map_or(0, |last| picture.dts.saturating_sub(last));
        last = Some(picture.dts);
        let came = passed.clamp(0, 27_000_000).saturating_mul(rate) / 27_000_000;
        let size = i64::try_from(picture.len).unwrap_or(i64::MAX);
        held = held
            .saturating_add(came)
            .min(BUFFER)
            .saturating_sub(size.saturating_mul(8));
        if held < 0 {
            return false;
        }
    }
    true
}

/// More sound than a menu has: the longest, with the plays of a short one, takes 58 MB.
const MOST_SOUND: usize = 1 << 28;

#[cfg(test)]
mod tests {
    use super::*;

    const NTSC: (u32, u32) = (30_000, 1001);
    const PAL: (u32, u32) = (25, 1);
    const FILM: (u32, u32) = (24_000, 1001);
    const DVD: DiscKind = DiscKind::Dvd;

    /// So many plays in a row as make ten seconds; a longer one is there once.
    #[test]
    fn a_short_loop_is_there_until_it_is_ten_seconds_long() {
        for (frames, rate, plays) in [
            (30, NTSC, 10),
            (150, NTSC, 2),
            (240, NTSC, 2),
            (270, NTSC, 2),
            (299, NTSC, 2),
            (300, NTSC, 1),
            (450, NTSC, 1),
            (225, PAL, 2),
            (250, PAL, 1),
        ] {
            let run = Run::of(DVD, MenuLoops::Forever, frames, None, rate);
            assert_eq!((run.frames(), run.back_to()), (frames * plays, None));
            assert_eq!(run.loops, MenuLoops::Forever);
            assert_eq!(run.repeats(), plays > 1);
            let once = Run::of(DVD, MenuLoops::Once, frames, None, rate);
            assert!(!once.repeats() && once.loops == MenuLoops::Once);
        }
        // What is before the loop point is seen once: three of the three seconds after it are 9, four 12.
        let run = Run::of(DVD, MenuLoops::Forever, 240, Some(150), NTSC);
        assert_eq!((run.frames(), run.back_to()), (150 + 4 * 90, Some(150)));
        assert_eq!(run.gop_starts(), [150, 240, 330, 420]);
        let pieces: Vec<_> = run.pieces().collect();
        assert_eq!(pieces, [0..240, 150..240, 150..240, 150..240]);
    }

    /// M6.1180: a Blu-ray's short loop is there about 30 seconds long: as many plays as come nearest.
    #[test]
    fn a_blu_rays_short_loop_is_there_about_thirty_seconds_long() {
        for (seconds, rate, plays) in [
            (1.0, FILM, 30),
            (5.0, NTSC, 6),
            (8.0, FILM, 4),
            (8.0, PAL, 4),
            (10.0, FILM, 3),
            (11.0, FILM, 3),
            (12.0, FILM, 2),
            (12.0, PAL, 3),
            (13.0, FILM, 2),
            (15.0, (60_000, 1001), 2),
            (19.9, FILM, 2),
            (20.0, FILM, 1),
            (30.0, FILM, 1),
        ] {
            let frames = (seconds * f64::from(rate.0) / f64::from(rate.1)).round() as u64;
            let run = Run::of(DiscKind::BluRay, MenuLoops::Forever, frames, None, rate);
            assert_eq!(run.frames(), frames * plays, "{seconds} s");
        }
        // The plays after a loop point.
        let run = Run::of(DiscKind::BluRay, MenuLoops::Forever, 240, Some(48), FILM);
        assert_eq!((run.frames(), run.back_to()), (48 + 4 * 192, Some(48)));
        // Eight seconds played 10 times: twice four after two that are there once.
        let run = Run::of(DiscKind::BluRay, MenuLoops::Times(10), 192, None, FILM);
        assert_eq!((run.loops, run.back_to()), (MenuLoops::Times(2), Some(384)));
        assert_eq!(run.frames(), 6 * 192);
    }

    /// However many plays a menu has: the viewer sees that many, and the last one ends on the last picture.
    #[test]
    fn a_number_of_plays_stays_what_it_is() {
        for (kind, frames, start) in [
            (DVD, 240, None),
            (DVD, 90, None),
            (DVD, 90, Some(38)),
            (DVD, 300, None),
            (DiscKind::BluRay, 192, None),
            (DiscKind::BluRay, 30, Some(10)),
            (DiscKind::BluRay, 600, None),
        ] {
            for times in 1..60 {
                let run = Run::of(kind, MenuLoops::Times(times), frames, start, NTSC);
                let runs = match run.loops {
                    MenuLoops::Once => 1,
                    MenuLoops::Times(runs) => {
                        assert!(runs > 1 || times == 1);
                        u64::from(runs)
                    }
                    MenuLoops::Forever => panic!("{times} plays for ever"),
                };
                let (intro, part) = (start.unwrap_or(0), frames - start.unwrap_or(0));
                let back = run.back_to().unwrap_or(0);
                let seen = run.frames() + (runs - 1) * (run.frames() - back);
                assert_eq!(seen, intro + u64::from(times) * part, "{times} of {frames}");
                // And the player comes back to at least ten seconds, if at all.
                assert!(runs == 1 || run.frames() - back >= 300, "{times}: {run:?}");
                assert!(
                    kind == DVD || runs == 1 || run.frames() - back >= 600,
                    "{times}: {run:?}"
                );
            }
        }
    }

    /// The sound of a loop goes on with the next one's first sample: eight seconds of it are a moment shorter than the 240
    /// pictures.
    #[test]
    fn the_sound_goes_on_from_play_to_play() {
        let rate = NTSC;
        let samples = 8 * 48_000;
        let sample = |at: usize| ((at % 30_000) as u16 + 1).to_be_bytes();
        let frame_bytes = 160;
        let mut data: Vec<u8> = (0..samples).flat_map(sample).collect();
        data.resize(240 * 1001 * 48 / 30 * 2, 0);
        let sound = LpcmStream {
            sample_rate: 48_000,
            channels: 1,
            bits: 16,
            data,
            frame_bytes,
            channel_mask: 0,
        };
        for (start, plays) in [(None, 2), (Some(150), 4)] {
            let run = Run::of(DVD, MenuLoops::Forever, 240, start, rate);
            let intro = start.unwrap_or(0) as usize * 1001 * 48 / 30;
            let all = run.sound(&sound, rate, 8.0).data;
            let whole = run.frames() as usize * 1001 * 48 / 30;
            assert_eq!(all.len(), (whole * 2).next_multiple_of(frame_bytes));
            let heard = samples + (plays - 1) * (samples - intro);
            for at in 0..heard {
                let from = if at < samples {
                    at
                } else {
                    intro + (at - samples) % (samples - intro)
                };
                assert_eq!(all[at * 2..at * 2 + 2], sample(from), "{start:?} at {at}");
            }
            assert!(all[heard * 2..].iter().all(|byte| *byte == 0));
        }
        // Half a frame short in each of ten plays, the last one's sound would be heard a sixth of a second early.
        let sound = LpcmStream {
            data: vec![1; 2 * (48_048 - 600)],
            ..sound
        };
        let run = Run::of(DVD, MenuLoops::Forever, 30, None, rate);
        let all = run.sound(&sound, rate, (48_048.0 - 600.0) / 48_000.0).data;
        for play in 0..10 {
            let at = play * 48_048 * 2;
            assert!(all[at..at + 2 * 47_448].iter().all(|byte| *byte == 1));
            let quiet = &all[at + 2 * 47_448..(at + 2 * 48_048).min(all.len())];
            assert!(quiet.iter().all(|byte| *byte == 0), "{play}");
        }
    }
}
