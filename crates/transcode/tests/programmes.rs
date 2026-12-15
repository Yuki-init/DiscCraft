//! M6.1151: a transport stream of several programmes (a whole channel of digital television, or the small picture for
//! telephones beside the main one) is read as the one with the largest picture, of those the first with sound, not simply as
//! the first that its table lists. ffmpeg makes the streams; skipped without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use craft_media::mpegts::{self, Codec, File, Kind};
use disccraft_test_support::{TempDir, ffmpeg};
use disccraft_transcode::{FieldType, programmes, was_another_programme};

/// A programme: its video's codec and size, and the pitch of its sound.
type Programme<'a> = (Option<(&'a str, &'a str)>, Option<u32>);

const SECONDS: &str = "2";

/// A transport stream of `programmes`, the first with the number 1; `None` where ffmpeg has no such encoder.
fn stream(ffmpeg: &Path, dir: &Path, name: &str, programmes: &[Programme<'_>]) -> Option<PathBuf> {
    let (mut inputs, mut outputs): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut count = 0;
    let (mut videos, mut sounds) = (0, 0);
    let mut lists = Vec::new();
    let mut input = |source: String| {
        inputs.extend(["-f".into(), "lavfi".into(), "-i".into(), source]);
        count += 1;
        count - 1
    };
    for (number, (video, sound)) in (1..).zip(programmes) {
        let mut list = format!("program_num={number}");
        if let Some((codec, size)) = video {
            let at = input(format!("testsrc2=s={size}:r=25:d={SECONDS},format=yuv420p"));
            outputs.extend(["-map".into(), format!("{at}:v"), format!("-c:v:{videos}")]);
            outputs.push((*codec).to_owned());
            if *codec == "mpeg2video" {
                // (Interlaced.)
                let flags = format!("-flags:v:{videos}");
                outputs.extend([flags, "+ildct+ilme".into()]);
                outputs.extend([format!("-b:v:{videos}"), "8M".into()]);
            }
            videos += 1;
            list += &format!(":st={at}");
        }
        if let Some(pitch) = sound {
            let at = input(format!("sine=f={pitch}:r=48000:d={SECONDS}"));
            outputs.extend(["-map".into(), format!("{at}:a"), format!("-c:a:{sounds}")]);
            outputs.push("ac3".into());
            sounds += 1;
            list += &format!(":st={at}");
        }
        lists.extend(["-program".into(), list]);
    }
    let path = dir.join(name);
    let status = std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-y"])
        .args(inputs)
        .args(outputs)
        .args(["-g", "12", "-bf", "0", "-t", SECONDS])
        .args(lists)
        .args(["-f", "mpegts"])
        .arg(&path)
        .status()
        .unwrap();
    status.success().then_some(path)
}

/// The file's index as the media reader makes it on its own (and keeps it in the cache folder).
fn own_index(path: &Path) -> File {
    let source = craft_media::ReadSeekSource::new(std::fs::File::open(path).unwrap()).unwrap();
    mpegts::open(&source).unwrap()
}

/// The pitch of the sound of `path`.
fn pitch(path: &Path) -> usize {
    let reader = disccraft_transcode::AudioReader::open(path).unwrap();
    let sound = reader.read_stereo(24_000, 24_000, 48_000).unwrap();
    let left: Vec<f32> = sound.iter().step_by(2).copied().collect();
    let turns = left.array_windows::<2>();
    turns
        .filter(|[one, next]| *one < 0.0 && *next >= 0.0)
        .count()
        * 2
}

/// Takes the sound out of the table of the first programme of `stream`: its stream is one of data.
fn without_streams(stream: &[u8]) -> Vec<u8> {
    let mut stream = stream.to_vec();
    for packet in stream.as_chunks_mut::<188>().0 {
        // (ffmpeg puts the tables on the PIDs from 0x1000 on.)
        if packet.get(1..3) != Some(&[0x50, 0x00]) {
            continue;
        }
        let section = packet.get_mut(5..).unwrap();
        let &[2, high, low, ..] = &*section else {
            panic!("no table");
        };
        let end = 3 + usize::from(u16::from_be_bytes([high, low]) & 0x0FFF) - 4;
        let at = section.windows(2).position(|bytes| bytes == [0x81, 0xE1]);
        *section.get_mut(at.unwrap()).unwrap() = 0x0B;
        let crc = disccraft_m2tsmux::crc32_mpeg(section.get(..end).unwrap());
        let of_section = section.get_mut(end..end + 4).unwrap();
        of_section.copy_from_slice(&crc.to_be_bytes());
    }
    stream
}

/// One test: the cache folder is the process's.
#[test]
fn the_programme_with_the_largest_picture_is_read() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("programmes").unwrap();
    disccraft_transcode::enable_probe_cache(&dir.join("cache"));
    let (small, main) = (("libx264", "320x180"), ("mpeg2video", "720x576"));
    // Each with the size that is taken, its sound, how many others there are, and whether the reader takes another one.
    let cases: [(&str, &[Programme<'_>], (u32, u32), usize, usize, bool); 7] = [
        (
            "telephones.ts",
            &[(Some(small), Some(400)), (Some(main), Some(1000))],
            (720, 576),
            1000,
            1,
            true,
        ),
        (
            "radio.ts",
            &[
                (None, Some(400)),
                (Some(main), Some(1000)),
                (None, Some(600)),
            ],
            (720, 576),
            1000,
            2,
            true,
        ),
        (
            "main.ts",
            &[(Some(main), Some(1000)), (Some(small), Some(400))],
            (720, 576),
            1000,
            1,
            false,
        ),
        (
            "alike.ts",
            &[(Some(small), Some(400)), (Some(small), Some(1000))],
            (320, 180),
            400,
            1,
            false,
        ),
        (
            "silent.ts",
            &[(Some(small), None), (Some(small), Some(1000))],
            (320, 180),
            1000,
            1,
            true,
        ),
        (
            "hevc.ts",
            &[
                (Some(("libx265", "320x180")), Some(400)),
                (Some(("libx265", "640x360")), Some(1000)),
            ],
            (640, 360),
            1000,
            1,
            true,
        ),
        (
            "one.ts",
            &[(Some(main), Some(1000))],
            (720, 576),
            1000,
            0,
            false,
        ),
    ];
    for (name, programmes_in, size, hertz, others, is_another) in cases {
        let Some(path) = stream(&ffmpeg, &dir, name, programmes_in) else {
            eprintln!("{name}: ffmpeg cannot make it; skipping");
            continue;
        };
        // (Its index of the first programme is in the cache before DiscCraft looks, as from an earlier version.)
        assert_eq!(own_index(&path).program, Some(1), "{name}");
        check(&path, size, hertz, others, is_another);
        if name == "radio.ts" {
            // A programme of data alone is passed over by the reader, too: the next one is the first radio's now.
            let bytes = without_streams(&std::fs::read(&path).unwrap());
            let path = dir.join("data.ts");
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(own_index(&path).program, Some(2));
            check(&path, size, hertz, 1, false);
        }
        if name == "telephones.ts" {
            // A recorder's packets of 192 bytes; a table that comes in the middle of a damaged file.
            let packets = std::fs::read(&path).unwrap();
            let timed: Vec<u8> = packets
                .as_chunks::<188>()
                .0
                .iter()
                .flat_map(|packet| [&[0; 4], packet.as_slice()].concat())
                .collect();
            let path = dir.join("recorder.m2ts");
            std::fs::write(&path, timed).unwrap();
            check(&path, size, hertz, others, is_another);
            let lost = packets.len() / 188 / 2 * 188;
            let (before, after) = packets.split_at(lost);
            let path = dir.join("damaged.ts");
            std::fs::write(&path, [before, after.get(1000..).unwrap()].concat()).unwrap();
            let (_, index) = disccraft_transcode::ts_index::open(&path).unwrap();
            let video = index.find(Kind::Video, |codec| *codec == Codec::Mpeg2Video);
            let units = &index.streams.get(video.unwrap()).unwrap().units;
            assert!(units.len() > 40, "{}", units.len());
        }
    }
}

/// What DiscCraft reads of `path`.
fn check(path: &Path, size: (u32, u32), hertz: usize, others: usize, is_another: bool) {
    let name = path.file_name().unwrap().to_string_lossy();
    let found = programmes(path);
    assert_eq!(found.map_or(0, |found| found.others), others, "{name}");
    assert!(
        found.is_none_or(|found| found.size == size),
        "{name}: {found:?}"
    );
    assert_eq!(was_another_programme(path), is_another, "{name}");
    assert!(!disccraft_transcode::holds_sound_alone(path), "{name}");
    let probe = disccraft_transcode::probe_video(path).unwrap();
    assert_eq!((probe.width, probe.height), size, "{name}");
    assert!((probe.seconds - 2.0).abs() < 0.05, "{name}: {probe:?}");
    assert!(probe.has_audio, "{name}");
    assert_eq!(disccraft_transcode::audio_stream_count(path), 1, "{name}");
    let heard = pitch(path);
    assert!(heard.abs_diff(hertz) <= 4, "{name}: {heard} Hz");
    // (Found by what the pictures say: those of the telephones' are whole frames.)
    let fields = disccraft_transcode::field_type(path);
    let is_interlaced = matches!(fields, Some(FieldType::UpperFirst | FieldType::LowerFirst));
    assert_eq!(is_interlaced, size == (720, 576), "{name}: {fields:?}");
    let (_, _, picture) = disccraft_transcode::frame_at(path, 1.0).unwrap();
    assert!(!picture.is_empty(), "{name}");
}
