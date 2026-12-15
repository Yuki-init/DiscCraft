//! The stream types a transport stream's programme lists, from its first few megabytes (M6.429).
//!
//! Whether a `.m2ts` / `.ts` could go on a DVD as it is (MPEG-2 video) was asked of its index, and the index reads
//! the whole file: minutes for a Blu-ray's clips of ten gigabytes, before a timeline of them could even be shown.
//! The programme map table near the start says which streams the file has, so a file without MPEG-2 video is
//! answered at once. ISO/IEC 13818-1 2.4.3 (transport packets), 2.4.4.3 (the programme association table) and
//! 2.4.4.8 (the programme map table): the same tables DiscCraft's own multiplexers write.

use std::io::Read;
use std::path::Path;

use crate::Answers;

/// How much of the file is looked through for the tables.
pub(crate) const HEAD_BYTES: u64 = 4 * 1024 * 1024;
/// What of it shows whether it has transport packets at all ([`packet_layout`]).
const PACKETS_SEEN: u64 = 4096;
/// A transport packet's sync byte.
const SYNC: u8 = 0x47;
/// The most bytes one table section holds (a 12-bit length).
const MAX_SECTION: usize = 4096;
/// The most programmes whose tables are looked for: no channel sends so many.
const MAX_PROGRAMMES: usize = 64;

/// The stream types of the programme that is taken of the transport stream at `path` ([`crate::programmes`]; 0x01 / 0x02
/// MPEG video, 0x1B H.264, 0x80 LPCM, 0x81 AC-3, ...), in the order the table lists them; `None` for a file that is not a
/// transport stream or whose tables are not in its first megabytes.
#[must_use]
pub fn ts_stream_types(path: &Path) -> Option<Vec<u8>> {
    static KNOWN: Answers<(), Option<Vec<u8>>> = Answers::new();
    KNOWN
        .of(path, (), || Some(stream_types(&head_of(path)?)))
        .flatten()
}

/// The bytes of the file `path` that are looked through for the tables, with one programme's packets (M6.1151); `None` when it
/// cannot be read.
pub(crate) fn head_of(path: &Path) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    let _ = file.take(PACKETS_SEEN).read_to_end(&mut head).ok()?;
    // (Most files asked about are something else: the rest of the head is read of a transport stream only.)
    if packet_layout(&head).is_none() {
        return Some(head);
    }
    crate::programmes::head_of(path, HEAD_BYTES)
}

/// [`ts_stream_types`] of the bytes of a file's head.
fn stream_types(head: &[u8]) -> Option<Vec<u8>> {
    Some(
        programme(head)?
            .1
            .into_iter()
            .map(|(kind, _)| kind)
            .collect(),
    )
}

/// The PIDs of the sound streams of the transport stream at `path` that the media reader reads, in the order it
/// numbers them (M6.901): the programme map table's, whatever their PIDs. It reads MPEG audio (0x03, 0x04), AAC (0x0F),
/// a Blu-ray's LPCM (0x80), Dolby Digital (0x81) and Dolby Digital Plus (0x84, 0x87, 0xA1), and passes over DTS and
/// Dolby TrueHD. `None` as for [`ts_stream_types`].
#[must_use]
pub fn ts_sound_pids(path: &Path) -> Option<Vec<u16>> {
    static KNOWN: Answers<(), Option<Vec<u16>>> = Answers::new();
    KNOWN
        .of(path, (), || Some(sound_pids(&head_of(path)?)))
        .flatten()
}

/// [`ts_sound_pids`] of the bytes of a file's head.
fn sound_pids(head: &[u8]) -> Option<Vec<u16>> {
    Some(
        programme(head)?
            .1
            .into_iter()
            .filter(|(kind, _)| {
                matches!(kind, 0x03 | 0x04 | 0x0F | 0x80 | 0x81 | 0x84 | 0x87 | 0xA1)
            })
            .map(|(_, pid)| pid)
            .collect(),
    )
}

/// Where a file's head of transport packets starts and how long each is: 188 bytes, or a Blu-ray's 192 (four
/// bytes in front of each); `None` when it is not one.
pub(crate) fn packet_layout(head: &[u8]) -> Option<(usize, usize)> {
    let synced = |first: usize, size: usize| {
        (0..3).all(|n| head.get(first + n * size).copied() == Some(SYNC))
    };
    if synced(0, 188) {
        Some((0, 188))
    } else if synced(4, 192) {
        Some((4, 192))
    } else {
        None
    }
}

/// The 188-byte transport packets of a file's head laid out as [`packet_layout`] says.
pub(crate) fn packets(head: &[u8], (first, size): (usize, usize)) -> impl Iterator<Item = &[u8]> {
    head.get(first..)
        .unwrap_or_default()
        .chunks(size)
        .filter_map(|chunk| chunk.get(..188))
}

/// A transport packet's PID and payload (2.4.3.2, after its adaptation field); `None` for one without a payload.
pub(crate) fn payload(packet: &[u8]) -> Option<(u16, &[u8])> {
    let (&[_, b1, b2, b3], rest) = packet.split_first_chunk::<4>()?;
    let control = (b3 >> 4) & 0b11;
    if control & 0b01 == 0 {
        return None;
    }
    let payload = if control & 0b10 != 0 {
        let length = usize::from(*rest.first()?);
        rest.get(1 + length..)?
    } else {
        rest
    };
    Some(((u16::from(b1 & 0x1F) << 8) | u16::from(b2), payload))
}

/// What the packetized elementary stream packet `pes` carries, as far as its bytes go: what follows its header (ISO/IEC
/// 13818-1, 2.4.3.6: the start code, the stream's id, the length, two bytes of flags, and the length of what else is in
/// the header). `None` when it does not start with one.
pub(crate) fn pes_payload(pes: &[u8]) -> Option<&[u8]> {
    let header = usize::from(*pes.get(8)?);
    pes.starts_with(&[0, 0, 1])
        .then(|| pes.get(9 + header..))
        .flatten()
}

/// The packet layout of a file's head and the streams of its first programme: each one's stream type and PID, in
/// the order the programme map table lists them.
pub(crate) fn programme(head: &[u8]) -> Option<((usize, usize), Vec<(u8, u16)>)> {
    let (layout, streams) = programme_map(head)?;
    let streams = streams.into_iter().map(|(kind, pid, _)| (kind, pid));
    Some((layout, streams.collect()))
}

/// A stream as a programme map table lists it: its type, its PID and its descriptors.
pub(crate) type MappedStream = (u8, u16, Vec<u8>);

/// The table of programmes in a file's head: each one's number, and the PID of the table of its streams.
pub(crate) fn programme_table(head: &[u8]) -> Option<((usize, usize), Vec<(u16, u16)>)> {
    let layout = packet_layout(head)?;
    let pat = section(packets(head, layout), 0)?;
    // The PAT's programmes: number (2), PID (2); number 0 is the network PID.
    let (entries, _) = pat.get(8..pat.len().checked_sub(4)?)?.as_chunks::<4>();
    let listed = entries.iter().map(|&[a, b, c, d]| {
        let number = u16::from_be_bytes([a, b]);
        (number, u16::from_be_bytes([c, d]) & 0x1FFF)
    });
    let listed = listed.filter(|(number, _)| *number != 0);
    Some((layout, listed.take(MAX_PROGRAMMES).collect()))
}

/// The programme map table on the PID `pid`; `None` when it is not in the head.
fn map_on(head: &[u8], layout: (usize, usize), pid: u16) -> Option<Vec<u8>> {
    section(packets(head, layout), pid).filter(|pmt| pmt.first() == Some(&0x02))
}

/// The packet layout of a file's head and the programme map table of its first programme: of those that are in it, for a
/// recording of one programme may still have the list of all that its channel sends (M6.1127).
fn map_table(head: &[u8]) -> Option<((usize, usize), Vec<u8>)> {
    let (layout, listed) = programme_table(head)?;
    let mut maps = listed.into_iter().map(|(_, pid)| pid);
    let pmt = maps.find_map(|pid| map_on(head, layout, pid))?;
    Some((layout, pmt))
}

/// The PID whose packets have the clock of a file's first programme (2.4.4.9), by the file's head (M6.1127).
pub(crate) fn clock_pid(head: &[u8]) -> Option<u16> {
    let (_, pmt) = map_table(head)?;
    let &[high, low] = pmt.get(8..)?.first_chunk::<2>()?;
    Some(u16::from_be_bytes([high, low]) & 0x1FFF)
}

/// The first time (90 kHz) of the clock that the packets of `pid` in `bytes`, laid out as `layout` says, have
/// (2.4.3.4 and 2.4.3.5: the base of the programme clock reference), behind the number of its packet.
pub(crate) fn first_clock(bytes: &[u8], layout: (usize, usize), pid: u16) -> Option<(usize, i64)> {
    packets(bytes, layout)
        .enumerate()
        .find_map(|(number, packet)| {
            let (&[SYNC, high, low, control, length, flags, a, b, c, d, e], _) =
                packet.split_first_chunk::<11>()?
            else {
                return None;
            };
            let has_clock = control & 0x20 != 0 && length >= 7 && flags & 0x10 != 0;
            let is_its = u16::from_be_bytes([high & 0x1F, low]) == pid;
            let base = i64::from(u32::from_be_bytes([a, b, c, d])) << 1 | i64::from(e >> 7);
            (has_clock && is_its).then_some((number, base))
        })
}

/// [`programme`] with what the table says of each stream.
pub(crate) fn programme_map(head: &[u8]) -> Option<((usize, usize), Vec<MappedStream>)> {
    let (layout, pmt) = map_table(head)?;
    Some((layout, mapped(&pmt)?))
}

/// M6.1151: the programmes whose streams a file's head tells, in the order of its table: each one's number and its streams.
pub(crate) fn all_programmes(head: &[u8]) -> Option<Vec<(u16, Vec<MappedStream>)>> {
    let (layout, listed) = programme_table(head)?;
    let streams = |(number, pid)| Some((number, mapped(&map_on(head, layout, pid)?)?));
    Some(listed.into_iter().filter_map(streams).collect())
}

/// The streams that a programme map table lists.
fn mapped(pmt: &[u8]) -> Option<Vec<MappedStream>> {
    // After the fixed 12 bytes and the programme descriptors: stream type (1), PID (2), ES info length (2) and
    // its descriptors, up to the CRC.
    let info = usize::from(u16::from_be_bytes([*pmt.get(10)?, *pmt.get(11)?]) & 0x0FFF);
    let end = pmt.len().checked_sub(4)?;
    let mut at = 12usize.checked_add(info)?;
    let mut streams = Vec::new();
    while at.checked_add(5)? <= end {
        let pid = u16::from_be_bytes([*pmt.get(at + 1)?, *pmt.get(at + 2)?]) & 0x1FFF;
        let es_info =
            usize::from(u16::from_be_bytes([*pmt.get(at + 3)?, *pmt.get(at + 4)?]) & 0x0FFF);
        let descriptors = at + 5..at.checked_add(5)?.checked_add(es_info)?;
        let kind = *pmt.get(at)?;
        at = descriptors.end;
        // (One that says more than there is has none to read.)
        let descriptors = pmt.get(descriptors).unwrap_or_default().to_vec();
        streams.push((kind, pid, descriptors));
    }
    Some(streams)
}

/// The first whole table section carried on `pid`: from the packet that starts it (after its pointer field), as long
/// as its section length says, across packets.
fn section<'a>(packets: impl Iterator<Item = &'a [u8]>, pid: u16) -> Option<Vec<u8>> {
    let mut collected: Option<Vec<u8>> = None;
    for packet in packets {
        let (&[sync, b1, b2, b3], rest) = packet.split_first_chunk::<4>()?;
        if sync != SYNC || ((u16::from(b1 & 0x1F) << 8) | u16::from(b2)) != pid {
            continue;
        }
        let control = (b3 >> 4) & 0b11;
        if control & 0b01 == 0 {
            continue;
        }
        let payload = if control & 0b10 != 0 {
            let length = usize::from(*rest.first()?);
            rest.get(1 + length..)?
        } else {
            rest
        };
        let start = b1 & 0x40 != 0;
        match (&mut collected, start) {
            (None, true) => {
                let pointer = usize::from(*payload.first()?);
                collected = Some(payload.get(1 + pointer..)?.to_vec());
            }
            (Some(bytes), false) => bytes.extend_from_slice(payload),
            (Some(_), true) | (None, false) => {}
        }
        if let Some(bytes) = &collected
            && bytes.len() >= 3
        {
            let length = usize::from(u16::from_be_bytes([*bytes.get(1)?, *bytes.get(2)?]) & 0x0FFF);
            if length > MAX_SECTION {
                return None;
            }
            if bytes.len() >= 3 + length {
                return bytes.get(..3 + length).map(<[u8]>::to_vec);
            }
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::stream_types;

    /// One transport packet of `pid` carrying a table section that starts in it.
    fn packet(pid: u16, section: &[u8]) -> Vec<u8> {
        let mut packet = vec![
            0x47,
            0x40 | ((pid >> 8) as u8 & 0x1F),
            (pid & 0xFF) as u8,
            0x10,
            0x00,
        ];
        packet.extend_from_slice(section);
        packet.resize(188, 0xFF);
        packet
    }

    /// A section: table id, length, the body, and four bytes standing for the CRC.
    fn table(id: u8, body: &[u8]) -> Vec<u8> {
        let length = body.len() + 4;
        let mut section = vec![
            id,
            0xB0 | ((length >> 8) as u8 & 0x0F),
            (length & 0xFF) as u8,
        ];
        section.extend_from_slice(body);
        section.extend_from_slice(&[0, 0, 0, 0]);
        section
    }

    fn stream(types: &[(u8, u16)], extra: usize) -> Vec<u8> {
        let pat = table(0x00, &[0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00]);
        let mut body = vec![0, 1, 0xC1, 0, 0, 0xF0, 0x01, 0xF0, 0x00];
        for (kind, pid) in types {
            body.extend_from_slice(&[
                *kind,
                0xE0 | (pid >> 8) as u8,
                (pid & 0xFF) as u8,
                0xF0,
                0x00,
            ]);
        }
        let pmt = table(0x02, &body);
        let mut out = Vec::new();
        for raw in [packet(0, &pat), packet(0x100, &pmt), packet(0x1011, &[])] {
            // A Blu-ray's four bytes in front, when asked.
            out.extend(std::iter::repeat_n(0u8, extra));
            out.extend(raw);
        }
        out
    }

    /// M6.1127: the PID with the clock is in the table, and the first time on it is found, whatever others say.
    #[test]
    fn the_programmes_clock_is_read() {
        let clock = |pid: u16, flags: u8, time: u64| {
            let mut packet = packet(pid, &[]);
            packet[3..6].copy_from_slice(&[0x30, 7, flags]);
            // The base's 33 bits, six bits of nothing and nine of the rest.
            packet[6..12].copy_from_slice(&((time << 15) | 0x7E05).to_be_bytes()[2..]);
            packet
        };
        let late = (1 << 33) - 1;
        let packets = [
            clock(0x1012, 0x10, 5),
            clock(0x1011, 0, 6),
            clock(0x1011, 0x10, late),
            clock(0x1011, 0x10, 8),
        ]
        .concat();
        let found = super::first_clock(&packets, (0, 188), 0x1011);
        assert_eq!(found, Some((2, (1 << 33) - 1)));
        assert_eq!(super::first_clock(&packets[..400], (0, 188), 0x1011), None);
        let head = stream(&[(0x02, 0x1011)], 0);
        assert_eq!(super::clock_pid(&head), Some(0x1001));
        assert_eq!(super::clock_pid(b"not a TS"), None);
    }

    /// M6.1127: a recording of one programme that still lists its channel's others has that one's streams.
    #[test]
    fn the_programme_that_is_there_is_read() {
        let whole = stream(&[(0x1B, 0x1011)], 0);
        // The network's table, a programme that is not there, the one that is.
        let programmes = [0, 0, 0xE0, 0x10, 0, 7, 0xE2, 0x00, 0, 1, 0xE1, 0x00];
        let pat = table(0x00, &[&[0, 1, 0xC1, 0, 0][..], &programmes].concat());
        let recording = [&packet(0, &pat), &whole[188..]].concat();
        assert_eq!(super::stream_types(&recording), Some(vec![0x1B]));
        // (Without any of them, there is nothing to read.)
        let other = [&packet(0, &pat)[..], &whole[188 * 2..], &whole[188 * 2..]].concat();
        assert_eq!(super::stream_types(&other), None);
    }

    #[test]
    fn the_programmes_stream_types_are_read_from_the_head() {
        let types = [
            (0x1B, 0x1011),
            (0x80, 0x1100),
            (0x86, 0x1101),
            (0x90, 0x1200),
        ];
        assert_eq!(
            stream_types(&stream(&types, 0)),
            Some(vec![0x1B, 0x80, 0x86, 0x90])
        );
        assert_eq!(
            stream_types(&stream(&types, 4)),
            Some(vec![0x1B, 0x80, 0x86, 0x90])
        );
        assert_eq!(
            stream_types(&stream(&[(0x02, 0x1011)], 0)),
            Some(vec![0x02])
        );
        // M6.901: the sound streams the reader numbers, in the table's order, not their PIDs'.
        let mixed = [
            (0x1B, 0x1011),
            (0x82, 0x1103),
            (0x81, 0x1102),
            (0x83, 0x1101),
            (0x84, 0x1104),
            (0x80, 0x1100),
            (0x90, 0x1200),
        ];
        assert_eq!(
            super::sound_pids(&stream(&mixed, 4)),
            Some(vec![0x1102, 0x1104, 0x1100])
        );
        assert_eq!(super::sound_pids(b"not a TS"), None);
        // Not a transport stream, or cut off before its tables: no answer.
        assert_eq!(stream_types(b"\x00\x00\x01\xBA not a TS"), None);
        let whole = stream(&types, 0);
        for cut in 0..whole.len() {
            let _ = stream_types(&whole[..cut]);
        }
    }
}
