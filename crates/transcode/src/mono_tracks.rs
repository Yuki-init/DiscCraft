//! M6.1075, M6.1108: the mono tracks of a QuickTime file that are one sound together. Cameras and editing programs often write
//! each channel of their sound as a track of its own. Each was a sound of its own, so that a disc's audio track had one
//! side only. The first of them is read as all of them; the others stay what they were, so that the streams of projects made
//! before keep their numbers, and new timelines pass over them.
//!
//! Which belong together the file may say ([`crate::mov_channels`]): tracks one after another, each for another speaker, the
//! front left and right among them, are one sound (stereo, or 5.1 of six tracks), in any order and however they are coded.
//!
//! The others go two by two: the first is the left one of a stereo pair, the second the right one, and so on (as the first
//! pair of an MXF file is). Only plain samples count there, and only where all of the file's sound is mono tracks of them:
//! programs that record several sources into one file compress them.
//!
//! Tracks that belong together are alike in their rate, length, start and language.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use craft_audio::Speaker;
use craft_media::ReadSeekSource;
use craft_media::isobmff::{self, CodecConfig, Track, TrackKind};
use filmcraft_frame::{AudioBuffer, VideoFrame};
use filmcraft_media::{FrameRequest, MediaError, MediaInfo, MediaSource};

use crate::dts::Container;
use crate::file_start::{mp4_ns, track_start};
use crate::mov_channels::{self, LEFT, RIGHT, TOTAL_LEFT, TOTAL_RIGHT};
use crate::speakers::Speakers;

/// How far apart (nanoseconds) two tracks of one sound may end: a tenth of a second.
const APART: u64 = 100_000_000;

/// Mono tracks that are one sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    /// The sound stream of each of its channels, and the speaker that one is for. The channels go in WAV's order.
    channels: Vec<(usize, Speaker)>,
}

impl Group {
    /// Two tracks as the left and the right side.
    fn pair(left: usize, right: usize) -> Self {
        Self {
            channels: vec![(left, Speaker::FrontLeft), (right, Speaker::FrontRight)],
        }
    }

    /// Its sound streams, in the order of its channels.
    fn streams(&self) -> impl Iterator<Item = usize> {
        self.channels.iter().map(|(stream, _)| *stream)
    }

    /// The stream it is heard as.
    fn first(&self) -> Option<usize> {
        self.streams().min()
    }

    /// The speakers of its channels.
    pub(crate) fn speakers(&self) -> Speakers {
        let speakers = self.channels.iter();
        speakers.map(|(_, speaker)| Some(*speaker)).collect()
    }

    /// As a remembered fact.
    fn told(&self) -> String {
        let channels = self.channels.iter();
        let channels: Vec<String> = channels
            .map(|(stream, speaker)| format!("{stream}:{}", speaker.mask_bit()))
            .collect();
        channels.join(",")
    }

    /// [`told`](Self::told) read back.
    fn heard(told: &str) -> Option<Self> {
        let channel = |told: &str| {
            let (stream, bit) = told.split_once(':')?;
            let bit: u32 = bit.parse().ok()?;
            let mut speakers = Speaker::ALL.iter().copied();
            let speaker = speakers.find(|speaker| speaker.mask_bit() == bit)?;
            Some((stream.parse().ok()?, speaker))
        };
        let channels = told.split(',').map(channel).collect::<Option<Vec<_>>>()?;
        Some(Self { channels })
    }
}

/// What is known of a file's mono tracks.
#[derive(Debug, Default, PartialEq, Eq)]
struct Known {
    groups: Vec<Group>,
    /// Whether they are others than before the file was asked which speaker each is for (M6.1108).
    by_name: bool,
}

/// What belongs together in the file at `path`. The answer is remembered.
fn known(path: &Path) -> Known {
    const FACT: &str = "mono tracks";
    if Container::of(path) != Some(Container::Mp4) {
        return Known::default();
    }
    if let Some(told) = crate::media_cache::fact(FACT, path) {
        let (by_name, groups) = told.split_once('|').unwrap_or_default();
        return Known {
            groups: groups.split(';').filter_map(Group::heard).collect(),
            by_name: by_name == "1",
        };
    }
    let Some(found) = look(path) else {
        return Known::default();
    };
    let told: Vec<String> = found.groups.iter().map(Group::told).collect();
    let told = format!("{}|{}", u8::from(found.by_name), told.join(";"));
    crate::media_cache::remember(FACT, path, &told);
    found
}

/// The mono tracks that are heard as the sound stream `stream` of the file at `path`, when those are several.
pub(crate) fn heard_as(path: &Path, stream: usize) -> Option<Group> {
    let mut groups = known(path).groups.into_iter();
    groups.find(|group| group.first() == Some(stream))
}

/// Whether the sound stream `stream` of the file at `path` is one of several mono tracks that are one sound, and not the first:
/// that one has its sound too.
#[must_use]
pub fn is_heard_with_another(path: &Path, stream: usize) -> bool {
    let groups = known(path).groups;
    let mut own = groups.iter().filter(|group| group.first() != Some(stream));
    own.any(|group| group.streams().any(|one| one == stream))
}

/// Whether the file at `path` has such tracks: of the sound that was made of it before M6.1075, all but one was missing.
#[must_use]
pub fn has_mono_groups(path: &Path) -> bool {
    !known(path).groups.is_empty()
}

/// Whether it has them by the speakers it names, where they went two by two, or not at all, before M6.1108.
#[must_use]
pub fn has_named_mono_groups(path: &Path) -> bool {
    let known = known(path);
    known.by_name && !known.groups.is_empty()
}

/// [`known`], from the file. `None` when it cannot be read.
fn look(path: &Path) -> Option<Known> {
    let source = ReadSeekSource::new(File::open(path).ok()?).ok()?;
    let file = isobmff::open(&source).ok()?;
    if !file.is_quicktime {
        return Some(Known::default());
    }
    let sounds = file.tracks.iter();
    let sounds = sounds.filter(|track| track.kind == TrackKind::Audio);
    let sounds: Vec<&Track> = sounds.collect();
    if sounds.len() < 2 {
        return Some(Known::default());
    }
    let labels = mov_channels::labels(path);
    let label = |track: &&Track| {
        let mut entries = track.entries.iter();
        let is_mono = entries.all(|entry| channels(entry) == Some(1));
        let &[label] = labels.get(&track.id).filter(|_| is_mono)?.as_slice() else {
            return None;
        };
        Some(label)
    };
    let named: Vec<Option<u32>> = sounds.iter().map(label).collect();
    let mut groups = named_groups(&sounds, &named);
    let is_free: Vec<bool> = (0..sounds.len())
        .map(|stream| {
            !groups
                .iter()
                .any(|group| group.streams().any(|one| one == stream))
        })
        .collect();
    let mut by_name = false;
    if sounds.iter().all(is_mono_samples) {
        groups.extend(pairs(&sounds, &is_free, &named));
        groups.sort_by_key(Group::first);
        let free = vec![true; sounds.len()];
        by_name = groups != pairs(&sounds, &free, &vec![None; sounds.len()]);
    } else {
        by_name |= !groups.is_empty();
    }
    Some(Known { groups, by_name })
}

/// The channels of the sound that `entry` describes.
fn channels(entry: &isobmff::SampleEntry) -> Option<u32> {
    match &entry.codec {
        CodecConfig::Pcm(pcm) => Some(pcm.channels),
        _ => Some(entry.audio.as_ref()?.channels),
    }
}

/// Whether `track` is one channel of plain samples.
fn is_mono_samples(track: &&Track) -> bool {
    let mut entries = track.entries.iter();
    let is_one = |entry: &isobmff::SampleEntry| match &entry.codec {
        CodecConfig::Pcm(pcm) => pcm.channels == 1,
        _ => false,
    };
    !track.entries.is_empty() && entries.all(is_one)
}

/// The tracks of `sounds` that belong together by the speakers `named` for them: alike ones one after another, no speaker
/// twice, the front left and right among them.
fn named_groups(sounds: &[&Track], named: &[Option<u32>]) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut run: Vec<(usize, &Track, u32)> = Vec::new();
    let is_mix = |label: u32| matches!(label, TOTAL_LEFT | TOTAL_RIGHT);
    for (stream, (track, label)) in sounds.iter().zip(named).enumerate() {
        let fits = |label: u32| {
            run.last().is_none_or(|(_, before, other)| {
                is_mix(*other) == is_mix(label) && are_alike(before, track)
            }) && run.iter().all(|(.., own)| *own != label)
        };
        if !label.is_some_and(fits) {
            groups.extend(group_of(&run));
            run.clear();
        }
        if let Some(label) = label {
            run.push((stream, track, *label));
        }
    }
    groups.extend(group_of(&run));
    groups
}

/// The tracks `run` as one sound, when their speakers say that they are.
fn group_of(run: &[(usize, &Track, u32)]) -> Option<Group> {
    let labels: Vec<u32> = run.iter().map(|(.., label)| *label).collect();
    match run {
        [(left, _, TOTAL_LEFT), (right, _, TOTAL_RIGHT)]
        | [(right, _, TOTAL_RIGHT), (left, _, TOTAL_LEFT)] => Some(Group::pair(*left, *right)),
        _ => {
            let speakers = mov_channels::speakers(&labels)?;
            let channels = run.iter().zip(speakers);
            let mut channels: Vec<(usize, Speaker)> = channels
                .map(|((stream, ..), speaker)| Some((*stream, speaker?)))
                .collect::<Option<_>>()?;
            channels.sort_by_key(|(_, speaker)| speaker.mask_bit());
            Some(Group { channels })
        }
    }
}

/// The tracks of `sounds` that `is_free` leaves, two by two, where the two are alike and not `named` for speakers that are no
/// pair.
fn pairs(sounds: &[&Track], is_free: &[bool], named: &[Option<u32>]) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut at = 0usize;
    while let (Some(left), Some(right)) = (sounds.get(at), sounds.get(at.saturating_add(1))) {
        let next = at.saturating_add(1);
        let is_free = |stream: usize| is_free.get(stream) == Some(&true);
        if !is_free(at) {
            at = next;
            continue;
        }
        let label = |stream: usize| named.get(stream).copied().flatten();
        let is_pair = match (label(at), label(next)) {
            (Some(left), Some(right)) => is_left_and_right(left, right),
            _ => true,
        };
        if is_free(next) && is_pair && are_alike(left, right) {
            groups.push(Group::pair(at, next));
        }
        at = next.saturating_add(1);
    }
    groups
}

/// Whether `left` and `right` are labels of the two sides of something.
fn is_left_and_right(left: u32, right: u32) -> bool {
    matches!(
        (left, right),
        (LEFT, RIGHT) | (TOTAL_LEFT, TOTAL_RIGHT) | (5, 6) | (7, 8) | (10, 11) | (33, 34)
    )
}

/// The rate of a track, when it starts, and how long it is (nanoseconds).
fn about(track: &Track) -> Option<(u32, i64, u64)> {
    let rate = track.entries.first()?.audio.as_ref()?.sample_rate;
    let start = mp4_ns(track_start(track)?, track.timescale)?;
    let length = mp4_ns(i64::try_from(track.duration).ok()?, track.timescale)?;
    Some((rate.round() as u32, start, u64::try_from(length).ok()?))
}

/// Whether two tracks are parts of one sound, by what the file says.
fn are_alike(one: &Track, other: &Track) -> bool {
    let (Some((rate, start, length)), Some(second)) = (about(one), about(other)) else {
        return false;
    };
    rate == second.0
        && start.abs_diff(second.1) < APART / 10
        && length.abs_diff(second.2) < APART
        && one.language == other.language
}

/// `media`, the file at `path` as the media reader reads it, with the first of the mono tracks that are one sound as all of
/// them; `media` itself when there are none.
pub(crate) fn joined(path: &Path, media: Arc<dyn MediaSource>) -> Arc<dyn MediaSource> {
    let mut info = media.info().clone();
    let streams = &mut info.audio_streams;
    if streams.len() < 2 || streams.iter().all(|stream| stream.channels != 1) {
        return media;
    }
    let mut groups = known(path).groups;
    let is_mono = |stream: usize| streams.get(stream).is_some_and(|one| one.channels == 1);
    groups.retain(|group| group.streams().all(is_mono));
    if groups.is_empty() {
        return media;
    }
    for group in &groups {
        if let Some(stream) = group.first().and_then(|first| streams.get_mut(first)) {
            stream.channels = u32::try_from(group.channels.len()).unwrap_or(1);
        }
    }
    Arc::new(Joined {
        media,
        info,
        groups,
    })
}

/// A media source with several mono streams read as one.
struct Joined {
    media: Arc<dyn MediaSource>,
    info: MediaInfo,
    groups: Vec<Group>,
}

impl MediaSource for Joined {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn video_frame(&self, request: FrameRequest) -> Result<Arc<VideoFrame>, MediaError> {
        self.media.video_frame(request)
    }

    fn video_frame_unturned(
        &self,
        request: FrameRequest,
    ) -> Result<(Arc<VideoFrame>, u8), MediaError> {
        self.media.video_frame_unturned(request)
    }

    fn audio(
        &self,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        self.audio_stream(0, start, frames, sample_rate)
    }

    fn audio_stream(
        &self,
        stream: usize,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        let one = |stream: usize| self.media.audio_stream(stream, start, frames, sample_rate);
        let mut sound = one(stream)?;
        let mut groups = self.groups.iter();
        let Some(group) = groups.find(|group| group.first() == Some(stream)) else {
            return Ok(sound);
        };
        let own = std::mem::take(&mut sound.channels).into_iter().next();
        for member in group.streams() {
            let channel = match member == stream {
                true => own.clone(),
                false => one(member)?.channels.into_iter().next(),
            };
            let mut samples = channel.unwrap_or_default();
            samples.resize(frames, 0.0);
            sound.channels.push(samples);
        }
        Ok(sound)
    }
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
    use crate::source::Source;
    use disccraft_test_support::TempDir;
    use std::process::Command;

    /// Writes `name` with a picture and these sounds (each the frequency of a tone, or several for its channels) coded as
    /// `coding` says. `false` without ffmpeg.
    fn made(dir: &TempDir, name: &str, sounds: &[&[u32]], coding: &[&str]) -> bool {
        let sounds: Vec<(&[u32], &str)> = sounds.iter().map(|tones| (*tones, "")).collect();
        made_for(dir, name, &sounds, coding)
    }

    /// [`made`] of sounds each with the name of its speakers (`""`: not said).
    fn made_for(dir: &TempDir, name: &str, sounds: &[(&[u32], &str)], coding: &[&str]) -> bool {
        let Some(ffmpeg) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return false;
        };
        let mut made = Command::new(ffmpeg);
        let _ = made
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=s=320x240:r=25:d=2");
        for (sound, speakers) in sounds {
            let tones: Vec<String> = sound
                .iter()
                .map(|frequency| format!("0.4*sin(2*PI*{frequency}*t)"))
                .collect();
            let mut tones = format!("aevalsrc='{}':s=48000:d=2", tones.join("|"));
            if !speakers.is_empty() {
                tones.push_str(&format!(":c={speakers}"));
            }
            let _ = made.args(["-f", "lavfi", "-i", &tones]);
        }
        for number in 0..=sounds.len() {
            let _ = made.args(["-map", &number.to_string()]);
        }
        let _ = made.args(["-c:v", "mpeg4", "-c:a", "pcm_s16le"]);
        let status = made.args(coding).arg(dir.join(name)).status().unwrap();
        assert!(status.success(), "{name}");
        true
    }

    /// The frequency heard in each channel of the sound stream `stream` of `path`, by how often it crosses zero in a second.
    fn heard(path: &Path, stream: usize) -> Vec<usize> {
        let source = Source::open(path).unwrap();
        let sound = source
            .media()
            .audio_stream(stream, 24_000, 48_000, 48_000)
            .unwrap();
        let crossings = |samples: &Vec<f32>| {
            let pairs = samples.windows(2);
            let up = pairs.filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
            (up + 5) / 10 * 10
        };
        sound.channels.iter().map(crossings).collect()
    }

    /// The sound streams of `path` that are heard as several.
    fn firsts(path: &Path) -> Vec<usize> {
        let groups = known(path).groups;
        groups.iter().filter_map(Group::first).collect()
    }

    /// M6.1075: two mono tracks of samples in a MOV are the two sides of one sound: the first one is heard as both, the
    /// second one as before. Of four, the third and the fourth as well; of three, the third alone stays.
    #[test]
    fn mono_tracks_of_a_mov_are_heard_in_pairs() {
        let dir = TempDir::new("mono-pairs").unwrap();
        let four: [&[u32]; 4] = [&[300], &[500], &[700], &[900]];
        if !made(&dir, "four.mov", &four, &[]) {
            return;
        }
        let path = dir.join("four.mov");
        assert_eq!(firsts(&path), [0, 2]);
        assert_eq!(crate::audio_stream_count(&path), 4);
        assert_eq!(heard(&path, 0), [300, 500]);
        assert_eq!(heard(&path, 1), [500]);
        assert_eq!(heard(&path, 2), [700, 900]);
        assert_eq!(heard(&path, 3), [900]);
        assert_eq!(crate::converted_channels(&path, 0), 2);
        let others: Vec<bool> = (0..4).map(|n| is_heard_with_another(&path, n)).collect();
        assert_eq!(others, [false, true, false, true]);
        assert!(has_mono_groups(&path) && !has_named_mono_groups(&path));

        assert!(made(&dir, "three.mov", &four[..3], &[]));
        let path = dir.join("three.mov");
        assert_eq!(firsts(&path), [0]);
        assert_eq!(heard(&path, 0), [300, 500]);
        assert_eq!(heard(&path, 2), [700]);
    }

    /// M6.1075: sounds that do not belong together stay apart: in other languages, at another rate, compressed, of which one
    /// is stereo already, and one alone.
    #[test]
    fn other_tracks_stay_apart() {
        let dir = TempDir::new("mono-apart").unwrap();
        let two: [&[u32]; 2] = [&[300], &[500]];
        let languages = "-metadata:s:a:0 language=eng -metadata:s:a:1 language=jpn";
        let languages: Vec<&str> = languages.split(' ').collect();
        if !made(&dir, "languages.mov", &two, &languages) {
            return;
        }
        assert!(made(&dir, "rates.mov", &two, &["-ar:a:1", "44100"]));
        assert!(made(&dir, "aac.mov", &two, &["-c:a", "aac"]));
        assert!(made(&dir, "stereo.mov", &[&[300, 400], &[500]], &[]));
        assert!(made(&dir, "one.mov", &two[..1], &[]));
        for name in [
            "languages.mov",
            "rates.mov",
            "aac.mov",
            "stereo.mov",
            "one.mov",
        ] {
            let path = dir.join(name);
            assert!(firsts(&path).is_empty(), "{name}");
            let last = crate::audio_stream_count(&path) - 1;
            let expected = if last == 0 { 300 } else { 500 };
            assert_eq!(heard(&path, last), [expected], "{name}");
        }
    }

    /// M6.1108: mono tracks that the file names speakers for are one sound, in the order a film's are and in WAV's, coded in
    /// 16 and in 24 bits; a stereo mix behind them is another. Six that say nothing stay three pairs.
    #[test]
    fn mono_tracks_for_six_speakers_are_one_sound() {
        let dir = TempDir::new("mono-speakers").unwrap();
        let tones: [[u32; 1]; 8] = [[300], [400], [500], [600], [700], [800], [900], [1000]];
        let named = |names: &str| -> Vec<(&[u32], String)> {
            let names = names.split(' ').map(str::to_owned);
            tones.iter().map(|tone| &tone[..]).zip(names).collect()
        };
        let make = |name: &str, names: &str, coding: &[&str]| {
            let sounds = named(names);
            let sounds: Vec<(&[u32], &str)> = sounds.iter().map(|(t, n)| (*t, &n[..])).collect();
            made_for(&dir, name, &sounds, coding)
        };
        if !make("six.mov", "FL FR FC LFE BL BR", &[]) {
            return;
        }
        let path = dir.join("six.mov");
        assert_eq!(firsts(&path), [0]);
        assert_eq!(heard(&path, 0), [300, 400, 500, 600, 700, 800]);
        assert_eq!(heard(&path, 2), [500]);
        assert_eq!(crate::audio_stream_count(&path), 6);
        assert_eq!(crate::converted_channels(&path, 0), 6);
        let others: Vec<bool> = (0..6).map(|n| is_heard_with_another(&path, n)).collect();
        assert_eq!(others, [false, true, true, true, true, true]);
        assert!(has_mono_groups(&path) && has_named_mono_groups(&path));
        assert_eq!(crate::speakers::of(&path, 0, 6), crate::speakers::usual(6));

        // As films have them, with the surrounds called side ones, in 24 bits; and their stereo mix.
        let film = "FL FC FR SL SR LFE DL DR";
        assert!(make("film.mov", film, &["-c:a", "pcm_s24le"]));
        let path = dir.join("film.mov");
        assert_eq!(firsts(&path), [0, 6]);
        assert_eq!(heard(&path, 0), [300, 500, 400, 800, 600, 700]);
        assert_eq!(heard(&path, 6), [900, 1000]);

        // Its stereo first, and the six behind it.
        assert!(make("behind.mov", "FL FR FL FR FC LFE SL SR", &[]));
        let path = dir.join("behind.mov");
        assert_eq!(firsts(&path), [0, 2]);
        assert_eq!(heard(&path, 0), [300, 400]);
        assert_eq!(heard(&path, 2), [500, 600, 700, 800, 900, 1000]);

        // 7.1.
        assert!(make("eight.mov", "FL FR FC LFE SL SR BL BR", &[]));
        let path = dir.join("eight.mov");
        let heard = heard(&path, 0);
        assert_eq!(heard, [300, 400, 500, 600, 900, 1000, 700, 800]);

        assert!(made(&dir, "plain.mov", &[&[300_u32][..]; 6], &[]));
        assert_eq!(firsts(&dir.join("plain.mov")), [0, 2, 4]);
    }

    /// M6.1108: tracks with names that do not belong together: a centre and an LFE are no pair, two languages of 5.1 are
    /// two sounds, and a right and a left one are heard from their sides.
    #[test]
    fn other_named_tracks_stay_apart() {
        let dir = TempDir::new("mono-named").unwrap();
        let two = [(&[300_u32][..], "FC"), (&[500], "LFE")];
        if !made_for(&dir, "centre.mov", &two, &[]) {
            return;
        }
        assert!(firsts(&dir.join("centre.mov")).is_empty());

        let two = [(&[300_u32][..], "FR"), (&[500], "FL")];
        assert!(made_for(&dir, "turned.mov", &two, &[]));
        assert_eq!(heard(&dir.join("turned.mov"), 0), [500, 300]);

        let six = ["FL", "FR", "FC", "FL", "FR", "FC"].map(|name| (&[300_u32][..], name));
        let languages = "-metadata:s:a:3 language=jpn -metadata:s:a:4 language=jpn -metadata:s:a:5 language=jpn";
        let languages: Vec<&str> = languages.split(' ').collect();
        assert!(made_for(&dir, "languages.mov", &six, &languages));
        assert_eq!(firsts(&dir.join("languages.mov")), [0, 3]);
    }

    /// The MOV `bytes` with a `chan` atom of the contents `layouts` in each of its sound tracks' descriptions, in turn. Its
    /// `moov` is its last atom.
    fn with_layouts(bytes: &[u8], layouts: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = bytes.to_vec();
        let find = |bytes: &[u8], kind: &[u8; 4], from: usize| {
            let at = bytes[from..].windows(4).position(|word| word == kind);
            at.map(|at| from + at - 4)
        };
        let size = |bytes: &[u8], at: usize| {
            u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
        };
        let movie = find(&bytes, b"moov", 0).unwrap();
        let mut from = movie;
        for layout in layouts {
            let entry = find(&bytes, b"mp4a", from).unwrap();
            let end = entry + size(&bytes, entry);
            let atom = [
                &u32::try_from(layout.len() + 8).unwrap().to_be_bytes()[..],
                b"chan",
                layout,
            ]
            .concat();
            for kind in [
                b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"mp4a",
            ] {
                let mut at = movie;
                // (The last one that starts before the entry's end is the one around it.)
                while let Some(next) = find(&bytes, kind, at + 8).filter(|next| *next <= entry) {
                    at = next;
                }
                let grown = u32::try_from(size(&bytes, at) + atom.len()).unwrap();
                bytes[at..at + 4].copy_from_slice(&grown.to_be_bytes());
            }
            let added = atom.len();
            let _ = bytes.splice(end..end, atom).count();
            from = end + added;
        }
        bytes
    }

    /// M6.1108: compressed mono tracks are one sound only where the file names them the left and the right one.
    #[test]
    fn aac_tracks_named_left_and_right_are_a_pair() {
        let dir = TempDir::new("mono-aac").unwrap();
        if !made(&dir, "plain.mov", &[&[300], &[500]], &["-c:a", "aac"]) {
            return;
        }
        assert!(firsts(&dir.join("plain.mov")).is_empty());
        let bytes = std::fs::read(dir.join("plain.mov")).unwrap();
        let label = |label: u32| -> Vec<u8> {
            let words = [0, 0, 0, 1, label, 0, 0, 0, 0];
            words.iter().flat_map(|word| word.to_be_bytes()).collect()
        };
        let path = dir.join("named.mov");
        std::fs::write(&path, with_layouts(&bytes, &[label(1), label(2)])).unwrap();
        assert_eq!(firsts(&path), [0]);
        assert_eq!(heard(&path, 0), [300, 500]);
        assert!(has_named_mono_groups(&path));
        // (Each the only one of its kind: "mono".)
        let path = dir.join("mono.mov");
        std::fs::write(&path, with_layouts(&bytes, &[label(42), label(42)])).unwrap();
        assert!(firsts(&path).is_empty());
    }
}
