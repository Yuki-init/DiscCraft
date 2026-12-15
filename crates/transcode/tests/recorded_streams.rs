//! M6.786 (GitHub #68): transport streams as recorders store them. H.264 that starts at an I picture whose frame number
//! is far from 0 (no IDR picture since long before the cut) is decoded from that picture on; before, the first second
//! and more of its conversion was black. And a recording that keeps the broadcast's list of programs but holds only a
//! later one of them opens as that one; before, it had neither picture nor sound. Needs ffmpeg with libx264; skipped
//! without.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use disccraft_test_support::{TempDir, ffmpeg};
use std::path::Path;
use std::process::Command;

const RATE: usize = 25;
/// A transport stream packet.
const PACKET: usize = 188;

/// The picture of `reader` in the middle of frame `frame`.
fn picture(reader: &disccraft_transcode::FrameReader, frame: usize) -> Vec<u8> {
    reader.frame((frame as f64 + 0.4) / RATE as f64).unwrap().2
}

/// The times (90 kHz) of the pictures of the transport stream `file`.
fn times(file: &Path) -> Vec<i64> {
    let (_, index) = disccraft_transcode::ts_index::open(file).unwrap();
    let pictures = index.streams.first().unwrap();
    pictures.units.iter().filter_map(|unit| unit.pts).collect()
}

#[test]
fn h264_is_decoded_from_whichever_i_picture_it_starts_at() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("recorded-streams").unwrap();
    let whole = dir.join("whole.ts");
    // One IDR picture, the first, then an I picture every 30 frames, whose frame number is 10 above the last one's.
    let made = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=size=176x144:rate={RATE},format=yuv420p"))
        .args(["-t", "12", "-c:v", "libx264", "-preset", "veryfast"])
        .args([
            "-x264-params",
            "open-gop=1:keyint=30:min-keyint=30:scenecut=0:bframes=5:b-adapt=0:b-pyramid=normal:ref=8:direct=temporal",
        ])
        .args(["-f", "mpegts"])
        .arg(&whole)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        eprintln!("ffmpeg has no libx264; skipping");
        return;
    }
    let bytes = std::fs::read(&whole).unwrap();
    let shown = times(&whole);
    let from_the_start = disccraft_transcode::FrameReader::open(&whole).unwrap();
    for part in 1..=8 {
        let cut = dir.join(format!("cut-{part}.ts"));
        let at = bytes.len() / PACKET * part / 10 * PACKET;
        std::fs::write(&cut, bytes.get(at..).unwrap()).unwrap();
        // The frames of the recording it has, and the first I picture among them (the recording's are frames 30 x n).
        let start = shown.iter().min().unwrap();
        let kept: Vec<usize> = times(&cut)
            .into_iter()
            .map(|time| usize::try_from((time - start) / 3600).unwrap())
            .collect();
        let skipped = *kept.iter().min().unwrap();
        let first = (0..300).step_by(30).find(|at| kept.contains(at)).unwrap();
        // That I picture up to its own time, then the recording's pictures.
        let reader = disccraft_transcode::FrameReader::open(&cut).unwrap();
        for frame in 0..kept.len() {
            assert!(
                picture(&reader, frame) == picture(&from_the_start, first.max(skipped + frame)),
                "cut {part}, {skipped} frames in: frame {frame}"
            );
        }
    }
}

#[test]
fn a_recording_of_a_later_program_opens_as_that_one() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("recorded-streams").unwrap();
    let both = dir.join("both.ts");
    let made = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=size=352x288:rate={RATE}"))
        .args(["-f", "lavfi", "-i", "sine=frequency=400:sample_rate=48000"])
        .args(["-f", "lavfi", "-i"])
        .arg(format!("smptebars=size=720x576:rate={RATE}"))
        .args(["-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=48000"])
        .args(["-map", "0", "-map", "1", "-map", "2", "-map", "3"])
        .args(["-t", "3", "-c:v", "mpeg2video", "-b:v", "3M"])
        .args(["-c:a", "mp2", "-b:a", "192k"])
        .args(["-program", "program_num=1:st=0:st=1"])
        .args(["-program", "program_num=2:st=2:st=3"])
        .args(["-mpegts_pmt_start_pid", "4096"])
        .args(["-mpegts_start_pid", "256", "-f", "mpegts"])
        .arg(&both)
        .status();
    assert!(made.is_ok_and(|status| status.success()));
    // (M6.1151: where both are there, the one with the larger picture.)
    let probe = disccraft_transcode::probe_video(&both).unwrap();
    assert_eq!((probe.width, probe.height), (720, 576));

    // What a recorder stores of the second one: its streams and their table, and the list of both programs.
    let first_program = [4096, 256, 257];
    let bytes = std::fs::read(&both).unwrap();
    let recorded: Vec<u8> = bytes
        .as_chunks::<PACKET>()
        .0
        .iter()
        .filter(|packet| {
            let pid = usize::from(packet[1] & 0x1f) << 8 | usize::from(packet[2]);
            !first_program.contains(&pid)
        })
        .flatten()
        .copied()
        .collect();
    let second = dir.join("second.ts");
    std::fs::write(&second, recorded).unwrap();
    let probe = disccraft_transcode::probe_video(&second).unwrap();
    assert_eq!((probe.width, probe.height), (720, 576));
    assert!((probe.seconds - 3.0).abs() < 1e-6, "{probe:?}");
    // Its sound: 1000 Hz, which crosses zero 2000 times a second.
    let sound = disccraft_transcode::AudioReader::open(&second)
        .unwrap()
        .read_stereo(48_000, 48_000, 48_000)
        .unwrap();
    let left: Vec<f32> = sound.iter().step_by(2).copied().collect();
    let crossed = left
        .windows(2)
        .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
        .count();
    assert!(crossed.abs_diff(2000) < 10, "{crossed}");
}
