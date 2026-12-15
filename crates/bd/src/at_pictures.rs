//! M6.829: the sound, the chapters and the subtitles of an HD title where its pictures are.
//!
//! A timeline counts frames of the disc's standard, an HD title its own pictures: five frames of 29.97 a second are four
//! pictures of 23.976. A clip that is encoded gets as many pictures as end nearest its end on the timeline (M6.810), but
//! one that goes on the disc as it is has the pictures it has, up to half a frame more or less than the timeline counts
//! for it. Each such clip moved the ones after it by that much from their sound: a timeline of sixty of them was up to a
//! second off at its end. M6.1165: such a clip gets a picture more, or one fewer, for the next one to start where the
//! timeline has it ([`super::hd`]). Where that cannot be (nothing is encoded, or a player's buffer does not hold it), what
//! goes with the pictures is moved to them instead: the clip's sound to the frame nearest its first picture, chapters and
//! subtitles to its very time. The others stay at their places.

use disccraft_dvd::SubtitleTrack;
use disccraft_project::{AudioClip, Project, Timeline};

/// Ticks a second of the times on a disc (27 MHz).
const CLOCK: i128 = 27_000_000;
/// What the times are rounded by, or more (a tick of 90 kHz).
const ROUNDED: i64 = 300;

/// The start of a clip of a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Start {
    /// The frame of the timeline it starts at.
    pub(crate) frame: u64,
    /// The picture of the title that is its first one to be shown.
    pub(crate) picture: u64,
    /// M6.1165: how many of its pictures are not shown before that.
    pub(crate) hidden: u64,
    /// It is one part of the file with the clip before it, and both go on the disc as they are.
    pub(crate) goes_on: bool,
}

/// [`Start`] in times (27 MHz from the title's start).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    timeline: i64,
    /// Where that time is on the disc: the timeline's own when the clip is at most half a picture from it, which is as near
    /// as its pictures can be.
    disc: i64,
    /// When the first of its pictures is shown that is not hidden behind the clip before it, if any is.
    shown: Option<i64>,
}

/// Where the clips of a title start, on its timeline and on the disc, for a title whose pictures are not all where the
/// timeline has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Places {
    /// Each clip's, in order.
    starts: Vec<Place>,
    /// The disc standard's frames a second (numerator, denominator): what the timeline counts.
    standard: (u32, u32),
}

/// The time (27 MHz) of number `count` of what comes `num / den` times a second.
fn time_of(count: u64, (num, den): (u32, u32)) -> Option<i64> {
    let time = i128::from(count) * i128::from(den) * CLOCK;
    let num = i128::from(num).max(1);
    i64::try_from((time + num / 2) / num).ok()
}

impl Places {
    /// The places of the clips that start at `clips` of a title of `hd` pictures a second, on a timeline of `standard` frames;
    /// `None` when all of them are near enough.
    pub(crate) fn of(
        clips: impl Iterator<Item = Start>,
        standard: (u32, u32),
        hd: (u32, u32),
    ) -> Option<Self> {
        let near = time_of(1, hd)? / 2 + ROUNDED;
        let mut starts: Vec<Place> = Vec::new();
        for clip in clips {
            let timeline = time_of(clip.frame, standard)?;
            let first = time_of(clip.picture, hd)?;
            let before = starts.last().filter(|_| clip.goes_on);
            let disc = match before {
                // As far from its time as the part of the file it is in.
                Some(before) => {
                    timeline.saturating_add(before.disc.saturating_sub(before.timeline))
                }
                None => {
                    let disc = first.saturating_sub(time_of(clip.hidden, hd)?);
                    let far = disc.abs_diff(timeline) > near.unsigned_abs();
                    if far { disc } else { timeline }
                }
            };
            starts.push(Place {
                timeline,
                disc,
                shown: (clip.hidden > 0).then_some(first),
            });
        }
        starts
            .iter()
            .any(|place| place.disc != place.timeline || place.shown.is_some())
            .then_some(Self { starts, standard })
    }

    /// Where the time `time` of the timeline is on the disc (27 MHz from the title's start): as far behind its clip's
    /// first picture as it is behind the clip's start, and no further than the next clip's. M6.1165: and not before the first
    /// of its pictures that is shown.
    pub(crate) fn time(&self, time: i64) -> i64 {
        let (clip, end) = self.clip_at(time);
        let shown = clip.and_then(|clip| clip.shown);
        let on_disc = Self::moved(clip, time).min(end);
        shown.map_or(on_disc, |shown| on_disc.max(shown))
    }

    /// The clip that plays at the time `time` of the timeline, if one has started, and where the next one is on the disc.
    fn clip_at(&self, time: i64) -> (Option<&Place>, i64) {
        let next = self.starts.partition_point(|clip| clip.timeline <= time);
        let end = self.starts.get(next).map_or(i64::MAX, |clip| clip.disc);
        let clip = next.checked_sub(1).and_then(|clip| self.starts.get(clip));
        (clip, end)
    }

    /// Where the time `time` of the timeline, in the clip `clip`, is on the disc.
    fn moved(clip: Option<&Place>, time: i64) -> i64 {
        clip.map_or(time, |clip| {
            time.saturating_sub(clip.timeline).saturating_add(clip.disc)
        })
    }

    /// The frame of the disc's standard nearest to where frame `frame` of the timeline is on the disc.
    fn frame(&self, frame: u32) -> u32 {
        let Some(time) = time_of(u64::from(frame), self.standard) else {
            return frame;
        };
        let (num, den) = self.standard;
        let per = (i128::from(den) * CLOCK).max(1);
        let (clip, end) = self.clip_at(time);
        let on_disc = Self::moved(clip, time).min(end);
        let found = (i128::from(on_disc) * i128::from(num) + per / 2).div_euclid(per);
        u32::try_from(found).unwrap_or(0)
    }

    /// Moves the subtitles of `track`, of a title whose first picture is at `first_pts` (27 MHz), with the pictures.
    pub(crate) fn move_subtitles(&self, track: &mut SubtitleTrack, first_pts: i64) {
        let moved = |time: i64| first_pts.saturating_add(self.time(time.saturating_sub(first_pts)));
        for cue in &mut track.cues {
            cue.start = moved(cue.start);
            cue.end = moved(cue.end);
        }
        // A disc's own segments are timed in 90 kHz; they stay in the order they are read.
        let mut before = i64::MIN;
        for segment in &mut track.segments {
            let time = segment.pts.saturating_mul(300);
            let by = moved(time).saturating_sub(time).div_euclid(300);
            segment.pts = segment.pts.saturating_add(by);
            segment.dts = segment.dts.saturating_add(by).max(before).min(segment.pts);
            before = segment.dts;
        }
    }

    /// `timeline` with each clip of its sound where the pictures it starts with are.
    pub(crate) fn with_sound(&self, project: &Project, timeline: &Timeline) -> Timeline {
        let mut moved = timeline.clone();
        for track in &mut moved.audio {
            let clips = track.clips();
            let mut next: Option<(u32, u32)> = None;
            // From the last one on: each ends where the one behind it starts now.
            for (number, clip) in clips.into_iter().rev() {
                let start = self.frame(clip.start);
                let mut placed = AudioClip { start, ..clip };
                if let Some((was, now)) = next
                    && now > start
                    && let Some(length) = length_of(project, &clip, self.standard)
                {
                    let end = clip.start.saturating_add(length);
                    let room = now.saturating_sub(start);
                    // One that ended there, or ran on, still does; and none runs into the next.
                    if length > room || (end >= was && clip.trim_end.is_some()) {
                        placed.trim_end = Some(clip.trim_start.saturating_add(room));
                    }
                }
                next = Some((clip.start, start));
                let _ = track.set_clip(number, placed);
            }
        }
        moved
    }
}

/// The frames (`standard` a second) `clip` sounds for, `None` when its file cannot be read.
fn length_of(project: &Project, clip: &AudioClip, standard: (u32, u32)) -> Option<u32> {
    let end = match clip.trim_end {
        Some(end) => end,
        None => {
            let asset = project.assets.get(&clip.asset)?;
            let seconds = disccraft_transcode::probe_audio_seconds(&asset.media_file()).ok()?;
            // `as` saturates, and takes what is no number as 0.
            (seconds * f64::from(standard.0) / f64::from(standard.1.max(1))).ceil() as u32
        }
    };
    Some(end.saturating_sub(clip.trim_start)).filter(|length| *length > 0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{Places, Start};
    use disccraft_project::{AssetId, AudioClip, AudioTrack, Project};

    const NTSC: (u32, u32) = (30_000, 1001);
    const FILM: (u32, u32) = (24_000, 1001);

    /// A clip that starts at the frame `frame` with the picture `picture`.
    fn start(frame: u64, picture: u64) -> Start {
        Start {
            frame,
            picture,
            hidden: 0,
            goes_on: false,
        }
    }

    /// Clips of 42 pictures, 52.5 frames: 53 on the timeline.
    fn places(clips: u64) -> Option<Places> {
        let starts = (0..clips).map(|clip| start(clip * 53, clip * 42));
        Places::of(starts, NTSC, FILM)
    }

    /// M6.1165: a clip whose first pictures are hidden behind the one before it: its sound is at its place, a chapter at its
    /// start at the first picture it shows. And clips of one part of a file are as far from their times as the first is.
    #[test]
    fn hidden_pictures_move_only_what_is_on_them() {
        let second = |pictures: i64| pictures * 27_000_000 * 1001 / 24_000;
        let frame = |frame: i64| frame * 27_000_000 * 1001 / 30_000;
        // The second clip belongs at 40.8 pictures, the nearest one is 41; the one before it ends at 42.
        let hidden = Start {
            hidden: 1,
            ..start(51, 42)
        };
        let places = Places::of([start(0, 0), hidden].into_iter(), NTSC, FILM).unwrap();
        assert_eq!(places.time(frame(51)), second(42));
        assert_eq!(places.time(frame(52)), second(42));
        assert_eq!(places.time(frame(53)), frame(53));
        assert_eq!(places.frame(51), 51);
        // Three pictures of 24 a second late: so is the clip that goes on from it, whatever picture is its first.
        let goes_on = Start {
            goes_on: true,
            ..start(101, 85)
        };
        let clips = [start(0, 0), start(50, 43), goes_on, start(150, 120)];
        let places = Places::of(clips.into_iter(), NTSC, FILM).unwrap();
        let late = second(43) - frame(50);
        assert_eq!(places.time(frame(50)), second(43));
        assert_eq!(places.time(frame(101)), frame(101) + late);
        assert_eq!(places.time(frame(150)), frame(150));
        assert_eq!(places.frame(101), 105);
        // Half a picture is as near as can be, at any rate.
        assert_eq!(
            Places::of([start(5, 10)].into_iter(), NTSC, (60_000, 1001)),
            None
        );
        assert!(Places::of([start(5, 11)].into_iter(), NTSC, (60_000, 1001)).is_some());
    }

    #[test]
    fn times_go_with_the_pictures_of_their_clips() {
        // 17 ms is nearer than a picture: a title of two clips stays as it is.
        assert_eq!(places(2), None);
        let places = places(5).unwrap();
        let second = |pictures: i64| pictures * 27_000_000 * 1001 / 24_000;
        let frame = |frame: i64| frame * 27_000_000 * 1001 / 30_000;
        assert_eq!(places.time(0), 0);
        // A clip's start, and a frame behind it.
        assert_eq!(places.time(frame(3 * 53)), second(3 * 42));
        assert_eq!(places.time(frame(3 * 53 + 1)), second(3 * 42) + frame(1));
        // The last frame of a clip is not behind the next one's first picture.
        assert_eq!(places.time(frame(4 * 53) - 1), second(4 * 42));
        assert_eq!(places.time(-5), -5);
        assert!(places.time(i64::MAX) > i64::MAX / 2);
        // To the nearest frame: 1.5 frames early is 2 or 1.
        assert_eq!(places.frame(0), 0);
        assert!((3 * 53 - 2..3 * 53).contains(&places.frame(3 * 53)));
        assert_eq!(places.frame(u32::MAX), u32::MAX - 2);
    }

    #[test]
    fn subtitles_go_with_the_pictures_behind_them() {
        let places = places(9).unwrap();
        let frame = |frame: i64| frame * 27_000_000 * 1001 / 30_000;
        let second = |pictures: i64| pictures * 27_000_000 * 1001 / 24_000;
        // Read ten frames into the last clip, and shown two pictures behind it.
        let first_pts = 27_000_000;
        let (from, by) = (frame(8 * 53 + 10), frame(8 * 53) - second(8 * 42));
        assert_eq!(by, frame(4));
        let segment = |time: i64| disccraft_dvd::PgSegment {
            pts: (first_pts + time) / 300,
            dts: (first_pts + time) / 300 - 900,
            data: Vec::new(),
        };
        let mut track = disccraft_dvd::SubtitleTrack {
            language: None,
            cues: Vec::new(),
            segments: vec![segment(frame(10)), segment(from)],
        };
        let before = track.segments.clone();
        places.move_subtitles(&mut track, first_pts);
        assert_eq!(track.segments[0], before[0]);
        assert!((before[1].pts - track.segments[1].pts - by / 300).abs() <= 1);
        assert!((before[1].dts - track.segments[1].dts - by / 300).abs() <= 1);
        // A time out of range is not moved out of its order.
        track.segments[1].pts = i64::MAX;
        places.move_subtitles(&mut track, first_pts);
        assert!(track.segments[0].dts <= track.segments[1].dts);
    }

    #[test]
    fn places_out_of_range_are_not_moved() {
        assert_eq!(
            Places::of([start(0, 0), start(u64::MAX, 1)].into_iter(), NTSC, FILM),
            None
        );
        assert_eq!(Places::of([start(0, 9)].into_iter(), (0, 0), (0, 0)), None);
    }

    #[test]
    fn a_clip_of_the_sound_ends_where_the_next_one_starts() {
        let places = places(9).unwrap();
        let clip = |index: u32| AudioClip {
            asset: AssetId(1),
            start: index * 53,
            trim_start: 100,
            trim_end: Some(153),
        };
        let first = clip(0);
        let track = AudioTrack {
            asset: first.asset,
            language: String::new(),
            stream: 0,
            start: first.start,
            trim_start: first.trim_start,
            trim_end: first.trim_end,
            more: (1..9).map(clip).collect(),
        };
        let mut project = Project::default();
        let id = project.add_empty_timeline(None).unwrap();
        project.timeline_mut(id).unwrap().audio = vec![track];
        let moved = places.with_sound(&project, project.timeline(id).unwrap());
        let clips: Vec<AudioClip> = moved.audio[0].clips().into_iter().map(|(_, c)| c).collect();
        for (index, pair) in clips.windows(2).enumerate() {
            assert_eq!(
                pair[0].start + (pair[0].trim_end.unwrap() - pair[0].trim_start),
                pair[1].start,
                "{index}"
            );
            assert_eq!(pair[0].trim_start, 100);
        }
        // 42 pictures are 52.5 frames.
        assert_eq!(clips[8].start, 8 * 105 / 2);
        assert_eq!(clips[8].trim_end, Some(153));
    }
}
