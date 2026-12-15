//! M6.1200: at a constant bit rate (CBR) the encoder spends its rate. Its P and B pictures had been no finer than a
//! share of their GOP's I picture's steps however few bits they took: when a scene got easier after the I picture,
//! they stayed there, the buffer filled, and what came in past it was lost. One-pass and two-pass VBR code as before.

use disccraft_mpeg2venc::encoder::{CodedPicture, Encoder, EncoderConfig, GopStart, PictureStats};
use disccraft_mpeg2venc::{Frame420, Standard};

const WIDTH: usize = 720;
const HEIGHT: usize = 480;

/// A gradient under fresh noise of ±`amplitude` every picture.
fn picture(t: usize, amplitude: i32) -> Frame420 {
    let mut y = vec![0u8; WIDTH * HEIGHT];
    let mut seed = 0x2468_ace1u32 ^ (t as u32).wrapping_mul(0x9E37_79B9);
    for row in 0..HEIGHT {
        for col in 0..WIDTH {
            let base = 60 + (col * 100 / WIDTH) as i32 + (row * 40 / HEIGHT) as i32;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = if amplitude == 0 {
                0
            } else {
                (seed >> 24) as i32 % (2 * amplitude + 1) - amplitude
            };
            if let Some(pixel) = y.get_mut(row * WIDTH + col) {
                *pixel = (base + noise).clamp(16, 235) as u8;
            }
        }
    }
    let chroma = (WIDTH / 2) * (HEIGHT / 2);
    Frame420 {
        width: WIDTH as u16,
        height: HEIGHT as u16,
        y,
        cb: vec![120; chroma],
        cr: vec![136; chroma],
    }
}

/// The scene: noise of ±`hard` for 52 pictures, then of ±`easy` (from the middle of a GOP).
fn scene(hard: i32, easy: i32, total: usize) -> Vec<Frame420> {
    (0..total)
        .map(|t| picture(t, if t < 52 { hard } else { easy }))
        .collect()
}

fn config(bitrate: u32, max_bitrate: u32) -> EncoderConfig {
    EncoderConfig {
        standard: Standard::Ntsc,
        gop_size: 15,
        bitrate,
        max_bitrate,
        wide: false,
        format: Default::default(),
        pulldown: false,
    }
}

/// `frames` as a DVD's are coded (two B pictures between references, open GOPs, the look-ahead), the encoder told how
/// many there are; with `first` a first pass's stats, as the second pass.
fn encode(
    config: EncoderConfig,
    frames: &[Frame420],
    first: Option<&[PictureStats]>,
) -> Result<Vec<CodedPicture>, String> {
    let wrong = |error: disccraft_mpeg2venc::EncodeError| error.to_string();
    let mut encoder = Encoder::new(config).map_err(wrong)?;
    encoder.set_b_frames(2);
    encoder.set_look_ahead(true);
    encoder.set_open_gops(true);
    encoder.set_frame_count(frames.len() as u64);
    if let Some(first) = first {
        encoder.plan_second_pass(first);
    }
    let mut coded = Vec::new();
    for frame in frames {
        coded.extend(encoder.push(frame, GopStart::Continue).map_err(wrong)?);
    }
    coded.extend(encoder.flush().map_err(wrong)?);
    Ok(coded)
}

/// The stream's bits over what the rate brings in its pictures' time, and the least the VBV buffer holds after a
/// picture is taken out of it (below zero: an underflow).
fn spent(bitrate: u32, coded: &[CodedPicture]) -> (f64, f64) {
    let size = config(bitrate, bitrate).format.vbv_bits() as f64;
    let fill = f64::from(bitrate) * 1001.0 / 30000.0;
    let mut fullness = size;
    let mut least = f64::INFINITY;
    let mut bits = 0.0;
    for picture in coded {
        bits += picture.stats.bits as f64;
        fullness = (fullness + fill).min(size) - picture.stats.bits as f64;
        least = least.min(fullness);
    }
    (bits / (fill * coded.len() as f64), least)
}

/// A scene that gets easier in the middle of a GOP, and a steady one, at 4 and 8 Mbit/s: the stream takes most of its
/// rate (0.95 to 0.99 of it; before, 0.75 to 0.82 of it as the scene got easier, the steady one at 8 Mbit/s 0.95), and
/// never more than the buffer allows.
#[test]
fn a_constant_rate_is_spent() -> Result<(), String> {
    for (hard, easy, total, least_spent) in
        [(12, 3, 120, 0.93), (12, 4, 120, 0.93), (6, 6, 90, 0.96)]
    {
        let frames = scene(hard, easy, total);
        for bitrate in [4_000_000, 8_000_000] {
            let coded = encode(config(bitrate, bitrate), &frames, None)?;
            let (ratio, least) = spent(bitrate, &coded);
            let name = format!("±{hard} then ±{easy} at {bitrate}");
            eprintln!("{name}: {ratio:.3} of the rate, the buffer at least {least:.0}");
            assert!((least_spent..=1.02).contains(&ratio), "{name}: {ratio}");
            assert!(least >= 0.0, "{name}: {least}");
        }
    }
    Ok(())
}

/// FNV-1a of `bytes`.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// One-pass VBR and a first and second pass of two code the scene as before M6.1200, byte for byte.
#[test]
fn variable_rates_code_as_before() -> Result<(), String> {
    let frames = scene(12, 3, 60);
    let hash = |coded: &[CodedPicture]| {
        fnv(&coded
            .iter()
            .flat_map(|picture| picture.data.iter().copied())
            .collect::<Vec<u8>>())
    };
    let one = encode(config(4_000_000, 9_800_000), &frames, None)?;
    let wrong = |error: disccraft_mpeg2venc::EncodeError| error.to_string();
    let mut encoder = Encoder::new(config(4_000_000, 9_800_000)).map_err(wrong)?;
    encoder.set_b_frames(2);
    encoder.set_look_ahead(true);
    encoder.set_open_gops(true);
    encoder.set_first_pass();
    let mut first = Vec::new();
    for frame in &frames {
        first.extend(encoder.push(frame, GopStart::Continue).map_err(wrong)?);
    }
    first.extend(encoder.flush().map_err(wrong)?);
    let stats: Vec<PictureStats> = first.iter().map(|picture| picture.stats).collect();
    let second = encode(config(4_000_000, 9_800_000), &frames, Some(&stats))?;
    let hashes = [hash(&one), hash(&first), hash(&second)];
    assert_eq!(
        hashes,
        [
            817_507_145_188_061_523,
            13_861_849_860_053_676_873,
            16_456_696_781_796_503_518
        ]
    );
    Ok(())
}
