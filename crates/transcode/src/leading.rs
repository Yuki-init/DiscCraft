//! Where the video of an MPEG program or transport stream starts (M6.769, M6.770).
//!
//! A file cut out of a longer recording (a camcorder's next file, a recorder's edit, `ffmpeg -ss -c copy`) often
//! starts with an open GOP: an I picture, then B pictures shown before it that refer to a picture of the GOP before,
//! which is not in the file. One cut anywhere (a tuner's recording, a file split by size) starts in the middle of a
//! GOP, whose pictures cannot be shown up to the next I picture. The media reader leaves those pictures out and
//! counts its pictures and its sound from the first picture it shows; DiscCraft's own paths (the sound taken from
//! the file as it is, the video that goes on the disc as it is, the graphics card's reader) count from the earliest
//! picture's time, shown or not. Put together, the sound came two frames (67 ms, for the usual two B pictures) late
//! or early. [`video_start_90k`] is that earliest time, the one start every path counts from; [`crate::source`]
//! gives the media reader's pictures and sound that much later.
//!
//! [`starts_with_unshown_pictures`] tells such a file by its head alone, without its index: the packetised elementary
//! stream headers' PTS (ISO/IEC 13818-1 2.4.3.6 and 2.4.3.7; 2.5.3 the program stream's pack header; 2.4.3.2
//! transport packets; ISO/IEC 11172-1 2.4.3.3 an MPEG-1 system stream's packet header).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use craft_media::mpegts::{Codec, File, Kind, Unit};

use crate::media_cache::FileKey;

/// How much of the file is looked through.
const HEAD_BYTES: u64 = 4 * 1024 * 1024;
/// The video PES headers whose times are taken: the leading pictures follow the first I picture closely.
const HEADERS: usize = 64;
/// A second, 90 kHz: how far from the first picture's time those of the start are looked for.
const SECOND_90K: i64 = 90_000;

/// When the video of a program or transport stream starts (90 kHz): the earliest time of its first pictures, shown
/// or not (module doc); `None` without video, or when it has no times. A clock that jumps later on does not matter.
#[must_use]
pub fn video_start_90k(file: &File) -> Option<i64> {
    let stream = file
        .find(Kind::Video, |codec| {
            matches!(codec, Codec::Mpeg2Video | Codec::H264)
        })
        .or_else(|| file.find(Kind::Video, |_| true))?;
    units_start_90k(&file.streams.get(stream)?.units)
}

/// [`video_start_90k`] of a video stream's units (decode order), or of those from the start of one of the recordings
/// joined in it on.
#[must_use]
pub fn units_start_90k(units: &[Unit]) -> Option<i64> {
    earliest_near_the_first(units.iter().map(|unit| unit.pts))
}

/// The earliest of the times (decode order) from the first one on, while they stay within a second of it: a clock
/// that starts again later in the file is not its start.
fn earliest_near_the_first(times: impl Iterator<Item = Option<i64>> + Clone) -> Option<i64> {
    let first = times.clone().flatten().next()?;
    times
        .map_while(|time| match time {
            None => Some(first),
            Some(time) if time.abs_diff(first) <= SECOND_90K.unsigned_abs() => Some(time),
            Some(_) => None,
        })
        .min()
}

/// Whether the program or transport stream at `path` starts with pictures that are not shown (module doc): the B
/// pictures of an open GOP, or the rest of a GOP cut in two. What DiscCraft made of such a file before M6.769 started
/// at its first shown picture, so the names of its cached transcodes say it (those of every other file stay as they
/// were). The answer is remembered while the file stays as it is.
#[must_use]
pub fn starts_with_unshown_pictures(path: &Path) -> bool {
    /// The most answers kept.
    const KEPT: usize = 10_000;
    static KNOWN: LazyLock<Mutex<HashMap<FileKey, bool>>> = LazyLock::new(Mutex::default);

    let Some(key) = FileKey::of(path) else {
        return false;
    };
    let known = |known: &Mutex<HashMap<FileKey, bool>>| known.lock().ok()?.get(&key).copied();
    if let Some(answer) = known(&KNOWN) {
        return answer;
    }
    let answer = head_of(path).is_some_and(|head| head_starts_unshown(&head));
    if let Ok(mut known) = KNOWN.lock() {
        if known.len() >= KEPT {
            known.clear();
        }
        let _ = known.insert(key, answer);
    }
    answer
}

/// The first [`HEAD_BYTES`] of `path` (M6.1151: with one programme's packets).
pub(crate) fn head_of(path: &Path) -> Option<Vec<u8>> {
    crate::programmes::head_of(path, HEAD_BYTES)
}

/// [`starts_with_unshown_pictures`] of a file's head: a picture is shown before the first one, or the first one's
/// bytes have no sequence header (parameter sets), which an I picture that starts a GOP has before it.
fn head_starts_unshown(head: &[u8]) -> bool {
    let starts = if crate::ts_streams::packet_layout(head).is_some() {
        transport_times(head).unwrap_or_default()
    } else {
        program_times(head)
    };
    let Some(&(first, opens)) = starts.first() else {
        return false;
    };
    !opens
        || starts
            .iter()
            .any(|(time, _)| *time < first && first - time <= SECOND_90K)
}

/// Whether the bytes of a video PES packet's start hold an MPEG-1 / MPEG-2 sequence header (ISO/IEC 13818-2 6.2.2.1),
/// an H.264 sequence parameter set (ITU-T H.264 7.4.1, type 7) or an HEVC parameter set (ITU-T H.265 7.4.2.2,
/// types 32 and 33).
fn opens_a_gop(payload: &[u8]) -> bool {
    payload
        .windows(4)
        .any(|window| matches!(window, [0, 0, 1, 0xB3 | 0x27 | 0x47 | 0x67 | 0x40 | 0x42]))
}

/// The times of the first video PES packets of a transport stream's head, each with whether it opens a GOP
/// ([`opens_a_gop`]): the first video stream its programme lists (MPEG-1 / MPEG-2 video, MPEG-4 part 2, H.264, HEVC,
/// VC-1).
fn transport_times(head: &[u8]) -> Option<Vec<(i64, bool)>> {
    let (layout, streams) = crate::ts_streams::programme(head)?;
    let (_, pid) = streams
        .into_iter()
        .find(|(kind, _)| matches!(kind, 0x01 | 0x02 | 0x10 | 0x1B | 0x24 | 0xEA))?;
    let mut times = Vec::new();
    for packet in crate::ts_streams::packets(head, layout) {
        // A packet of the stream that starts a PES packet, with a payload.
        let starts = packet.get(1).is_some_and(|byte| byte & 0x40 != 0);
        let Some((_, payload)) =
            crate::ts_streams::payload(packet).filter(|(of, _)| *of == pid && starts)
        else {
            continue;
        };
        if let Some(time) = payload
            .get(..3)
            .filter(|prefix| *prefix == [0, 0, 1])
            .and_then(|_| pes_pts(payload))
        {
            times.push((time, opens_a_gop(payload)));
            if times.len() == HEADERS {
                break;
            }
        }
    }
    Some(times)
}

/// The times of the first video PES packets (stream ids 0xE0 to 0xEF) of a program stream's head, walking it pack
/// by pack and packet by packet (a start code met inside another stream's payload is skipped over with it).
fn program_times(head: &[u8]) -> Vec<(i64, bool)> {
    let videos = crate::ps_streams::packets(head).filter(|(id, _)| (0xE0..=0xEF).contains(id));
    let times = videos.filter_map(|(_, packet)| Some((pes_pts(packet)?, opens_a_gop(packet))));
    times.take(HEADERS).collect()
}

/// The presentation time of the PES packet that starts `packet` (at its start code prefix): MPEG-2's PES header
/// (its flags say whether there is a PTS) or MPEG-1's packet header (stuffing, an optional buffer size, then the
/// time stamps).
fn pes_pts(packet: &[u8]) -> Option<i64> {
    let header = packet.get(6..)?;
    let first = *header.first()?;
    if first & 0xC0 == 0x80 {
        // '10', the flags, PTS_DTS_flags in the top two bits of the next byte, the header's length, then the PTS.
        let flags = *header.get(1)?;
        return (flags & 0x80 != 0)
            .then(|| timestamp(header.get(3..8)?))
            .flatten();
    }
    let mut at = header.iter().position(|&byte| byte != 0xFF)?;
    if header.get(at)? & 0xC0 == 0x40 {
        at += 2;
    }
    let marker = header.get(at)? >> 4;
    matches!(marker, 0b0010 | 0b0011)
        .then(|| timestamp(header.get(at..at + 5)?))
        .flatten()
}

/// A 33-bit time stamp in its five bytes (with their marker bits).
fn timestamp(bytes: &[u8]) -> Option<i64> {
    let &[a, b, c, d, e] = bytes else {
        return None;
    };
    Some(
        (i64::from((a >> 1) & 0x07) << 30)
            | (i64::from(b) << 22)
            | (i64::from(c >> 1) << 15)
            | (i64::from(d) << 7)
            | i64::from(e >> 1),
    )
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::{
        earliest_near_the_first, head_starts_unshown, program_times, starts_with_unshown_pictures,
        timestamp, transport_times,
    };

    /// A time stamp's five bytes, with the marker bits and the `prefix` nibble.
    fn stamp(prefix: u8, time: i64) -> [u8; 5] {
        [
            (prefix << 4) | (((time >> 30) & 0x07) as u8) << 1 | 1,
            ((time >> 22) & 0xFF) as u8,
            ((((time >> 15) & 0x7F) as u8) << 1) | 1,
            ((time >> 7) & 0xFF) as u8,
            (((time & 0x7F) as u8) << 1) | 1,
        ]
    }

    /// An MPEG-2 PES packet of `stream` with a PTS and a payload starting with the start code `code`.
    fn pes_of(stream: u8, time: i64, code: u8) -> Vec<u8> {
        let mut packet = vec![0, 0, 1, stream, 0, 0, 0x80, 0x80, 5];
        packet.extend_from_slice(&stamp(0b0010, time));
        packet.extend_from_slice(&[0, 0, 1, code, 1, 2, 3]);
        let length = (packet.len() - 6) as u16;
        packet[4..6].copy_from_slice(&length.to_be_bytes());
        packet
    }

    /// [`pes_of`] a picture (a picture header's start code).
    fn pes(stream: u8, time: i64) -> Vec<u8> {
        pes_of(stream, time, 0)
    }

    /// The video times of a program stream's head.
    fn program(head: &[u8]) -> Vec<i64> {
        program_times(head)
            .into_iter()
            .map(|(time, _)| time)
            .collect()
    }

    /// An MPEG-2 pack header.
    fn pack() -> Vec<u8> {
        vec![0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xC3, 0xF8]
    }

    #[test]
    fn time_stamps_read_back() {
        for time in [0, 1, 90_000, 8_589_934_591] {
            assert_eq!(timestamp(&stamp(0b0010, time)), Some(time));
        }
    }

    #[test]
    fn a_program_streams_video_times_are_read() {
        // The I picture first (in decode order), then the two B pictures shown before it; sound in between, with a
        // start code of a video stream inside its payload that must not be read.
        let mut head = pack();
        head.extend(pes(0xE0, 80_000));
        let mut sound = pes(0xBD, 1_000);
        sound.extend_from_slice(&[0, 0, 1, 0xE0, 0, 9, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1]);
        let length = (sound.len() - 6) as u16;
        sound[4..6].copy_from_slice(&length.to_be_bytes());
        head.extend(sound);
        head.extend(pack());
        head.extend(pes(0xE0, 73_994));
        head.extend(pes(0xE0, 76_997));
        assert_eq!(program(&head), [80_000, 73_994, 76_997]);
    }

    #[test]
    fn an_mpeg1_packet_header_is_read_too() {
        // Stuffing, the buffer size, then a PTS and a DTS.
        let mut packet = vec![0, 0, 1, 0xE0, 0, 0, 0xFF, 0xFF, 0x60, 0x2E];
        packet.extend_from_slice(&stamp(0b0011, 45_000));
        packet.extend_from_slice(&stamp(0b0001, 42_000));
        let length = (packet.len() - 6) as u16;
        packet[4..6].copy_from_slice(&length.to_be_bytes());
        let mut head = vec![0, 0, 1, 0xBA, 0x21, 0, 1, 0, 1, 0x80, 0, 1];
        head.extend(packet);
        assert_eq!(program(&head), [45_000]);
    }

    /// Transport packets of `pid` carrying `data` (the first one starting it), padded with an adaptation field.
    fn transport(pid: u16, data: &[u8], table: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for (index, chunk) in data.chunks(if table { 183 } else { 184 }).enumerate() {
            let start = index == 0;
            let mut packet = vec![
                0x47,
                (u8::from(start) << 6) | ((pid >> 8) as u8 & 0x1F),
                (pid & 0xFF) as u8,
            ];
            let mut payload = Vec::new();
            if table && start {
                payload.push(0);
            }
            payload.extend_from_slice(chunk);
            let room = 184 - payload.len();
            if room == 0 {
                packet.push(0x10);
            } else {
                packet.push(0x30);
                packet.push((room - 1) as u8);
                if room > 1 {
                    packet.push(0);
                    packet.extend(std::iter::repeat_n(0xFF, room - 2));
                }
            }
            packet.extend(payload);
            assert_eq!(packet.len(), 188);
            out.extend(packet);
        }
        out
    }

    #[test]
    fn a_transport_streams_video_times_are_read() {
        // PAT: programme 1 on PID 0x100; PMT: H.264 on 0x1011, AC-3 on 0x1100. CRCs are not checked.
        let pat = [
            0x00, 0xB0, 0x0D, 0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00, 0, 0, 0, 0,
        ];
        let pmt = [
            0x02, 0xB0, 0x17, 0, 1, 0xC1, 0, 0, 0xF0, 0x11, 0xF0, 0, 0x1B, 0xF0, 0x11, 0xF0, 0,
            0x81, 0xF1, 0x00, 0xF0, 0, 0, 0, 0, 0,
        ];
        let mut head = transport(0, &pat, true);
        head.extend(transport(0x100, &pmt, true));
        head.extend(transport(0x1100, &pes(0xBD, 10), false));
        // H.264: the sequence parameter set first, then slices.
        for (time, code) in [(160_590, 0x67), (154_584, 0x41), (157_587, 0x01)] {
            head.extend(transport(0x1011, &pes_of(0xE0, time, code), false));
        }
        assert_eq!(
            transport_times(&head),
            Some(vec![(160_590, true), (154_584, false), (157_587, false)])
        );
        assert!(head_starts_unshown(&head));
    }

    /// A program stream's head: an I picture that starts a GOP (or not), then pictures at `times`.
    fn recording(starts_a_gop: bool, first: i64, times: &[i64]) -> Vec<u8> {
        let mut head = pack();
        head.extend(pes_of(0xE0, first, if starts_a_gop { 0xB3 } else { 0 }));
        for &time in times {
            head.extend(pes(0xE0, time));
        }
        head
    }

    #[test]
    fn pictures_that_are_not_shown_at_the_start_are_told() {
        // A closed GOP; an open one; the rest of a GOP cut in two.
        assert!(!head_starts_unshown(&recording(
            true,
            80_000,
            &[89_009, 83_003]
        )));
        assert!(head_starts_unshown(&recording(
            true,
            80_000,
            &[73_994, 76_997]
        )));
        assert!(head_starts_unshown(&recording(
            false,
            80_000,
            &[89_009, 83_003]
        )));
        // A clock that jumps back far is another recording's.
        assert!(!head_starts_unshown(&recording(true, 8_000_000, &[0])));
        assert!(!head_starts_unshown(&[0, 0, 1, 0xBA]));
        assert!(!head_starts_unshown(&[]));
    }

    #[test]
    fn a_file_is_asked_once_and_again_when_it_changed() {
        let dir = disccraft_test_support::TempDir::new("leading").unwrap();
        let path = dir.join("cut.mpg");
        std::fs::write(&path, recording(true, 80_000, &[73_994, 76_997, 89_009])).unwrap();
        assert!(starts_with_unshown_pictures(&path));
        assert!(starts_with_unshown_pictures(&path));
        std::fs::write(&path, recording(true, 80_000, &[89_009, 83_003])).unwrap();
        assert!(!starts_with_unshown_pictures(&path));
        assert!(!starts_with_unshown_pictures(&dir.join("none.mpg")));
    }

    #[test]
    fn the_start_is_the_earliest_time_near_the_first_picture() {
        let start = |times: &[Option<i64>]| earliest_near_the_first(times.iter().copied());
        // An open GOP's B pictures after its I picture, one without a time.
        assert_eq!(
            start(&[Some(80_000), None, Some(73_994), Some(89_009)]),
            Some(73_994)
        );
        // A clock that starts again later in the file is not its start.
        assert_eq!(
            start(&[Some(800_000), Some(806_006), Some(0), Some(3003)]),
            Some(800_000)
        );
        assert_eq!(start(&[None, None]), None);
        assert_eq!(start(&[]), None);
    }
}
