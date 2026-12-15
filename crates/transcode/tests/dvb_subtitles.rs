//! M6.1125: the DVB subtitles of a television recording are taken out as a Blu-ray's pictures, at their times, places and
//! colours. ffmpeg writes the recording (its own writer of these subtitles) and shows both: what it reads itself from the
//! recording and what DiscCraft took out of it, over the same video. Skipped without it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::Path;
use std::process::Command;

use disccraft_pgs::{Subtitle, rgba_to_entry};
use disccraft_test_support::{TempDir, ffmpeg};
use disccraft_transcode::{EmbeddedFormat, embedded_subtitles, extract_embedded_subtitle};

const SECOND: u64 = 90_000;

/// A `.sup` with three subtitles in a frame of `width` x `height`: white and half-seen red letters (stripes) at the
/// bottom, the second from `second` (in tenths of a second; the first ends at 22), the third after a while at the top.
fn sup((width, height): (u16, u16), second: u64) -> Vec<u8> {
    let colours = [
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        [0, 0, 0, 255],
        [200, 30, 30, 128],
    ];
    let palette: Vec<_> = (0u8..)
        .zip(colours)
        .map(|(id, colour)| rgba_to_entry(id, colour, height))
        .collect();
    let subtitle = |from: u64, to: u64, y: u16, (w, h): (u16, u16)| Subtitle {
        start: from * SECOND / 10,
        end: to * SECOND / 10,
        x: (width - w) / 2,
        y,
        width: w,
        height: h,
        pixels: (0..h)
            .flat_map(|line| (0..w).map(move |x| (((x / 7 + line / 5) % 3) + 1) as u8))
            .collect(),
        palette: palette.clone(),
        forced: false,
    };
    let subtitles = [
        subtitle(12, 22, height - 100, (300, 40)),
        subtitle(second, 31, height - 90, (200, 30)),
        subtitle(42, 48, 50, (120, 20)),
    ];
    let segments = disccraft_pgs::encode_subtitles(&subtitles, width, height).unwrap();
    disccraft_pgs::to_sup(&segments)
}

fn run(ffmpeg: &Path, dir: &TempDir, args: &str) -> Vec<u8> {
    let done = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args.split(' '))
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{args}: {said}");
    done.stdout
}

/// Grey pictures of a quarter of the size, two each second, of `inputs` with subtitles over the video as `overlay` says.
/// The times are those of the files.
fn shown(
    ffmpeg: &Path,
    dir: &TempDir,
    inputs: &str,
    overlay: &str,
    size: (u16, u16),
) -> Vec<Vec<u8>> {
    let (width, height) = (size.0 / 4, size.1 / 4);
    let scale = format!("scale={width}:{height}:flags=area,format=gray");
    let args = format!("-copyts {inputs} -filter_complex {overlay},fps=2,{scale} -f rawvideo -");
    let bytes = run(ffmpeg, dir, &args);
    let frame = usize::from(width) * usize::from(height);
    bytes.chunks(frame).map(<[u8]>::to_vec).collect()
}

#[test]
fn dvb_subtitles_look_as_ffmpeg_shows_them() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    for (width, height) in [(720, 576), (1920, 1080)] {
        let dir = TempDir::new("dvb-subtitles").unwrap();
        std::fs::write(dir.join("a.sup"), sup((width, height), 22)).unwrap();
        // (Without that option ffmpeg gives each subtitle an end of 49 days, which the stream's clock cannot hold.)
        let subtitles = "-fix_sub_duration -i a.sup";
        let colour = format!("color=c=0x406080:s={width}x{height}:r=25:d=6");
        let video = format!("-f lavfi -i {colour} {subtitles}");
        let coding = "-map 0 -map 1 -map 1 -c:v mpeg2video -q:v 4 -g 12 -c:s dvbsub";
        let languages = "-metadata:s:s:0 language=fra -metadata:s:s:1 language=deu";
        let args = format!("{video} {coding} {languages} -t 6 a.ts");
        run(&ffmpeg, &dir, &format!("-copyts {args}"));
        let recording = dir.join("a.ts");
        let found = embedded_subtitles(&recording);
        let found: Vec<_> = found
            .iter()
            .map(|track| (track.stream, track.format, track.language.as_deref()))
            .collect();
        assert_eq!(
            found,
            [
                (0, EmbeddedFormat::Pgs, Some("fra")),
                (1, EmbeddedFormat::Pgs, Some("deu"))
            ]
        );
        assert_eq!(disccraft_transcode::unusable_subtitles(&recording), []);
        let taken = extract_embedded_subtitle(&recording, 1, dir.path()).unwrap();
        assert_eq!(taken.file_name().unwrap(), "a.2.deu.sup");
        // (ffmpeg gives neither the colours of such a subtitle nor its frame but by showing it.)
        let size = (width, height);
        let over = "overlay=eof_action=pass";
        let itself = format!("[0:v][0:s:1]{over},setpts=PTS-STARTPTS");
        let theirs = shown(&ffmpeg, &dir, "-i a.ts", &itself, size);
        // (Its times count from the video's start.)
        let with_ours = format!("[0:v]setpts=PTS-STARTPTS[v];[v][1:s]{over}");
        let ours = shown(&ffmpeg, &dir, "-i a.ts -i a.2.deu.sup", &with_ours, size);
        assert_eq!((theirs.len(), ours.len()), (12, 12));
        let mut with_subtitles = 0;
        for (at, (theirs, ours)) in theirs.iter().zip(&ours).enumerate() {
            let most = theirs.iter().zip(ours).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(most <= Some(6), "{width}: picture {at}: {most:?}");
            let (darkest, lightest) = (theirs.iter().min(), theirs.iter().max());
            with_subtitles += usize::from(lightest.unwrap() - darkest.unwrap() > 50);
        }
        assert_eq!(with_subtitles, 6, "{width}");
    }
}

/// The times and the segments of a `.sup`.
fn segments(file: &Path) -> Vec<(i64, Vec<u8>)> {
    let bytes = std::fs::read(file).unwrap();
    let mut segments = Vec::new();
    let mut rest = bytes.as_slice();
    while let Some((head, behind)) = rest.split_first_chunk::<13>() {
        let time = u32::from_be_bytes([head[2], head[3], head[4], head[5]]);
        let (body, behind) = behind.split_at(usize::from(u16::from_be_bytes([head[11], head[12]])));
        segments.push((i64::from(time), [&head[10..], body].concat()));
        rest = behind;
    }
    segments
}

/// M6.1129: a recording that was put into a Matroska file as it is has the same subtitles.
#[test]
fn dvb_subtitles_of_a_matroska_file_are_the_same() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("dvb-subtitles-mkv").unwrap();
    // (Between two that touch, the stream has nothing for a moment shorter than a Matroska file's times are told.)
    std::fs::write(dir.join("a.sup"), sup((720, 576), 24)).unwrap();
    let inputs = "-f lavfi -i testsrc2=s=720x576:r=25:d=6 -fix_sub_duration -i a.sup";
    let coding = "-c:v mpeg2video -g 12 -c:s dvbsub -metadata:s:s:0 language=fra";
    run(
        &ffmpeg,
        &dir,
        &format!("-copyts {inputs} {coding} -t 6 a.ts"),
    );
    run(&ffmpeg, &dir, "-i a.ts -map 0 -c copy a.mkv");
    let [of_recording, of_matroska] = ["a.ts", "a.mkv"].map(|name| {
        let path = dir.join(name);
        let found = embedded_subtitles(&path);
        assert_eq!(found.len(), 1, "{name}");
        let track = (found[0].format, found[0].language.as_deref());
        assert_eq!(track, (EmbeddedFormat::Pgs, Some("fra")), "{name}");
        assert_eq!(disccraft_transcode::unusable_subtitles(&path), [], "{name}");
        let folder = dir.join(format!("of {name}"));
        segments(&extract_embedded_subtitle(&path, 0, &folder).unwrap())
    });
    assert!(of_recording.len() > 10);
    assert_eq!(of_recording.len(), of_matroska.len());
    for (one, other) in of_recording.iter().zip(&of_matroska) {
        // (Its times are whole milliseconds.)
        assert!(one.0.abs_diff(other.0) <= 180, "{} {}", one.0, other.0);
        assert!(one.1 == other.1);
    }
}
