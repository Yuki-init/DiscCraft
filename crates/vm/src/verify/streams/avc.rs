//! H.264 video against its own headers and the decoder of ITU-T H.264 Annex C: what is at the pictures a player can start
//! at, the limits of the level (A.3), how the pictures are shown, and the times the PES packets say. The buffers are in
//! [`super::coded`] (of the coded pictures) and [`super::kept`] (of the decoded ones).

use super::super::Severity::{Error, Warning};
use super::buffers::Sizes;
use super::found::Found;
use super::h264::{Picture, Sets, Sps, pictures};

/// The most a Blu-ray's H.264 takes: bit/s, and bits of the buffer (what Encore CS6's discs say at 1080p).
const MOST_RATE: i64 = 40_000_000;
const MOST_BUFFER: i64 = 30_000_000;
/// The longest (seconds) from one picture a player can start at to the next: the second one for video of no more than so many
/// bits a second. (Both with the frames of 23.976, 29.97 and 59.94 a second.)
const GROUPS: [f64; 2] = [1.002, 2.003];
const SLOW_RATE: i64 = 15_000_000;
/// The most B pictures one after another.
pub(super) const MOST_BETWEEN: usize = 3;
/// Two times (seconds) that are one: the 90 kHz of the PES packets is rounded.
pub(super) const SAME: f64 = 3.0 / 90_000.0;

/// A level's limits (Table A-1): macroblocks a second, of a frame and of the frames kept, the factors of the rate and the
/// buffer, and the least compression.
struct Level {
    speed: f64,
    frame: u32,
    kept: u32,
    rate: i64,
    buffer: i64,
    compression: f64,
}

fn level(number: u32) -> Option<Level> {
    let (speed, frame, kept, rate, buffer, compression) = match number {
        30 => (40_500, 1_620, 8_100, 10_000, 10_000, 2),
        31 => (108_000, 3_600, 18_000, 14_000, 14_000, 4),
        32 => (216_000, 5_120, 20_480, 20_000, 20_000, 4),
        40 => (245_760, 8_192, 32_768, 20_000, 25_000, 4),
        41 => (245_760, 8_192, 32_768, 50_000, 62_500, 2),
        42 => (522_240, 8_704, 34_816, 50_000, 62_500, 2),
        _ => return None,
    };
    Some(Level {
        speed: f64::from(speed),
        frame,
        kept,
        rate,
        buffer,
        compression: f64::from(compression),
    })
}

/// The factors of the rate and the buffer for the NAL units and for the slices alone (Table A-2, A.3.1).
fn factors(sps: &Sps) -> (i64, i64) {
    if sps.profile == 100 {
        (1_500, 1_250)
    } else {
        (1_200, 1_000)
    }
}

/// How many frames a decoder of the level of `sps` keeps (`MaxDpbFrames`).
pub(super) fn frames_allowed(sps: &Sps) -> u32 {
    let frame = sps.width.saturating_mul(sps.height).max(1);
    level(sps.level).map_or(16, |level| (level.kept / frame).min(16))
}

/// The buffers of the decoder of video with `sps` (H.222.0 2.14.3.1).
pub(super) fn sizes(sps: &Sps) -> Option<Sizes> {
    let level = level(sps.level)?;
    let highest = 1_200 * level.rate;
    let (rate, buffer) = match &sps.nal_hrd {
        Some(hrd) => (hrd.rate, hrd.size),
        None => (factors(sps).0 * level.rate, 1_200 * level.buffer),
    };
    Some(Sizes {
        transport_rate: rate * 12 / 10,
        rate: highest,
        multiplex: highest / 250 + highest / 750 + (1_200 * level.buffer - buffer).max(0),
        elementary: buffer,
    })
}

/// The pictures of a clip.
#[derive(Default)]
pub(super) struct Avc {
    pub(super) sets: Sets,
    /// The pictures of every PES packet, and that packet's times (90 kHz).
    pub(super) coded: Vec<Coded>,
}

pub(super) struct Coded {
    pub(super) picture: Picture,
    pub(super) pts: i64,
    pub(super) dts: i64,
    /// Which picture of its PES packet it is.
    pub(super) number: usize,
}

impl Coded {
    /// Whether a player can start at it.
    fn starts(&self) -> bool {
        self.picture.idr || self.picture.recovery.is_some()
    }
}

impl Avc {
    /// Takes the video of a PES packet; whether a player can start at it.
    pub(super) fn take(&mut self, (pts, dts): (i64, i64), data: &[u8], found: &mut Found) -> bool {
        let at = self.coded.len();
        let Some(read) = pictures(data, &mut self.sets).filter(|read| !read.is_empty()) else {
            found.add(
                Error,
                ("parse", "headers"),
                || self.place(at),
                || "the headers of the picture cannot be read".to_string(),
            );
            return false;
        };
        if read.len() > 1
            && (read.len() > 2 || read.iter().any(|picture| picture.header.field.is_none()))
        {
            found.add(
                Error,
                ("layout", "two pictures"),
                || self.place(at),
                || format!("{} pictures in one PES packet", read.len()),
            );
        }
        self.coded
            .extend(read.into_iter().enumerate().map(|(number, picture)| Coded {
                picture,
                pts,
                dts,
                number,
            }));
        self.coded.get(at).is_some_and(Coded::starts)
    }

    pub(super) fn place(&self, at: usize) -> String {
        let first = self.coded.first().map_or(0, |coded| coded.dts);
        let time = self.coded.get(at).or(self.coded.last());
        let seconds = time.map_or(0.0, |coded| seconds(coded.dts - first));
        format!("picture {} ({seconds:.2} s)", at + 1)
    }

    pub(super) fn sps(&self, coded: &Coded) -> Option<&Sps> {
        self.sets.sps.get(coded.picture.header.sps)
    }

    /// How long a tick of the clock is (seconds).
    pub(super) fn tick(&self, coded: &Coded) -> f64 {
        self.sps(coded).and_then(Sps::tick).unwrap_or(0.0)
    }

    /// Checks all of it; the lines that say what it is.
    pub(super) fn check(&self, found: &mut Found) -> Vec<String> {
        for sps in &self.sets.sps {
            check_set(sps, found);
            check_hrd(sps, found);
        }
        for at in 0..self.coded.len() {
            self.check_headers(at, found);
        }
        let mut lines = self.describe();
        lines.extend(self.check_buffer(found));
        lines.extend(self.check_sizes(found));
        self.check_groups(found);
        lines.push(self.check_kept(found));
        self.check_fields(found);
        lines
    }

    fn check_headers(&self, at: usize, found: &mut Found) {
        let Some((coded, sps)) = self
            .coded
            .get(at)
            .and_then(|coded| Some((coded, self.sps(coded)?)))
        else {
            return;
        };
        let picture = &coded.picture;
        let mut say = |severity, key, message: &str| {
            found.add(
                severity,
                ("headers", key),
                || self.place(at),
                || message.to_string(),
            );
        };
        if !picture.delimiter {
            say(Error, "delimiter", "no access unit delimiter before it");
        }
        if coded.starts() && !picture.sets {
            say(
                Error,
                "sets",
                "a player can start at it, but it has no parameter sets",
            );
        }
        if sps.hrd().is_some() && coded.starts() && picture.period.is_none() {
            say(
                Error,
                "period",
                "the stream says its buffer, but no buffering period starts at it",
            );
        }
        if picture.late_period {
            say(
                Error,
                "first",
                "its buffering period is not the first of its messages",
            );
        }
        if (sps.hrd().is_some() || sps.pictures_say) && picture.timing.is_none() {
            say(Error, "timing", "no picture timing message");
        }
        if sps.level >= 41 && picture.slices < 4 {
            say(
                Warning,
                "slices",
                &format!(
                    "{} slices; a Blu-ray's video at level 4.1 has four or more",
                    picture.slices
                ),
            );
        }
        if picture.mixed {
            say(Warning, "mixed", "its slices are of more than one kind");
        }
        let next = self.coded.get(at + 1);
        if picture.ended && next.is_some_and(|next| !next.picture.idr) {
            say(
                Error,
                "ended",
                "an end of sequence behind it, but no IDR picture",
            );
        }
    }

    /// How a picture is to be shown (Table D-1) and the turns of the fields (D.2.3).
    fn check_fields(&self, found: &mut Found) {
        let mut shown: Vec<(i64, usize, usize)> = (self.coded.iter().enumerate())
            .map(|(at, coded)| (coded.pts, coded.number, at))
            .collect();
        shown.sort_unstable();
        // The parameter set of the picture before, and whether the bottom field was its last.
        let mut before: Option<(usize, bool)> = None;
        for (_, _, at) in shown {
            let Some(coded) = self.coded.get(at) else {
                continue;
            };
            let field = coded.picture.header.field;
            let how = coded.picture.timing.and_then(|(.., how)| how);
            let right = match (field, how) {
                (Some(bottom), Some(how)) => how == 1 + u32::from(bottom),
                (None, Some(how)) => matches!(how, 0 | 3..=8),
                (_, None) => true,
            };
            if !right {
                found.add(
                    Error,
                    ("timing", "pic_struct"),
                    || self.place(at),
                    || format!("its message says pic_struct {how:?}, its slices field {field:?}"),
                );
            }
            let (first, last) = match (field, how) {
                (Some(bottom), _) => (bottom, bottom),
                (None, Some(3)) => (false, true),
                (None, Some(4)) => (true, false),
                (None, Some(5)) => (false, false),
                (None, Some(6)) => (true, true),
                _ => continue,
            };
            let set = coded.picture.header.sps;
            if before == Some((set, first)) {
                found.add(
                    Warning,
                    ("timing", "turns"),
                    || self.place(at),
                    || "two fields of one parity are shown one after the other".to_string(),
                );
            }
            before = Some((set, last));
        }
    }

    /// When each picture is decoded (seconds from the first one on), as the PES packets say it: the second field of a frame
    /// is half of one later.
    pub(super) fn decoded(&self) -> Vec<f64> {
        let first = self.coded.first().map_or(0, |coded| coded.dts);
        (self.coded.iter())
            .map(|coded| seconds(coded.dts - first) + self.tick(coded) * coded.number as f64)
            .collect()
    }

    /// The sizes of the pictures (A.3.1 c and d, A.3.3 i and j; E.2.1) and how fast they come; which is the largest.
    pub(super) fn check_sizes(&self, found: &mut Found) -> Option<String> {
        let times = self.decoded();
        // How long the decoder takes for the picture before.
        let mut busy = 0.0;
        let mut largest: Option<(f64, usize, f64)> = None;
        for (at, coded) in self.coded.iter().enumerate() {
            let Some((sps, level)) = self
                .sps(coded)
                .and_then(|sps| Some((sps, level(sps.level)?)))
            else {
                continue;
            };
            let parts = if coded.picture.header.field.is_some() {
                2.0
            } else {
                1.0
            };
            let blocks = f64::from(sps.width) * f64::from(sps.height) / parts;
            let own = (blocks / level.speed).max(1.0 / (172.0 * parts));
            let needs = std::mem::replace(&mut busy, own);
            let before = at.checked_sub(1).and_then(|before| times.get(before));
            let passed = match before.zip(times.get(at)) {
                Some((before, time)) => time - before,
                None => own,
            };
            let mut say = |severity, key, message: String| {
                found.add(severity, ("level", key), || self.place(at), || message);
            };
            if passed + SAME < needs {
                let (passed, needs) = (passed * 1e3, needs * 1e3);
                say(
                    Error,
                    "speed",
                    format!(
                        "{passed:.2} ms after the one before it, for which the level takes {needs:.2} ms"
                    ),
                );
            }
            // (384 samples a macroblock.)
            let most = 384.0 * level.speed * (passed + SAME) / level.compression;
            let bytes = coded.picture.slice_bits as f64 / 8.0;
            let of_most = bytes / most.max(1.0);
            if largest.is_none_or(|(other, ..)| of_most > other) {
                largest = Some((of_most, at, bytes));
            }
            if bytes > most {
                say(
                    Error,
                    "compression",
                    format!("{bytes:.0} bytes; the level allows {most:.0}"),
                );
            }
            let share = sps.limits.map_or(2, |limits| limits.bytes);
            let said = blocks * 384.0 / f64::from(share.max(1));
            if share > 0 && bytes > said {
                say(
                    Warning,
                    "share",
                    format!("{bytes:.0} bytes; its parameter set says {said:.0} at the most"),
                );
            }
        }
        largest.map(|(of_most, at, bytes)| {
            format!(
                "the largest picture for its time is {} with {bytes:.0} bytes, {:.0} % of what the level allows",
                self.place(at),
                of_most * 100.0
            )
        })
    }

    /// How far it is from one picture a player can start at to the next.
    fn check_groups(&self, found: &mut Found) {
        let starts = self.coded.iter().enumerate();
        let starts: Vec<(usize, &Coded)> = starts.filter(|(_, coded)| coded.starts()).collect();
        for &[(at, one), (next, other)] in starts.array_windows() {
            let long = seconds(other.dts - one.dts);
            let said = self.sps(one).and_then(Sps::hrd).map(|hrd| hrd.rate);
            let rate = said.unwrap_or_else(|| {
                let own = self.coded.get(at..next).unwrap_or_default();
                let bits: i64 = own.iter().map(|coded| coded.picture.bits).sum();
                (bits as f64 / long.max(0.04)) as i64
            });
            let most = if rate > SLOW_RATE {
                GROUPS[0]
            } else {
                GROUPS[1]
            };
            if long > most {
                found.add(
                    Warning,
                    ("level", "group"),
                    || self.place(at),
                    || format!("{long:.3} s to the next picture a player can start at; a Blu-ray has {most:.0} at this rate"),
                );
            }
        }
    }

    fn describe(&self) -> Vec<String> {
        let Some((first, sps)) = self
            .coded
            .first()
            .and_then(|coded| Some((coded, self.sps(coded)?)))
        else {
            return Vec::new();
        };
        let frames = self.coded.iter().filter(|coded| coded.number == 0);
        let fields = frames
            .clone()
            .filter(|coded| coded.picture.header.field.is_some());
        let starts: Vec<&Coded> = self.coded.iter().filter(|coded| coded.starts()).collect();
        let open = starts.iter().filter(|coded| !coded.picture.idr);
        let apart = starts.array_windows().map(|[one, next]| next.dts - one.dts);
        let slices = self.coded.iter().map(|coded| coded.picture.slices);
        let ended = self.coded.last().is_some_and(|last| last.picture.ended);
        let bits: i64 = self.coded.iter().map(|coded| coded.picture.bits).sum();
        let long = self.coded.last().map_or(0, |last| last.dts - first.dts);
        let says = sps
            .nal_hrd
            .as_ref()
            .map_or("does not say its buffer".to_string(), |hrd| {
                format!(
                    "says {:.1} Mbit/s{} and a buffer of {:.1} Mbit",
                    hrd.rate as f64 / 1e6,
                    if hrd.constant { " all the time" } else { "" },
                    hrd.size as f64 / 1e6
                )
            });
        vec![
            describe_set(sps, self.sets.sps.len()),
            format!(
                "{} frames, {} as two fields; {} to start at ({} open), {:.3} s apart at the most; {} to {} slices{}",
                frames.count(),
                fields.count(),
                starts.len(),
                open.count(),
                apart.max().map_or(0.0, seconds),
                slices.clone().min().unwrap_or(0),
                slices.max().unwrap_or(0),
                if ended { "; an end of sequence" } else { "" },
            ),
            format!(
                "{:.2} Mbit/s on average; {says}",
                bits as f64 / seconds(long).max(0.04) / 1e6
            ),
        ]
    }
}

pub(super) fn seconds(ticks: i64) -> f64 {
    ticks as f64 / 90_000.0
}

fn describe_set(sps: &Sps, sets: usize) -> String {
    let (wide, tall) = sps.shown();
    let shape = sps
        .aspect
        .map_or("?".to_string(), |(x, y)| format!("{x}:{y}"));
    let colours = sps
        .colours
        .map_or("not said".to_string(), |(a, b, c)| format!("{a}/{b}/{c}"));
    let rate = sps.tick().map_or(0.0, |tick| 0.5 / tick);
    let fixed = sps.clock.is_some_and(|(.., fixed)| fixed);
    let scan = match (sps.frames_only, sps.mbaff) {
        (true, _) => "frames only",
        (false, false) => "fields",
        (false, true) => "fields, MBAFF",
    };
    format!(
        "H.264 profile {} level {:.1}, {wide}x{tall}, {rate:.3} a second{}, {scan}, pixels {shape}, colours {colours}{}; parameter sets: {sets}",
        sps.profile,
        f64::from(sps.level) / 10.0,
        if fixed { "" } else { " (not fixed)" },
        if sps.full_range { " (full range)" } else { "" },
    )
}

fn check_set(sps: &Sps, found: &mut Found) {
    let mut say = |severity, key, message: String| {
        found.add(
            severity,
            ("level", key),
            || "sequence parameter set".to_string(),
            || message,
        );
    };
    let of_level = f64::from(sps.level) / 10.0;
    let limit = level(sps.level).filter(|_| sps.level <= 41 && matches!(sps.profile, 77 | 100));
    let Some(limit) = limit else {
        say(
            Error,
            "profile",
            format!(
                "profile {} at level {of_level:.1}; a Blu-ray's is Main or High, 3.0 to 4.1",
                sps.profile
            ),
        );
        return;
    };
    let frame = sps.width.saturating_mul(sps.height);
    if frame > limit.frame {
        say(
            Error,
            "frame",
            format!("{frame} macroblocks; the level has {}", limit.frame),
        );
    }
    if !sps.direct_8x8 {
        say(
            Error,
            "direct",
            "direct_8x8_inference_flag is not set".to_string(),
        );
    }
    let allowed = frames_allowed(sps);
    let kept = sps.limits.map_or(allowed, |limits| limits.kept);
    if sps.references > kept || kept > allowed {
        say(
            Error,
            "frames",
            format!(
                "{} pictures to refer to and {kept} to keep; the level has {allowed}",
                sps.references
            ),
        );
    }
    let fixed = sps.clock.is_some_and(|(.., fixed)| fixed);
    if !fixed || sps.low_delay {
        say(
            Warning,
            "clock",
            "the stream does not say that its pictures are shown at a fixed rate".to_string(),
        );
    }
}

/// The rate and the buffer the stream says, against its level's and a Blu-ray's.
fn check_hrd(sps: &Sps, found: &mut Found) {
    let mut say = |severity, key, message: String| {
        found.add(
            severity,
            ("buffer", key),
            || "sequence parameter set".to_string(),
            || message,
        );
    };
    if sps.nal_hrd.is_none() {
        say(
            Warning,
            "silent",
            "the stream does not say what buffer it needs (no HRD parameters)".to_string(),
        );
    }
    let Some(limit) = level(sps.level) else {
        return;
    };
    let (all, slices) = factors(sps);
    for (hrd, factor) in [(&sps.nal_hrd, all), (&sps.vcl_hrd, slices)] {
        let Some(hrd) = hrd else {
            continue;
        };
        let own = format!("{} bit/s and a buffer of {} bits", hrd.rate, hrd.size);
        let (rate, size) = (factor * limit.rate, factor * limit.buffer);
        if hrd.rate > rate || hrd.size > size {
            say(
                Error,
                "hrd",
                format!("{own}; the level has {rate} and {size}"),
            );
        }
        if hrd.rate > MOST_RATE || hrd.size > MOST_BUFFER {
            say(
                Error,
                "disc",
                format!("{own}; a Blu-ray has {MOST_RATE} and {MOST_BUFFER}"),
            );
        }
    }
}
