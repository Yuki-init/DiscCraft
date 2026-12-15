//! Sound that a disc carries as it is, taken out of its file frame by frame: DTS ([`crate::dts`], M6.1040) and Dolby
//! Digital ([`crate::ac3_frames`], M6.1107). Each frame goes where it is heard, counted from the file's start as the decoded
//! sound of the same file is ([`crate::file_start`], [`crate::leading::video_start_90k`]), with silent frames of the same
//! form where there is no sound.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft_media::ReadSeekSource;
use craft_media::isobmff;
use craft_media::matroska::{self, OpenOptions};
use craft_media::mpegts;
use filmcraft_media::reader::{FileReader, SharedReader};

use crate::TranscodeError;
use crate::avi;
use crate::coded_words::{Unpacked, Words};
use crate::near_units::NearUnits;
use crate::placed_sound::{FrameLength, close_runs};

/// How many pieces (samples, packets) of a stream are looked at for its first frame.
const TRIED: usize = 16;
/// The bytes of a sound file read at a time.
pub(crate) const CHUNK: usize = 1 << 20;
/// The 90 kHz clock's ticks in a second.
pub(crate) const SECOND: i64 = 90_000;
/// M6.1119: how long before the start (90 kHz: a millisecond) a frame may begin that is played from the start on: many files
/// round their times to milliseconds.
const EARLY: i64 = 90;
/// The most silent frames written in a row: more than a day of them.
const MOST_SILENT: i64 = 10_000_000;

/// A kind of sound that a disc carries as it is. A value of it finds the frames of one stream.
pub(crate) trait Coding: Default {
    /// What the frames of a stream that goes on a disc have in common.
    type Form: Copy + PartialEq;
    /// What people call it.
    const NAME: &'static str;

    /// The whole frames there are so far in the pieces of the stream, of which `piece` is the next one: the first that
    /// starts in it has its time.
    fn take(&mut self, piece: &[u8], time: Option<i64>) -> Vec<(Option<i64>, Vec<u8>)>;
    /// What `frame` says of itself.
    fn form(frame: &[u8]) -> Option<Self::Form>;
    /// How long frames of `form` are.
    fn length(form: Self::Form) -> FrameLength;
    /// A frame of silence of the form of `frame`.
    fn silent(frame: &[u8]) -> Option<Vec<u8>>;
    /// The sound stream `stream`, as DiscCraft numbers a file's, of the file at `path`.
    fn opened(path: &Path, stream: usize) -> Option<Stream>;
}

/// A stream of such sound in its file.
pub(crate) struct Stream {
    /// How many pieces it has.
    pub(crate) count: usize,
    /// When each is heard (90 kHz from the file's start); `None`: after the one before.
    pub(crate) times: Vec<Option<i64>>,
    /// When the first one is, if it names no time.
    pub(crate) starts: i64,
    /// The first one that is heard (an edit list hides those before it).
    pub(crate) heard: usize,
    pub(crate) pieces: Pieces,
}

/// Where the pieces of a stream are.
pub(crate) enum Pieces {
    /// A file of it, or the part of a WAV that is one (M6.1073), read in chunks.
    Raw {
        file: File,
        start: u64,
        end: u64,
        /// How its bits stand, when it is not the plain stream.
        words: Option<Words>,
    },
    /// The samples of an MKV or an MP4 file, each behind the same bytes some Matroska files leave out.
    Samples {
        file: File,
        places: Vec<(u64, u32)>,
        prefix: Vec<u8>,
    },
    /// The units of a stream of a transport or program stream.
    Units {
        source: Box<ReadSeekSource<File>>,
        file: Arc<mpegts::File>,
        stream: usize,
    },
}

/// Puts up to `size` bytes of `file` from `at` on behind those of `bytes`.
fn append(file: &mut File, at: u64, size: u64, bytes: &mut Vec<u8>) -> io::Result<()> {
    let _ = file.seek(SeekFrom::Start(at))?;
    let _ = file.take(size).read_to_end(bytes)?;
    Ok(())
}

impl Stream {
    /// Reads the pieces that `wanted` names by their numbers, in order, and gives each to `take`, until it says to stop.
    pub(crate) fn read(
        &mut self,
        mut wanted: impl Iterator<Item = usize>,
        mut take: impl FnMut(usize, &[u8]) -> io::Result<bool>,
    ) -> io::Result<()> {
        let mut bytes = Vec::new();
        match &mut self.pieces {
            Pieces::Raw {
                file,
                start,
                end,
                words,
            } => {
                let mut unpacked = words.map(Unpacked::new);
                let mut own = Vec::new();
                for piece in wanted {
                    let at = (piece as u64).saturating_mul(CHUNK as u64);
                    let at = at.saturating_add(*start);
                    let size = end.saturating_sub(at).min(CHUNK as u64);
                    bytes.clear();
                    append(file, at, size, &mut bytes)?;
                    if let Some(unpacked) = &mut unpacked {
                        own.clear();
                        unpacked.take(&bytes, at.saturating_add(size) >= *end, &mut own);
                        std::mem::swap(&mut bytes, &mut own);
                    }
                    if !take(piece, &bytes)? {
                        break;
                    }
                }
            }
            Pieces::Samples {
                file,
                places,
                prefix,
            } => {
                for piece in wanted {
                    let Some(&(at, size)) = places.get(piece) else {
                        break;
                    };
                    bytes.clear();
                    bytes.extend_from_slice(prefix);
                    append(file, at, u64::from(size), &mut bytes)?;
                    if !take(piece, &bytes)? {
                        break;
                    }
                }
            }
            Pieces::Units {
                source,
                file,
                stream,
            } => {
                let mut units = NearUnits::new(&**source, file, *stream);
                // (A unit that cannot be read leaves a gap, as a lost packet does.)
                while let Some(piece) = wanted.next()
                    && take(piece, &units.read(piece).unwrap_or_default())?
                {}
            }
        }
        Ok(())
    }

    /// Its first frame.
    pub(crate) fn first_frame<C: Coding>(&mut self) -> Option<Vec<u8>> {
        let mut frames = C::default();
        let mut first = None;
        let looked = self.heard..self.count.min(self.heard.saturating_add(TRIED));
        self.read(looked, |_, bytes| {
            first = frames.take(bytes, None).into_iter().next();
            Ok(first.is_none())
        })
        .ok()?;
        first.map(|(_, frame)| frame)
    }
}

/// Nanoseconds in the 90 kHz clock's ticks (the nearest one).
fn in_90k(ns: i64) -> i64 {
    let ticks = (i128::from(ns) * 9 + 50_000).div_euclid(100_000);
    i64::try_from(ticks).unwrap_or(i64::MAX)
}

/// The sound streams of the MP4 or QuickTime file at `path`, in its order: `None` for those of which the first sample is not
/// what `is_it` takes. (What its description says of them is not always right.)
pub(crate) fn in_mp4(path: &Path, is_it: fn(&[u8]) -> bool) -> Option<Vec<Option<Stream>>> {
    use crate::file_start::{mp4_ns, of_mp4, track_start};
    let source = ReadSeekSource::new(File::open(path).ok()?).ok()?;
    let file = isobmff::open(&source).ok()?;
    let sounds = file
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| track.kind == isobmff::TrackKind::Audio);
    let video = file
        .track_of_kind(isobmff::TrackKind::Video)
        .or_else(|| sounds.clone().next().map(|(number, _)| number))?;
    let start = of_mp4(&file, video)?;
    let streams = sounds.map(|(number, track)| {
        let first = file.read_sample(&source, number, 0).ok()?;
        if !is_it(&first) {
            return None;
        }
        let shown = track_start(track)?.checked_sub(track.edit_offset)?;
        let heard = track
            .samples
            .iter()
            .position(|sample| sample.pts.saturating_add(i64::from(sample.duration)) > shown)?;
        let time = |pts: i64| {
            let ns = mp4_ns(pts.checked_add(track.edit_offset)?, track.timescale)?;
            Some(in_90k(ns.checked_sub(start)?))
        };
        let samples = track.samples.iter();
        Some(Stream {
            count: track.samples.len(),
            times: samples.clone().map(|sample| time(sample.pts)).collect(),
            starts: 0,
            heard,
            pieces: Pieces::Samples {
                file: File::open(path).ok()?,
                places: samples.map(|sample| (sample.offset, sample.size)).collect(),
                prefix: Vec::new(),
            },
        })
    });
    Some(streams.collect())
}

/// [`in_mp4`] of a Matroska file, of which `is_it` takes the name of their coding.
pub(crate) fn in_matroska(path: &Path, is_it: fn(&str) -> bool) -> Option<Vec<Option<Stream>>> {
    use crate::file_start::{matroska_ns, of_matroska};
    let options = OpenOptions {
        index: true,
        verify_crc: false,
        index_limit: None,
    };
    let source = ReadSeekSource::new(File::open(path).ok()?).ok()?;
    let file = matroska::open_with(source, &options).ok()?;
    let video = file
        .track_of_kind(matroska::TrackKind::Video)
        .or_else(|| file.track_of_kind(matroska::TrackKind::Audio))?;
    let start = of_matroska(&file, video)?;
    let sounds = file
        .tracks
        .iter()
        .filter(|track| track.kind == matroska::TrackKind::Audio);
    let streams = sounds.map(|track| {
        if !is_it(&track.codec_id) || !track.frames_readable() {
            return None;
        }
        // M6.1119: a block's time is when the sound is heard that comes out of the decoder behind what it needs first (the
        // CodecDelay), and a disc's player plays that too: the frame starts as much before it. (The reader takes the delay
        // off in units of the file's clock, to the nearest one; the frames of one block have its time.)
        let delay = i64::try_from(track.codec_delay_ns).ok()?;
        let unit = matroska_ns(1, track.timebase)?.max(1);
        let units = delay.checked_add(unit / 2)?.checked_div(unit)?;
        let time = |sample: &matroska::Sample| {
            let alone = sample.lace == 0;
            let block = alone.then(|| sample.pts.checked_add(units))??;
            let heard = matroska_ns(block, track.timebase)?.checked_sub(start)?;
            Some(in_90k(heard.checked_sub(delay)?))
        };
        let samples = track.samples.iter();
        Some(Stream {
            count: track.samples.len(),
            times: samples.clone().map(time).collect(),
            starts: 0,
            heard: 0,
            pieces: Pieces::Samples {
                file: File::open(path).ok()?,
                places: samples.map(|sample| (sample.offset, sample.size)).collect(),
                prefix: track.stripped_header().unwrap_or_default().to_vec(),
            },
        })
    });
    Some(streams.collect())
}

/// [`in_mp4`] of an AVI, of whose sound `is_it` takes the format tag (`wFormatTag`); `None` when it is no AVI. Its bytes go
/// on from chunk to chunk, and nothing says when each is heard: they follow each other from the file's start.
pub(crate) fn in_avi(path: &Path, is_it: fn(u16) -> bool) -> Option<Vec<Option<Stream>>> {
    let reader: SharedReader = Arc::new(FileReader::open(path).ok()?);
    let avi = avi::read_avi(&reader)?;
    let sounds = avi.streams.iter().enumerate();
    let sounds = sounds.filter(|(_, stream)| &stream.kind == b"auds");
    let streams = sounds.map(|(number, stream)| {
        let format = avi::read(&reader, stream.format.0, stream.format.1.min(26) as usize)?;
        let word = |at: usize| {
            let word = format.get(at..)?.first_chunk()?;
            Some(u16::from_le_bytes(*word))
        };
        // (WAVE_FORMAT_EXTENSIBLE: the tag is the start of its sub-format.)
        let tag = word(0).map(|tag| if tag == 0xFFFE { word(24) } else { Some(tag) })??;
        // (One that starts later is left to the media reader.)
        if !is_it(tag) || stream.start != 0 {
            return None;
        }
        let places = avi.chunks(&reader, number);
        Some(Stream {
            count: places.len(),
            times: Vec::new(),
            starts: 0,
            heard: 0,
            pieces: Pieces::Samples {
                file: File::open(path).ok()?,
                places,
                prefix: Vec::new(),
            },
        })
    });
    Some(streams.collect())
}

/// The stream `stream` of the index `file` of the transport or program stream at `path`.
pub(crate) fn in_stream(path: &Path, file: &Arc<mpegts::File>, stream: usize) -> Option<Stream> {
    let units = &file.streams.get(stream)?.units;
    let start = crate::leading::video_start_90k(file)
        .or_else(|| units.iter().find_map(|unit| unit.pts))
        .unwrap_or(0);
    let time = |unit: &mpegts::Unit| unit.pts?.checked_sub(start);
    Some(Stream {
        count: units.len(),
        times: units.iter().map(time).collect(),
        starts: 0,
        heard: 0,
        pieces: Pieces::Units {
            source: Box::new(ReadSeekSource::new(File::open(path).ok()?).ok()?),
            file: Arc::clone(file),
            stream,
        },
    })
}

/// When sound that its file has at a time (90 kHz from the file's start) is heard; `None`: not at all.
pub type SoundMoved<'a> = &'a dyn Fn(i64) -> Option<i64>;

/// A part of a file's sound that goes on a disc as it is, and where it goes (90 kHz).
#[derive(Clone, Copy)]
pub struct SoundClip<'a> {
    /// The file.
    pub path: &'a Path,
    /// The number of its sound stream.
    pub stream: usize,
    /// Where the part starts in what is written.
    pub at: i64,
    /// Where it starts in the file.
    pub from: i64,
    /// Where it ends there; `None`: with the sound.
    pub to: Option<i64>,
    /// M6.1070: when its sound is heard that is moved with the pictures beside it; `from` and `to` are of the moved sound.
    pub moved: Option<SoundMoved<'a>>,
}

/// A frame taken out: where it goes, and where it is in the file the frames were taken out into.
struct Taken {
    at: i64,
    place: u64,
    bytes: usize,
}

/// The frames of `clip` that are heard, written to `out` (which has `written` bytes) one after another.
fn take_out<C: Coding>(
    clip: &SoundClip<'_>,
    form: C::Form,
    out: &mut impl Write,
    written: &mut u64,
) -> Result<Vec<Taken>, TranscodeError> {
    let fail =
        |message: &str| TranscodeError::Decode(format!("{}: {message}", clip.path.display()));
    let mut stream = C::opened(clip.path, clip.stream)
        .ok_or_else(|| fail(&format!("its {} sound cannot be read", C::NAME)))?;
    // Pieces far from the part are not read.
    let near = clip.from.saturating_sub(2 * SECOND)
        ..clip.to.map_or(i64::MAX, |to| to.saturating_add(2 * SECOND));
    let times = std::mem::take(&mut stream.times);
    let placed = |time: i64| clip.moved.map_or(Some(time), |moved| moved(time));
    let mut last = None;
    let is_near: Vec<bool> = times
        .iter()
        .map(|time| {
            last = time.and_then(placed).or(last);
            last.is_none_or(|time| near.contains(&time))
        })
        .collect();
    let wanted = |piece: &usize| is_near.get(*piece).copied().unwrap_or(true);
    let mut frames = C::default();
    let mut heard: Vec<Option<i64>> = Vec::new();
    let mut places: Vec<(u64, usize)> = Vec::new();
    let mut other_form = false;
    let pieces = (stream.heard..stream.count).filter(wanted);
    stream
        .read(pieces, |piece, bytes| {
            let time = times.get(piece).copied().flatten();
            for (time, frame) in frames.take(bytes, time) {
                if C::form(&frame) != Some(form) {
                    other_form = true;
                    return Ok(false);
                }
                out.write_all(&frame)?;
                heard.push(time);
                places.push((*written, frame.len()));
                *written = written.saturating_add(frame.len() as u64);
            }
            Ok(true)
        })
        .map_err(|error| crate::io_error(clip.path, error))?;
    if other_form {
        return Err(fail(&format!(
            "its {} sound changes its channels or its sampling frequency on the way, which a disc cannot carry",
            C::NAME
        )));
    }
    // (A file of nothing else says no times: its frames follow each other from its start on.)
    if let Some(first) = heard.first_mut() {
        let _ = first.get_or_insert(stream.starts);
    }
    let length = C::length(form);
    let runs = close_runs(&heard, length);
    let mut taken = Vec::with_capacity(places.len());
    for (number, (place, bytes)) in (0_u64..).zip(places) {
        let run = runs.partition_point(|run| run.frame <= number);
        let Some(run) = run.checked_sub(1).and_then(|run| runs.get(run)) else {
            continue;
        };
        let since = i64::try_from(number.saturating_sub(run.frame)).unwrap_or(i64::MAX);
        let Some(time) = placed(run.at.saturating_add(length.ticks(since))) else {
            continue;
        };
        // A frame is in the part that has its middle.
        let middle = time.saturating_add(length.ticks(1) / 2);
        let at = clip.at.saturating_add(time.saturating_sub(clip.from));
        if at >= -EARLY && middle >= clip.from && clip.to.is_none_or(|to| middle < to) {
            taken.push(Taken { at, place, bytes });
        }
    }
    Ok(taken)
}

/// Writes the parts `clips` (in the order they go) of sound whose frames are of `form` into the file `out`, as frames one
/// after another with no gap: silent frames where there is no sound, and a frame left out where the one before it still
/// plays, so that each is heard within half a frame of its time, and exactly at it when they are all of one clip. The answer
/// is how long after 0 the first frame starts (90 kHz; less than a frame).
pub(crate) fn write<C: Coding>(
    clips: &[SoundClip<'_>],
    form: C::Form,
    out: &Path,
) -> Result<i64, TranscodeError> {
    // The frames are taken out first, and put where they go from there.
    let aside = Aside::new(out);
    let failed = |error: io::Error| crate::io_error(&aside.0, error);
    let mut writer = BufWriter::with_capacity(CHUNK, File::create(&aside.0).map_err(failed)?);
    let mut written = 0u64;
    let mut taken: Vec<Taken> = Vec::new();
    for (number, clip) in clips.iter().enumerate() {
        let next = clips.get(number.saturating_add(1)).map(|clip| clip.at);
        let frames = take_out::<C>(clip, form, &mut writer, &mut written)?.into_iter();
        // Each ends where the next one starts.
        let half = C::length(form).ticks(1) / 2;
        let is_before =
            |frame: &Taken| next.is_none_or(|next| frame.at.saturating_add(half) < next);
        taken.extend(frames.filter(is_before));
    }
    writer.flush().map_err(failed)?;
    drop(writer);

    let frames = File::open(&aside.0).map_err(failed)?;
    let failed = |error: io::Error| crate::io_error(out, error);
    let mut writer = BufWriter::with_capacity(CHUNK, File::create(out).map_err(failed)?);
    let silent = || {
        let clip = clips.first()?;
        C::silent(&C::opened(clip.path, clip.stream)?.first_frame::<C>()?)
    };
    let length = C::length(form);
    let delay = laid(&taken, (length, C::NAME), frames, &mut writer, silent).map_err(failed)?;
    writer.flush().map_err(failed)?;
    Ok(delay)
}

/// The file the frames are taken out into, which goes when it is done with.
struct Aside(PathBuf);

impl Aside {
    fn new(out: &Path) -> Self {
        let mut name = out.file_name().unwrap_or_default().to_os_string();
        name.push(".frames");
        Self(disccraft_project::part_of(&out.with_file_name(name)))
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// How much later (90 kHz; negative: earlier) than its time the first of the frames `taken` starts, so that all of them, which
/// follow it each a whole number of frames of `frame` behind, are near their times: the sum of the squares is the least.
/// M6.1119: the first one was put exactly at its time, and the sound of the clips behind it was up to half a frame off.
fn nearest_start(taken: &[Taken], frame: i64) -> i64 {
    /// The parts of a frame that are told apart.
    const PARTS: i64 = 64;
    let Some(first) = taken.first() else {
        return 0;
    };
    let half = (frame - 1) / 2;
    // The distance to the nearest place.
    let wrapped = |off: i64| off.saturating_add(half).rem_euclid(frame) - half;
    let off = |taken: &Taken| wrapped(taken.at.saturating_sub(first.at));
    let mut counts = std::collections::BTreeMap::<i64, i128>::new();
    for taken in taken {
        let part = off(taken).saturating_mul(PARTS).div_euclid(frame);
        *counts.entry(part).or_default() += 1;
    }
    let place = |part: i64| part.saturating_mul(frame).div_euclid(PARTS);
    let cost = |start: i64| -> i128 {
        let squares = counts.iter().map(|(part, count)| {
            let off = i128::from(wrapped(place(*part).saturating_sub(start)));
            count * off * off
        });
        squares.sum()
    };
    let parts = -PARTS / 2..PARTS / 2;
    let Some(near) = parts
        .map(place)
        .min_by_key(|start| (cost(*start), start.saturating_abs()))
    else {
        return 0;
    };
    // And where exactly: in the middle of them all.
    let rest = taken
        .iter()
        .map(|taken| i128::from(wrapped(off(taken).saturating_sub(near))));
    let count = i128::try_from(taken.len()).unwrap_or(i128::MAX).max(1);
    let rest = i64::try_from(rest.sum::<i128>().div_euclid(count)).unwrap_or(0);
    // (Nothing is heard before the title starts.)
    let start = near.saturating_add(rest).clamp(-half, half);
    start.max(first.at.saturating_neg())
}

/// Writes the frames `taken`, which are in `file` and of `length` (of what people call `name`), to `out`, each at its time,
/// with the frame `silent` makes where there is none. Gives the time of the first.
fn laid(
    taken: &[Taken],
    (length, name): (FrameLength, &'static str),
    file: File,
    out: &mut impl Write,
    silent: impl FnOnce() -> Option<Vec<u8>>,
) -> io::Result<i64> {
    let frame = length.ticks(1).max(1);
    let mut silence = Silence {
        make: Some(silent),
        frame: Vec::new(),
        name,
    };
    let Some(first) = taken.first() else {
        // Nothing is heard there: the track is there all the same.
        silence.write(1, out)?;
        return Ok(0);
    };
    let begin = first.at.saturating_add(nearest_start(taken, frame)).max(0);
    let mut count = begin / frame;
    let start = begin.saturating_sub(length.ticks(count));
    silence.write(count, out)?;
    let mut reader = BufReader::with_capacity(CHUNK, file);
    let mut at = 0u64;
    let mut bytes = Vec::new();
    for taken in taken {
        let expected = start.saturating_add(length.ticks(count));
        let gap = taken.at.saturating_sub(expected);
        let missing = gap.saturating_add((frame - 1) / 2).div_euclid(frame);
        if missing < 0 {
            continue;
        }
        silence.write(missing, out)?;
        if taken.place != at {
            let _ = reader.seek(SeekFrom::Start(taken.place))?;
        }
        bytes.resize(taken.bytes, 0);
        reader.read_exact(&mut bytes)?;
        at = taken.place.saturating_add(taken.bytes as u64);
        out.write_all(&bytes)?;
        count = count.saturating_add(missing).saturating_add(1);
    }
    Ok(start)
}

/// A frame of silence, made when there is need of one.
struct Silence<M> {
    make: Option<M>,
    frame: Vec<u8>,
    /// What people call the sound.
    name: &'static str,
}

impl<M: FnOnce() -> Option<Vec<u8>>> Silence<M> {
    fn write(&mut self, count: i64, out: &mut impl Write) -> io::Result<()> {
        if count <= 0 {
            return Ok(());
        }
        let refuse = |message: String| io::Error::new(io::ErrorKind::Unsupported, message);
        if count > MOST_SILENT {
            return Err(refuse(format!(
                "{} sound that starts more than a day in",
                self.name
            )));
        }
        if let Some(make) = self.make.take() {
            self.frame = make().unwrap_or_default();
        }
        if self.frame.is_empty() {
            return Err(refuse(format!(
                "silence cannot be written in the form of this {} sound (its channels are not laid out as usual)",
                self.name
            )));
        }
        (0..count).try_for_each(|_| out.write_all(&self.frame))
    }
}
