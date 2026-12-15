//! M6.813: H.264 in a Matroska file, and in an MP4 that counts in milliseconds, made for a DVD: where 30 frames a second
//! drift past the disc's 29.97 one picture is left out (a stutter of half a second there before), and a file whose
//! pictures start a frame and a bit after its sound has every picture once (two of three were left out or shown twice).
//! M6.955: and where each field has the picture at its own time, it is at most the millisecond early that all of them may
//! be. ffmpeg makes the files; skipped without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;
use std::process::Command;

use disccraft_test_support::{TempDir, ffmpeg, ffprobe};
use disccraft_transcode::hd::{HdCodec, HdOptions, transcode_h264_range};
use disccraft_transcode::{
    FrameReader, RateMode, Rendering, Standard, TranscodeOptions, is_paced_by_fields,
    mp4_film_is_in_fields, times_are_rounded, transcode,
};
use filmcraft_time::Tick;

const NTSC: (u32, u32) = (30_000, 1001);
const FILM: (u32, u32) = (24_000, 1001);
const PAL: (u32, u32) = (25, 1);
const TICKS_PER_SECOND: i64 = 254_016_000_000;

/// How bright picture `index` is.
fn level(index: usize) -> u8 {
    u8::try_from(40 + index % 8 * 25).unwrap()
}

/// `out`: four seconds of pictures, each of one [`level`], `rate` a second, `late` seconds after the start of the sound.
fn make(ffmpeg: &Path, out: &Path, rate: &str, late: &str) {
    make_long(ffmpeg, out, (rate, 4), late);
}

/// [`make`], of `seconds`.
fn make_long(ffmpeg: &Path, out: &Path, (rate, seconds): (&str, u32), late: &str) {
    let pictures = out.with_extension("pictures.mkv");
    let sound = out.with_extension("sound.wav");
    for (file, args) in [
        (
            &pictures,
            format!(
                "-f lavfi -i nullsrc=s=320x180:r={rate}:d={seconds},format=yuv420p,geq=lum='40+25*mod(N\\,8)':cb=128:cr=128 \
                 -c:v libx264 -preset ultrafast -qp 10 -bf 2"
            ),
        ),
        (
            &sound,
            format!("-f lavfi -i sine=frequency=440:sample_rate=48000:duration={seconds}"),
        ),
    ] {
        let made = Command::new(ffmpeg)
            .args(["-v", "error", "-y"])
            .args(args.split_whitespace())
            .arg(file)
            .status()
            .unwrap();
        assert!(made.success(), "{}", file.display());
    }
    let made = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-itsoffset", late, "-i"])
        .arg(&pictures)
        .arg("-i")
        .arg(&sound)
        .args("-map 0:v -map 1:a -c:v copy -c:a ac3 -video_track_timescale 1000".split(' '))
        .arg(out)
        .status()
        .unwrap();
    assert!(made.success(), "{}", out.display());
}

/// Which picture (modulo eight) is as bright as `found`.
fn shown(found: u8) -> usize {
    // Studio levels made 0 to 255.
    let full = |index: usize| (f64::from(level(index)) - 16.0) * 255.0 / 219.0;
    (0..8)
        .min_by(|one, other| {
            let off = |index: usize| (full(index) - f64::from(found)).abs();
            off(*one).total_cmp(&off(*other))
        })
        .unwrap()
}

/// When `input`'s pictures are shown, in seconds from the file's start, as ffprobe (an outside oracle) reads them.
fn times(ffprobe: &Path, input: &Path) -> Vec<f64> {
    let read = Command::new(ffprobe)
        .args("-v error -select_streams v:0 -show_entries frame=pts_time -of csv=p=0".split(' '))
        .arg(input)
        .output()
        .unwrap();
    String::from_utf8(read.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.trim_end_matches(',').parse().ok())
        .collect()
}

/// Every one of `fields` (its number, the picture it shows modulo eight) of a disc of `rate` frames a second shows the
/// picture of `times` at its time, picture 0 being `first`: at most 1.5 ms before it starts (a millisecond, and half of
/// one that the file's times are rounded by), and never after it is over.
fn none_is_early(
    name: &str,
    fields: &[(usize, usize)],
    rate: (u32, u32),
    (times, first): (&[f64], usize),
) {
    for (field, found) in fields {
        let time = *field as f64 * f64::from(rate.1) / (2.0 * f64::from(rate.0));
        let around = times.partition_point(|start| *start <= time);
        // The one shown then, the one before or the one after.
        let picture = (around.saturating_sub(2)..around + 1)
            .find(|picture| (picture + first) % 8 == *found)
            .unwrap_or_else(|| panic!("{name}, field {field}: another picture, {found}"));
        let early = times[picture] - time;
        let over = time - times[picture + 1];
        assert!(
            early <= 0.0015 && over <= 0.0005,
            "{name}, field {field} at {time:.4} s: picture {picture}, {:.2} ms early",
            early * 1000.0
        );
    }
}

/// The steps between the pictures 3 to 100 of the DVD made of `input` (modulo eight).
fn steps(input: &Path) -> Vec<usize> {
    let (video, sound) = (input.with_extension("m2v"), input.with_extension("wav"));
    let options = TranscodeOptions {
        quality: 1,
        mode: RateMode::Vbr,
        ..TranscodeOptions::default()
    };
    let _ = transcode(input, &video, &sound, &options, &mut |_| {}).unwrap();
    let reader = FrameReader::open(&video).unwrap();
    let pictures: Vec<usize> = (3..100)
        .map(|frame| {
            let seconds = (f64::from(frame) + 0.5) * 1001.0 / 30_000.0;
            let (_, _, rgb) = reader.frame(seconds).unwrap();
            shown(rgb[(240 * 720 + 360) * 3])
        })
        .collect();
    pictures
        .windows(2)
        .map(|pair| (pair[1] + 8 - pair[0]) % 8)
        .collect()
}

#[test]
fn pictures_with_rounded_times_go_on_a_disc_one_after_the_other() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("rounded-times").unwrap();
    for extension in ["mkv", "mp4"] {
        let drift = dir.path().join(format!("drift.{extension}"));
        make(&ffmpeg, &drift, "30", "0.036");
        assert!(times_are_rounded(&drift, NTSC), "{extension}");
        let found = steps(&drift);
        let other: Vec<usize> = found.iter().copied().filter(|step| *step != 1).collect();
        assert_eq!(other, [2], "{extension}: {found:?}");

        let edge = dir.path().join(format!("edge.{extension}"));
        make(&ffmpeg, &edge, "30000/1001", "0.034");
        assert!(times_are_rounded(&edge, NTSC), "{extension}");
        assert_eq!(steps(&edge), [1; 96], "{extension}");

        let usual = dir.path().join(format!("usual.{extension}"));
        make(&ffmpeg, &usual, "30000/1001", "0");
        assert!(!times_are_rounded(&usual, NTSC), "{extension}");
    }
}

/// M6.1109: a telephone's MP4 and its copy in a Matroska file: every picture up to 10 ms from where it would be evenly. Each is
/// shown once, where 29.97 a second go on a disc of as many (one in four was left out), and one is left out where 30 do.
#[test]
fn pictures_with_wavering_times_go_on_a_disc_one_after_the_other() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("wavering-times").unwrap();
    for (name, rate, length, others) in [
        ("ntsc", "30000/1001", 3003, &[][..]),
        // (Its pictures are 3 ms late: they pass the disc's times in the second second.)
        ("thirty", "30", 3000, &[2]),
    ] {
        let late = if others.is_empty() { 0 } else { 270 };
        let made = dir.join(format!("{name}.mp4"));
        let pictures = format!(
            "nullsrc=s=320x180:r={rate}:d=4,format=yuv420p,geq=lum='40+25*mod(N\\,8)':cb=128:cr=128,settb=1/90000,\
             setpts='N*{length}+if(N\\,{late}+900*sin(N*1.7)\\,0)'"
        );
        let status = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &pictures])
            .args("-f lavfi -i sine=frequency=440:sample_rate=48000:duration=4".split(' '))
            .args(
                "-fps_mode passthrough -enc_time_base 1/90000 -video_track_timescale 90000"
                    .split(' '),
            )
            .args("-c:v libx264 -preset ultrafast -qp 10 -bf 0 -c:a ac3".split(' '))
            .arg(&made)
            .status()
            .unwrap();
        assert!(status.success(), "{name}");
        let copied = dir.join(format!("{name}.mkv"));
        let status = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-i"])
            .arg(&made)
            .args(["-c", "copy"])
            .arg(&copied)
            .status()
            .unwrap();
        assert!(status.success(), "{name}");
        for input in [&made, &copied] {
            assert!(times_are_rounded(input, NTSC), "{}", input.display());
            let found = steps(input);
            let other: Vec<usize> = found.iter().copied().filter(|step| *step != 1).collect();
            assert_eq!(other, others, "{}: {found:?}", input.display());
        }
    }
}

/// M6.955: the fields of 24 pictures a second from a Matroska file on an NTSC disc, and of a file cut out of one on a PAL
/// disc, are not more than a millisecond early (and half of one of rounding). What such a file's own times are allowed was
/// added to what each field is, and pictures were shown up to 2.3 ms before their time.
#[test]
fn a_fields_picture_is_allowed_one_millisecond() {
    let (Some(ffmpeg), Some(ffprobe)) = (ffmpeg(), ffprobe()) else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("fields-of-rounded-times").unwrap();
    let film = dir.join("film.mkv");
    make_long(&ffmpeg, &film, ("24", 8), "0");
    assert!(times_are_rounded(&film, NTSC) && is_paced_by_fields(&film, NTSC));
    let whole = dir.join("whole.mkv");
    make(&ffmpeg, &whole, "30000/1001", "0");
    let cut = dir.join("cut.mp4");
    let made = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-ss", "1.034", "-i"])
        .arg(&whole)
        .args(["-c", "copy"])
        .arg(&cut)
        .status()
        .unwrap();
    assert!(made.success() && is_paced_by_fields(&cut, PAL));
    for (input, standard, rate, first, fields) in [
        // A picture starts a millisecond or two after a field from field 380 on (6.3 s).
        (&film, Standard::Ntsc, NTSC, 0, 360..460),
        (&cut, Standard::Pal, PAL, 31, 4..130),
    ] {
        let name = input.file_name().unwrap().to_string_lossy();
        let times = times(&ffprobe, input);
        let at = (times.as_slice(), first);
        let fps = f64::from(rate.0) / f64::from(rate.1);
        // As the Project Preview shows them, and on the disc.
        let reader = FrameReader::open(input).unwrap().at_disc_fps(fps);
        let preview: Vec<(usize, usize)> = fields
            .clone()
            .map(|field| {
                let index = i64::try_from(field).unwrap();
                let (_, _, rgb) = reader.disc_field(index, (fps, true), (320, 180)).unwrap();
                (field, shown(rgb[(90 * 320 + 160) * 3]))
            })
            .collect();
        none_is_early(&format!("{name}, the preview"), &preview, rate, at);
        let (video, sound) = (input.with_extension("m2v"), input.with_extension("wav"));
        let options = TranscodeOptions {
            standard,
            quality: 1,
            mode: RateMode::Vbr,
            ..TranscodeOptions::default()
        };
        let _ = transcode(input, &video, &sound, &options, &mut |_| {}).unwrap();
        let disc = FrameReader::open(&video).unwrap();
        let disc: Vec<(usize, usize)> = fields
            .map(|field| {
                let seconds = (field / 2) as f64 / fps + 0.25 / fps;
                let top = field % 2 == 0;
                let (_, _, rgb) = disc.field_sized(seconds, 320, 180, top).unwrap();
                (field, shown(rgb[(90 * 320 + 160) * 3]))
            })
            .collect();
        none_is_early(&format!("{name}, the disc"), &disc, rate, at);
    }
}

/// M6.838: an MP4 cut without converting, its edit a little before a picture (a time asked for in milliseconds), starts
/// with that picture, in the app and on the disc, and one copied out of a Matroska file (its times rounded) does so when
/// it is cut on a picture. The last picture before the cut, of another scene, was there for a frame.
#[test]
fn a_file_cut_just_before_a_picture_starts_with_it() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("cut-start").unwrap();
    let copy = |input: &Path, from: &str, out: &Path| {
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-ss", from, "-i"])
            .arg(input)
            .args(["-c", "copy"])
            .arg(out)
            .status()
            .unwrap();
        assert!(made.success(), "{}", out.display());
    };
    let whole = dir.join("whole.mkv");
    make(&ffmpeg, &whole, "30000/1001", "0");
    let exact = dir.join("exact.mp4");
    let made = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-r", "30000/1001", "-i"])
        .arg(&whole)
        .args(
            "-map 0:v -c:v libx264 -preset ultrafast -qp 10 -bf 2 -video_track_timescale 30000"
                .split(' '),
        )
        .arg(&exact)
        .status()
        .unwrap();
    assert!(made.success());
    // Picture 31 starts at 1.034367 s, 1.034 s in the Matroska file.
    for (input, from, name) in [
        (&exact, "1.033", "early.mp4"),
        (&whole, "1.034", "rounded.mp4"),
    ] {
        let cut = dir.join(name);
        copy(input, from, &cut);
        let source = FrameReader::open(&cut).unwrap();
        let (width, height, rgb) = source.frame(0.0).unwrap();
        let middle = (height / 2 * width + width / 2) * 3;
        let found = rgb[usize::try_from(middle).unwrap()];
        let shown = (f64::from(level(31)) - 16.0) * 255.0 / 219.0;
        assert!(
            (shown - f64::from(found)).abs() < 8.0,
            "{name}: {shown} {found}"
        );
        assert!(disccraft_transcode::started_before_its_cut(&cut), "{name}");
        let steps = steps(&cut);
        // (It is 2.97 seconds long.)
        assert!(
            steps[..80].iter().all(|step| *step == 1),
            "{name}: {steps:?}"
        );
    }
    assert!(!disccraft_transcode::started_before_its_cut(&exact));
    assert!(!disccraft_transcode::started_before_its_cut(&whole));
}

/// The steps between the first 40 pictures (modulo eight) of the 720p title of film's rate made of `input` from `from` on.
fn film_steps(input: &Path, from: Tick) -> Vec<usize> {
    let video = input.with_extension(format!("{}.m2v", from.0));
    let index = video.with_extension("idx");
    let options = HdOptions {
        width: 1280,
        height: 720,
        fps_num: 24_000,
        fps_den: 1001,
        target_kbps: 20_000,
        max_kbps: 25_000,
        codec: HdCodec::Mpeg2,
        quality: 3,
        rendering: Rendering::default(),
        mode: RateMode::Vbr,
        interlaced: false,
        wide: false,
    };
    let range = (from, Some(Tick(from.0 + 2 * TICKS_PER_SECOND)));
    transcode_h264_range(input, (&video, &index), &options, range, None, &mut |_| {}).unwrap();
    let reader = FrameReader::open(&video).unwrap();
    let pictures: Vec<usize> = (0..40)
        .map(|frame| {
            let seconds = (f64::from(frame) + 0.5) * 1001.0 / 24_000.0;
            let (width, height, rgb) = reader.frame(seconds).unwrap();
            let middle = (height / 2 * width + width / 2) * 3;
            shown(rgb[usize::try_from(middle).unwrap()])
        })
        .collect();
    pictures
        .windows(2)
        .map(|pair| (pair[1] + 8 - pair[0]) % 8)
        .collect()
}

/// M6.1195: film in an MP4 file whose pictures are timed for two and three fields of 59.94 in turn (its times counted in
/// 60000ths of a second, or in milliseconds), on a Blu-ray of film's rate: each of its pictures once, one after the other,
/// from whatever frame of the project (29.97 a second) a clip starts on. Where that fell between the times of one of the
/// film's pictures and the file's, every second one was shown twice and the next one left out, all along.
#[test]
fn film_timed_in_fields_goes_on_a_film_disc_a_picture_at_a_time() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("film-in-fields").unwrap();
    // (Twelve seconds, as long as the file it was found with: the media reader counts the pictures of some files evenly, by
    // the rate it takes them for, and those were shown right.)
    for timescale in ["60000", "1000"] {
        let film = dir.join(format!("film-{timescale}.mp4"));
        let made = Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(
                "nullsrc=s=320x180:r=24000/1001:d=12,format=yuv420p,geq=lum='40+25*mod(N\\,8)':cb=128:cr=128,\
                 settb=1/60000,setpts=floor(N*5/2)*1001",
            )
            .args("-c:v libx264 -preset ultrafast -qp 10 -bf 2 -fps_mode passthrough".split(' '))
            .args(["-enc_time_base", "1/60000", "-video_track_timescale", timescale])
            .arg(&film)
            .status()
            .unwrap();
        assert!(made.success(), "{timescale}");
        assert!(mp4_film_is_in_fields(&film, FILM), "{timescale}");
        assert!(!mp4_film_is_in_fields(&film, NTSC), "{timescale}");
        for frame in [0, 13, 46] {
            let from = Tick(frame * TICKS_PER_SECOND * 1001 / 30_000);
            let steps = film_steps(&film, from);
            assert_eq!(steps, [1; 39], "{timescale}, from frame {frame}");
        }
    }
    // Film at its own rate, and in pictures of 59.94 each shown again (M6.1148), are not such.
    let even = dir.join("even.mp4");
    make(&ffmpeg, &even, "24000/1001", "0");
    assert!(!mp4_film_is_in_fields(&even, FILM));
}
