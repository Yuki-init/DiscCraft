//! The bits of H.264 and MPEG-2 headers, and where the units of an elementary stream start.

/// Reads bits, the highest of each byte first.
#[derive(Debug, Clone)]
pub(super) struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub(super) fn bit(&mut self) -> Option<bool> {
        let byte = self.data.get(self.at / 8)?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Some(bit == 1)
    }

    /// `u(count)`, at most 32 bits.
    pub(super) fn read(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0_u32, |value, _| Some(value << 1 | u32::from(self.bit()?)))
    }

    pub(super) fn skip(&mut self, count: usize) -> Option<()> {
        self.at = self.at.checked_add(count)?;
        (self.at <= self.data.len().saturating_mul(8)).then_some(())
    }

    /// `ue(v)` (ITU-T H.264 9.1).
    pub(super) fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0_u32;
        while !self.bit()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = self.read(zeros)?;
        (1_u32 << zeros).checked_sub(1)?.checked_add(rest)
    }

    /// `se(v)` (ITU-T H.264 9.1.1).
    pub(super) fn se(&mut self) -> Option<i32> {
        let code = i64::from(self.ue()?);
        let value = (code + 1) / 2;
        i32::try_from(if code % 2 == 0 { -value } else { value }).ok()
    }
}

/// Where each start code (0, 0, 1) of `data` is.
pub(super) fn start_codes(data: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 2;
    while let Some(byte) = data.get(at) {
        match byte {
            0 => at += 1,
            1 => {
                if data.get(at - 2..at) == Some(&[0, 0]) {
                    found.push(at - 2);
                }
                at += 3;
            }
            _ => at += 3,
        }
    }
    found
}

/// A NAL unit of an access unit.
#[derive(Debug, Clone, Copy)]
pub(super) struct Nal<'a> {
    /// Its bytes, the header's first, without the zero bytes after it.
    pub(super) data: &'a [u8],
    /// The bytes of the stream it takes, with its start code and the zero bytes around it.
    pub(super) bytes: usize,
}

impl Nal<'_> {
    pub(super) fn kind(&self) -> u8 {
        self.data.first().map_or(0, |byte| byte & 0x1F)
    }

    pub(super) fn reference(&self) -> u8 {
        self.data.first().map_or(0, |byte| byte >> 5 & 3)
    }

    /// The first `limit` bytes after its header, without emulation prevention (7.3.1).
    pub(super) fn payload(&self, limit: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(limit.min(self.data.len()));
        let mut zeros = 0;
        for byte in self.data.iter().skip(1) {
            if zeros >= 2 && *byte == 3 {
                zeros = 0;
                continue;
            }
            if out.len() >= limit {
                break;
            }
            out.push(*byte);
            zeros = if *byte == 0 { zeros + 1 } else { 0 };
        }
        out
    }
}

/// The NAL units of `unit` (Annex B).
pub(super) fn nals(unit: &[u8]) -> Vec<Nal<'_>> {
    let codes = start_codes(unit);
    let mut from = 0;
    codes
        .iter()
        .enumerate()
        .filter_map(|(number, code)| {
            let end = codes.get(number + 1).copied().unwrap_or(unit.len());
            let whole = unit.get(code + 3..end)?;
            let zeros = whole.iter().rev().take_while(|byte| **byte == 0).count();
            // The zero byte of the next start code (`zero_byte`) is its own.
            let own = if number + 1 < codes.len() {
                end - zeros.min(1)
            } else {
                end
            };
            let bytes = own - from;
            from = own;
            Some(Nal {
                data: whole.get(..whole.len() - zeros)?,
                bytes,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Bits, nals, start_codes};

    #[test]
    fn codes_are_read() {
        // 1, 010, 011, 00100, and -1 as 011.
        let data = [0b1010_0110, 0b0100_0110];
        let mut bits = Bits::new(&data);
        let read: Vec<_> = (0..4).map(|_| bits.ue()).collect();
        assert_eq!(read, [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(bits.se(), Some(-1));
        assert_eq!(bits.read(3), None);
        assert_eq!(Bits::new(&[0; 8]).ue(), None);
    }

    #[test]
    fn nal_units_are_told_apart() {
        let unit = [
            0, 0, 0, 1, 9, 0x10, 0, 0, 0, 1, 0x67, 1, 0, 0, 3, 1, 0, 0, 1, 0x65, 8,
        ];
        assert_eq!(start_codes(&unit), [1, 7, 16]);
        let found = nals(&unit);
        let kinds: Vec<_> = found.iter().map(|nal| (nal.kind(), nal.bytes)).collect();
        assert_eq!(kinds, [(9, 6), (7, 10), (5, 5)]);
        assert_eq!(found[1].payload(9), [1, 0, 0, 1]);
        assert_eq!(found[1].payload(2), [1, 0]);
        assert!(nals(&[0, 0]).is_empty());
    }
}
