//! The video of built discs, read as a player's decoder takes it (M6.1157, `check-disc --streams`).
//!
//! M6.1158: H.264 that goes onto a Blu-ray as it is, with what it says of a player's buffer, is what a decoder needs there:
//! from an MP4 file, where x264's message stands before everything in the first picture; behind another recording on the
//! timeline, whose times the first picture's messages count from; and where x264 counts on more pictures waiting for others
//! than ever do. M6.1159: clips encoded as MPEG-2 at other rates say one rate in one title. M6.1165: and it still is with the
//! pictures that are encoded between recordings for each to start where the timeline has it. M6.1171: MPEG-2 recordings say
//! one rate with those. M6.1173: nothing is encoded between those whose last picture is shown once more. Needs ffmpeg with libx264 to make the clips; skipped without.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use disccraft_bd::build_bdmv;
use disccraft_project::{
    BdCodec, BdVideo, BlurayTranscode, DiscKind, Link, Project, Tick, TranscodeMode,
};
use disccraft_test_support::{TempDir, ffmpeg};
use disccraft_vm::verify_streams;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `pictures` of 720p at `rate` that say their buffer. `None` when ffmpeg cannot make it.
fn recording(
    ffmpeg: &Path,
    out: PathBuf,
    picture: &str,
    (rate, pictures): (&str, u32),
) -> Option<PathBuf> {
    let made = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!(
            "{picture}=size=1280x720:rate={rate},format=yuv420p"
        ))
        .args(["-frames:v", &pictures.to_string()])
        .args(["-c:v", "libx264", "-threads", "1"])
        .args(["-preset", "veryfast", "-level", "4.1", "-x264opts"])
        .arg("bluray-compat=1:aud=1:slices=4:keyint=30:bframes=2:force-cfr=1:nal-hrd=vbr")
        .args(["-b:v", "8M", "-maxrate", "16M", "-bufsize", "8M"])
        .arg(&out)
        .status();
    made.is_ok_and(|status| status.success()).then_some(out)
}

/// `pictures` of 720p MPEG-2 at 24000/1001, at 15 Mbit/s all the time: each says how long it waits in the buffer. `None` when
/// ffmpeg cannot make it.
fn camcorders(ffmpeg: &Path, out: PathBuf, picture: &str, pictures: u32) -> Option<PathBuf> {
    let source = format!("{picture}=size=1280x720:rate=24000/1001,format=yuv420p");
    let made = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", &source])
        .args(["-frames:v", &pictures.to_string()])
        .args([
            "-c:v",
            "mpeg2video",
            "-threads",
            "1",
            "-g",
            "12",
            "-bf",
            "2",
        ])
        .args(["-b:v", "15M", "-minrate", "15M", "-maxrate", "15M"])
        .args(["-bufsize", "7340032"])
        .arg(&out)
        .status();
    made.is_ok_and(|status| status.success()).then_some(out)
}

/// What is said of the stream files of a 720p59.94 disc whose title plays the two recordings, as they are or encoded as MPEG-2
/// at the rates (kbit/s) `rates`; and the problems. `None` without ffmpeg.
fn checked(rates: Option<[(u32, u32); 2]>) -> Option<(String, Vec<String>)> {
    let ffmpeg = ffmpeg()?;
    let dir = TempDir::new("bd-streams-checked").unwrap();
    let clips = [("one.mp4", "testsrc2"), ("two.mp4", "testsrc")];
    let mut p = Project::default();
    p.settings.kind = DiscKind::BluRay;
    p.settings.bd_video = BdVideo::Hd720p59;
    if rates.is_some() {
        p.settings.bd_codec = BdCodec::Mpeg2;
    }
    let mut timeline = None;
    for (number, (name, picture)) in clips.into_iter().enumerate() {
        let path = recording(&ffmpeg, dir.join(name), picture, ("60000/1001", 60))?;
        let asset = p.add_asset(&path).unwrap();
        if let Some((kbps, max_kbps)) = rates.and_then(|rates| rates.get(number).copied()) {
            p.assets.get_mut(&asset).unwrap().bluray_transcode = Some(BlurayTranscode {
                kbps,
                max_kbps,
                preset: String::new(),
                quality: 5,
                mode: TranscodeMode::Vbr,
            });
        }
        match timeline {
            None => timeline = Some(p.add_timeline(asset, None).unwrap()),
            Some(timeline) => {
                // (The pictures of 1.001 seconds: 30 frames of the timeline's.)
                let start = Tick(number as i64 * 30 * 254_016_000_000 * 1001 / 30_000);
                p.append_timeline_video(timeline, asset, start).unwrap();
            }
        }
    }
    p.settings.first_play = Link::Timeline {
        id: timeline.unwrap(),
        chapter: 0,
    };
    let (encoded, said, problems) = read(&p, &dir);
    assert_eq!(encoded, rates.is_some());
    Some((said, problems))
}

/// The disc of `p`, made in `dir`: whether any video was encoded for it, what is said of its stream files, and the problems.
fn read(p: &Project, dir: &TempDir) -> (bool, String, Vec<String>) {
    let out = dir.join("disc");
    let _ = build_bdmv(p, &out).unwrap();
    let cache = std::fs::read_dir(out.join("disccraft-cache"));
    let mut cached = cache.into_iter().flatten().filter_map(Result::ok);
    let encoded = cached.any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        // (One that shows the last picture of a recording again: M6.1173.)
        name.starts_with("hd-") && !name.ends_with(".again")
    });
    let report = verify_streams(&out);
    let facts = report.streams.iter().flat_map(|clip| clip.lines.clone());
    let facts: Vec<String> = facts.collect();
    let problems = report.problems.iter();
    let problems = problems
        .map(|problem| {
            let severity = problem.severity.name();
            format!("{severity} {}: {}", problem.object, problem.message)
        })
        .collect();
    (encoded, facts.join("\n"), problems)
}

#[test]
fn recordings_that_say_their_buffer_are_right_on_the_disc() {
    let Some((said, problems)) = checked(None) else {
        eprintln!("ffmpeg cannot make H.264; skipping");
        return;
    };
    for wanted in ["120 frames, ", "says 16.0 Mbit/s and a buffer of 8.0 Mbit"] {
        assert!(said.contains(wanted), "no {wanted} in {said}");
    }
    // (That its first bits come some microseconds before those of the picture before are in, and that they come as fast as the
    // disc does, not as it says, are warnings.)
    let errors = problems.iter().filter(|line| line.starts_with("error"));
    assert_eq!(errors.collect::<Vec<_>>(), [""; 0]);
}

#[test]
fn clips_of_other_rates_say_one_rate() {
    let Some((said, problems)) = checked(Some([(12_000, 20_000), (15_000, 38_000)])) else {
        eprintln!("ffmpeg cannot make H.264; skipping");
        return;
    };
    for wanted in [
        "sequence headers: 1",
        "says 38.0 Mbit/s and a buffer of 9.78 Mbit",
    ] {
        assert!(said.contains(wanted), "no {wanted} in {said}");
    }
    assert_eq!(problems, [""; 0]);
}

/// The disc of a title of twelve clips of film, six of each of two recordings that `make` makes, whose places on the timeline
/// are `frames` long: whether any video was encoded for it, what is said of its stream files, and the problems.
fn between(
    codec: BdCodec,
    frames: [i64; 2],
    make: impl Fn(&Path, &TempDir, usize) -> Option<PathBuf>,
) -> Option<(bool, String, Vec<String>)> {
    let ffmpeg = ffmpeg()?;
    let dir = TempDir::new("bd-streams-between").unwrap();
    let mut p = Project::default();
    p.settings.kind = DiscKind::BluRay;
    p.settings.bd_video = BdVideo::Hd720p23;
    p.settings.bd_codec = codec;
    let one = p.add_asset(&make(&ffmpeg, &dir, 0)?).unwrap();
    let two = p.add_asset(&make(&ffmpeg, &dir, 1)?).unwrap();
    let assets = [one, two];
    let timeline = p.add_timeline(one, None).unwrap();
    let mut start = frames[0];
    for clip in (1..12).map(|clip| clip / 6) {
        let tick = Tick(start * 254_016_000_000 * 1001 / 30_000);
        let asset = assets[clip];
        p.append_timeline_video(timeline, asset, tick).unwrap();
        start += frames[clip];
    }
    p.settings.first_play = Link::Timeline {
        id: timeline,
        chapter: 0,
    };
    Some(read(&p, &dir))
}

/// The two recordings' names, pictures and how many ([`between`]). Their places on the timeline are 43.2 and 44.8 pictures
/// apart: some get a picture more, others have their last group encoded without its last one.
const FILM: [(&str, &str, u32); 2] = [("one", "testsrc2", 43), ("two", "testsrc", 45)];
const PLACES: [i64; 2] = [54, 56];

/// M6.1165: what is encoded is decoded as much sooner as the recordings behind it are (x264 counts on two pictures waiting),
/// and says that a decoder keeps that many. M6.1174: one of them is in a transport stream that ffmpeg copied it into, where
/// x264's message stands in front of the first picture's delimiter.
#[test]
fn pictures_encoded_between_recordings_keep_the_stream_right() {
    let made = between(BdCodec::Auto, PLACES, |ffmpeg, dir, clip| {
        let (name, picture, pictures) = FILM[clip];
        let out = dir.join(format!("{name}.mp4"));
        let made = recording(ffmpeg, out, picture, ("24000/1001", pictures))?;
        if clip == 0 {
            return Some(made);
        }
        let copied = made.with_extension("ts");
        let mut copy = Command::new(ffmpeg);
        let _ = copy.args(["-v", "error", "-y", "-i"]).arg(&made);
        let status = copy.args(["-c", "copy"]).arg(&copied).status();
        status
            .is_ok_and(|status| status.success())
            .then_some(copied)
    });
    let Some((encoded, said, problems)) = made else {
        eprintln!("ffmpeg cannot make H.264; skipping");
        return;
    };
    assert!(encoded);
    assert!(said.contains("528 frames, "), "{said}");
    let errors = problems.iter().filter(|line| line.starts_with("error"));
    assert_eq!(errors.collect::<Vec<_>>(), [""; 0]);
}

/// M6.1171: MPEG-2 recordings at 15 Mbit/s all the time, and what is encoded between them at other rates: one stream, whose
/// headers all say the rate and the buffer of the encodes, and whose pictures do not say how long they wait.
#[test]
fn recordings_say_one_rate_with_what_is_encoded_between_them() {
    let made = between(BdCodec::Mpeg2, PLACES, |ffmpeg, dir, clip| {
        let (name, picture, pictures) = FILM[clip];
        camcorders(ffmpeg, dir.join(format!("{name}.ts")), picture, pictures)
    });
    let Some((encoded, said, problems)) = made else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    assert!(encoded);
    for wanted in [
        "528 pictures; ",
        "sequence headers: 1",
        "a buffer of 9.78 Mbit, vbv_delay not said",
    ] {
        assert!(said.contains(wanted), "no {wanted} in {said}");
    }
    assert_eq!(problems, [""; 0]);
}

/// M6.1173: recordings that end before their places on the timeline do have their last picture once more where the next one
/// would come too soon, which is not encoded: their headers stay as they are.
#[test]
fn the_last_picture_of_a_recording_is_shown_again_without_encoding_it() {
    let made = between(BdCodec::Mpeg2, [54, 54], |ffmpeg, dir, clip| {
        let (name, picture, _) = FILM[clip];
        camcorders(ffmpeg, dir.join(format!("{name}.ts")), picture, 43)
    });
    let Some((encoded, said, problems)) = made else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    assert!(!encoded);
    // (12 of 43 pictures are 516; 12 of 54 frames, 518.4.)
    for wanted in [
        "518 pictures; ",
        "sequence headers: 1",
        "says 15.0 Mbit/s and a buffer of 7.34 Mbit, vbv_delay said",
    ] {
        assert!(said.contains(wanted), "no {wanted} in {said}");
    }
    assert_eq!(problems, [""; 0]);
}
