//! M6.1158: the buffer messages of a recording that goes on a disc as it is, behind another one.
//!
//! The recordings of a title make one stream, whose access units leave a player's buffer at the times their messages count
//! from one buffering period to the next (ITU-T H.264 C.1.2). A recording's first picture has nothing before it and says 0,
//! so behind another recording it was to be decoded together with the picture that started that one's last period: up to a
//! second too soon, and all that follow as well. It also says how long its bits may come before it, which can be longer than
//! the time since the last bits of the picture before it ([`Joint::delays`], C.3). Both are put right in that one picture's
//! messages; everything else goes on the disc as it is.

use crate::h264_hrd::{SEI, SPS, nals};
use crate::h264_slice::{Reader, Writer, escape, message, plain, read_timing, with_timing};
use crate::h264_sps;
use crate::hd::AccessUnit;

/// The most bytes [`Joint::write`] adds: emulation prevention in the two messages.
pub const MOST_ADDED: usize = 16;

/// `initial_cpb_removal_delay` and `initial_cpb_removal_delay_offset` (90 kHz).
type Delays = (u32, u32);

/// What a recording's parameter set says of the buffer.
#[derive(Debug, Clone, PartialEq)]
struct Says {
    /// The rates (bit/s) at which the buffer of the NAL units, and the one of the VCL ones, are filled at the most, and
    /// whether they are all the time.
    buffers: Vec<(u64, bool)>,
    /// The bits of the two delays of a buffering period, and of a picture's two.
    initial: u8,
    delays: (u8, u8),
    /// A clock tick (90 kHz).
    tick: f64,
}

impl Says {
    /// The first parameter set of the access unit `unit`; `None` without HRD parameters, or with those of more than one
    /// delivery.
    fn of(unit: &[u8]) -> Option<Self> {
        let nals = nals(unit, true);
        let set = nals.iter().find(|nal| nal.kind == SPS)?;
        let set = unit.get(set.start..set.end)?;
        let sps = h264_sps::parse(set.get(1..)?)?;
        let (units, scale) = sps
            .timing
            .filter(|(units, scale)| *units > 0 && *scale > 0)?;
        let whole = plain(set, usize::MAX).bytes;
        let at = h264_sps::hrd_place(set.get(1..)?)?.checked_add(8)?;
        let mut bits = Reader { data: &whole, at };
        let mut buffers = Vec::new();
        let mut lengths = None;
        for _ in 0..2 {
            if !bits.bit()? {
                continue;
            }
            // cpb_cnt_minus1
            if bits.ue()? != 0 {
                return None;
            }
            let scale = bits.read(4)?;
            let _size_scale = bits.read(4)?;
            let rate = (u64::from(bits.ue()?) + 1) << (6 + scale);
            let _size = bits.ue()?;
            buffers.push((rate, bits.bit()?));
            let mut length = || u8::try_from(bits.read(5)?).ok().map(|less| less + 1);
            lengths = Some((length()?, (length()?, length()?)));
            let _clock = bits.read(5)?;
        }
        let (initial, delays) = lengths?;
        Some(Self {
            buffers,
            initial,
            delays,
            tick: f64::from(units) / f64::from(scale) * 90_000.0,
        })
    }

    /// The two delays of each buffer in the buffering period message (D.1.2) of the SEI NAL unit `nal`.
    fn period(&self, nal: &[u8]) -> Option<Vec<Delays>> {
        let whole = plain(nal, usize::MAX).bytes;
        let mut bits = message(&whole, 0)?;
        let _set = bits.ue()?;
        (self.buffers.iter())
            .map(|_| Some((bits.read(self.initial)?, bits.read(self.initial)?)))
            .collect()
    }

    /// The SEI NAL unit `nal` with `delays` in its buffering period message.
    fn with_period(&self, nal: &[u8], delays: &[Delays]) -> Option<Vec<u8>> {
        let whole = plain(nal, usize::MAX).bytes;
        let mut bits = message(&whole, 0)?;
        let _set = bits.ue()?;
        let mut changed = Writer::default();
        changed.copy(&whole, 0, bits.at);
        for (delay, offset) in delays {
            changed.write(*delay, self.initial);
            changed.write(*offset, self.initial);
            let _own = (bits.read(self.initial)?, bits.read(self.initial)?);
        }
        changed.copy(&whole, bits.at, whole.len().checked_mul(8)?);
        let mut out = Vec::with_capacity(nal.len().saturating_add(MOST_ADDED));
        escape(&mut out, &changed.bytes, &mut 0);
        Some(out)
    }
}

/// The buffering period an access unit (Annex B) starts.
fn period_of(unit: &[u8], says: &Says) -> Option<Vec<Delays>> {
    (nals(unit, true).iter())
        .filter(|nal| nal.kind == SEI)
        .find_map(|nal| says.period(unit.get(nal.start..nal.end)?))
}

/// How long (90 kHz) after it is decoded the picture of the access unit `unit` is shown, as its own message says
/// (`dpb_output_delay`, D.2.3), in a stream whose parameter set is in the access unit `first` (both Annex B). `None` when the
/// stream does not say its buffer, or the picture nothing.
#[must_use]
pub fn shown_after(first: &[u8], unit: &[u8]) -> Option<i64> {
    let says = Says::of(first)?;
    let (_, shown, _) = (nals(unit, true).iter())
        .filter(|nal| nal.kind == SEI)
        .find_map(|nal| read_timing(unit.get(nal.start..nal.end)?, says.delays))?;
    // (At most 32 bits of ticks; `as` saturates.)
    Some((f64::from(shown) * says.tick).round() as i64)
}

/// How long (90 kHz) before `time` the last bit of `units` is in a buffer filled at `rate`, `constant`ly or not, when the
/// first of them starts a period of `delays` (C.1.1).
fn in_before(
    units: &[AccessUnit],
    (rate, constant): (u64, bool),
    (delay, offset): Delays,
    time: i64,
) -> Option<f64> {
    let mut comes = units.first()?.dts as f64 - f64::from(delay);
    let earliest = f64::from(delay) + f64::from(offset);
    for (number, unit) in units.iter().enumerate() {
        if number > 0 && !constant {
            comes = comes.max(unit.dts as f64 - earliest);
        }
        comes += f64::from(unit.len) * 8.0 / rate as f64 * 90_000.0;
    }
    Some(time as f64 - comes)
}

/// What the first picture of a recording says when another is before it.
#[derive(Debug, Clone, PartialEq)]
pub struct Joint {
    says: Says,
    /// `cpb_removal_delay`: the clock ticks since the picture that starts the buffering period before it.
    removed: u32,
    /// The two delays of the buffering period it starts: no longer than since the last bits of the picture before it came,
    /// and as much together as they were. `None` when it starts none.
    delays: Option<Vec<Delays>>,
}

impl Joint {
    /// The recording whose first access unit is `unit`, decoded at `time` (90 kHz), behind another one, whose last buffering
    /// period starts with the access unit `period` and has `units`. `None` when one of them says nothing of its buffer (or of
    /// more than one way to fill it), or when it is right as it is.
    #[must_use]
    pub fn new(
        (period, units): (&[u8], &[AccessUnit]),
        (unit, time): (&[u8], i64),
    ) -> Option<Self> {
        let before = Says::of(period)?;
        let began = period_of(period, &before)?;
        let says = Says::of(unit)?;
        let ticks = (time.checked_sub(units.first()?.dts)? as f64 / says.tick).round();
        // (A length of 32 bits has no number too large for it.)
        let most = 1_u64.checked_shl(says.delays.0.into())? as f64;
        if !(0.0..most).contains(&ticks) {
            return None;
        }
        let passed = (before.buffers.iter().zip(&began))
            .filter_map(|(buffer, delays)| in_before(units, *buffer, *delays, time))
            .fold(f64::MAX, f64::min);
        let delays = period_of(unit, &says).map(|own| {
            let shorter = |(delay, offset): Delays| {
                // (Nothing is right when the bits before it come too late themselves.)
                let room = if passed >= 1.0 { passed as u32 } else { delay };
                let less = delay.min(room);
                (less, offset.saturating_add(delay - less))
            };
            own.into_iter().map(shorter).collect()
        });
        Some(Self {
            says,
            removed: ticks as u32,
            delays,
        })
        .filter(|joint| joint.write(unit).is_some_and(|made| made != unit))
    }

    /// The recording's first access unit, `unit` (Annex B), with the messages put right. `None` when it cannot be read.
    #[must_use]
    pub fn write(&self, unit: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(unit.len().checked_add(MOST_ADDED)?);
        let (mut begun, mut timed) = (self.delays.is_none(), false);
        for nal in nals(unit, true) {
            let bytes = unit.get(nal.start..nal.end)?;
            out.extend_from_slice(unit.get(nal.from..nal.start)?);
            let mut own = None;
            if nal.kind == SEI && !begun {
                let delays = self.delays.as_deref().unwrap_or_default();
                own = self.says.with_period(bytes, delays);
                begun = own.is_some();
            }
            if nal.kind == SEI && !timed {
                let now = own.as_deref().unwrap_or(bytes);
                if let Some((_, shown, _)) = read_timing(now, self.says.delays) {
                    own = with_timing(now, self.says.delays, (self.removed, shown));
                    timed = own.is_some();
                }
            }
            out.extend_from_slice(own.as_deref().unwrap_or(bytes));
        }
        (begun && timed).then_some(out)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::{Joint, MOST_ADDED, Says, period_of, shown_after};
    use crate::h264_hrd::tests::{first_unit, index};
    use crate::h264_hrd::{Hrd, SEI, nals, parameter_set};
    use crate::h264_slice::read_timing;
    use crate::hd::AccessUnit;

    /// The bytes of a recording's first access unit that says its buffer (40 Mbit/s, the two delays 67,500 together), and
    /// its pictures of 23.976 a second in groups of 12, the first of `first` bytes.
    fn recording(first: u32) -> (Vec<u8>, Vec<AccessUnit>) {
        let mut sizes = [20_000; 24];
        sizes[0] = first;
        sizes[12] = first;
        let units = index(&sizes, 12);
        let unit = first_unit();
        let hrd = Hrd::new(&parameter_set(&unit).unwrap(), &units).unwrap();
        (hrd.write(0, &unit).unwrap(), units)
    }

    /// `cpb_removal_delay` and `dpb_output_delay` of `unit`, and the delays of its period.
    fn said(unit: &[u8]) -> ((u32, u32), Vec<(u32, u32)>) {
        let says = Says::of(unit).unwrap();
        let timing = (nals(unit, true).iter())
            .filter(|nal| nal.kind == SEI)
            .find_map(|nal| read_timing(&unit[nal.start..nal.end], says.delays))
            .unwrap();
        ((timing.0, timing.1), period_of(unit, &says).unwrap())
    }

    #[test]
    fn a_recording_behind_another_counts_from_its_last_period() {
        let (unit, units) = recording(100_000);
        assert_eq!(said(&unit), ((0, 2), vec![(67_500, 0); 2]));
        // Twelve pictures of two ticks after the one that starts the last period; they are 320,000 bytes, which take 64 ms,
        // and the last of them comes when it may, 67,500 before it is decoded: 20,000 bytes are 360 of the 90 kHz.
        let time = units[23].dts + 3_754;
        let joint = Joint::new((&unit, &units[12..]), (&unit, time)).unwrap();
        let made = joint.write(&unit).unwrap();
        assert_eq!(said(&made), ((24, 2), vec![(67_500, 0); 2]));
        assert!(made.len() <= unit.len() + MOST_ADDED);
        // All else is as it was.
        let others = |unit: &[u8]| -> Vec<Vec<u8>> {
            (nals(unit, true).iter())
                .filter(|nal| nal.kind != SEI)
                .map(|nal| unit[nal.from..nal.end].to_vec())
                .collect()
        };
        assert_eq!(others(&made), others(&unit));
    }

    #[test]
    fn its_bits_do_not_come_before_the_last_ones_are_in() {
        let (unit, mut units) = recording(100_000);
        // The last picture is 2,000,000 bytes: 400 ms, and it is decoded 41.7 ms (3,754) before the next recording's first.
        units[23].len = 2_000_000;
        let time = units[23].dts + 3_754;
        let joint = Joint::new((&unit, &units[12..]), (&unit, time)).unwrap();
        let (_, delays) = said(&joint.write(&unit).unwrap());
        let passed = 67_500 + 3_754 - 36_000;
        assert_eq!(delays, [(passed, 67_500 - passed); 2]);
    }

    #[test]
    fn what_is_right_or_says_nothing_is_left_alone() {
        let (unit, units) = recording(100_000);
        // No ticks after a period that starts with it, and as long a first delay.
        let joint = Joint::new((&unit, &units[12..]), (&unit, units[23].dts + 3_754)).unwrap();
        let made = joint.write(&unit).unwrap();
        let again = Joint::new((&unit, &units[12..]), (&made, units[23].dts + 3_754));
        assert_eq!(again, None);
        // (An encode without the messages.)
        let bare = first_unit();
        let time = units[23].dts + 3_754;
        assert_eq!(Joint::new((&bare, &units[12..]), (&unit, time)), None);
        assert_eq!(Joint::new((&unit, &units[12..]), (&bare, time)), None);
        assert_eq!(Joint::new((&unit, &[]), (&unit, time)), None);
        assert_eq!(Joint::new((&unit, &units[12..]), (&unit, i64::MIN)), None);
        assert_eq!(Joint::new((&[], &units), (&[0, 0, 1], 0)), None);
        // One picture of 23.976 a second.
        assert_eq!(shown_after(&unit, &unit), Some(3_754));
        assert_eq!(shown_after(&bare, &unit), None);
        assert_eq!(shown_after(&unit, &bare), None);
    }

    #[test]
    fn hostile_units_never_panic() {
        let (unit, units) = recording(100_000);
        let time = units[23].dts + 3_754;
        let joint = Joint::new((&unit, &units[12..]), (&unit, time)).unwrap();
        for at in 0..unit.len() {
            for bit in 0..8 {
                let mut broken = unit.clone();
                broken[at] ^= 1 << bit;
                let _ = Joint::new((&broken, &units[12..]), (&unit, time));
                let _ = Joint::new((&unit, &units[12..]), (&broken, time));
                let _ = joint.write(&broken);
                let _ = shown_after(&broken, &unit);
                let _ = shown_after(&unit, &broken);
            }
            let _ = joint.write(&unit[..at]);
        }
    }
}
