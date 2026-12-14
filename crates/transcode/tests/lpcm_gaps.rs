//! M6.1130: LPCM in a stream that has a gap (recordings joined to one file by copying, a recorder that was paused) is heard
//! when its times say. A DVD's was played one packet after the other: after a pause of two seconds the sound was two
//! seconds early from there on, after two pauses four. ffmpeg makes the files; skipped without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use disccraft_test_support::{TempDir, ffmpeg};
use disccraft_transcode::{AudioReader, stream_was_misplayed};

const RATE: u32 = 48_000;
/// The recordings in a file, how long each is, and when the tone in it starts.
const RECORDINGS: u8 = 4;
const LENGTH: f64 = 2.002;
const TONE: f64 = 1.0;

/// When the tones in the sound of `path` start, in seconds.
fn tones(path: &Path) -> Vec<f64> {
    let reader = AudioReader::open(path).unwrap();
    // (Five seconds at a time, up to four after the last recording.)
    let part = 5 * RATE;
    let sound: Vec<f32> = (0..4)
        .flat_map(|number| {
            let start = u64::from(number * part);
            reader.read_stereo(start, part as usize, RATE).unwrap()
        })
        .collect();
    let mut found: Vec<f64> = Vec::new();
    for (at, samples) in sound.as_chunks::<2>().0.iter().enumerate() {
        let time = at as f64 / f64::from(RATE);
        if samples[0].abs() > 0.1 && found.last().is_none_or(|last| time > last + 0.5) {
            found.push(time);
        }
    }
    found
}

#[test]
fn lpcm_with_gaps_is_heard_at_its_times() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = TempDir::new("lpcm-gaps").unwrap();
    let run = |arguments: &str, out: &Path| {
        let done = std::process::Command::new(&ffmpeg)
            .args(["-v", "fatal", "-y"])
            .args(arguments.split(' '))
            .arg(out)
            .current_dir(&*dir)
            .output()
            .unwrap();
        assert!(done.status.success(), "{arguments}: {done:?}");
    };
    let m2ts = "-f mpegts -mpegts_m2ts_mode 1";
    // A DVD recorder's, a DVD's of 24 bits and one beside DTS (a concert's), and a Blu-ray's of both and of six channels;
    // and how far from its time each may be. (ffmpeg states the time of a DVD's packet up to its own length late, and no
    // more than that is told from sound without a gap: 10 ms for each of both, and the 2 ms a clock is uneven by.)
    for (name, sound, form, most) in [
        ("16.vro", "-c:a pcm_s16be", "-f dvd", 0.025),
        (
            "24.vob",
            "-c:a pcm_dvd -sample_fmt s32 -ar 96000",
            "-f dvd",
            0.015,
        ),
        (
            "dts.vob",
            "-map 1:a -c:a:0 pcm_s16be -c:a:1 dca -strict -2",
            "-f dvd",
            0.025,
        ),
        ("16.m2ts", "-c:a pcm_bluray -sample_fmt s16", m2ts, 0.001),
        (
            "24.m2ts",
            "-c:a pcm_bluray -sample_fmt s32 -ac 6",
            m2ts,
            0.001,
        ),
    ] {
        let is_dvd = form == "-f dvd";
        // (Program streams with LPCM of 24 bits or DTS are not read by a clock that runs on: docs/backlog.md.)
        let is_alone = !matches!(name, "24.vob" | "dts.vob");
        let recorded = |length: f64, out: &Path| {
            let end = TONE + 0.1;
            let tone = format!("if(between(t,{TONE},{end}),0.5*sin(2*PI*1000*t),0)");
            // (White pictures are so small that not each says its time, as on most DVDs: the media reader counts them.)
            let white = "drawbox=t=fill:c=white:enable='between(n,30,32)'";
            let picture = format!("testsrc2=s=720x480:r=30000/1001:d={length},{white}");
            let sounds = format!("aevalsrc='{tone}|{tone}':s=48000:d={length}");
            let video = "-c:v mpeg2video -b:v 4M -maxrate 7M -bufsize 1835k -g 15 -bf 2 -flags +cgop -sc_threshold 1000000000";
            run(
                &format!(
                    "-f lavfi -i {picture} -f lavfi -i {sounds} -map 0:v -map 1:a {video} {sound} {form}"
                ),
                out,
            );
        };
        let copied = |from: &str, out: &Path| {
            run(&format!("{from} -map 0:v -map 0:a -c copy {form}"), out);
        };
        let one = dir.join(name);
        recorded(LENGTH, &one);
        assert!(!stream_was_misplayed(&one), "{name}");
        assert_eq!(tones(&one).len(), 1, "{name}");
        // (Copied, its packets' times are no longer those of their first samples.)
        let long = dir.join(format!("long-{name}"));
        recorded(12.0, &long);
        let copy = dir.join(format!("copy-{name}"));
        copied(&format!("-i long-{name}"), &copy);
        assert!(!stream_was_misplayed(&copy), "{name}: without a gap");

        // (Nor do the times of two files of one, each with its own clock, say where a gap is.)
        let twice = dir.join(format!("twice-{name}"));
        std::fs::write(&twice, std::fs::read(&one).unwrap().repeat(2)).unwrap();
        let found = tones(&twice);
        assert_eq!(found.len(), 2, "{name}, twice: {found:?}");
        let off = (found[1] - LENGTH - TONE).abs();
        assert!(off < 0.0125, "{name}, twice: {found:?}");
        // (Asked after it is read: the answer is remembered.)
        assert!(!stream_was_misplayed(&twice), "{name}: twice");

        for apart in [2.0, 0.013, -0.02] {
            let case = format!("{name}, {apart} apart");
            let entry = format!("file '{name}'\nduration {:.6}\n", LENGTH + apart);
            std::fs::write(dir.join("list.txt"), entry.repeat(RECORDINGS.into())).unwrap();
            let joined = dir.join(format!("joined-{apart}-{name}"));
            copied("-f concat -safe 0 -i list.txt", &joined);
            let found = tones(&joined);
            assert_eq!(found.len(), usize::from(RECORDINGS), "{case}: {found:?}");
            for (number, found) in (0..).zip(&found) {
                let due = TONE + f64::from(number) * (LENGTH + apart);
                let off = (found - due).abs();
                assert!(off < most, "{case}: {found} instead of {due}");
            }
            // (What was made of it before is made again.)
            assert_eq!(stream_was_misplayed(&joined), is_dvd, "{case}");

            // And the first one again at its end, with a clock of its own (`copy /b`).
            if !is_alone {
                continue;
            }
            let again = dir.join(format!("again-{apart}-{name}"));
            let mut bytes = std::fs::read(&joined).unwrap();
            bytes.extend(std::fs::read(&one).unwrap());
            std::fs::write(&again, bytes).unwrap();
            let found = tones(&again);
            assert_eq!(found.len(), usize::from(RECORDINGS) + 1, "{case}, again");
            for (number, found) in (0..=RECORDINGS).zip(&found) {
                // (It follows the last picture.)
                let gaps = number.min(RECORDINGS - 1);
                let due = TONE + f64::from(number) * LENGTH + f64::from(gaps) * apart;
                let off = (found - due).abs();
                assert!(
                    off < most.max(0.0125),
                    "{case}, again: {found} instead of {due}"
                );
            }
        }
    }
}
