//! Files of sound alone in a container made for video (M6.1044): what video sites give for "sound only" (`.webm`, `.mp4`),
//! voice recorders and telephones (`.3gp`, `.mov`), screen recorders with the picture left out (`.mkv`), and radio
//! recorded by a television set (`.ts`). Neither their names nor their first bytes say that they have no picture: their
//! lists of tracks do.

use std::path::Path;
use std::sync::Arc;

use craft_media::ReadSeekSource;
use craft_media::isobmff;
use craft_media::matroska::{Demuxer, OpenOptions, TrackKind};
use filmcraft_media::reader::{FileReader, SharedReader};

/// Whether the file at `path` is in a container made for video (Matroska, WebM, MP4, QuickTime, 3GP, AVI, FLV, an
/// MPEG transport stream) and has sound and no video: no disc title can be made of it, and its sound is as good as any sound
/// file's. `false` for every other file (a sound file's own formats too), and for one that cannot be read. Only its
/// headers are read. (A cover picture is not a video: these containers hold it beside their tracks.)
#[must_use]
pub fn holds_sound_alone(path: &Path) -> bool {
    let mut head = [0u8; 12];
    let is_read = std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head))
        .is_ok();
    if !is_read {
        return false;
    }
    let found = if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        matroska(path)
    } else if matches!(
        head.get(4..8),
        Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip")
    ) {
        mp4(path)
    } else if head.starts_with(b"RIFF") && head.ends_with(b"AVI ") {
        avi(path)
    } else if head.starts_with(crate::flv::SIGNATURE) {
        crate::flv::has(path).map(|(sound, video)| Tracks { sound, video })
    } else {
        transport(path)
    };
    found.is_some_and(|tracks| tracks.sound && !tracks.video)
}

/// What a file has.
struct Tracks {
    sound: bool,
    video: bool,
}

impl Tracks {
    /// Of tracks of these kinds: `Some(true)` is sound, `Some(false)` video, `None` something else.
    fn of(kinds: impl Iterator<Item = Option<bool>>) -> Self {
        let mut tracks = Self {
            sound: false,
            video: false,
        };
        for is_sound in kinds.flatten() {
            tracks.sound |= is_sound;
            tracks.video |= !is_sound;
        }
        tracks
    }
}

fn transport(path: &Path) -> Option<Tracks> {
    let head = crate::ts_streams::head_of(path)?;
    let (_, streams) = crate::ts_streams::programme_map(&head)?;
    let mut tracks = Tracks::of(streams.iter().map(|(kind, _, descriptors)| {
        if is_sound_stream(*kind, descriptors) {
            Some(true)
        } else {
            is_video(*kind).then_some(false)
        }
    }));
    // (DTS there is told by its first bytes too.)
    if !tracks.sound && !tracks.video && streams.iter().any(|stream| stream.0 == PRIVATE) {
        tracks.sound = crate::undecoded::has_private_sound(path);
    }
    Some(tracks)
}

/// Whether a stream of type `kind` is sound, as far as its programme's table says (its `descriptors` are there too).
pub(crate) fn is_sound_stream(kind: u8, descriptors: &[u8]) -> bool {
    is_sound(kind) || (kind == PRIVATE && says_sound(descriptors))
}

/// The stream type of private data in PES packets: DVB's Dolby Digital, teletext, subtitles, ….
const PRIVATE: u8 = 0x06;

/// M6.1115: whether the `descriptors` of a stream of private data say that it is sound: DVB's of Dolby Digital, Dolby
/// Digital Plus, DTS and AAC (ETSI EN 300 468, table 12), or the registration of one of them (ISO/IEC 13818-1, 2.6.8: in
/// ATSC A/52 annex A, and ETSI TS 102 114 annex G).
fn says_sound(mut descriptors: &[u8]) -> bool {
    while let [tag, length, rest @ ..] = descriptors {
        let length = usize::from(*length);
        let name = rest.get(..length).and_then(|body| body.get(..4));
        let is_sound = match tag {
            0x6A | 0x7A | 0x7B | 0x7C => true,
            0x05 => matches!(
                name,
                Some(b"AC-3" | b"EAC3" | b"DTS1" | b"DTS2" | b"DTS3" | b"DTSH")
            ),
            _ => false,
        };
        if is_sound {
            return true;
        }
        descriptors = rest.get(length..).unwrap_or_default();
    }
    false
}

fn matroska(path: &Path) -> Option<Tracks> {
    let source = ReadSeekSource::new(std::fs::File::open(path).ok()?).ok()?;
    let options = OpenOptions {
        index: false,
        verify_crc: false,
        index_limit: None,
    };
    let demuxer = Demuxer::with_options(source, options).ok()?;
    Some(Tracks::of(demuxer.tracks().iter().map(
        |track| match track.kind {
            TrackKind::Audio => Some(true),
            TrackKind::Video => Some(false),
            _ => None,
        },
    )))
}

fn mp4(path: &Path) -> Option<Tracks> {
    let source = ReadSeekSource::new(std::fs::File::open(path).ok()?).ok()?;
    let file = isobmff::open(&source).ok()?;
    Some(Tracks::of(file.tracks.iter().map(
        |track| match track.kind {
            isobmff::TrackKind::Audio => Some(true),
            isobmff::TrackKind::Video => Some(false),
            _ => None,
        },
    )))
}

fn avi(path: &Path) -> Option<Tracks> {
    let reader: SharedReader = Arc::new(FileReader::open(path).ok()?);
    let avi = crate::avi::read_avi(&reader)?;
    // (`iavs`: DV, its sound and its picture in one stream.)
    Some(Tracks::of(avi.streams.iter().map(
        |stream| match &stream.kind {
            b"auds" => Some(true),
            b"vids" | b"iavs" => Some(false),
            _ => None,
        },
    )))
}

/// Whether a transport stream's stream type is a sound's (ISO/IEC 13818-1, table 2-34; Blu-ray's and ATSC's own from
/// 0x80 on). DVB's Dolby Digital is private data (0x06), as its teletext and subtitles are: that says nothing
/// ([`says_sound`]).
fn is_sound(kind: u8) -> bool {
    matches!(
        kind,
        0x03 | 0x04 | 0x0F | 0x11 | 0x1C | 0x80..=0x87 | 0xA1 | 0xA2
    )
}

/// Whether a transport stream's stream type is a video's (the same table).
pub(crate) fn is_video(kind: u8) -> bool {
    matches!(
        kind,
        0x01 | 0x02 | 0x10 | 0x1B | 0x1E..=0x21 | 0x24 | 0x25 | 0x33 | 0x42 | 0xD1 | 0xEA
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::process::Command;

    /// M6.1115: what is private data in a transport stream is sound where its descriptors say so.
    #[test]
    fn descriptors_say_what_private_data_is() {
        for sound in [
            &[0x6A, 1, 0][..],
            &[0x7A, 0],
            &[0x0A, 4, b'e', b'n', b'g', 0, 0x7B, 5, 0, 0, 0, 0, 0],
            &[0x7C, 2, 0x51, 0],
            b"\x05\x04AC-3",
            b"\x05\x06DTS2\0\0",
        ] {
            assert!(says_sound(sound), "{sound:?}");
        }
        // Teletext, subtitles, another registration, a descriptor longer than the bytes there are, and none.
        for other in [
            &[0x56, 5, b'e', b'n', b'g', 8, 0][..],
            &[0x59, 8, b'e', b'n', b'g', 0x10, 0, 1, 0, 1],
            b"\x05\x04KLVA",
            b"\x05\x09AC",
            &[0x0A, 200, 0x6A, 0],
            &[0x6A],
            &[],
        ] {
            assert!(!says_sound(other), "{other:?}");
        }
    }

    /// M6.1044: a file of sound alone is told from a video in each container that holds either.
    #[test]
    fn sound_alone_is_told_from_a_video() {
        let Some(ffmpeg) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let dir = disccraft_test_support::TempDir::new("sound-alone").unwrap();
        let made = |name: &str, codec: &str, video: Option<&str>| {
            let file = dir.join(name);
            let mut command = Command::new(&ffmpeg);
            command.args(["-v", "error", "-nostdin", "-y"]);
            command.args(["-f", "lavfi", "-i", "sine=440:r=48000:d=1"]);
            if let Some(video) = video {
                command.args(["-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=1"]);
                command.args(["-map", "1:v", "-c:v", video, "-map", "0:a"]);
            }
            let made = command.args(["-c:a", codec]).arg(&file).status().unwrap();
            assert!(made.success(), "{name}");
            file
        };
        for (container, codec) in [
            ("mkv", "aac"),
            ("webm", "libopus"),
            ("mp4", "aac"),
            ("mov", "pcm_s16le"),
            ("3gp", "aac"),
            ("avi", "pcm_s16le"),
            ("ts", "mp2"),
        ] {
            let sound = made(&format!("sound.{container}"), codec, None);
            assert!(holds_sound_alone(&sound), "sound.{container}");
            // (WebM takes no MPEG video.)
            if container != "webm" {
                let video = made(&format!("video.{container}"), codec, Some("mpeg4"));
                assert!(!holds_sound_alone(&video), "video.{container}");
            }
        }
        // M6.1115: DVB's Dolby Digital, which its stream type does not tell from subtitles; and what nothing is made of.
        for codec in ["ac3", "eac3"] {
            let sound = dir.join(format!("{codec}.ts"));
            let mut command = Command::new(&ffmpeg);
            command.args(["-v", "error", "-nostdin", "-y"]);
            command.args(["-f", "lavfi", "-i", "sine=440:r=48000:d=1", "-c:a", codec]);
            let command = command.args(["-mpegts_flags", "+system_b"]).arg(&sound);
            assert!(command.status().unwrap().success(), "{codec}");
            let types = crate::ts_stream_types(&sound);
            assert_eq!(types, Some(vec![super::PRIVATE]), "{codec}");
            assert!(holds_sound_alone(&sound), "{codec}");
            let seconds = crate::probe_audio_seconds(&sound).unwrap();
            assert!((0.95..1.1).contains(&seconds), "{codec}: {seconds}");
            assert_eq!(crate::undecoded_alone(&sound), None, "{codec}");
        }
        let true_hd = dir.join("truehd.ts");
        let mut command = Command::new(&ffmpeg);
        command.args(["-v", "error", "-nostdin", "-y"]);
        command.args([
            "-f",
            "lavfi",
            "-i",
            "sine=440:r=48000:d=1",
            "-c:a",
            "truehd",
        ]);
        let command = command.args(["-strict", "-2"]).arg(&true_hd);
        assert!(command.status().unwrap().success());
        assert_eq!(crate::undecoded_alone(&true_hd), Some("Dolby TrueHD"));
        for (name, codec) in [("sound.wav", "pcm_s16le"), ("sound.mp2", "mp2")] {
            assert!(!holds_sound_alone(&made(name, codec, None)), "{name}");
        }
        assert!(!holds_sound_alone(&dir.join("gone.mp4")));
    }
}
