//! M6.1157 (GitHub issue #73): what a Blu-ray player's decoder needs of the video in a disc's stream files, read from
//! their bytes: the headers H.264 and MPEG-2 ask for, the buffer the video says it needs, the pictures a decoder keeps,
//! the times, and the buffers the packets go through as they arrive. All of it is from the public recommendations (ITU-T
//! H.264, H.262 and H.222.0); it shares nothing with what writes the streams.

mod avc;
mod bits;
mod buffers;
mod clip;
mod coded;
mod found;
mod h264;
mod kept;
mod mpeg2;

use super::Out;
use super::Severity::{Error, Warning};
use crate::VmError;
use crate::files::DiscFiles;
use buffers::{Buffers, CLOCK, Outcome, Sizes};
use clip::{Packet, TICKS, Unit, VIDEO_PID};
use found::Found;
use std::collections::BTreeMap;

/// The longest (27 MHz) that H.264 may wait in the buffers, and MPEG-2 (H.222.0 2.14.3.1, 2.4.2.7).
const LONGEST: [i64; 2] = [10 * CLOCK, CLOCK];
/// The longest from one clock to the next (H.222.0 2.7.2).
const CLOCKS_APART: i64 = CLOCK / 10;
/// How far a clock may be from the arrival times (500 ns, H.222.0 2.4.2.2; the arrival times are whole ticks).
const CLOCK_OFF: i64 = 14;

/// What was found in one stream file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamFacts {
    /// The file, from the disc's root.
    pub file: String,
    /// What its video is and how full a player's buffers get, in English.
    pub lines: Vec<String>,
}

/// Checks the video of every stream file of `files` (a `BDMV` folder's).
pub(super) fn check(files: &DiscFiles, out: &mut Out) {
    let mut names: Vec<String> = files.names("STREAM");
    names.retain(|name| name.to_ascii_lowercase().ends_with(".m2ts"));
    names.sort();
    for name in names {
        let path = format!("STREAM/{name}");
        let shown = format!("BDMV/{path}");
        let mut found = Found::default();
        match check_clip(files, &path, entries(files, &name), &mut found) {
            Ok(lines) => {
                out.count("streams", 1);
                out.streams.push(StreamFacts {
                    file: shown.clone(),
                    lines,
                });
            }
            Err(error) => out.error("unreadable", &shown, "", format!("cannot be read: {error}")),
        }
        found.report(&shown, out);
    }
}

/// The entry points of the stream file `name` in its clip information: the source packet and the time (90 kHz).
fn entries(files: &DiscFiles, name: &str) -> Option<BTreeMap<u64, u64>> {
    let number = name.get(..5)?;
    let data = files
        .read(&format!("CLIPINF/{number}.clpi"), super::bd::NAV_LIMIT)
        .ok()?;
    let info = disccraft_bdmv::clpi::read_clpi(&data).ok()?;
    let entries = info.ep_map.iter();
    Some(
        entries
            .map(|entry| (u64::from(entry.spn), entry.pts))
            .collect(),
    )
}

/// The video's kind, and its pictures.
enum Video {
    Avc(Box<avc::Avc>),
    Mpeg2(Box<mpeg2::Mpeg2>),
}

impl Video {
    fn take(&mut self, unit: &Unit, found: &mut Found) -> bool {
        match self {
            Self::Avc(avc) => avc.take((unit.pts, unit.dts), &unit.data, found),
            Self::Mpeg2(mpeg2) => mpeg2.take(unit.dts, &unit.data, found),
        }
    }

    fn sizes(&self) -> Option<Sizes> {
        match self {
            Self::Avc(avc) => avc.sets.sps.first().and_then(avc::sizes),
            Self::Mpeg2(mpeg2) => mpeg2.sizes(),
        }
    }

    fn check(&self, found: &mut Found) -> Vec<String> {
        match self {
            Self::Avc(avc) => avc.check(found),
            Self::Mpeg2(mpeg2) => mpeg2.check(found),
        }
    }
}

/// What happens to the buffers: a picture starts (its number, when it is decoded), or a packet brings so many bytes.
enum Event {
    Begins(usize, i64, i64),
    Brings(i64, usize),
}

/// A clip on its way through the decoder.
struct Reading<'a> {
    video: Video,
    found: &'a mut Found,
    /// The clock less the arrival times.
    base: i64,
    unit: Option<Unit>,
    units: usize,
    /// `None` until the first picture, which says how large they are, is in; what came before that.
    buffers: Option<Buffers>,
    early: Vec<Event>,
    entries: Option<BTreeMap<u64, u64>>,
    /// The entry points that are pictures a player can start at.
    reached: usize,
    last_clock: Option<i64>,
    clocks_apart: i64,
    clock_off: i64,
}

impl Reading<'_> {
    fn packet(&mut self, packet: &Packet<'_>) {
        let now = packet.at.saturating_add(self.base);
        if let Some(clock) = packet.clock {
            self.clock_off = self.clock_off.max((clock - now).abs());
            if let Some(last) = self.last_clock.replace(clock) {
                self.clocks_apart = self.clocks_apart.max(clock - last);
            }
        }
        if packet.pid != VIDEO_PID {
            return;
        }
        let mut payload = packet.payload;
        if packet.begins {
            self.finish();
            let Some(header) = clip::pes_header(payload) else {
                return;
            };
            let (Some(pts), Some(dts)) = (header.pts, header.dts) else {
                self.found.add(
                    Error,
                    ("timing", "no time"),
                    || format!("source packet {}", packet.index),
                    || "a PES packet of the video without a time".to_string(),
                );
                return;
            };
            payload = payload.get(header.payload..).unwrap_or_default();
            self.unit = Some(Unit {
                packet: packet.index,
                pts,
                dts,
                data: Vec::new(),
            });
            self.event(Event::Begins(self.units, now, dts * TICKS));
            self.units += 1;
        }
        if let Some(unit) = self.unit.as_mut() {
            unit.data.extend_from_slice(payload);
            self.event(Event::Brings(now, payload.len()));
        }
    }

    fn event(&mut self, event: Event) {
        match self.buffers.as_mut() {
            Some(buffers) => happen(buffers, &event),
            None => self.early.push(event),
        }
    }

    /// The video of the PES packet that came in is whole.
    fn finish(&mut self) {
        let Some(unit) = self.unit.take() else {
            return;
        };
        let starts = self.video.take(&unit, self.found);
        if self.buffers.is_none()
            && let Some(sizes) = self.video.sizes()
        {
            let mut buffers = Buffers::new(sizes);
            for event in self.early.drain(..) {
                happen(&mut buffers, &event);
            }
            self.buffers = Some(buffers);
        }
        let Some(entry) = self
            .entries
            .as_ref()
            .and_then(|entries| entries.get(&unit.packet))
        else {
            return;
        };
        self.reached += 1;
        let place = || format!("source packet {}", unit.packet);
        if !starts {
            self.found.add(Error, ("reference", "entry"), place, || {
                "an entry point, but no picture a player can start at".to_string()
            });
        }
        // (The EP map leaves out the lowest 9 bits.)
        if i64::try_from(*entry >> 9).ok() != Some(unit.pts >> 9) {
            self.found
                .add(Error, ("reference", "entry time"), place, || {
                    format!(
                        "an entry point at {entry}, its picture at {} (90 kHz)",
                        unit.pts
                    )
                });
        }
    }
}

fn happen(buffers: &mut Buffers, event: &Event) {
    match *event {
        Event::Begins(number, now, decoded) => buffers.begin(number, now, decoded),
        Event::Brings(now, payload) => buffers.packet(now, payload),
    }
}

fn check_clip(
    files: &DiscFiles,
    name: &str,
    entries: Option<BTreeMap<u64, u64>>,
    found: &mut Found,
) -> Result<Vec<String>, VmError> {
    let size = files.size(name).unwrap_or(0);
    let (base, kind) = clip::clock_and_kind(files, name, size)?;
    let video = match kind {
        Some(0x1B) => Video::Avc(Box::default()),
        Some(0x02 | 0x01) => Video::Mpeg2(Box::default()),
        Some(other) => {
            return Ok(vec![format!(
                "video of stream type {other:#04x}: not checked"
            )]);
        }
        None => return Ok(vec!["no video".to_string()]),
    };
    let mut reading = Reading {
        video,
        found,
        base: base.unwrap_or(0),
        unit: None,
        units: 0,
        buffers: None,
        early: Vec::new(),
        entries,
        reached: 0,
        last_clock: None,
        clocks_apart: 0,
        clock_off: 0,
    };
    clip::read_packets(files, name, size, &mut |packet| {
        reading.packet(packet);
        true
    })?;
    reading.finish();
    let mut lines = reading.video.check(reading.found);
    if let Some(buffers) = reading.buffers.take() {
        let sizes = reading.video.sizes();
        let mpeg2 = matches!(reading.video, Video::Mpeg2(_));
        let outcome = buffers.end();
        lines.extend(sizes.map(|sizes| transport(&outcome, sizes, mpeg2, reading.found)));
    }
    reading.clocks();
    if let Some(entries) = &reading.entries
        && reading.reached != entries.len()
    {
        let (reached, all) = (reading.reached, entries.len());
        reading.found.add(
            Error,
            ("reference", "entries"),
            || "EP map".to_string(),
            || format!("{reached} of its {all} entry points are at the start of a picture"),
        );
    }
    Ok(lines)
}

impl Reading<'_> {
    fn clocks(&mut self) {
        let (apart, off) = (self.clocks_apart, self.clock_off);
        let mut say = |key, message: String| {
            self.found
                .add(Error, ("timing", key), || "PCR".to_string(), || message);
        };
        if self.last_clock.is_none() {
            say("no clock", "the clip has no clock".to_string());
        }
        if apart > CLOCKS_APART {
            say(
                "clocks apart",
                format!("{:.1} ms from one to the next", ms(apart)),
            );
        }
        if off > CLOCK_OFF {
            say(
                "clock off",
                format!("{:.4} ms from the arrival times", ms(off)),
            );
        }
    }
}

fn ms(ticks: i64) -> f64 {
    ticks as f64 / (CLOCK as f64 / 1e3)
}

/// What the packets do to the decoder's buffers, and a line that says it.
fn transport(outcome: &Outcome, sizes: Sizes, mpeg2: bool, found: &mut Found) -> String {
    let at = |number: usize| format!("picture packet {}", number + 1);
    let (spare, tightest) = outcome.spare.unwrap_or((0, 0));
    for number in &outcome.late {
        found.add(
            Error,
            ("transport", "late"),
            || at(*number),
            || {
                let late = ms(spare).min(0.0).abs();
                format!("not all in the buffer when it is decoded; up to {late:.1} ms late")
            },
        );
    }
    if let Some((over, when)) = outcome.over {
        found.add(
            Error,
            ("transport", "over"),
            || format!("at {:.3} s of the clock", ms(when) / 1e3),
            || {
                format!(
                    "{over} bits more than the {} and {} the buffers hold, {} packets too many",
                    sizes.elementary, sizes.multiplex, outcome.overs
                )
            },
        );
    }
    // (Encore CS6's discs do it too, where they say a low rate: the players do not mind.)
    if let Some(first) = outcome.transport_over.first() {
        found.add(
            Warning,
            ("transport", "transport buffer"),
            || format!("at {:.3} s of the clock", ms(*first) / 1e3),
            || {
                format!(
                    "{} bytes in the transport buffer of 512; {} packets too many",
                    outcome.transport_most / 8,
                    outcome.transport_over.len()
                )
            },
        );
    }
    let longest = LONGEST.get(usize::from(mpeg2)).copied().unwrap_or(CLOCK);
    if outcome.longest > longest {
        found.add(
            Warning,
            ("transport", "waits"),
            || "the clip".to_string(),
            || {
                format!(
                    "a picture waits {:.0} ms in the buffers",
                    ms(outcome.longest)
                )
            },
        );
    }
    format!(
        "from the packets the buffers hold {:.1} of {:.1} Mbit at the most, and a picture is in {:.1} ms before it is decoded at the least ({}), {:.0} ms at the most; the transport buffer holds {} bytes",
        outcome.most as f64 / 1e6,
        sizes.elementary as f64 / 1e6,
        ms(spare),
        at(tightest),
        ms(outcome.longest),
        outcome.transport_most / 8
    )
}

#[cfg(test)]
mod tests;
