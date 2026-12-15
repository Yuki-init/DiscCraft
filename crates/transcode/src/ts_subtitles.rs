//! M6.1125: the subtitles of a television recording or a Blu-ray's clip (a transport stream) that can be taken out, as
//! [`crate::embedded_subtitles`] gives them.
//!
//! What subtitles a programme has is in its map table, in the descriptors of each stream. Their packets come with the same
//! clock as the picture; a subtitle's time is counted from where the video starts, as the sound's is ([`crate::leading`]).
//!
//! - A Blu-ray's clip (M6.1128): its pictures (PGS) have a stream type of their own.
//! - DVB: ETSI EN 300 468 V1.16.1, 6.2.41: the subtitling descriptor, Table 99: for each language the two pages that hold
//!   its subtitles.
//! - Teletext (M6.1127): 6.2.43 there: the teletext descriptor, Tables 101 and 102: each page's language and kind. Only the
//!   pages that are subtitles count: nearly every European programme has others. Many broadcasters name only the first page
//!   of their teletext: the pages that are subtitles then say so themselves, each time they are sent.
//! - Japanese captions (M6.1126): ARIB STD-B10 V4.6-E1, Table 6-32: the data component descriptor, and ARIB STD-B24
//!   V6.4-E1, volume 1 part 3, 9.6.1: the component 0x0008. Broadcasts name the stream whether or not the programme has
//!   captions, and its languages are in the stream itself: so it counts only when it holds a caption, not just the management
//!   data that is sent all the time.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use craft_media::ReadSeekSource;
use craft_media::mpegts::{File, Kind as Media, StreamId, Unit};
use craft_media::source::ByteSource;

use crate::arib_captions::{self, Group, Language};
use crate::captions::{Screen, captions};
use crate::dvb_subtitles::{self, Service};
use crate::embedded_subtitles::{EmbeddedFormat, EmbeddedSubtitle, srt};
use crate::near_units::{Blocks, NearUnits, place_of};
use crate::teletext;
use crate::ts_streams;

/// The stream type of private data in packets with times.
pub(crate) const PRIVATE_PES: u8 = 0x06;
/// A Blu-ray's stream type for subtitles that are pictures (M6.1128).
const BLURAY_PGS: u8 = 0x90;
/// The tag of the language of a stream (ITU-T H.222.0, 2.6.18).
const LANGUAGE: u8 = 0x0A;
/// The tag of DVB's subtitling descriptor.
const DVB_SUBTITLES: u8 = 0x59;
/// The tag of DVB's teletext descriptor, and the kinds of its pages that are subtitles: for all, and for the hard of
/// hearing.
pub(crate) const TELETEXT: u8 = 0x56;
const SUBTITLE_PAGES: [u8; 2] = [0x02, 0x05];
/// The tag of ARIB's data component descriptor, and the component of captions.
const DATA_COMPONENT: u8 = 0xFD;
const CAPTIONS: [u8; 2] = [0x00, 0x08];

/// What a subtitle track of a recording is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pgs,
    Dvb(Service),
    /// Japanese captions: the language of this number.
    Captions(u8),
    Teletext(teletext::Page, teletext::Language),
}

/// A subtitle track of a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Track {
    language: Option<String>,
    kind: Kind,
}

impl Track {
    /// A page of teletext in the language `code`; `None` when its letters are not read.
    fn teletext((code, page): ([u8; 3], teletext::Page)) -> Option<Self> {
        Some(Self {
            language: language_of(&code),
            kind: Kind::Teletext(page, teletext::Language::of(&code)?),
        })
    }
}

/// What a programme's map table says of the subtitles in a stream.
enum Named {
    Track(Track),
    /// Japanese captions: which tracks they are, the stream itself says.
    Captions,
    /// Teletext in this language, whose subtitle pages only the stream itself says.
    Teletext([u8; 3]),
}

/// A recording with subtitles that can be taken out.
pub(crate) struct Recording {
    source: Blocks<ReadSeekSource<std::fs::File>>,
    file: Arc<File>,
    /// How its transport packets are laid out, and the PID of those with its programme's clock.
    layout: (usize, usize),
    clock: Option<u16>,
    /// Each track, and its stream's number.
    tracks: Vec<(Track, usize)>,
}

/// The descriptors of a stream in a programme's map table: the tag and the contents of each.
pub(crate) fn descriptors(mut info: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (&[tag, length], rest) = info.split_first_chunk::<2>()?;
        let (body, behind) = rest.split_at_checked(usize::from(length))?;
        info = behind;
        Some((tag, body))
    })
}

/// A language of a descriptor, as far as it can be shown; `None` for `und` and for none.
pub(crate) fn language_of(code: &[u8]) -> Option<String> {
    let shown: String = code
        .iter()
        .filter(|byte| byte.is_ascii_alphanumeric())
        .map(|byte| char::from(byte.to_ascii_lowercase()))
        .collect();
    (!shown.is_empty() && shown != "und").then_some(shown)
}

/// Whether a programme map table says with the descriptors `info` that a stream of the type `kind` is Japanese captions.
pub(crate) fn is_captions(kind: u8, info: &[u8]) -> bool {
    kind == PRIVATE_PES
        && descriptors(info).any(|(tag, body)| tag == DATA_COMPONENT && body.starts_with(&CAPTIONS))
}

/// The languages that the caption stream `number` (its PID is `pid`) of the recording `path` has captions in. Looked for
/// once.
pub(crate) fn caption_languages(
    path: &Path,
    (source, file): (&impl ByteSource, &File),
    (pid, number): (u16, usize),
) -> Vec<Language> {
    static KNOWN: crate::Answers<u16, Vec<Language>> = crate::Answers::new();
    let look = || Some(languages_in(source, file, number));
    KNOWN.of(path, pid, look).unwrap_or_default()
}

/// [`caption_languages`], looked for.
fn languages_in(source: &impl ByteSource, file: &File, number: usize) -> Vec<Language> {
    /// So many packets have the management data for certain: it comes every few seconds.
    const FIRST: usize = 50;
    /// The most packets that are looked at.
    const MOST: usize = 2_000;
    let units = file
        .streams
        .get(number)
        .map_or(&[][..], |stream| &stream.units);
    // The management data is the same over and over: captions are among the packets of the other sizes.
    let mut same: BTreeMap<u32, usize> = BTreeMap::new();
    for unit in units {
        *same.entry(unit.size).or_default() += 1;
    }
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|at| {
        let size = units.get(*at).map_or(0, |unit| unit.size);
        (*at >= FIRST).then(|| same.get(&size).copied())
    });
    let mut reader = NearUnits::new(source, file, number);
    let mut named: Vec<Language> = Vec::new();
    let mut with_captions: BTreeSet<u8> = BTreeSet::new();
    for at in order.into_iter().take(MOST) {
        let Ok(data) = reader.read(at) else { continue };
        match arib_captions::group(&data) {
            Some(Group::Management { languages, .. }) if named.is_empty() => named = languages,
            Some(Group::Statement { language, .. }) => {
                with_captions.insert(language);
            }
            _ => {}
        }
        let is_there = |language: &Language| with_captions.contains(&language.number);
        if !named.is_empty() && named.iter().all(is_there) {
            break;
        }
    }
    if named.is_empty() {
        let numbers = with_captions.into_iter();
        return numbers.map(Language::unnamed).collect();
    }
    named.retain(|language| with_captions.contains(&language.number));
    named
}

/// The subtitle pages that a teletext descriptor with `body` names: the language of each, and the page.
pub(crate) fn subtitle_pages(body: &[u8]) -> impl Iterator<Item = ([u8; 3], teletext::Page)> {
    let (entries, _) = body.as_chunks::<5>();
    let of_subtitles = entries
        .iter()
        .filter(|[_, _, _, kind, _]| SUBTITLE_PAGES.contains(&(kind >> 3)));
    of_subtitles.map(|[a, b, c, kind, number]| {
        let page = teletext::Page {
            magazine: kind & 7,
            number: *number,
        };
        ([*a, *b, *c], page)
    })
}

/// The subtitle pages that the teletext stream `number` (its PID is `pid`) of the recording `path` has, whose programme
/// names none, only the language `language`: the language of each, and the page. Looked for in parts of it, once.
fn pages_sent(
    path: &Path,
    (source, file): (&impl ByteSource, &File),
    (pid, number): (u16, usize),
    language: [u8; 3],
) -> Vec<([u8; 3], teletext::Page)> {
    /// The parts that are looked at, and the packets of each: about three seconds.
    const PARTS: usize = 20;
    const PACKETS: usize = 75;
    static KNOWN: crate::Answers<u16, Vec<(teletext::Page, u8)>> = crate::Answers::new();
    let look = || {
        let count = file.streams.get(number)?.units.len();
        let step = (count / PARTS).max(PACKETS);
        let mut reader = NearUnits::new(source, file, number);
        // How often each page is sent, and its language.
        let mut sent: BTreeMap<teletext::Page, (usize, u8)> = BTreeMap::new();
        for from in (0..count).step_by(step) {
            for at in from..count.min(from + PACKETS) {
                let Ok(data) = reader.read(at) else { continue };
                for (page, national) in teletext::subtitle_headers(&data) {
                    let known = sent.entry(page).or_default();
                    *known = (known.0 + 1, national);
                }
            }
        }
        // (One that is there once may be a fault.)
        let sent = sent.into_iter().filter(|(_, (times, _))| *times > 1);
        Some(sent.map(|(page, (_, national))| (page, national)).collect())
    };
    let pages = KNOWN.of(path, pid, look).unwrap_or_default().into_iter();
    pages
        .map(|(page, national)| (teletext::Language::of_page(language, national), page))
        .collect()
}

/// What a programme map table says of the subtitles in a stream of the type `kind` with the descriptors `info`.
fn named_in(kind: u8, info: &[u8]) -> Vec<Named> {
    match kind {
        PRIVATE_PES => {}
        BLURAY_PGS => {
            let language = descriptors(info).find(|(tag, _)| *tag == LANGUAGE);
            return vec![Named::Track(Track {
                language: language.and_then(|(_, body)| language_of(body.get(..3)?)),
                kind: Kind::Pgs,
            })];
        }
        _ => return Vec::new(),
    }
    if is_captions(kind, info) {
        return vec![Named::Captions];
    }
    let mut named = Vec::new();
    for (tag, body) in descriptors(info) {
        if tag == DVB_SUBTITLES {
            let (entries, _) = body.as_chunks::<8>();
            let tracks = entries.iter().map(|[a, b, c, _, d, e, f, g]| Track {
                language: language_of(&[*a, *b, *c]),
                kind: Kind::Dvb(Service {
                    composition: u16::from_be_bytes([*d, *e]),
                    ancillary: u16::from_be_bytes([*f, *g]),
                }),
            });
            named.extend(tracks.map(Named::Track));
        }
        if tag == TELETEXT {
            let pages: Vec<_> = subtitle_pages(body).collect();
            if pages.is_empty() {
                let language = body.first_chunk::<3>().copied().unwrap_or_default();
                named.push(Named::Teletext(language));
            }
            let tracks = pages.into_iter().filter_map(Track::teletext);
            named.extend(tracks.map(Named::Track));
        }
    }
    named
}

impl Recording {
    /// The transport stream `path`; `None` when it is none, or has no such subtitles. The whole file is read for its index
    /// ([`crate::ts_index`]) only when its tables name some.
    pub(crate) fn open(path: &Path) -> Option<Self> {
        let head = ts_streams::head_of(path)?;
        let (layout, streams) = ts_streams::programme_map(&head)?;
        let named: Vec<(u16, Vec<Named>)> = streams
            .iter()
            .map(|(kind, pid, info)| (*pid, named_in(*kind, info)))
            .filter(|(_, named)| !named.is_empty())
            .collect();
        if named.is_empty() {
            return None;
        }
        let (source, file) = crate::ts_index::open(path)?;
        let source = Blocks::new(source);
        let mut tracks: Vec<(Track, usize)> = Vec::new();
        for (pid, named) in named {
            let mut known = file.streams.iter();
            let Some(number) = known.position(|stream| stream.id == StreamId::Pid(pid)) else {
                continue;
            };
            let stream = file.streams.get(number);
            if stream.is_none_or(|stream| stream.units.is_empty()) {
                continue;
            }
            for named in named {
                match named {
                    Named::Track(track) => tracks.push((track, number)),
                    Named::Captions => {
                        let languages = caption_languages(path, (&source, &file), (pid, number));
                        let read = languages.into_iter().filter(|language| language.is_8_bit);
                        tracks.extend(read.map(|language| {
                            let track = Track {
                                language: language_of(&language.code),
                                kind: Kind::Captions(language.number),
                            };
                            (track, number)
                        }));
                    }
                    Named::Teletext(language) => {
                        let pages = pages_sent(path, (&source, &file), (pid, number), language);
                        let read = pages.into_iter().filter_map(Track::teletext);
                        tracks.extend(read.map(|track| (track, number)));
                    }
                }
            }
        }
        (!tracks.is_empty()).then_some(Self {
            source,
            file,
            layout,
            clock: ts_streams::clock_pid(&head),
            tracks,
        })
    }

    /// Its subtitle tracks, in the order of its tables.
    pub(crate) fn subtitles(&self) -> Vec<EmbeddedSubtitle> {
        let tracks = self.tracks.iter().enumerate();
        tracks
            .map(|(stream, (track, number))| EmbeddedSubtitle {
                stream,
                format: match track.kind {
                    Kind::Pgs | Kind::Dvb(_) => EmbeddedFormat::Pgs,
                    Kind::Captions(_) | Kind::Teletext(..) => EmbeddedFormat::Text,
                },
                language: track.language.clone(),
                name: String::new(),
                forced: false,
                pid: self
                    .file
                    .streams
                    .get(*number)
                    .and_then(|stream| match stream.id {
                        StreamId::Pid(pid) => Some(pid),
                        _ => None,
                    }),
            })
            .collect()
    }

    /// Subtitle track `stream` as a file: its language, its file's extension and contents (`None`: it shows nothing).
    ///
    /// # Errors
    ///
    /// When there is no such track, or it cannot be written.
    pub(crate) fn take_out(&self, stream: usize) -> Result<TakenOut, String> {
        let (track, number) = self
            .tracks
            .get(stream)
            .ok_or_else(|| format!("no subtitle stream {}", stream + 1))?;
        let packets = self.packets(*number);
        let language = track.language.clone();
        match track.kind {
            Kind::Pgs => {
                let start = crate::leading::video_start_90k(&self.file).unwrap_or(0);
                let part = (start, start.saturating_add(self.length()));
                let clip = (&self.source, &*self.file);
                Ok(TakenOut {
                    language,
                    extension: "sup",
                    content: crate::bd_subtitles::whole(clip, *number, part)?,
                    unknown: 0,
                })
            }
            Kind::Dvb(service) => Ok(TakenOut {
                language,
                extension: "sup",
                content: dvb_subtitles::sup(service, packets).map_err(|error| error.to_string())?,
                unknown: 0,
            }),
            Kind::Captions(number) => {
                let shown = arib_captions::screens(number, packets);
                Ok(TakenOut::text(language, shown, self.length()))
            }
            Kind::Teletext(page, letters) => {
                let shown = teletext::screens(page, letters, packets);
                Ok(TakenOut::text(language, shown, self.length()))
            }
        }
    }

    /// When the video ends (90 kHz from its start); `i64::MAX` without one.
    fn length(&self) -> i64 {
        let video = self.file.find(Media::Video, |_| true);
        let video = video.and_then(|number| self.file.streams.get(number));
        let length = video.and_then(|video| {
            let mut times: Vec<i64> = video.units.iter().filter_map(|unit| unit.pts).collect();
            // The last picture is there as long as one is.
            let step = crate::ts_clock::usual_step(times.clone());
            times.sort_unstable();
            let last = times.last()?.saturating_add(step);
            Some(last.saturating_sub(crate::leading::video_start_90k(&self.file)?))
        });
        length.unwrap_or(i64::MAX)
    }

    /// What the packets of stream `number` hold, each with its time (90 kHz from the video's start). One without a time
    /// goes with the one before it; when none has one, as teletext may come (EN 300 472, annex A), each is shown as it
    /// arrives.
    fn packets(&self, number: usize) -> impl Iterator<Item = (i64, Vec<u8>)> {
        let units: &[Unit] = self
            .file
            .streams
            .get(number)
            .map_or(&[], |stream| &stream.units);
        let first = units.iter().find_map(|unit| unit.pts);
        let start = crate::leading::video_start_90k(&self.file).or(first);
        let mut reader = NearUnits::new(&self.source, &self.file, number);
        let mut time = None;
        // The clock, and for which places in the file it is the next one.
        let mut clock = (0..0, None);
        units.iter().enumerate().filter_map(move |(at, unit)| {
            let start = start?;
            if first.is_some() {
                time = unit.pts.map(|time| time.saturating_sub(start)).or(time);
            } else {
                let place = place_of(&self.file, self.source.len(), number, at)?;
                if !clock.0.contains(&place) {
                    let (behind, found) = self.clock_behind(place);
                    clock = (place..behind.saturating_add(1), found);
                }
                time = clock.1.map(|clock| since(clock, start)).or(time);
            }
            Some((time?, reader.read(at).ok()?))
        })
    }

    /// The first time that the programme's clock tells behind `place` in the file, and where: `None` when it tells none
    /// up to there.
    fn clock_behind(&self, place: u64) -> (u64, Option<i64>) {
        /// The clock comes ten times a second (ITU-T H.222.0, 2.7.2): it is not looked for further than this.
        const FURTHEST: u64 = 2 << 20;
        /// So many packets at a time.
        const PACKETS: u64 = 512;
        let length = self.source.len();
        let Some(pid) = self.clock else {
            return (length, None);
        };
        // `as`: of one or two hundred.
        let (first, size) = (self.layout.0 as u64, self.layout.1 as u64);
        let mut at = first + place.saturating_sub(first) / size * size;
        let end = at.saturating_add(FURTHEST).min(length);
        while at < end {
            let part = (PACKETS * size).min(length - at);
            let mut bytes = vec![0; part as usize];
            if self.source.read_at(at, &mut bytes).is_err() {
                break;
            }
            if let Some((packet, time)) = ts_streams::first_clock(&bytes, (0, self.layout.1), pid) {
                return (at + packet as u64 * size, Some(time));
            }
            at += part;
        }
        (end, None)
    }
}

/// How long after `start` the programme's clock says `clock` (both 90 kHz, the clock's 33 bits); less than nothing when
/// that is before it.
const fn since(clock: i64, start: i64) -> i64 {
    /// It starts again after so many.
    const TURN: i64 = 1 << 33;
    let since = clock.saturating_sub(start).rem_euclid(TURN);
    if since > TURN / 2 {
        since - TURN
    } else {
        since
    }
}

/// M6.1129: the DVB subtitles of a Matroska file (matroska.org, "Subtitles": `S_DVBSUB`) as a `.sup`: `private` has the
/// numbers of their two pages, and each of `blocks` its time and the segments of a PES packet; `None` when they show
/// nothing.
///
/// # Errors
///
/// When it cannot be written.
pub(crate) fn stored_dvb(
    private: &[u8],
    blocks: impl Iterator<Item = (i64, Vec<u8>)>,
) -> Result<Option<Vec<u8>>, String> {
    let Some(&[a, b, c, d]) = private.first_chunk::<4>() else {
        return Ok(None);
    };
    let service = Service {
        composition: u16::from_be_bytes([a, b]),
        ancillary: u16::from_be_bytes([c, d]),
    };
    dvb_subtitles::sup(service, blocks).map_err(|error| error.to_string())
}

/// M6.1129: the Japanese captions of a Matroska file (matroska.org, "Subtitles": `S_ARIBSUB`), each of whose `blocks` is
/// what a PES packet holds, as a `.srt`, and how many characters in it are not known. Of two languages the first one that
/// has captions is taken.
pub(crate) fn stored_captions(blocks: impl Iterator<Item = (i64, Vec<u8>)>) -> (Vec<u8>, usize) {
    let blocks: Vec<(i64, Vec<u8>)> = blocks.collect();
    let language = blocks
        .iter()
        .find_map(|(_, data)| match arib_captions::group(data)? {
            Group::Statement { language, .. } => Some(language),
            Group::Management { .. } => None,
        });
    let shown = arib_captions::screens(language.unwrap_or(0), blocks.into_iter());
    let taken = TakenOut::text(None, shown, i64::MAX);
    (taken.content.unwrap_or_default(), taken.unknown)
}

/// A subtitle track of a recording as a file.
pub(crate) struct TakenOut {
    pub(crate) language: Option<String>,
    pub(crate) extension: &'static str,
    /// `None`: nothing is shown.
    pub(crate) content: Option<Vec<u8>>,
    /// How many of its characters are not known: a mark stands for each.
    pub(crate) unknown: usize,
}

impl TakenOut {
    /// What is on the screen from time to time as a file of text. The video ends at `end` (90 kHz).
    fn text(language: Option<String>, shown: Vec<Screen>, end: i64) -> Self {
        // `as`: no file is so long that a time is not exact.
        let seconds = |time: i64| time as f64 / 90_000.0;
        let (captions, unknown) = captions(shown, end);
        let frames: Vec<(f64, f64, Vec<u8>)> = captions
            .into_iter()
            .map(|caption| {
                let length = seconds(caption.to - caption.from);
                (seconds(caption.from), length, caption.text.into_bytes())
            })
            .collect();
        Self {
            language,
            extension: "srt",
            content: (!frames.is_empty()).then(|| srt(&frames).into_bytes()),
            unknown,
        }
    }
}
