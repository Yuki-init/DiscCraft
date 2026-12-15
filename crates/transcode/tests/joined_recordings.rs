//! M6.776 (GitHub #68): transport streams of recordings joined end to end, as `copy /b` puts a camcorder's files
//! together and a captured tape holds its takes: the clock goes back to its start in the middle of the file. The
//! recordings are shown one after the other, each with the pictures and the sound of its own file. Before, their
//! pictures came one between the other, in the length of the longest. M6.783: and program streams (a DVD's VOB files, a
//! Video CD's). M6.784: wherever the second one's clock starts. M6.1124: whatever the sound is. Needs ffmpeg with libx264; skipped without.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use disccraft_test_support::{TempDir, ffmpeg};
use std::path::{Path, PathBuf};
use std::process::Command;

const RATE: usize = 25;
/// `frames` frames of SD with a tone of `hz`, its pictures and sound coded (and packed) as `options` say.
fn recording(
    ffmpeg: &Path,
    out: &Path,
    (picture, frames, hz): (&str, usize, u32),
    options: &[&str],
) -> bool {
    Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("{picture}=size=720x576:rate={RATE},format=yuv420p"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency={hz}:sample_rate=48000"))
        .args(["-frames:v", &frames.to_string()])
        .args(["-t", &(frames as f64 / RATE as f64).to_string()])
        .args(["-g", "12", "-bf", "2"])
        .args(options)
        .arg(out)
        .status()
        .is_ok_and(|status| status.success())
}

fn joined(dir: &TempDir, name: &str, parts: &[&[u8]]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, parts.concat()).unwrap();
    path
}

/// The picture of `file` in the middle of frame `frame`.
fn picture(file: &Path, frame: usize) -> Vec<u8> {
    disccraft_transcode::frame_at(file, (frame as f64 + 0.4) / RATE as f64)
        .unwrap()
        .2
}

/// A quarter of a second of `file`'s sound from `second` on.
fn sound(file: &Path, second: f64) -> Vec<f32> {
    disccraft_transcode::AudioReader::open(file)
        .unwrap()
        .read_stereo((second * 48_000.0) as u64, 12_000, 48_000)
        .unwrap()
}

/// How many times the sound goes through zero: the pitch of its tone.
fn crossings(sound: &[f32]) -> usize {
    let left: Vec<f32> = sound.iter().step_by(2).copied().collect();
    left.array_windows::<2>()
        .filter(|[one, next]| (*one < 0.0) != (*next < 0.0))
        .count()
}

/// When the first and the last unit of the video in `file` are decoded (90 kHz).
fn decoded(file: &Path) -> (i64, i64) {
    let source = craft_media::ReadSeekSource::new(std::fs::File::open(file).unwrap()).unwrap();
    let index = craft_media::mpegts::open(&source).unwrap();
    let video = index
        .find(craft_media::mpegts::Kind::Video, |_| true)
        .unwrap();
    let times: Vec<i64> = index.streams[video]
        .units
        .iter()
        .filter_map(|unit| unit.dts.or(unit.pts))
        .collect();
    (times[0], times[times.len() - 1])
}

/// M6.784: the recordings `one` and `two`, made as `options` say, joined with the second one's clock starting a few
/// pictures before the first one's ends, or going on from there.
fn assert_near_each_other(
    ffmpeg: &Path,
    dir: &TempDir,
    (codec, options): (&str, &[&str]),
    [one, two]: [&Path; 2],
) {
    let first = std::fs::read(one).unwrap();
    let late = dir.join(format!("{codec}-late.ts"));
    let start_at = |second: f64| {
        let second = second.to_string();
        let at = [options, &["-output_ts_offset", second.as_str()][..]].concat();
        assert!(recording(ffmpeg, &late, ("testsrc", 125, 1000), &at));
        decoded(&late).0
    };
    let picture_after = decoded(one).1 + 3600;
    let off = picture_after - start_at(10.0);
    for back in [5, 1, 0] {
        let start = picture_after - back * 3600;
        assert_eq!(
            start_at(10.0 + (off - back * 3600) as f64 / 90_000.0),
            start
        );
        let late = std::fs::read(&late).unwrap();
        let whole = joined(dir, &format!("{codec}-near-{back}.ts"), &[&first, &late]);
        let joints = disccraft_transcode::ts_index::joints(&whole);
        let wanted: &[usize] = if back == 0 { &[] } else { &[75] };
        assert_eq!(*joints, *wanted, "{codec}: back by {back}");
        let probe = disccraft_transcode::probe_video(&whole).unwrap();
        assert!((probe.seconds - 8.0).abs() < 1e-6, "{codec}: {probe:?}");
        for (frame, own) in [(74, one), (75, two), (76, two), (199, two)] {
            let number = if frame < 75 { frame } else { frame - 75 };
            assert!(
                picture(&whole, frame) == picture(own, number),
                "{codec}: back by {back}, frame {frame}"
            );
        }
        for (at, wanted) in [(2.7, 200), (3.05, 500), (7.6, 500)] {
            let heard = crossings(&sound(&whole, at));
            assert!(
                heard.abs_diff(wanted) <= 3,
                "{codec}: back by {back}, {heard} at {at} s"
            );
        }
    }
}

#[test]
fn recordings_joined_end_to_end_play_one_after_the_other() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("joined").unwrap();
    let h264: &[&str] = &[
        "-c:v", "libx264", "-preset", "veryfast", "-b:v", "3M", "-c:a", "ac3", "-f", "mpegts",
    ];
    let mpeg2: &[&str] = &[
        "-c:v",
        "mpeg2video",
        "-b:v",
        "6M",
        "-c:a",
        "mp2",
        "-f",
        "mpegts",
    ];
    // Packs of 2048 bytes, with a DVD's LPCM and Dolby Digital; a Video CD's kind of stream.
    let vob: &[&str] = &[
        "-c:v",
        "mpeg2video",
        "-b:v",
        "6M",
        "-c:a",
        "pcm_dvd",
        "-ac",
        "2",
        "-f",
        "vob",
    ];
    let vob_ac3: &[&str] = &[
        "-c:v",
        "mpeg2video",
        "-b:v",
        "6M",
        "-c:a",
        "ac3",
        "-f",
        "vob",
    ];
    // (M6.1124: these were read by the times they state.)
    let vob_long: &[&str] = &[
        "-c:v",
        "mpeg2video",
        "-b:v",
        "6M",
        "-c:a",
        "pcm_dvd",
        "-sample_fmt",
        "s32",
        "-ac",
        "2",
        "-f",
        "vob",
    ];
    let vob_dts: &[&str] = &[
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "1:a",
        "-c:v",
        "mpeg2video",
        "-b:v",
        "6M",
        "-c:a:0",
        "ac3",
        "-c:a:1",
        "dca",
        "-strict",
        "-2",
        "-f",
        "vob",
    ];
    let mpeg1: &[&str] = &[
        "-c:v",
        "mpeg1video",
        "-b:v",
        "4M",
        "-c:a",
        "mp2",
        "-f",
        "mpeg",
    ];
    for (codec, packet, options) in [
        ("h264", 188, h264),
        ("mpeg2", 188, mpeg2),
        ("vob", 2048, vob),
        ("vob-ac3", 2048, vob_ac3),
        ("vob-24", 2048, vob_long),
        ("vob-dts", 2048, vob_dts),
        ("mpeg1", 2048, mpeg1),
    ] {
        // Three seconds and five.
        let (one, two) = (
            dir.join(format!("{codec}-1.ts")),
            dir.join(format!("{codec}-2.ts")),
        );
        if !recording(&ffmpeg, &one, ("testsrc2", 75, 400), options)
            || !recording(&ffmpeg, &two, ("testsrc", 125, 1000), options)
        {
            eprintln!("ffmpeg cannot make {codec}; skipping");
            return;
        }
        let (first, second) = (std::fs::read(&one).unwrap(), std::fs::read(&two).unwrap());
        let whole = joined(
            &dir,
            &format!("{codec}-whole.ts"),
            &[&first, &second, &first],
        );
        assert!(disccraft_transcode::ts_index::is_joined(&whole), "{codec}");
        assert!(!disccraft_transcode::ts_index::is_joined(&one), "{codec}");
        assert_eq!(*disccraft_transcode::ts_index::joints(&whole), [75, 200]);
        let probe = disccraft_transcode::probe_video(&whole).unwrap();
        assert!((probe.seconds - 11.0).abs() < 1e-6, "{codec}: {probe:?}");
        assert!((probe.fps - 25.0).abs() < 1e-6, "{codec}: {probe:?}");
        // Each recording's own pictures, there and back.
        for frame in [0, 40, 74, 75, 76, 130, 199, 200, 201, 274, 150, 60] {
            let own = match frame {
                0..75 => picture(&one, frame),
                75..200 => picture(&two, frame - 75),
                _ => picture(&one, frame - 200),
            };
            assert!(picture(&whole, frame) == own, "{codec}: frame {frame}");
        }
        // And its tone (400 Hz: 200 times through zero in a quarter of a second, 1000 Hz: 500), up to the joint.
        for (at, wanted) in [
            (0.5, 200),
            (2.6, 200),
            (3.1, 500),
            (7.6, 500),
            (8.1, 200),
            (10.5, 200),
        ] {
            let heard = crossings(&sound(&whole, at));
            assert!(heard.abs_diff(wanted) <= 3, "{codec}: {heard} at {at} s");
        }

        assert_near_each_other(&ffmpeg, &dir, (codec, options), [&one, &two]);

        // A second one that starts in the middle of a GOP: the picture before it stays until its first I picture.
        let from = second.len() / packet * 3 / 8 * packet;
        let cut = second.get(from..).unwrap();
        let whole = joined(&dir, &format!("{codec}-cut.ts"), &[&first, cut]);
        let part = joined(&dir, &format!("{codec}-part.ts"), &[cut]);
        let frames = |file: &Path| {
            let seconds = disccraft_transcode::probe_video(file).unwrap().seconds;
            (seconds * RATE as f64).round() as usize
        };
        // M6.783: the rest of the picture it starts in would be read as more of the last one before it, which goes, and
        // the ones shown after that.
        let joint = *disccraft_transcode::ts_index::joints(&whole)
            .first()
            .unwrap();
        assert!((72..=75).contains(&joint), "{codec}: {joint}");
        // Alone, MPEG-2 counts from that I picture.
        let (length, own) = (frames(&whole), frames(&part));
        let lead = length.checked_sub(joint + own).unwrap();
        assert!(lead < 12, "{codec}: {length} frames with {own}");
        assert!(
            picture(&whole, joint) == picture(&one, joint - 1),
            "{codec}: nothing to show yet"
        );
        for frame in [20, own / 2, own - 1] {
            assert!(
                picture(&whole, joint + lead + frame) == picture(&part, frame),
                "{codec}: cut {frame}"
            );
        }
    }
}
