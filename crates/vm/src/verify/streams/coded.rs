//! The coded picture buffer an H.264 stream describes with its HRD parameters and its messages (ITU-T H.264 C.1, C.3): the
//! bits of a picture are in before it is decoded, the buffer never holds too many, and the times are the ones the PES
//! packets say.

use super::super::Severity::{self, Error, Warning};
use super::avc::{Avc, Coded, SAME, seconds};
use super::found::Found;
use super::h264::{Hrd, Picture};
use std::ops::Range;

/// What rounding makes of two times (seconds, or 90 kHz) that are one.
const NEAR: f64 = 1e-6;
/// A millisecond (90 kHz).
const LITTLE: f64 = 90.0;

impl Avc {
    /// Each run of pictures whose parameter sets have HRD parameters.
    pub(super) fn check_buffer(&self, found: &mut Found) -> Vec<String> {
        // Whether a buffering period starts at a picture that says its times.
        let says = |at: usize| {
            let coded = self.coded.get(at)?;
            let _hrd = self.sps(coded)?.hrd()?;
            coded.picture.timing.map(|_| coded.picture.period.is_some())
        };
        let mut lines = Vec::new();
        let mut at = 0;
        while at < self.coded.len() {
            let from = at;
            at += 1;
            if says(from) != Some(true) {
                continue;
            }
            while says(at).is_some() {
                at += 1;
            }
            lines.extend(self.check_run(from..at, false, found));
            let _the_same = self.check_run(from..at, true, found);
            self.check_times(from..at, found);
        }
        lines
    }

    /// When each picture of `run` is taken out of the buffer (C.1.2), seconds from the first one on.
    fn removed(&self, run: Range<usize>) -> Vec<f64> {
        let mut period = 0.0;
        let mut out = Vec::with_capacity(run.len());
        for coded in self.coded.get(run).unwrap_or_default() {
            let delay = coded.picture.timing.map_or(0, |(removed, ..)| removed);
            let time = if out.is_empty() {
                0.0
            } else {
                period + self.tick(coded) * f64::from(delay)
            };
            if coded.picture.period.is_some() {
                period = time;
            }
            out.push(time);
        }
        out
    }

    /// Runs the buffer over `run`: all bits, or those of the `slices` alone (the Type II and the Type I stream). M6.1172: each
    /// picture goes by its own parameter set (recordings one after another do not say the same buffer).
    fn check_run(&self, run: Range<usize>, slices: bool, found: &mut Found) -> Option<String> {
        let which = if slices { "slices alone" } else { "NAL units" };
        let removed = self.removed(run.clone());
        let mut buffer = Buffer::new();
        let pictures = self.coded.get(run.clone())?.iter().zip(&removed);
        for ((coded, time), at) in pictures.zip(run.clone()) {
            let sps = self.sps(coded)?;
            let hrd = if slices { &sps.vcl_hrd } else { &sps.nal_hrd };
            let Some(hrd) = hrd else {
                break;
            };
            let picture = &coded.picture;
            let bits = if slices {
                picture.slice_bits
            } else {
                picture.bits
            };
            if let Some((severity, key, message)) = buffer.take(hrd, picture, (*time, bits)) {
                found.add(
                    severity,
                    ("buffer", key),
                    || self.place(at),
                    || format!("{message} ({which})"),
                );
            }
        }
        let held = buffer.held(&removed);
        let over = (held.iter().zip(&buffer.came).enumerate())
            .filter(|(_, (held, came))| **held > came.size as f64 + 1.0)
            .max_by(|(_, (one, _)), (_, (other, _))| one.total_cmp(other));
        if let Some((at, (most, came))) = over {
            found.add(
                // (Encore CS6's discs do it too when their rate is constant.)
                if slices { Warning } else { Error },
                ("buffer", "overflow"),
                || self.place(run.start + at),
                || {
                    format!(
                        "the buffer of {} bits has to hold {most:.0} when it is decoded ({which})",
                        came.size
                    )
                },
            );
        }
        let most = held.into_iter().reduce(f64::max)?;
        Some(format!(
            "by its messages the buffer holds {:.1} Mbit at the most, and a picture is in {:.0} ms before it is decoded at the least; the first delays are {:.0} to {:.0} ms",
            most / 1e6,
            buffer.least * 1e3,
            f64::from(buffer.first.0) / 90.0,
            f64::from(buffer.first.1) / 90.0
        ))
    }

    /// The times of the messages are those of the PES packets.
    fn check_times(&self, run: Range<usize>, found: &mut Found) {
        let removed = self.removed(run.clone());
        let all = self.decoded();
        // (Where the messages go off, all that follow are off as much: the first one is told.)
        let mut start = all.get(run.start).copied().unwrap_or(0.0);
        for (time, at) in removed.iter().zip(run) {
            let Some(coded) = self.coded.get(at) else {
                continue;
            };
            let own = all.get(at).copied().unwrap_or(0.0);
            let mut compare = |key, what: &str, off: f64| {
                if off.abs() > SAME {
                    found.add(
                        Error,
                        ("timing", key),
                        || self.place(at),
                        || format!("{what} {:.2} ms from where its PES packet says", off * 1e3),
                    );
                }
            };
            let off = time - (own - start);
            compare("decoded", "its message has it decoded", off);
            if off.abs() > SAME {
                start -= off;
            }
            let delay = coded.picture.timing.map_or(0, |(_, shown, _)| shown);
            let later = self.tick(coded) * f64::from(delay);
            compare(
                "shown",
                "its message has it shown",
                later - self.shown_after(coded),
            );
        }
    }

    /// How long after it is decoded a picture is shown (seconds), as its PES packet says it.
    pub(super) fn shown_after(&self, coded: &Coded) -> f64 {
        seconds(coded.pts - coded.dts)
    }
}

/// When the first and the last bit of a picture come, how many there are, and the size of the buffer they come to.
struct Came {
    first: f64,
    last: f64,
    bits: f64,
    size: i64,
}

/// The buffer on its way through a stream (C.1.1).
struct Buffer {
    /// The first delay of the last buffering period, and the sum of its two (90 kHz).
    period: Option<(u32, u32)>,
    /// That sum, since the last IDR picture.
    sum: Option<u32>,
    /// Each picture.
    came: Vec<Came>,
    /// The least time the last bit of a picture waits.
    least: f64,
    /// The shortest and the longest first delay.
    first: (u32, u32),
}

type Wrong = (Severity, &'static str, String);

impl Buffer {
    fn new() -> Self {
        Self {
            period: None,
            sum: None,
            came: Vec::new(),
            least: f64::MAX,
            first: (u32::MAX, 0),
        }
    }

    /// The `picture` of `bits`, whose parameter set says `hrd`, is decoded at `time`. What is wrong with it.
    fn take(&mut self, hrd: &Hrd, picture: &Picture, (time, bits): (f64, i64)) -> Option<Wrong> {
        let rate = hrd.rate as f64;
        let before = self.came.last().map(|came| came.last);
        let period = picture.period;
        if picture.idr {
            self.sum = None;
        }
        let wrong =
            period.and_then(|period| self.begin(hrd, period, before.map(|last| time - last)));
        let (delay, sum) = self.period?;
        let waits = f64::from(if period.is_some() { delay } else { sum }) / 90_000.0;
        let comes = match before {
            Some(last) if hrd.constant => last,
            Some(last) => last.max(time - waits),
            None => time - waits,
        };
        let last = comes + bits as f64 / rate;
        self.least = self.least.min(time - last);
        self.came.push(Came {
            first: comes,
            last,
            bits: bits as f64,
            size: hrd.size,
        });
        if last <= time + NEAR {
            return wrong;
        }
        let late = (last - time) * 1e3;
        Some((
            Error,
            "underflow",
            format!("the last of its {bits} bits comes {late:.1} ms after it is decoded"),
        ))
    }

    /// A buffering period of two delays starts, `passed` (seconds) after the picture before it was in (C.3, D.2.2).
    fn begin(
        &mut self,
        hrd: &Hrd,
        (delay, offset): (u32, u32),
        passed: Option<f64>,
    ) -> Option<Wrong> {
        let sum = delay.saturating_add(offset);
        self.period = Some((delay, sum));
        let before = self.sum.replace(sum);
        self.first = (self.first.0.min(delay), self.first.1.max(delay));
        let full = hrd.size as f64 / hrd.rate as f64 * 90_000.0;
        if delay == 0 || f64::from(delay) > full + NEAR {
            let message = format!("a first delay of {delay}; the buffer fills in {full:.0}");
            return Some((Error, "delay", message));
        }
        if let Some(passed) = passed.map(|passed| passed * 90_000.0)
            && f64::from(delay) > (passed - NEAR).ceil()
        {
            let message =
                format!("a first delay of {delay}, {passed:.1} after the picture before it was in");
            // (An access unit delimiter or longer start codes, which an MP4's or a Matroska file's video gets on its way
            // onto a disc, are some microseconds.)
            let little = f64::from(delay) < passed + LITTLE;
            let (severity, key) = if little {
                (Warning, "passed by a little")
            } else {
                (Error, "passed")
            };
            return Some((severity, key, message));
        }
        before.filter(|before| *before != sum).map(|_| {
            let message = format!("the two delays of its buffering period make {sum}, others' not");
            (Error, "sum", message)
        })
    }

    /// What it holds just before each picture is taken out, at the times `removed`.
    fn held(&self, removed: &[f64]) -> Vec<f64> {
        let held = |(at, time): (usize, &f64)| {
            let coming = self.came.get(at..).unwrap_or_default().iter();
            coming
                .take_while(|came| came.first < *time)
                .map(|came| {
                    let share = (time - came.first) / (came.last - came.first);
                    came.bits * share.min(1.0)
                })
                .sum()
        };
        let pictures = self.came.len();
        let removed = removed.iter().take(pictures);
        removed.enumerate().map(held).collect()
    }
}
