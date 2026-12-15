//! M6.1107: the Dolby Digital (AC-3) inside an MKV, an MP4, a QuickTime file, (M6.1110) a transport or program stream or
//! (M6.1153) an AVI, whose frames a disc carries as they are.
//! They are taken out ([`write_ac3`]) as DTS is ([`crate::dts`]): each where it is heard, with silent frames of the same form
//! where there is no sound. Before, they were decoded and made Dolby Digital once more, with fewer bits.
//!
//! M6.1153: that beside Dolby TrueHD, in a film copied from a Blu-ray, too: one film's was before ([`crate::true_hd_ac3`]), but
//! not that of films joined, or of a film with a part cut out.
//!
//! A track can be taken out when its frames are all of one form. Dolby Digital Plus (E-AC-3) is not: no DVD carries it, and
//! a Blu-ray only beside Dolby Digital.

use std::fs::File;
use std::ops::Range;
use std::path::Path;

use craft_media::ReadSeekSource;
use craft_media::matroska::{self, OpenOptions};
use craft_media::mpegts::{Codec, StreamId};
use disccraft_psmux::es::ac3::first_frame_format;
use disccraft_psmux::es::pieces;

use crate::bd_ac3::{self, Syncframe};
use crate::dts::Container;
use crate::placed_sound::FrameLength;
use crate::taken_frames::{
    CHUNK, Coding, Pieces, SoundClip, Stream, in_avi, in_matroska, in_mp4, in_stream, write,
};
use crate::undecoded::Carried;
use crate::{Answers, TranscodeError};

/// The format tag of AC-3 in an AVI (`WAVE_FORMAT_DVM`).
const AC3_TAG: u16 = 0x2000;
/// How many of a track's samples are looked at to tell that its frames are all alike.
const LOOKS: usize = 64;

/// What the frames of a Dolby Digital stream have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Form {
    /// Samples a second.
    pub sample_rate: u32,
    /// Its bit rate, kbit/s.
    pub kbps: u32,
    /// Its audio coding mode (A/52 Table 5.8).
    pub acmod: u8,
    /// Whether it has an LFE channel.
    pub lfe: bool,
}

impl Ac3Form {
    /// Of the frame `frame`.
    fn of(frame: &[u8]) -> Option<Self> {
        let (sample_rate, kbps, acmod, lfe) = first_frame_format(frame)?;
        Some(Self {
            sample_rate,
            kbps,
            acmod,
            lfe,
        })
    }

    /// As a remembered fact.
    fn told(self) -> String {
        let lfe = u8::from(self.lfe);
        format!("{},{},{},{lfe}", self.sample_rate, self.kbps, self.acmod)
    }

    /// [`told`](Self::told) read back.
    fn heard(told: &str) -> Option<Self> {
        let mut parts = told.split(',');
        let form = Self {
            sample_rate: parts.next()?.parse().ok()?,
            kbps: parts.next()?.parse().ok()?,
            acmod: parts.next()?.parse().ok()?,
            lfe: parts.next()? == "1",
        };
        Some(form)
    }
}

/// The AC-3 syncframes of a stream that comes in pieces: whole ones whose check words fit.
#[derive(Debug, Default)]
struct Syncframes {
    pieces: pieces::Pieces,
}

impl Coding for Syncframes {
    type Form = Ac3Form;
    const NAME: &'static str = "Dolby Digital";

    fn take(&mut self, piece: &[u8], time: Option<i64>) -> Vec<(Option<i64>, Vec<u8>)> {
        self.pieces.take(piece, time, whole_syncframes)
    }

    fn form(frame: &[u8]) -> Option<Ac3Form> {
        Ac3Form::of(frame)
    }

    fn length(form: Ac3Form) -> FrameLength {
        FrameLength {
            samples: bd_ac3::SAMPLES,
            rate: i64::from(form.sample_rate),
        }
    }

    fn silent(frame: &[u8]) -> Option<Vec<u8>> {
        let form = Ac3Form::of(frame).filter(|form| form.sample_rate == 48_000)?;
        disccraft_ac3enc::silent_frame(form.acmod, form.lfe, form.kbps).ok()
    }

    fn opened(path: &Path, stream: usize) -> Option<Stream> {
        streams(path)?.get_mut(stream)?.take()
    }
}

/// Where the whole AC-3 syncframes in `data` are, and how much of it needs not be looked at again when more comes.
fn whole_syncframes(data: &[u8]) -> (Vec<Range<usize>>, usize) {
    let mut frames = Vec::new();
    let mut at = 0usize;
    while let Some(rest) = data.get(at..) {
        let Some(next) = rest.windows(2).position(|word| word == bd_ac3::SYNC) else {
            // (The last byte may be the first of one.)
            let behind = usize::from(rest.last() == bd_ac3::SYNC.first());
            return (frames, data.len().saturating_sub(behind));
        };
        at = at.saturating_add(next);
        match bd_ac3::starts_with(data.get(at..).unwrap_or_default()) {
            Syncframe::Whole(len) => {
                let end = at.saturating_add(len);
                frames.push(at..end);
                at = end;
            }
            Syncframe::Cut => break,
            Syncframe::None => at = at.saturating_add(1),
        }
    }
    (frames, at.min(data.len()))
}

/// The sound streams of the file at `path`, in its order: `None` for those that are not AC-3.
fn streams(path: &Path) -> Option<Vec<Option<Stream>>> {
    if crate::raw_ac3::is_raw_ac3(path) {
        let file = File::open(path).ok()?;
        let end = file.metadata().ok()?.len();
        return Some(vec![Some(Stream {
            count: usize::try_from(end.div_ceil(CHUNK as u64)).ok()?,
            times: Vec::new(),
            starts: 0,
            heard: 0,
            pieces: Pieces::Raw {
                file,
                start: 0,
                end,
                words: None,
            },
        })]);
    }
    if is_avi(path) {
        return in_avi(path, |tag| tag == AC3_TAG);
    }
    match Container::of(path)? {
        Container::Matroska => in_matroska(path, is_ac3_name),
        Container::Mp4 => in_mp4(path, |sample| first_frame_format(sample).is_some()),
        Container::Transport | Container::Program => {
            let (_, file) = crate::ts_index::open(path)?;
            // (M6.1153: that beside Dolby TrueHD is in between its units: they have no AC-3 syncframe whose check words fit.)
            let beside = beside_true_hd(path);
            let streams = crate::undecoded::in_order(path, &file).into_iter();
            let streams = streams.map(|number| {
                let stream = file.streams.get(number?)?;
                let is_ac3 = stream.codec == Codec::Ac3 || beside.contains(&stream.id);
                is_ac3.then(|| in_stream(path, &file, number?))?
            });
            Some(streams.collect())
        }
        _ => None,
    }
}

/// Whether the file at `path` starts as an AVI does.
fn is_avi(path: &Path) -> bool {
    let mut head = [0_u8; 12];
    File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head))
        .is_ok_and(|()| head.starts_with(b"RIFF") && head.ends_with(b"AVI "))
}

/// The Dolby TrueHD streams of the transport stream at `path` that Dolby Digital is beside ([`crate::true_hd_ac3`]).
fn beside_true_hd(path: &Path) -> Vec<StreamId> {
    let own = crate::undecoded::listed_sound(path).into_iter();
    let own = own.filter(|(_, sound)| matches!(sound, Carried::Ac3(_)));
    own.map(|(id, _)| id).collect()
}

/// Whether `name` is what Matroska calls AC-3.
fn is_ac3_name(name: &str) -> bool {
    name == "A_AC3" || name.starts_with("A_AC3/")
}

/// Whether the Matroska file at `path` has a track of AC-3, as its header says: the others need no look at their blocks.
fn names_ac3(path: &Path) -> Option<bool> {
    let options = OpenOptions {
        index: false,
        verify_crc: false,
        index_limit: None,
    };
    let source = ReadSeekSource::new(File::open(path).ok()?).ok()?;
    let file = matroska::open_with(source, &options).ok()?;
    let mut tracks = file.tracks.iter();
    Some(tracks.any(|track| is_ac3_name(&track.codec_id)))
}

/// What the frames of `stream` have in common; `None` when they are not all alike, as far as a look at some of them tells.
fn form_of(mut stream: Stream) -> Option<Ac3Form> {
    let first = stream.first_frame::<Syncframes>()?;
    let form = Ac3Form::of(&first)?;
    let step = stream.count.div_ceil(LOOKS).max(1);
    let (places, prefix) = match &stream.pieces {
        Pieces::Raw { .. } => return Some(form),
        Pieces::Samples { places, prefix, .. } if !stream.times.is_empty() => (places, prefix),
        // (An AVI's chunks end anywhere in a frame too.)
        Pieces::Samples { .. } | Pieces::Units { .. } => {
            // (Two after each other, as a frame may start in one and end in the next.)
            let heard = stream.heard;
            let looked = (heard..stream.count)
                .filter(|unit| unit.saturating_sub(heard).checked_rem(step) < Some(2));
            let mut frames = Syncframes::default();
            let mut alike = true;
            let look = |_: usize, bytes: &[u8]| {
                let mut found = frames.take(bytes, None).into_iter();
                alike = found.all(|(_, frame)| Ac3Form::of(&frame) == Some(form));
                Ok(alike)
            };
            stream.read(looked, look).ok()?;
            return alike.then_some(form);
        }
    };
    // (The last one may be cut short.)
    let is_odd = |(_, size): &&(u64, u32)| {
        let size = usize::try_from(*size).unwrap_or(usize::MAX);
        size.saturating_add(prefix.len()).checked_rem(first.len()) != Some(0)
    };
    if places.iter().filter(is_odd).count().saturating_mul(100) > places.len() {
        return None;
    }
    let mut alike = true;
    stream
        .read((stream.heard..stream.count).step_by(step), |_, bytes| {
            // (A damaged one says nothing.)
            alike = Ac3Form::of(bytes).is_none_or(|own| own == form);
            Ok(alike)
        })
        .ok()?;
    alike.then_some(form)
}

/// What the Dolby Digital in the sound stream `stream` (as DiscCraft numbers a file's sound streams) of the MKV, MP4 or
/// QuickTime file, of the transport or program stream, or of the AC-3 file, at `path` is, when its frames can be taken out
/// ([`write_ac3`]): all of one form.
/// `None` for other sound. The answer is remembered.
#[must_use]
pub fn ac3_sound(path: &Path, stream: usize) -> Option<Ac3Form> {
    static KNOWN: Answers<(), Vec<Option<Ac3Form>>> = Answers::new();
    let look = || {
        if !crate::raw_ac3::is_raw_ac3(path) && !is_avi(path) {
            match Container::of(path)? {
                Container::Matroska if names_ac3(path)? => {}
                Container::Mp4 | Container::Transport | Container::Program => {}
                _ => return Some(Vec::new()),
            }
        }
        // ("ac3 inside" was told before M6.1153, without the one beside Dolby TrueHD.)
        let fact = match beside_true_hd(path).is_empty() {
            true => "ac3 inside",
            false => "ac3 inside 2",
        };
        if let Some(told) = crate::media_cache::fact(fact, path) {
            return Some(told.split('|').map(Ac3Form::heard).collect());
        }
        let found: Vec<_> = streams(path)?
            .into_iter()
            .map(|stream| form_of(stream?))
            .collect();
        // (The streams must be the ones the media reader lists, one for one.)
        let found = match found.len() == crate::audio_stream_count(path) {
            true => found,
            false => Vec::new(),
        };
        let told = found
            .iter()
            .map(|form| form.map(Ac3Form::told).unwrap_or_default());
        let told: Vec<String> = told.collect();
        crate::media_cache::remember(fact, path, &told.join("|"));
        Some(found)
    };
    let streams = KNOWN.of(path, (), look)?;
    streams.get(stream).copied().flatten()
}

/// Writes the parts `clips` (in the order they go) of Dolby Digital sound into the file `out`, as frames one after another
/// with no gap: silent frames where there is no sound, and a frame left out where the one before it still plays, so that
/// each is heard within half a frame (16 ms) of its time, and the first ones exactly at it. The answer is how long after 0
/// the first frame starts (90 kHz; less than a frame).
///
/// # Errors
///
/// [`TranscodeError::Unsupported`] when a part is no such sound or they are of more than one form,
/// [`TranscodeError::Decode`] when one changes its form on the way; another when a file cannot be read or written.
pub fn write_ac3(clips: &[SoundClip<'_>], out: &Path) -> Result<i64, TranscodeError> {
    let refuse = |path: &Path, message: &str| {
        TranscodeError::Unsupported(format!("{}: {message}", path.display()))
    };
    let mut form = None;
    for clip in clips {
        let own = ac3_sound(clip.path, clip.stream).ok_or_else(|| {
            refuse(
                clip.path,
                "it has no Dolby Digital sound that can be taken out",
            )
        })?;
        if *form.get_or_insert(own) != own {
            let message = "its Dolby Digital has another form than the one before it";
            return Err(refuse(clip.path, message));
        }
    }
    let form = form.ok_or_else(|| refuse(out, "no Dolby Digital sound to write"))?;
    write::<Syncframes>(clips, form, out)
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

    /// The 90 kHz clock's ticks in a second, and in a frame of 48 kHz.
    const SECOND: i64 = 90_000;
    const FRAME: i64 = 2_880;

    /// Runs ffmpeg in `dir`.
    fn ffmpeg(dir: &TempDir, args: &str) {
        let tool = disccraft_test_support::ffmpeg().unwrap();
        let done = Command::new(tool)
            .args(["-v", "error", "-nostdin", "-y"])
            .args(args.split(' '))
            .current_dir(dir.join("."))
            .status()
            .unwrap();
        assert!(done.success(), "{args}");
    }

    /// Four seconds of noise as an AC-3 file (`s.ac3`; no two frames are alike) and of a video (`v.mkv`); the frames.
    fn material(name: &str) -> Option<(TempDir, Vec<Vec<u8>>)> {
        if disccraft_test_support::ffmpeg().is_none() {
            eprintln!("skipped: no ffmpeg");
            return None;
        }
        let dir = TempDir::new(name).unwrap();
        ffmpeg(
            &dir,
            "-f lavfi -i anoisesrc=r=48000:d=4:a=0.3:seed=5 -ac 6 -c:a ac3 -b:a 384k s.ac3",
        );
        ffmpeg(
            &dir,
            "-f lavfi -i testsrc2=s=320x240:r=25:d=4 -c:v mpeg2video -g 12 v.mkv",
        );
        let frames = frames(&fs::read(dir.join("s.ac3")).unwrap());
        assert_eq!(frames.len(), 125);
        Some((dir, frames))
    }

    /// The frames of `stream`, which is nothing but them.
    fn frames(stream: &[u8]) -> Vec<Vec<u8>> {
        let (places, used) = whole_syncframes(stream);
        assert_eq!(used, stream.len());
        assert_eq!(
            places.iter().map(ExactSizeIterator::len).sum::<usize>(),
            used
        );
        places.into_iter().map(|at| stream[at].to_vec()).collect()
    }

    /// The whole of stream 0 of the file at `path`.
    fn whole(path: &Path) -> SoundClip<'_> {
        SoundClip {
            path,
            stream: 0,
            at: 0,
            from: 0,
            to: None,
            moved: None,
        }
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
        let out = dir.join("out.ac3");
        let delay = write_ac3(clips, &out).unwrap();
        assert!((0..FRAME).contains(&delay), "{name}: {delay}");
        let written = frames(&fs::read(&out).unwrap());
        for (number, frame) in (0..).zip(&written) {
            let time = delay + number * FRAME;
            // What should be heard where this frame starts (or in its middle, at the start of a part).
            let middle = || Some(heard(time + FRAME / 2)? - FRAME / 2);
            let found = (0..).zip(sound).find(|(_, own)| *own == frame);
            let is_expected = match found {
                Some((own, _)) => heard(time)
                    .or_else(middle)
                    .is_some_and(|at: i64| (at - own * FRAME).abs() <= FRAME / 2 + 90),
                None => {
                    let silent = Syncframes::silent(&sound[0]).unwrap();
                    *frame == silent && heard(time + FRAME / 2 - 1).is_none()
                }
            };
            let found = found.map(|(own, _)| own);
            let expected = heard(time).map(|at| at / FRAME);
            assert!(
                is_expected,
                "{name}: frame {number} at {time} is {found:?}, expected {expected:?}"
            );
        }
        (delay, written.len())
    }

    /// The AVI `avi` with its sound in chunks of 1,000 bytes, which is not a frame's length, and without its index.
    fn with_short_chunks(avi: &[u8]) -> Vec<u8> {
        let movie = avi.windows(4).position(|code| code == b"movi").unwrap() + 4;
        let size = |at: usize| le32(&avi[at..at + 4]);
        let end = movie + size(movie - 8) - 4;
        let chunk = |code: &[u8], body: &[u8]| {
            let length = u32::try_from(body.len()).unwrap().to_le_bytes();
            let odd = vec![0; body.len() % 2];
            [code, &length, body, &odd].concat()
        };
        let (mut pictures, mut sound) = (Vec::new(), Vec::new());
        let mut at = movie;
        while at + 8 <= end {
            let body = &avi[at + 8..at + 8 + size(at + 4)];
            match &avi[at..at + 4] {
                b"01wb" => sound.extend_from_slice(body),
                b"00dc" => pictures.push(chunk(b"00dc", body)),
                _ => {}
            }
            at += 8 + body.len() + body.len() % 2;
        }
        let sound = sound.chunks(1_000).map(|body| chunk(b"01wb", body));
        let body = [pictures.concat(), sound.collect::<Vec<_>>().concat()].concat();
        let header = &avi[12..movie - 12];
        let list = chunk(b"LIST", &[b"movi", &*body].concat());
        chunk(b"RIFF", &[b"AVI ", header, &list].concat())
    }

    fn le32(bytes: &[u8]) -> usize {
        usize::try_from(u32::from_le_bytes(*bytes.first_chunk().unwrap())).unwrap()
    }

    /// M6.1107: the Dolby Digital of an MKV, an MP4 and a QuickTime file, (M6.1110) of a transport and a program stream, and
    /// (M6.1153) of an AVI, comes out as the frames that went in, each when it is heard: whole, a part of it put somewhere
    /// else, and parts joined, also with an AC-3 file.
    #[test]
    fn frames_come_out_of_every_container() {
        let Some((dir, sound)) = material("ac3-containers") else {
            return;
        };
        for name in [
            "a.mkv", "a.mp4", "a.mov", "a.ts", "a.m2ts", "a.vob", "a.avi", "cut.avi",
        ] {
            let path = dir.join(name);
            if name == "cut.avi" {
                let whole = fs::read(dir.join("a.avi")).unwrap();
                fs::write(&path, with_short_chunks(&whole)).unwrap();
            } else {
                ffmpeg(&dir, &format!("-i v.mkv -i s.ac3 -c copy {name}"));
            }
            let form = Ac3Form {
                sample_rate: 48_000,
                kbps: 384,
                acmod: 7,
                lfe: true,
            };
            assert_eq!(ac3_sound(&path, 0), Some(form), "{name}");
            assert_eq!(ac3_sound(&path, 1), None, "{name}");

            let whole = whole(&path);
            let (delay, count) = checked(&dir, name, &[whole], &sound, Some);
            assert_eq!((delay, count), (0, sound.len()), "{name}");
            // From second 1 to 2.5, half a second in: 16 silent frames, then 47 of its own.
            let part = SoundClip {
                at: SECOND / 2,
                from: SECOND,
                to: Some(SECOND * 5 / 2),
                ..whole
            };
            let own = |time: i64| (time >= SECOND / 2).then_some(time + SECOND / 2);
            let (_, count) = checked(&dir, name, &[part], &sound, own);
            assert!((61..=63).contains(&count), "{name}: {count}");
            // A part of it, and after a silence one of the AC-3 file.
            let file = dir.join("s.ac3");
            let second = SoundClip {
                path: &file,
                at: SECOND * 2,
                from: SECOND * 3,
                ..whole
            };
            let first = SoundClip {
                to: Some(SECOND),
                ..whole
            };
            let own = |time: i64| match time {
                time if time < SECOND => Some(time),
                time if time >= SECOND * 2 => Some(time + SECOND),
                _ => None,
            };
            let (_, count) = checked(&dir, name, &[first, second], &sound, own);
            assert!((93..=95).contains(&count), "{name}: {count}");
        }
    }

    /// M6.1107: sound that starts after the picture keeps its place, and sound that starts before it is heard from its
    /// start, as decoded sound is.
    #[test]
    fn frames_keep_step_with_the_picture() {
        let Some((dir, sound)) = material("ac3-step") else {
            return;
        };
        for name in ["a.mkv", "a.mp4", "a.mov", "a.ts", "a.vob"] {
            for (late, early) in [("0.35", "0"), ("0", "0.4")] {
                ffmpeg(
                    &dir,
                    &format!(
                        "-itsoffset {early} -i v.mkv -itsoffset {late} -i s.ac3 -map 0:v -map 1:a -c copy {name}"
                    ),
                );
                let path = dir.join(name);
                // (A stream's times count from its first picture.)
                let is_stream = matches!(name, "a.ts" | "a.vob");
                let shift = match early {
                    "0" => -31_500,
                    _ if is_stream => 36_000,
                    _ => 0,
                };
                let own = |time: i64| Some(time + shift).filter(|at| *at >= 0);
                let (_, count) = checked(&dir, name, &[whole(&path)], &sound, own);
                let expected = sound.len() as i64 - shift / FRAME;
                let off = count as i64 - expected;
                assert!(off.abs() <= 1, "{name} {late}: {count}");
            }
        }
    }

    /// M6.1119: an encoder starts with a little silence that the decoder needs first, and its file says so (the CodecDelay of
    /// an MKV, the edit list of an MP4): the frames start 256 samples before the picture. The first one to start beside it is
    /// heard exactly on time. (An MKV's came that much later, all along.)
    #[test]
    fn what_the_decoder_needs_first_is_before_the_picture() {
        let Some((dir, _)) = material("ac3-first") else {
            return;
        };
        for name in ["a.mkv", "a.mp4", "a.mov", "a.ts"] {
            ffmpeg(
                &dir,
                &format!(
                    "-i v.mkv -f lavfi -i anoisesrc=r=48000:d=4:a=0.3:seed=9 -c:v copy -c:a ac3 -ac 6 -b:a 384k {name}"
                ),
            );
            ffmpeg(&dir, &format!("-i {name} -vn -c copy own.ac3"));
            let sound = frames(&fs::read(dir.join("own.ac3")).unwrap());
            let path = dir.join(name);
            let first = 480;
            let late = |time: i64| Some(time + first);
            let found = checked(&dir, name, &[whole(&path)], &sound, late);
            assert_eq!(found, (FRAME - first, sound.len() - 1), "{name}");
        }
    }

    /// M6.1119: the sound of clips that follow each other is near its time in all of them, not exactly in the first and up to
    /// half a frame off in the others.
    #[test]
    fn clips_share_what_they_are_off() {
        let Some((dir, sound)) = material("ac3-share") else {
            return;
        };
        ffmpeg(&dir, "-i v.mkv -i s.ac3 -c copy a.mkv");
        let path = dir.join("a.mkv");
        let first = SoundClip {
            at: FRAME / 2,
            to: Some(SECOND),
            ..whole(&path)
        };
        for (apart, share) in [(0, 0), (600, 300), (-900, -450), (1_200, 600)] {
            let second = SoundClip {
                at: FRAME / 2 + FRAME * 40 + apart,
                to: Some(FRAME * 32),
                ..whole(&path)
            };
            let first = SoundClip {
                to: Some(FRAME * 32),
                ..first
            };
            let delay = write_ac3(&[first, second], &dir.join("out.ac3")).unwrap();
            assert!((delay - FRAME / 2 - share).abs() <= 1, "{apart}: {delay}");
            let written = frames(&fs::read(dir.join("out.ac3")).unwrap());
            let places: Vec<usize> = (0..written.len())
                .filter(|place| written[*place] == sound[0])
                .collect();
            assert_eq!(places, [0, 40], "{apart}");
        }
        // Nothing starts before the title does.
        let first = SoundClip { at: 0, ..first };
        let second = SoundClip {
            at: FRAME * 40 - 600,
            ..first
        };
        let delay = write_ac3(&[first, second], &dir.join("out.ac3")).unwrap();
        assert_eq!(delay, 0);
    }

    /// M6.1107: only Dolby Digital that is of one form all along is taken out: not Dolby Digital Plus, and not sound whose
    /// channels or bit rate change on the way.
    #[test]
    fn other_sound_is_left_to_the_decoder() {
        let Some((dir, sound)) = material("ac3-others") else {
            return;
        };
        ffmpeg(
            &dir,
            "-i v.mkv -i s.ac3 -map 0:v -map 1:a -map 1:a -c:v copy -c:a:0 eac3 -c:a:1 copy two.mkv",
        );
        assert_eq!(ac3_sound(&dir.join("two.mkv"), 0), None);
        assert!(ac3_sound(&dir.join("two.mkv"), 1).is_some());
        // Half of it stereo at the same rate, and half of it at another rate.
        for (name, coding) in [("stereo", "-ac 2 -b:a 384k"), ("slower", "-ac 6 -b:a 320k")] {
            ffmpeg(&dir, &format!("-i s.ac3 -c:a ac3 {coding} other.ac3"));
            let other = fs::read(dir.join("other.ac3")).unwrap();
            let mixed = [sound[..60].concat(), other].concat();
            fs::write(dir.join("mixed.ac3"), mixed).unwrap();
            let film = format!("{name}.mkv");
            ffmpeg(&dir, &format!("-i v.mkv -i mixed.ac3 -c copy {film}"));
            assert_eq!(ac3_sound(&dir.join(&film), 0), None, "{name}");
            // One whose change a look at a part of it does not find is refused when it is written.
            let error = write::<Syncframes>(
                &[whole(&dir.join(&film))],
                Ac3Form::of(&sound[0]).unwrap(),
                &dir.join("out.ac3"),
            );
            assert!(matches!(error, Err(TranscodeError::Decode(_))), "{name}");
        }
    }

    /// M6.1110: of a transport or a program stream, each Dolby Digital sound is the one that the media reader counts so: behind
    /// MPEG audio, beside DTS (which it does not list then), and not one that changes on the way.
    #[test]
    fn each_sound_of_a_stream_is_its_own() {
        let Some((dir, sound)) = material("ac3-languages") else {
            return;
        };
        ffmpeg(&dir, "-i s.ac3 -c:a ac3 -ac 2 -b:a 192k t.ac3");
        let second = frames(&fs::read(dir.join("t.ac3")).unwrap());
        let mixed = [sound[..60].concat(), second[60..].concat()].concat();
        fs::write(dir.join("mixed.ac3"), mixed).unwrap();
        for (name, first, kinds) in [
            ("a.ts", "mp2", [None, Some(384), Some(192), None]),
            ("b.ts", "dca", [Some(384), Some(192), None, None]),
            ("a.vob", "mp2", [None, Some(384), Some(192), None]),
            ("b.vob", "dca", [Some(384), Some(192), None, None]),
        ] {
            ffmpeg(
                &dir,
                &format!(
                    "-i v.mkv -i s.ac3 -i t.ac3 -i mixed.ac3 -map 0 -map 1 -map 1 -map 2 -map 3 -c copy \
                     -c:a:0 {first} -ac:a:0 2 -strict -2 {name}"
                ),
            );
            let path = dir.join(name);
            let found = [0, 1, 2, 3].map(|stream| ac3_sound(&path, stream).map(|form| form.kbps));
            assert_eq!(found, kinds, "{name}");
            for (kbps, frames) in [(384, &sound), (192, &second)] {
                let stream = kinds.iter().position(|kind| *kind == Some(kbps)).unwrap();
                let part = SoundClip {
                    stream,
                    from: SECOND,
                    to: Some(SECOND * 2),
                    ..whole(&path)
                };
                let own = |time: i64| (time < SECOND).then_some(time + SECOND);
                let (_, count) = checked(&dir, name, &[part], frames, own);
                assert!((30..=32).contains(&count), "{name}, {kbps}: {count}");
            }
        }
    }

    /// The frames of a stream are found however it is cut into pieces, without the damaged ones.
    #[test]
    fn frames_are_found_in_pieces() {
        let one = disccraft_ac3enc::silent_frame(2, false, 192).unwrap();
        let mut damaged = one.clone();
        damaged[100] ^= 0x10;
        let stream = [&[1, 2, 3, 0x0B][..], &one, &damaged, &one, &one, &[0x0B]].concat();
        for size in [1, 5, 767, 768, 769, 5_000] {
            let mut found = Syncframes::default();
            let mut times = Vec::new();
            for (number, piece) in (0..).zip(stream.chunks(size)) {
                for (time, frame) in found.take(piece, Some(number)) {
                    assert_eq!(frame, one, "{size}");
                    times.push(time);
                }
            }
            assert_eq!(times.len(), 3, "{size}");
            let first = i64::try_from(4 / size).unwrap();
            assert_eq!(times[0], Some(first), "{size}");
        }
    }

    /// What is remembered of a sound is read back, and nonsense is nothing.
    #[test]
    fn a_sound_is_remembered() {
        let form = Ac3Form {
            sample_rate: 48_000,
            kbps: 640,
            acmod: 7,
            lfe: true,
        };
        assert_eq!(Ac3Form::heard(&form.told()), Some(form));
        for told in ["", "48000", "48000,640,300,1", "a,b,c,d"] {
            assert_eq!(Ac3Form::heard(told), None, "{told}");
        }
    }
}
