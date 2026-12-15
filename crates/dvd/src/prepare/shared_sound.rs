//! M6.1188: a file of sound that several titles want is made once, by the first, while the others wait for it.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use disccraft_project::{AudioTrack, Project};
use disccraft_test_support::TempDir;

/// A RIFF WAVE file of a 16-bit stereo tone at 44.1 kHz, `seconds` long (a DVD carries 48 kHz: it is converted).
fn tone(seconds: u32) -> Vec<u8> {
    let frames = 44_100 * seconds;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + frames * 4).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&44_100u32.to_le_bytes());
    out.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(frames * 4).to_le_bytes());
    for frame in 0..frames {
        let sample = if (frame / 50) % 2 == 0 {
            8_000i16
        } else {
            -8_000
        };
        out.extend_from_slice(&sample.to_le_bytes());
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Whether a piece of a file's name is a writer's tag ([`disccraft_project::part_tag`]: `<process>-<number>`).
fn is_tag(piece: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    piece
        .split_once('-')
        .is_some_and(|(process, number)| digits(process) && digits(number))
}

/// The part files that appear in `cache` until `done`.
fn parts_seen(cache: &Path, done: &AtomicBool) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    while !done.load(Ordering::Acquire) {
        for entry in fs::read_dir(cache).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".part") {
                let _ = seen.insert(name);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    seen
}

/// Two timelines with the same cut of the same sound file, prepared at the same time (as a Blu-ray's titles of HD
/// video are, and a disc's titles side by side): the sound is decoded, cut and made Dolby Digital once, the second
/// title waiting for the first's files. Before, each title made every file of it at the same time, writing a part
/// file each. The part files carry the process's own number, so that two programs using one cache never write the same
/// one either.
#[test]
fn two_titles_with_the_same_cut_of_sound_make_it_once() -> Result<(), Box<dyn Error>> {
    let dir = TempDir::new("shared-sound")?;
    let video = dir.join("video.mp4");
    fs::write(&video, b"video")?;
    let sound = dir.join("sound.wav");
    fs::write(&sound, tone(20))?;
    let mut project = Project::default();
    let video = project.add_asset(&video)?;
    let sound = project.add_asset(&sound)?;
    let mut timelines = Vec::new();
    for name in ["One", "Two"] {
        let id = project.add_timeline(video, Some(name.to_owned()))?;
        let mut track = AudioTrack::of(sound);
        (track.trim_start, track.trim_end) = (30, Some(450));
        project.timeline_mut(id).ok_or("no timeline")?.audio = vec![track];
        timelines.push(project.timeline(id).ok_or("no timeline")?.clone());
    }
    let cache = dir.join("cache");
    fs::create_dir_all(&cache)?;
    let (start, done) = (Barrier::new(timelines.len()), AtomicBool::new(false));
    let (made, seen) = std::thread::scope(|scope| {
        let watcher = scope.spawn(|| parts_seen(&cache, &done));
        let jobs: Vec<_> = (timelines.iter())
            .map(|timeline| {
                let (project, cache, start) = (&project, &cache, &start);
                scope.spawn(move || {
                    let _ = start.wait();
                    super::prepare_audio_tracks(project, timeline, cache)
                        .map_err(|error| error.to_string())
                })
            })
            .collect();
        let made: Vec<_> = jobs
            .into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect();
        done.store(true, Ordering::Release);
        (made, watcher.join())
    });
    let seen = seen.map_err(|_| "the watcher failed")?;
    let mut made = made
        .into_iter()
        .map(|made| made.map_err(|_| "a title's job failed"));
    let (first, second) = (
        made.next().ok_or("no title")???,
        made.next().ok_or("no title")???,
    );
    assert_eq!(first, second, "the same files for both titles");
    assert!(!seen.is_empty(), "no part file was seen");
    let mut writers = BTreeMap::<String, BTreeSet<&str>>::new();
    for name in &seen {
        let untagged: Vec<&str> = name.split('.').filter(|piece| !is_tag(piece)).collect();
        let _ = writers.entry(untagged.join(".")).or_default().insert(name);
        assert!(
            name.contains(&format!(".{}-", std::process::id())),
            "{name}"
        );
    }
    for (file, parts) in &writers {
        assert_eq!(parts.len(), 1, "{file} made more than once: {parts:?}");
    }
    Ok(())
}
