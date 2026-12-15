//! Transport streams of several programmes (M6.1151): a whole channel of digital television recorded at once, or one whose
//! small picture for telephones is sent beside the main one.
//!
//! A title is made of one programme. The media reader takes the first one that has something in it, which may be the
//! telephones' 320 x 180, or the radio. DiscCraft takes the one with the largest picture, of those the first with sound: the
//! file is read as if its table of programmes (ISO/IEC 13818-1 2.4.4.3, the programme association table) listed that one
//! alone ([`OneProgramme`]). Where the first one is taken, as in nearly every file, it is read as it is.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use craft_media::mpegts::{self, File};
use craft_media::source::{ByteSource, ReadSeekSource};
use filmcraft_media::reader::{ByteReader, SharedReader};

use crate::Answers;
use crate::media_cache::FileKey;
use crate::ts_streams::{self, MappedStream};

/// The bytes of a transport packet.
const PACKET: usize = 188;
/// A transport packet's sync byte.
const SYNC: u8 = 0x47;
/// How much of the file is looked through for the first table, more at a time (nearly every file has one programme, and
/// says so in its first packets), and then for the pictures' sizes.
const FOR_THE_TABLE: [u64; 3] = [1 << 16, 1 << 19, ts_streams::HEAD_BYTES];
const FOR_THE_SIZES: [u64; 2] = [ts_streams::HEAD_BYTES, 32 << 20];

/// The programmes of a file that has several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Programmes {
    /// The number of the one that DiscCraft takes.
    number: u16,
    /// Whether another one is listed first.
    is_later: bool,
    /// Whether one before it has a picture or sound: the media reader takes that one.
    is_another: bool,
    /// How many others there are that have a picture or sound of their own.
    pub others: usize,
    /// The size of its picture.
    pub size: (u32, u32),
}

impl Programmes {
    fn told(&self) -> String {
        let (width, height) = self.size;
        let (number, others) = (self.number, self.others);
        let (later, another) = (u8::from(self.is_later), u8::from(self.is_another));
        format!("{number},{later},{another},{others},{width},{height}")
    }

    fn heard(told: &str) -> Option<Self> {
        let numbers: Vec<u32> = told
            .split(',')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        let &[number, later, another, others, width, height] = numbers.as_slice() else {
            return None;
        };
        Some(Self {
            number: u16::try_from(number).ok()?,
            is_later: later == 1,
            is_another: another == 1,
            others: usize::try_from(others).ok()?,
            size: (width, height),
        })
    }
}

/// The programmes of the transport stream at `path` when it has several, and which one is taken. `None` for every other
/// file, and for one whose programmes have no picture. Only its head is read; the answer is remembered.
#[must_use]
pub fn programmes(path: &Path) -> Option<Programmes> {
    of_file(FileKey::of(path), path)
}

/// [`programmes`] of the file `path`, which is `key` now.
fn of_file(key: Option<FileKey>, path: &Path) -> Option<Programmes> {
    static KNOWN: Answers<(), Option<Programmes>> = Answers::new();
    const FACT: &str = "programmes";
    KNOWN
        .of_file(key, (), || {
            if !crate::ts_probe::looks_like_ts(path) {
                return Some(None);
            }
            if let Some(told) = crate::media_cache::fact_of_the_file(FACT, path) {
                return Some(Programmes::heard(&told));
            }
            let found = look(path);
            let told = found.map_or_else(|| "one".to_owned(), |found| found.told());
            crate::media_cache::remember_of_the_file(FACT, path, &told);
            Some(found)
        })
        .flatten()
}

/// The number of the programme that `path` is read by, when it is not the first one listed.
fn taken(path: &Path) -> Option<u16> {
    let found = programmes(path).filter(|found| found.is_later)?;
    Some(found.number)
}

/// Whether `path` is a transport stream of several programmes of which DiscCraft took another one before M6.1151, the first
/// with anything in it: what was made of it is made again.
#[must_use]
pub fn was_another_programme(path: &Path) -> bool {
    programmes(path).is_some_and(|found| found.is_another)
}

/// [`was_another_programme`] of the file `path`, which is `key` now.
pub(crate) fn was_another(key: &FileKey, path: &Path) -> bool {
    of_file(Some(key.clone()), path).is_some_and(|found| found.is_another)
}

/// The first `length` bytes of the file `path` with the packets of the programme that is taken alone.
pub(crate) fn head_of(path: &Path, length: u64) -> Option<Vec<u8>> {
    let mut head = read_head(path, length)?;
    if let Some(number) = taken(path) {
        leave_alone(&mut head, number);
    }
    Some(head)
}

/// The index of the transport or program stream `path`, read through `source`, with the programme that is taken.
pub(crate) fn index_of(path: &Path, source: &ReadSeekSource<std::fs::File>) -> Option<File> {
    let index = match taken(path) {
        Some(number) => mpegts::open(&OneProgramme {
            file: source,
            number,
        }),
        None => mpegts::open(source),
    };
    index.ok()
}

/// `reader` of the file `path`, as the file of the programme that is taken.
pub(crate) fn of_one(path: &Path, reader: SharedReader) -> SharedReader {
    match taken(path) {
        Some(number) => std::sync::Arc::new(OneProgramme {
            file: reader,
            number,
        }),
        None => reader,
    }
}

/// A transport stream as if its tables of programmes listed the one with this number alone.
pub(crate) struct OneProgramme<F> {
    file: F,
    number: u16,
}

impl ByteReader for OneProgramme<SharedReader> {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let read = |at: u64, into: &mut [u8]| self.file.read_at(at, into);
        read_alone(read, (self.file.len(), self.number), offset, buf)
    }
}

impl<F: ByteSource> ByteSource for OneProgramme<&F> {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let read = |at: u64, into: &mut [u8]| self.file.read_at(at, into);
        read_alone(read, (self.file.len(), self.number), offset, buf)
    }
}

/// Fills `buf` with what a file of `length` bytes has from `offset` on, `read` from it, its tables changed to list programme
/// `number` alone.
fn read_alone<E>(
    read: impl Fn(u64, &mut [u8]) -> Result<(), E>,
    (length, number): (u64, u16),
    offset: u64,
    buf: &mut [u8],
) -> Result<(), E> {
    // (A packet may start before what is asked for, and end after it.)
    const BESIDE: usize = PACKET - 1;
    let before = usize::try_from(offset).map_or(BESIDE, |offset| offset.min(BESIDE));
    let start = offset.saturating_sub(u64::try_from(before).unwrap_or(0));
    let asked = before.saturating_add(buf.len());
    let end = u64::try_from(asked).map_or(length, |asked| start.saturating_add(asked));
    let after = usize::try_from(length.saturating_sub(end)).map_or(BESIDE, |left| left.min(BESIDE));
    if end > length {
        // (Past the end: the file's own answer.)
        return read(offset, buf);
    }
    let mut bytes = vec![0; asked.saturating_add(after)];
    read(start, &mut bytes)?;
    list_alone(&mut bytes, number);
    if start == 0 {
        mark(&mut bytes);
    }
    if let Some(bytes) = bytes.get(before..asked) {
        buf.copy_from_slice(bytes);
    }
    Ok(())
}

/// Makes the start of the file another one than its own: the media reader keeps its index of a file by its length and
/// the bytes at its ends, and may hold that of the programme it took before. (The first packet says that it has priority
/// over others of its stream, or not: 2.4.3.2. No reader minds.)
fn mark(head: &mut [u8]) {
    let first = ts_streams::packet_layout(head).map(|(first, _)| first);
    if let Some(flags) = first.and_then(|first| head.get_mut(first + 1)) {
        *flags ^= 0x20;
    }
}

/// Changes every table of programmes in `bytes` (of a transport stream, from anywhere on) that lists `number` to one that
/// lists nothing else.
fn list_alone(bytes: &mut [u8], number: u16) {
    let mut at = 0;
    let next = |rest: &[u8]| rest.iter().position(|byte| *byte == SYNC);
    // (Packets are looked for at every byte: in a damaged file they are not all as far from its start as they should be.)
    while let Some(found) = bytes.get(at..).and_then(next) {
        at = at.saturating_add(found);
        let Some(packet) = bytes
            .get_mut(at..)
            .and_then(<[u8]>::first_chunk_mut::<PACKET>)
        else {
            break;
        };
        let is_table = matches!(packet, [_, flags, 0, ..] if *flags & 0x1F == 0);
        let is_changed = is_table && list_in_packet(packet, number).is_some();
        at = at.saturating_add(if is_changed { PACKET } else { 1 });
    }
}

/// [`list_alone`] for one packet; `None` when it has no such table.
fn list_in_packet(packet: &mut [u8; PACKET], number: u16) -> Option<()> {
    /// The bytes of a section before its programmes, and a programme's.
    const BEFORE: usize = 8;
    const ONE: usize = 4;
    let start = {
        let (_, payload) = ts_streams::payload(packet)?;
        let pointer = usize::from(*payload.first()?);
        PACKET.checked_sub(payload.len())? + 1 + pointer
    };
    if packet.get(1)? & 0x40 == 0 {
        return None;
    }
    let section = packet.get_mut(start..)?;
    let &[0x00, high, low, ..] = &*section else {
        return None;
    };
    let length = 3 + usize::from(u16::from_be_bytes([high, low]) & 0x0FFF);
    let section = section.get_mut(..length)?;
    // (With its CRC a section's is 0: no other bytes pass for a table.)
    if disccraft_m2tsmux::crc32_mpeg(section) != 0 {
        return None;
    }
    let entries = section.get(BEFORE..length.checked_sub(4)?)?;
    let entries = entries.as_chunks::<ONE>().0.iter();
    let taken = *entries
        .clone()
        .find(|[a, b, ..]| u16::from_be_bytes([*a, *b]) == number)?;
    let whole = BEFORE + ONE + 4;
    let [_, high, low, ..] = section else {
        return None;
    };
    *high &= 0xF0;
    *low = u8::try_from(whole - 3).ok()?;
    section
        .get_mut(BEFORE..BEFORE + ONE)?
        .copy_from_slice(&taken);
    let crc = disccraft_m2tsmux::crc32_mpeg(section.get(..BEFORE + ONE)?);
    section
        .get_mut(BEFORE + ONE..whole)?
        .copy_from_slice(&crc.to_be_bytes());
    section.get_mut(whole..)?.fill(0xFF);
    Some(())
}

/// The first `length` bytes of the file `path`.
fn read_head(path: &Path, length: u64) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    let _ = file.take(length).read_to_end(&mut head).ok()?;
    Some(head)
}

/// Leaves the packets of programme `number` alone in the `head` of a file: those of the others' streams say nothing.
fn leave_alone(head: &mut [u8], number: u16) {
    let Some((first, size)) = ts_streams::packet_layout(head) else {
        return;
    };
    let pids = |streams: &[MappedStream]| -> Vec<u16> { streams.iter().map(|one| one.1).collect() };
    let (mut own, mut others) = (HashSet::new(), HashSet::new());
    for (programme, streams) in ts_streams::all_programmes(head).unwrap_or_default() {
        let of = if programme == number {
            &mut own
        } else {
            &mut others
        };
        of.extend(pids(&streams));
    }
    list_alone(head, number);
    let packets = head.get_mut(first..).unwrap_or_default();
    for packet in packets.chunks_mut(size) {
        let [_, b1, b2, b3, rest @ ..] = packet else {
            continue;
        };
        let pid = (u16::from(*b1 & 0x1F) << 8) | u16::from(*b2);
        if others.contains(&pid) && !own.contains(&pid) {
            // (A null packet: 2.4.1.)
            (*b1, *b2, *b3) = (0x1F, 0xFF, 0x10);
            rest.fill(0xFF);
        }
    }
}

/// What a programme has.
struct Found {
    number: u16,
    /// Its streams of pictures and sound that there are packets of.
    pids: Vec<u16>,
    has_video: bool,
    has_sound: bool,
    /// The size of its picture, when it can be read (it cannot where it is scrambled).
    size: Option<(u32, u32)>,
}

/// [`programmes`] of a transport stream, looked up in its head.
fn look(path: &Path) -> Option<Programmes> {
    let listed = FOR_THE_TABLE.into_iter().find_map(|length| {
        let head = read_head(path, length)?;
        ts_streams::programme_table(&head).map(|(_, listed)| listed)
    })?;
    if listed.len() < 2 {
        return None;
    }
    let mut found = Vec::new();
    for length in FOR_THE_SIZES {
        let head = read_head(path, length)?;
        found = all(&head);
        let is_whole = u64::try_from(head.len()).is_ok_and(|read| read < length);
        let is_known = |one: &Found| !one.has_video || one.size.is_some();
        if is_whole || found.iter().all(is_known) {
            break;
        }
    }
    let is_first = |number: Option<u16>, taken: &Found| number == Some(taken.number);
    let area = |one: &Found| {
        let (width, height) = one.size.unwrap_or_default();
        u64::from(width) * u64::from(height)
    };
    // (The last one of those that are alike is the greatest: the first in the table.)
    let taken = found
        .iter()
        .rev()
        .filter(|one| one.has_video)
        .max_by_key(|one| (area(one), one.has_sound))?;
    let is_another = |one: &&Found| one.pids.iter().any(|pid| !taken.pids.contains(pid));
    let others = found.iter().filter(is_another).count();
    (others > 0).then(|| Programmes {
        number: taken.number,
        is_later: !is_first(listed.first().map(|one| one.0), taken),
        is_another: !is_first(found.first().map(|one| one.number), taken),
        others,
        size: taken.size.unwrap_or_default(),
    })
}

/// The programmes in the head of a file that have pictures or sound, in the order of its table.
fn all(head: &[u8]) -> Vec<Found> {
    let (Some(layout), Some(programmes)) = (
        ts_streams::packet_layout(head),
        ts_streams::all_programmes(head),
    ) else {
        return Vec::new();
    };
    let is_sound = |(kind, _, descriptors): &MappedStream| {
        crate::sound_alone::is_sound_stream(*kind, descriptors)
    };
    let is_video = |(kind, ..): &MappedStream| crate::sound_alone::is_video(*kind);
    // Which streams there are packets of, and what those of pictures hold.
    let mut held: HashMap<u16, Vec<u8>> = HashMap::new();
    let mut pictures: HashSet<u16> = HashSet::new();
    for stream in programmes.iter().flat_map(|(_, streams)| streams) {
        if is_video(stream) {
            let _ = pictures.insert(stream.1);
        }
    }
    for packet in ts_streams::packets(head, layout) {
        let Some((pid, mut payload)) = ts_streams::payload(packet) else {
            continue;
        };
        let of = held.entry(pid).or_default();
        if !pictures.contains(&pid) {
            continue;
        }
        if packet.get(1).is_some_and(|flags| flags & 0x40 != 0) {
            payload = ts_streams::pes_payload(payload).unwrap_or_default();
        }
        of.extend_from_slice(payload);
    }
    let mut found = Vec::new();
    for (number, streams) in programmes {
        let there = |stream: &&MappedStream| held.contains_key(&stream.1);
        let video = streams.iter().filter(there).find(|one| is_video(one));
        let has_sound = streams.iter().filter(there).any(is_sound);
        if video.is_none() && !has_sound {
            continue;
        }
        let of = |stream: &&MappedStream| is_video(stream) || is_sound(stream);
        found.push(Found {
            number,
            pids: streams
                .iter()
                .filter(there)
                .filter(of)
                .map(|one| one.1)
                .collect(),
            has_video: video.is_some(),
            has_sound,
            size: video.and_then(|(kind, pid, _)| size_of(*kind, held.get(pid)?)),
        });
    }
    found
}

/// The size of the picture of a video stream of type `kind`, by its first header in `bytes`.
fn size_of(kind: u8, bytes: &[u8]) -> Option<(u32, u32)> {
    let size = match kind {
        // A sequence header (ITU-T H.262 6.2.2.1).
        0x01 | 0x02 => bytes.windows(7).find_map(|window| match *window {
            [0, 0, 1, 0xB3, a, b, c] => Some((
                u32::from(a) << 4 | u32::from(b >> 4),
                u32::from(b & 0x0F) << 8 | u32::from(c),
            )),
            _ => None,
        }),
        0x1B => crate::h264_sps::first_in_annex_b(bytes).map(|sps| sps.shown),
        0x24 => hevc_size(bytes),
        _ => None,
    };
    size.filter(|(width, height)| *width > 0 && *height > 0)
}

/// The size of the pictures of an HEVC stream, as its first sequence parameter set says (ITU-T H.265 7.3.2.2.1).
fn hevc_size(bytes: &[u8]) -> Option<(u32, u32)> {
    /// The most bytes of the set that are looked at: its size is near its start.
    const LOOKED_AT: usize = 160;
    // (NAL unit type 33.)
    let is_set = |window: &[u8; 4]| matches!(*window, [0, 0, 1, nal] if nal >> 1 == 33);
    let at = bytes.array_windows::<4>().position(is_set)?;
    let set = bytes.get(at.checked_add(5)?..)?;
    let set = set.get(..LOOKED_AT.min(set.len()))?;
    // (Emulation prevention is the same in both.)
    let mut bits = crate::h264_sps::Bits::new(set);
    let _ = bits.read(4)?;
    let layers = bits.read(3)?;
    // The profile, the tier and the level: 88 bits and 8, and the same for each layer below that says it has them.
    for _ in 0..1 + 96 {
        let _ = bits.bit()?;
    }
    let mut below = 0;
    for _ in 0..layers {
        below += bits.bit()? * 88 + bits.bit()? * 8;
    }
    if layers > 0 {
        below += (8 - layers) * 2;
    }
    for _ in 0..below {
        let _ = bits.bit()?;
    }
    let _ = bits.ue()?;
    let chroma = bits.ue()?;
    if chroma == 3 {
        let _ = bits.bit()?;
    }
    let (width, height) = (bits.ue()?, bits.ue()?);
    // What is cut off at the sides, in samples of colour.
    if bits.bit()? == 0 {
        return Some((width, height));
    }
    let across = if matches!(chroma, 1 | 2) { 2 } else { 1 };
    let down = if chroma == 1 { 2 } else { 1 };
    let sides = bits.ue()?.checked_add(bits.ue()?)?.checked_mul(across)?;
    let ends = bits.ue()?.checked_add(bits.ue()?)?.checked_mul(down)?;
    Some((width.checked_sub(sides)?, height.checked_sub(ends)?))
}
