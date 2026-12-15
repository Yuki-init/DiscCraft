//! M6.1040: DTS sound inside a video file (MKV, MP4 / QuickTime, a transport or a program stream) and in DTS files that
//! are more than core frames one after another (M6.1073: also in a WAV, [`crate::coded_words`]). DiscCraft has no decoder
//! for it, but a DVD and a Blu-ray carry its core
//! frames as they are, so a track's frames are taken out of their file here ([`write_dts`]): each where it is heard,
//! counted from the file's start as the decoded sound of the same file is ([`crate::file_start`],
//! [`crate::leading::video_start_90k`]), with silent frames of the same form where there is no sound.
//!
//! The frames are found by [`disccraft_psmux::es::dts::Cores`]: DTS-HD's extension is left out, as on an imported
//! Blu-ray ([`crate::bd_dts`]).
//!
//! A DTS stream of a transport stream is not listed by the media reader, nor (M6.1113) is one of a program stream beside
//! other sound. Those a disc carries are listed behind the streams it lists ([`crate::listed`]), so that the streams of
//! projects made before keep their numbers.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use craft_media::mpegts::{Codec, Kind};
use disccraft_psmux::es::DtsForm;
use disccraft_psmux::es::dts::{self, Cores};

use crate::TranscodeError;
use crate::placed_sound::FrameLength;
use crate::taken_frames::{
    CHUNK, Coding, Pieces, SECOND, SoundClip, Stream, in_matroska, in_mp4, in_stream,
};
use crate::undecoded::listed_sound;

/// The DTS sound of a stream, by its first core frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtsSound {
    /// What its frames have in common.
    pub form: DtsForm,
    /// The bytes of a frame.
    pub frame_bytes: usize,
}

impl DtsSound {
    /// The sound of the core frame `frame`.
    pub(crate) fn of(frame: &[u8]) -> Option<Self> {
        let (form, frame_bytes) = dts::frame_form(frame)?;
        Some(Self { form, frame_bytes })
    }

    /// What a disc's multiplexer asks of a frame.
    #[must_use]
    pub const fn frame(self) -> dts::DtsFrame {
        dts::DtsFrame {
            len: self.frame_bytes,
            sample_rate: self.form.sample_rate,
            channels: self.form.channels,
        }
    }

    /// Why a disc cannot carry it; `None` when it can.
    #[must_use]
    pub fn problem(self) -> Option<String> {
        dts::disc_problem(self.frame())
    }

    /// Its bits a second, as its frames have them.
    #[must_use]
    pub fn bit_rate(self) -> u32 {
        let bits = (self.frame_bytes as u64)
            .saturating_mul(8)
            .saturating_mul(u64::from(self.form.sample_rate));
        u32::try_from(bits / u64::from(self.form.frame_samples.max(1))).unwrap_or(u32::MAX)
    }

    /// As a remembered fact.
    pub(crate) fn told(self) -> String {
        let form = self.form;
        format!(
            "{},{},{},{},{},{}",
            form.sample_rate,
            form.frame_samples,
            form.channels,
            form.arrangement,
            u8::from(form.lfe),
            self.frame_bytes
        )
    }

    /// [`told`](Self::told) read back.
    pub(crate) fn heard(told: &str) -> Option<Self> {
        let mut parts = told.split(',').map(str::parse::<u32>);
        let mut next = || parts.next()?.ok();
        let form = DtsForm {
            sample_rate: next()?,
            frame_samples: next()?,
            channels: u8::try_from(next()?).ok()?,
            arrangement: u8::try_from(next()?).ok()?,
            lfe: next()? == 1,
        };
        let frame_bytes = usize::try_from(next()?).ok()?;
        Some(Self { form, frame_bytes })
    }
}

impl Coding for Cores {
    type Form = DtsForm;
    const NAME: &'static str = "DTS";

    fn take(&mut self, piece: &[u8], time: Option<i64>) -> Vec<(Option<i64>, Vec<u8>)> {
        Cores::take(self, piece, time)
    }

    fn form(frame: &[u8]) -> Option<DtsForm> {
        dts::frame_form(frame).map(|(form, _)| form)
    }

    fn length(form: DtsForm) -> FrameLength {
        FrameLength {
            samples: i64::from(form.frame_samples),
            rate: i64::from(form.sample_rate),
        }
    }

    fn silent(frame: &[u8]) -> Option<Vec<u8>> {
        dts::silent_frame(frame)
    }

    fn opened(path: &Path, stream: usize) -> Option<Stream> {
        opened(path, stream)
    }
}

/// The kinds of files looked into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Raw,
    /// A WAV whose samples are DTS (M6.1073).
    Wave,
    Matroska,
    Mp4,
    Transport,
    Program,
}

impl Container {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        if crate::undecoded::is_dts_file(path) {
            return Some(Self::Raw);
        }
        let mut head = Vec::new();
        let file = File::open(path).ok()?;
        let _ = file.take(4096).read_to_end(&mut head).ok()?;
        if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            return Some(Self::Matroska);
        }
        if head.starts_with(&[0, 0, 1, 0xBA]) {
            return Some(Self::Program);
        }
        if matches!(head.get(..4), Some(b"RIFF" | b"RF64" | b"BW64")) {
            let coded = crate::coded_words::in_wave(path)?;
            return coded.is_dts().then_some(Self::Wave);
        }
        if matches!(
            head.get(4..8),
            Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip")
        ) {
            return Some(Self::Mp4);
        }
        crate::ts_streams::packet_layout(&head).map(|_| Self::Transport)
    }
}

/// The DTS sound of the stream `stream` (as DiscCraft numbers a file's sound streams) of the file at `path`, as far as a
/// disc may carry it: its core frames. `None` for other sound, and for DTS without a core (DTS Express).
#[must_use]
pub fn dts_sound(path: &Path, stream: usize) -> Option<DtsSound> {
    static KNOWN: crate::Answers<(), Vec<Option<DtsSound>>> = crate::Answers::new();
    let look = || dts_streams(path, Container::of(path)?);
    let streams = KNOWN.of(path, (), look)?;
    streams.get(stream).copied().flatten()
}

/// [`dts_sound`] of every sound stream of the file at `path`; none of a file without DTS. `None` when it cannot be read.
fn dts_streams(path: &Path, container: Container) -> Option<Vec<Option<DtsSound>>> {
    let look = || {
        let streams = streams(path, container)?.into_iter();
        Some(
            streams
                .map(|stream| DtsSound::of(&stream?.first_frame::<Cores>()?))
                .collect(),
        )
    };
    let own = listed_sound(path);
    match container {
        Container::Raw | Container::Wave => facts(path, look),
        Container::Transport | Container::Program if !own.is_empty() => {
            if !own.iter().any(|(_, sound)| sound.dts().is_some()) {
                return Some(Vec::new());
            }
            let before = crate::audio_stream_count(path).checked_sub(own.len())?;
            let own = own.into_iter().map(|(_, sound)| sound.dts());
            Some(std::iter::repeat_n(None, before).chain(own).collect())
        }
        Container::Transport => Some(Vec::new()),
        Container::Matroska | Container::Mp4 | Container::Program => {
            // Only a file that has any is looked into, and the streams must be the ones the media reader lists, one for
            // one.
            let undecoded = crate::undecoded_streams(path);
            let mut kinds = undecoded.iter().flatten();
            if !kinds.any(|kind| crate::undecoded::is_dts_name(kind)) {
                return Some(Vec::new());
            }
            facts(path, look).filter(|found| found.len() == undecoded.len())
        }
    }
}

/// What `look` finds out about the sound streams of the file at `path`, remembered. (Not when it cannot be read now.)
fn facts(
    path: &Path,
    look: impl FnOnce() -> Option<Vec<Option<DtsSound>>>,
) -> Option<Vec<Option<DtsSound>>> {
    // ("dts sound" was told before M6.1073, without DTS in words of 14 bits or with their low byte first.)
    const FACT: &str = "dts sound 2";
    if let Some(told) = crate::media_cache::fact(FACT, path) {
        return Some(told.split('|').map(DtsSound::heard).collect());
    }
    let found = look()?;
    let told: Vec<String> = found
        .iter()
        .map(|sound| sound.map(DtsSound::told).unwrap_or_default())
        .collect();
    crate::media_cache::remember(FACT, path, &told.join("|"));
    Some(found)
}

/// The sound streams of the file at `path`, in its order: `None` for those that are not DTS.
fn streams(path: &Path, container: Container) -> Option<Vec<Option<Stream>>> {
    match container {
        Container::Raw | Container::Wave => {
            let file = File::open(path).ok()?;
            let length = file.metadata().ok()?.len();
            let coded = match container {
                Container::Wave => Some(crate::coded_words::in_wave(path)?),
                _ => crate::coded_words::in_raw(path),
            };
            let (start, end) = coded.map_or((0, length), |coded| (coded.start, coded.end));
            let chunks = end.saturating_sub(start).div_ceil(CHUNK as u64);
            Some(vec![Some(Stream {
                count: usize::try_from(chunks).ok()?,
                times: Vec::new(),
                starts: coded.map_or(0, |coded| coded.at),
                heard: 0,
                pieces: Pieces::Raw {
                    file,
                    start,
                    end,
                    words: coded.map(|coded| coded.words),
                },
            })])
        }
        Container::Matroska => in_matroska(path, |coding| coding.starts_with("A_DTS")),
        // (DTS there is often described as AAC: its first bytes tell.)
        Container::Mp4 => in_mp4(path, crate::undecoded::is_dts),
        Container::Transport | Container::Program => {
            let (_, file) = crate::ts_index::open(path)?;
            let sounds = file.streams.iter().enumerate();
            let sounds = sounds.filter(|(_, stream)| stream.kind() == Kind::Audio);
            let streams = sounds.map(|(number, stream)| {
                (stream.codec == Codec::Dts).then(|| in_stream(path, &file, number))?
            });
            Some(streams.collect())
        }
    }
}

/// The stream `stream`, as DiscCraft numbers a file's, of the file at `path`.
fn opened(path: &Path, stream: usize) -> Option<Stream> {
    let own = listed_sound(path);
    if own.is_empty() {
        return streams(path, Container::of(path)?)?.get_mut(stream)?.take();
    }
    // (They come after the ones the media reader lists.)
    let before = crate::audio_stream_count(path).checked_sub(own.len())?;
    let (id, _) = own.get(stream.checked_sub(before)?)?;
    let (_, file) = crate::ts_index::open(path)?;
    in_stream(
        path,
        &file,
        file.streams.iter().position(|one| one.id == *id)?,
    )
}

/// Whether the DTS file at `path` is core frames of one form one after another and nothing else, as a disc's
/// multiplexer takes it. One of DTS-HD, or cut short, is not. The answer is remembered.
#[must_use]
pub fn is_plain_dts(path: &Path) -> bool {
    const FACT: &str = "plain dts";
    if let Some(told) = crate::media_cache::fact(FACT, path) {
        return told == "1";
    }
    let look = || -> io::Result<bool> {
        let mut reader = BufReader::with_capacity(CHUNK, File::open(path)?);
        let mut first = None;
        let mut head = Vec::new();
        loop {
            head.clear();
            if reader.by_ref().take(16).read_to_end(&mut head)? == 0 {
                return Ok(first.is_some());
            }
            let Some((form, len)) = dts::frame_form(&head) else {
                return Ok(false);
            };
            let rest = len.saturating_sub(head.len()) as u64;
            if *first.get_or_insert(form) != form
                || io::copy(&mut reader.by_ref().take(rest), &mut io::sink())? != rest
            {
                return Ok(false);
            }
        }
    };
    let Ok(plain) = look() else {
        return false;
    };
    crate::media_cache::remember(FACT, path, if plain { "1" } else { "0" });
    plain
}

/// How long the sound of the file at `path` is (seconds), when it is DTS and nothing else. M6.1073: of one with more than
/// core frames (DTS-HD, whose frames have no one size, or a WAV) they are counted, all of it read for it once.
#[must_use]
pub fn dts_seconds(path: &Path) -> Option<f64> {
    const FACT: &str = "dts seconds";
    /// More than two frames.
    const TWO: u64 = 1 << 15;
    let container = Container::of(path)
        .filter(|container| matches!(container, Container::Raw | Container::Wave))?;
    if let Some(told) = crate::media_cache::fact(FACT, path) {
        let told = told.parse::<f64>().ok();
        return told.filter(|seconds| seconds.is_finite() && *seconds > 0.0);
    }
    let mut head = Vec::new();
    let file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let _ = file.take(TWO).read_to_end(&mut head).ok()?;
    let follows = |(_, size): (DtsForm, usize)| dts::frame_form(head.get(size..)?);
    if dts::frame_form(&head).and_then(follows).is_some() {
        return dts::seconds_of(&head, length);
    }
    let sound = dts_sound(path, 0)?;
    let mut stream = streams(path, container)?.pop()??;
    let mut cores = Cores::default();
    let mut frames = 0_i64;
    let count = stream.count;
    stream
        .read(0..count, |_, bytes| {
            let found = cores.take(bytes, None).len();
            frames = frames.saturating_add(i64::try_from(found).unwrap_or(0));
            Ok(true)
        })
        .ok()?;
    let length = Cores::length(sound.form).ticks(frames);
    let seconds = stream.starts.saturating_add(length) as f64 / SECOND as f64;
    crate::media_cache::remember(FACT, path, &seconds.to_string());
    (frames > 0).then_some(seconds)
}

/// Writes the parts `clips` (in the order they go) of DTS sound into the file `out`, as core frames one after another
/// with no gap: silent frames where there is no sound, and a frame left out where the one before it still plays, so that
/// each is heard within half a frame (5.3 ms) of its time, and the first ones exactly at it. The answer is how long after
/// 0 the first frame starts (90 kHz; less than a frame).
///
/// # Errors
///
/// [`TranscodeError::Unsupported`] when a part is not DTS a disc carries, or they are of more than one form; another when
/// a file cannot be read or written.
pub fn write_dts(clips: &[SoundClip<'_>], out: &Path) -> Result<i64, TranscodeError> {
    let refuse = |path: &Path, message: &str| {
        TranscodeError::Unsupported(format!("{}: {message}", path.display()))
    };
    let mut form = None;
    for clip in clips {
        let sound = dts_sound(clip.path, clip.stream)
            .ok_or_else(|| refuse(clip.path, "it has no DTS sound that can be taken out"))?;
        if let Some(problem) = sound.problem() {
            return Err(refuse(clip.path, &problem));
        }
        if *form.get_or_insert(sound.form) != sound.form {
            let message = "its DTS sound has another form than the one before it";
            return Err(refuse(clip.path, message));
        }
    }
    let form = form.ok_or_else(|| refuse(out, "no DTS sound to write"))?;
    crate::taken_frames::write::<Cores>(clips, form, out)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use disccraft_test_support::TempDir;
    use std::fs;
    use std::process::Command;

    /// A frame of 48 kHz in 90 kHz ticks.
    const FRAME: i64 = 960;

    /// Runs ffmpeg in `dir`.
    fn ffmpeg(dir: &TempDir, args: &[&str]) {
        let tool = disccraft_test_support::ffmpeg().unwrap();
        let done = Command::new(tool)
            .args(["-v", "error", "-nostdin", "-y"])
            .args(args)
            .current_dir(dir.join("."))
            .status()
            .unwrap();
        assert!(done.success(), "{args:?}");
    }

    /// Four seconds of noise as a DTS file (`s.dts`; no two frames are alike) and of a video (`v.mkv`); the frames.
    fn material(name: &str) -> Option<(TempDir, Vec<Vec<u8>>)> {
        if disccraft_test_support::ffmpeg().is_none() {
            eprintln!("skipped: no ffmpeg");
            return None;
        }
        let dir = TempDir::new(name).unwrap();
        let noise = "anoisesrc=r=48000:d=4:a=0.3:seed=5";
        let rate = ["-ac", "2", "-c:a", "dca", "-strict", "-2", "-b:a", "768k"];
        ffmpeg(
            &dir,
            &[&["-f", "lavfi", "-i", noise][..], &rate, &["s.dts"]].concat(),
        );
        let video = "testsrc2=s=320x240:r=25:d=4";
        let coding = ["-c:v", "mpeg2video", "-g", "12", "v.mkv"];
        ffmpeg(&dir, &[&["-f", "lavfi", "-i", video][..], &coding].concat());
        let frames = frames(&fs::read(dir.join("s.dts")).unwrap());
        assert_eq!(frames.len(), 375);
        Some((dir, frames))
    }

    /// The core frames of `stream`, which is nothing but them.
    fn frames(stream: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let mut rest = stream;
        while !rest.is_empty() {
            let (_, length) = dts::frame_form(rest).expect("a core frame");
            let (frame, behind) = rest.split_at(length);
            frames.push(frame.to_vec());
            rest = behind;
        }
        frames
    }

    /// Writes `clips` and checks every frame: `heard` tells what time of the sound should be heard at a time (90 kHz),
    /// and the frame written there must be it within half a frame (and the millisecond a Matroska file counts in). The
    /// answer is the delay and how many frames were written.
    fn checked(
        dir: &TempDir,
        name: &str,
        clips: &[SoundClip<'_>],
        sound: &[Vec<u8>],
        heard: impl Fn(i64) -> Option<i64>,
    ) -> (i64, usize) {
        let out = dir.join("out.dts");
        let delay = write_dts(clips, &out).unwrap();
        assert!((0..FRAME).contains(&delay), "{name}: {delay}");
        let written = frames(&fs::read(&out).unwrap());
        let silent = dts::silent_frame(&sound[0]).unwrap();
        for (number, frame) in (0..).zip(&written) {
            let time = delay + number * FRAME;
            // What should be heard where this frame starts (or in its middle, at the start of a part).
            let middle = || Some(heard(time + FRAME / 2)? - FRAME / 2);
            let is_expected = match (0..).zip(sound).find(|(_, own)| *own == frame) {
                Some((own, _)) => heard(time)
                    .or_else(middle)
                    .is_some_and(|at| (at - own * FRAME).abs() <= FRAME / 2 + 90),
                None => *frame == silent && heard(time + FRAME / 2).is_none(),
            };
            let found = (0..).zip(sound).find(|(_, own)| *own == frame);
            let found = found.map(|(own, _): (i64, _)| own);
            assert!(
                is_expected,
                "{name}: frame {number} at {time} is {found:?} (silent: {}), expected {:?}",
                *frame == silent,
                heard(time).map(|at| at / FRAME)
            );
        }
        let mut left = std::fs::read_dir(dir).into_iter().flatten().flatten();
        assert!(
            !left.any(|entry| entry.path().extension().is_some_and(|it| it == "part")),
            "{name}"
        );
        (delay, written.len())
    }

    /// M6.1040: the DTS of a file comes out of every container as the frames that went in, each when it is heard: whole,
    /// and a part of it put somewhere else.
    #[test]
    fn frames_come_out_of_every_container() {
        let Some((dir, sound)) = material("dts-containers") else {
            return;
        };
        for name in ["a.mkv", "a.mp4", "a.mov", "a.vob", "a.ts", "a.m2ts"] {
            let sources = ["-i", "v.mkv", "-i", "s.dts", "-c", "copy", "-strict", "-2"];
            ffmpeg(&dir, &[&sources[..], &[name]].concat());
            let path = dir.join(name);
            let found = dts_sound(&path, 0).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(found.form.channels, 2, "{name}");
            assert_eq!(found.frame_bytes, sound[0].len(), "{name}");
            assert_eq!(found.problem(), None, "{name}");
            assert_eq!(dts_sound(&path, 1), None, "{name}");
            assert_eq!(crate::audio_stream_count(&path), 1, "{name}");
            assert_eq!(crate::unlisted_sound(&path), None, "{name}");

            let whole = SoundClip {
                path: &path,
                stream: 0,
                at: 0,
                from: 0,
                to: None,
                moved: None,
            };
            let (delay, count) = checked(&dir, name, &[whole], &sound, Some);
            assert_eq!((delay, count), (0, sound.len()), "{name}");
            // From second 1 to 2.5, half a second in: 47 silent frames, then 141 of its own.
            let part = SoundClip {
                at: SECOND / 2,
                from: SECOND,
                to: Some(SECOND * 5 / 2),
                ..whole
            };
            let own = |time: i64| (time >= SECOND / 2).then_some(time + SECOND / 2);
            let (_, count) = checked(&dir, name, &[part], &sound, own);
            assert!((187..=189).contains(&count), "{name}: {count}");
            // Two parts with silence between them.
            let first = SoundClip {
                to: Some(SECOND),
                ..whole
            };
            let second = SoundClip {
                at: SECOND * 2,
                from: SECOND * 3,
                ..whole
            };
            let own = |time: i64| match time {
                time if time < SECOND => Some(time),
                time if time >= SECOND * 2 => Some(time + SECOND),
                _ => None,
            };
            let (_, count) = checked(&dir, name, &[first, second], &sound, own);
            assert!((280..=282).contains(&count), "{name}: {count}");
        }
    }

    /// M6.1115: a transport stream with DTS and nothing else is a sound file, as long as that sound, and all of it comes out
    /// of it; also one that says it is private data, as DVB has sound.
    #[test]
    fn dts_alone_in_a_transport_stream_is_a_sound() {
        let Some((dir, sound)) = material("dts-alone-ts") else {
            return;
        };
        let forms: [(&str, &[&str]); 3] = [
            ("a.ts", &[]),
            ("b.m2ts", &["-mpegts_m2ts_mode", "1"]),
            ("c.ts", &["-mpegts_flags", "+system_b"]),
        ];
        for (name, options) in forms {
            let sources = ["-i", "s.dts", "-c", "copy", "-strict", "-2"];
            ffmpeg(&dir, &[&sources[..], options, &[name]].concat());
            let path = dir.join(name);
            assert!(crate::holds_sound_alone(&path), "{name}");
            assert_eq!(crate::undecoded_alone(&path), None, "{name}");
            assert_eq!(crate::audio_stream_count(&path), 1, "{name}");
            let seconds = crate::probe_audio_seconds(&path).unwrap();
            // (A frame more: the last packet may hold fewer of them than the others.)
            assert!((4.0..4.011).contains(&seconds), "{name}: {seconds}");
            assert_eq!(
                crate::undecoded_sound(&path, 0).as_deref(),
                Some("DTS"),
                "{name}"
            );
            assert!(crate::source::Source::open(&path).is_err(), "{name}");
            let whole = SoundClip {
                path: &path,
                stream: 0,
                at: 0,
                from: 0,
                to: None,
                moved: None,
            };
            let (delay, count) = checked(&dir, name, &[whole], &sound, Some);
            assert_eq!((delay, count), (0, sound.len()), "{name}");
        }
    }

    /// M6.1040: sound that starts after the picture keeps its place. Sound that starts before it is heard from its start in
    /// an MKV and an MP4, which start with the first of both, and from the picture in a transport or a program stream, as
    /// decoded sound is.
    #[test]
    fn frames_keep_step_with_the_picture() {
        let Some((dir, sound)) = material("dts-step") else {
            return;
        };
        for name in ["a.mkv", "a.mp4", "a.vob", "a.ts"] {
            for (late, early) in [("0.35", "0"), ("0", "0.4")] {
                let arguments = [
                    ["-itsoffset", early, "-i", "v.mkv"],
                    ["-itsoffset", late, "-i", "s.dts"],
                ];
                let coding = ["-map", "0:v", "-map", "1:a", "-c", "copy"];
                let out = ["-strict", "-2", name];
                ffmpeg(&dir, &[&arguments.concat()[..], &coding, &out].concat());
                let path = dir.join(name);
                let whole = SoundClip {
                    path: &path,
                    stream: 0,
                    at: 0,
                    from: 0,
                    to: None,
                    moved: None,
                };
                let shift = match (early, name) {
                    ("0", _) => -31_500,
                    (_, "a.mkv" | "a.mp4") => 0,
                    _ => 36_000,
                };
                let own = |time: i64| Some(time + shift).filter(|at| *at >= 0);
                let (_, count) = checked(&dir, name, &[whole], &sound, own);
                // (The silence before sound that starts late is no sign that it decodes.)
                let undecoded = crate::undecoded_sound(&path, 0);
                assert_eq!(undecoded.as_deref(), Some("DTS"), "{name} {late}");
                let expected = sound.len() as i64 - shift / FRAME;
                assert!(
                    (count as i64 - expected).abs() <= 1,
                    "{name} {late}: {count}"
                );
            }
        }
    }

    /// M6.1040: a DTS file is read however it starts and ends, and only one of nothing but core frames goes on a disc
    /// without being written again.
    #[test]
    fn files_of_more_than_core_frames_are_not_plain() {
        let Some((dir, sound)) = material("dts-plain") else {
            return;
        };
        let file = dir.join("s.dts");
        assert!(is_plain_dts(&file));
        assert_eq!(dts_sound(&file, 0).map(DtsSound::bit_rate), Some(768_000));
        let stream = sound.concat();
        // Cut short in the last frame, and with an extension substream (a header of 8 bytes, 64 in all) behind each.
        let cut = stream[..stream.len() - 100].to_vec();
        let mut extension = vec![0x64, 0x58, 0x20, 0x25];
        // (Behind 11 bits the header's size less 1 in 8 and the substream's in 16.)
        let sizes: u64 = 7 << 29 | 63 << 13;
        extension.extend_from_slice(&sizes.to_be_bytes()[2..]);
        extension.resize(64, 0x11);
        let joined = sound
            .iter()
            .flat_map(|frame| [&frame[..], &extension].concat());
        for (name, bytes, whole) in [
            ("cut.dts", cut, sound.len() - 1),
            ("hd.dts", joined.collect(), sound.len()),
        ] {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            assert!(!is_plain_dts(&path), "{name}");
            let clip = SoundClip {
                path: &path,
                stream: 0,
                at: 0,
                from: 0,
                to: None,
                moved: None,
            };
            let out = dir.join("out.dts");
            assert_eq!(write_dts(&[clip], &out).unwrap(), 0, "{name}");
            let written = frames(&fs::read(&out).unwrap());
            assert!(written == sound[..whole], "{name}: {}", written.len());
        }
    }

    /// M6.1040: the DTS streams of a transport stream are listed behind the streams the media reader lists, so that those
    /// keep their numbers; each has its language.
    #[test]
    fn dts_of_a_transport_stream_is_listed_last() {
        let Some((dir, sound)) = material("dts-listed") else {
            return;
        };
        let sources = ["-i", "v.mkv", "-i", "s.dts"];
        let maps = ["-map", "0:v", "-map", "1:a", "-map", "1:a"];
        let coding = ["-c:v", "copy", "-c:a:0", "copy", "-c:a:1", "ac3"];
        let languages = [
            ["-metadata:s:a:0", "language=jpn"],
            ["-metadata:s:a:1", "language=fra"],
        ];
        let arguments = [&sources[..], &maps, &coding, &languages.concat(), &["a.ts"]];
        ffmpeg(&dir, &arguments.concat());
        let path = dir.join("a.ts");
        assert_eq!(crate::audio_stream_count(&path), 2);
        assert_eq!(dts_sound(&path, 0), None);
        let found = dts_sound(&path, 1).unwrap();
        assert_eq!(found.frame_bytes, sound[0].len());
        assert_eq!(crate::undecoded_sound(&path, 0), None);
        assert_eq!(crate::undecoded_sound(&path, 1).as_deref(), Some("DTS"));
        assert_eq!(crate::unlisted_sound(&path), None);
        let languages = crate::audio_stream_languages(&path);
        assert_eq!(languages, [Some("fra".to_owned()), Some("jpn".to_owned())]);
        // The one the reader decodes is read as before; the other one says what it is.
        let source = crate::source::Source::open(&path).unwrap();
        assert!(source.media().audio_stream(0, 0, 480, 48_000).is_ok());
        let refused = source.media().audio_stream(1, 0, 480, 48_000).unwrap_err();
        assert!(refused.to_string().contains("DTS"), "{refused}");
    }

    /// M6.1113: so is the DTS of a program stream (a DVD's file): the media reader does not list it beside other sound. DTS
    /// that no disc carries is named as sound that is left out.
    #[test]
    fn dts_of_a_program_stream_is_listed_last() {
        let Some((dir, sound)) = material("dts-dvd") else {
            return;
        };
        let cd = ["-ar", "44100", "-c:a", "dca", "-strict", "-2", "cd.dts"];
        ffmpeg(&dir, &[&["-i", "s.dts"][..], &cd].concat());
        // Where the DTS is in the file, and what is beside it.
        for (name, dts, codecs) in [
            ("a.vob", "s.dts", ["copy", "ac3"]),
            ("b.mpg", "s.dts", ["copy", "pcm_s16be"]),
            ("c.vob", "s.dts", ["mp2", "copy"]),
            ("d.vob", "cd.dts", ["copy", "ac3"]),
        ] {
            let sources = ["-i", "v.mkv", "-i", dts, "-i", "s.dts"];
            let from = codecs.map(|codec| if codec == "copy" { "1:a" } else { "2:a" });
            let maps = ["-map", "0:v", "-map", from[0], "-map", from[1]];
            let coding = ["-c:v", "copy", "-c:a:0", codecs[0], "-c:a:1", codecs[1]];
            let form = ["-strict", "-2", "-f", "dvd", name];
            ffmpeg(&dir, &[&sources[..], &maps, &coding, &form].concat());
            let path = dir.join(name);
            assert_eq!(crate::undecoded_sound(&path, 0), None, "{name}");
            let source = crate::source::Source::open(&path).unwrap();
            let heard = source.media().audio_stream(0, 24_000, 480, 48_000).unwrap();
            assert!(heard.peaks().iter().any(|peak| *peak > 0.01), "{name}");
            let is_ac3 = crate::ac3_sound(&path, 0).is_some();
            assert_eq!(is_ac3, codecs.contains(&"ac3"), "{name}");
            if dts == "cd.dts" {
                assert_eq!(crate::audio_stream_count(&path), 1, "{name}");
                assert_eq!(crate::unlisted_sound(&path), Some("DTS"), "{name}");
                continue;
            }
            assert_eq!(crate::audio_stream_count(&path), 2, "{name}");
            assert_eq!(crate::unlisted_sound(&path), None, "{name}");
            assert_eq!(dts_sound(&path, 0), None, "{name}");
            let found = dts_sound(&path, 1).unwrap();
            assert_eq!(found.frame_bytes, sound[0].len(), "{name}");
            let undecoded = crate::undecoded_sound(&path, 1);
            assert_eq!(undecoded.as_deref(), Some("DTS"), "{name}");
            let refused = source.media().audio_stream(1, 0, 480, 48_000).unwrap_err();
            assert!(refused.to_string().contains("DTS"), "{name}: {refused}");
            let clip = SoundClip {
                path: &path,
                stream: 1,
                at: 0,
                from: 0,
                to: None,
                moved: None,
            };
            let (delay, count) = checked(&dir, name, &[clip], &sound, Some);
            assert_eq!((delay, count), (0, sound.len()), "{name}");
        }
    }

    /// What is remembered of a sound is read back, and nonsense is nothing.
    #[test]
    fn a_sound_is_remembered() {
        let sound = DtsSound {
            form: DtsForm {
                sample_rate: 48_000,
                frame_samples: 512,
                channels: 6,
                arrangement: 9,
                lfe: true,
            },
            frame_bytes: 2012,
        };
        assert_eq!(DtsSound::heard(&sound.told()), Some(sound));
        assert_eq!(sound.bit_rate(), 1_509_000);
        for told in ["", "1", "48000,512,300,9,1,2012", "a,b,c,d,e,f"] {
            assert_eq!(DtsSound::heard(told), None, "{told}");
        }
    }
}
