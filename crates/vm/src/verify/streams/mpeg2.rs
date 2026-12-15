//! MPEG-2 video against its own headers and the video buffering verifier (ITU-T H.262 6.2.2, 6.2.3, 8.2 and Annex C).

use super::super::Severity::{Error, Warning};
use super::avc::seconds;
use super::bits::{Bits, start_codes};
use super::buffers::Sizes;
use super::found::Found;

/// The most a Blu-ray's MPEG-2 video takes (bit/s).
const MOST_RATE: i64 = 40_000_000;
/// What `vbv_delay` says of a stream whose rate varies.
const VARIES: u32 = 0xFFFF;

/// A sequence header with its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sequence {
    size: (u32, u32),
    /// `frame_rate_code`, `aspect_ratio_information`.
    codes: (u32, u32),
    /// bit/s, and bits of the buffer.
    rate: i64,
    buffer: i64,
    /// `profile_and_level_indication`.
    profile: u32,
    progressive: bool,
}

/// The level's highest rate and buffer (Tables 8-13 and 8-14).
fn limits(profile: u32) -> (i64, i64) {
    match profile & 0xF {
        10 => (4_000_000, 475_136),
        8 => (15_000_000, 1_835_008),
        6 => (60_000_000, 7_340_032),
        _ => (80_000_000, 9_781_248),
    }
}

impl Sequence {
    fn parse(header: &[u8], extension: &[u8]) -> Option<Self> {
        let mut bits = Bits::new(header);
        let (wide, tall) = (bits.read(12)?, bits.read(12)?);
        let (aspect, frames) = (bits.read(4)?, bits.read(4)?);
        let rate = bits.read(18)?;
        bits.skip(1)?;
        let buffer = bits.read(10)?;
        let mut bits = Bits::new(extension);
        bits.skip(4)?;
        let profile = bits.read(8)?;
        let progressive = bits.bit()?;
        bits.skip(2)?;
        let (more_wide, more_tall) = (bits.read(2)?, bits.read(2)?);
        let more_rate = bits.read(12)?;
        bits.skip(1)?;
        let more_buffer = bits.read(8)?;
        Some(Self {
            size: (more_wide << 12 | wide, more_tall << 12 | tall),
            codes: (frames, aspect),
            rate: i64::from(more_rate << 18 | rate) * 400,
            buffer: i64::from(more_buffer << 10 | buffer) * 16 * 1024,
            profile,
            progressive,
        })
    }

    /// The buffers of its decoder (H.222.0 2.4.2.4), where it is the only one.
    fn sizes(&self) -> Sizes {
        let (rate, buffer) = limits(self.profile);
        let low = matches!(self.profile & 0xF, 8 | 10);
        let extra = rate / 250 + rate / 750;
        Sizes {
            transport_rate: rate * 12 / 10,
            rate: if low {
                rate
            } else {
                rate.min(self.rate * 105 / 100)
            },
            multiplex: extra
                + if low {
                    (buffer - self.buffer).max(0)
                } else {
                    0
                },
            elementary: self.buffer,
        }
    }
}

struct Coded {
    dts: i64,
    bits: i64,
    /// 1 I, 2 P, 3 B.
    kind: u32,
    delay: u32,
    sequence: bool,
    /// Which of the sequence headers ([`Mpeg2::sequences`]) it goes by.
    of: usize,
    /// The sequence ends behind it.
    ended: bool,
    /// A group of pictures starts with it: closed or not.
    group: Option<bool>,
}

/// The pictures of a clip.
#[derive(Default)]
pub(super) struct Mpeg2 {
    pub(super) sequences: Vec<Sequence>,
    coded: Vec<Coded>,
}

impl Mpeg2 {
    /// Takes the video of a PES packet; whether a player can start at it.
    pub(super) fn take(&mut self, dts: i64, data: &[u8], found: &mut Found) -> bool {
        let codes = start_codes(data);
        let after = |code: &usize| data.get(code + 4..);
        let is = |code: &usize, kind: u8| data.get(code + 3) == Some(&kind);
        let extension = |from: usize| {
            let next = codes.iter().filter(|code| **code > from);
            next.take(2).find(|code| is(code, 0xB5)).and_then(after)
        };
        let mut coded = Coded {
            dts,
            bits: i64::try_from(data.len()).unwrap_or(0) * 8,
            kind: 0,
            delay: 0,
            sequence: false,
            of: 0,
            ended: false,
            group: None,
        };
        for code in &codes {
            let Some(bytes) = after(code) else {
                break;
            };
            if is(code, 0xB3) {
                let own = extension(*code).and_then(|more| Sequence::parse(bytes, more));
                if let Some(own) = own {
                    coded.sequence = true;
                    if self.sequences.last() != Some(&own) {
                        self.sequences.push(own);
                    }
                }
            } else if is(code, 0xB8) {
                // 25 bits of the time code, then closed_gop.
                coded.group = bytes.get(3).map(|byte| byte & 0x40 != 0);
            } else if is(code, 0xB7) {
                coded.ended = true;
            } else if is(code, 0x00) && coded.kind == 0 {
                let mut bits = Bits::new(bytes);
                let mut read = || {
                    bits.skip(10)?;
                    Some((bits.read(3)?, bits.read(16)?))
                };
                (coded.kind, coded.delay) = read().unwrap_or((0, 0));
            }
        }
        if coded.kind == 0 || self.sequences.is_empty() {
            found.add(
                Error,
                ("parse", "headers"),
                || self.place(self.coded.len()),
                || "the headers of the picture cannot be read".to_string(),
            );
            return false;
        }
        let starts = coded.sequence && coded.kind == 1;
        coded.of = self.sequences.len().saturating_sub(1);
        self.coded.push(coded);
        starts
    }

    pub(super) fn place(&self, at: usize) -> String {
        let first = self.coded.first().map_or(0, |coded| coded.dts);
        let time = self.coded.get(at).or(self.coded.last());
        let seconds = time.map_or(0.0, |coded| seconds(coded.dts - first));
        format!("picture {} ({seconds:.2} s)", at + 1)
    }

    pub(super) fn check(&self, found: &mut Found) -> Vec<String> {
        for sequence in &self.sequences {
            let (rate, buffer) = limits(sequence.profile);
            if sequence.rate > rate.min(MOST_RATE) || sequence.buffer > buffer {
                found.add(
                    Error,
                    ("buffer", "sequence"),
                    || "sequence header".to_string(),
                    || {
                        format!(
                            "{} bit/s and a buffer of {} bits; a Blu-ray and the level have {} and {buffer}",
                            sequence.rate,
                            sequence.buffer,
                            rate.min(MOST_RATE)
                        )
                    },
                );
            }
        }
        if let Some((at, _)) = (self.coded.iter().enumerate())
            .find(|(_, coded)| coded.group.is_some() && !coded.sequence)
        {
            found.add(
                Error,
                ("headers", "sequence"),
                || self.place(at),
                || "a group of pictures without a sequence header".to_string(),
            );
        }
        let mut lines = self.describe();
        self.check_repeated(found);
        lines.extend(self.check_verifier(found));
        lines
    }

    /// That a sequence header is the one before it again, but behind the end of a sequence (6.1.1.6).
    fn check_repeated(&self, found: &mut Found) {
        for (at, [before, coded]) in self.coded.array_windows().enumerate() {
            let (Some(old), Some(own)) =
                (self.sequences.get(before.of), self.sequences.get(coded.of))
            else {
                continue;
            };
            if before.of != coded.of && !before.ended {
                let rate = |sequence: &Sequence| sequence.rate as f64 / 1e6;
                found.add(
                    Warning,
                    ("headers", "repeated"),
                    || self.place(at + 1),
                    || {
                        format!(
                            "another sequence header than before it ({:.1} Mbit/s, then {:.1}), and no end of sequence between them",
                            rate(old),
                            rate(own)
                        )
                    },
                );
            }
        }
    }

    /// The buffers of its decoder: with several sequence headers, those of the fastest one.
    pub(super) fn sizes(&self) -> Option<Sizes> {
        let fastest = self.sequences.iter().max_by_key(|sequence| sequence.rate);
        fastest.map(Sequence::sizes)
    }

    fn describe(&self) -> Vec<String> {
        let (Some(sequence), Some(first), Some(last)) = (
            self.sequences.first(),
            self.coded.first(),
            self.coded.last(),
        ) else {
            return Vec::new();
        };
        let starts: Vec<&Coded> = self.coded.iter().filter(|coded| coded.sequence).collect();
        let open = starts.iter().filter(|coded| coded.group == Some(false));
        let apart = starts.array_windows().map(|[one, next]| next.dts - one.dts);
        let bits: i64 = self.coded.iter().map(|coded| coded.bits).sum();
        let (wide, tall) = sequence.size;
        vec![
            format!(
                "MPEG-2 profile and level {:#04x}, {wide}x{tall}, frame rate code {}, {}, aspect ratio code {}; sequence headers: {}",
                sequence.profile,
                sequence.codes.0,
                if sequence.progressive {
                    "progressive"
                } else {
                    "interlaced"
                },
                sequence.codes.1,
                self.sequences.len()
            ),
            format!(
                "{} pictures; {} to start at ({} open), {:.3} s apart at the most",
                self.coded.len(),
                starts.len(),
                open.count(),
                apart.max().map_or(0.0, seconds),
            ),
            format!(
                "{:.2} Mbit/s on average; says {:.1} Mbit/s and a buffer of {:.2} Mbit, vbv_delay {}",
                bits as f64 / seconds(last.dts - first.dts).max(0.04) / 1e6,
                sequence.rate as f64 / 1e6,
                sequence.buffer as f64 / 1e6,
                if first.delay == VARIES {
                    "not said"
                } else {
                    "said"
                }
            ),
        ]
    }

    /// The video buffering verifier of a stream whose rate varies (C.3.2): the buffer is full when the first picture is
    /// decoded, and fills at the sequence header's rate while it has room.
    fn check_verifier(&self, found: &mut Found) -> Option<String> {
        let full = self.sequences.first()?.buffer as f64;
        let (mut held, mut before, mut least) = (full, self.coded.first()?.dts, full);
        for (at, coded) in self.coded.iter().enumerate() {
            let own = self.sequences.get(coded.of)?;
            let (size, rate) = (own.buffer as f64, own.rate as f64);
            held = (held + seconds(coded.dts - before) * rate).min(size);
            before = coded.dts;
            held -= coded.bits as f64;
            least = least.min(held);
            if held < 0.0 {
                found.add(
                    Error,
                    ("buffer", "underflow"),
                    || self.place(at),
                    || {
                        format!(
                            "{:.0} of its {} bits are not in the buffer when it is decoded, at the rate the stream says",
                            -held, coded.bits
                        )
                    },
                );
                held = 0.0;
            }
        }
        Some(format!(
            "its buffer has {:.2} Mbit left at the least",
            least / 1e6
        ))
    }
}
