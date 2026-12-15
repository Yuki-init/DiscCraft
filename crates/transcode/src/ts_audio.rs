//! The sound of a transport stream the media reader cannot open (M6.366): an AVCHD `.m2ts` / `.mts` whose
//! interlaced H.264 the reader refuses as a whole, so its sound could not be heard in the monitor, drawn as a
//! waveform or converted. Its first audio stream is taken out once with the stream's own index
//! (`crate::ts_index`) into a file the reader opens: AC-3, E-AC-3, AAC (ADTS) and MPEG audio as they are, Blu-ray
//! LPCM as a WAV (its four-byte headers read with `disccraft_m2tsmux`). The units before the video's first picture
//! are left out, so the sound starts with the picture. M6.783: and that of a program stream of recordings joined end to
//! end, a DVD's LPCM too.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::near_units::{NearUnits, read_unit};
use crate::placed_sound::{FrameLength, PlacedSound, Run, SampleRuns, runs, strict_runs};
use craft_media::ReadSeekSource;
use craft_media::mpegts::{Codec, File, Kind, Stream, Unit};
use filmcraft_media::MediaSource;

/// The most bytes of sound taken out of one file (about 2 hours of 8-channel 24-bit 48 kHz LPCM).
const MAX_BYTES: u64 = 8 << 30;

/// The remembered fact whether a file has a sound stream that [`is_misplayed`]. ("misplayed stream" was told before M6.991,
/// without MPEG audio that goes from mono to stereo; "misplayed stream 2" before M6.1130, without LPCM that has gaps.)
const MISPLAYED: &str = "misplayed stream 3";

/// How many frames over a file are looked at to tell whether the channels of its sounds change, and how many of each
/// sound at least: each may be a seek of a disc.
const LOOKS: usize = 256;
const LEAST_LOOKS: usize = 32;

/// One extraction at a time, so two callers do not write the same file.
static EXTRACTING: Mutex<()> = Mutex::new(());

/// A sound stream taken out of a transport stream.
struct Extracted {
    /// The file it is in, one frame after the other.
    path: PathBuf,
    /// When they are heard.
    runs: Vec<Run>,
    /// How many frames it has (M6.1130: LPCM's are its samples).
    frames: u64,
}

impl Extracted {
    /// Its sound counted from the time `first` (90 kHz).
    fn placed(self, first: i64) -> Option<PlacedSound> {
        let media = crate::source::Source::open_audio(&self.path).ok()?.media();
        PlacedSound::new(media, &self.runs, self.frames, first)
    }
}

/// Whether the sound of this stream can be taken out.
fn is_taken_out(stream: &Stream) -> bool {
    match stream.codec {
        Codec::Ac3 | Codec::Eac3 | Codec::AacAdts | Codec::MpegAudio | Codec::LpcmBluray => true,
        Codec::LpcmDvd => dvd_lpcm(stream).is_some(),
        _ => false,
    }
}

/// M6.783: whether every sound stream of `file` can be, but for what is not decoded (M6.1124: one with DTS was left to the
/// media reader, which does not list it beside other sound; DiscCraft does, [`crate::listed`]).
pub(crate) fn are_all_taken_out(file: &File) -> bool {
    sounds(file).all(|stream| is_undecoded(stream) || is_taken_out(stream))
}

fn sounds(file: &File) -> impl Iterator<Item = &Stream> {
    let streams = file.streams.iter();
    streams.filter(|stream| stream.kind() == Kind::Audio)
}

fn is_undecoded(stream: &Stream) -> bool {
    matches!(stream.codec, Codec::Dts | Codec::TrueHd)
}

/// M6.1124: whether [`are_all_taken_out`] before DTS beside other sound and LPCM of 24 bits or more than two channels were.
pub(crate) fn were_all_taken_out(file: &File) -> bool {
    let is_plain = |stream: &Stream| {
        let format = stream.lpcm;
        format.is_none_or(|format| format.bits == 16 && matches!(format.channels, 1 | 2))
    };
    sounds(file).all(|stream| is_taken_out(stream) && is_plain(stream))
}

/// M6.783: the format of a DVD's LPCM (a program stream's) as it is written into a WAV. Those of 20 bits, which no DVD is
/// known to have, are left to the media reader.
fn dvd_lpcm(stream: &Stream) -> Option<disccraft_m2tsmux::BdLpcmFormat> {
    let format = stream
        .lpcm
        .filter(|format| matches!(format.bits, 16 | 24) && matches!(format.channels, 1..=8))?;
    let channels = u8::try_from(format.channels).ok()?;
    Some(disccraft_m2tsmux::BdLpcmFormat {
        channels,
        stored: channels,
        rate: format.sample_rate,
        sample_bytes: if format.bits == 24 { 3 } else { 2 },
        bits: u8::try_from(format.bits).ok()?,
        mask: 0,
        wav_order: (0..usize::from(channels)).collect(),
    })
}

/// M6.1124: the samples of a DVD's LPCM, taken out of its packets one after the other. Those of 24 bits are stored two of each
/// channel at a time, the two high bytes of each first, then the low ones (US patent 5,892,848: S2n, S2n+1, e2n, e2n+1); a packet holds whole groups of them on a DVD, but
/// not in a file that ffmpeg copied one to: the next packet goes on with the rest.
struct DvdSamples {
    format: disccraft_m2tsmux::BdLpcmFormat,
    /// The bytes of the group that the last packet did not end.
    rest: Vec<u8>,
    /// How many bytes of the next packet belong to a group that is not read.
    skipped: usize,
}

impl DvdSamples {
    /// Those of packets behind others of `before` bytes.
    fn behind(before: u64, format: disccraft_m2tsmux::BdLpcmFormat) -> Self {
        let mut samples = Self {
            format,
            rest: Vec::new(),
            skipped: 0,
        };
        let group = samples.group();
        let begun = before % u64::try_from(group).unwrap_or(1).max(1);
        let begun = usize::try_from(begun).unwrap_or(0);
        samples.skipped = if begun == 0 { 0 } else { group - begun };
        samples
    }

    /// The bytes of the samples that are stored together.
    fn group(&self) -> usize {
        let format = &self.format;
        let moments = if format.sample_bytes == 3 { 2 } else { 1 };
        usize::from(format.stored).max(1) * usize::from(format.sample_bytes) * moments
    }

    /// The next packet starts another recording.
    fn start_again(&mut self) {
        self.rest.clear();
        self.skipped = 0;
    }

    /// The samples that `packet` ends, one after the other.
    fn next(&mut self, packet: &[u8]) -> Vec<u8> {
        let skipped = std::mem::take(&mut self.skipped).min(packet.len());
        let mut stored = std::mem::take(&mut self.rest);
        stored.extend_from_slice(packet.get(skipped..).unwrap_or_default());
        let group = self.group();
        self.rest = stored.split_off(stored.len() / group * group);
        if self.format.sample_bytes != 3 {
            return stored;
        }
        let mut samples = Vec::with_capacity(stored.len());
        for group in stored.chunks_exact(group) {
            let (high, low) = group.split_at(group.len() / 3 * 2);
            for (high, low) in high.as_chunks::<2>().0.iter().zip(low) {
                samples.extend_from_slice(high);
                samples.push(*low);
            }
        }
        samples
    }
}

/// The sound of the transport stream `path`, counted from its video's start: taken out, the first time it is asked
/// for, into a file the media reader opens, and kept (in the probe cache's folder, else the temporary one) by the
/// file's path, size and time. `None` for a file that is not a transport stream with a sound this can take out.
pub(crate) fn placed(path: &Path) -> Option<PlacedSound> {
    let (source, file) = crate::ts_index::open(path)?;
    let stream = file.streams.iter().position(is_taken_out)?;
    let sound = extract(path, &source, &file, (stream, 0))?;
    let first = crate::leading::video_start_90k(&file)
        .or_else(|| sound.runs.first().map(|run| run.at))
        .unwrap_or(0);
    sound.placed(first)
}

/// M6.774: every sound stream of `path` that [`placed`] can take out, in the stream's order, counted from the time
/// `first` (90 kHz).
pub(crate) fn all_placed(path: &Path, first: i64) -> Vec<PlacedSound> {
    let Some((source, file)) = crate::ts_index::open(path) else {
        return Vec::new();
    };
    file.streams
        .iter()
        .enumerate()
        .filter(|(_, stream)| is_taken_out(stream))
        .enumerate()
        .filter_map(|(number, (stream, _))| {
            extract(path, &source, &file, (stream, number))?.placed(first)
        })
        .collect()
}

/// M6.854: the sound streams of `path` (its index is `file`, and the media reader reads it as `media`) that the media
/// reader does not play as they are ([`is_misplayed`]), counted from the time `first` (90 kHz; their own start without one).
/// `None` for the others, and where a stream cannot be taken out (but for a DVD's LPCM: M6.1130).
pub(crate) fn misplayed(
    media: &Arc<dyn MediaSource>,
    path: &Path,
    file: &File,
    first: Option<i64>,
) -> Vec<Option<PlacedSound>> {
    if crate::media_cache::fact(MISPLAYED, path).as_deref() == Some("0") {
        return Vec::new();
    }
    let source = fs::File::open(path).ok().map(ReadSeekSource::new);
    let (Some(Ok(source)), Some(sounds)) = (source, listed(file, media)) else {
        return Vec::new();
    };
    let are_all_taken_out = are_all_taken_out(file);
    let mut are_right = true;
    let sounds = sounds
        .into_iter()
        .enumerate()
        .map(|(number, stream)| {
            if !is_misplayed(&source, file, stream) {
                return None;
            }
            are_right = false;
            if let Some(lpcm) = dvd_runs(&source, file, stream) {
                let first = first.or_else(|| lpcm.runs.first().map(|run| run.at))?;
                return PlacedSound::of_samples(Arc::clone(media), number, &lpcm, first);
            }
            if !are_all_taken_out {
                return None;
            }
            let sound = extract(path, &source, file, (stream, number))?;
            let first = first.or_else(|| sound.runs.first().map(|run| run.at))?;
            sound.placed(first)
        })
        .collect();
    if are_right {
        crate::media_cache::remember(MISPLAYED, path, "0");
    }
    sounds
}

/// M6.1130: the numbers in the index `file` of the sound streams that the media reader lists for it in `media`, in its
/// order; `None` when they cannot be told. (It does not list DTS beside other sound, as on many a concert's DVD.)
fn listed(file: &File, media: &Arc<dyn MediaSource>) -> Option<Vec<usize>> {
    let sounds = |is_listed: fn(&Codec) -> bool| -> Vec<usize> {
        let sounds = file.streams.iter().enumerate();
        sounds
            .filter(|(_, stream)| stream.kind() == Kind::Audio && is_listed(&stream.codec))
            .map(|(number, _)| number)
            .collect()
    };
    let count = media.info().audio_streams.len();
    let all = || sounds(|_| true);
    let without = || sounds(|codec| !matches!(codec, Codec::Dts | Codec::TrueHd));
    [all(), without()]
        .into_iter()
        .find(|sounds| sounds.len() == count)
}

/// Whether `stream` is LPCM: its packets are not all of one length, so where they are is not told by counting them.
fn is_lpcm(stream: &Stream) -> bool {
    matches!(stream.codec, Codec::LpcmBluray | Codec::LpcmDvd)
}

/// Whether the media reader does not play the sound stream `stream` of the index `file` as it is: it cuts and stretches
/// one whose times waver by those times (M6.854), AAC that lists its channels is silent (M6.855), of one whose channels
/// change it plays the first kind's only (M6.856), and a DVD's LPCM it plays without its gaps (M6.1130).
fn is_misplayed(source: &ReadSeekSource<fs::File>, file: &File, stream: usize) -> bool {
    wavers(source, file, stream)
        || has_other_channels(source, file, stream)
        || dvd_runs(source, file, stream).is_some()
}

/// M6.1130: the DVD's LPCM (a program stream's) of stream `stream` of the index `file`, in the runs that its packets' times
/// tell, when they are several. The media reader plays it one packet after the other: after a pause of two seconds
/// (recordings joined to one file by copying, a recorder that was paused) the sound was two seconds early from there on.
/// (A Blu-ray's LPCM it plays by the time of each packet.) `None` as well where the clock is set anew (files joined with
/// `copy /b`): the times say nothing there, and one recording's sound does follow the other's.
fn dvd_runs(source: &ReadSeekSource<fs::File>, file: &File, stream: usize) -> Option<SampleRuns> {
    let audio = file
        .streams
        .get(stream)
        .filter(|audio| audio.codec == Codec::LpcmDvd && !crate::ts_clock::is_set_anew(file))?;
    let mut stated = audio.units.iter().map(|unit| unit.pts);
    sample_runs(source, file, stream, (0, &mut stated)).filter(|lpcm| lpcm.runs.len() > 1)
}

/// M6.1130: the LPCM of stream `stream` of the index `file` from unit number `from` on, which are heard at `times`, in the
/// runs that those tell; `None` for other sound.
fn sample_runs(
    source: &ReadSeekSource<fs::File>,
    file: &File,
    stream: usize,
    (from, times): (usize, &mut dyn Iterator<Item = Option<i64>>),
) -> Option<SampleRuns> {
    /// The bytes before the samples of each packet of a Blu-ray's.
    const HEADER: u32 = 4;
    let audio = file.streams.get(stream)?;
    let (header, sample, rate) = match audio.codec {
        Codec::LpcmDvd => {
            let format = audio.lpcm?;
            (
                0,
                format.channels.checked_mul(format.bits)?,
                format.sample_rate,
            )
        }
        Codec::LpcmBluray => {
            let first = read_unit(source, file, stream, from).ok()?;
            let format = disccraft_m2tsmux::read_bd_lpcm_header(&first)?;
            let stored = u32::from(format.stored) * u32::from(format.sample_bytes);
            (HEADER, stored * 8, format.rate)
        }
        _ => return None,
    };
    let units = audio.units.get(from..)?;
    let bits = |unit: &Unit| u64::from(unit.size.saturating_sub(header)) * 8;
    SampleRuns::of(units.iter().map(bits).zip(times), u64::from(sample), rate)
}

/// What a sound frame says of its channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    /// The number of AAC's layout; 0 for a program config element in its place (M6.855: a broadcast's with two programmes,
    /// one a side, for one).
    Aac(u8),
    /// The channels of Dolby Digital, and whether it has an LFE.
    Dolby(u8, bool),
    /// Whether MPEG audio has one channel (M6.991).
    Mpeg(bool),
}

/// The frames that are looked at to tell whether those of a sound, `count` of them, all have the same channels, when the
/// file has `sounds` of it: the first, the last, and some over the whole of it.
pub(crate) fn looked_at(count: usize, sounds: usize) -> std::collections::BTreeSet<usize> {
    let last = count.saturating_sub(1);
    let looks = (LOOKS / sounds.max(1)).max(LEAST_LOOKS);
    (0..=looks)
        .map(|look| last.saturating_mul(look) / looks)
        .collect()
}

/// Whether the channels of the frames in the stream `stream` of the index `file` are not all alike (M6.856), or those of
/// AAC are listed (M6.855). Frames over the whole of it are looked at, its first and its last among them (a recording often
/// starts with a few seconds of the programme before).
fn has_other_channels(source: &ReadSeekSource<fs::File>, file: &File, stream: usize) -> bool {
    let Some(audio) = file.streams.get(stream) else {
        return false;
    };
    let said = |unit: usize| -> Option<Said> {
        let frame = read_unit(source, file, stream, unit).ok()?;
        if audio.codec == Codec::AacAdts {
            let header = craft_audio::aac::AdtsHeader::parse(&frame).ok()?;
            Some(Said::Aac(header.channel_config))
        } else if audio.codec == Codec::MpegAudio {
            crate::raw_mpa::header(&frame).map(|header| Said::Mpeg(header.mono))
        } else {
            let header = craft_audio::ac3::parse_header(&frame).ok()?;
            let heard = header.is_primary();
            heard.then_some(Said::Dolby(header.acmod, header.lfeon))
        }
    };
    if !matches!(
        audio.codec,
        Codec::AacAdts | Codec::Ac3 | Codec::Eac3 | Codec::MpegAudio
    ) {
        return false;
    }
    let sounds = file
        .streams
        .iter()
        .filter(|stream| stream.kind() == Kind::Audio);
    let mut first = None;
    looked_at(audio.units.len(), sounds.count())
        .into_iter()
        .filter_map(said)
        .any(|said| said == Said::Aac(0) || *first.get_or_insert(said) != said)
}

/// Whether the times of the sound stream `stream` of the index `file` waver: the media reader, which starts where the
/// stream does, plays some of its frames elsewhere than one after the other though they have no gap.
fn wavers(source: &ReadSeekSource<fs::File>, file: &File, stream: usize) -> bool {
    let Some(audio) = file
        .streams
        .get(stream)
        .filter(|audio| audio.kind() == Kind::Audio && is_taken_out(audio) && !is_lpcm(audio))
    else {
        return false;
    };
    let stated: Vec<Option<i64>> = audio.units.iter().map(|unit| unit.pts).collect();
    let times = filled_in(&stated);
    let length = frame_length(source, file, stream);
    runs(&times, length) != strict_runs(&times, length)
}

/// M6.853: the raw Dolby Digital files that the first `streams` sounds of `path` have been taken out into.
pub(crate) fn dolby_digital_of(path: &Path, streams: usize) -> Vec<PathBuf> {
    (0..streams)
        .flat_map(|number| ["ac3", "eac3"].map(|extension| taken_out(path, number, extension)))
        .flatten()
        .filter(|file| file.is_file())
        .collect()
}

/// The file the sound number `number` of `path` is taken out into.
fn taken_out(path: &Path, number: usize, extension: &str) -> Option<PathBuf> {
    file_for(path, "ts-audio", number, extension)
}

/// How the file a stream is taken out into is named.
fn extension_of(stream: &Stream) -> &'static str {
    match stream.codec {
        Codec::Ac3 => "ac3",
        Codec::Eac3 => "eac3",
        Codec::AacAdts => "aac",
        Codec::MpegAudio => "mpa",
        _ => "wav",
    }
}

/// The units of `audio` that are heard from the video's start on: the number of the first, and when each is (90 kHz).
fn from_the_video(file: &File, audio: &Stream) -> (usize, Vec<Option<i64>>) {
    let stated: Vec<Option<i64>> = audio.units.iter().map(|unit| unit.pts).collect();
    let mut times = filled_in(&stated);
    let first = crate::leading::video_start_90k(file).map_or(0, |start| {
        times
            .iter()
            .position(|time| time.is_some_and(|time| time >= start))
            .unwrap_or(times.len())
    });
    (first, times.split_off(first))
}

/// M6.855: the frame that the file of the stream `stream` of the index `file` starts at, when its frame `first` is the
/// first one heard: an earlier one when AAC lists its channels there and not in that one (some write the list once).
fn listed_from(
    source: &ReadSeekSource<fs::File>,
    file: &File,
    stream: usize,
    first: usize,
) -> usize {
    let frame = |unit: usize| read_unit(source, file, stream, unit).ok();
    let lists = |unit: &usize| {
        frame(*unit).is_some_and(|frame| crate::aac::program_config(&frame).is_some())
    };
    let is_aac = |audio: &Stream| audio.codec == Codec::AacAdts;
    if !file.streams.get(stream).is_some_and(is_aac) {
        return first;
    }
    let has_none = frame(first)
        .and_then(|frame| craft_audio::aac::AdtsHeader::parse(&frame).ok())
        .is_some_and(|header| header.channel_config == 0);
    if !has_none {
        return first;
    }
    let before = (0..=first).rev().take(crate::aac::MOST_FRAMES);
    before
        .chain(std::iter::once(0))
        .find(lists)
        .unwrap_or(first)
}

/// M6.854: how long the sound frames of stream `stream` of the index `file` are, as the header of the first one says;
/// what most of their times tell ([`usual_length`]) for LPCM, and where their times over a second say that a frame is
/// something else (a frame in several units).
fn frame_length(source: &ReadSeekSource<fs::File>, file: &File, stream: usize) -> FrameLength {
    let times: Vec<Option<i64>> = file.streams.get(stream).map_or_else(Vec::new, |audio| {
        audio.units.iter().map(|unit| unit.pts).collect()
    });
    let over_a_second = ticks_over(&times, 32);
    let stated = file.streams.get(stream).and_then(|audio| {
        let head = read_unit(source, file, stream, 0).ok()?;
        let (samples, rate) = match audio.codec {
            Codec::Ac3 | Codec::Eac3 => {
                let header = craft_audio::ac3::parse_header(&head).ok()?;
                (header.samples(), header.sample_rate)
            }
            Codec::MpegAudio => {
                let header = craft_audio::mpa::parse_header(&head).ok()?;
                (header.samples(), header.sample_rate)
            }
            Codec::AacAdts => {
                let header = craft_audio::aac::AdtsHeader::parse(&head).ok()?;
                let rate = craft_audio::aac::SAMPLE_RATES.get(usize::from(header.sf_index))?;
                let blocks = usize::from(header.raw_data_blocks);
                (craft_audio::aac::FRAME_LEN.checked_mul(blocks)?, *rate)
            }
            _ => return None,
        };
        let length = FrameLength {
            samples: i64::try_from(samples).ok()?,
            rate: i64::from(rate),
        };
        (length.samples > 0 && length.rate > 0).then_some(length)
    });
    stated
        .filter(|length| {
            let ticks = length.ticks(1);
            over_a_second == 0 || over_a_second.saturating_sub(ticks).saturating_abs() <= ticks / 4
        })
        .unwrap_or_else(|| FrameLength::of_ticks(usual_length(&times)))
}

/// Whether a sound stream of `path` was not played as it is ([`is_misplayed`]): what was made of it before M6.854 has
/// holes and overlaps, AAC that lists its channels was silent before M6.855, and what comes after a change of the
/// channels was silent or had them in the wrong places before M6.856 (in an AAC file of its own too), or M6.991 (MPEG audio,
/// and the sound of an MP4 or Matroska file). It is made again. The answer is remembered.
#[must_use]
pub fn stream_was_misplayed(path: &Path) -> bool {
    if !crate::ts_probe::looks_like_ts(path) && !crate::ts_probe::looks_like_ps(path) {
        return crate::parted_aac::is_parted(path)
            || crate::raw_mpa::file_has_both(path)
            || crate::changing_sound::has_changing_sound(path);
    }
    if let Some(known) = crate::media_cache::fact(MISPLAYED, path) {
        return known == "1";
    }
    let Some((source, file)) = crate::ts_index::open(path) else {
        return false;
    };
    let answer = (0..file.streams.len()).any(|stream| is_misplayed(&source, &file, stream));
    crate::media_cache::remember(MISPLAYED, path, if answer { "1" } else { "0" });
    answer
}

/// [`placed`]'s file of stream `stream` of the index `file`, the sound number `number` of it.
fn extract(
    path: &Path,
    source: &ReadSeekSource<fs::File>,
    file: &File,
    (stream, number): (usize, usize),
) -> Option<Extracted> {
    let audio = file.streams.get(stream)?;
    let extension = extension_of(audio);
    let (heard, kept) = from_the_video(file, audio);
    let first = listed_from(source, file, stream, heard);
    let ahead = u64::try_from(heard.saturating_sub(first)).unwrap_or(u64::MAX);
    let mut out = taken_out(path, number, extension)?;
    if ahead > 0 {
        out = out.with_extension(format!("{ahead}.{extension}"));
    }
    let extracted = |path: PathBuf| {
        // (M6.1130: LPCM's packets are not all of one length, and their times were counted as if they were.)
        if let Some(lpcm) = sample_runs(source, file, stream, (heard, &mut kept.iter().copied())) {
            return Extracted {
                path,
                runs: lpcm.runs,
                frames: lpcm.samples,
            };
        }
        let length = frame_length(source, file, stream);
        Extracted {
            path,
            runs: runs(&kept, length)
                .into_iter()
                .map(|run| Run {
                    frame: run.frame.saturating_add(ahead),
                    ..run
                })
                .collect(),
            frames: u64::try_from(audio.units.len().saturating_sub(first)).unwrap_or(u64::MAX),
        }
    };
    let _held = EXTRACTING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if out.is_file() {
        return Some(extracted(out));
    }
    let partial = disccraft_project::part_of(&out);
    let sizes = audio.units.iter().skip(first);
    let most = sizes.map(|unit| u64::from(unit.size)).sum();
    let written = (|| -> Option<()> {
        let mut writer = std::io::BufWriter::new(fs::File::create(&partial).ok()?);
        let mut total = 0u64;
        let mut wav: Option<WavOut> = None;
        let mut samples = dvd_lpcm(audio).map(|format| {
            let joints = crate::ts_index::joints_beside(path, stream);
            let start = joints.iter().rfind(|joint| **joint <= first);
            let start = start.copied().unwrap_or(0);
            let before = audio.units.get(start..first).unwrap_or_default();
            let before = before.iter().map(|unit| u64::from(unit.size)).sum();
            (DvdSamples::behind(before, format), joints)
        });
        let mut read = NearUnits::new(source, file, stream);
        for unit in first..audio.units.len() {
            let bytes = read.read(unit).ok()?;
            total = total.saturating_add(u64::try_from(bytes.len()).ok()?);
            if total > MAX_BYTES {
                return None;
            }
            let lpcm = match audio.codec {
                Codec::LpcmBluray => {
                    let format = disccraft_m2tsmux::read_bd_lpcm_header(&bytes)?;
                    Some((format, Cow::Borrowed(bytes.get(4..)?)))
                }
                Codec::LpcmDvd => {
                    let (samples, joints) = samples.as_mut()?;
                    if joints.contains(&unit) {
                        samples.start_again();
                    }
                    let read = samples.next(&bytes);
                    Some((samples.format.clone(), Cow::Owned(read)))
                }
                _ => None,
            };
            let Some((format, samples)) = lpcm else {
                writer.write_all(&bytes).ok()?;
                continue;
            };
            let out = match &mut wav {
                Some(wav) => wav,
                None => wav.insert(WavOut::new(format.clone(), most, &mut writer)?),
            };
            if out.format != format {
                return None;
            }
            out.push(&samples, &mut writer).ok()?;
        }
        if let Some(wav) = wav {
            wav.finish(&mut writer)?;
        }
        writer.flush().ok()
    })();
    if written.is_none() || disccraft_project::finish_file(&partial, &out).is_err() {
        let _ = fs::remove_file(&partial);
        return None;
    }
    Some(extracted(out))
}

/// How long the sound frames of a stream are (90 kHz), as most of the times they are stated at (`stated`) tell; 0 when
/// none do.
pub(crate) fn usual_length(stated: &[Option<i64>]) -> i64 {
    ticks_over(stated, 1)
}

/// [`usual_length`] measured over `frames` frames or more at a time, which times that waver move little.
fn ticks_over(stated: &[Option<i64>], frames: usize) -> i64 {
    let known: Vec<(usize, i64)> = stated
        .iter()
        .enumerate()
        .filter_map(|(at, time)| Some((at, (*time)?)))
        .collect();
    let mut lengths = Vec::new();
    let mut last = 0_usize;
    for (at, time) in &known {
        while let Some((before, earlier)) = known.get(last) {
            let apart = at.saturating_sub(*before);
            if apart < frames.max(1) {
                break;
            }
            let apart = i64::try_from(apart).unwrap_or(i64::MAX);
            lengths.push(time.saturating_sub(*earlier) / apart);
            last = last.saturating_add(1);
        }
    }
    let middle = lengths.len() / 2;
    if lengths.is_empty() {
        return 0;
    }
    (*lengths.select_nth_unstable(middle).1).max(0)
}

/// The times of a sound stream's units (90 kHz) with those it does not state filled in (M6.774): a PES packet of
/// several sound frames says when the first one is heard only, the others follow evenly up to the next packet's. What
/// comes before the first time stays without one.
fn filled_in(stated: &[Option<i64>]) -> Vec<Option<i64>> {
    let known: Vec<(usize, i64)> = stated
        .iter()
        .enumerate()
        .filter_map(|(at, time)| Some((at, (*time)?)))
        .collect();
    let mut times = stated.to_vec();
    // How long a unit is, from the last two packets that follow each other (a second at most: more is a clock set anew).
    let mut length = 0_i64;
    for (number, &(at, time)) in known.iter().enumerate() {
        let next = known.get(number.saturating_add(1)).copied();
        let end = next.map_or(stated.len(), |(end, _)| end);
        if let Some((end, later)) = next {
            let units = i64::try_from(end.saturating_sub(at))
                .unwrap_or(i64::MAX)
                .max(1);
            let each = later.saturating_sub(time) / units;
            if (1..=90_000).contains(&each) {
                length = each;
            }
        }
        for (after, slot) in (1_i64..).zip(times.iter_mut().take(end).skip(at.saturating_add(1))) {
            *slot = Some(time.saturating_add(length.saturating_mul(after)));
        }
    }
    times
}

/// Where taken-out sound is kept: the probe cache's folder, else a folder of the temporary one (what has not been
/// changed for a month goes from it, M6.630).
fn cache_dir() -> Option<PathBuf> {
    let dir = crate::media_cache::probe_cache_dir().unwrap_or_else(|| {
        let dir = disccraft_project::temporary_folder().join("disccraft-ts-audio");
        crate::temp_cache::tidy(&dir);
        dir
    });
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The file something is taken out of the sound number `number` of `path` into, named `what` and what they are.
pub(crate) fn file_for(path: &Path, what: &str, number: usize, extension: &str) -> Option<PathBuf> {
    let name = format!("{what}-{:016x}.{extension}", sound_hash(path, number)?);
    Some(cache_dir()?.join(name))
}

/// A name for the sound number `number` of the file `path` as it is now (its path, size and time).
fn sound_hash(path: &Path, number: usize) -> Option<u64> {
    let metadata = fs::metadata(path).ok()?;
    let mut hasher = DefaultHasher::new();
    // How it is taken out: 2 since M6.774 (what was kept before could start a packet too early).
    (2_u8, number).hash(&mut hasher);
    std::path::absolute(path).ok()?.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    metadata.modified().ok().hash(&mut hasher);
    // M6.1151: not what was taken out of another programme.
    if crate::was_another_programme(path) {
        "largest picture".hash(&mut hasher);
    }
    Some(hasher.finish())
}

/// Blu-ray LPCM samples (big-endian, the stream's channel order, an even count stored), or a DVD's, written as a WAV
/// (little-endian, the WAV's order, the channels the sound has). M6.1124: as they come, not when all of them are in memory (a
/// film's are gigabytes).
struct WavOut {
    format: disccraft_m2tsmux::BdLpcmFormat,
    /// Whether it may be longer than a WAV counts: it is an RF64 file then (EBU Tech 3306).
    is_long: bool,
    /// The bytes of samples written.
    written: u64,
}

impl WavOut {
    /// One of at most `most` bytes of samples, its header written to `out`.
    fn new(
        format: disccraft_m2tsmux::BdLpcmFormat,
        most: u64,
        out: &mut impl Write,
    ) -> Option<Self> {
        /// More than the header has beside the samples.
        const HEADER: u64 = 1024;
        let wav = Self {
            format,
            is_long: most > u64::from(u32::MAX) - HEADER,
            written: 0,
        };
        out.write_all(&wav.header()?).ok()?;
        Some(wav)
    }

    fn push(&mut self, samples: &[u8], out: &mut impl Write) -> std::io::Result<()> {
        let size = usize::from(self.format.sample_bytes);
        let channels = usize::from(self.format.channels);
        let frame = usize::from(self.format.stored) * size;
        if frame == 0 {
            return Ok(());
        }
        let mut data = Vec::with_capacity(samples.len());
        for stored in samples.chunks_exact(frame) {
            let mut samples = vec![0u8; channels * size];
            for (channel, wav) in self.format.wav_order.iter().enumerate() {
                let (Some(sample), Some(slot)) = (
                    stored.get(channel * size..(channel + 1) * size),
                    samples.get_mut(wav * size..(wav + 1) * size),
                ) else {
                    continue;
                };
                // Big-endian to little-endian.
                for (to, from) in slot.iter_mut().zip(sample.iter().rev()) {
                    *to = *from;
                }
            }
            data.extend_from_slice(&samples);
        }
        self.written = self.written.saturating_add(data.len() as u64);
        out.write_all(&data)
    }

    /// Ends the file: its header says how long it is.
    fn finish(self, out: &mut (impl Write + Seek)) -> Option<()> {
        if self.written % 2 == 1 {
            out.write_all(&[0]).ok()?;
        }
        let header = self.header()?;
        out.rewind().ok()?;
        out.write_all(&header).ok()?;
        out.seek(SeekFrom::End(0)).ok().map(|_| ())
    }

    /// What the WAV has before its samples, as many as are written so far: a PCM header (an extensible one naming the
    /// speakers past two channels), in an RF64 file behind its true sizes. It is always as long.
    fn header(&self) -> Option<Vec<u8>> {
        /// What a size says that is stated elsewhere.
        const ELSEWHERE: u32 = u32::MAX;
        let format = &self.format;
        let size = u16::from(format.sample_bytes);
        let channels = u16::from(format.channels);
        let block = channels.checked_mul(size)?;
        let rate = format.rate;
        let byte_rate = rate.checked_mul(u32::from(block))?;
        let bits = size * 8;
        let extensible = channels > 2;
        let fmt_len: u32 = if extensible { 40 } else { 16 };
        let own: u32 = if self.is_long { 4 + 36 } else { 4 };
        let padded = self.written.checked_add(self.written % 2)?;
        let whole = u64::from(own + 8 + fmt_len + 8).checked_add(padded)?;
        let mut out = Vec::with_capacity(104);
        if self.is_long {
            out.extend_from_slice(b"RF64");
            out.extend_from_slice(&ELSEWHERE.to_le_bytes());
            out.extend_from_slice(b"WAVEds64");
            out.extend_from_slice(&28_u32.to_le_bytes());
            out.extend_from_slice(&whole.to_le_bytes());
            out.extend_from_slice(&self.written.to_le_bytes());
            let frames = self.written.checked_div(u64::from(block))?;
            out.extend_from_slice(&frames.to_le_bytes());
            // (No other sizes.)
            out.extend_from_slice(&0_u32.to_le_bytes());
            out.extend_from_slice(b"fmt ");
        } else {
            out.extend_from_slice(b"RIFF");
            out.extend_from_slice(&u32::try_from(whole).ok()?.to_le_bytes());
            out.extend_from_slice(b"WAVEfmt ");
        }
        out.extend_from_slice(&fmt_len.to_le_bytes());
        out.extend_from_slice(&(if extensible { 0xFFFE_u16 } else { 1 }).to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        if extensible {
            out.extend_from_slice(&22u16.to_le_bytes());
            out.extend_from_slice(&u16::from(format.bits).to_le_bytes());
            out.extend_from_slice(&format.mask.to_le_bytes());
            // KSDATAFORMAT_SUBTYPE_PCM.
            out.extend_from_slice(&[
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
                0x9B, 0x71,
            ]);
        }
        out.extend_from_slice(b"data");
        let length = if self.is_long {
            ELSEWHERE
        } else {
            u32::try_from(self.written).ok()?
        };
        out.extend_from_slice(&length.to_le_bytes());
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{DvdSamples, WavOut, filled_in};

    /// Packets of three sound frames (32 ms each), one whose time is missing, the clock set anew after it, and frames
    /// before the first time.
    #[test]
    fn times_a_packet_does_not_state_are_filled_in() {
        let stated = [
            None,
            Some(1000),
            None,
            None,
            Some(9640),
            None,
            None,
            Some(500),
            None,
        ];
        let expected = [None].into_iter().chain(
            [1000, 3880, 6760, 9640, 12_520, 15_400, 500, 3380]
                .into_iter()
                .map(Some),
        );
        assert_eq!(filled_in(&stated), expected.collect::<Vec<_>>());
        assert_eq!(filled_in(&[None, None]), [None, None]);
        assert!(filled_in(&[]).is_empty());
    }

    /// LPCM as `format`, the WAV of `samples`, at most `most` bytes long.
    fn wav_of(
        format: disccraft_m2tsmux::BdLpcmFormat,
        samples: &[u8],
        most: u64,
    ) -> Option<Vec<u8>> {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut wav = WavOut::new(format, most, &mut out)?;
        // (In two parts, as packets are.)
        let (one, next) = samples.split_at(samples.len() / 2);
        wav.push(one, &mut out).ok()?;
        wav.push(next, &mut out).ok()?;
        wav.finish(&mut out)?;
        Some(out.into_inner())
    }

    /// Stereo 16-bit LPCM: each sample's bytes turned around, the frames as they were.
    #[test]
    fn lpcm_samples_become_a_wav() -> Result<(), Box<dyn std::error::Error>> {
        let format =
            disccraft_m2tsmux::read_bd_lpcm_header(&[0, 8, 0x31, 0x40]).ok_or("no header")?;
        let samples = [0x12, 0x34, 0x56, 0x78, 0xAB, 0xCD, 0xEF, 0x01];
        let bytes = wav_of(format, &samples, 8).ok_or("no wav")?;
        assert_eq!(bytes.get(..4), Some(&b"RIFF"[..]));
        assert_eq!(bytes.get(4..8), Some(&44u32.to_le_bytes()[..]));
        assert_eq!(bytes.get(22..24), Some(&[2u8, 0][..]));
        assert_eq!(bytes.get(24..28), Some(&48_000u32.to_le_bytes()[..]));
        assert_eq!(
            bytes.get(44..),
            Some(&[0x34, 0x12, 0x78, 0x56, 0xCD, 0xAB, 0x01, 0xEF][..])
        );
        Ok(())
    }

    /// M6.1124: a DVD's LPCM of 24 bits, whose low bytes are stored apart; and the WAV of a sound that may be longer than 4 GB
    /// is read like any other, of six channels too.
    #[test]
    fn long_lpcm_of_a_dvd_becomes_a_wav() -> Result<(), Box<dyn std::error::Error>> {
        let dir = disccraft_test_support::TempDir::new("long-lpcm")?;
        for channels in [2_u8, 6] {
            let format = disccraft_m2tsmux::BdLpcmFormat {
                channels,
                stored: channels,
                rate: 48_000,
                sample_bytes: 3,
                bits: 24,
                mask: 0,
                wav_order: (0..usize::from(channels)).collect(),
            };
            // Two samples a channel at a time: 0x0N0M11, N the group, M the sample in it.
            let count = u16::from(channels) * 2;
            let group = |number: u16| {
                let high = (0..count).flat_map(move |at| (number * 256 + at).to_be_bytes());
                high.chain(std::iter::repeat_n(0x11, usize::from(count)))
            };
            let stored: Vec<u8> = (0..100).flat_map(group).collect();
            // (Packets of whole groups, and of one and a half.)
            let of_packets = |length: usize, from: usize| -> Vec<u8> {
                let before = u64::try_from(from).unwrap_or(0);
                let mut samples = DvdSamples::behind(before, format.clone());
                let rest = stored.get(from..).unwrap_or_default();
                rest.chunks(length)
                    .flat_map(|packet| samples.next(packet))
                    .collect()
            };
            let whole = usize::from(count) * 3;
            let samples = of_packets(whole * 2, 0);
            assert_eq!(samples.get(..6), Some(&[0, 0, 0x11, 0, 1, 0x11][..]));
            assert_eq!(samples.len(), stored.len());
            assert_eq!(of_packets(whole / 2 * 3, 0), samples);
            // (From the second of those on: the group it starts in the middle of is left out.)
            let later = samples.get(whole * 2..).unwrap_or_default();
            assert_eq!(of_packets(whole / 2 * 3, whole / 2 * 3), later);
            for (name, most) in [("short", 0), ("long", u64::from(u32::MAX))] {
                let bytes = wav_of(format.clone(), &samples, most).ok_or("no wav")?;
                assert_eq!(bytes.starts_with(b"RF64"), name == "long");
                let path = dir.join(format!("{name}-{channels}.wav"));
                std::fs::write(&path, bytes)?;
                let media = crate::source::Source::open_audio(&path)?.media();
                let sound = media.audio(0, 200, 48_000)?;
                assert_eq!(sound.channels.len(), usize::from(channels), "{name}");
                for (channel, heard) in sound.channels.iter().enumerate() {
                    for (at, heard) in heard.iter().enumerate() {
                        let in_group = (at % 2) * usize::from(channels) + channel;
                        let stored = (at / 2 * 256 + in_group) * 256 + 0x11;
                        let off = f64::from(*heard) - stored as f64 / f64::from(1 << 23);
                        assert!(off.abs() < 1e-6, "{name}, {channels}: {at} of {channel}");
                    }
                }
            }
        }
        Ok(())
    }

    /// M6.1124: what is taken out of a DVD's file is what the media reader hears there: of 24 bits, two channels and six, in
    /// packets that end in the middle of a group, as ffmpeg writes them.
    #[test]
    fn lpcm_taken_out_of_a_dvd_is_what_is_heard() -> Result<(), Box<dyn std::error::Error>> {
        let Some(ffmpeg) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return Ok(());
        };
        let dir = disccraft_test_support::TempDir::new("lpcm-taken-out")?;
        for channels in [2_usize, 6] {
            let tones: Vec<String> = (1..=channels)
                .map(|channel| format!("0.{channel}*sin(2*PI*{channel}00*t)"))
                .collect();
            let path = dir.join(format!("{channels}.vob"));
            let done = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg("testsrc2=s=720x480:r=30000/1001:d=1")
                .args(["-f", "lavfi", "-i"])
                .arg(format!("aevalsrc='{}':s=48000:d=1", tones.join("|")))
                .args(["-c:v", "mpeg2video", "-b:v", "3M", "-c:a", "pcm_dvd"])
                .args(["-sample_fmt", "s32", "-f", "dvd"])
                .arg(&path)
                .status()?;
            assert!(done.success());
            let (source, file) = crate::ts_index::open(&path).ok_or("no index")?;
            let stream = file.streams.iter().position(super::is_taken_out);
            let stream = stream.ok_or("not taken out")?;
            let taken = super::extract(&path, &source, &file, (stream, 0)).ok_or("no sound")?;
            let wav = crate::source::Source::open_audio(&taken.path)?.media();
            let dvd = crate::source::Source::open(&path)?.media();
            let heard = |media: &dyn super::MediaSource| media.audio(0, 40_000, 48_000);
            let (taken, heard) = (heard(&*wav)?, heard(&*dvd)?);
            assert_eq!(taken.channels.len(), channels);
            for (channel, (taken, heard)) in taken.channels.iter().zip(&heard.channels).enumerate()
            {
                let off = taken
                    .iter()
                    .zip(heard)
                    .map(|(one, other)| (one - other).abs());
                let off = off.fold(0.0_f32, f32::max);
                let loudest = taken.iter().copied().fold(0.0_f32, f32::max);
                assert!(off < 1e-6, "{channels}: {off} in {channel}");
                // (ffmpeg groups four samples whatever the channels are, a DVD two of each channel: the same for two.)
                let tone = (channel + 1) as f32 / 10.0;
                assert!(
                    channels > 2 || (loudest - tone).abs() < 0.01,
                    "{channels}: {loudest} in {channel}"
                );
            }
        }
        Ok(())
    }
}
