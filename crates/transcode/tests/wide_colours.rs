//! M6.1096: a film of HDR (HLG, PQ) or wide colours (BT.2020, Display P3) has the same colours wherever it is shown, and
//! those of a still of the same numbers: as its thumbnail, on a DVD, on a Blu-ray as H.264 and as MPEG-2, in its own size,
//! made smaller, with fields, and through RGB (the best scaling). Its numbers were taken for BT.709's: a red of SDR
//! BT.2020 came out 206 81 51, and half of PQ's white as white. ffmpeg makes the films and reads what was made of them
//! (skipped without it, AGENTS.md rule 9).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stdout
)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use disccraft_test_support::{TempDir, ffmpeg};
use disccraft_transcode::hd::{HdCodec, HdOptions, transcode_h264};
use disccraft_transcode::{
    RateMode, Rendering, TranscodeOptions, first_frame, has_wide_colours, is_bright_film,
    transcode_video,
};

/// The numbers of the film's 6 x 4 squares: greys, colours as a camera films them, and full ones.
const NUMBERS: [[f64; 3]; 24] = [
    [0.0, 0.0, 0.0],
    [0.1, 0.1, 0.1],
    [0.2, 0.2, 0.2],
    [0.3, 0.3, 0.3],
    [0.4, 0.4, 0.4],
    [0.5, 0.5, 0.5],
    [0.6, 0.6, 0.6],
    [0.7, 0.7, 0.7],
    [0.8, 0.8, 0.8],
    [0.9, 0.9, 0.9],
    [1.0, 1.0, 1.0],
    [0.55, 0.45, 0.4],
    [0.45, 0.35, 0.3],
    [0.3, 0.4, 0.5],
    [0.35, 0.45, 0.3],
    [0.6, 0.55, 0.4],
    [0.25, 0.3, 0.45],
    [0.5, 0.3, 0.35],
    [0.6, 0.2, 0.2],
    [0.2, 0.6, 0.2],
    [0.2, 0.2, 0.6],
    [0.6, 0.6, 0.2],
    [0.2, 0.6, 0.6],
    [0.6, 0.2, 0.6],
];

/// A kind of film: its name, ffmpeg's primaries, transfer and matrix with their code points (ITU-T H.273), its bits, and
/// how it is coded.
struct Kind {
    name: &'static str,
    primaries: (&'static str, u8),
    transfer: (&'static str, u8),
    matrix: &'static str,
    bits: u32,
    full: bool,
    interlaced: bool,
}

/// A film of [`NUMBERS`], `size` large.
fn film(ffmpeg: &Path, dir: &Path, kind: &Kind, (width, height): (usize, usize)) -> PathBuf {
    let (red, blue) = match kind.matrix {
        "bt2020nc" => (0.2627, 0.0593),
        _ => (0.2126, 0.0722),
    };
    let top = f64::from((1u32 << kind.bits) - 1);
    let unit = f64::from(1u32 << (kind.bits - 8));
    let codes = NUMBERS.map(|[r, g, b]| {
        let y = red * r + (1.0 - red - blue) * g + blue * b;
        let (cb, cr) = ((b - y) / (2.0 - 2.0 * blue), (r - y) / (2.0 - 2.0 * red));
        if kind.full {
            [y * top, cb * top + 128.0 * unit, cr * top + 128.0 * unit]
        } else {
            [16.0 + 219.0 * y, 128.0 + 224.0 * cb, 128.0 + 224.0 * cr].map(|code| code * unit)
        }
    });
    let mut picture = Vec::new();
    for (plane, part) in [(0, 1), (1, 2), (2, 2)] {
        let (across, down) = (width / part, height / part);
        for (x, y) in (0..down).flat_map(|y| (0..across).map(move |x| (x, y))) {
            let code = codes[y * 4 / down * 6 + x * 6 / across][plane]
                .round()
                .min(top) as u16;
            if kind.bits == 8 {
                picture.push(code as u8);
            } else {
                picture.extend(code.to_le_bytes());
            }
        }
    }
    let path = dir.join(format!("{}-{height}.mov", kind.name));
    let range = if kind.full { "pc" } else { "tv" };
    let order = if kind.interlaced { "tff" } else { "prog" };
    let tags = format!(
        "setparams=range={range}:color_primaries={}:color_trc={}:colorspace={}:field_mode={order}",
        kind.primaries.0, kind.transfer.0, kind.matrix
    );
    let mut coded = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-color_range", range])
        .args(["-f", "rawvideo", "-r", "30000/1001"])
        .args(["-s", &format!("{width}x{height}"), "-pix_fmt"])
        .arg(if kind.bits == 8 {
            "yuv420p"
        } else {
            "yuv420p10le"
        })
        .args(["-i", "-", "-vf", &tags, "-c:v", "libx264", "-crf", "4"])
        .args(if kind.interlaced {
            &["-flags", "+ildct+ilme"][..]
        } else {
            &[]
        })
        .arg(&path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut raw = coded.stdin.take().unwrap();
    for _ in 0..12 {
        raw.write_all(&picture).unwrap();
    }
    drop(raw);
    assert!(coded.wait().unwrap().success(), "{}", kind.name);
    path
}

/// The same numbers as a still: a PNG that gives its colours by the film's code points.
fn still(dir: &Path, kind: &Kind) -> Vec<[f64; 3]> {
    let path = dir.join(format!("{}.png", kind.name));
    let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), 24, 1);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Sixteen);
    let mut writer = encoder.write_header().unwrap();
    let codes = [kind.primaries.1, kind.transfer.1, 0, 1];
    writer
        .write_chunk(png::chunk::ChunkType(*b"cICP"), &codes)
        .unwrap();
    let numbers = NUMBERS.iter().flatten();
    let numbers = numbers.flat_map(|number| ((number * 65_535.0).round() as u16).to_be_bytes());
    writer
        .write_image_data(&numbers.collect::<Vec<u8>>())
        .unwrap();
    writer.finish().unwrap();
    let shown = disccraft_photo::load_image(&path).unwrap();
    let pixels = shown.rgba.as_chunks::<4>().0.iter();
    pixels
        .map(|&[r, g, b, _]| [r, g, b].map(f64::from))
        .collect()
}

/// The middles of the squares of an RGB picture whose film fills the rows from `top` to `bottom`.
fn squares(rgb: &[u8], width: usize, (top, bottom): (usize, usize)) -> Vec<[f64; 3]> {
    (0..24)
        .map(|at| {
            let x = (2 * (at % 6) + 1) * width / 12;
            let y = top + (2 * (at / 6) + 1) * (bottom - top) / 8;
            let pixel = &rgb[(y * width + x) * 3..][..3];
            [pixel[0], pixel[1], pixel[2]].map(f64::from)
        })
        .collect()
}

/// What ffmpeg reads of the fourth picture of the stream `es`, a disc's of `matrix`, as RGB.
fn read(ffmpeg: &Path, es: &Path, (width, height): (usize, usize), matrix: &str) -> Vec<u8> {
    let filter = format!(
        "select=eq(n\\,3),scale=in_color_matrix={matrix}:in_range=tv:out_range=pc:\
         flags=accurate_rnd+full_chroma_int"
    );
    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(es)
        .args([
            "-vf",
            &filter,
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.stdout.len(),
        width * height * 3,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// The stream of `size` made of `film`.
fn disc(
    film: &Path,
    size: (u32, u32),
    codec: HdCodec,
    (best, interlaced): (bool, bool),
) -> PathBuf {
    let es = film.with_extension(format!("{}-{codec:?}-{best}-{interlaced}", size.1));
    let options = HdOptions {
        width: size.0,
        height: size.1,
        fps_num: 30_000,
        fps_den: 1001,
        target_kbps: 20_000,
        max_kbps: 30_000,
        codec,
        quality: 5,
        rendering: Rendering {
            max_quality: best,
            frame_blend: false,
        },
        mode: RateMode::Vbr,
        interlaced,
        wide: false,
    };
    transcode_h264(film, &es, &es.with_extension("idx"), &options, &mut |_| {}).unwrap();
    es
}

#[test]
fn a_film_looks_the_same_everywhere_and_as_a_still() {
    let Some(ffmpeg) = ffmpeg() else {
        println!("skipped: ffmpeg not found");
        return;
    };
    let dir = TempDir::new("wide-colours").unwrap();
    let bt2020 = ("bt2020", 9);
    let of = |name, primaries, transfer, matrix, bits| Kind {
        name,
        primaries,
        transfer,
        matrix,
        bits,
        full: false,
        interlaced: false,
    };
    let hlg = ("arib-std-b67", 18);
    let pq = ("smpte2084", 16);
    let p3 = ("smpte432", 12);
    let mut worst = 0.0_f64;
    for kind in [
        of("hlg", bt2020, hlg, "bt2020nc", 10),
        of("pq", bt2020, pq, "bt2020nc", 10),
        of("sdr-bt2020", bt2020, ("bt2020-10", 14), "bt2020nc", 10),
        of("sdr-p3", p3, ("bt709", 1), "bt709", 8),
        of("pq-p3", p3, pq, "bt2020nc", 10),
        Kind {
            full: true,
            ..of("hlg-full", bt2020, hlg, "bt2020nc", 10)
        },
        Kind {
            interlaced: true,
            ..of("hlg-fields", bt2020, hlg, "bt2020nc", 10)
        },
        of("ordinary", ("bt709", 1), ("bt709", 1), "bt709", 8),
    ] {
        let want = still(&dir, &kind);
        let ordinary = kind.name == "ordinary";
        if ordinary {
            // The numbers themselves.
            assert_eq!(
                want,
                NUMBERS.map(|numbers| numbers.map(|number| (number * 255.0).round()))
            );
        }
        let mut check = |what: &str, got: Vec<[f64; 3]>| {
            for (at, (got, want)) in got.iter().zip(&want).enumerate() {
                for (got, want) in got.iter().zip(want) {
                    let off = (got - want).abs();
                    worst = worst.max(off);
                    // (The film's 8 or 10 bits, the conversion's grid, and the coded picture's 8.)
                    assert!(
                        off <= 9.0,
                        "{} {what}, square {at}: {got} for {want}",
                        kind.name
                    );
                }
            }
        };
        let sd = film(&ffmpeg, &dir, &kind, (720, 480));
        assert_eq!(has_wide_colours(&sd), !ordinary, "{}", kind.name);
        let (width, height, rgb) = first_frame(&sd).unwrap();
        assert_eq!((width, height), (720, 480));
        // (Square pixels on a 4:3 screen: between black bars.)
        let m2v = dir.join(format!("{}.m2v", kind.name));
        let _ = transcode_video(&sd, &m2v, &TranscodeOptions::default(), &mut |_| {}).unwrap();
        let dvd = read(&ffmpeg, &m2v, (720, 480), "smpte170m");
        check("thumbnail", squares(&rgb, 720, (27, 453)));
        check("DVD", squares(&dvd, 720, (27, 453)));
        let hd = film(&ffmpeg, &dir, &kind, (1920, 1080));
        for (size, codec, best) in [
            ((1920, 1080), HdCodec::H264, false),
            ((1920, 1080), HdCodec::Mpeg2, false),
            ((1280, 720), HdCodec::H264, false),
            ((1280, 720), HdCodec::H264, true),
        ] {
            if kind.interlaced && size.1 == 720 {
                continue;
            }
            let es = disc(&hd, size, codec, (best, kind.interlaced));
            let size = (size.0 as usize, size.1 as usize);
            let shown = read(&ffmpeg, &es, size, "bt709");
            check(
                &format!("{codec:?} {size:?} {best}"),
                squares(&shown, size.0, (0, size.1)),
            );
        }
    }
    println!("at most {worst} codes off");
}

/// The MOV at `path` with a box that says its brightest pixel is of `nits` cd/m² (CTA-861.3's MaxCLL; ISO/IEC 14496-12's
/// `clli`, in the video's sample entry).
fn with_light(path: &Path, nits: u16) -> PathBuf {
    let mut data = std::fs::read(path).unwrap();
    let mut from = 0;
    let mut entry = 0..0;
    // (What the boxes around it are in: each is 12 bytes longer.)
    for name in [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"avc1",
    ] {
        let at = data[from..].windows(4).position(|code| code == name);
        let at = from + at.unwrap();
        let size = u32::from_be_bytes(data[at - 4..at].try_into().unwrap());
        data[at - 4..at].copy_from_slice(&(size + 12).to_be_bytes());
        entry = at - 4..at - 4 + size as usize;
        from = at + 4;
    }
    let mut light = 12_u32.to_be_bytes().to_vec();
    light.extend(b"clli");
    light.extend(nits.to_be_bytes());
    light.extend(400_u16.to_be_bytes());
    let _ = data.splice(entry.end..entry.end, light).count();
    // (The pictures are in front of the boxes: nothing that says where they are changes.)
    let pictures = data.windows(4).position(|code| code == b"mdat").unwrap();
    assert!(pictures < entry.start);
    let made = path.with_extension(format!("{nits}.mov"));
    std::fs::write(&made, data).unwrap();
    made
}

/// M6.1123: an HDR film that says that it has light of 4,000 cd/m² keeps what is above 600 cd/m² apart, as a thumbnail, on a
/// DVD and on a Blu-ray, in the colours of that light; one that says 1,000 or nothing stays as it was, to the byte.
#[test]
fn a_film_of_more_light_keeps_its_highlights() {
    let Some(ffmpeg) = ffmpeg() else {
        println!("skipped: ffmpeg not found");
        return;
    };
    let dir = TempDir::new("bright-film").unwrap();
    let kind = Kind {
        name: "pq",
        primaries: ("bt2020", 9),
        transfer: ("smpte2084", 16),
        matrix: "bt2020nc",
        bits: 10,
        full: false,
        interlaced: false,
    };
    let dvd = |film: &Path| {
        let m2v = film.with_extension("m2v");
        let _ = transcode_video(film, &m2v, &TranscodeOptions::default(), &mut |_| {}).unwrap();
        m2v
    };
    let silent = film(&ffmpeg, &dir, &kind, (720, 480));
    let silent_hd = film(&ffmpeg, &dir, &kind, (1920, 1080));
    let (_, _, plain) = first_frame(&silent).unwrap();
    let before = std::fs::read(dvd(&silent)).unwrap();
    assert!(!is_bright_film(&silent));
    let usual = with_light(&silent, 1000);
    assert!(has_wide_colours(&usual) && !is_bright_film(&usual));
    assert!(first_frame(&usual).unwrap().2 == plain);
    assert!(std::fs::read(dvd(&usual)).unwrap() == before);

    let bright = with_light(&silent, 4000);
    assert!(has_wide_colours(&bright) && is_bright_film(&bright));
    let color = filmcraft_color::ColorInfo {
        primaries: filmcraft_color::Primaries::Bt2020,
        transfer: filmcraft_color::Transfer::Pq,
        ..filmcraft_color::ColorInfo::SRGB_FULL
    };
    let wide = disccraft_photo::WideColours::up_to(color, Some(4000.0)).unwrap();
    let want = NUMBERS.map(|numbers| {
        let shown = wide.shown(numbers.map(|number| number as f32));
        shown.map(|value| f64::from(value * 255.0))
    });
    let hd = with_light(&silent_hd, 4000);
    let hd = |codec| disc(&hd, (1920, 1080), codec, (false, false));
    let disc = read(&ffmpeg, &dvd(&bright), (720, 480), "smpte170m");
    for (what, got) in [
        (
            "thumbnail",
            squares(&first_frame(&bright).unwrap().2, 720, (27, 453)),
        ),
        ("DVD", squares(&disc, 720, (27, 453))),
        (
            "H.264",
            squares(
                &read(&ffmpeg, &hd(HdCodec::H264), (1920, 1080), "bt709"),
                1920,
                (0, 1080),
            ),
        ),
        (
            "MPEG-2",
            squares(
                &read(&ffmpeg, &hd(HdCodec::Mpeg2), (1920, 1080), "bt709"),
                1920,
                (0, 1080),
            ),
        ),
    ] {
        for (at, (got, want)) in got.iter().zip(&want).enumerate() {
            for (got, want) in got.iter().zip(want) {
                assert!(
                    (got - want).abs() <= 9.0,
                    "{what}, square {at}: {got}, {want}"
                );
            }
        }
        // The greys of 0.7 (620 cd/m²) and 0.8 (1,600).
        assert!(got[7][1] + 5.0 < got[8][1], "{what}: {got:?}");
    }
    let white = squares(&plain, 720, (27, 453));
    assert!((white[7][1] - white[8][1]).abs() <= 1.0, "{white:?}");
}
