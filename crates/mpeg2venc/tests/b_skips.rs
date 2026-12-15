//! M6.1204: a skipped macroblock of a B picture repeats the last macroblock's prediction and vectors (13818-2 7.6.6.3),
//! and since M6.1193 it is skipped when the error that leaves costs less than coding it. The last macroblock's vectors
//! were found for a place 16 pixels or more to the left: repeated near the right edge, they could take the prediction
//! past it, which an MPEG-2 prediction may not do. craft-video's decoder reads the edge samples there, as the encoder
//! did; ffmpeg read what lies outside its picture, and showed a green column on grey in the B pictures after the first
//! I picture of a clip of bars. The stream now decodes alike in both.

use craft_video::mpeg2::Decoder;
use disccraft_mpeg2venc::encoder::{Encoder, EncoderConfig, Format, GopStart};
use disccraft_mpeg2venc::{Frame420, Standard};
use disccraft_test_support::{TempDir, ffmpeg};
use std::process::Command;

const WIDTH: usize = 720;
const HEIGHT: usize = 480;

/// The dark bars of each frame's top and bottom fields (x from, to), as a clip of a bar code converted from 25 to 29.97
/// frames a second showed them after its cut: two still bars on the left, and on the right one that steps 30 pixels to
/// the right at a time, up to 30 pixels from the edge.
const BARS: [[&[(usize, usize)]; 2]; 6] = [
    [
        &[(30, 90), (180, 480), (600, 690)],
        &[(30, 90), (180, 480), (600, 690)],
    ],
    [
        &[(30, 90), (180, 480), (600, 690)],
        &[(30, 90), (180, 480), (600, 630)],
    ],
    [
        &[(30, 90), (180, 480), (600, 630)],
        &[(30, 90), (180, 480), (630, 660)],
    ],
    [
        &[(30, 90), (180, 480), (630, 660)],
        &[(30, 90), (180, 480), (660, 690)],
    ],
    [
        &[(30, 90), (180, 480), (660, 690)],
        &[(30, 90), (180, 480), (660, 690)],
    ],
    [
        &[(30, 90), (180, 450), (480, 660)],
        &[(30, 90), (180, 450), (480, 660)],
    ],
];

/// Frame `t` of [`BARS`]: dark bars on a light ground, grey, with a level of grain either way as a decoded file has
/// (on clean bars every vector into a flat place predicts alike, and the search keeps the shortest).
fn frame(t: usize) -> Frame420 {
    let y = (0..WIDTH * HEIGHT)
        .map(|index| {
            let (x, row) = (index % WIDTH, index / WIDTH);
            let dark = BARS[t][row % 2]
                .iter()
                .any(|(from, to)| (*from..*to).contains(&x));
            let mut seed =
                (index as u32).wrapping_mul(0x9E37_79B9) ^ (t as u32).wrapping_mul(0x85EB_CA6B);
            seed ^= seed >> 15;
            seed = seed.wrapping_mul(0x2C1B_3C6D);
            let grain = (seed >> 30) as u8 % 3;
            if dark { 39 + grain } else { 199 + grain }
        })
        .collect();
    let chroma = WIDTH / 2 * HEIGHT / 2;
    Frame420 {
        width: WIDTH as u16,
        height: HEIGHT as u16,
        y,
        cb: vec![128; chroma],
        cr: vec![128; chroma],
    }
}

#[test]
fn b_pictures_skip_only_inside_the_picture() {
    let frames: Vec<Frame420> = (0..BARS.len()).map(frame).collect();
    // As a clip is converted for an SD disc: B pictures, the look-ahead, open GOPs (the first one closed) and the
    // field tools.
    let mut encoder = Encoder::new(EncoderConfig {
        standard: Standard::Ntsc,
        gop_size: 15,
        bitrate: 6_000_000,
        max_bitrate: 9_800_000,
        wide: false,
        format: Format::Sd,
        pulldown: false,
    })
    .unwrap();
    encoder.set_b_frames(2);
    encoder.set_look_ahead(true);
    encoder.set_open_gops(true);
    encoder.set_interlaced(true);
    encoder.set_frame_count(frames.len() as u64);
    let mut es = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        let start = if index == 0 {
            GopStart::Closed
        } else {
            GopStart::Continue
        };
        for picture in encoder.push(frame, start).unwrap() {
            es.extend(picture.data);
        }
    }
    for picture in encoder.flush().unwrap() {
        es.extend(picture.data);
    }
    es.extend(encoder.finish());

    let mut decoder = Decoder::new();
    let mut ours = Vec::new();
    for (index, range) in craft_video::mpeg2::access_units(&es)
        .into_iter()
        .enumerate()
    {
        ours.extend(decoder.decode(&es[range], index as i64).unwrap());
    }
    ours.extend(decoder.flush());
    assert_eq!(decoder.errors(), 0, "{:?}", decoder.last_error());
    assert_eq!(ours.len(), frames.len());

    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("ffmpeg not found; skipping its check");
        return;
    };
    let dir = TempDir::new("b-skips").unwrap();
    let path = dir.path().join("bars.m2v");
    std::fs::write(&path, &es).unwrap();
    let output = Command::new(&ffmpeg)
        .args(["-v", "error", "-xerror", "-f", "mpegvideo", "-i"])
        .arg(&path)
        .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let size = WIDTH * HEIGHT;
    let theirs: Vec<&[u8]> = output.stdout.chunks(size * 3 / 2).collect();
    assert_eq!(theirs.len(), frames.len());
    // The two decoders round their inverse DCTs a little differently (13818-2 annex A allows it): a few levels at
    // most. A prediction from outside the picture was 200 levels off in ffmpeg, its chroma 128 off.
    for (index, (theirs, ours)) in theirs.iter().zip(&ours).enumerate() {
        let planes = [
            (&theirs[..size], &ours.y),
            (&theirs[size..size * 5 / 4], &ours.cb),
            (&theirs[size * 5 / 4..], &ours.cr),
        ];
        for (plane, (theirs, ours)) in planes.into_iter().enumerate() {
            let most = theirs
                .iter()
                .zip(ours.iter())
                .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                .max()
                .unwrap_or(0);
            assert!(
                most <= 3,
                "picture {index}, plane {plane}: {most} levels apart"
            );
        }
    }
}
