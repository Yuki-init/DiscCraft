//! M6.1126: the captions of a Japanese television recording are taken out as text, at their times; M6.1127: and the
//! teletext subtitles of a European one. The recording is
//! ffmpeg's video with a stream that the test writes itself ([`disccraft_test_support::broadcast`]); ffmpeg's own
//! decoders of them, where it has them, read the same text. Skipped without it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use disccraft_test_support::broadcast::{
    Stream, arib, one_channel, teletext, with_streams, without_times,
};
use disccraft_test_support::{TempDir, ffmpeg};
use disccraft_transcode::{
    EmbeddedFormat, embedded_subtitles, extract_counting_unknown, programmes, ts_sound_pids,
    unusable_subtitles,
};

const SECOND: u64 = 90_000;

fn run(ffmpeg: &Path, dir: &TempDir, args: &str) {
    let done = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args.split(' '))
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{args}: {said}");
}

/// Twelve seconds of video with `streams` beside it.
fn recording(ffmpeg: &Path, dir: &TempDir, name: &str, streams: &[Stream]) -> PathBuf {
    let video = "-f lavfi -i testsrc2=s=720x480:r=30000/1001:d=12 -c:v mpeg2video -q:v 6 -g 15 -bf 2 video.ts";
    run(ffmpeg, dir, video);
    let path = dir.join(name);
    let video = std::fs::read(dir.join("video.ts")).unwrap();
    std::fs::write(&path, with_streams(&video, streams)).unwrap();
    path
}

/// The words of each subtitle that ffmpeg's decoder `options` reads from the first subtitle stream of `name`, without
/// what is not told about: breaks, spaces, marks for drawings, and how wide a letter is. `None` without that decoder.
fn words_by(ffmpeg: &Path, dir: &TempDir, name: &str, options: &str) -> Option<Vec<String>> {
    let args = format!("{options} -i {name} -map 0:s:0 -c:s srt -f srt -");
    let done = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin"])
        .args(args.split(' '))
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stdout).replace("\r\n", "\n");
    let mut subtitles = Vec::new();
    for subtitle in said.split("\n\n") {
        let mut words = String::new();
        let mut is_tag = false;
        for letter in subtitle.lines().skip(2).flat_map(str::chars) {
            match letter {
                '<' | '{' => is_tag = true,
                '>' | '}' => is_tag = false,
                _ if is_tag || letter.is_whitespace() || letter == '〓' => {}
                '！'..='～' => words.push(char::from_u32(u32::from(letter) - 0xFEE0).unwrap()),
                _ => words.push(letter),
            }
        }
        if !words.is_empty() {
            subtitles.push(words);
        }
    }
    done.status.success().then_some(subtitles)
}

/// A time of a `.srt` in seconds.
fn seconds(time: &str) -> f64 {
    let parts = time.split([':', ',']).map(|part| part.parse().unwrap());
    let parts: Vec<f64> = parts.collect();
    parts[0] * 3600.0 + parts[1] * 60.0 + parts[2] + parts[3] / 1000.0
}

/// `text` in the Kanji set (JIS X 0208) as the lower codes have it.
fn kanji(text: &str) -> Vec<u8> {
    let (bytes, _, failed) = encoding_rs::EUC_JP.encode(text);
    assert!(!failed, "{text}");
    bytes.iter().map(|byte| byte & 0x7F).collect()
}

/// A statement as broadcasters send them: the screen is cleared, the plane, its area, the characters' size and spaces
/// are set, then each of `lines` stands at its line, from the bottom.
fn statement(lines: &[&[u8]]) -> Vec<u8> {
    let csi = |numbers: &str, last: u8| [&[0x9B][..], numbers.as_bytes(), &[0x20, last]].concat();
    let mut codes = vec![0x0C];
    for (numbers, last) in [
        ("7", 0x53),
        ("170;30", 0x5F),
        ("620;480", 0x56),
        ("36;36", 0x57),
        ("4", 0x58),
        ("24", 0x59),
    ] {
        codes.extend(csi(numbers, last));
    }
    for (at, line) in lines.iter().enumerate() {
        let row = 8 - lines.len() + at;
        codes.extend([0x1C, 0x40 | row as u8, 0x41]);
        codes.extend_from_slice(line);
    }
    arib::statement(0, &codes)
}

/// The caption stream of a programme: its management data every two seconds, and captions.
fn captions() -> Stream {
    let mut packets: Vec<(u64, Vec<u8>)> = (0..6)
        .map(|at| (at * 2 * SECOND, arib::management(&[(b"jpn", 0x80)], &[])))
        .collect();
    let first = [kanji("今日は"), kanji("よい天気です。")].concat();
    // Yellow, a word in half-wide letters, white again.
    let second = [
        &[0x83, 0x89][..],
        &kanji("ＴＶ"),
        &[0x8A, 0x87],
        &kanji("のニュース"),
    ]
    .concat();
    // A character sent as a drawing (the set DRCS-1), in between.
    let third = [
        &[0x1B, 0x29, 0x20, 0x41][..],
        &kanji("お元気"),
        &[0x0E, 0x21, 0x0F],
        &kanji("か"),
    ]
    .concat();
    packets.extend([
        (
            SECOND + SECOND / 2,
            statement(&[&kanji("（アナウンサー）"), &first]),
        ),
        (4 * SECOND, statement(&[&second])),
        (6 * SECOND + SECOND / 2, statement(&[])),
        (8 * SECOND, statement(&[&third])),
    ]);
    packets.sort_by_key(|(time, _)| *time);
    Stream {
        pid: 0x130,
        descriptors: arib::DESCRIPTORS.to_vec(),
        packets,
    }
}

#[test]
fn japanese_captions_are_taken_out_as_text() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("recording-captions").unwrap();
    let path = recording(&ffmpeg, &dir, "a.ts", &[captions()]);
    let found = embedded_subtitles(&path);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].format, found[0].language.as_deref()),
        (EmbeddedFormat::Text, Some("jpn"))
    );
    assert_eq!(unusable_subtitles(&path), []);
    let mut unknown = 0;
    let file = extract_counting_unknown(&path, 0, dir.path(), &mut unknown).unwrap();
    assert_eq!(file.file_name().unwrap(), "a.1.jpn.srt");
    let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
    let expected = "1\n00:00:01,500 --> 00:00:04,000\n（アナウンサー）\n今日はよい天気です。\n\n\
        2\n00:00:04,000 --> 00:00:06,500\nTVのニュース\n\n\
        3\n00:00:08,000 --> 00:00:12,012\nお元気〓か\n\n";
    assert_eq!((text.as_str(), unknown), (expected, 1));
    let options = "-c:s libaribcaption -sub_type ass -ass_single_rect 1";
    for options in [options, "-c:s libaribb24"] {
        let Some(theirs) = words_by(&ffmpeg, &dir, "a.ts", options) else {
            eprintln!("skipped: no {options}");
            continue;
        };
        let words = [
            "(アナウンサー)今日はよい天気です。",
            "TVのニュース",
            "お元気か",
        ];
        assert_eq!(theirs, words, "{options}");
    }
}

/// M6.1129: a recording that was put into a Matroska file as it is has the same captions.
#[test]
fn japanese_captions_of_a_matroska_file_are_the_same() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("recording-captions-mkv").unwrap();
    recording(&ffmpeg, &dir, "a.ts", &[captions()]);
    run(&ffmpeg, &dir, "-i a.ts -map 0 -c copy a.mkv");
    let path = dir.join("a.mkv");
    let found = embedded_subtitles(&path);
    let found: Vec<_> = found.iter().map(|track| track.format).collect();
    assert_eq!(found, [EmbeddedFormat::Text]);
    assert_eq!(unusable_subtitles(&path), []);
    let mut unknown = 0;
    let file = extract_counting_unknown(&path, 0, dir.path(), &mut unknown).unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let words = [
        "（アナウンサー）",
        "今日はよい天気です。",
        "TVのニュース",
        "お元気〓か",
    ];
    let of_words =
        |line: &&&str| !line.is_empty() && !line.starts_with(|c: char| c.is_ascii_digit());
    let there: Vec<&str> = lines.iter().filter(of_words).copied().collect();
    assert_eq!((there.as_slice(), unknown), (&words[..], 1), "{text}");
    let times = lines.iter().filter_map(|line| line.split_once(" --> "));
    let times: Vec<(f64, f64)> = times
        .map(|(from, to)| (seconds(from), seconds(to)))
        .collect();
    assert_eq!(times.len(), 3);
    for ((from, to), (start, end)) in times.iter().zip([(1.5, 4.0), (4.0, 6.5), (8.0, 12.0)]) {
        // (Its times are whole milliseconds; how long the last one stays, no one says.)
        assert!((from - start).abs() < 0.003, "{from} {start}");
        assert!(
            (to - end).abs() < 0.003 || (start > 7.0 && *to > end),
            "{to} {end}"
        );
    }
}

/// A programme's teletext: page 100, and two pages of subtitles, one German, one Polish for the hard of hearing.
fn pages() -> Stream {
    let page =
        |number: u8, national: u8, rows: &[(u8, &[u8])], additions: &[(u8, u8, Vec<u32>)]| {
            teletext::packet(&[teletext::Page {
                magazine: 1,
                number,
                control: teletext::subtitle(national),
                rows,
                additions,
            }])
        };
    let news: [(u8, &[u8]); 1] = [(5, b"\x0B\x0BNachrichten\x0A\x0A")];
    // Tall yellow letters in a box, over two rows each.
    let first: [(u8, &[u8]); 2] = [
        (20, b"\x0D  \x03\x0B\x0BGr}~e aus K|ln,\x0A\x0A"),
        (22, b"\x0D  \x03\x0B\x0B]ber den Caf\x27\x0A\x0A"),
    ];
    // (The accent of the last word comes in a packet X/26: row 22, column 18.)
    let accent = [(
        26,
        0,
        vec![
            62 | 4 << 6,
            18 | 0x12 << 6 | 0x65 << 11,
            63 | 0x1F << 6 | 0x7F << 11,
        ],
    )];
    let second: [(u8, &[u8]); 1] = [(3, b"\x0B\x0BDobranoc, ~a}\x0A\x0A")];
    Stream {
        pid: 0x150,
        descriptors: teletext::descriptor(&[
            (b"deu", 1, 1, 0x00),
            (b"deu", 2, 1, 0x50),
            (b"pol", 5, 1, 0x51),
        ]),
        packets: vec![
            (SECOND, page(0x00, 1, &news, &[])),
            (2 * SECOND, page(0x50, 1, &first, &accent)),
            (3 * SECOND, page(0x51, 0, &second, &[])),
            // The same once more, then nothing.
            (4 * SECOND, page(0x50, 1, &first, &accent)),
            (5 * SECOND, page(0x50, 1, &[], &[])),
            (6 * SECOND, page(0x51, 0, &[], &[])),
        ],
    }
}

#[test]
fn teletext_subtitles_are_taken_out_as_text() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("recording-teletext").unwrap();
    let path = recording(&ffmpeg, &dir, "b.ts", &[pages()]);
    let found = embedded_subtitles(&path);
    let found: Vec<_> = found
        .iter()
        .map(|track| (track.format, track.language.as_deref()))
        .collect();
    let text = EmbeddedFormat::Text;
    assert_eq!(found, [(text, Some("deu")), (text, Some("pol"))]);
    assert_eq!(unusable_subtitles(&path), []);
    for (number, name, expected) in [
        (
            0,
            "b.1.deu.srt",
            "1\n00:00:02,000 --> 00:00:05,000\nGrüße aus Köln,\nÜber den Café\n\n",
        ),
        (
            1,
            "b.2.pol.srt",
            "1\n00:00:03,000 --> 00:00:06,000\n{\\an8}Dobranoc, źał\n\n",
        ),
    ] {
        let mut unknown = 0;
        let file = extract_counting_unknown(&path, number, dir.path(), &mut unknown).unwrap();
        assert_eq!(file.file_name().unwrap(), name);
        let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
        assert_eq!((text.as_str(), unknown), (expected, 0));
    }
}

/// Many broadcasters name only the first page of their teletext: the subtitle pages are found by what their headers say, and
/// which of two languages each is in. And when the packets have no times, the subtitles come as they arrive.
#[test]
fn teletext_is_found_without_its_names_and_times() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("recording-teletext-unnamed").unwrap();
    // The programme is French, page 151 German (C12 to C14: 1). Page 100 is no subtitle, and page 1FF none at all.
    let page = |number: u8, control: [bool; 11], text: &[u8]| {
        let rows: [(u8, &[u8]); 1] = [(22, text)];
        teletext::packet(&[teletext::Page {
            magazine: 1,
            number,
            control,
            rows: &rows,
            additions: &[],
        }])
    };
    let (french, german) = (teletext::subtitle(4), teletext::subtitle(1));
    let mut news = french;
    news[2] = false;
    let pages = Stream {
        pid: 0x150,
        descriptors: teletext::descriptor(&[(b"fra", 1, 1, 0x00)]),
        packets: vec![
            (SECOND, page(0x00, news, b"\x0B\x0BJournal\x0A\x0A")),
            (2 * SECOND, page(0x50, french, b"\x0B\x0BD#j@ vu\x0A\x0A")),
            (3 * SECOND, page(0x51, german, b"\x0B\x0BGr}~e\x0A\x0A")),
            (4 * SECOND, page(0x00, news, b"\x0B\x0BJournal\x0A\x0A")),
            (5 * SECOND, page(0x50, french, b"\x0A")),
            (6 * SECOND, page(0x51, german, b"\x0A")),
            (7 * SECOND, page(0xFF, french, b"\x0A")),
            (8 * SECOND, page(0xFF, french, b"\x0A")),
        ],
    };
    let timed = recording(&ffmpeg, &dir, "c.ts", &[pages]);
    let untimed = dir.join("d.ts");
    let bytes = without_times(&std::fs::read(&timed).unwrap(), 0x150);
    std::fs::write(&untimed, bytes).unwrap();
    for (path, tolerance) in [(timed, 0.0), (untimed, 1.5)] {
        let found = embedded_subtitles(&path);
        let languages: Vec<_> = found
            .iter()
            .map(|track| track.language.as_deref())
            .collect();
        assert_eq!(languages, [Some("fra"), Some("deu")], "{}", path.display());
        for (number, words, from, to) in [(0, "Déjà vu", 2.0, 5.0), (1, "Grüße", 3.0, 6.0)] {
            let file = extract_counting_unknown(&path, number, dir.path(), &mut 0).unwrap();
            let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!((lines[0], lines[2], lines.len()), ("1", words, 4), "{text}");
            let (first, last) = lines[1].split_once(" --> ").unwrap();
            // (What is shown as it arrives arrives before the pictures beside it are shown.)
            for (time, expected) in [(seconds(first), from), (seconds(last), to)] {
                assert!(
                    (expected - tolerance..=expected).contains(&time),
                    "{time} {expected}"
                );
            }
        }
    }
}

/// M6.1151: the subtitles of a channel with several programmes are those of the programme that is taken, whose clock times
/// teletext that has no times of its own; and one that the channel lists, but that is not in the recording, is no obstacle.
#[test]
fn the_subtitles_are_those_of_the_programme_that_is_taken() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("recording-programmes").unwrap();
    let programme = |name: &str, size: &str, options: &str, streams: &[Stream]| {
        let args = format!(
            "-f lavfi -i testsrc2=s={size}:r=30000/1001:d=12 -f lavfi -i sine=d=12:r=48000 \
             -c:v mpeg2video -q:v 6 -g 15 -bf 2 -c:a ac3 {options} {name}"
        );
        run(&ffmpeg, &dir, &args);
        with_streams(&std::fs::read(dir.join(name)).unwrap(), streams)
    };
    let rows: [(u8, &[u8]); 1] = [(22, b"\x0B\x0BD#j@ vu\x0A\x0A")];
    let french = teletext::packet(&[teletext::Page {
        magazine: 1,
        number: 0x50,
        control: teletext::subtitle(4),
        rows: &rows,
        additions: &[],
    }]);
    let of_telephones = Stream {
        pid: 0x140,
        descriptors: teletext::descriptor(&[(b"fra", 2, 1, 0x50)]),
        packets: vec![(SECOND, french)],
    };
    // (The clock of each is another one.)
    let small = programme(
        "small.ts",
        "320x180",
        "-mpegts_start_pid 0x100 -mpegts_pmt_start_pid 0x1000 -output_ts_offset 100",
        &[of_telephones],
    );
    let main = programme(
        "main.ts",
        "720x480",
        "-mpegts_start_pid 0x200 -mpegts_pmt_start_pid 0x1100 -mpegts_service_id 2",
        &[pages(), captions()],
    );
    let untimed = without_times(&main, 0x150);
    // The programme 7 is not in the recording; the number of others that are.
    let cases: [(&str, &[u8], &[u8], &[(u16, u16)], usize); 5] = [
        ("two.ts", &small, &main, &[(1, 0x1000), (2, 0x1100)], 1),
        (
            "gone.ts",
            &small,
            &main,
            &[(7, 0x1200), (1, 0x1000), (2, 0x1100)],
            1,
        ),
        ("alone.ts", &[], &main, &[(7, 0x1200), (2, 0x1100)], 0),
        (
            "untimed.ts",
            &small,
            &untimed,
            &[(7, 0x1200), (1, 0x1000), (2, 0x1100)],
            1,
        ),
        (
            "untimed-alone.ts",
            &[],
            &untimed,
            &[(7, 0x1200), (2, 0x1100)],
            0,
        ),
    ];
    for (name, first, second, listed, others) in cases {
        let path = dir.join(name);
        std::fs::write(&path, one_channel([first, second], listed)).unwrap();
        let found = programmes(&path).map_or(0, |found| found.others);
        assert_eq!(found, others, "{name}");
        let probe = disccraft_transcode::probe_video(&path).unwrap();
        assert_eq!((probe.width, probe.height), (720, 480), "{name}");
        assert_eq!(ts_sound_pids(&path), Some(vec![0x201]), "{name}");
        assert_eq!(disccraft_transcode::audio_stream_count(&path), 1, "{name}");
        let found = embedded_subtitles(&path);
        let found: Vec<_> = found
            .iter()
            .map(|track| (track.language.as_deref(), track.pid))
            .collect();
        let expected = [("deu", 0x150), ("pol", 0x150), ("jpn", 0x130)];
        let expected = expected.map(|(language, pid)| (Some(language), Some(pid)));
        assert_eq!(found, expected, "{name}");
        assert_eq!(unusable_subtitles(&path), [], "{name}");
        // (What is shown as it arrives arrives before the pictures beside it are shown.)
        let tolerance = if name.starts_with("untimed") {
            1.5
        } else {
            0.0
        };
        for (number, words, from, tolerance) in [
            (0, "Grüße aus Köln,", 2.0, tolerance),
            (1, "{\\an8}Dobranoc, źał", 3.0, tolerance),
            (2, "（アナウンサー）", 1.5, 0.0),
        ] {
            let file = extract_counting_unknown(&path, number, dir.path(), &mut 0).unwrap();
            let text = std::fs::read_to_string(file).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!((lines[0], lines[2]), ("1", words), "{name}: {text}");
            let time = seconds(lines[1].split_once(" --> ").unwrap().0);
            assert!(
                (from - tolerance..=from).contains(&time),
                "{name}: {time} {from}"
            );
        }
    }
}
