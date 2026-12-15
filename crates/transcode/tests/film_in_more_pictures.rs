//! M6.1148: film in a file of more pictures a second (24p or 25p in 59.94p) on a disc of film's rate: its pictures one after
//! the other, none twice next to one that is left out. A white bar moves 16 pixels a film picture through 1280 x 720 at
//! 59.94 pictures a second (coded by DiscCraft's own MPEG-2 encoder, so the test needs no other tool), and the pictures of
//! the title, of a menu's background and of a PAL DVD's fields are told by it. M6.1154: and film in the fields of 1080i 59.94.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::{Path, PathBuf};

use disccraft_test_support::TempDir;
use disccraft_transcode::hd::{H264Frames, HdCodec, HdOptions, transcode_h264};
use disccraft_transcode::{
    FrameReader, MenuVideo, RateMode, Rendering, Standard, TranscodeOptions,
    has_film_in_more_pictures, transcode,
};

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;
const FRAMES: usize = 170;
const FAST: (u32, u32) = (60_000, 1001);
const FILM: (u32, u32) = (24_000, 1001);
const PAL: (u32, u32) = (25, 1);
const VIDEO: (u32, u32) = (30_000, 1001);

fn hd(fps: (u32, u32)) -> HdOptions {
    HdOptions {
        width: 1280,
        height: 720,
        fps_num: fps.0,
        fps_den: fps.1,
        target_kbps: 20_000,
        max_kbps: 25_000,
        codec: HdCodec::Mpeg2,
        quality: 3,
        rendering: Rendering::default(),
        mode: RateMode::Vbr,
        interlaced: false,
        wide: false,
    }
}

/// Footage of 59.94 pictures a second, number `n` of them showing the film's picture `film(n)`.
fn footage(dir: &Path, name: &str, film: fn(usize) -> usize) -> PathBuf {
    let mut stream = H264Frames::new(&hd(FAST)).unwrap();
    for index in 0..FRAMES {
        let mut rgb = vec![16_u8; WIDTH * HEIGHT * 3];
        let bar = 24 + film(index) * 16 % 1200;
        for row in rgb.as_chunks_mut::<{ WIDTH * 3 }>().0 {
            row[bar * 3..(bar + 16) * 3].fill(235);
        }
        stream.push_rgb(&rgb).unwrap();
    }
    let path = dir.join(format!("{name}.m2v"));
    std::fs::write(&path, stream.finish().unwrap().0).unwrap();
    path
}

/// 1920 x 1080 footage of 59.94 fields a second, the top one first, number `n` of them showing the film's picture `film(n)`.
fn in_fields(dir: &Path, name: &str, film: fn(usize) -> usize) -> PathBuf {
    const STRIDE: usize = 1920 * 3;
    let options = HdOptions {
        width: 1920,
        height: 1080,
        ..hd(VIDEO)
    };
    let mut stream = H264Frames::of_fields(&options, Some(true)).unwrap();
    for frame in 0..FRAMES / 2 {
        let mut rgb = vec![16_u8; STRIDE * 1080];
        for (line, row) in rgb.as_chunks_mut::<STRIDE>().0.iter_mut().enumerate() {
            let bar = (24 + film(2 * frame + line % 2) * 16 % 1200) * 3 / 2;
            row[bar * 3..(bar + 24) * 3].fill(235);
        }
        stream.push_rgb(&rgb).unwrap();
    }
    let path = dir.join(format!("{name}.m2v"));
    std::fs::write(&path, stream.finish().unwrap().0).unwrap();
    path
}

/// The number of the film's picture that a line of an RGB24 picture, 1280 x 720 or a DVD's, shows (they start again after 75).
fn shown(line: &[u8]) -> usize {
    let width = line.len() / 3;
    let bright: Vec<usize> = (0..width).filter(|x| line[x * 3] > 110).collect();
    let (first, last) = (bright.first().unwrap(), bright.last().unwrap());
    let middle = (first + last + 1) as f64 / 2.0 * WIDTH as f64 / width as f64;
    ((middle - 32.0) / 16.0).round() as usize
}

/// How many pictures on each of `numbers` is from the one before it.
fn steps(numbers: &[usize]) -> Vec<usize> {
    let on = |two: &[usize]| (two[1] + 75 - two[0]) % 75;
    numbers.windows(2).map(on).collect()
}

/// The film's pictures on 60 of those of the title made of `input`, 1280 x 720 at `rate`.
fn title(input: &Path, rate: (u32, u32)) -> Vec<usize> {
    let video = input.with_extension("title.m2v");
    let index = input.with_extension("title.idx");
    transcode_h264(input, &video, &index, &hd(rate), &mut |_| {}).unwrap();
    let reader = FrameReader::open(&video).unwrap();
    (0..60)
        .map(|frame| {
            let seconds = (f64::from(frame) + 0.5) * f64::from(rate.1) / f64::from(rate.0);
            let (width, _, rgb) = reader.frame_sized(seconds, 1280, 720).unwrap();
            let bytes = width as usize * 3;
            shown(&rgb[360 * bytes..361 * bytes])
        })
        .collect()
}

/// The same of the menu whose background is `input`.
fn menu(input: &Path, rate: (u32, u32)) -> Vec<usize> {
    let mut video = MenuVideo::hd(input, &hd(rate)).unwrap();
    (0..60)
        .map(|frame| {
            let rgb = video.frame(frame).unwrap().rgb().unwrap();
            shown(&rgb[360 * WIDTH * 3..361 * WIDTH * 3])
        })
        .collect()
}

/// M6.1167: the same of a menu's button that `input` plays in, on a disc of `rate` frames a second, or of two fields in each
/// when it is `interlaced` (`disccraft_dvd` asks for them so).
fn button(input: &Path, rate: (u32, u32), interlaced: bool) -> Vec<usize> {
    let reader = FrameReader::open_own(input).unwrap().on_a_disc_of(rate);
    let reader = reader
        .with_same_times()
        .with_the_films_own_pictures(rate, interlaced);
    let (fields, late) = if interlaced {
        (2.0, reader.field_lateness())
    } else {
        (1.0, 0.0)
    };
    let apart = f64::from(rate.1) / f64::from(rate.0) / fields;
    let times: Vec<f64> = (0..60).map(|at| f64::from(at) * apart + late).collect();
    let pictures = reader.pictures(&times, (640, 360)).into_iter();
    pictures
        .map(|picture| {
            let (width, height, rgb) = picture.unwrap();
            let bytes = width as usize * 3;
            let line = height as usize / 2;
            shown(&rgb[line * bytes..(line + 1) * bytes])
        })
        .collect()
}

/// The DVD's video made of `input`: a film one on an NTSC disc.
fn dvd(input: &Path, standard: Standard) -> PathBuf {
    let video = input.with_extension("dvd.m2v");
    let options = TranscodeOptions {
        standard,
        video_bitrate: 7_000_000,
        max_bitrate: 8_000_000,
        wide: true,
        gop_starts: Vec::new(),
        mode: RateMode::Vbr,
        film: standard == Standard::Ntsc,
        quality: 3,
        rendering: Rendering::default(),
        scan_file: None,
    };
    let sound = input.with_extension("wav");
    transcode(input, &video, &sound, &options, &mut |_| {}).unwrap();
    video
}

#[test]
fn a_film_s_pictures_are_shown_one_after_the_other() {
    let dir = TempDir::new("film-in-more").unwrap();
    // 23.976 pictures a second, three and two of the file's each: every second one was there twice, and the others not at all.
    let film = footage(dir.path(), "film", |index| 2 * index / 5);
    for numbers in [
        title(&film, FILM),
        menu(&film, FILM),
        button(&film, FILM, false),
    ] {
        let steps = steps(&numbers);
        assert!(steps[1..].iter().all(|step| *step == 1), "{steps:?}");
    }
    // 25 (12 of the file's pictures show five): one a second is left out, and none is there twice.
    let pal = footage(dir.path(), "pal", |index| (index * 5 + 3) / 12);
    for numbers in [
        title(&pal, FILM),
        menu(&pal, FILM),
        button(&pal, FILM, false),
    ] {
        let steps = steps(&numbers);
        assert!(
            steps[1..].iter().all(|step| matches!(step, 1 | 2)),
            "{steps:?}"
        );
        let left_out = steps.iter().filter(|step| **step == 2).count();
        assert!((2..=3).contains(&left_out), "{steps:?}");
    }
}

/// M6.1154: they are put together of the fields of 3:2 pulldown, for a Blu-ray's title and menu and a film DVD.
#[test]
fn a_film_s_pictures_are_taken_out_of_fields() {
    let dir = TempDir::new("film-in-fields").unwrap();
    let film = in_fields(dir.path(), "film", |field| 2 * field / 5);
    let disc = FrameReader::open(&dvd(&film, Standard::Ntsc)).unwrap();
    let disc: Vec<usize> = (0..60)
        .map(|frame| {
            let seconds = (f64::from(frame) + 0.5) * 1001.0 / 24_000.0;
            let (width, _, rgb) = disc.frame_sized(seconds, 1280, 720).unwrap();
            let bytes = width as usize * 3;
            shown(&rgb[360 * bytes..361 * bytes])
        })
        .collect();
    for (name, numbers) in [
        ("title", title(&film, FILM)),
        ("menu", menu(&film, FILM)),
        ("button", button(&film, FILM, false)),
        ("DVD", disc),
    ] {
        let steps = steps(&numbers);
        assert!(
            steps[1..].iter().all(|step| *step == 1),
            "{name}: {steps:?}"
        );
    }
    // 25 pictures a second, as an editing program puts them in 59.94 fields.
    let pal = in_fields(dir.path(), "pal", |field| (field * 5 + 3) / 12);
    for numbers in [
        title(&pal, FILM),
        menu(&pal, FILM),
        button(&pal, FILM, false),
    ] {
        let steps = steps(&numbers);
        let left_out = steps.iter().filter(|step| **step == 2).count();
        assert!(
            steps[1..].iter().all(|step| matches!(step, 1 | 2)) && (2..=3).contains(&left_out),
            "{steps:?}"
        );
    }
    // Only these are made again, and not where the disc has the file's own fields.
    let video = in_fields(dir.path(), "video", |field| field);
    for (footage, is_film) in [(&film, true), (&pal, true), (&video, false)] {
        assert_eq!(has_film_in_more_pictures(footage, FILM, false), is_film);
        assert_eq!(has_film_in_more_pictures(footage, PAL, true), is_film);
        assert!(!has_film_in_more_pictures(footage, VIDEO, true));
    }
}

#[test]
fn a_film_has_two_and_three_of_a_pal_disc_s_fields() {
    let dir = TempDir::new("film-in-more-pal").unwrap();
    let film = footage(dir.path(), "film", |index| 2 * index / 5);
    let reader = FrameReader::open(&dvd(&film, Standard::Pal)).unwrap();
    let of_a_title: Vec<usize> = (0..65)
        .flat_map(|frame| [(frame, true), (frame, false)])
        .map(|(frame, top)| {
            let seconds = (f64::from(frame) + 0.5) / 25.0;
            let (width, _, rgb) = reader.field_sized(seconds, 1280, 720, top).unwrap();
            let bytes = width as usize * 3;
            shown(&rgb[360 * bytes..361 * bytes])
        })
        .collect();
    for fields in [of_a_title, button(&film, PAL, true)] {
        assert!(steps(&fields).iter().all(|step| *step <= 1), "{fields:?}");
        let times: Vec<usize> = fields.chunk_by(|a, b| a == b).map(<[usize]>::len).collect();
        let inside = &times[1..times.len() - 1];
        assert!(
            inside.iter().all(|fields| matches!(fields, 2 | 3)),
            "{times:?}"
        );
        // (Two fields each, and once in half a second three.)
        let long = inside.iter().filter(|fields| **fields == 3).count();
        assert!((1..=7).contains(&long), "{times:?}");
    }
}

#[test]
fn only_what_is_shown_otherwise_is_made_again() {
    let dir = TempDir::new("film-in-more-again").unwrap();
    let film = footage(dir.path(), "film", |index| 2 * index / 5);
    // On discs of film's rate and of 50 fields a second.
    assert!(has_film_in_more_pictures(&film, FILM, false));
    assert!(has_film_in_more_pictures(&film, PAL, true));
    // Not where each field or picture is one of the file's: 1080i and 720p at 59.94.
    assert!(!has_film_in_more_pictures(&film, VIDEO, true));
    assert!(!has_film_in_more_pictures(&film, FAST, false));
    // Nor footage whose every picture is another one, or every second.
    for (name, shows) in [
        ("video", (|index| index) as fn(usize) -> usize),
        ("half", |index| index / 2),
        ("still", |_| 10),
    ] {
        let other = footage(dir.path(), name, shows);
        assert!(!has_film_in_more_pictures(&other, FILM, false), "{name}");
        assert!(!has_film_in_more_pictures(&other, PAL, true), "{name}");
    }
}
