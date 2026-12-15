//! Sound taken out of a transport stream ([`crate::ts_audio`]), played where the stream has it (M6.776).
//!
//! The frames taken out stand one after the other in their file. In the stream they do not always: recordings joined
//! end to end have a little too much or too little sound at each joint (a sound frame does not end where a picture
//! does), and packets lost on the way take sound with them. Played as it stands in the file, the sound would move away
//! from the picture with every joint and every loss. A [`Run`] is a stretch of frames that do follow each other;
//! between two runs there is silence, and one that starts before the one before it ends cuts that one short.

use std::sync::Arc;

use filmcraft_frame::AudioBuffer;
use filmcraft_media::{FrameRequest, MediaError, MediaInfo, MediaSource};
use filmcraft_time::Tick;

use crate::TICKS_PER_SECOND;

/// A stretch of sound frames that follow each other in the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// When its first frame is heard (90 kHz, the stream's clock).
    pub(crate) at: i64,
    /// That frame's number in the file the sound was taken out into.
    pub(crate) frame: u64,
}

/// How long the sound frames of a stream are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameLength {
    /// The samples of one, and how many there are a second (M6.854: at 44.1 kHz a frame is no whole number of the
    /// clock's ticks, so frames counted in those move away from their times).
    pub(crate) samples: i64,
    pub(crate) rate: i64,
}

impl FrameLength {
    /// Frames of `ticks` of the clock (90 kHz; 0: not known).
    pub(crate) fn of_ticks(ticks: i64) -> Self {
        Self {
            samples: ticks.max(0),
            rate: 90_000,
        }
    }

    /// How long `frames` of them last (90 kHz).
    pub(crate) fn ticks(self, frames: i64) -> i64 {
        let rate = i128::from(self.rate.max(1));
        let ticks = i128::from(self.samples) * i128::from(frames) * 90_000;
        i64::try_from((ticks + rate / 2).div_euclid(rate)).unwrap_or(i64::MAX)
    }
}

/// The runs of the sound frames that are heard at `times` (90 kHz, in the file's order; `None`: after the one before):
/// a new one where a frame is off from where the ones before it put it by more than half a frame (and a hundredth of a
/// second, as a clock may be a little uneven).
///
/// M6.854: only when none of the frames of a second from there on is where those before put it. Some programs write
/// times that are up to 60 ms off in turn, of sound that has no gap (an MPEG-1 program stream of ffmpeg's, for one): a tenth of it and
/// more was cut or silent. Near the end, where too few are left to tell, such times are left as they are. (A disc that
/// gets the sound as it is goes by the same rule: M6.826, `in_time` in disccraft-dvd's `demux`.)
pub(crate) fn runs(times: &[Option<i64>], length: FrameLength) -> Vec<Run> {
    agreed_runs(times, length, (a_second_of(length), allowed(length)))
}

/// How many frames there are in a second.
fn a_second_of(length: FrameLength) -> usize {
    let ticks = length.ticks(1).max(1);
    usize::try_from((90_000 + ticks - 1) / ticks).unwrap_or(usize::MAX)
}

/// M6.1110: [`runs`] for frames that a disc gets as they are, each at the nearest place there is for it. A new run also
/// starts where the frames from there on are all off by the same, however little (a recording joined to another by copying):
/// they were put where those before them had them, and then to the place nearest to that, up to a frame from their time in
/// all.
pub(crate) fn close_runs(times: &[Option<i64>], length: FrameLength) -> Vec<Run> {
    /// How far apart (90 kHz: 2 ms) times are the same: some files round them to a millisecond.
    const SAME: i64 = 180;
    /// How many frames are looked at, and how many of them have to say a time: of those that are left there, where a
    /// recording is shorter than that; and in sound whose times waver.
    const AHEAD: usize = 32;
    const TIMED: usize = 3;
    /// The fewest frames of a recording between others.
    const ALIKE: usize = 8;
    let place = |frame: u64| usize::try_from(frame).unwrap_or(usize::MAX);
    // How much later than where `run` puts it the frame `number` is heard, if it says so.
    let off = |run: &Run, number: usize| {
        let since = i64::try_from(number.saturating_sub(place(run.frame))).unwrap_or(i64::MAX);
        let time = times.get(number).copied().flatten()?;
        Some(time.saturating_sub(run.at.saturating_add(length.ticks(since))))
    };
    let runs = runs(times, length);
    let ends = runs.iter().skip(1).map(|next| place(next.frame));
    let ends = ends.chain([times.len()]);
    let mut close: Vec<Run> = Vec::with_capacity(runs.len());
    for (wide, end) in runs.iter().zip(ends) {
        let mut run = *wide;
        close.push(run);
        let mut wavers = false;
        for frame in place(wide.frame)..end {
            let Some(first) = off(&run, frame).filter(|off| off.saturating_abs() > SAME) else {
                continue;
            };
            let ahead = frame..frame.saturating_add(AHEAD).min(end);
            let is_same = |number: &usize| {
                let off = off(&run, *number);
                off.is_none_or(|off| off.saturating_sub(first).saturating_abs() <= SAME)
            };
            let alike = ahead.clone().take_while(is_same).count();
            let timed = ahead.take(alike).filter_map(|number| off(&run, number));
            let is_enough = if frame.saturating_add(alike) == end {
                !wavers
            } else {
                alike == AHEAD || (!wavers && alike >= ALIKE)
            };
            // (Off by more, and yet no run of its own: such times waver.)
            let is_near = |off: i64| off.saturating_abs() <= allowed(length);
            if is_enough && timed.count() >= TIMED && off(wide, frame).is_some_and(is_near) {
                let since = i64::try_from(frame.saturating_sub(place(run.frame)));
                let since = length.ticks(since.unwrap_or(i64::MAX));
                run = Run {
                    at: run.at.saturating_add(since).saturating_add(first),
                    frame: u64::try_from(frame).unwrap_or(u64::MAX),
                };
                close.push(run);
            } else {
                wavers = true;
            }
        }
    }
    close
}

/// How far (90 kHz) a frame may be from where those before it put it: half of one, and a hundredth of a second.
fn allowed(length: FrameLength) -> i64 {
    // Frames of no known length follow each other.
    if length.samples > 0 {
        (length.ticks(1) / 2).max(900)
    } else {
        i64::MAX
    }
}

/// The runs a new one of which starts wherever a frame is off: [`runs`] before M6.854, and how the media reader plays a
/// stream.
pub(crate) fn strict_runs(times: &[Option<i64>], length: FrameLength) -> Vec<Run> {
    agreed_runs(times, length, (1, allowed(length)))
}

/// The runs that start where none of the `agreeing` frames from there on is where the ones before put it, but for `allowed`
/// (90 kHz).
fn agreed_runs(
    times: &[Option<i64>],
    length: FrameLength,
    (agreeing, allowed): (usize, i64),
) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut wavers = false;
    for (frame, time) in times.iter().enumerate() {
        let Some(mut at) = *time else {
            continue;
        };
        if let Some(run) = runs.last() {
            // How much later than where its run puts it the frame `number` is heard.
            let off = |number: usize, time: i64| {
                let frames = u64::try_from(number).unwrap_or(u64::MAX);
                let frames = i64::try_from(frames.saturating_sub(run.frame)).unwrap_or(i64::MAX);
                time.saturating_sub(run.at.saturating_add(length.ticks(frames)))
            };
            let first = off(frame, at);
            if first.saturating_abs() <= allowed {
                continue;
            }
            let ahead = times.get(frame..).unwrap_or_default();
            // How much of it each of those is off too (negative: the other way).
            let (mut least, mut returns) = (i64::MAX, false);
            for (number, time) in (frame..).zip(ahead).take(agreeing) {
                if let Some(time) = *time {
                    let off = off(number, time);
                    returns |= off.saturating_abs() <= allowed;
                    least = least.min(off.saturating_mul(first.signum()));
                }
            }
            // Where it was a second ago; frames off both ways by more are two gaps, unless the times waver anyway.
            if returns || (wavers && least <= allowed) {
                wavers = true;
                continue;
            }
            if wavers {
                if ahead.len() < agreeing {
                    continue;
                }
                at = at.saturating_sub(first.saturating_sub(least.saturating_mul(first.signum())));
            }
        }
        runs.push(Run {
            at,
            frame: u64::try_from(frame).unwrap_or(u64::MAX),
        });
    }
    runs
}

/// A run in the media reader's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    /// When it starts, counted from the first picture (before it: negative).
    at: Tick,
    /// Where it starts and ends in the file.
    from: Tick,
    to: Tick,
}

/// The sound of the file `media` (its stream `stream`), each run of it at its time.
pub(crate) struct PlacedSound {
    media: Arc<dyn MediaSource>,
    stream: usize,
    info: MediaInfo,
    channels: usize,
    places: Vec<Place>,
}

impl PlacedSound {
    /// `media`'s sound, `frames` frames of it in `runs`, counted from the time `first` (90 kHz); `None` without sound.
    pub(crate) fn new(
        media: Arc<dyn MediaSource>,
        runs: &[Run],
        frames: u64,
        first: i64,
    ) -> Option<Self> {
        let mut info = media.info().clone();
        info.video = None;
        info.audio_streams.truncate(1);
        let channels = usize::try_from(info.audio_streams.first()?.channels).ok()?;
        let length = i128::from(info.duration.0.max(0));
        let frames = i128::from(frames.max(1));
        let place = |frame: u64| {
            Tick(i64::try_from(length * i128::from(frame).min(frames) / frames).unwrap_or(i64::MAX))
        };
        let per_90k = TICKS_PER_SECOND / 90_000;
        let places: Vec<Place> = runs
            .iter()
            .enumerate()
            .map(|(number, run)| Place {
                at: Tick(run.at.saturating_sub(first).saturating_mul(per_90k)),
                from: place(run.frame),
                to: runs
                    .get(number.saturating_add(1))
                    .map_or(info.duration, |next| place(next.frame)),
            })
            .collect();
        info.duration = end_of(&places);
        Some(Self {
            media,
            stream: 0,
            info,
            channels,
            places,
        })
    }

    /// M6.1130: the sound stream `stream` of `media`, which plays its samples one after the other from where the first one
    /// is, whatever their times say (LPCM in a stream): each run of `sound` at its time, counted from the time `first`
    /// (90 kHz). `None` without such a stream.
    pub(crate) fn of_samples(
        media: Arc<dyn MediaSource>,
        stream: usize,
        sound: &SampleRuns,
        first: i64,
    ) -> Option<Self> {
        let mut info = media.info().clone();
        info.video = None;
        info.audio_streams = vec![info.audio_streams.get(stream)?.clone()];
        let channels = usize::try_from(info.audio_streams.first()?.channels).ok()?;
        let per_90k = TICKS_PER_SECOND / 90_000;
        let at = |run: &Run| run.at.saturating_sub(first).saturating_mul(per_90k);
        let rate = i128::from(sound.rate.max(1));
        // How long the samples before number `sample` last.
        let length = |sample: u64| {
            let ticks = i128::from(sample).saturating_mul(i128::from(TICKS_PER_SECOND)) / rate;
            i64::try_from(ticks).unwrap_or(i64::MAX)
        };
        let begins = sound.runs.first()?;
        let begins = at(begins).saturating_sub(length(begins.frame));
        let place = |sample: u64| Tick(begins.saturating_add(length(sample)));
        let places: Vec<Place> = sound
            .runs
            .iter()
            .enumerate()
            .map(|(number, run)| Place {
                at: Tick(at(run)),
                from: place(run.frame),
                to: place(
                    sound
                        .runs
                        .get(number.saturating_add(1))
                        .map_or(sound.samples, |next| next.frame),
                ),
            })
            .collect();
        info.duration = end_of(&places);
        Some(Self {
            media,
            stream,
            info,
            channels,
            places,
        })
    }
}

/// Sound ends where its last run does.
fn end_of(places: &[Place]) -> Tick {
    places.last().map_or(Tick(0), |last| {
        let length = last.to.0.saturating_sub(last.from.0);
        Tick(last.at.0.saturating_add(length).max(0))
    })
}

/// M6.1130: LPCM in runs: the number of a run's first sample (of each channel) is its `frame`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SampleRuns {
    pub(crate) runs: Vec<Run>,
    /// How many samples there are, and how many a second.
    pub(crate) samples: u64,
    pub(crate) rate: u32,
}

impl SampleRuns {
    /// The runs of packets that have so many bits each and are heard at such a time (90 kHz; `None`: after the one before),
    /// of LPCM with `frame` bits a sample of all channels and `rate` samples a second. The packets may be of any length. The
    /// time of one may be that of any sample in it (ffmpeg's, when it copies a DVD's, moves slowly from the first to the last
    /// and back), so a new run starts where a second of them are off by more than a packet.
    pub(crate) fn of(
        packets: impl Iterator<Item = (u64, Option<i64>)>,
        frame: u64,
        rate: u32,
    ) -> Option<Self> {
        /// How uneven a clock may be beside that (90 kHz: 2 ms; a DVD's times are those of 80 samples).
        const UNEVEN: i64 = 180;
        if frame == 0 || rate == 0 {
            return None;
        }
        let mut bits = 0_u64;
        // The sample each packet starts with, and when it is heard.
        let packets: Vec<(u64, Option<i64>)> = packets
            .map(|(length, time)| {
                let sample = bits / frame;
                bits = bits.saturating_add(length);
                (sample, time)
            })
            .collect();
        let samples = bits / frame;
        let ticks = |sample: u64| {
            let ticks = u128::from(sample) * 90_000 / u128::from(rate);
            i64::try_from(ticks).unwrap_or(i64::MAX)
        };
        // As if they were all of one length.
        let count = i64::try_from(packets.len().max(1)).unwrap_or(i64::MAX);
        let length = FrameLength::of_ticks((ticks(samples) / count).max(1));
        let even: Vec<Option<i64>> = (0_i64..)
            .zip(&packets)
            .map(|(number, (sample, time))| {
                let before = length.ticks(number).saturating_sub(ticks(*sample));
                Some((*time)?.saturating_add(before))
            })
            .collect();
        let allowed = allowed(length).max(length.ticks(1).saturating_add(UNEVEN));
        let runs = agreed_runs(&even, length, (a_second_of(length), allowed))
            .into_iter()
            .filter_map(|run| {
                let (sample, _) = packets.get(usize::try_from(run.frame).ok()?)?;
                let number = i64::try_from(run.frame).ok()?;
                let before = length.ticks(number).saturating_sub(ticks(*sample));
                Some(Run {
                    at: run.at.saturating_sub(before),
                    frame: *sample,
                })
            })
            .collect();
        Some(Self {
            runs,
            samples,
            rate,
        })
    }
}

/// A file some of whose sound streams are played where they are placed, and all else as the media reader reads it
/// (M6.854).
struct Steadied {
    media: Arc<dyn MediaSource>,
    info: MediaInfo,
    sounds: Vec<Option<PlacedSound>>,
}

/// `media` with those of its sound streams that `sounds` holds played from there; `media` itself when it holds none.
pub(crate) fn steadied(
    media: Arc<dyn MediaSource>,
    sounds: Vec<Option<PlacedSound>>,
) -> Arc<dyn MediaSource> {
    if sounds.iter().all(Option::is_none) {
        return media;
    }
    let mut info = media.info().clone();
    for (stream, sound) in info.audio_streams.iter_mut().zip(&sounds) {
        if let Some(own) = sound
            .as_ref()
            .and_then(|sound| sound.info.audio_streams.first())
        {
            stream.channels = own.channels;
        }
    }
    Arc::new(Steadied {
        media,
        info,
        sounds,
    })
}

impl MediaSource for Steadied {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn video_frame(
        &self,
        req: FrameRequest,
    ) -> Result<Arc<filmcraft_frame::VideoFrame>, MediaError> {
        self.media.video_frame(req)
    }

    fn audio(
        &self,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        match self.sounds.first() {
            Some(Some(sound)) => sound.audio(start, frames, sample_rate),
            _ => self.media.audio(start, frames, sample_rate),
        }
    }

    fn audio_stream(
        &self,
        stream: usize,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        match self.sounds.get(stream) {
            Some(Some(sound)) => sound.audio(start, frames, sample_rate),
            _ => self.media.audio_stream(stream, start, frames, sample_rate),
        }
    }
}

/// The sample frame at `time`, `rate` of them a second.
fn sample(time: Tick, rate: u32) -> i64 {
    let ticks = i128::from(TICKS_PER_SECOND);
    i64::try_from((i128::from(time.0) * i128::from(rate) + ticks / 2).div_euclid(ticks))
        .unwrap_or(i64::MAX)
}

/// The parts of the sample frames `start..end` that the runs `places` (in order) fill: for each the first one, the
/// first after it, and where in the file the first one is.
fn parts(
    places: &[Place],
    (start, end): (i64, i64),
    rate: u32,
) -> impl Iterator<Item = (i64, i64, i64)> {
    let before = places
        .partition_point(|place| sample(place.at, rate) <= start)
        .saturating_sub(1);
    places
        .iter()
        .enumerate()
        .skip(before)
        .map_while(move |(number, place)| {
            let at = sample(place.at, rate);
            (at < end).then(|| {
                let next = places
                    .get(number.saturating_add(1))
                    .map_or(i64::MAX, |next| sample(next.at, rate));
                let from = sample(place.from, rate);
                let length = sample(place.to, rate).saturating_sub(from);
                let first = at.max(start);
                let last = at.saturating_add(length).min(next).min(end);
                (first, last, from.saturating_add(first.saturating_sub(at)))
            })
        })
        .filter(|(first, last, _)| first < last)
}

impl MediaSource for PlacedSound {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn video_frame(
        &self,
        _req: FrameRequest,
    ) -> Result<Arc<filmcraft_frame::VideoFrame>, MediaError> {
        Err(MediaError::NoStream("video"))
    }

    fn audio(
        &self,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        let mut sound = AudioBuffer::silence(sample_rate, self.channels, frames);
        let end = start.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
        for (first, last, from) in parts(&self.places, (start, end), sample_rate) {
            let length = usize::try_from(last.saturating_sub(first)).unwrap_or(0);
            let read = self
                .media
                .audio_stream(self.stream, from, length, sample_rate)?;
            let at = usize::try_from(first.saturating_sub(start)).unwrap_or(0);
            for (out, samples) in sound.channels.iter_mut().zip(&read.channels) {
                for (out, sample) in out.iter_mut().skip(at).zip(samples.iter().take(length)) {
                    *out = *sample;
                }
            }
        }
        Ok(sound)
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameLength, Place, Run, SampleRuns, close_runs, parts, runs, strict_runs};
    use crate::TICKS_PER_SECOND;
    use filmcraft_time::Tick;

    fn times(of: &[i64]) -> Vec<Option<i64>> {
        of.iter().copied().map(Some).collect()
    }

    /// Ten minutes of AAC at 44.1 kHz (a frame is 2 089.8 ticks of the clock) are one run; with frames a whole number of
    /// ticks long, a new one starts every half a minute.
    #[test]
    fn frames_of_a_broken_number_of_ticks_follow_each_other() {
        let exact = FrameLength {
            samples: 1_024,
            rate: 44_100,
        };
        let even: Vec<i64> = (0..26_000).map(|frame| 500 + exact.ticks(frame)).collect();
        assert_eq!(runs(&times(&even), exact), [Run { at: 500, frame: 0 }]);
        assert!(runs(&times(&even), FrameLength::of_ticks(2_089)).len() > 15);
    }

    /// Sound frames of 32 ms.
    #[test]
    fn runs_start_where_frames_do_not_follow() {
        let length = FrameLength::of_ticks(2880);
        let even: Vec<i64> = (0..10).map(|frame| 500 + frame * 2880).collect();
        assert_eq!(runs(&times(&even), length), [Run { at: 500, frame: 0 }]);
        // A clock a little uneven, a frame without a time, and nothing.
        let uneven: Vec<Option<i64>> = (0..10)
            .map(|frame| (frame != 4).then_some(500 + frame * 2880 + frame % 3 * 400))
            .collect();
        assert_eq!(runs(&uneven, length), [Run { at: 500, frame: 0 }]);
        assert_eq!(runs(&[], length), []);
        assert_eq!(
            runs(&times(&[0, 90_000]), FrameLength::of_ticks(0)),
            [Run { at: 0, frame: 0 }]
        );
        // Two frames lost, then one that starts 20 ms before the one before it ends.
        let broken: Vec<i64> = (0..3)
            .map(|frame| frame * 2880)
            .chain((5..8).map(|frame| frame * 2880))
            .chain((0..2).map(|frame| 8 * 2880 - 1800 + frame * 2880))
            .collect();
        assert_eq!(
            runs(&times(&broken), length),
            [
                Run { at: 0, frame: 0 },
                Run {
                    at: 5 * 2880,
                    frame: 3
                },
                Run {
                    at: 8 * 2880 - 1800,
                    frame: 6
                },
            ]
        );
    }

    /// M6.1130: LPCM is in packets of any length: what comes after a pause, after an overlap and after a lost packet starts at
    /// its time, and a packet whose time is a few samples off or missing goes on where the one before it ends.
    #[test]
    fn samples_are_placed_by_the_times_of_their_packets() {
        // 16-bit stereo; a recording is 100 packets of 502 and 503 samples in turn.
        let samples = |packet: i64| 502 + packet % 2;
        let recording = |start: i64| {
            let mut time = start * 15;
            (0..100_i64).map(move |packet| {
                let at = time / 8;
                time += samples(packet) * 15;
                let stated = (packet % 7 != 3).then_some(at + packet % 3 * 40);
                (u64::try_from(samples(packet) * 32).unwrap(), stated)
            })
        };
        // (In samples.) A pause of two seconds, an overlap of 20 ms, and one of 5 ms, which is too little to tell.
        let third = 2 * 50_250 + 96_000 - 960;
        let starts = [0, 50_250 + 96_000, third, third + 50_250 - 240];
        let packets = || starts.into_iter().flat_map(recording);
        let sound = SampleRuns::of(packets(), 32, 48_000).unwrap();
        assert_eq!((sound.samples, sound.rate), (4 * 50_250, 48_000));
        let expected: Vec<Run> = (0..3)
            .zip(starts)
            .map(|(number, start)| Run {
                at: start * 15 / 8,
                frame: number * 50_250,
            })
            .collect();
        assert_eq!(sound.runs, expected);
        // Two packets lost in the middle of the first one.
        let lossy = packets().enumerate();
        let lossy = lossy.filter(|(number, _)| !(40..42).contains(number));
        let sound = SampleRuns::of(lossy.map(|(_, packet)| packet), 32, 48_000).unwrap();
        assert_eq!(sound.runs.len(), 4);
        assert_eq!(sound.runs.get(1).unwrap().frame, 40 * 502 + 20);
        assert_eq!(SampleRuns::of(packets(), 0, 48_000), None);
        assert_eq!(
            SampleRuns::of(std::iter::empty(), 32, 48_000).unwrap().runs,
            []
        );
    }

    /// M6.1110: sound that goes on a little early or late from a place on (a recording joined to another) is put there, whose
    /// times are rounded to milliseconds too; times that waver leave it whole.
    #[test]
    fn a_small_step_is_kept_to() {
        let length = FrameLength::of_ticks(2880);
        for step in [-1300_i64, 900] {
            let exact = |frame: i64| frame * 2880 + if frame < 100 { 0 } else { step };
            let rounded = |frame: i64| (exact(frame) + 45).div_euclid(90) * 90;
            for (rounds, time) in [(false, &exact as &dyn Fn(i64) -> i64), (true, &rounded)] {
                let times: Vec<Option<i64>> = (0..200).map(|frame| Some(time(frame))).collect();
                assert_eq!(runs(&times, length).len(), 1);
                let close = close_runs(&times, length);
                let places: Vec<u64> = close.iter().map(|run| run.frame).collect();
                assert_eq!(places, [0, 100], "{step}, {rounds}");
                assert_eq!(close.last().unwrap().at, time(100));
                // (And where not every frame says its time.)
                let some: Vec<Option<i64>> = (0..200)
                    .map(|frame| (frame % 7 == 2 || frame == 0).then(|| time(frame)))
                    .collect();
                let close = close_runs(&some, length);
                assert_eq!(close.len(), 2, "{step}, {rounds}");
            }
        }
        // Recordings of 12 frames, early and late in turn, and a last one of 4.
        let turn = |turns: &[i64], frame: i64, each: i64| {
            let turn = frame / each % i64::try_from(turns.len()).unwrap();
            frame * 2880 + turns.get(usize::try_from(turn).unwrap()).unwrap()
        };
        let time = |frame: i64| turn(&[0, 1300, -1300], frame, 12);
        let times: Vec<Option<i64>> = (0..100).map(|frame| Some(time(frame))).collect();
        let close = close_runs(&times, length);
        let expected: Vec<Run> = (0..9)
            .map(|number| Run {
                at: time(number * 12),
                frame: u64::try_from(number).unwrap() * 12,
            })
            .collect();
        assert_eq!(close, expected);
        let waver = [0, -1200, 2100, -3600, 900, 1800, -2400];
        let times: Vec<Option<i64>> = (0..400).map(|frame| Some(turn(&waver, frame, 1))).collect();
        assert_eq!(close_runs(&times, length), runs(&times, length));
    }

    /// M6.854: times that waver by up to 60 ms (an MPEG-1 program stream of ffmpeg's) leave sound without a gap alone; one
    /// where three frames are missing is where they are, though the times waver on.
    #[test]
    fn times_that_waver_are_no_gaps() {
        let length = FrameLength::of_ticks(2880);
        let waver = [0, -1200, 2100, -3600, 900, 1800, -2400];
        let off = |frame: i64| {
            let number = usize::try_from(frame).unwrap() % waver.len();
            waver.get(number).copied().unwrap()
        };
        let even: Vec<i64> = (0..300)
            .map(|frame| 9000 + frame * 2880 + off(frame))
            .collect();
        assert_eq!(runs(&times(&even), length), [Run { at: 9000, frame: 0 }]);
        assert!(strict_runs(&times(&even), length).len() > 100);
        let lossy: Vec<i64> = (0..100)
            .chain(103..300)
            .map(|frame| 9000 + frame * 2880 + off(frame))
            .collect();
        let found = runs(&times(&lossy), length);
        let [_, after] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert!((99..=101).contains(&after.frame), "{found:?}");
        // Within half a frame and the waver of where they are.
        let due = 9000 + (i64::try_from(after.frame).unwrap() + 3) * 2880;
        assert!((after.at - due).abs() <= 3600, "{found:?}");
        // Steady times again, whose last frames are too few to tell.
        let end: Vec<i64> = (0..40)
            .map(|frame| frame * 2880)
            .chain([41 * 2880 + 1800])
            .collect();
        assert_eq!(runs(&times(&end), length).len(), 2);
    }

    #[test]
    fn runs_are_read_at_their_times() {
        let second = |seconds: i64| Tick(seconds * TICKS_PER_SECOND);
        // Ten samples a second: the file's seconds 0 to 2 at 1, 2 to 5 at 4 (a second of silence before it) and 5 to 6
        // at 6 (the one before it is cut by a second).
        let places = [(1, 0, 2), (4, 2, 5), (6, 5, 6)].map(|(at, from, to)| Place {
            at: second(at),
            from: second(from),
            to: second(to),
        });
        let read = |start, end| parts(&places, (start, end), 10).collect::<Vec<_>>();
        assert_eq!(read(0, 100), [(10, 30, 0), (40, 60, 20), (60, 70, 50)]);
        assert_eq!(read(0, 10), []);
        assert_eq!(read(15, 18), [(15, 18, 5)]);
        assert_eq!(read(25, 45), [(25, 30, 15), (40, 45, 20)]);
        assert_eq!(read(30, 40), []);
        assert_eq!(read(58, 62), [(58, 60, 38), (60, 62, 50)]);
        assert_eq!(read(70, 80), []);
        // Sound that starts before the first picture.
        let early = [Place {
            at: Tick(-TICKS_PER_SECOND / 2),
            from: second(0),
            to: second(2),
        }];
        assert_eq!(parts(&early, (0, 20), 10).collect::<Vec<_>>(), [(0, 15, 5)]);
    }
}
