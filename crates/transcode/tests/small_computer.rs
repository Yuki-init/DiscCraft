//! M6.1054 check: on a computer with little memory free, as many videos are converted at a time as it holds, and the others
//! wait for them; the discs' streams are the same.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use disccraft_mpeg2venc::encoder::{Encoder, EncoderConfig, Format};
use disccraft_test_support::TempDir;
use disccraft_transcode::{Standard, TranscodeOptions, transcode_video};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(120);

/// A video of 30 pictures.
fn video() -> Vec<u8> {
    let mut encoder = Encoder::new(EncoderConfig {
        standard: disccraft_mpeg2venc::Standard::Ntsc,
        gop_size: 15,
        bitrate: 6_000_000,
        max_bitrate: 9_000_000,
        wide: false,
        format: Format::Sd,
        pulldown: false,
    })
    .unwrap();
    let mut stream = Vec::new();
    for picture in 0..30_usize {
        let level = |at: usize| ((at % 720 + picture * 3) / 8 % 2 * 100 + 60) as u8;
        let frame = disccraft_mpeg2venc::Frame420 {
            width: 720,
            height: 480,
            y: (0..720 * 480).map(level).collect(),
            cb: vec![128; 360 * 240],
            cr: vec![128; 360 * 240],
        };
        stream.extend(encoder.encode_frame(&frame).unwrap());
    }
    stream.extend(encoder.finish());
    stream
}

#[test]
fn conversions_at_a_time_fit_in_the_memory_that_is_free() {
    const NAME: &str = "conversions_at_a_time_fit_in_the_memory_that_is_free";
    if std::env::var_os("DISCCRAFT_MEMORY").is_none() {
        // Once more, as on a computer with 2 GB, 600 MB of them free: a conversion of this video takes about 215 MB, and no
        // more than three quarters of what is free are for them.
        let again = Command::new(std::env::current_exe().unwrap())
            .args([NAME, "--exact", "--nocapture"])
            .env("DISCCRAFT_MEMORY", "2048,600")
            .status();
        assert!(again.unwrap().success());
        return;
    }
    let dir = TempDir::new("small-computer").unwrap();
    let clip = dir.join("clip.m2v");
    std::fs::write(&clip, video()).unwrap();
    let options = TranscodeOptions {
        standard: Standard::Ntsc,
        video_bitrate: 4_000_000,
        ..TranscodeOptions::default()
    };
    let (begun, begins) = mpsc::channel();
    std::thread::scope(|scope| {
        let mut held = Vec::new();
        for number in 0..4 {
            let (go, goes) = mpsc::channel::<()>();
            held.push(go);
            let begun = begun.clone();
            let (clip, options, dir) = (&clip, &options, &dir);
            let _ = scope.spawn(move || {
                let mut first = true;
                let out = dir.join(format!("{number}.m2v"));
                transcode_video(clip, &out, options, &mut |_| {
                    if std::mem::take(&mut first) {
                        let _ = begun.send(number);
                        let _ = goes.recv_timeout(WAIT);
                    }
                })
                .unwrap();
            });
        }
        for _ in 0..2 {
            let _ = begins.recv_timeout(WAIT).unwrap();
        }
        let third = begins.recv_timeout(Duration::from_secs(1));
        assert!(third.is_err(), "the third waits: {third:?}");
        // The two go on, and then the others do.
        drop(held);
        for _ in 0..2 {
            let _ = begins.recv_timeout(WAIT).unwrap();
        }
    });
    let streams: Vec<Vec<u8>> = (0..4)
        .map(|number| std::fs::read(dir.join(format!("{number}.m2v"))).unwrap())
        .collect();
    assert!(!streams.is_empty() && streams.windows(2).all(|two| two[0] == two[1]));
}
