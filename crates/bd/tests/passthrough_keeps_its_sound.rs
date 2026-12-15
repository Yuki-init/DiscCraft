//! M6.829 / M6.1165: the clips of an HD Blu-ray that go on it as they are stay with their sound and at their places. The
//! timeline counts frames of 29.97 a second, such a clip has pictures of 23.976: 43 of them are 53.75 frames, 54 on the
//! timeline, and 41 of them 51.25, 51 on the timeline. So every clip started 8 ms earlier, or later, than the timeline has
//! it for each one before it, a fifth of a second at the end of these. White clips with a tone and black ones without, in
//! turn: each starts at the picture nearest its place, with its tone and its chapter there. Where nothing may be encoded they
//! do not, and the tones and the chapters are at their clips. ffmpeg makes the clips and reads the disc (skipped without it).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use disccraft_bd::build_bdmv_with;
use disccraft_project::{
    AssetId, AudioClip, AudioTrack, BdVideo, BlurayTranscode, DiscKind, Link, Project,
};
use disccraft_test_support::{TempDir, ffmpeg, ffprobe};
use std::path::Path;
use std::process::Command;

/// How many clips there are.
const CLIPS: u32 = 24;
/// Seconds a picture is shown, and a frame of the timeline.
const PICTURE: f64 = 1001.0 / 24_000.0;
const FRAME: f64 = 1001.0 / 30_000.0;
/// Seconds by which the encoders of the sound blur where a tone starts or ends.
const BLURRED: f64 = 0.012;

/// What `program` writes with `args` about `file`.
fn read(program: &Path, before: &[&str], file: &Path, after: &[&str]) -> Vec<u8> {
    let output = Command::new(program)
        .args(["-v", "error"])
        .args(before)
        .arg("-i")
        .arg(file)
        .args(after)
        .output()
        .unwrap();
    assert!(output.status.success(), "{file:?}");
    output.stdout
}

/// When stream `stream` of `file` starts, in seconds.
fn starts_at(ffprobe: &Path, file: &Path, stream: &str) -> f64 {
    let args = ["-select_streams", stream, "-show_entries"];
    let shown = ["stream=start_time", "-of", "csv=p=0"];
    let text = read(ffprobe, &[&args[..], &shown[..]].concat(), file, &[]);
    let text = String::from_utf8_lossy(&text);
    text.lines()
        .find_map(|line| line.trim().trim_end_matches(',').parse().ok())
        .unwrap()
}

/// The chapters of the disc's one title, in seconds from its start: the marks of its play list (45 kHz).
fn chapters(list: &Path) -> Vec<f64> {
    let list = disccraft_bdmv::mpls::read_mpls(&std::fs::read(list).unwrap()).unwrap();
    let start = list.items[0].in_time;
    list.marks
        .iter()
        .map(|mark| f64::from(mark.time - start) / 45_000.0)
        .collect()
}

/// What is on a disc of a title of clips.
struct Read {
    /// Whether each picture of the title is a white one.
    white: Vec<bool>,
    /// The pictures with which another clip starts.
    joins: Vec<usize>,
    /// When the tone starts or ends (`true`: starts), in seconds from the first picture.
    turns: Vec<(f64, bool)>,
    chapters: Vec<f64>,
    /// The files of encoded pictures in the cache.
    encoded: usize,
}

impl Read {
    /// How far from the time `at` the tone of clip `clip` starts, or that of the one before it ends.
    fn tone_off(&self, clip: u32, at: f64) -> f64 {
        let starts = clip.is_multiple_of(2);
        self.turns
            .iter()
            .filter(|(_, now)| *now == starts)
            .map(|(time, _)| time - at)
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap()
    }
}

/// A Blu-ray of one title of [`CLIPS`] clips in turn, white and with a tone, or black and without, of `pictures` pictures each
/// (`frames` on the timeline) in groups of `group`, and what is on it; `changed` changes its project. `None` without ffmpeg.
fn disc(
    name: &str,
    (pictures, frames, group): (u32, u32, u32),
    changed: &dyn Fn(&mut Project, [AssetId; 2]),
) -> Option<Read> {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else {
        eprintln!("ffmpeg / ffprobe not found; skipping");
        return None;
    };
    let dir = TempDir::new(name).unwrap();
    let mut project = Project::default();
    project.settings.kind = DiscKind::BluRay;
    project.settings.capacity = disccraft_project::Capacity::Bd25;
    project.settings.bd_video = BdVideo::Hd720p23;
    let tone = "sine=frequency=1000:sample_rate=48000";
    let silence = "anullsrc=sample_rate=48000:channel_layout=mono";
    let files = [("white", tone), ("black", silence)].map(|(color, sound)| {
        let video = dir.path().join(format!("{color}.mp4"));
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("color={color}:size=1280x720:rate=24000/1001"))
            .args(["-f", "lavfi", "-i", sound])
            .args(["-frames:v", &pictures.to_string()])
            .args(["-t", &format!("{:.6}", f64::from(pictures) * PICTURE)])
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-profile:v", "high", "-level", "4.1", "-pix_fmt", "yuv420p"])
            .args(["-b:v", "2M", "-x264-params"])
            .arg(format!(
                "bframes=2:keyint={group}:min-keyint={group}:scenecut=0:aud=1:vbv-maxrate=15000:vbv-bufsize=15000"
            ))
            .args(["-c:a", "aac", "-b:a", "128k"])
            .arg(&video)
            .status();
        assert!(made.is_ok_and(|status| status.success()));
        project.add_asset(&video).unwrap()
    });
    let timeline = project
        .add_timeline(files[0], Some("Clips".to_string()))
        .unwrap();
    let rate = project.settings.frame_rate();
    for clip in 1..CLIPS {
        let join = rate.tick_of(i64::from(clip * frames));
        let _ = project
            .append_timeline_video(timeline, files[clip as usize % 2], join)
            .unwrap();
    }
    // Each clip's own sound below it.
    project.timeline_mut(timeline).unwrap().audio = vec![AudioTrack {
        asset: files[0],
        language: String::new(),
        stream: 0,
        start: 0,
        trim_start: 0,
        trim_end: None,
        more: (1..CLIPS)
            .map(|clip| AudioClip {
                asset: files[clip as usize % 2],
                start: clip * frames,
                trim_start: 0,
                trim_end: None,
            })
            .collect(),
    }];
    project.settings.first_play = Link::Timeline {
        id: timeline,
        chapter: 0,
    };
    changed(&mut project, files);
    let (out, cache) = (dir.path().join("bd"), dir.path().join("cache"));
    build_bdmv_with(&project, &out, &cache, &mut |_, _| {}).unwrap();
    let encoded = std::fs::read_dir(&cache)
        .unwrap()
        .filter_map(Result::ok)
        .map(|file| file.file_name().to_string_lossy().into_owned())
        .filter(|file| file.starts_with("hd-") && file.ends_with(".h264"))
        .count();

    let stream = out.join("BDMV/STREAM/00001.m2ts");
    let small = ["-map", "0:v:0", "-vf", "scale=2:2", "-pix_fmt", "yuv420p"];
    let raw = ["-f", "rawvideo", "-"];
    let white: Vec<bool> = read(&ffmpeg, &[], &stream, &[&small[..], &raw[..]].concat())
        .chunks(6)
        .map(|picture| picture[0] > 128)
        .collect();
    let joins: Vec<usize> = (1..white.len())
        .filter(|at| white[*at] != white[*at - 1])
        .collect();
    assert_eq!(joins.len() + 1, CLIPS as usize, "{joins:?}");
    let mono = ["-map", "0:a:0", "-ac", "1", "-ar", "48000"];
    let sound = read(
        &ffmpeg,
        &[],
        &stream,
        &[&mono[..], &["-f", "s16le", "-"]].concat(),
    );
    // Whether the tone is heard, millisecond by millisecond.
    let heard: Vec<bool> = sound
        .chunks(96)
        .map(|ms| {
            let samples = ms.as_chunks::<2>().0;
            samples
                .iter()
                .any(|sample| i16::from_le_bytes(*sample).unsigned_abs() > 800)
        })
        .collect();
    let ahead = starts_at(&ffprobe, &stream, "a:0") - starts_at(&ffprobe, &stream, "v:0");
    // Where the tone starts, and where it ends for good (its zero crossings are shorter than that).
    let turns: Vec<(f64, bool)> = (5..heard.len().saturating_sub(5))
        .filter_map(|at| {
            let (before, after) = (&heard[at - 5..at], &heard[at..at + 5]);
            let now = heard[at] && !before.contains(&true);
            let gone = heard[at - 1] && !after.contains(&true);
            (now || gone).then(|| (at as f64 / 1000.0 + ahead, now))
        })
        .collect();
    let chapters = chapters(&out.join("BDMV/PLAYLIST/00001.mpls"));
    assert_eq!(chapters.len(), CLIPS as usize, "{chapters:?}");
    Some(Read {
        white,
        joins,
        turns,
        chapters,
        encoded,
    })
}

/// Each clip's chapter is at its first picture.
fn chapters_are_at_their_clips(read: &Read) {
    for (clip, (join, chapter)) in read.joins.iter().zip(&read.chapters[1..]).enumerate() {
        let at = *join as f64 * PICTURE;
        assert!(
            (chapter - at).abs() < 0.001,
            "clip {}: {chapter} not {at}",
            clip + 1
        );
    }
}

/// M6.829: nothing is encoded, so the clips have the pictures they have, and what goes with them is where they are.
#[test]
fn each_clips_sound_is_heard_while_it_is_seen() {
    const PICTURES: u32 = 43;
    let source_only =
        |project: &mut Project, _: [AssetId; 2]| project.settings.bd_source_video_only = true;
    let Some(read) = disc(
        "passthrough-keeps-its-sound",
        (PICTURES, 54, 24),
        &source_only,
    ) else {
        return;
    };
    assert_eq!(
        read.encoded, 0,
        "the clips were to go on the disc as they are"
    );
    assert_eq!(read.white.len(), (CLIPS * PICTURES) as usize);
    for (clip, join) in (1..CLIPS).zip(&read.joins) {
        assert_eq!(*join, (clip * PICTURES) as usize);
        // To the frame of 29.97 nearest the picture, and what the encoder blurs.
        let off = read.tone_off(clip, f64::from(clip * PICTURES) * PICTURE);
        assert!(off.abs() < 0.024, "clip {clip}: {off:.3} s off");
    }
    chapters_are_at_their_clips(&read);
}

/// M6.1165: clips that go on the disc as they are, a little shorter or longer than their places on the timeline, start at the
/// pictures nearest to those however many come before them: some have a picture more, or their last one left out. So the
/// sound is where the timeline has it, and the title as long as that.
#[test]
fn every_clip_starts_where_the_timeline_has_it() {
    // With a picture more; without the last one, which is decoded last; without one that is not, the last group encoded; and
    // the same of a clip that is one group, which is encoded.
    for (pictures, frames, group, encodes) in [
        (43, 54, 24, true),
        (41, 51, 24, false),
        (45, 56, 24, true),
        (45, 56, 48, true),
    ] {
        let name = format!("passthrough-at-its-place-{pictures}-{group}");
        let Some(read) = disc(&name, (pictures, frames, group), &|_, _| {}) else {
            return;
        };
        at_their_places(&read, frames);
        // A fifth of a picture a clip: one in five is changed.
        let longer = read.joins.windows(2).map(|joins| joins[1] - joins[0]);
        let changed = longer.filter(|long| *long != pictures as usize).count();
        assert!((4..=5).contains(&changed), "{changed} clips changed");
        assert_eq!(read.encoded > 0, encodes, "{} encoded", read.encoded);
    }
}

/// The clips of `read` start at the pictures nearest their places, every `frames` of the timeline, with their tones and
/// chapters, and the title is as long as the timeline.
fn at_their_places(read: &Read, frames: u32) {
    for (clip, join) in (1..CLIPS).zip(&read.joins) {
        let place = f64::from(clip * frames) * FRAME;
        let picture = *join as f64 * PICTURE;
        assert!(
            (picture - place).abs() <= PICTURE / 2.0 + 0.000_1,
            "clip {clip} at {picture:.4}, not {place:.4}"
        );
        let off = read.tone_off(clip, place);
        assert!(off.abs() < BLURRED, "clip {clip}: {off:.3} s off");
    }
    chapters_are_at_their_clips(read);
    let (long, wanted) = (
        read.white.len() as f64 * PICTURE,
        f64::from(CLIPS * frames) * FRAME,
    );
    assert!(
        (long - wanted).abs() <= PICTURE,
        "{long:.4} not {wanted:.4}"
    );
}

/// M6.1165: when clips go on the disc as they are and nothing may be encoded for them, those between them that are encoded
/// all the same make up for what they are too long: one starts with the picture that is due then, and ends at its own place.
#[test]
fn encoded_clips_make_up_for_those_before_them() {
    // (The last of them cannot be left out: the one shown before it is decoded after it.)
    const PICTURES: u32 = 45;
    const FRAMES: u32 = 56;
    let changed = |project: &mut Project, [_, black]: [AssetId; 2]| {
        project.settings.bd_source_video_only = true;
        let asset = project.assets.get_mut(&black).unwrap();
        asset.bluray_transcode = Some(BlurayTranscode {
            kbps: 4_000,
            max_kbps: 8_000,
            preset: String::new(),
            quality: 5,
            mode: Default::default(),
        });
    };
    let Some(read) = disc("passthrough-made-up-for", (PICTURES, FRAMES, 24), &changed) else {
        return;
    };
    let mut late = 0;
    for (clip, join) in (1..CLIPS).zip(&read.joins) {
        let place = f64::from(clip * FRAMES) * FRAME;
        let off = *join as f64 - place / PICTURE;
        // A clip of 45 pictures takes the place of 44.8.
        late += usize::from(off > 0.51);
        let white = clip.is_multiple_of(2);
        assert!((-0.51..0.71).contains(&off), "clip {clip}: {off:.2}");
        assert!(!white || off < 0.51, "clip {clip}: {off:.2}");
        let off = read.tone_off(clip, place);
        assert!(off.abs() < BLURRED, "clip {clip}: {off:.3} s off");
    }
    assert!(late > 0, "{:?}", read.joins);
    chapters_are_at_their_clips(&read);
    let (long, wanted) = (read.white.len() as f64, f64::from(CLIPS * FRAMES) * 0.8);
    assert!((long - wanted).abs() <= 1.0, "{long} not {wanted}");
}
