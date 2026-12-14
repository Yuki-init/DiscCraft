//! M6.1097: the clips of one title of an HD Blu-ray are encoded several at a time: the disc is the one that is made of them
//! one after the other, what is told of them goes forward only, and a build that is stopped ends.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use disccraft_bd::build_bdmv_with;
use disccraft_mpeg2venc::encoder::{Encoder, EncoderConfig, Format};
use disccraft_project::{BdVideo, ClipTrim, DiscKind, Link, Project};
use disccraft_test_support::TempDir;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// The frames of 29.97 a second each clip plays, and how many clips there are, of two videos in turn.
const CLIP: u32 = 20;
const CLIPS: u32 = 6;

/// A video of 150 frames, a pattern that moves by `step` a frame.
fn video(path: &Path, step: usize) {
    let mut encoder = Encoder::new(EncoderConfig {
        standard: disccraft_mpeg2venc::Standard::Ntsc,
        gop_size: 15,
        bitrate: 6_000_000,
        max_bitrate: 9_000_000,
        wide: false,
        format: Format::Sd,
        pulldown: false,
    })
    .unwrap();
    let mut stream = Vec::new();
    for picture in 0..150_usize {
        let level = |at: usize| {
            let (x, y) = (at % 720 + picture * step, at / 720);
            (60 + (x / 8 + y / 8) % 2 * 100 + x % 7) as u8
        };
        let frame = disccraft_mpeg2venc::Frame420 {
            width: 720,
            height: 480,
            y: (0..720 * 480).map(level).collect(),
            cb: vec![120; 360 * 240],
            cr: vec![128; 360 * 240],
        };
        stream.extend(encoder.encode_frame(&frame).unwrap());
    }
    stream.extend(encoder.finish());
    std::fs::write(path, stream).unwrap();
}

/// A Blu-ray of one title of the clips.
fn disc(dir: &Path) -> Project {
    let mut project = Project::default();
    project.settings.kind = DiscKind::BluRay;
    project.settings.bd_video = BdVideo::Hd720p23;
    let assets = ["one", "two"].map(|name| {
        let path = dir.join(format!("{name}.m2v"));
        video(&path, name.len() + usize::from(name == "two") * 2);
        project.add_asset(&path).unwrap()
    });
    let timeline = project
        .add_timeline(assets[0], Some("Clips".to_string()))
        .unwrap();
    let rate = project.settings.frame_rate();
    for clip in 1..CLIPS {
        let join = rate.tick_of(i64::from(clip * CLIP));
        project
            .append_timeline_video(timeline, assets[clip as usize % 2], join)
            .unwrap();
    }
    // (Not one part of the file after the other: those would be one.)
    project.timeline_mut(timeline).unwrap().video_trims = (0..CLIPS)
        .map(|clip| ClipTrim {
            start: 100 - clip * 15,
            end: Some(100 - clip * 15 + CLIP),
        })
        .collect();
    project.settings.first_play = Link::Timeline {
        id: timeline,
        chapter: 0,
    };
    project
}

/// Every file under `dir`, by its path in it.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_string_lossy();
                found.insert(name.replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

/// How many clips are encoded in `cache`.
fn encoded(cache: &Path) -> usize {
    let made = |path: &Path| path.extension().is_some_and(|ext| ext == "h264");
    let entries = std::fs::read_dir(cache).into_iter().flatten();
    entries
        .filter(|entry| made(&entry.as_ref().unwrap().path()))
        .count()
}

#[test]
fn clips_are_encoded_several_at_a_time() {
    const NAME: &str = "clips_are_encoded_several_at_a_time";
    if std::env::var_os("DISCCRAFT_THREADS").is_none() {
        // Once more, as on a computer of 16 threads: four at a time.
        let again = std::process::Command::new(std::env::current_exe().unwrap())
            .args([NAME, "--exact", "--nocapture"])
            .env("DISCCRAFT_THREADS", "16")
            .status();
        assert!(again.unwrap().success());
        return;
    }
    let dir = TempDir::new("bd-many-clips").unwrap();
    let project = disc(dir.path());

    disccraft_dvd::set_parallel_transcodes(1);
    let one = dir.join("one");
    build_bdmv_with(&project, &one, &dir.join("one-cache"), &mut |_, _| {}).unwrap();

    // While the first thing that is told of a clip is listened to, others are made.
    disccraft_dvd::set_parallel_transcodes(0);
    let (several, cache) = (dir.join("several"), dir.join("several-cache"));
    let mut told: BTreeMap<String, Vec<f32>> = BTreeMap::new();
    build_bdmv_with(&project, &several, &cache, &mut |label, fraction| {
        let until = Instant::now() + Duration::from_secs(60);
        while label.starts_with("HD: ")
            && told.is_empty()
            && encoded(&cache) < 2
            && Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        if label.starts_with("HD: ") {
            if told.is_empty() {
                assert!(encoded(&cache) >= 2, "one clip at a time");
            }
            told.entry(label.to_string()).or_default().push(fraction);
        }
    })
    .unwrap();
    assert_eq!(told.len(), 2, "{told:?}");
    for (label, shown) in &told {
        assert!(
            shown.windows(2).all(|two| two[0] <= two[1]),
            "{label}: {shown:?}"
        );
        assert!(
            (shown[shown.len() - 1] - 1.0).abs() < 1e-6,
            "{label}: {shown:?}"
        );
    }
    let (one, several) = (files(&one), files(&several));
    assert!(one.keys().eq(several.keys()));
    for (name, bytes) in &one {
        assert!(several[name] == *bytes, "{name}");
    }

    // A build that is stopped while they are made.
    let cache = dir.join("stopped-cache");
    let stopped = build_bdmv_with(&project, &dir.join("stopped"), &cache, &mut |label, _| {
        if label.starts_with("HD: ") {
            disccraft_transcode::request_stop();
        }
    });
    disccraft_transcode::clear_stop();
    let said = stopped.unwrap_err().to_string();
    assert!(said.contains(disccraft_transcode::STOPPED), "{said}");
    assert!(encoded(&cache) < CLIPS as usize);
}
