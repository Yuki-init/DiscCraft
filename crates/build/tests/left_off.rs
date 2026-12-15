//! M6.1143 check: a slideshow without slides, a timeline whose file is gone and a menu without buttons that nothing on the
//! disc leads to are left off it: a DVD and a Blu-ray are built all the same (each stopped the whole build), they are the
//! discs of the project without those items, and the report names what was left off. An item that nothing leads to and
//! that builds is on the disc; one that something leads to stops the build. Such a menu can still be rendered for the
//! preview.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use disccraft_build::{
    BuildOptions, BuildReport, OutputKind, Render, build, render, rendered_motion_menu,
};
use disccraft_project::{DiscKind, Link, MenuId, Project, Rect, Tick};
use disccraft_test_support::TempDir;
use std::collections::BTreeMap;
use std::path::Path;

/// A slideshow of one second, and a menu that plays it.
fn film(dir: &Path, kind: DiscKind) -> (Project, MenuId) {
    let picture = dir.join("slide.png");
    let file = std::io::BufWriter::new(std::fs::File::create(&picture).unwrap());
    let mut encoder = png::Encoder::new(file, 64, 48);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[90; 64 * 48 * 3]).unwrap();
    writer.finish().unwrap();

    let mut project = Project::default();
    project.settings.kind = kind;
    let slide = project.add_asset(&picture).unwrap();
    let show = project.add_slideshow(Some("Film".to_string())).unwrap();
    project
        .add_slide(show, slide, Tick(254_016_000_000))
        .unwrap();
    let menu = project.add_menu(Some("Main".to_string())).unwrap();
    let play = Link::Slideshow { id: show };
    project
        .add_button(menu, "Play".to_string(), None, play)
        .unwrap();
    project.settings.first_play = Link::Menu {
        id: menu,
        button: None,
    };
    (project, menu)
}

fn options(dir: &Path, name: &str) -> BuildOptions {
    BuildOptions {
        output: OutputKind::Folder,
        path: dir.join(name),
        cache: Some(dir.join("cache")),
        audio_language: None,
        project_cache: None,
    }
}

fn built(project: &Project, dir: &Path, name: &str) -> Result<BuildReport, String> {
    build(project, &options(dir, name))
}

/// A second of silence, 48 kHz stereo.
fn silence(path: &Path) {
    let size = 192_000_u32;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend([1, 0, 2, 0]);
    wav.extend(48_000_u32.to_le_bytes());
    wav.extend(192_000_u32.to_le_bytes());
    wav.extend([4, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.resize(wav.len() + size as usize, 0);
    std::fs::write(path, wav).unwrap();
}

/// The files of a disc folder that say what is on it, and the sizes of the rest.
fn files(folder: &Path) -> BTreeMap<String, (u64, Vec<u8>)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let name = path.strip_prefix(folder).unwrap().display().to_string();
            found.insert(name, (bytes.len() as u64, bytes));
        }
    }
    found
}

/// M6.1168: what the project's check refuses for a DVD only (here a button a few pixels wide) stops no Blu-ray, and not the
/// preview of one either.
#[test]
fn the_preview_opens_what_a_blu_ray_is_built_of() {
    for kind in [DiscKind::Dvd, DiscKind::BluRay] {
        let dir = TempDir::new("narrow-button").unwrap();
        let (mut project, main) = film(dir.path(), kind);
        let narrow = Rect {
            x: 20,
            y: 20,
            w: 4,
            h: 20,
        };
        project
            .add_button(main, "Narrow".to_string(), Some(narrow), Link::Stop)
            .unwrap();
        let built = built(&project, dir.path(), "disc");
        let previewed = disccraft_dvd::preview_model(&project);
        assert_eq!(built.is_ok(), kind == DiscKind::BluRay, "{built:?}");
        assert_eq!(previewed.is_ok(), built.is_ok(), "{previewed:?}");
    }
}

#[test]
fn what_nothing_leads_to_does_not_stop_the_build() {
    for kind in [DiscKind::Dvd, DiscKind::BluRay] {
        let dir = TempDir::new("left-off-build").unwrap();
        let (mut project, main) = film(dir.path(), kind);
        // (One that builds: on the disc, with or without the others.)
        let old = project.add_menu(Some("Old".to_string())).unwrap();
        let back = Link::Menu {
            id: main,
            button: None,
        };
        project
            .add_button(old, "Back".to_string(), None, back)
            .unwrap();
        let alone = built(&project, dir.path(), "alone").unwrap();
        assert_eq!(alone.left_off, []);

        let _ = project.add_slideshow(Some("Blank".to_string())).unwrap();
        let gone = project.add_asset(&dir.join("gone.m2v")).unwrap();
        let _ = project
            .add_timeline(gone, Some("Lost".to_string()))
            .unwrap();
        let bare = project.add_menu(Some("Bare".to_string())).unwrap();
        let report = built(&project, dir.path(), "disc").unwrap();
        let named: Vec<String> = report.left_off.iter().map(|left| left.named()).collect();
        let expected = ["timeline \"Lost\"", "slideshow \"Blank\"", "menu \"Bare\""];
        assert_eq!(named, expected, "{kind:?}");
        assert_eq!((report.titles, alone.titles), (1, 1), "{kind:?}");

        // The same disc, file by file.
        let (with, without) = (files(&dir.join("disc")), files(&dir.join("alone")));
        let names = |of: &BTreeMap<String, (u64, Vec<u8>)>| of.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&with), names(&without), "{kind:?}");
        for (name, file) in &with {
            assert!(Some(file) == without.get(name), "{kind:?} {name} differs");
        }

        // A menu whose buttons overlap stops a DVD, so it is left off one; the user can have it rendered all the same.
        let over = project.add_menu(Some("Over".to_string())).unwrap();
        let rect = Rect {
            x: 100,
            y: 100,
            w: 200,
            h: 80,
        };
        for label in ["One", "Two"] {
            let stop = Link::Stop;
            project
                .add_button(over, label.to_string(), Some(rect), stop)
                .unwrap();
        }
        let sound = dir.join("silence.wav");
        silence(&sound);
        let sound = project.add_asset(&sound).unwrap();
        project.menu_mut(over).unwrap().audio = Some(sound);
        let options = options(dir.path(), "disc");
        let menus = Render::MotionMenus(Some(over));
        assert_eq!(render(&project, &options, menus, &mut |_, _| {}), Ok(1));
        let rendered = rendered_motion_menu(&project, &options, over);
        assert!(rendered.is_some_and(|path| path.is_file()), "{kind:?}");

        // Something leads to the menu: it stops the build, by its name.
        let more = Link::Menu {
            id: bare,
            button: None,
        };
        project
            .add_button(main, "More".to_string(), None, more)
            .unwrap();
        let refused = built(&project, dir.path(), "refused").unwrap_err();
        assert!(refused.contains("\"Bare\""), "{kind:?} {refused}");
        assert!(!dir.join("refused").join("VIDEO_TS").exists());
    }
}
