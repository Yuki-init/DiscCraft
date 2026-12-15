//! M6.1149: the Project Check tells of video that has more pictures a second than its Blu-ray format shows (25p on a disc of
//! 23.976 or 24: one is left out each second, and what moves jerks), and names the format that shows all of them. ffmpeg
//! makes the files; skipped without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use disccraft_project::{
    BdVideo, DiscKind, Link, MenuBackground, Project, Rect, ThumbnailArea, VideoStandard,
};
use disccraft_test_support::{TempDir, ffmpeg};

/// Four seconds of pictures that move, `rate` a second, in the file `name`, made as `options` say; `None` when this ffmpeg
/// cannot.
fn made(ffmpeg: &Path, dir: &TempDir, name: &str, rate: &str, options: &str) -> Option<PathBuf> {
    let out = dir.join(name);
    let args = format!(
        "-v error -y -f lavfi -i testsrc2=size=640x360:rate={rate}:duration=4 {options} -pix_fmt yuv420p -threads 2 -b:v 4M"
    );
    let made = Command::new(ffmpeg)
        .args(args.split_whitespace())
        .arg(&out)
        .status()
        .is_ok_and(|status| status.success());
    made.then_some(out)
}

/// A Blu-ray in `format` with a title of the file at `path`.
fn disc(path: &Path, format: BdVideo) -> Project {
    let mut project = Project::default();
    project.settings.standard = match format {
        BdVideo::Hd1080i50 | BdVideo::Hd720p50 => VideoStandard::Pal,
        _ => VideoStandard::Ntsc,
    };
    project.settings.kind = DiscKind::BluRay;
    project.settings.bd_video = format;
    let asset = project.add_asset(path).unwrap();
    project.add_timeline(asset, None).unwrap();
    project
}

/// What the Project Check says of pictures that are left out.
fn told(project: &Project) -> Vec<String> {
    let problems = disccraft_check::check_project(project).into_iter();
    problems
        .filter(|problem| problem.code == "picturesLeftOut")
        .map(|problem| problem.message)
        .collect()
}

#[test]
fn video_whose_pictures_do_not_fit_the_format_is_told_of() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("blu-ray-paces").unwrap();
    let says = |name: &str, has: &str, shows: &str, fits: &str| {
        Some(format!(
            ": \"{name}\" has {has} pictures a second, {shows}, and some are left out; all of them are shown by {fits}"
        ))
    };
    for (name, rate, options, format, expected) in [
        (
            "a.mp4",
            "25",
            "",
            BdVideo::Hd1080p24,
            says("a", "25", "1080p24 shows 24", "1080i50"),
        ),
        ("b.mp4", "25", "", BdVideo::Hd1080i50, None),
        ("c.mp4", "25", "", BdVideo::Hd1080i59, None),
        (
            "d.mp4",
            "30000/1001",
            "",
            BdVideo::Hd1080p23,
            says("d", "29.97", "1080p23.976 shows 23.976", "1080i59.94"),
        ),
        // Film, a thousandth slower or faster.
        ("e.mp4", "24000/1001", "", BdVideo::Hd1080p24, None),
        // 25 pictures a second in a file of 59.94, which is what an editing program may have made of them, and 24 in 60.
        (
            "f.mp4",
            "25",
            "-vf fps=60000/1001",
            BdVideo::Hd1080p24,
            says("f", "25", "1080p24 shows 24", "1080i50"),
        ),
        ("g.mp4", "24", "-vf fps=60", BdVideo::Hd1080p24, None),
        // 59.94 fields a second, and 25 pictures in them.
        (
            "h.ts",
            "60000/1001",
            "-vf tinterlace=interleave_top -c:v mpeg2video -flags +ildct+ilme",
            BdVideo::Hd1080p24,
            says("h", "59.94", "1080p24 shows 24", "1080i59.94 / 720p59.94"),
        ),
        (
            "i.ts",
            "25",
            "-vf fps=60000/1001,tinterlace=interleave_top -c:v mpeg2video -flags +ildct+ilme",
            BdVideo::Hd1080p23,
            says("i", "25", "1080p23.976 shows 23.976", "1080i50"),
        ),
    ] {
        let Some(path) = made(&ffmpeg, &dir, name, rate, options) else {
            eprintln!("this ffmpeg cannot make {name}; skipping it");
            continue;
        };
        let found = told(&disc(&path, format));
        let expected: Vec<String> = expected
            .into_iter()
            .map(|says| format!("timeline 2{says}"))
            .collect();
        assert_eq!(found, expected, "{name} in {}", format.id());
    }
}

#[test]
fn a_menu_s_video_is_told_of_and_what_is_blended_is_not() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("blu-ray-paces-menu").unwrap();
    let Some(path) = made(&ffmpeg, &dir, "a.mp4", "25", "") else {
        eprintln!("this ffmpeg cannot make the video; skipping");
        return;
    };
    let mut project = disc(&path, BdVideo::Hd1080p24);
    let asset = *project.assets.keys().next().unwrap();
    let menu = project.add_menu(None).unwrap();
    project.menu_mut(menu).unwrap().background = MenuBackground::Video {
        asset,
        seconds: 4,
        layers: None,
    };
    let says = "\"a\" has 25 pictures a second, 1080p24 shows 24, and some are left out; all of them are shown by 1080i50";
    assert_eq!(
        told(&project),
        [
            format!("timeline 2: {says}"),
            format!("menu {}: {says}", menu.0)
        ]
    );
    // With frame blending none of a title's is left out; a menu's background is never blended.
    project.assets.get_mut(&asset).unwrap().frame_blend = true;
    assert_eq!(told(&project), [format!("menu {}: {says}", menu.0)]);
    // A DVD's film is another matter (it has no format to choose).
    project.settings.kind = DiscKind::Dvd;
    assert!(told(&project).is_empty());
}

/// M6.1167: a video in a menu's buttons is told of when these move, once for the menu.
#[test]
fn a_video_in_a_menu_s_buttons_is_told_of() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let dir = TempDir::new("blu-ray-paces-buttons").unwrap();
    let Some(path) = made(&ffmpeg, &dir, "a.mp4", "25", "") else {
        eprintln!("this ffmpeg cannot make the video; skipping");
        return;
    };
    let mut project = disc(&path, BdVideo::Hd1080p24);
    let timeline = *project.timelines.keys().next().unwrap();
    let menu = project.add_menu(None).unwrap();
    for x in [60, 400] {
        let area = Some(Rect {
            x,
            y: 60,
            w: 160,
            h: 120,
        });
        let link = Link::Timeline {
            id: timeline,
            chapter: 0,
        };
        let button = project.add_button(menu, String::new(), area, link).unwrap();
        let button = project.menu_mut(menu).unwrap().buttons.get_mut(button);
        button.unwrap().thumbnail = Some(ThumbnailArea::WHOLE);
    }
    let says = "\"a\" has 25 pictures a second, 1080p24 shows 24, and some are left out; all of them are shown by 1080i50";
    let title = format!("timeline {}: {says}", timeline.0);
    project.menu_mut(menu).unwrap().animate_buttons = true;
    assert_eq!(
        told(&project),
        [title.clone(), format!("menu {}: {says}", menu.0)]
    );
    // Still ones show one picture each.
    project.menu_mut(menu).unwrap().animate_buttons = false;
    assert_eq!(told(&project), [title]);
}
