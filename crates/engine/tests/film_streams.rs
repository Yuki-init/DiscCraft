//! M6.812: an MPEG-2 file that goes on the disc as it is is as long on the timeline as its pictures are shown, not as many
//! frames as it has pictures: film with soft pulldown (a film DVD's VOB) has four pictures in five frames, and video of
//! 59.94 pictures a second two in one. A file whose video is converted has no GOPs of the disc's at all. M6.1199: and
//! it is as long converted.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use disccraft_engine::Session;
use disccraft_mpeg2venc::encoder::{Encoder, EncoderConfig, Format, FrameRate, GopStart};
use disccraft_mpeg2venc::{Frame420, Standard};
use disccraft_psmux::{es, mux, sink::MemorySink};
use disccraft_test_support::TempDir;
use serde_json::{Value, json};

/// The ticks of a frame of 29.97 a second.
const FRAME: i64 = 254_016_000_000 * 1001 / 30_000;

/// An elementary stream of `pictures` flat pictures, a GOP every `gop_size`.
fn stream(
    (standard, format, pulldown): (Standard, Format, bool),
    pictures: usize,
    gop_size: u16,
) -> Vec<u8> {
    let mut encoder = Encoder::new(EncoderConfig {
        standard,
        gop_size,
        bitrate: 6_000_000,
        max_bitrate: 8_000_000,
        wide: format != Format::Sd,
        format,
        pulldown,
    })
    .unwrap();
    let (width, height): (u16, u16) = match (format, standard) {
        (Format::Hd720, _) => (1280, 720),
        (_, Standard::Pal) => (720, 576),
        _ => (720, 480),
    };
    if format == Format::Hd720 {
        encoder.set_progressive(FrameRate::Fps59_94).unwrap();
    }
    let luma = usize::from(width) * usize::from(height);
    let frame = Frame420 {
        width,
        height,
        y: vec![100; luma],
        cb: vec![128; luma / 4],
        cr: vec![128; luma / 4],
    };
    let mut stream = Vec::new();
    for _ in 0..pictures {
        stream.extend(encoder.encode_frame(&frame).unwrap());
    }
    stream.extend(encoder.finish());
    stream
}

/// `video`, an elementary stream, in a program stream as a DVD holds it (each picture with its time).
fn program_stream(video: &[u8]) -> Vec<u8> {
    let parsed = es::mpeg2v::parse_video(video, 8_100_000).unwrap();
    let mut out = MemorySink::default();
    mux::mux_vobs(
        &mux::MuxInput {
            video: &parsed,
            video_data: &video.to_vec(),
            audio: Vec::new(),
            audio_start_pts: parsed.pictures[0].pts,
            subpictures: Vec::new(),
            cell_starts: vec![0],
            vob_id: 1,
            ntsc: true,
        },
        &mut out,
    )
    .unwrap();
    out.sectors.concat()
}

/// An elementary stream of film that starts with an open GOP: 36 pictures in open GOPs of 12, with two B pictures
/// between the others, from the second GOP on. Its first two pictures are shown before its first I picture, for five
/// fields.
fn opening_film() -> Vec<u8> {
    let mut encoder = Encoder::new(EncoderConfig {
        standard: Standard::Ntsc,
        gop_size: 12,
        bitrate: 6_000_000,
        max_bitrate: 8_000_000,
        wide: false,
        format: Format::Sd,
        pulldown: true,
    })
    .unwrap();
    encoder.set_b_frames(2);
    encoder.set_open_gops(true);
    let frame = |luma: u8| Frame420 {
        width: 720,
        height: 480,
        y: vec![luma; 720 * 480],
        cb: vec![128; 360 * 240],
        cr: vec![128; 360 * 240],
    };
    let mut pictures = Vec::new();
    for index in 0..36_u8 {
        let start = match index {
            0 => GopStart::Closed,
            _ if index % 12 == 0 => GopStart::Open,
            _ => GopStart::Continue,
        };
        pictures.extend(encoder.push(&frame(40 + index * 4), start).unwrap());
    }
    pictures.extend(encoder.flush().unwrap());
    let second = pictures
        .iter()
        .skip(1)
        .position(|picture| picture.gop_start)
        .unwrap()
        + 1;
    let mut stream: Vec<u8> = pictures[second..]
        .iter()
        .flat_map(|picture| picture.data.clone())
        .collect();
    assert_eq!(
        &stream[..4],
        [0, 0, 1, 0xB3],
        "a GOP starts with a sequence header"
    );
    stream.extend(encoder.finish());
    stream
}

/// A timeline of the file on a new disc, and what runs its commands.
fn timeline_of(session: &mut Session, setup: &[(&str, Value)], path: &std::path::Path) -> Value {
    for (command, params) in setup {
        let _ = session.execute(command, params).unwrap();
    }
    let path = json!({"path": path.to_string_lossy()});
    let asset = session.execute("asset.import", &path).unwrap()["asset"].clone();
    session
        .execute("timeline.create", &json!({ "asset": asset }))
        .unwrap()["timeline"]
        .clone()
}

/// The frame of the timeline a chapter asked for at `frame` goes to, and how many frames the timeline has.
fn chapter_and_length(session: &mut Session, timeline: &Value, frame: i64) -> (i64, i64) {
    let mut run = |command: &str, params: Value| session.execute(command, &params).unwrap();
    let clips = run("timeline.clips", json!({ "timeline": timeline }));
    let chapter = run(
        "timeline.addChapter",
        json!({"timeline": timeline, "time": frame * FRAME}),
    );
    let of = |ticks: &Value| (ticks.as_i64().unwrap() + FRAME / 2) / FRAME;
    (of(&chapter["time"]), of(&clips["duration"]))
}

#[test]
fn film_is_as_long_as_it_is_shown() {
    let dir = TempDir::new("film-streams").unwrap();
    let path = dir.join("film.m2v");
    // 48 pictures in 60 frames, a GOP every 15.
    std::fs::write(&path, stream((Standard::Ntsc, Format::Sd, true), 48, 12)).unwrap();
    let mut session = Session::new();
    let new = [("file.new", json!({"kind": "dvd", "standard": "ntsc"}))];
    let timeline = timeline_of(&mut session, &new, &path);
    assert_eq!(chapter_and_length(&mut session, &timeline, 40), (30, 60));
    let mut trim = |edge: &str, frame: i64| {
        session
            .execute(
                "timeline.trimVideo",
                &json!({"timeline": timeline, "clip": 0, "edge": edge, "time": frame * FRAME}),
            )
            .unwrap()
    };
    assert_eq!(trim("out", 44), json!({"start": 0, "end": 45}));
    assert_eq!(trim("in", 16), json!({"start": 15, "end": 45}));
}

/// M6.1196: film cut inside a GOP while a timeline of another shape had it converted stays converted once the shapes are the
/// same: as it was, the DVD took it from the GOP nearest the cut, and everything after it was that much early. Cut at its GOPs
/// again, it goes on the disc as it is.
#[test]
fn film_cut_inside_a_gop_stays_converted() {
    let dir = TempDir::new("film-cut-inside").unwrap();
    let path = dir.join("film.m2v");
    std::fs::write(&path, stream((Standard::Ntsc, Format::Sd, true), 48, 12)).unwrap();
    let mut session = Session::new();
    let new = [("file.new", json!({"kind": "dvd", "standard": "ntsc"}))];
    let timeline = timeline_of(&mut session, &new, &path);
    let mut run = |command: &str, params: Value| session.execute(command, &params).unwrap();
    let wide = |aspect: &str| json!({"timeline": timeline, "aspect": aspect});
    let trim = |edge: &str, frame: i64| json!({"timeline": timeline, "clip": 0, "edge": edge, "time": frame * FRAME});
    let status = |found: Value| {
        let found = &found["assets"][0];
        (found["status"].clone(), found["dvdReason"]["code"].clone())
    };
    // (The GOPs start on frames 0, 15, 30 and 45 of the file's 60.)
    let _ = run("timeline.setAspect", wide("16:9"));
    assert_eq!(
        run("timeline.trimVideo", trim("out", 43)),
        json!({"start": 0, "end": 43})
    );
    assert_eq!(
        run("timeline.trimVideo", trim("in", 22)),
        json!({"start": 22, "end": 43})
    );
    let _ = run("timeline.setAspect", wide("4:3"));
    let found = run("asset.transcodeStatus", json!({}));
    assert_eq!(status(found), (json!("untranscoded"), json!("cut")));
    // Cut on a frame (8 frames of the timeline in: the file's 30th) while the other end is not at a GOP yet.
    assert_eq!(
        run("timeline.trimVideo", trim("in", 8)),
        json!({"start": 30, "end": 43})
    );
    let found = run("asset.transcodeStatus", json!({}));
    assert_eq!(status(found), (json!("untranscoded"), json!("cut")));
    assert_eq!(
        run("timeline.trimVideo", trim("out", 14)),
        json!({"start": 30, "end": 45})
    );
    let found = run("asset.transcodeStatus", json!({}));
    assert_eq!(status(found), (json!("unneeded"), Value::Null));
}

/// M6.1199: converted, film is as long as on a DVD that takes it as it is: as long as its pictures are shown, the last
/// one for its own fields (a timeline from the pictures' times gave it the two of the one before, of 123 fields 61
/// frames and not 62), and an elementary stream's leading pictures too (a conversion left their five fields out: 30
/// frames and not 33). A clip behind it moved when it was converted, and its chapter, which stayed, went to the next
/// GOP. So does a clip of it that is converted because it is cut inside a GOP (M6.1196), with no out point: as long as
/// it was.
#[test]
fn film_is_as_long_converted() {
    let dir = TempDir::new("film-converted").unwrap();
    let vob = dir.join("film.vob");
    std::fs::write(
        &vob,
        program_stream(&stream((Standard::Ntsc, Format::Sd, true), 49, 12)),
    )
    .unwrap();
    let opening = dir.join("opening.m2v");
    std::fs::write(&opening, opening_film()).unwrap();
    let mut files = vec![(vob.clone(), 62), (opening, 33)];
    // The same film in a transport stream, whose last picture says its fields itself.
    let ts = dir.join("film.ts");
    match disccraft_test_support::ffmpeg() {
        Some(ffmpeg) => {
            let made = std::process::Command::new(ffmpeg)
                .args(["-v", "error", "-y", "-i"])
                .arg(&vob)
                .args(["-c", "copy", "-f", "mpegts"])
                .arg(&ts)
                .status()
                .unwrap();
            assert!(made.success());
            files.push((ts, 62));
        }
        None => eprintln!("ffmpeg not found; the transport stream is skipped"),
    }
    for (path, frames) in &files {
        let frames = *frames;
        let mut session = Session::new();
        let new = [("file.new", json!({"kind": "dvd", "standard": "ntsc"}))];
        let timeline = timeline_of(&mut session, &new, path);
        let asset = *session.project.assets.keys().next().unwrap();
        let length = |session: &mut Session| {
            let mut run = |command: &str, params: Value| session.execute(command, &params).unwrap();
            let clips = run("timeline.clips", json!({ "timeline": timeline }));
            let status = run("asset.transcodeStatus", json!({}));
            let length = (clips["duration"].as_i64().unwrap() + FRAME / 2) / FRAME;
            (length, status["assets"][0]["status"].clone())
        };
        let name = path.display();
        assert_eq!(length(&mut session), (frames, json!("unneeded")), "{name}");
        let convert = json!({"asset": asset.0, "kbps": 6000});
        let _ = session.execute("asset.setTranscode", &convert).unwrap();
        assert_eq!(
            length(&mut session),
            (frames, json!("untranscoded")),
            "{name}"
        );
    }

    // Cut inside a GOP while the timeline had another shape (M6.1196): converted, as long as the part of it as it is.
    let mut session = Session::new();
    let new = [("file.new", json!({"kind": "dvd", "standard": "ntsc"}))];
    let timeline = timeline_of(&mut session, &new, &vob);
    let mut run = |command: &str, params: Value| session.execute(command, &params).unwrap();
    let wide = |aspect: &str| json!({"timeline": timeline, "aspect": aspect});
    let _ = run("timeline.setAspect", wide("16:9"));
    let trim = json!({"timeline": timeline, "clip": 0, "edge": "in", "time": 22 * FRAME});
    assert_eq!(
        run("timeline.trimVideo", trim),
        json!({"start": 22, "end": null})
    );
    let _ = run("timeline.setAspect", wide("4:3"));
    let status = run("asset.transcodeStatus", json!({}));
    assert_eq!(status["assets"][0]["dvdReason"]["code"], json!("cut"));
    let clips = run("timeline.clips", json!({ "timeline": timeline }));
    assert_eq!(
        (clips["duration"].as_i64().unwrap() + FRAME / 2) / FRAME,
        40
    );
}

#[test]
fn video_of_another_rate_is_as_long_as_it_is_shown() {
    let dir = TempDir::new("other-rate-streams").unwrap();
    let new = ("file.new", json!({"kind": "bluRay", "standard": "ntsc"}));
    // 59.94 pictures a second, as they are on a Blu-ray of 720p59.94: 90 pictures are 45 frames, a GOP every 15.
    let path = dir.join("fast.m2v");
    let fast = stream((Standard::Ntsc, Format::Hd720, false), 90, 30);
    std::fs::write(&path, fast).unwrap();
    let mut session = Session::new();
    let setup = [
        new.clone(),
        ("disc.setBlurayVideo", json!({"video": "720p59.94"})),
    ];
    let timeline = timeline_of(&mut session, &setup, &path);
    assert_eq!(chapter_and_length(&mut session, &timeline, 40), (30, 45));

    // 25 pictures a second, converted: two seconds are 60 frames, and a chapter stays where it is put.
    let path = dir.join("pal.m2v");
    let pal = stream((Standard::Pal, Format::Sd, false), 50, 12);
    std::fs::write(&path, pal).unwrap();
    for setup in [
        &[
            new,
            ("disc.setBlurayVideo", json!({"video": "1080p23.976"})),
        ][..],
        &[("file.new", json!({"kind": "dvd", "standard": "ntsc"}))],
    ] {
        let mut session = Session::new();
        let timeline = timeline_of(&mut session, setup, &path);
        assert_eq!(chapter_and_length(&mut session, &timeline, 40), (40, 60));
    }
}
