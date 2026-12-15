//! M6.1180: a Blu-ray menu whose clip has the same play several times in a row. DiscCraft writes a short loop so, as a
//! player stands still for a moment each time it comes back to a clip's start. Imported, it is a menu of the one play.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::path::Path;

use disccraft_m2tsmux::pes_payloads;

/// The PID of a clip's video, and of its first sound.
const VIDEO: u16 = 0x1011;
const SOUND: u16 = 0x1100;
/// The largest clip looked through: a minute at the highest rate.
const MOST_BYTES: u64 = 400 << 20;
/// The most pictures of one.
const MOST_PICTURES: usize = 10_000;
/// The bytes of a sample of both channels.
const SAMPLE: usize = 4;
/// The most silence the sound of a clip is filled up with at its end: two units of 5 ms (samples).
const FILLED: usize = 480;

/// What a clip plays several times: in pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rounds {
    /// Before the part that comes again.
    pub(super) intro: usize,
    /// The part that comes again.
    pub(super) part: usize,
    /// The whole clip.
    pub(super) all: usize,
}

impl Rounds {
    /// How often the part is played by a player that plays the clip `times` times, after the first time from the picture
    /// `from` on. `None` when it does not come back to the start of a play.
    pub(super) fn plays(self, times: u16, from: usize) -> Option<u16> {
        let in_a_row = |from: usize| {
            let there = self.all.checked_sub(from)?;
            (there % self.part == 0).then(|| there / self.part)
        };
        let first = in_a_row(self.intro)?;
        if times <= 1 {
            return Some(u16::try_from(first).unwrap_or(u16::MAX));
        }
        let later = in_a_row(from).filter(|_| from >= self.intro)?;
        let later = later.saturating_mul(usize::from(times) - 1);
        Some(u16::try_from(first.saturating_add(later)).unwrap_or(u16::MAX))
    }
}

/// What the clip in `file` plays several times in a row, with the sound if it `sounds` (as DiscCraft's: 16-bit LPCM of two
/// channels at 48 kHz).
pub(super) fn of(file: &Path, sounds: bool) -> Option<Rounds> {
    if std::fs::metadata(file).ok()?.len() > MOST_BYTES {
        return None;
    }
    let clip = std::fs::read(file).ok()?;
    let pictures: Vec<Picture> = pes_payloads(&clip, VIDEO)
        .ok()?
        .iter()
        .map(|unit| Picture::of(unit))
        .collect();
    let samples = if sounds { Some(samples(&clip)?) } else { None };
    drop(clip);
    rounds(&pictures, samples.as_deref())
}

/// The samples of the clip's sound.
fn samples(clip: &[u8]) -> Option<Vec<u8>> {
    let mut samples = Vec::new();
    for unit in pes_payloads(clip, SOUND).ok()? {
        // A unit's size, 3: two channels, 1: 48 kHz, 1: 16 bits (2 of them, and a flag).
        let ([_, _, 0x31, bits], data) = unit.split_first_chunk::<4>()? else {
            return None;
        };
        if bits >> 6 != 1 {
            return None;
        }
        samples.extend_from_slice(data);
    }
    Some(samples)
}

/// A coded picture: a name made of its slices, and whether a player can start with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Picture {
    slices: u64,
    starts: bool,
}

impl Picture {
    /// Of the access unit `unit` of H.264 or MPEG-2 (which starts with a sequence header, a group or a picture: 0xB3, 0xB8,
    /// 0; H.264 with an access unit delimiter, 9).
    fn of(unit: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        let mut starts = false;
        let mut parts = start_codes(unit).peekable();
        let mpeg2 = parts
            .peek()
            .and_then(|from| unit.get(*from))
            .is_some_and(|code| matches!(code, 0xB3 | 0xB8 | 0));
        while let Some(from) = parts.next() {
            let to = parts
                .peek()
                .map_or(unit.len(), |next| next.saturating_sub(3));
            let part = unit.get(from..to).unwrap_or_default();
            let code = part.first().copied().unwrap_or(0);
            let (slice, start) = if mpeg2 {
                (matches!(code, 1..=0xAF), code == 0xB3)
            } else {
                (matches!(code & 0x1F, 1..=5), code & 0x1F == 5)
            };
            starts |= start;
            if slice {
                // (Zeros may stand before the next start code.)
                let end = part
                    .iter()
                    .rposition(|byte| *byte != 0)
                    .map_or(0, |at| at + 1);
                hasher.write(part.get(..end).unwrap_or_default());
            }
        }
        Self {
            slices: hasher.finish(),
            starts,
        }
    }
}

/// Where the bytes after the start codes (0, 0, 1) of `unit` are.
fn start_codes(unit: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let mut at = 0_usize;
    std::iter::from_fn(move || {
        while let Some(three) = unit.get(at..at.checked_add(3)?) {
            match three {
                [0, 0, 1] => {
                    at += 3;
                    return Some(at);
                }
                // (A start code cannot end in this byte.)
                [_, _, last] if *last > 1 => at += 3,
                _ => at += 1,
            }
        }
        None
    })
}

/// The shortest part of `pictures` that they end with twice or more and that a player can start with, whose sound comes again
/// with it.
fn rounds(pictures: &[Picture], sound: Option<&[u8]>) -> Option<Rounds> {
    let all = pictures.len();
    if all > MOST_PICTURES {
        return None;
    }
    (1..=all / 2).find_map(|part| {
        // The pictures that are the ones `part` later again, from the end.
        let (here, later) = (pictures.get(..all - part)?, pictures.get(part..)?);
        let same = here
            .iter()
            .rev()
            .zip(later.iter().rev())
            .take_while(|(here, later)| here.slices == later.slices)
            .count();
        let again = same / part;
        let intro = all.checked_sub(part.checked_mul(again + 1)?)?;
        let rounds = Rounds { intro, part, all };
        (again > 0
            && pictures.get(intro).is_some_and(|picture| picture.starts)
            && sound.is_none_or(|sound| comes_again(sound, rounds)))
        .then_some(rounds)
    })
}

/// Whether the sound `samples` of a clip comes again as `rounds` says, to a picture: one play's may be a moment shorter or
/// longer than its pictures.
fn comes_again(samples: &[u8], rounds: Rounds) -> bool {
    let there = samples.len() / SAMPLE;
    let Some(picture) = there.checked_div(rounds.all).filter(|picture| *picture > 0) else {
        return false;
    };
    let times = rounds.all.saturating_sub(rounds.intro) / rounds.part.max(1);
    let of = |pictures: usize| pictures.saturating_mul(there) / rounds.all.max(1);
    let (from, part) = (of(rounds.intro), of(rounds.part));
    let same = |part: usize| {
        // (What is missing to the end of the pictures is silent.)
        let end = part.saturating_mul(times).saturating_add(from);
        let end = end.min(there).saturating_sub(FILLED);
        let bytes = |from: usize, to: usize| {
            samples.get(from.saturating_mul(SAMPLE)..to.saturating_mul(SAMPLE))
        };
        let here = bytes(from, end.saturating_sub(part));
        here.is_some() && here == bytes(from.saturating_add(part), end)
    };
    (0..=picture / 2 + 1).any(|by| same(part.saturating_sub(by)) || same(part.saturating_add(by)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures named by their letters; a capital one is one to start with.
    fn pictures(names: &str) -> Vec<Picture> {
        let of = |name: char| Picture {
            slices: u64::from(name.to_ascii_lowercase()),
            starts: name.is_ascii_uppercase(),
        };
        names.chars().map(of).collect()
    }

    /// The sound of a clip: for each of its pictures `each` samples, as `place` numbers them.
    fn sound(all: usize, each: usize, place: impl Fn(usize) -> u16) -> Vec<u8> {
        let sample = |at| [place(at).to_be_bytes(), [7, 7]].concat();
        (0..all * each).flat_map(sample).collect()
    }

    #[test]
    fn the_shortest_part_that_comes_again_is_found() {
        let found =
            |names: &str| rounds(&pictures(names), None).map(|rounds| (rounds.intro, rounds.part));
        assert_eq!(found("AbcdAbcdAbcd"), Some((0, 4)));
        assert_eq!(found("AbcdAbcd"), Some((0, 4)));
        // With something before it, which ends as the part does.
        assert_eq!(found("AxydBbcdBbcd"), Some((4, 4)));
        // A part is whole, and one a player can start with.
        assert_eq!(found("AbcdAbc"), None);
        assert_eq!(found("AbcdAbcdAb"), None);
        assert_eq!(found("abcDabcdabcd"), None);
        assert_eq!(found("AbcdEfgh"), None);
        assert_eq!(found("A"), None);
        assert_eq!(found(""), None);
    }

    /// A menu that stands still has the same pictures from each group to the next: how long it is its sound says.
    #[test]
    fn the_sound_says_how_long_a_still_play_is() {
        let names = "Abcd".repeat(6);
        let each = 2000;
        let part = |sound: Vec<u8>| {
            rounds(&pictures(&names), Some(&sound)).map(|rounds| (rounds.intro, rounds.part))
        };
        let play = 8 * each;
        assert_eq!(part(sound(24, each, |at| (at % play) as u16)), Some((0, 8)));
        // One play's a little shorter than its pictures, and silence at the end of them all.
        let short = play - 400;
        let of = |at: usize| {
            if at < 3 * short {
                (at % short) as u16
            } else {
                0
            }
        };
        // (That silence is longer than what a clip is filled up with.)
        assert_eq!(part(sound(24, each, of)), Some((0, 8)));
        assert_eq!(part(sound(24, each, |at| (at / 3) as u16)), None);
        assert_eq!(part(sound(24, each, |_| 0)), Some((0, 4)));
    }

    #[test]
    fn the_plays_are_counted_one_by_one() {
        let rounds = Rounds {
            intro: 30,
            part: 90,
            all: 30 + 5 * 90,
        };
        assert_eq!(rounds.plays(1, 0), Some(5));
        // One of them was there for the number to come out; the player comes back to the four after it.
        assert_eq!(rounds.plays(3, 120), Some(5 + 2 * 4));
        assert_eq!(rounds.plays(3, 100), None);
        assert_eq!(rounds.plays(3, 0), None);
    }

    /// The same slices are the same picture, whatever else is in the access unit.
    #[test]
    fn a_picture_is_its_slices() {
        let h264 = |message: &[u8], slice: &[u8]| {
            let unit = [
                &[0, 0, 0, 1, 9, 0x10, 0, 0, 1, 6][..],
                message,
                &[0, 0, 1],
                slice,
            ]
            .concat();
            Picture::of(&unit)
        };
        assert_eq!(
            h264(&[1, 2], &[0x65, 8, 9]),
            h264(&[3], &[0x65, 8, 9, 0, 0])
        );
        assert!(h264(&[1], &[0x65, 8, 9]).starts && !h264(&[1], &[0x41, 8, 9]).starts);
        assert_ne!(h264(&[1], &[0x65, 8, 9]), h264(&[1], &[0x65, 8, 10]));
        let mpeg2 = |time: u8, slice: u8| {
            let header = [0, 0, 1, 0xB3, 4, 0, 0, 1, 0xB8, time, 0, 0, 1, 0, 5];
            Picture::of(&[&header[..], &[0, 0, 1, 1, slice, 0, 0, 1, 0xB7]].concat())
        };
        assert_eq!(mpeg2(1, 2), mpeg2(2, 2));
        assert!(mpeg2(1, 2).starts && mpeg2(1, 2) != mpeg2(1, 3));
    }
}
