//! H.264 made by hand, right and then wrong in one thing, through the checks; and as a clip of a disc.

use super::avc::Avc;
use super::found::Found;
use super::mpeg2::Mpeg2;
use crate::verify::{Out, VerifyReport, verify_streams};
use disccraft_test_support::TempDir;

/// No problem.
const NONE: [String; 0] = [];
/// 27 MHz.
const PICTURE: i64 = 27_000_000 / 25;
/// A picture of 25 a second, 90 kHz.
const TICKS: i64 = 3_600;

#[derive(Default)]
struct Writer {
    bits: Vec<bool>,
}

impl Writer {
    fn put(&mut self, value: u32, count: u32) -> &mut Self {
        let bits = (0..count).rev().map(|at| value >> at & 1 == 1);
        self.bits.extend(bits);
        self
    }

    fn ue(&mut self, value: u32) -> &mut Self {
        let long = (value + 1).ilog2();
        self.put(0, long).put(value + 1, long + 1)
    }

    /// The bytes, the stop bit behind the bits.
    fn bytes(&mut self) -> Vec<u8> {
        self.put(1, 1);
        while !self.bits.len().is_multiple_of(8) {
            self.bits.push(false);
        }
        self.bits.chunks(8).map(byte).collect()
    }
}

fn byte(bits: &[bool]) -> u8 {
    bits.iter().fold(0, |byte, bit| byte << 1 | u8::from(*bit))
}

/// A NAL unit with its start code.
fn nal(header: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, header];
    let mut zeros = 0;
    for byte in payload {
        if zeros == 2 && *byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        out.push(*byte);
    }
    out
}

/// What a stream says, and what it is.
#[derive(Clone)]
struct Stream {
    /// The rate (64 bit/s) and the buffer (16 bits).
    rate: u32,
    size: u32,
    constant: bool,
    /// The first delay and the sum of the two (90 kHz).
    delay: u32,
    sum: u32,
    slices: usize,
    delimiters: bool,
    /// Parameter sets and a buffering period at every IDR picture.
    sets: bool,
    periods: bool,
    pic_struct: u32,
    pictures: usize,
    /// The pictures from one IDR picture to the next.
    group: usize,
    /// How long after it is decoded a picture is shown (pictures), by its message and by its PES packet.
    shown: (u32, i64),
    /// The picture that is larger than the others, and its bytes.
    large: (usize, usize),
    /// The picture whose PES packet says half a picture more.
    late: Option<usize>,
    /// The picture that is not there.
    lost: Option<usize>,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            // 4 Mbit/s and 4 Mbit.
            rate: 62_500,
            size: 250_000,
            constant: false,
            delay: 45_000,
            sum: 45_000,
            slices: 4,
            delimiters: true,
            sets: true,
            periods: true,
            pic_struct: 0,
            pictures: 30,
            group: 12,
            shown: (0, 0),
            large: (0, 60_000),
            late: None,
            lost: None,
        }
    }
}

impl Stream {
    fn sequence(&self) -> Vec<u8> {
        let mut w = Writer::default();
        // High at level 4.1; 4:2:0 of 8 bits; 8 bits of frame_num; the order of display is that of the coded pictures.
        w.put(100, 8).put(0, 8).put(41, 8).ue(0);
        w.ue(1).ue(0).ue(0).put(0, 2).ue(4).ue(2).ue(2).put(0, 1);
        // 120 macroblocks by 68, frames only, 8x8 direct, 8 lines cut.
        w.ue(119).ue(67).put(0b11, 2);
        w.put(1, 1).ue(0).ue(0).ue(0).ue(4);
        // The clock: 50 ticks a second, fixed.
        w.put(1, 1)
            .put(0, 4)
            .put(1, 1)
            .put(1, 32)
            .put(50, 32)
            .put(1, 1);
        for _ in 0..2 {
            w.put(1, 1).ue(0).put(0, 8);
            w.ue(self.rate - 1)
                .ue(self.size - 1)
                .put(self.constant.into(), 1);
            w.put(23, 5).put(17, 5).put(17, 5).put(0, 5);
        }
        w.put(0, 1).put(1, 1).put(0, 1);
        nal(0x67, &w.bytes())
    }

    fn messages(&self, number: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let first = number.is_multiple_of(self.group);
        if first && self.periods {
            let mut w = Writer::default();
            w.ue(0);
            for _ in 0..2 {
                w.put(self.delay, 24).put(self.sum - self.delay, 24);
            }
            let message = w.bytes();
            out.extend([0, message.len() as u8]);
            out.extend(message);
        }
        let since = match number {
            0 => 0,
            _ if first => self.group,
            _ => number % self.group,
        };
        let mut w = Writer::default();
        w.put(since as u32 * 2, 18).put(self.shown.0 * 2, 18);
        let message = w.put(self.pic_struct, 4).bytes();
        out.extend([1, message.len() as u8]);
        out.extend(message);
        out.push(0x80);
        nal(0x06, &out)
    }

    /// Picture `number`: an IDR picture or a P picture, all of them to refer to.
    fn picture(&self, number: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let first = number.is_multiple_of(self.group);
        if self.delimiters {
            out.extend(nal(0x09, &[0xF0]));
        }
        if first && self.sets {
            out.extend(self.sequence());
            let mut w = Writer::default();
            w.ue(0)
                .ue(0)
                .put(0, 2)
                .ue(0)
                .ue(0)
                .ue(0)
                .put(0, 3)
                .ue(0)
                .ue(0)
                .ue(0);
            out.extend(nal(0x68, &w.put(0, 3).bytes()));
        }
        out.extend(self.messages(number));
        let bytes = if number == self.large.0 {
            self.large.1
        } else {
            4_000
        };
        for slice in 0..self.slices {
            let mut w = Writer::default();
            w.ue(slice as u32 * 2_040)
                .ue(if first { 7 } else { 5 })
                .ue(0);
            w.put((number % self.group) as u32, 8);
            if first {
                w.ue(0).put(0, 2);
            } else {
                w.put(0, 3);
            }
            let mut data = w.bytes();
            data.resize(bytes / self.slices, 0xAA);
            out.extend(nal(if first { 0x65 } else { 0x41 }, &data));
        }
        out
    }

    /// Every picture's presentation and decoding time (90 kHz), and its bytes.
    fn units(&self) -> Vec<(i64, i64, Vec<u8>)> {
        let there = (0..self.pictures).filter(|number| Some(*number) != self.lost);
        there
            .map(|number| {
                let late = if Some(number) == self.late {
                    TICKS / 2
                } else {
                    0
                };
                let decoded = 90_000 + number as i64 * TICKS + late;
                (
                    decoded + self.shown.1 * TICKS,
                    decoded,
                    self.picture(number),
                )
            })
            .collect()
    }

    /// The errors (or all) of the stream, without the buffers of the packets.
    fn problems(&self) -> Vec<String> {
        let (mut avc, mut found) = (Avc::default(), Found::default());
        for (pts, dts, data) in self.units() {
            avc.take((pts, dts), &data, &mut found);
        }
        avc.check(&mut found);
        let mut out = Out::default();
        found.report("clip", &mut out);
        let problems = out.problems.iter();
        problems
            .map(|problem| format!("[{}] {}: {}", problem.kind, problem.object, problem.message))
            .collect()
    }
}

/// A picture of MPEG-2 that starts a closed group, its sequence header saying `rate` (400 bit/s) and 597 units of buffer, and
/// `bytes` of data behind its headers.
fn mpeg2_picture(rate: u32, ended: bool, bytes: usize) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0xB3];
    let mut w = Writer::default();
    w.put(1920, 12).put(1080, 12).put(3, 4).put(3, 4);
    w.put(rate, 18).put(1, 1).put(597, 10);
    out.extend(w.put(0, 3).bits.chunks(8).map(byte));
    // Main profile at high level, interlaced, 4:2:0, the group, the picture.
    out.extend([0, 0, 1, 0xB5, 0x14, 0x42, 0, 1, 0, 0]);
    out.extend([0, 0, 1, 0xB8, 0, 8, 0, 0x40]);
    out.extend([0, 0, 1, 0x00, 0, 0x0F, 0xFF, 0xF8]);
    out.extend([0, 0, 1, 1]);
    out.resize(out.len() + bytes, 0xAA);
    if ended {
        out.extend([0, 0, 1, 0xB7]);
    }
    out
}

#[test]
fn a_sequence_header_is_the_one_before_it_again() {
    let problems = |pictures: &[(u32, bool)]| {
        let (mut mpeg2, mut found) = (Mpeg2::default(), Found::default());
        for (number, (rate, ended)) in pictures.iter().enumerate() {
            let data = mpeg2_picture(*rate, *ended, 100_000);
            assert!(mpeg2.take(number as i64 * TICKS, &data, &mut found));
        }
        let lines = mpeg2.check(&mut found);
        let mut out = Out::default();
        found.report("clip", &mut out);
        let told = out.problems.iter();
        let told: Vec<String> = told
            .map(|problem| format!("{}: {}", problem.object, problem.message))
            .collect();
        (lines.join("\n"), told)
    };
    // 25 Mbit/s.
    let (said, told) = problems(&[(62_500, false); 3]);
    assert_eq!(told, NONE);
    for wanted in ["1920x1080", "says 25.0 Mbit/s", "sequence headers: 1"] {
        assert!(said.contains(wanted), "no {wanted} in {said}");
    }
    let (_, told) = problems(&[(62_500, false), (100_000, false), (100_000, false)]);
    let wanted = "picture 2 (0.04 s): another sequence header than before it (25.0 Mbit/s, then 40.0), and no end of sequence between them";
    assert_eq!(told, [wanted]);
    let (_, told) = problems(&[(62_500, true), (100_000, false)]);
    assert_eq!(told, NONE);
}

/// Asserts that a stream changed by `change` has a problem with each of `wanted` in it.
#[track_caller]
fn finds(wanted: &[&str], change: impl Fn(&mut Stream)) {
    let mut stream = Stream::default();
    change(&mut stream);
    let problems = stream.problems();
    for wanted in wanted {
        assert!(
            problems.iter().any(|problem| problem.contains(wanted)),
            "no {wanted} in {problems:#?}"
        );
    }
}

#[test]
fn a_stream_that_keeps_to_the_recommendation_has_no_problem() {
    assert_eq!(Stream::default().problems(), NONE);
}

#[test]
fn the_headers_at_the_pictures_are_checked() {
    finds(&["no access unit delimiter"], |stream| {
        stream.delimiters = false
    });
    finds(&["2 slices"], |stream| stream.slices = 2);
    finds(&["no buffering period starts at it"], |stream| {
        stream.periods = false
    });
    // A field's message on a frame; and a frame that is not there.
    finds(&["[timing]", "pic_struct Some(1)"], |stream| {
        stream.pic_struct = 1
    });
    finds(&["frame_num is 6, not the next one"], |stream| {
        stream.lost = Some(5)
    });
}

#[test]
fn parameter_sets_are_wanted_where_a_player_can_start() {
    let stream = Stream::default();
    let bare = Stream {
        sets: false,
        ..stream.clone()
    };
    let (mut avc, mut found) = (Avc::default(), Found::default());
    for number in 0..24 {
        let of = if number < 12 { &stream } else { &bare };
        let at = 90_000 + number as i64 * TICKS;
        let starts = avc.take((at, at), &of.picture(number), &mut found);
        assert_eq!(starts, number % 12 == 0);
    }
    avc.check(&mut found);
    let mut out = Out::default();
    found.report("clip", &mut out);
    assert_eq!(out.problems.len(), 1);
    let problem = &out.problems[0];
    assert_eq!(problem.object, "picture 13 (0.48 s)");
    assert!(problem.message.contains("no parameter sets"));
}

#[test]
fn the_buffer_the_stream_says_is_run() {
    // 320,000 bytes are 640 ms at 4 Mbit/s, and the first delay is 500 ms.
    finds(&["comes 140."], |stream| stream.large = (0, 320_000));
    // Filled all the time, a buffer of a second runs over soon after its first delay of a second; not when it is filled
    // only as fast as it has to be.
    finds(&["the buffer of 4000000 bits has to hold"], |stream| {
        (stream.constant, stream.delay, stream.sum) = (true, 90_000, 90_000);
        stream.pictures = 200;
    });
    let full = Stream {
        pictures: 200,
        delay: 90_000,
        sum: 90_000,
        ..Stream::default()
    };
    let problems = full.problems();
    assert!(
        problems
            .iter()
            .all(|problem| !problem.contains("has to hold")),
        "{problems:#?}"
    );
    finds(
        &["a first delay of 99000; the buffer fills in 90000"],
        |stream| {
            (stream.delay, stream.sum) = (99_000, 99_000);
        },
    );
    // 62,500 << 6 is 4 Mbit/s, and a Blu-ray has 40.
    finds(&["a Blu-ray has 40000000 and 30000000"], |stream| {
        stream.rate = 640_000;
    });
}

/// M6.1172: two recordings one after another, each with the buffer its own parameter set says: 2 Mbit, which 4 Mbit/s fill in
/// 45,000, and twice that.
#[test]
fn each_picture_goes_by_its_own_buffer() {
    let problems = |first: &Stream, second: &Stream| {
        let (mut avc, mut found) = (Avc::default(), Found::default());
        for number in 0..24 {
            let of = if number < 12 { first } else { second };
            let at = 90_000 + number as i64 * TICKS;
            avc.take((at, at), &of.picture(number), &mut found);
        }
        avc.check(&mut found);
        let mut out = Out::default();
        found.report("clip", &mut out);
        let problems = out.problems.into_iter();
        problems.map(|problem| problem.message).collect::<Vec<_>>()
    };
    let small = Stream {
        size: 125_000,
        ..Stream::default()
    };
    let large = Stream {
        delay: 46_000,
        sum: 46_000,
        ..Stream::default()
    };
    assert_eq!(problems(&small, &large), NONE);
    let wrong = Stream {
        size: 125_000,
        ..large.clone()
    };
    let told = problems(&small, &wrong);
    let wanted = "a first delay of 46000; the buffer fills in 45000";
    assert!(
        told.iter().any(|problem| problem.contains(wanted)),
        "{told:?}"
    );
}

#[test]
fn a_picture_is_no_larger_and_no_sooner_than_its_level_allows() {
    // 384 bytes a macroblock, and half of them: of the first picture's own, and of as many as the level takes in the time
    // since the one before it.
    finds(&["1600004 bytes; the level allows 1568293"], |stream| {
        stream.large = (0, 1_600_000)
    });
    finds(&["1900004 bytes; the level allows 1889010"], |stream| {
        stream.large = (3, 1_900_000)
    });
    // Two fields and the frame behind them: the second field takes half as long as a frame.
    let mut avc = Avc::default();
    for (pts, dts, data) in Stream::default().units() {
        avc.take((pts, dts), &data, &mut Found::default());
    }
    let sizes = |avc: &Avc| {
        let (mut found, mut out) = (Found::default(), Out::default());
        let _ = avc.check_sizes(&mut found);
        found.report("clip", &mut out);
        out.problems
    };
    for number in 3..5 {
        avc.coded[number].picture.header.field = Some(number == 4);
    }
    (avc.coded[4].number, avc.coded[4].dts) = (1, avc.coded[3].dts);
    for coded in &mut avc.coded[5..] {
        coded.dts -= TICKS;
    }
    assert_eq!(sizes(&avc), []);
    // Behind a frame so soon is too soon.
    for coded in &mut avc.coded[8..] {
        coded.dts -= TICKS / 2;
    }
    let problems = sizes(&avc);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].object, "picture 9 (0.26 s)");
    assert!(
        problems[0]
            .message
            .contains("for which the level takes 33.20 ms")
    );
}

#[test]
fn a_player_can_start_often_enough() {
    // 28 pictures of 25 a second; that is all right at 4 Mbit/s, and 60 are not.
    finds(
        &["1.120 s to the next picture a player can start at; a Blu-ray has 1 "],
        |stream| {
            (stream.rate, stream.size) = (625_000, 1_875_000);
            (stream.group, stream.pictures) = (28, 60);
        },
    );
    let slow = Stream {
        group: 28,
        pictures: 60,
        ..Stream::default()
    };
    assert_eq!(slow.problems(), NONE);
    finds(&["2.400 s to the next picture"], |stream| {
        (stream.group, stream.pictures) = (60, 130);
    });
}

#[test]
fn the_times_of_the_messages_are_the_packets() {
    finds(&["it decoded -20.00 ms from"], |stream| {
        stream.late = Some(7)
    });
    finds(&["it shown -40.00 ms from"], |stream| stream.shown = (0, 1));
}

#[test]
fn a_decoder_keeps_no_more_than_the_level_has() {
    // Four frames of 1920x1080 at level 4.1.
    finds(
        &["a decoder keeps 5 pictures; the stream says 4"],
        |stream| {
            stream.shown = (10, 10);
        },
    );
}

/// A clip on its way to a file: packets that arrive one after another.
struct Clip {
    data: Vec<u8>,
    now: i64,
    /// The packet rate (27 MHz from one to the next).
    apart: i64,
    /// The clock when the first packet arrives.
    clock: i64,
}

impl Clip {
    /// A packet of `pid` with as much of `payload` as it holds; how much that was.
    fn packet(&mut self, pid: u16, begins: bool, clock: bool, payload: &[u8]) -> usize {
        let mut field = Vec::new();
        if clock {
            let now = self.clock + self.now;
            let bits = (now / 300) << 15 | 0x7E00 | (now % 300);
            field.push(0x10);
            field.extend_from_slice(&bits.to_be_bytes()[2..]);
        }
        let room = 184 - if clock { field.len() + 1 } else { 0 };
        let take = payload.len().min(room);
        let stuffed = clock || take < room;
        let mut packet = vec![0x47, u8::from(begins) << 6 | (pid >> 8) as u8, pid as u8];
        packet.push(u8::from(stuffed) << 5 | u8::from(take > 0) << 4);
        if stuffed {
            let length = 183 - take;
            if field.is_empty() && length > 0 {
                field.push(0);
            }
            field.resize(length, 0xFF);
            packet.push(length as u8);
            packet.extend(field);
        }
        packet.extend_from_slice(&payload[..take]);
        assert_eq!(packet.len(), 188);
        self.data
            .extend_from_slice(&(self.now as u32).to_be_bytes());
        self.data.extend(packet);
        self.now += self.apart;
        take
    }

    /// The clip of `stream`, each picture's packets `ahead` (27 MHz) before it is decoded at the earliest.
    fn new(stream: &Stream, apart: i64, ahead: i64) -> Self {
        let units = stream.units();
        let mut clip = Self {
            data: Vec::new(),
            now: 0,
            apart,
            clock: units[0].1 * 300 - ahead,
        };
        // A pointer, and a program map with the video alone.
        let mut map = vec![0, 2, 0xB0, 18, 0, 1, 0xC1, 0, 0, 0xF0, 0x01, 0xF0, 0];
        map.extend([0x1B, 0xF0, 0x11, 0xF0, 0, 0, 0, 0, 0]);
        clip.packet(0x100, true, false, &map);
        let mut clocked = -PICTURE;
        for (pts, dts, data) in units {
            clip.now = clip.now.max(dts * 300 - ahead - clip.clock);
            let time = |mark: u8, time: i64| {
                [
                    mark << 4 | (time >> 29 & 0x0E) as u8 | 1,
                    (time >> 22) as u8,
                    (time >> 14) as u8 | 1,
                    (time >> 7) as u8,
                    (time << 1) as u8 | 1,
                ]
            };
            let mut packet = vec![0, 0, 1, 0xE0, 0, 0, 0x80, 0xC0, 10];
            packet.extend(time(3, pts));
            packet.extend(time(1, dts));
            packet.extend(data);
            let (mut rest, mut begins) = (&packet[..], true);
            while !rest.is_empty() {
                if clip.now >= clocked + PICTURE {
                    clocked = clip.now;
                    clip.packet(0x1001, false, true, &[]);
                }
                let took = clip.packet(0x1011, begins, false, rest);
                (rest, begins) = (&rest[took..], false);
            }
        }
        clip
    }

    /// The report of a disc with this clip and nothing else.
    fn report(&self) -> VerifyReport {
        let dir = TempDir::new("verify-streams").unwrap();
        let folder = dir.join("BDMV/STREAM");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("00001.m2ts"), &self.data).unwrap();
        // (What makes a folder a Blu-ray's.)
        std::fs::write(dir.join("BDMV/index.bdmv"), b"INDX0200").unwrap();
        verify_streams(dir.path())
    }

    /// The problems of the clip, without those of the rest of the disc.
    fn problems(&self) -> Vec<String> {
        let report = self.report();
        assert_eq!(report.streams.len(), 1);
        let own = report.problems.iter();
        own.filter(|problem| problem.file.contains("m2ts"))
            .map(|problem| format!("[{}] {}: {}", problem.kind, problem.object, problem.message))
            .collect()
    }
}

/// 40 Mbit/s of packets.
const FAST: i64 = 1_015;
const SECOND: i64 = 27_000_000;

/// As [`Stream::default`], with the rate and the buffer of a Blu-ray.
fn of_a_disc() -> Stream {
    Stream {
        rate: 625_000,
        size: 1_875_000,
        ..Stream::default()
    }
}

#[test]
fn a_clip_whose_packets_come_in_time_has_no_problem() {
    let clip = Clip::new(&of_a_disc(), FAST, SECOND / 2);
    assert_eq!(clip.problems(), NONE);
    let report = clip.report();
    let facts = &report.streams[0];
    assert_eq!(facts.file, "BDMV/STREAM/00001.m2ts");
    let said = facts.lines.join("\n");
    for wanted in [
        "H.264 profile 100 level 4.1, 1920x1080, 25.000 a second, frames only",
        "30 frames, 0 as two fields; 3 to start at (0 open), 0.480 s apart at the most; 4 to 4 slices",
        "says 40.0 Mbit/s and a buffer of 30.0 Mbit",
        "the largest picture for its time is picture 1 (0.00 s) with ",
    ] {
        assert!(said.contains(wanted), "no {wanted} in {said}");
    }
}

#[test]
fn packets_that_come_too_late_are_found() {
    // 60,000 bytes take 12 ms at 40 Mbit/s.
    let problems = Clip::new(&of_a_disc(), FAST, SECOND / 200).problems();
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("picture packet 1: not all in the buffer")),
        "{problems:#?}"
    );
}

#[test]
fn packets_that_come_faster_than_the_stream_says_fill_the_transport_buffer() {
    // 40 Mbit/s of packets of a stream that says 4.
    let problems = Clip::new(&Stream::default(), FAST, SECOND / 2).problems();
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("bytes in the transport buffer of 512")),
        "{problems:#?}"
    );
}

#[test]
fn a_clock_that_stands_still_too_long_is_found() {
    // Pictures of 5 a second to send: the clock comes with a picture.
    let mut clip = Clip::new(&of_a_disc(), FAST, SECOND / 2);
    // Half a second more from the 900th packet on, in the arrival times alone.
    for packet in clip.data.chunks_mut(192).skip(900) {
        let stamp = u32::from_be_bytes([packet[0], packet[1], packet[2], packet[3]]);
        packet[..4].copy_from_slice(&(stamp + 13_500_000).to_be_bytes());
    }
    let problems = clip.problems();
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("PCR: 500.0000 ms from the arrival times")),
        "{problems:#?}"
    );
}
