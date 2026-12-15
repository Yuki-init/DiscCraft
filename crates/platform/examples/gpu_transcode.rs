//! M12.54: transcodes an Annex B H.264 / HEVC stream (or an MPEG-2 elementary stream) on the graphics card, decoded and
//! scaled there by NVIDIA's decoder and coded by its encoder, to 1080p H.264 as a Blu-ray takes it, and prints how
//! fast:
//! `cargo run --release -p disccraft-platform --example gpu_transcode -- <in.h264|in.hevc|in.m2v> h264|hevc|mpeg2
//! <out.h264> [fps_num fps_den] [kbps]`.
//! (`ffmpeg -i clip.mp4 -c:v copy -bsf:v h264_mp4toannexb -an clip.h264` makes the input from an MP4.)

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};

use disccraft_transcode::hd::{GpuPicture, GpuShown, GpuShows};

/// Each picture is coded once, as it comes, `frame` (100 ns) after the one before.
struct Keep {
    frame: i64,
    frames: u64,
}

impl GpuShows for Keep {
    fn decoded(&mut self, _: i64, _: Vec<u8>) -> Result<Vec<GpuShown>, String> {
        let number = self.frames;
        self.frames += 1;
        Ok(vec![GpuShown {
            time: self.frame * number as i64,
            picture: GpuPicture::Decoded(number),
        }])
    }

    fn ended(&mut self) -> Result<Vec<GpuShown>, String> {
        Ok(Vec::new())
    }

    fn needed(&self) -> u64 {
        self.frames
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(codec), Some(output)) = (args.get(1), args.get(2), args.get(3)) else {
        println!("usage: gpu_transcode <in> h264|hevc|mpeg2 <out.h264> [fps_num fps_den] [kbps]");
        return Ok(());
    };
    let codec = match codec.as_str() {
        "hevc" => disccraft_platform::GpuSourceCodec::Hevc,
        "mpeg2" => disccraft_platform::GpuSourceCodec::Mpeg2,
        _ => disccraft_platform::GpuSourceCodec::H264,
    };
    let fps_num: u32 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(24_000);
    let fps_den: u32 = args.get(5).and_then(|v| v.parse().ok()).unwrap_or(1001);
    let kbps: u32 = args.get(6).and_then(|v| v.parse().ok()).unwrap_or(15_000);
    let config = disccraft_platform::HwVideoConfig {
        codec: disccraft_platform::HwCodec::H264,
        width: 1920,
        height: 1080,
        fps_num,
        fps_den,
        bitrate: kbps * 1000,
        max_bitrate: 40_000_000,
        buffer_bits: 30_000_000,
        gop: 24,
        b_frames: 0,
        slices: 4,
        sar: (1, 1),
        cbr: false,
        fields: None,
    };
    let place = disccraft_platform::GpuPlace {
        shown: None,
        area: [0, 0, 1920, 1080],
        turn: disccraft_platform::GpuPlace::UPRIGHT,
        colours: None,
        fields: false,
        pairs: false,
        moments: None,
        scale: None,
        film: None,
    };
    let mut transcoder = disccraft_platform::GpuTranscoder::open(codec, &config, &place)?;
    let frame = 10_000_000i64 * i64::from(fps_den) / i64::from(fps_num);
    let mut keep = Keep { frame, frames: 0 };
    let mut file = std::io::BufReader::new(std::fs::File::open(input)?);
    let mut out = std::io::BufWriter::new(std::fs::File::create(output)?);
    let started = std::time::Instant::now();
    let mut chunk = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        for packet in transcoder.push(&chunk[..read], None, &mut keep)? {
            out.write_all(&packet.data)?;
        }
    }
    for packet in transcoder.finish(&mut keep)? {
        out.write_all(&packet.data)?;
    }
    out.flush()?;
    let seconds = started.elapsed().as_secs_f64();
    let frames = keep.frames;
    println!(
        "{frames} frames in {seconds:.2} s = {:.1} fps",
        frames as f64 / seconds
    );
    Ok(())
}
