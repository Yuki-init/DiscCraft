//! M6.1159: one rate in all the sequence headers of an HD title of MPEG-2.
//!
//! Each clip is encoded at its own rates, and its sequence headers say the most bits a second it may take. In a title the
//! clips are one stream, though, whose sequence headers are all the same (ITU-T H.262 6.1.1.6), and a player's buffer fills
//! at the rate they say (H.222.0 2.4.2.4): as fast as the fastest of the clips may, as the multiplexer counts on
//! ([`super::clip_joins`]). So all of them say that rate on the disc.
//!
//! M6.1171: the recordings that go on the disc as they are as well, which say other rates than each other and than what is
//! encoded between them; and the size of the buffer, with the level it belongs to. A recording made for a slower and smaller
//! buffer is in time in a faster and larger one (its pictures come as early, or earlier), but for what it says of how long
//! each of its pictures waits there (`vbv_delay`): that counts on its own rate, all the time. No encode says it, and on such a
//! disc no recording does.

/// The most a disc's MPEG-2 takes: 40 Mbit/s (in 400 bit/s), and the buffer of the High level (9,781,248 bits, in 16,384
/// bits; H.262 table 8-14).
const MOST: (u32, u32) = (100_000, 597);

/// What a sequence header and its extension say that is to be the same all through a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Said {
    /// The most bits a second, in 400 bit/s.
    rate: u32,
    /// The size of the buffer, in 16,384 bits.
    size: u32,
    /// The level (H.262 table 8-3), which is the higher the lower its number is; `None` where no extension says it.
    level: Option<u8>,
}

impl Said {
    /// What holds for both: no more than a disc takes.
    pub(crate) fn both(self, other: Self) -> Self {
        Self {
            rate: self.rate.max(other.rate).min(MOST.0),
            size: self.size.max(other.size).min(MOST.1),
            level: [self.level, other.level].into_iter().flatten().min(),
        }
    }
}

/// Where the byte is in `unit` whose upper half is the level of the sequence extension behind its sequence header.
fn level_at(unit: &[u8]) -> Option<usize> {
    let mut at = 0_usize;
    loop {
        let mut codes = unit.get(at..)?.windows(3);
        at = at.checked_add(codes.position(|code| code == [0, 0, 1])?)?;
        match *unit.get(at..)?.first_chunk::<6>()? {
            [0, 0, 1, 0xB3, ..] => {}
            [0, 0, 1, 0xB5, high, _] if high >> 4 == 1 => return at.checked_add(5),
            _ => return None,
        }
        at = at.checked_add(3)?;
    }
}

/// What the sequence header says with which the access unit `unit` starts.
pub(crate) fn said(unit: &[u8]) -> Option<Said> {
    let &[0, 0, 1, 0xB3, _, _, _, _, high, middle, low, size, ..] = unit else {
        return None;
    };
    let level = level_at(unit).and_then(|at| unit.get(at));
    Some(Said {
        rate: u32::from(high) << 10 | u32::from(middle) << 2 | u32::from(low) >> 6,
        size: u32::from(low & 0x1F) << 5 | u32::from(size) >> 3,
        level: level.map(|byte| byte >> 4),
    })
}

/// Makes the sequence header, if `unit` starts with one, say what `most` does, but not less than it does itself.
pub(crate) fn say(unit: &mut [u8], most: Said) {
    let Some(own) = said(unit) else {
        return;
    };
    if let [0, 0, 1, 0xB3, _, _, _, _, bytes @ ..] = unit
        && let Some(bytes) = bytes.first_chunk_mut::<4>()
    {
        // The marker, and what is behind the two.
        let kept = u32::from_be_bytes(*bytes) & 0x2007;
        let (rate, size) = (most.rate.max(own.rate), most.size.max(own.size));
        *bytes = (rate << 14 | size << 3 | kept).to_be_bytes();
    }
    let level = [most.level, own.level].into_iter().flatten().min();
    if let (Some(level), Some(at)) = (level, level_at(unit))
        && let Some(byte) = unit.get_mut(at)
    {
        *byte = (*byte & 0x0F) | level << 4;
    }
}

/// Makes the pictures (a frame, or two fields) of the access unit `unit` say that the buffer fills as it may, not how long they
/// wait in it (`vbv_delay`, H.262 6.3.9).
pub(crate) fn say_no_delay(unit: &mut [u8]) {
    let (mut at, mut frame) = (0_usize, false);
    while let Some(found) = (unit.get(at..).unwrap_or_default())
        .windows(3)
        .position(|bytes| bytes == [0, 0, 1])
    {
        at = at.saturating_add(found);
        match unit.get_mut(at..) {
            // A picture header: 10 bits of its number, 3 of its kind, and the 16 of the delay.
            Some([0, 0, 1, 0, _, kind, middle, last, ..]) => {
                *kind |= 0x07;
                *middle = 0xFF;
                *last |= 0xF8;
            }
            // Its extension: whether it is a frame, or one of two fields.
            Some([0, 0, 1, 0xB5, 0x80..=0x8F, _, shape, ..]) => frame = *shape & 3 == 3,
            // The slices, behind which there is nothing more of a frame.
            Some([0, 0, 1, 0x01..=0xAF, ..]) if frame => return,
            _ => {}
        }
        at = at.saturating_add(3);
    }
}

#[cfg(test)]
mod tests {
    use super::{Said, said, say, say_no_delay};

    /// Main profile at the High level.
    const HIGH: Option<u8> = Some(4);
    /// And at the High-1440 level.
    const NARROW: Option<u8> = Some(6);

    fn of(rate: u32, size: u32, level: Option<u8>) -> Said {
        Said { rate, size, level }
    }

    /// A sequence header of 1920 x 1080 at 25 Mbit/s (62,500: 0x0F424 in 18 bits), the marker, and 597 units of buffer.
    const HEADER: [u8; 13] = [
        0, 0, 1, 0xB3, 0x78, 0x04, 0x38, 0x34, 0x3D, 0x09, 0x32, 0xA8, 7,
    ];

    #[test]
    fn a_sequence_header_says_another_rate() {
        assert_eq!(said(&HEADER), Some(of(62_500, 597, None)));
        let mut made = HEADER;
        say(&mut made, of(100_000, 597, HIGH));
        assert_eq!(said(&made), Some(of(100_000, 597, None)));
        assert_eq!(
            made,
            [
                0, 0, 1, 0xB3, 0x78, 0x04, 0x38, 0x34, 0x61, 0xA8, 0x32, 0xA8, 7
            ]
        );
        // Never less than it says itself.
        say(&mut made, of(62_500, 1_023, HIGH));
        assert_eq!(said(&made), Some(of(100_000, 1_023, None)));
        say(&mut made, of(262_143, 448, HIGH));
        assert_eq!(said(&made), Some(of(262_143, 1_023, None)));
        assert_eq!(made[8..], [0xFF, 0xFF, 0xFF, 0xF8, 7]);
        // A picture without one, and one cut short.
        let mut other = [0, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        say(&mut other, of(100_000, 597, HIGH));
        assert_eq!(other, [0, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!((said(&other), said(&HEADER[..10])), (None, None));
        for end in 0..HEADER.len() {
            let mut cut = HEADER;
            say(&mut cut[..end], of(100_000, 597, HIGH));
            assert!(cut == HEADER || end >= 12, "{end}");
        }
    }

    /// [`HEADER`] with the extension of a progressive sequence of the Main profile at `level`.
    fn with_level(level: u8) -> Vec<u8> {
        let extension = [0, 0, 1, 0xB5, 0x14, level << 4 | 0x0A, 0, 1, 0, 0];
        [&HEADER[..], &extension, &[0, 0, 1, 0xB8, 0, 8, 0, 0]].concat()
    }

    #[test]
    fn the_larger_buffer_comes_with_its_level() {
        let (high, narrow) = (with_level(4), with_level(6));
        assert_eq!(said(&narrow), Some(of(62_500, 597, NARROW)));
        let both = of(50_000, 448, NARROW).both(of(95_000, 597, HIGH));
        assert_eq!(both, of(95_000, 597, HIGH));
        let mut made = narrow;
        say(&mut made, both);
        assert_eq!(said(&made), Some(both));
        assert_eq!(made[12..], high[12..]);
        // No more than a disc takes; and the higher level stays.
        let most = of(50_000, 448, NARROW).both(of(262_143, 1_023, NARROW));
        assert_eq!(most, of(100_000, 597, NARROW));
        let mut made = high.clone();
        say(&mut made, most);
        assert_eq!(said(&made), Some(of(100_000, 597, HIGH)));
        for end in 0..high.len() {
            say(&mut with_level(6)[..end], both);
        }
    }

    /// A picture of kind `kind` that waits 0x1234, as a frame (3) or a field (1, 2), with a slice that has the bytes of no
    /// start code.
    fn picture(kind: u8, shape: u8) -> Vec<u8> {
        let delay = [0x40 | kind << 3, 0x91, 0xA0];
        let mut unit = vec![0, 0, 1, 0, 5];
        unit.extend(delay);
        unit.extend([0, 0, 1, 0xB5, 0x8F, 0xFF, 0xF0 | shape, 0x80]);
        unit.extend([0, 0, 1, 1, 0x0B, 0, 2, 0, 0, 3]);
        unit
    }

    #[test]
    fn pictures_do_not_say_how_long_they_wait() {
        let frame = picture(2, 3);
        let mut made = frame.clone();
        say_no_delay(&mut made);
        assert_eq!(made[..8], [0, 0, 1, 0, 5, 0x57, 0xFF, 0xF8]);
        assert_eq!(made[8..], frame[8..]);
        // Both fields of one, and nothing behind a frame's slices.
        let mut fields = [picture(1, 1), picture(2, 2)].concat();
        say_no_delay(&mut fields);
        let second = frame.len();
        assert_eq!(fields[..8], [0, 0, 1, 0, 5, 0x4F, 0xFF, 0xF8]);
        assert_eq!(
            fields[second..second + 8],
            [0, 0, 1, 0, 5, 0x57, 0xFF, 0xF8]
        );
        let behind = [frame.clone(), frame.clone()].concat();
        let mut made = behind.clone();
        say_no_delay(&mut made);
        assert_eq!(made[second..], behind[second..]);
        for end in 0..behind.len() {
            say_no_delay(&mut behind.clone()[..end]);
        }
    }
}
