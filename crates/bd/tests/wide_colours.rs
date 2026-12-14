//! M6.1112: H.264 that fits a Blu-ray title in everything but its colours (Display P3 in 8 bits, said by the stream or only
//! by its file; the full range) is converted, rather than put on the disc, where a player shows its numbers as it shows every
//! other film's; the same video of a Blu-ray's colours goes on as it is. ffmpeg makes the files and reads the discs;
//! skipped without it (AGENTS.md rule 9).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use disccraft_bd::build_bdmv;
use disccraft_dvd::{BdMismatch, BdVideoFormat, bd_mismatch};
use disccraft_project::{BdVideo, DiscKind, Link, Project};
use disccraft_test_support::{TempDir, ffmpeg};
use std::path::Path;
use std::process::Command;

/// Runs ffmpeg; false when it cannot (no libx264).
fn run(ffmpeg: &Path, arguments: &[&str]) -> bool {
    Command::new(ffmpeg)
        .args(["-v", "error", "-y"])
        .args(arguments)
        .status()
        .is_ok_and(|status| status.success())
}

/// The colour in the middle of the first picture of a 720p disc with the one video `video`, and whether it was encoded.
fn middle(ffmpeg: &Path, video: &Path, out: &Path) -> ([f64; 3], bool) {
    let mut p = Project::default();
    p.settings.kind = DiscKind::BluRay;
    p.settings.bd_video = BdVideo::Hd720p59;
    let v = p.add_asset(video).unwrap();
    let t = p.add_timeline(v, Some("Main".to_string())).unwrap();
    p.settings.first_play = Link::Timeline { id: t, chapter: 0 };
    let _ = build_bdmv(&p, out).unwrap();
    let encoded = std::fs::read_dir(out.join("disccraft-cache"))
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().starts_with("hd-"));
    // (As a player does: BT.709's matrix and the range of video, whatever the stream says.)
    let shown = "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,\
                 scale=in_color_matrix=bt709:in_range=tv:out_range=pc";
    let decoded = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(out.join("BDMV/STREAM/00001.m2ts"))
        .args(["-vf", shown, "-frames:v", "1"])
        .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(decoded.status.success(), "{video:?}");
    assert_eq!(decoded.stdout.len(), 1280 * 720 * 3, "{video:?}");
    let at = (360 * 1280 + 640) * 3;
    let pixel = &decoded.stdout[at..at + 3];
    ([pixel[0], pixel[1], pixel[2]].map(f64::from), encoded)
}

#[test]
fn h264_of_other_colours_is_converted() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("wide-colours-on-disc").unwrap();
    let p720 = BdVideoFormat::of_video(BdVideo::Hd720p59).unwrap();
    // The numbers 179, 89, 64, as BT.709's Y'CbCr of the range of video and of the full one.
    let (video_range, full_range) = (
        "format=yuv420p,geq=lum=107:cb=108:cr=169",
        "format=yuv420p,geq=lum=106:cb=105:cr=174",
    );
    let numbers = [179.0, 89.0, 64.0];
    // Display P3's 179, 89, 64 in BT.709 (worked out from the primaries and sRGB's curve).
    let of_p3 = [192.0, 83.0, 56.0];
    let p3 = ["smpte432", "bt709", "bt709"];
    let bt709 = ["bt709", "bt709", "bt709"];
    for (name, codes, tags, range, mismatch, expected) in [
        ("plain.mp4", video_range, bt709, "tv", None, numbers),
        (
            "p3.mp4",
            video_range,
            p3,
            "tv",
            Some(BdMismatch::Colours),
            of_p3,
        ),
        (
            "p3.mkv",
            video_range,
            p3,
            "tv",
            Some(BdMismatch::Colours),
            of_p3,
        ),
        (
            "p3-by-its-file.mp4",
            video_range,
            p3,
            "tv",
            Some(BdMismatch::Colours),
            of_p3,
        ),
        (
            "full.mp4",
            full_range,
            bt709,
            "pc",
            Some(BdMismatch::Colours),
            numbers,
        ),
    ] {
        let video = dir.path().join(name);
        let [primaries, transfer, matrix] = tags;
        let said = format!(
            "{codes},setparams=range={range}:color_primaries={primaries}:color_trc={transfer}:colorspace={matrix}"
        );
        let by_its_file = name.contains("by-its-file");
        let coded = dir.path().join(format!("coded-{name}"));
        let first = if by_its_file { &coded } else { &video };
        let mut arguments = vec!["-f", "lavfi", "-i", "color=gray:s=1280x720:r=60000/1001"];
        arguments.extend(["-vf", &said, "-frames:v", "30", "-c:v", "libx264"]);
        arguments.extend(["-preset", "veryfast", "-profile:v", "high", "-level", "4.1"]);
        let first = first.to_string_lossy();
        arguments.extend(["-crf", "4", "-bf", "0", &first]);
        if !run(&ffmpeg, &arguments) {
            eprintln!("ffmpeg cannot make H.264 (no libx264?); skipping");
            return;
        }
        if by_its_file {
            let silent = "h264_metadata=colour_primaries=2:transfer_characteristics=2:\
                          matrix_coefficients=2";
            let to = video.to_string_lossy();
            let mut arguments = vec!["-i", &first, "-c", "copy", "-bsf:v", silent];
            arguments.extend(["-color_primaries", primaries, "-color_trc", transfer]);
            arguments.extend(["-colorspace", matrix, &to]);
            assert!(run(&ffmpeg, &arguments), "{name}");
        }
        assert_eq!(bd_mismatch(&video, p720), mismatch, "{name}");
        let (found, encoded) = middle(&ffmpeg, &video, &dir.path().join(format!("{name}-disc")));
        for (found, expected) in found.iter().zip(expected) {
            assert!(
                (found - expected).abs() <= 4.0,
                "{name}: {found} for {expected}"
            );
        }
        assert_eq!(encoded, mismatch.is_some(), "{name}");
    }
}
