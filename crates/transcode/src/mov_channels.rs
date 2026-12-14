//! M6.1108: which speaker each channel of a QuickTime file's sound is for, as its `chan` atom says (QuickTime File Format,
//! "Audio channel layout atom", with the tags and labels of Core Audio's `AudioChannelLayout`): a number for a common
//! layout, a bit for each speaker, or a label for each channel. Professional cameras and editing programs write it with
//! mono tracks (one for each speaker) and with one track of six or eight channels in another order than WAV's.
//!
//! The media reader does not tell it. Labels are the numbers of Core Audio: 1 to 18 are the speakers of WAV's channel mask in
//! its order.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

use craft_audio::Speaker;
use craft_media::ReadSeekSource;
use craft_media::isobmff::{self, CodecConfig, TrackKind, boxes};

use crate::dts::Container;
use crate::speakers::Speakers;

/// The atoms looked at in a file.
const MOST_ATOMS: usize = 100_000;
/// The channels of a sound.
const MOST_CHANNELS: usize = 64;
/// The bytes of a track's sample descriptions that are read.
const MOST_BYTES: u64 = 1 << 16;

pub(crate) const LEFT: u32 = 1;
pub(crate) const RIGHT: u32 = 2;
/// The surrounds: the side ones beside [`REAR_LEFT`] and [`REAR_RIGHT`], else the back ones.
const SURROUND_LEFT: u32 = 5;
const SURROUND_RIGHT: u32 = 6;
const REAR_LEFT: u32 = 33;
const REAR_RIGHT: u32 = 34;
/// The two sides of a stereo mix of the other channels.
pub(crate) const TOTAL_LEFT: u32 = 38;
pub(crate) const TOTAL_RIGHT: u32 = 39;

/// The labels of the channels of layouts that have a number.
const LAYOUTS: [(u32, &[u32]); 21] = [
    (101, &[LEFT, RIGHT]),
    (103, &[TOTAL_LEFT, TOTAL_RIGHT]),
    (108, &[1, 2, 5, 6]),
    // MPEG's, with the front channels in three orders.
    (113, &[1, 2, 3]),
    (114, &[3, 1, 2]),
    (115, &[1, 2, 3, 9]),
    (116, &[3, 1, 2, 9]),
    (117, &[1, 2, 3, 5, 6]),
    (118, &[1, 2, 5, 6, 3]),
    (119, &[1, 3, 2, 5, 6]),
    (120, &[3, 1, 2, 5, 6]),
    (121, &[1, 2, 3, 4, 5, 6]),
    (122, &[1, 2, 5, 6, 3, 4]),
    (123, &[1, 3, 2, 5, 6, 4]),
    (124, &[3, 1, 2, 5, 6, 4]),
    (125, &[1, 2, 3, 4, 5, 6, 9]),
    (126, &[1, 2, 3, 4, 5, 6, 7, 8]),
    (127, &[3, 7, 8, 1, 2, 5, 6, 4]),
    (128, &[1, 2, 3, 4, 5, 6, REAR_LEFT, REAR_RIGHT]),
    (187, &[1, 2, 3, 4, REAR_LEFT, REAR_RIGHT]),
    (189, &[1, 2, 3, 4, REAR_LEFT, REAR_RIGHT, 5, 6]),
];

/// The atoms of a file.
struct Atoms {
    file: File,
    /// How many more are looked at.
    left: usize,
}

impl Atoms {
    /// The atom at the start of `rest` (its kind, and where its contents are), and `rest` behind it.
    fn next(&mut self, rest: &mut Range<u64>) -> Option<([u8; 4], Range<u64>)> {
        self.left = self.left.checked_sub(1)?;
        let room = rest.end.checked_sub(rest.start)?;
        let _ = self.file.seek(SeekFrom::Start(rest.start)).ok()?;
        let mut head = [0u8; 8];
        self.file.read_exact(&mut head).ok()?;
        let [size @ .., _, _, _, _] = head;
        let [_, _, _, _, kind @ ..] = head;
        let (size, header) = match u32::from_be_bytes(size) {
            0 => (room, 8),
            1 => {
                let mut long = [0u8; 8];
                self.file.read_exact(&mut long).ok()?;
                (u64::from_be_bytes(long), 16)
            }
            size => (u64::from(size), 8),
        };
        if size < header || size > room {
            return None;
        }
        let end = rest.start.checked_add(size)?;
        let inside = rest.start.checked_add(header)?..end;
        rest.start = end;
        Some((kind, inside))
    }

    /// The contents of the first atom `kind` in `within`.
    fn find(&mut self, mut within: Range<u64>, kind: &[u8; 4]) -> Option<Range<u64>> {
        loop {
            let (found, inside) = self.next(&mut within)?;
            if &found == kind {
                return Some(inside);
            }
        }
    }

    /// The bytes at `range`, as far as [`MOST_BYTES`] go.
    fn bytes(&mut self, range: &Range<u64>) -> Option<Vec<u8>> {
        let size = range.end.checked_sub(range.start)?.min(MOST_BYTES);
        let _ = self.file.seek(SeekFrom::Start(range.start)).ok()?;
        let mut bytes = Vec::new();
        let _ = (&mut self.file).take(size).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }
}

/// The four bytes of `bytes` at `at` as a number.
fn number(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..)?.first_chunk::<4>()?;
    Some(u32::from_be_bytes(*bytes))
}

/// The labels of the channels of the sound tracks of the QuickTime file at `path` that have any, by the numbers the tracks
/// have in it.
pub(crate) fn labels(path: &Path) -> BTreeMap<u32, Vec<u32>> {
    let mut found = BTreeMap::new();
    let Ok(file) = File::open(path) else {
        return found;
    };
    let length = file.metadata().map_or(0, |about| about.len());
    let mut atoms = Atoms {
        file,
        left: MOST_ATOMS,
    };
    let Some(mut movie) = atoms.find(0..length, b"moov") else {
        return found;
    };
    while let Some((kind, track)) = atoms.next(&mut movie) {
        if &kind == b"trak"
            && let Some((id, labels)) = of_track(&mut atoms, &track)
        {
            let _ = found.entry(id).or_insert(labels);
        }
    }
    found
}

/// The number and the labels of the track `track`.
fn of_track(atoms: &mut Atoms, track: &Range<u64>) -> Option<(u32, Vec<u32>)> {
    let header = atoms.find(track.clone(), b"tkhd")?;
    let header = atoms.bytes(&header)?;
    // (Behind the version and the flags, the times of its making: of four or of eight bytes.)
    let id = number(&header, if header.first() == Some(&1) { 20 } else { 12 })?;
    let mut inside = track.clone();
    for kind in [b"mdia", b"minf", b"stbl", b"stsd"] {
        inside = atoms.find(inside, kind)?;
    }
    let descriptions = atoms.bytes(&inside)?;
    let size = usize::try_from(number(&descriptions, 8)?).ok()?;
    let description = descriptions.get(8..8usize.checked_add(size)?)?;
    let extensions = match description.get(16..18)? {
        [0, 0] => 36,
        [0, 1] => 52,
        [0, 2] => 72,
        _ => return None,
    };
    let layout = boxes::find(description.get(extensions..)?, b"chan")?;
    Some((id, in_layout(layout)?))
}

/// The labels a `chan` atom of the contents `layout` gives the channels.
fn in_layout(layout: &[u8]) -> Option<Vec<u32>> {
    let (tag, speakers) = (number(layout, 4)?, number(layout, 8)?);
    let labels: Vec<u32> = match tag {
        // A description of each channel, of which the label is the first of five numbers.
        0 => {
            let count = usize::try_from(number(layout, 12)?).ok()?;
            let channels = layout.get(16..)?.as_chunks::<20>().0.iter();
            let labels = channels.take(count.min(MOST_CHANNELS));
            labels.filter_map(|channel| number(channel, 0)).collect()
        }
        0x1_0000 => (0..18)
            .filter(|bit| speakers >> bit & 1 == 1)
            .map(|bit| bit + 1)
            .collect(),
        _ => {
            let is_it = |(layout, labels): &&(u32, &[u32])| {
                *layout == tag >> 16 && labels.len() as u64 == u64::from(tag & 0xFFFF)
            };
            LAYOUTS.iter().find(is_it)?.1.to_vec()
        }
    };
    Some(labels)
}

/// The speakers of channels with the labels `labels`, when they say it: each has a speaker of its own, the front left and
/// right among them. (The two sides of a stereo mix beside them are not heard.)
pub(crate) fn speakers(labels: &[u32]) -> Option<Speakers> {
    let has = |label: u32| labels.contains(&label);
    let has_rear = has(REAR_LEFT) || has(REAR_RIGHT);
    let surround = |label: u32| match (label, has_rear) {
        (SURROUND_LEFT, true) => Some(Speaker::SideLeft),
        (SURROUND_RIGHT, true) => Some(Speaker::SideRight),
        (REAR_LEFT, _) => Some(Speaker::BackLeft),
        (REAR_RIGHT, _) => Some(Speaker::BackRight),
        _ => {
            let place = usize::try_from(label).ok()?.checked_sub(1)?;
            Speaker::ALL.get(place).copied()
        }
    };
    let is_mix = |label: u32| matches!(label, TOTAL_LEFT | TOTAL_RIGHT);
    let found: Speakers = labels.iter().map(|label| surround(*label)).collect();
    let alone = |(place, label): (usize, &u32)| {
        let speaker = found.get(place).copied().flatten();
        is_mix(*label)
            || speaker.is_some_and(|_| found.iter().filter(|other| **other == speaker).count() == 1)
    };
    let said = has(LEFT) && has(RIGHT) && labels.iter().enumerate().all(alone);
    said.then_some(found)
}

/// The labels of the sound streams of the QuickTime file at `path` that are plain samples of more than two channels; none for
/// the others. The answer is remembered.
fn of_streams(path: &Path) -> Vec<Vec<u32>> {
    const FACT: &str = "sample channels";
    if Container::of(path) != Some(Container::Mp4) {
        return Vec::new();
    }
    if let Some(told) = crate::media_cache::fact(FACT, path) {
        let labels = |told: &str| told.split(',').filter_map(|one| one.parse().ok()).collect();
        return told.split('|').map(labels).collect();
    }
    let look = || {
        let source = ReadSeekSource::new(File::open(path).ok()?).ok()?;
        let file = isobmff::open(&source).ok()?;
        let tracks = file.tracks.iter();
        let sounds: Vec<(u32, u32)> = tracks
            .filter(|track| track.kind == TrackKind::Audio)
            .map(|track| match track.codec() {
                Some(CodecConfig::Pcm(pcm)) => (track.id, pcm.channels),
                _ => (track.id, 0),
            })
            .collect();
        if !file.is_quicktime || sounds.iter().all(|(_, channels)| *channels < 3) {
            return Some(Vec::new());
        }
        let labels = labels(path);
        let own = sounds.iter().map(|(id, channels)| {
            let own = labels.get(id).filter(|_| *channels > 2);
            own.cloned().unwrap_or_default()
        });
        Some(own.collect::<Vec<Vec<u32>>>())
    };
    let found = look().unwrap_or_default();
    let told = found.iter().map(|labels| {
        let labels: Vec<String> = labels.iter().map(u32::to_string).collect();
        labels.join(",")
    });
    let told: Vec<String> = told.collect();
    crate::media_cache::remember(FACT, path, &told.join("|"));
    found
}

/// The speakers of the channels of the sound stream `stream` of the QuickTime file at `path`, when it is plain samples and the
/// file names them.
pub(crate) fn of_samples(path: &Path, stream: usize) -> Option<Speakers> {
    speakers(of_streams(path).get(stream)?)
}

/// Whether the file at `path` is one with such a stream.
pub(crate) fn names_samples(path: &Path) -> bool {
    let streams = of_streams(path);
    streams.iter().any(|labels| speakers(labels).is_some())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use disccraft_test_support::TempDir;

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(body.len() + 8).unwrap();
        [&size.to_be_bytes()[..], kind, body].concat()
    }

    /// A sound track of the number `id` whose description of the version `version` has the layout `layout`.
    fn track(id: u32, version: u8, layout: &[u32]) -> Vec<u8> {
        let mut entry = vec![0u8; [28, 44, 64][usize::from(version)]];
        entry[9] = version;
        entry.extend(atom(b"wave", &[0; 12]));
        entry.extend(atom(b"chan", &words(layout)));
        let stsd = [words(&[0, 1]), atom(b"in24", &entry)].concat();
        let stbl = atom(b"stbl", &atom(b"stsd", &stsd));
        let mdia = atom(b"mdia", &atom(b"minf", &stbl));
        let tkhd = atom(b"tkhd", &words(&[0, 0, 0, id, 0]));
        atom(b"trak", &[tkhd, mdia].concat())
    }

    /// M6.1108: the three ways a layout is written, in the three kinds of a QuickTime description.
    #[test]
    fn every_way_of_writing_a_layout_is_read() {
        let dir = TempDir::new("mov-channels").unwrap();
        let film = [
            &[0, 0, 0, 3][..],
            &[3, 0, 0, 0, 0],
            &[1, 0, 0, 0, 0],
            &[2, 0, 0, 0, 0],
        ]
        .concat();
        let movie = [
            atom(b"mvhd", &[0; 100]),
            track(1, 0, &[0, 0x1_0000, 0x400, 0]),
            track(2, 1, &film),
            track(3, 2, &[0, (123 << 16) | 6, 0, 0]),
            // Not said: mono, and a number that is none of those known.
            track(4, 0, &[0, (100 << 16) | 1, 0, 0]),
            track(5, 0, &[0, (147 << 16) | 2, 0, 0]),
        ]
        .concat();
        let bytes = [
            atom(b"ftyp", b"qt  "),
            atom(b"mdat", &[0; 9]),
            atom(b"moov", &movie),
        ]
        .concat();
        let path = dir.join("a.mov");
        std::fs::write(&path, &bytes).unwrap();
        let found = labels(&path);
        let found: Vec<(u32, &[u32])> = found.iter().map(|(id, own)| (*id, &own[..])).collect();
        let expected: [(u32, &[u32]); 3] = [(1, &[11]), (2, &[3, 1, 2]), (3, &[1, 3, 2, 5, 6, 4])];
        assert_eq!(found, expected);

        // Cut short or with any of its sizes another one, it says less; nothing else comes of it.
        for end in (0..bytes.len()).step_by(7) {
            std::fs::write(&path, &bytes[..end]).unwrap();
            assert!(labels(&path).len() <= 3);
        }
        for at in (0..bytes.len() - 4).step_by(4) {
            for size in [0, 1, 7, u32::MAX] {
                let mut damaged = bytes.clone();
                damaged[at..at + 4].copy_from_slice(&size.to_be_bytes());
                std::fs::write(&path, &damaged).unwrap();
                assert!(labels(&path).len() <= 4, "{at} {size}");
            }
        }
    }

    /// M6.1108: labels are speakers when each has its own and the front ones are there.
    #[test]
    fn labels_are_speakers() {
        use Speaker::*;
        let found = |labels: &[u32]| {
            let found = speakers(labels)?.into_iter();
            Some(found.collect::<Option<Vec<_>>>().unwrap_or_default())
        };
        let five_one = [FrontLeft, FrontCenter, FrontRight, BackLeft, BackRight, Lfe];
        assert_eq!(found(&[1, 3, 2, 5, 6, 4]).unwrap(), five_one);
        let rear = [
            FrontLeft, FrontRight, SideLeft, SideRight, BackLeft, BackRight,
        ];
        assert_eq!(found(&[1, 2, 5, 6, 33, 34]).unwrap(), rear);
        assert_eq!(found(&[1, 2]).unwrap(), [FrontLeft, FrontRight]);
        for none in [
            &[3, 4][..],
            &[1, 2, 2],
            &[1, 2, 42],
            &[1, 2, 0],
            &[1, 2, u32::MAX],
            &[],
        ] {
            assert!(speakers(none).is_none(), "{none:?}");
        }
        // The stereo mix beside 5.1 is not heard with it.
        let mixed = speakers(&[1, 2, 3, 4, 5, 6, 38, 39]).unwrap();
        assert_eq!(mixed.len(), 8);
        assert_eq!(mixed[6..], [None, None]);
        // Every layout with a number has a speaker for each channel.
        for (number, labels) in LAYOUTS.iter().filter(|(number, _)| *number != 103) {
            assert!(speakers(labels).is_some(), "{number}");
        }
    }

    /// M6.1108: one track of six channels of samples goes by the order that its file names, not by WAV's.
    #[test]
    fn a_track_of_six_channels_goes_by_its_layout() {
        let Some(ffmpeg) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let dir = TempDir::new("mov-six").unwrap();
        let path = dir.join("wave.mov");
        let tones = [300, 400, 500, 600, 700, 800];
        let tones = tones
            .map(|tone| format!("0.4*sin(2*PI*{tone}*t)"))
            .join("|");
        let made = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
            .arg(format!("aevalsrc='{tones}':s=48000:d=1:c=5.1"))
            .args(["-c:a", "pcm_s24le"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        // (Its speakers are those of WAV's order: nothing is another one.)
        assert!(names_samples(&path));
        assert_eq!(crate::speakers::of(&path, 0, 6), crate::speakers::usual(6));
        assert!(!crate::channels_were_misplaced(&path));

        // The same samples as a film's: left, centre, right, surrounds, LFE.
        let mut bytes = std::fs::read(&path).unwrap();
        let at = bytes.windows(4).position(|word| word == b"chan").unwrap() + 8;
        bytes[at..at + 12].copy_from_slice(&words(&[(123 << 16) | 6, 0, 0]));
        let path = dir.join("film.mov");
        std::fs::write(&path, &bytes).unwrap();
        use Speaker::*;
        let film = [FrontLeft, FrontCenter, FrontRight, BackLeft, BackRight, Lfe];
        assert_eq!(crate::speakers::of(&path, 0, 6), film.map(Some));
        assert!(crate::channels_were_misplaced(&path));
    }
}
