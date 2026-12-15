//! M6.1180: a Blu-ray's moving menu of a short loop has its play several times in a row in its clip, about 30 seconds of
//! them, so that the player plays the playlist again (and stands still for a moment) less often. The pictures and the sound
//! go on over the plays, the clip's movie object counts the rows, and a menu that plays a number of times shows so many.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use disccraft_bd::build_bdmv;
use disccraft_bdmv::mobj::NavCommand;
use disccraft_mpeg2venc::Frame420;
use disccraft_project::{BdVideo, DiscKind, Link, MenuBackground, MenuLoops, Project, Tick};
use disccraft_test_support::TempDir;
use disccraft_transcode::{TranscodeOptions, encode_frames};
use std::path::Path;

const TICKS_PER_SECOND: i64 = 254_016_000_000;
/// Two seconds of 29.97 a second, dark until the 20th picture.
const FRAMES: u64 = 60;
const LIGHT_FROM: u64 = 20;

/// A Blu-ray of `video`, whose one menu has two seconds of a background and of sound, then plays `loops` times.
fn project(dir: &Path, video: BdVideo, loops: MenuLoops) -> Project {
    let background = encode_frames(
        FRAMES,
        &mut |take| {
            (0..FRAMES).try_for_each(|at| {
                let level = if at < LIGHT_FROM { 40 } else { 200 };
                take(
                    at,
                    &Frame420 {
                        width: 720,
                        height: 480,
                        y: vec![level; 720 * 480],
                        cb: vec![128; 360 * 240],
                        cr: vec![128; 360 * 240],
                    },
                )
            })
        },
        None,
        &TranscodeOptions::default(),
    )
    .unwrap();
    let path = dir.join("background.m2v");
    std::fs::write(&path, background).unwrap();
    let wav = dir.join("sound.wav");
    std::fs::write(&wav, numbered_wav(2 * 48_000)).unwrap();

    let mut project = Project::default();
    project.settings.kind = DiscKind::BluRay;
    project.settings.bd_video = video;
    let asset = project.add_asset(&path).unwrap();
    let sound = project.add_asset(&wav).unwrap();
    let title = project.add_timeline(asset, None).unwrap();
    let menu = project.add_menu(Some("Moving".to_string())).unwrap();
    let play = Link::Timeline {
        id: title,
        chapter: 0,
    };
    project
        .add_button(menu, "Play".to_string(), None, play.clone())
        .unwrap();
    let found = project.menu_mut(menu).unwrap();
    found.background = MenuBackground::Video {
        asset,
        seconds: 2,
        layers: None,
    };
    found.audio = Some(sound);
    found.loops = Some(loops);
    if loops != MenuLoops::Forever {
        found.end_action = play;
    }
    project.settings.first_play = Link::Menu {
        id: menu,
        button: None,
    };
    project
}

/// 16-bit stereo at 48 kHz whose samples count from 1.
fn numbered_wav(samples: u32) -> Vec<u8> {
    let size = samples * 4;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    for value in [16_u32, 0x0002_0001, 48_000, 192_000, 0x0010_0004] {
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    for at in 0..samples {
        let sample = (at + 1) as u16;
        wav.extend_from_slice(&[sample.to_le_bytes(), sample.to_le_bytes()].concat());
    }
    wav
}

/// The built menu: its clip's pictures (in the order they are decoded), its sound's samples of one channel, the length of
/// its playlist and its mark (45 kHz from its start), and the commands of its movie object.
struct Built {
    pictures: Vec<Vec<u8>>,
    sound: Vec<u16>,
    length: u32,
    mark: Option<u32>,
    commands: Vec<NavCommand>,
}

fn built(project: &Project, dir: &Path) -> Built {
    build_bdmv(project, dir).unwrap();
    let bdmv = dir.join("BDMV");
    let playlist =
        disccraft_bdmv::mpls::read_mpls(&std::fs::read(bdmv.join("PLAYLIST/00002.mpls")).unwrap())
            .unwrap();
    let item = playlist.items.first().unwrap();
    let clip = std::fs::read(bdmv.join("STREAM/00002.m2ts")).unwrap();
    let pictures = disccraft_m2tsmux::pes_payloads(&clip, 0x1011).unwrap();
    let mut sound = Vec::new();
    for unit in disccraft_m2tsmux::pes_payloads(&clip, 0x1100).unwrap() {
        let (samples, _) = unit[4..].as_chunks::<4>();
        sound.extend(
            samples
                .iter()
                .map(|four| u16::from_be_bytes([four[0], four[1]])),
        );
    }
    let objects = disccraft_bdmv::mobj::read_movie_objects(
        &std::fs::read(bdmv.join("MovieObject.bdmv")).unwrap(),
    )
    .unwrap();
    let commands = objects
        .into_iter()
        .map(|object| object.commands)
        .find(|commands| commands.contains(&NavCommand::play_pl(2)))
        .unwrap();
    Built {
        pictures,
        sound,
        length: item.out_time - item.in_time,
        mark: playlist.marks.get(1).map(|mark| mark.time - item.in_time),
        commands,
    }
}

/// The sound of `plays`, each of `play` samples, the later ones from the sample `from`: the two seconds of it are a moment
/// shorter than the pictures, and the plays go on one after the other without that moment (`play` 96 000) unless that
/// would put the sound more than a picture ahead (96 096). It is silent after the last.
fn sound_goes_on(sound: &[u16], plays: usize, (play, from): (usize, usize)) {
    let part = play - from;
    let heard = play + (plays - 1) * part;
    assert!(sound.len() >= heard, "{} of {heard}", sound.len());
    for (at, sample) in sound.iter().enumerate() {
        let place = match at {
            at if at < play => Some(at),
            at if at < heard => Some(from + (at - play) % part),
            _ => None,
        };
        let expected = place
            .filter(|place| *place < 96_000)
            .map_or(0, |place| place + 1);
        assert_eq!(*sample, expected as u16, "at {at}");
    }
}

/// A time of 23.976 pictures a second, in 45 kHz.
fn of_film(pictures: u64) -> u32 {
    (pictures * 1_876_875 / 1000) as u32
}

/// An HD menu of two seconds that plays for ever: 15 plays in its clip, the one play's pictures again and again.
#[test]
fn a_short_hd_loop_is_in_its_clip_fifteen_times() {
    let dir = TempDir::new("bd-short-loop").unwrap();
    let project = project(&dir, BdVideo::Hd720p23, MenuLoops::Forever);
    let menu = built(&project, &dir.join("disc"));
    // 48 pictures of 23.976 a second.
    assert_eq!(menu.pictures.len(), 15 * 48);
    assert!(
        menu.length.abs_diff(of_film(15 * 48)) <= 2,
        "{}",
        menu.length
    );
    // Encoded once: each play's pictures are the first one's (but for what tells the player's buffer how full it is, at
    // their start).
    let ends = |play: &[Vec<u8>]| -> Vec<Vec<u8>> {
        play.iter()
            .map(|picture| picture[picture.len() - 100..].to_vec())
            .collect()
    };
    let first = ends(&menu.pictures[..48]);
    assert!(menu.pictures.chunks(48).all(|play| ends(play) == first));
    sound_goes_on(&menu.sound, 15, (96_000, 0));
    assert_eq!(menu.mark, None);
    // Played again and again from its start.
    assert!(!menu.commands.contains(&NavCommand::sub_reg(1, 1)));
}

/// A number of plays stays what it is: 20 are one clip of them all, played once; 40 are 10 once and then twice 15 from a
/// mark. A loop point's pictures before it are there once.
#[test]
fn a_short_hd_loop_plays_as_often_as_it_did() {
    // (25 plays would put the sound more than a picture ahead.)
    for (loops, plays, mark, counted, play) in [
        (MenuLoops::Times(20), 20, None, None, 96_000),
        (MenuLoops::Times(40), 25, Some(10 * 48), Some(1), 96_096),
    ] {
        let dir = TempDir::new("bd-short-loop-times").unwrap();
        let project = project(&dir, BdVideo::Hd720p23, loops);
        let menu = built(&project, &dir.join("disc"));
        assert_eq!(menu.pictures.len(), plays * 48, "{loops:?}");
        assert_eq!(menu.mark, mark.map(of_film));
        let again = NavCommand::play_pl_mark(2, 1);
        assert_eq!(
            menu.commands.contains(&again),
            counted.is_some(),
            "{loops:?}"
        );
        if let Some(left) = counted {
            assert!(menu.commands.contains(&NavCommand::set_reg(1, left)));
        }
        sound_goes_on(&menu.sound, plays, (play, 0));
    }
    // From the loop point at the 20th picture of the menu: what comes after it is there 22 times (30 s of 1.33 s). Its sound
    // would be more than a picture ahead at the last play: its plays keep the moment of silence.
    let dir = TempDir::new("bd-short-loop-point").unwrap();
    let mut project = project(&dir, BdVideo::Hd720p23, MenuLoops::Forever);
    let menu = project.menus.values_mut().next().unwrap();
    menu.loop_point = Some(Tick(20 * TICKS_PER_SECOND * 1001 / 30_000));
    let menu = built(&project, &dir.join("disc"));
    // 16 of the 48 pictures before the loop point, then 32 again and again.
    assert_eq!(menu.pictures.len(), 16 + 22 * 32);
    assert_eq!(menu.mark, Some(of_film(16)));
    assert!(menu.commands.contains(&NavCommand::play_pl_mark(2, 1)));
    sound_goes_on(&menu.sound, 22, (96_096, 32_032));
}

/// A standard-definition Blu-ray's MPEG-2 the same.
#[test]
fn a_short_sd_loop_is_in_its_clip_fifteen_times() {
    let dir = TempDir::new("bd-short-loop-sd").unwrap();
    let project = project(&dir, BdVideo::Sd, MenuLoops::Forever);
    let menu = built(&project, &dir.join("disc"));
    assert_eq!(menu.pictures.len(), 15 * 60);
    sound_goes_on(&menu.sound, 15, (96_000, 0));
}
