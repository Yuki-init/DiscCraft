//! M14.1 check: a chapter of a transcoded video starts its DVD cell at its own frame, not at the nearest of the
//! regular GOPs (every 15 frames): the encoder starts a closed GOP there. Read back from the built IFO when ffmpeg
//! (which makes the source video) is installed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use disccraft_build::{BuildOptions, OutputKind, build};
use disccraft_project::{ClipTrim, Link, Project, Tick};
use disccraft_test_support::{ffmpeg, fixtures};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Ticks of one NTSC frame (1001/30000 s).
const FRAME_TICKS: i64 = 8_475_667_200;
/// 90 kHz ticks of one NTSC frame.
const FRAME_90K: u64 = 3_003;

/// Two seconds (60 frames at 29.97) of H.264 with AAC sound: transcoded by the build.
fn source(ffmpeg: &Path) -> PathBuf {
    let video = fixtures().join("chapter_frames.mp4");
    if video.is_file() {
        return video;
    }
    std::fs::create_dir_all(fixtures()).unwrap();
    let ok = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=320x240:rate=30000/1001")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-shortest"])
        .arg(&video)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg could not create the fixture");
    video
}

/// The title's cells' lengths in frames, read from the built VTS IFO, and its program count.
fn cells_in_frames(video_ts: &Path) -> (Vec<u64>, usize) {
    let vtsi =
        disccraft_ifo::read_vtsi(&std::fs::read(video_ts.join("VTS_01_0.IFO")).unwrap()).unwrap();
    let pgc = vtsi.pgcs.first().unwrap();
    let frames = pgc
        .cells
        .iter()
        .map(|cell| {
            let ticks = cell.playback_time.to_90k().unwrap();
            (ticks + FRAME_90K / 2) / FRAME_90K
        })
        .collect();
    (frames, pgc.program_entry_cells.len())
}

#[test]
fn a_chapter_starts_its_cell_at_its_own_frame() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let video = source(&ffmpeg);
    let mut project = Project::default();
    let asset = project.add_asset(&video).unwrap();
    let timeline = project
        .add_timeline(asset, Some("Main".to_string()))
        .unwrap();
    // Frame 37: between the regular GOPs at 30 and 45 (nearest 30).
    project
        .add_chapter(timeline, Tick(37 * FRAME_TICKS), None)
        .unwrap();
    project.settings.first_play = Link::Timeline {
        id: timeline,
        chapter: 0,
    };
    let dir = std::env::temp_dir().join(format!("disccraft-chapter-frames-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let report = build(
        &project,
        &BuildOptions {
            output: OutputKind::Folder,
            path: dir.join("out"),
            cache: Some(dir.join("cache")),
            audio_language: Some("en".to_owned()),
            project_cache: None,
        },
    )
    .unwrap();
    assert_eq!(report.chapters, 2);
    let (cells, programs) = cells_in_frames(&dir.join("out").join("VIDEO_TS"));
    assert_eq!(programs, 2);
    // Two seconds at 29.97 are 59 whole frames: the chapter's cell starts at frame 37 and runs to the end.
    assert_eq!(cells, vec![37, 22], "the chapter's cell starts at frame 37");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The cells' lengths and the program count of `project`'s one timeline with `chapters` at these frames, built.
fn built(project: &mut Project, chapters: &[i64]) -> (Vec<u64>, usize) {
    let timeline = *project.timelines.keys().next().unwrap();
    for frame in chapters {
        project
            .add_chapter(timeline, Tick(frame * FRAME_TICKS), None)
            .unwrap();
    }
    project.settings.first_play = Link::Timeline {
        id: timeline,
        chapter: 0,
    };
    let dir = disccraft_test_support::TempDir::new("close-chapters").unwrap();
    let options = BuildOptions {
        output: OutputKind::Folder,
        path: dir.join("out"),
        cache: Some(dir.join("cache")),
        audio_language: None,
        project_cache: None,
    };
    build(project, &options).unwrap_or_else(|error| panic!("{chapters:?}: {error}"));
    cells_in_frames(&dir.join("out").join("VIDEO_TS"))
}

/// M6.1117: chapters a frame apart in a video that is made film (four pictures for five frames of the disc), two of which
/// are nearest to one picture: each has its own cell, at the picture beside it at the most. The build stopped ("chapters 2
/// and 3 fall in the same GOP").
#[test]
fn chapters_a_frame_apart_are_all_in_film() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let video = source(&ffmpeg);
    let trimmed = ClipTrim {
        start: 7,
        end: Some(50),
    };
    let mut made = Vec::new();
    for (trim, chapters) in [
        (ClipTrim::default(), &[1, 2, 3, 22, 23][..]),
        // The last frames too, nearest to the picture that the clip ends before.
        (trimmed, &[1, 20, 21, 22, 41, 42]),
    ] {
        let mut project = Project::default();
        let asset = project.add_asset(&video).unwrap();
        let found = project.assets.get_mut(&asset).unwrap();
        (found.transcode_kbps, found.transcode_film) = (Some(4000), true);
        let timeline = project.add_timeline(asset, None).unwrap();
        project.timeline_mut(timeline).unwrap().video_trims = vec![trim];
        let (cells, programs) = built(&mut project, chapters);
        assert_eq!(programs, chapters.len() + 1, "{chapters:?}");
        let mut at = 0_i64;
        for (cell, chapter) in cells.iter().zip(chapters) {
            at += i64::try_from(*cell).unwrap();
            // (Each cell's length is a whole number of frames, a picture's two or three fields.)
            made.push((*chapter, at));
        }
    }
    let is_near = |(chapter, at): &(i64, i64)| (chapter - at).abs() <= 3;
    assert!(made.iter().all(is_near), "{made:?}");
}

/// M6.1117: two chapters within one frame, as a file's own can be: the second starts at the next frame. The build stopped.
#[test]
fn chapters_within_a_frame_are_both_on_the_disc() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let video = source(&ffmpeg);
    let mut project = Project::default();
    let asset = project.add_asset(&video).unwrap();
    let timeline = project.add_timeline(asset, None).unwrap();
    let near = Tick(37 * FRAME_TICKS + FRAME_TICKS / 4);
    project.add_chapter(timeline, near, None).unwrap();
    assert_eq!(built(&mut project, &[37]), (vec![37, 1, 21], 3));
}

/// M6.1117: two chapters in one GOP of MPEG-2 that goes on the disc as it is (set while the video was to be converted):
/// one of them takes the GOP beside it. The build refused the timeline.
#[test]
fn chapters_in_one_gop_of_mpeg2_are_both_on_the_disc() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = disccraft_test_support::TempDir::new("close-gops").unwrap();
    let video = dir.join("a.m2v");
    let made = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=720x480:rate=30000/1001")
        .args(["-frames:v", "60", "-c:v", "mpeg2video", "-g", "15"])
        .args(["-sc_threshold", "1000000000", "-b:v", "4M"])
        .args(["-maxrate", "6M", "-bufsize", "1835k", "-aspect", "4:3"])
        .arg(&video)
        .status();
    assert!(made.unwrap().success());
    let mut project = Project::default();
    let asset = project.add_asset(&video).unwrap();
    let _ = project.add_timeline(asset, None).unwrap();
    // Frame 30 is the nearest GOP of both.
    assert_eq!(built(&mut project, &[23, 25]), (vec![15, 15, 30], 3));
}
