//! Streams of a television recording that ffmpeg does not write, written by hand from the standards and put into one that
//! it did (M6.1126): Japanese captions ([`arib`]: ARIB STD-B24 V6.4-E1, volume 1 part 3 and volume 3) and teletext
//! ([`teletext`]: ETSI EN 300 706 V1.2.1 and EN 300 472 V1.4.1). DiscCraft's readers of them share nothing with this: a
//! mistake here and the same one there would be two.

use crate::m2ts::{Pes, crc32, pes_bytes, section};

/// The bytes of a transport packet.
const PACKET: usize = 188;

/// A stream of private data for a recording.
pub struct Stream {
    pub pid: u16,
    /// Its descriptors in the programme's map table.
    pub descriptors: Vec<u8>,
    /// Its packets' contents, each with its time from the video's start (90 kHz), in their order.
    pub packets: Vec<(u64, Vec<u8>)>,
}

fn pid_of(packet: &[u8]) -> u16 {
    match packet {
        [_, high, low, ..] => u16::from_be_bytes([high & 0x1F, *low]),
        _ => 0x1FFF,
    }
}

/// What a packet that starts a section or a PES packet carries.
fn start_of(packet: &[u8]) -> Option<&[u8]> {
    let starts = packet.get(1)? & 0x40 != 0;
    let flags = packet.get(3)?;
    let from = if flags & 0x20 == 0 {
        4
    } else {
        5 + usize::from(*packet.get(4)?)
    };
    packet.get(from..).filter(|_| starts && flags & 0x10 != 0)
}

/// The PTS of a PES packet that starts in `packet`.
fn time_of(packet: &[u8]) -> Option<u64> {
    let &[0, 0, 1, _, _, _, _, flags, _, a, b, c, d, e, ..] = start_of(packet)? else {
        return None;
    };
    let [a, b, c, d, e] = [a, b, c, d, e].map(u64::from);
    let time = (a >> 1 & 7) << 30 | b << 22 | (c >> 1) << 15 | d << 7 | e >> 1;
    (flags & 0x80 != 0).then_some(time)
}

/// The map table in `packet` with `streams` behind its own.
fn with_map(packet: &[u8], streams: &[Stream]) -> Option<Vec<u8>> {
    let section = start_of(packet)?.get(1..)?;
    let length = usize::from(*section.get(1)? & 0x0F) << 8 | usize::from(*section.get(2)?);
    // Without its check sum.
    let mut section = section.get(..(3 + length).checked_sub(4)?)?.to_vec();
    for stream in streams {
        let [high, low] = stream.pid.to_be_bytes();
        let length = u8::try_from(stream.descriptors.len()).ok()?;
        section.extend_from_slice(&[0x06, 0xE0 | high, low, 0xF0, length]);
        section.extend_from_slice(&stream.descriptors);
    }
    let [high, low] = u16::try_from(section.len() + 4 - 3).ok()?.to_be_bytes();
    *section.get_mut(1)? = 0xB0 | high;
    *section.get_mut(2)? = low;
    let sum = crc32(&section);
    section.extend_from_slice(&sum.to_be_bytes());
    // (It starts right behind the packet's header and a pointer of 0.)
    let mut out = packet.get(..4)?.to_vec();
    *out.get_mut(3)? &= 0x1F;
    out.push(0);
    out.extend(section);
    (out.len() <= PACKET).then(|| {
        out.resize(PACKET, 0xFF);
        out
    })
}

/// A recording of a programme that has nothing.
pub fn empty() -> Vec<u8> {
    let packet = |pid: u16, data: &[u8]| {
        let [high, low] = pid.to_be_bytes();
        let mut packet = [&[0x47, 0x40 | high, low, 0x10, 0][..], data].concat();
        packet.resize(PACKET, 0xFF);
        packet
    };
    let programmes = section(0, 1, &[0, 1, 0xE1, 0]);
    let map = section(2, 1, &[0xFF, 0xFF, 0xF0, 0]);
    let mut out = [packet(0, &programmes), packet(0x100, &map)].concat();
    // (A stream is known by a few more packets than its own: null ones.)
    let nothing = [&[0x47, 0x1F, 0xFF, 0x10][..], &[0xFF; 184]].concat();
    out.extend(nothing.repeat(20));
    out
}

/// The recording `ts`, whose video is the first stream of its table, with `streams` beside the others. Each packet stands
/// in front of the first picture that is not before it.
pub fn with_streams(ts: &[u8], streams: &[Stream]) -> Vec<u8> {
    let packets = || {
        ts.as_chunks::<PACKET>()
            .0
            .iter()
            .map(<[u8; PACKET]>::as_slice)
    };
    let table = packets()
        .find(|packet| pid_of(packet) == 0)
        .and_then(start_of);
    // Behind a pointer, eight bytes of the section, and the programme's number.
    let map = table
        .and_then(|table| table.get(11..13))
        .map_or(0x1FFF, |pid| pid_of(&[&[0x47], pid].concat()));
    let first = packets()
        .find(|packet| pid_of(packet) == map)
        .and_then(start_of);
    let video = first.and_then(|section| {
        let more = usize::from(*section.get(12)?);
        Some(pid_of(
            &[&[0x47], section.get(14 + more..16 + more)?].concat(),
        ))
    });
    let picture = |packet: &[u8]| time_of(packet).filter(|_| Some(pid_of(packet)) == video);
    let start = packets().find_map(picture).unwrap_or(0);
    let mut waiting: Vec<(u64, u16, &[u8])> = streams
        .iter()
        .flat_map(|stream| {
            let packets = stream.packets.iter();
            packets.map(|(time, data)| (start + time, stream.pid, data.as_slice()))
        })
        .collect();
    waiting.sort_by_key(|(time, ..)| *time);
    let mut waiting = waiting.into_iter().peekable();
    let mut counters = std::collections::HashMap::new();
    let mut out = Vec::new();
    let mut write = |out: &mut Vec<u8>, (time, pid, data): (u64, u16, &[u8])| {
        let pes = pes_bytes(&Pes {
            pid,
            stream_id: 0xBD,
            extension: None,
            pts: Some(time),
            payload: data.to_vec(),
        });
        let [high, low] = pid.to_be_bytes();
        for (at, part) in pes.chunks(184).enumerate() {
            let counter = counters.entry(pid).or_insert(0u8);
            let room = 184 - part.len();
            let start = if at == 0 { 0x40 } else { 0 };
            let field = if room == 0 { 0x10 } else { 0x30 };
            out.extend_from_slice(&[0x47, start | high, low, field | *counter]);
            *counter = (*counter + 1) & 0x0F;
            if room > 0 {
                out.push((room - 1) as u8);
            }
            if room > 1 {
                out.push(0);
                out.resize(out.len() + room - 2, 0xFF);
            }
            out.extend_from_slice(part);
        }
    };
    for packet in packets() {
        if let Some(now) = picture(packet) {
            while let Some(next) = waiting.next_if(|(time, ..)| *time <= now) {
                write(&mut out, next);
            }
        }
        let changed = (pid_of(packet) == map).then(|| with_map(packet, streams));
        match changed.flatten() {
            Some(changed) => out.extend(changed),
            None => out.extend_from_slice(packet),
        }
    }
    for next in waiting {
        write(&mut out, next);
    }
    out
}

/// The packets of `recordings` of one programme each, sent beside each other (M6.1151), and a table of programmes that lists
/// `listed`: the number of each, and the PID of its map. Their own tables and descriptions (the PIDs up to 0x1F) are left
/// out.
pub fn one_channel(recordings: [&[u8]; 2], listed: &[(u16, u16)]) -> Vec<u8> {
    let entries = listed.iter().flat_map(|(number, map)| {
        let ([a, b], [high, low]) = (number.to_be_bytes(), map.to_be_bytes());
        [a, b, 0xE0 | high, low]
    });
    let entries: Vec<u8> = entries.collect();
    let mut table = [&[0x47, 0x40, 0, 0x10, 0][..], &section(0, 1, &entries)].concat();
    table.resize(PACKET, 0xFF);
    let recordings = recordings.map(|recording| -> Vec<&[u8; PACKET]> {
        let packets = recording.as_chunks::<PACKET>().0.iter();
        packets.filter(|packet| pid_of(*packet) > 0x1F).collect()
    });
    let length = recordings.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::new();
    for at in 0..length {
        if at % 200 == 0 {
            out.extend_from_slice(&table);
        }
        for packets in &recordings {
            let part = |at: usize| at * packets.len() / length;
            let packets = packets.iter().take(part(at + 1)).skip(part(at));
            out.extend(packets.copied().flatten());
        }
    }
    out
}

/// The recording `ts` without the times of the stream `pid`: some broadcasters send teletext so (EN 300 472, annex A).
pub fn without_times(ts: &[u8], pid: u16) -> Vec<u8> {
    let mut out = ts.to_vec();
    for packet in out.as_chunks_mut::<PACKET>().0 {
        if pid_of(packet) != pid || time_of(packet).is_none() {
            continue;
        }
        let behind = start_of(packet).map_or(0, <[u8]>::len);
        let header = PACKET - behind;
        // No time, and stuffing where it was.
        packet[header + 7] = 0;
        packet[header + 9..header + 14].fill(0xFF);
    }
    out
}

/// Japanese captions: data groups of caption data (STD-B24, volume 1 part 3, 9) as packets carry them (volume 3, 5.1).
pub mod arib {
    /// The descriptors of a caption stream (STD-B10, 6.2.16 and 6.2.20): the component's number, and captions as its data
    /// component.
    pub const DESCRIPTORS: [u8; 8] = [0x52, 1, 0x30, 0xFD, 3, 0x00, 0x08, 0x3D];

    /// The check sum of a data group (9.2): x^16 + x^12 + x^5 + 1.
    fn crc(data: &[u8]) -> u16 {
        data.iter().fold(0, |crc, byte| {
            (0..8).fold(crc ^ u16::from(*byte) << 8, |crc, _| {
                crc << 1 ^ if crc & 0x8000 == 0 { 0 } else { 0x1021 }
            })
        })
    }

    /// A length of three bytes and what it is the length of.
    fn sized(data: &[u8]) -> Vec<u8> {
        let length = (data.len() as u32).to_be_bytes();
        [&length[1..], data].concat()
    }

    /// The data unit `kind` with `data` (9.4): 0x20 are characters.
    pub fn unit(kind: u8, data: &[u8]) -> Vec<u8> {
        [&[0x1F, kind][..], &sized(data)].concat()
    }

    /// A packet's payload with the data group `id`.
    pub fn packet(id: u8, body: &[u8]) -> Vec<u8> {
        let length = (body.len() as u16).to_be_bytes();
        let group = [&[id << 2, 0, 0][..], &length, body].concat();
        let sum = crc(&group).to_be_bytes();
        [&[0x80, 0xFF, 0xF0][..], &group, &sum].concat()
    }

    /// A statement of language `language` (from 0) with the characters `text`.
    pub fn statement(language: u8, text: &[u8]) -> Vec<u8> {
        units(language, &unit(0x20, text))
    }

    /// A statement of language `language` (from 0) with the data units `units`.
    pub fn units(language: u8, units: &[u8]) -> Vec<u8> {
        packet(language + 1, &[&[0x3F][..], &sized(units)].concat())
    }

    /// Management data: each language's code and how it is written (the upper four bits: its format by Table 9-6, where 8 is
    /// a plane of 960 x 540 written in lines; the next two: 0 for the 8-unit code, 1 for Unicode), and the control codes
    /// for its layout.
    pub fn management(languages: &[(&[u8; 3], u8)], layout: &[u8]) -> Vec<u8> {
        let mut body = vec![0x3F, languages.len() as u8];
        for (number, (code, how)) in (0u8..).zip(languages) {
            body.push(number << 5 | 0x10);
            body.extend_from_slice(*code);
            body.push(*how);
        }
        let units = if layout.is_empty() {
            Vec::new()
        } else {
            unit(0x20, layout)
        };
        body.extend(sized(&units));
        packet(0, &body)
    }
}

/// Teletext pages (EN 300 706) as packets carry them (EN 300 472, 4).
pub mod teletext {
    /// A page as it is sent.
    pub struct Page<'a> {
        /// Its magazine, 1 to 8, and its number in it (two digits, each in four bits).
        pub magazine: u8,
        pub number: u8,
        /// The control bits C4 to C14 of its header, C4 first.
        pub control: [bool; 11],
        /// The rows 1 to 24 with their characters, each of seven bits.
        pub rows: &'a [(u8, &'a [u8])],
        /// The packets X/26 (Y 26) and the like: their Y, their number, and the 13 values of 18 bits they hold.
        pub additions: &'a [(u8, u8, Vec<u32>)],
    }

    /// The control bits of a subtitle page whose C12 to C14 are `national`: C4 (erase), C6 (subtitle), C7 (no header
    /// shown) and C8 (changed).
    pub const fn subtitle(national: u8) -> [bool; 11] {
        let n = national;
        [
            true,
            false,
            true,
            true,
            true,
            false,
            false,
            false,
            n & 4 != 0,
            n & 2 != 0,
            n & 1 != 0,
        ]
    }

    /// The descriptor of a programme's teletext (EN 300 468, 6.2.43): each page's language, type, magazine and number.
    pub fn descriptor(pages: &[(&[u8; 3], u8, u8, u8)]) -> Vec<u8> {
        let entries = pages.iter().flat_map(|(language, kind, magazine, number)| {
            let more = [kind << 3 | magazine & 7, *number];
            [&language[..], &more].concat()
        });
        let entries: Vec<u8> = entries.collect();
        [&[0x56, entries.len() as u8][..], &entries].concat()
    }

    /// Four bits with their protection (clause 8.2).
    fn hamming(value: u8) -> u8 {
        let bit = |at: u8| value >> at & 1;
        let (a, b, c, d) = (bit(0), bit(1), bit(2), bit(3));
        let sent = (1 ^ a ^ c ^ d)
            | a << 1
            | (1 ^ a ^ b ^ d) << 2
            | b << 3
            | (1 ^ a ^ b ^ c) << 4
            | c << 5
            | d << 7;
        // The last one makes the number of ones odd.
        if sent.count_ones() % 2 == 0 {
            sent | 0x40
        } else {
            sent
        }
    }

    /// Eighteen bits with their protection (clause 8.3).
    fn triplet(value: u32) -> [u8; 3] {
        let mut sent = 0u32;
        let mut left = value;
        for position in (1..24u32).filter(|position| !position.is_power_of_two()) {
            sent |= (left & 1) << (position - 1);
            left >>= 1;
        }
        for test in 0..5u32 {
            let ones = (1..24u32)
                .filter(|position| position >> test & 1 == 1 && sent >> (position - 1) & 1 == 1);
            if ones.count() % 2 == 0 {
                sent |= 1 << ((1 << test) - 1);
            }
        }
        if sent.count_ones().is_multiple_of(2) {
            sent |= 1 << 23;
        }
        let [a, b, c, _] = sent.to_le_bytes();
        [a, b, c]
    }

    /// A character of seven bits with its parity (clause 8.1).
    fn odd(code: u8) -> u8 {
        let code = code & 0x7F;
        if code.count_ones().is_multiple_of(2) {
            code | 0x80
        } else {
            code
        }
    }

    /// The data unit of a teletext packet: `data` are the 40 bytes behind its address.
    fn unit(magazine: u8, row: u8, data: &[u8]) -> Vec<u8> {
        let address = magazine & 7 | row << 3;
        // It is on line 7 of the first field, and starts with the framing code.
        let mut packet = vec![0xE7, 0xE4, hamming(address & 15), hamming(address >> 4)];
        packet.extend_from_slice(data);
        let bytes = packet.iter().enumerate().map(|(at, byte)| match at {
            0 | 1 => *byte,
            _ => byte.reverse_bits(),
        });
        [0x03, 0x2C].into_iter().chain(bytes).collect()
    }

    /// The header of page `number` with `control` (clause 9.3.1) and no words of its own.
    fn header(magazine: u8, number: u8, control: [bool; 11]) -> Vec<u8> {
        let bits = |bits: &[bool]| {
            let set = bits.iter().enumerate();
            set.fold(0u8, |value, (at, is_set)| value | u8::from(*is_set) << at)
        };
        let [c4, c5, c6, c7, c8, c9, c10, c11, c12, c13, c14] = control;
        let values = [
            number & 15,
            number >> 4,
            0,
            bits(&[false, false, false, c4]),
            0,
            bits(&[false, false, c5, c6]),
            bits(&[c7, c8, c9, c10]),
            bits(&[c11, c12, c13, c14]),
        ];
        let mut data: Vec<u8> = values.into_iter().map(hamming).collect();
        data.resize(40, odd(0x20));
        unit(magazine, 0, &data)
    }

    /// A packet's payload with `pages`, one after another, and the header that ends the last one (page FF).
    pub fn packet(pages: &[Page<'_>]) -> Vec<u8> {
        let mut out = vec![0x10];
        for page in pages {
            out.extend(header(page.magazine, page.number, page.control));
            for (row, text) in page.rows {
                let mut data: Vec<u8> = text.iter().map(|code| odd(*code)).collect();
                data.resize(40, odd(0x20));
                out.extend(unit(page.magazine, *row, &data));
            }
            for (row, number, values) in page.additions {
                let mut data = vec![hamming(*number)];
                data.extend(values.iter().copied().flat_map(triplet));
                data.resize(40, 0);
                out.extend(unit(page.magazine, *row, &data));
            }
        }
        if let Some(page) = pages.last() {
            out.extend(header(page.magazine, 0xFF, [false; 11]));
        }
        out
    }
}
