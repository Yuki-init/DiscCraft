//! The packets of a stream file, when each arrives, and the PES packets of its video.

use crate::VmError;
use crate::files::DiscFiles;

const SOURCE_PACKET: usize = 192;
/// The source packets read at a time.
const PACKETS: usize = 32 * 1024;
pub(super) const VIDEO_PID: u16 = 0x1011;
const PMT_PID: u16 = 0x0100;
/// The 27 MHz ticks of one of 90 kHz.
pub(super) const TICKS: i64 = 300;

/// A source packet.
pub(super) struct Packet<'a> {
    pub(super) index: u64,
    /// When it arrives (27 MHz), from the first packet's on.
    pub(super) at: i64,
    pub(super) pid: u16,
    /// A PES packet or a section begins in it.
    pub(super) begins: bool,
    /// The clock it carries (27 MHz).
    pub(super) clock: Option<i64>,
    pub(super) payload: &'a [u8],
}

/// Gives each source packet of the file `name` of `size` bytes to `each`, in order, until that says it is enough.
pub(super) fn read_packets(
    files: &DiscFiles,
    name: &str,
    size: u64,
    each: &mut dyn FnMut(&Packet<'_>) -> bool,
) -> Result<(), VmError> {
    // Arrival times are cut to 30 bits: each packet comes after the one before, by less than 39 s.
    let (mut at, mut before) = (0_i64, None);
    let mut from = 0_u64;
    while from < size {
        let data = files.read_at(name, from, PACKETS * SOURCE_PACKET)?;
        let (packets, _) = data.as_chunks::<SOURCE_PACKET>();
        if packets.is_empty() {
            break;
        }
        for (number, packet) in packets.iter().enumerate() {
            let stamp = u32::from_be_bytes([packet[0], packet[1], packet[2], packet[3]]);
            let stamp = i64::from(stamp & 0x3FFF_FFFF);
            at += before.map_or(0, |before: i64| (stamp - before).rem_euclid(1 << 30));
            before = Some(stamp);
            let index = from / SOURCE_PACKET as u64 + number as u64;
            if let Some(packet) = parse(packet, index, at)
                && !each(&packet)
            {
                return Ok(());
            }
        }
        from += (packets.len() * SOURCE_PACKET) as u64;
    }
    Ok(())
}

/// The packet in `source` (ITU-T H.222.0 2.4.3.2); `None` for one that is broken.
fn parse(source: &[u8; SOURCE_PACKET], index: u64, at: i64) -> Option<Packet<'_>> {
    let packet = source.get(4..)?;
    let &[0x47, high, low, control] = packet.first_chunk::<4>()? else {
        return None;
    };
    let field = control & 0x20 != 0;
    let length = if field {
        usize::from(*packet.get(4)?) + 1
    } else {
        0
    };
    let clock = (length >= 8 && packet.get(5)? & 0x10 != 0)
        .then(|| {
            let bytes = packet.get(6..12)?;
            let bits = bytes
                .iter()
                .fold(0_i64, |bits, byte| bits << 8 | i64::from(*byte));
            Some((bits >> 15) * TICKS + (bits & 0x1FF))
        })
        .flatten();
    Some(Packet {
        index,
        at,
        pid: u16::from_be_bytes([high & 0x1F, low]),
        begins: high & 0x40 != 0,
        clock,
        payload: if control & 0x10 == 0 {
            &[]
        } else {
            packet.get(4 + length..)?
        },
    })
}

/// The clock of a clip less its arrival times (27 MHz), and the stream type of its video in the program map table.
pub(super) fn clock_and_kind(
    files: &DiscFiles,
    name: &str,
    size: u64,
) -> Result<(Option<i64>, Option<u8>), VmError> {
    let (mut base, mut kind) = (None, None);
    read_packets(files, name, size.min(8 << 20), &mut |packet| {
        if base.is_none() {
            base = packet.clock.map(|clock| clock - packet.at);
        }
        if packet.pid == PMT_PID && packet.begins && kind.is_none() {
            kind = video_kind(packet.payload);
        }
        base.is_none() || kind.is_none()
    })?;
    Ok((base, kind))
}

/// The stream type of the video in the program map table that starts in `payload` (2.4.4.8).
fn video_kind(payload: &[u8]) -> Option<u8> {
    let section = payload.get(usize::from(*payload.first()?) + 1..)?;
    if *section.first()? != 2 {
        return None;
    }
    let twelve = |at: usize| {
        let pair = section.get(at..at + 2)?;
        Some(usize::from(u16::from_be_bytes([pair[0] & 0x0F, pair[1]])))
    };
    let end = twelve(1)?.checked_sub(1)?;
    let mut at = 12 + twelve(10)?;
    while at + 5 <= end {
        let pid = section.get(at + 1..at + 3)?;
        if u16::from_be_bytes([pid[0] & 0x1F, pid[1]]) == VIDEO_PID {
            return section.get(at).copied();
        }
        at += 5 + twelve(at + 3)?;
    }
    None
}

/// The times (90 kHz) a PES packet's header says, and where its payload starts.
pub(super) struct PesHeader {
    pub(super) pts: Option<i64>,
    pub(super) dts: Option<i64>,
    pub(super) payload: usize,
}

/// The header of the PES packet that starts in `payload` (2.4.3.6).
pub(super) fn pes_header(payload: &[u8]) -> Option<PesHeader> {
    if payload.get(..3)? != [0, 0, 1] {
        return None;
    }
    let says = payload.get(7)? >> 6;
    let time = |at: usize| {
        let bytes = payload.get(at..at + 5)?;
        let byte = |number: usize| i64::from(*bytes.get(number).unwrap_or(&0));
        Some(
            (byte(0) >> 1 & 7) << 30
                | byte(1) << 22
                | (byte(2) >> 1) << 15
                | byte(3) << 7
                | byte(4) >> 1,
        )
    };
    let pts = (says & 2 != 0).then(|| time(9)).flatten();
    Some(PesHeader {
        pts,
        dts: if says == 3 { time(14) } else { pts },
        payload: 9 + usize::from(*payload.get(8)?),
    })
}

/// The video of one PES packet.
#[derive(Debug, Clone, Default)]
pub(super) struct Unit {
    /// The source packet it starts in.
    pub(super) packet: u64,
    /// 90 kHz.
    pub(super) pts: i64,
    pub(super) dts: i64,
    pub(super) data: Vec<u8>,
}
