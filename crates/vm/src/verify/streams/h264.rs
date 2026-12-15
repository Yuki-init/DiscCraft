//! What the headers of H.264 video say (ITU-T H.264 7.3, E.1 and D.1), picture by picture.

use super::bits::{Bits, Nal, nals};

/// `hrd_parameters()` (E.1.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hrd {
    /// The first buffer's rate (bit/s) and size (bits), and whether it is filled all the time.
    pub(super) rate: i64,
    pub(super) size: i64,
    pub(super) constant: bool,
    buffers: u32,
    /// The bits of the initial delays, and of a picture's two.
    initial: u32,
    delays: (u32, u32),
}

/// `bitstream_restriction_flag` and what is behind it (E.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Limits {
    /// `max_bytes_per_pic_denom`.
    pub(super) bytes: u32,
    /// `max_num_reorder_frames` and `max_dec_frame_buffering`.
    pub(super) reordered: u32,
    pub(super) kept: u32,
}

impl Limits {
    fn read(bits: &mut Bits<'_>) -> Option<Self> {
        bits.skip(1)?;
        let bytes = bits.ue()?;
        let _others = (bits.ue()?, bits.ue()?, bits.ue()?);
        Some(Self {
            bytes,
            reordered: bits.ue()?,
            kept: bits.ue()?,
        })
    }
}

/// A sequence parameter set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Sps {
    pub(super) id: u32,
    pub(super) profile: u32,
    pub(super) level: u32,
    pub(super) frame_num_bits: u32,
    order_type: u32,
    order_bits: u32,
    order_always_zero: bool,
    pub(super) references: u32,
    pub(super) gaps: bool,
    /// Macroblocks, of a frame.
    pub(super) width: u32,
    pub(super) height: u32,
    /// The lines and columns that are not shown.
    pub(super) cropped: (u32, u32),
    pub(super) frames_only: bool,
    pub(super) mbaff: bool,
    pub(super) direct_8x8: bool,
    pub(super) aspect: Option<(u32, u32)>,
    /// The primaries, the transfer function and the matrix.
    pub(super) colours: Option<(u32, u32, u32)>,
    pub(super) full_range: bool,
    /// `num_units_in_tick`, `time_scale` and `fixed_frame_rate_flag`.
    pub(super) clock: Option<(u32, u32, bool)>,
    pub(super) nal_hrd: Option<Hrd>,
    pub(super) vcl_hrd: Option<Hrd>,
    pub(super) low_delay: bool,
    pub(super) pictures_say: bool,
    pub(super) limits: Option<Limits>,
}

/// The shapes of `aspect_ratio_idc` 1 to 16 (Table E-1).
const SHAPES: [(u32, u32); 16] = [
    (1, 1),
    (12, 11),
    (10, 11),
    (16, 11),
    (40, 33),
    (24, 11),
    (20, 11),
    (32, 11),
    (80, 33),
    (18, 11),
    (15, 11),
    (64, 33),
    (160, 99),
    (4, 3),
    (3, 2),
    (2, 1),
];

fn skip_scaling_list(bits: &mut Bits<'_>, size: u32) -> Option<()> {
    let (mut last, mut next) = (8_i32, 8_i32);
    for _ in 0..size {
        if next != 0 {
            next = (last + bits.se()?).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

impl Sps {
    /// Reads a NAL unit of type 7 (7.3.2.1.1).
    pub(super) fn parse(nal: &Nal<'_>) -> Option<Self> {
        let payload = nal.payload(1024);
        let mut bits = Bits::new(&payload);
        let profile = bits.read(8)?;
        bits.skip(8)?;
        let level = bits.read(8)?;
        let id = bits.ue()?;
        let mut sps = Self {
            id,
            profile,
            level,
            ..Self::default()
        };
        if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128) {
            sps.formats(&mut bits)?;
        }
        sps.frame_num_bits = bits.ue().filter(|more| *more <= 12)? + 4;
        sps.order(&mut bits)?;
        sps.references = bits.ue()?;
        sps.gaps = bits.bit()?;
        sps.width = bits.ue()?.checked_add(1)?;
        let height = bits.ue()?.checked_add(1)?;
        sps.frames_only = bits.bit()?;
        sps.height = height.checked_mul(if sps.frames_only { 1 } else { 2 })?;
        if !sps.frames_only {
            sps.mbaff = bits.bit()?;
        }
        sps.direct_8x8 = bits.bit()?;
        if bits.bit()? {
            let (left, right) = (bits.ue()?, bits.ue()?);
            let (top, bottom) = (bits.ue()?, bits.ue()?);
            let lines = if sps.frames_only { 2 } else { 4 };
            sps.cropped = (
                left.checked_add(right)?.checked_mul(2)?,
                top.checked_add(bottom)?.checked_mul(lines)?,
            );
        }
        if bits.bit()? {
            sps.usability(&mut bits)?;
        }
        Some(sps)
    }

    fn formats(&mut self, bits: &mut Bits<'_>) -> Option<()> {
        let chroma = bits.ue()?;
        if chroma == 3 {
            bits.skip(1)?;
        }
        let _depths = (bits.ue()?, bits.ue()?);
        bits.skip(1)?;
        if bits.bit()? {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if bits.bit()? {
                    skip_scaling_list(bits, if list < 6 { 16 } else { 64 })?;
                }
            }
        }
        Some(())
    }

    fn order(&mut self, bits: &mut Bits<'_>) -> Option<()> {
        self.order_type = bits.ue()?;
        match self.order_type {
            0 => self.order_bits = bits.ue().filter(|more| *more <= 12)? + 4,
            1 => {
                self.order_always_zero = bits.bit()?;
                let _offsets = (bits.se()?, bits.se()?);
                for _ in 0..bits.ue().filter(|count| *count < 256)? {
                    let _offset = bits.se()?;
                }
            }
            _ => {}
        }
        Some(())
    }

    /// `vui_parameters()` (E.1.1).
    fn usability(&mut self, bits: &mut Bits<'_>) -> Option<()> {
        if bits.bit()? {
            let kind = bits.read(8)?;
            self.aspect = if kind == 255 {
                Some((bits.read(16)?, bits.read(16)?))
            } else {
                (kind as usize)
                    .checked_sub(1)
                    .and_then(|at| SHAPES.get(at).copied())
            };
        }
        if bits.bit()? {
            bits.skip(1)?;
        }
        if bits.bit()? {
            bits.skip(3)?;
            self.full_range = bits.bit()?;
            if bits.bit()? {
                self.colours = Some((bits.read(8)?, bits.read(8)?, bits.read(8)?));
            }
        }
        if bits.bit()? {
            let _places = (bits.ue()?, bits.ue()?);
        }
        if bits.bit()? {
            self.clock = Some((bits.read(32)?, bits.read(32)?, bits.bit()?));
        }
        self.nal_hrd = hrd(bits)?;
        self.vcl_hrd = hrd(bits)?;
        if self.nal_hrd.is_some() || self.vcl_hrd.is_some() {
            self.low_delay = bits.bit()?;
        }
        self.pictures_say = bits.bit()?;
        if bits.bit()? {
            self.limits = Some(Limits::read(bits)?);
        }
        Some(())
    }

    /// How long a tick of the clock is (seconds).
    pub(super) fn tick(&self) -> Option<f64> {
        let (units, scale, _) = self.clock?;
        (units > 0 && scale > 0).then(|| f64::from(units) / f64::from(scale))
    }

    /// The size shown.
    pub(super) fn shown(&self) -> (u32, u32) {
        (
            (self.width * 16).saturating_sub(self.cropped.0),
            (self.height * 16).saturating_sub(self.cropped.1),
        )
    }

    /// Any HRD parameters: those that say how long the delays of the messages are (the two are alike, E.2.2).
    pub(super) fn hrd(&self) -> Option<&Hrd> {
        self.nal_hrd.as_ref().or(self.vcl_hrd.as_ref())
    }
}

/// The flag before HRD parameters, and them if it is set.
fn hrd(bits: &mut Bits<'_>) -> Option<Option<Hrd>> {
    if !bits.bit()? {
        return Some(None);
    }
    let buffers = bits.ue().filter(|more| *more < 32)? + 1;
    let (rate_scale, size_scale) = (bits.read(4)?, bits.read(4)?);
    let mut first = None;
    for _ in 0..buffers {
        let rate = (i64::from(bits.ue()?) + 1) << (6 + rate_scale);
        let size = (i64::from(bits.ue()?) + 1) << (4 + size_scale);
        let constant = bits.bit()?;
        first = first.or(Some((rate, size, constant)));
    }
    let (rate, size, constant) = first?;
    let initial = bits.read(5)? + 1;
    let delays = (bits.read(5)? + 1, bits.read(5)? + 1);
    bits.skip(5)?;
    Some(Some(Hrd {
        rate,
        size,
        constant,
        buffers,
        initial,
        delays,
    }))
}

/// What a slice's header needs of a picture parameter set (7.3.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pps {
    id: u32,
    sps: u32,
    bottom_present: bool,
    weighted: bool,
    weighted_b: u32,
    active: [u32; 2],
    redundant: bool,
}

impl Pps {
    pub(super) fn parse(nal: &Nal<'_>) -> Option<Self> {
        let payload = nal.payload(256);
        let mut bits = Bits::new(&payload);
        let (id, sps) = (bits.ue()?, bits.ue()?);
        bits.skip(1)?;
        let bottom_present = bits.bit()?;
        if bits.ue()? != 0 {
            return None;
        }
        let active = [bits.ue()? + 1, bits.ue()? + 1];
        let weighted = bits.bit()?;
        let weighted_b = bits.read(2)?;
        let _quantisers = (bits.se()?, bits.se()?, bits.se()?);
        bits.skip(2)?;
        Some(Self {
            id,
            sps,
            bottom_present,
            weighted,
            weighted_b,
            active,
            redundant: bits.bit()?,
        })
    }
}

/// A marking operation (7.4.3.3), with its first number.
pub(super) type Operation = (u32, u32, u32);

/// What the first slice's header says of its picture (7.3.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Header {
    first: u32,
    /// 0 P, 1 B, 2 I.
    pub(super) kind: u32,
    pub(super) sps: usize,
    pub(super) frame_num: u32,
    /// A field, the bottom one or not.
    pub(super) field: Option<bool>,
    pub(super) references: [u32; 2],
    pub(super) long_term: bool,
    pub(super) operations: Vec<Operation>,
}

/// The sets of a stream as they come.
#[derive(Debug, Default)]
pub(super) struct Sets {
    /// Each one that came and is not the same as another, and which of them has each number now.
    pub(super) sps: Vec<Sps>,
    current: Vec<(u32, usize)>,
    pps: Vec<Pps>,
}

impl Sets {
    fn take(&mut self, nal: &Nal<'_>) -> Option<()> {
        if nal.kind() == 7 {
            let sps = Sps::parse(nal)?;
            let id = sps.id;
            let at = self.sps.iter().position(|known| *known == sps);
            let at = at.unwrap_or_else(|| {
                self.sps.push(sps);
                self.sps.len() - 1
            });
            self.current.retain(|(known, _)| *known != id);
            self.current.push((id, at));
        } else {
            let pps = Pps::parse(nal)?;
            self.pps.retain(|known| known.id != pps.id);
            self.pps.push(pps);
        }
        Some(())
    }

    fn header(&self, nal: &Nal<'_>) -> Option<Header> {
        let payload = nal.payload(512);
        let mut bits = Bits::new(&payload);
        let (first, kind) = (bits.ue()?, bits.ue()? % 5);
        let id = bits.ue()?;
        let pps = self.pps.iter().find(|pps| pps.id == id)?;
        let sps_at = self.current.iter().find(|(id, _)| *id == pps.sps)?.1;
        let sps = self.sps.get(sps_at)?;
        let mut header = Header {
            first,
            kind,
            sps: sps_at,
            frame_num: bits.read(sps.frame_num_bits)?,
            ..Header::default()
        };
        if !sps.frames_only && bits.bit()? {
            header.field = Some(bits.bit()?);
        }
        let idr = nal.kind() == 5;
        if idr {
            let _id = bits.ue()?;
        }
        header.order(&mut bits, sps, pps)?;
        if pps.redundant {
            let _count = bits.ue()?;
        }
        header.lists(&mut bits, pps)?;
        if nal.reference() != 0 {
            header.marking(&mut bits, idr)?;
        }
        Some(header)
    }
}

impl Header {
    fn order(&self, bits: &mut Bits<'_>, sps: &Sps, pps: &Pps) -> Option<()> {
        let bottom = pps.bottom_present && self.field.is_none();
        if sps.order_type == 0 {
            bits.skip(sps.order_bits as usize)?;
        }
        if sps.order_type == 1 && !sps.order_always_zero {
            let _delta = bits.se()?;
        }
        if bottom && (sps.order_type == 0 || sps.order_type == 1 && !sps.order_always_zero) {
            let _delta = bits.se()?;
        }
        Some(())
    }

    /// How many references each list has, the changes of the lists and the weights (7.3.3.1, 7.3.3.2).
    fn lists(&mut self, bits: &mut Bits<'_>, pps: &Pps) -> Option<()> {
        if self.kind == 1 {
            bits.skip(1)?;
        }
        let lists = match self.kind {
            0 | 3 => 1,
            1 => 2,
            _ => return Some(()),
        };
        let own = bits.bit()?;
        for (list, count) in self.references.iter_mut().enumerate().take(lists) {
            *count = if own {
                bits.ue().filter(|more| *more < 32)? + 1
            } else {
                *pps.active.get(list)?
            };
        }
        for _ in 0..lists {
            if bits.bit()? {
                while bits.ue()? != 3 {
                    let _number = bits.ue()?;
                }
            }
        }
        if pps.weighted && lists == 1 || pps.weighted_b == 1 && lists == 2 {
            let _denominators = (bits.ue()?, bits.ue()?);
            for count in self.references {
                for _ in 0..count {
                    for weights in [2, 4] {
                        if bits.bit()? {
                            for _ in 0..weights {
                                let _weight = bits.se()?;
                            }
                        }
                    }
                }
            }
        }
        Some(())
    }

    /// `dec_ref_pic_marking()` (7.3.3.3).
    fn marking(&mut self, bits: &mut Bits<'_>, idr: bool) -> Option<()> {
        if idr {
            bits.skip(1)?;
            self.long_term = bits.bit()?;
            return Some(());
        }
        if !bits.bit()? {
            return Some(());
        }
        loop {
            let operation = bits.ue()?;
            let (mut one, mut two) = (0, 0);
            match operation {
                0 => return Some(()),
                1 | 2 | 4 | 6 => one = bits.ue()?,
                3 => (one, two) = (bits.ue()?, bits.ue()?),
                5 => {}
                _ => return None,
            }
            self.operations.push((operation, one, two));
            if self.operations.len() > 66 {
                return None;
            }
        }
    }
}

/// A coded picture: a frame, or one field.
#[derive(Debug, Clone, Default)]
pub(super) struct Picture {
    pub(super) header: Header,
    /// All of its bits, and those of its slices and filler data (the Type I stream of C.1.1).
    pub(super) bits: i64,
    pub(super) slice_bits: i64,
    pub(super) idr: bool,
    pub(super) reference: bool,
    pub(super) slices: usize,
    /// Its slices are not all of one kind.
    pub(super) mixed: bool,
    /// It starts with an access unit delimiter.
    pub(super) delimiter: bool,
    /// It has both parameter sets.
    pub(super) sets: bool,
    /// An end of sequence is behind it.
    pub(super) ended: bool,
    /// The first buffer's two delays of the buffering period it starts (90 kHz), and whether that message is not the first
    /// one.
    pub(super) period: Option<(u32, u32)>,
    pub(super) late_period: bool,
    messages: usize,
    /// `cpb_removal_delay`, `dpb_output_delay` (clock ticks) and `pic_struct`.
    pub(super) timing: Option<(u32, u32, Option<u32>)>,
    /// A recovery point: `recovery_frame_cnt`.
    pub(super) recovery: Option<u32>,
}

/// The pictures in the access unit (or the two) `unit`. `None` when its headers cannot be read.
pub(super) fn pictures(unit: &[u8], sets: &mut Sets) -> Option<Vec<Picture>> {
    let nals = nals(unit);
    let mut found = Vec::new();
    let (mut from, mut coded) = (0, false);
    for (at, nal) in nals.iter().enumerate() {
        let starts = match nal.kind() {
            // `first_mb_in_slice` 0 is a single 1 bit.
            1..=5 => nal.data.get(1).is_some_and(|byte| *byte >= 0x80),
            6..=9 | 14..=18 => true,
            _ => false,
        };
        if coded && starts {
            found.push(picture(nals.get(from..at)?, sets)?);
            (from, coded) = (at, false);
        }
        coded |= (1..=5).contains(&nal.kind());
    }
    if coded {
        found.push(picture(nals.get(from..)?, sets)?);
    }
    Some(found)
}

fn picture(nals: &[Nal<'_>], sets: &mut Sets) -> Option<Picture> {
    let mut picture = Picture {
        delimiter: nals.first()?.kind() == 9,
        sets: [7, 8]
            .iter()
            .all(|kind| nals.iter().any(|nal| nal.kind() == *kind)),
        ..Picture::default()
    };
    for nal in nals {
        let bits = i64::try_from(nal.bytes).ok()? * 8;
        picture.bits += bits;
        match nal.kind() {
            kind @ 1..=5 => {
                let header = sets.header(nal)?;
                if picture.slices == 0 {
                    picture.header = header;
                } else {
                    picture.mixed |= picture.header.kind != header.kind;
                }
                picture.slices += 1;
                picture.idr |= kind == 5;
                picture.reference |= nal.reference() != 0;
                picture.slice_bits += i64::try_from(nal.data.len()).ok()? * 8;
            }
            7 | 8 => sets.take(nal)?,
            10 => picture.ended = true,
            12 => picture.slice_bits += i64::try_from(nal.data.len()).ok()? * 8,
            _ => {}
        }
    }
    let sps = sets.sps.get(picture.header.sps)?;
    for nal in nals.iter().filter(|nal| nal.kind() == 6) {
        picture.read_messages(&nal.payload(64 * 1024), sps)?;
    }
    Some(picture)
}

impl Picture {
    /// The messages of an SEI NAL unit (7.3.2.3.1).
    fn read_messages(&mut self, payload: &[u8], sps: &Sps) -> Option<()> {
        let end = payload.iter().rposition(|byte| *byte != 0)?;
        let mut rest = payload.get(..end)?;
        while !rest.is_empty() {
            let mut number = || {
                let mut value = 0_usize;
                loop {
                    let (byte, after) = rest.split_first()?;
                    rest = after;
                    value += usize::from(*byte);
                    if *byte != 0xFF {
                        return Some(value);
                    }
                }
            };
            let (kind, size) = (number()?, number()?);
            let (message, after) = rest.split_at_checked(size)?;
            rest = after;
            let mut bits = Bits::new(message);
            match kind {
                0 => {
                    let _set = bits.ue()?;
                    let hrd = sps.hrd()?;
                    self.period = Some((bits.read(hrd.initial)?, bits.read(hrd.initial)?));
                    self.late_period = self.messages > 0;
                }
                1 => self.timing = Some(timing(&mut bits, sps)?),
                6 => self.recovery = Some(bits.ue()?),
                _ => {}
            }
            self.messages += 1;
        }
        Some(())
    }
}

/// `pic_timing()` (D.1.3).
fn timing(bits: &mut Bits<'_>, sps: &Sps) -> Option<(u32, u32, Option<u32>)> {
    let (removed, shown) = match sps.hrd() {
        Some(hrd) => (bits.read(hrd.delays.0)?, bits.read(hrd.delays.1)?),
        None => (0, 0),
    };
    let how = if sps.pictures_say {
        Some(bits.read(4)?)
    } else {
        None
    };
    Some((removed, shown, how))
}
