//! M6.1041: the subtitle tracks inside a video file that cannot be taken out ([`crate::embedded_subtitles`] gives those
//! that can), so that the one who puts the file on a timeline hears of them: they were left out and nothing was said.
//!
//! - Matroska: the codec names of the Matroska specifications, and tracks stored encrypted or compressed in a way that is
//!   not read.
//! - MP4 / MOV: tracks of the handlers for subtitles by their sample entries (ISO/IEC 14496-30: `wvtt`, `stpp`; QuickTime's
//!   closed captions `c608`, `c708`).
//! - Transport streams: what the programme's table says of them. A Blu-ray's text has a stream type of its own;
//!   teletext is read (M6.1127) but for its Arabic and Hebrew pages. Japanese captions are read (M6.1126) but for those in
//!   Unicode, which broadcasters do not send.

use std::path::Path;

use craft_media::isobmff;
use craft_media::matroska::TrackKind;
use craft_media::mpegts::StreamId;

use crate::embedded_subtitles::{language, mp4_language, mp4_subtitle_tracks, open, open_mp4};
use crate::teletext;
use crate::ts_streams;
use crate::ts_subtitles::{
    PRIVATE_PES, TELETEXT, caption_languages, descriptors, is_captions, language_of, subtitle_pages,
};

/// A Blu-ray's stream type for subtitles that are text.
const BLURAY_TEXT: u8 = 0x92;

/// A subtitle track inside a video file that cannot be taken out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusableSubtitle {
    /// What it is: `DVB`, `teletext`, `ARIB`, `WebVTT`, ..., or what the file calls it.
    pub format: String,
    /// The language the file names for it, as written; `None` for none, or `und`.
    pub language: Option<String>,
}

/// The subtitle tracks of the video file at `path` that cannot be taken out, in its order. Those of a DVD's program stream
/// are not listed there.
#[must_use]
pub fn unusable_subtitles(path: &Path) -> Vec<UnusableSubtitle> {
    let found = in_matroska(path)
        .or_else(|| in_mp4(path))
        .or_else(|| in_transport_stream(path));
    found.unwrap_or_default()
}

fn in_matroska(path: &Path) -> Option<Vec<UnusableSubtitle>> {
    let file = open(path, false)?;
    let tracks = file.tracks().iter();
    let left = tracks.filter(|track| {
        track.kind == TrackKind::Subtitle && crate::embedded_subtitles::format(track).is_none()
    });
    Some(
        left.map(|track| UnusableSubtitle {
            format: match track.codec_id.as_str() {
                // (One of these is stored in a way that is not read.)
                "S_DVBSUB" => "DVB".to_owned(),
                "S_ARIBSUB" => "ARIB".to_owned(),
                "S_HDMV/TEXTST" => "TextST".to_owned(),
                "S_HDMV/PGS" => "PGS".to_owned(),
                "S_VOBSUB" => "VobSub".to_owned(),
                id => {
                    let id = id.strip_prefix("S_").unwrap_or(id);
                    printable(id.strip_prefix("TEXT/").unwrap_or(id))
                }
            },
            language: language(track),
        })
        .collect(),
    )
}

/// A name in a file, as far as it can be shown.
fn printable(name: &str) -> String {
    let shown = name.chars().filter(|c| c.is_ascii_graphic() || *c == ' ');
    let shown: String = shown.take(32).collect();
    if shown.trim().is_empty() {
        "?".to_owned()
    } else {
        shown.trim().to_owned()
    }
}

fn in_mp4(path: &Path) -> Option<Vec<UnusableSubtitle>> {
    let (_, file) = open_mp4(path)?;
    let usable: Vec<usize> = mp4_subtitle_tracks(&file)
        .into_iter()
        .map(|(index, _)| index)
        .collect();
    // (A track that others name as their chapters is none.)
    let references = file.tracks.iter().flat_map(|track| track.references.iter());
    let chapters: Vec<u32> = references
        .filter(|(kind, _)| kind.0 == *b"chap")
        .flat_map(|(_, ids)| ids.iter().copied())
        .collect();
    let left = file.tracks.iter().enumerate().filter(|(index, track)| {
        let is_subtitle = track.kind == isobmff::TrackKind::Subtitle || track.handler.0 == *b"clcp";
        is_subtitle
            && !usable.contains(index)
            && !chapters.contains(&track.id)
            && !track.samples.is_empty()
    });
    Some(
        left.map(|(_, track)| UnusableSubtitle {
            format: match track.entries.first().map(|entry| entry.format.0) {
                Some([b'w', b'v', b't', b't']) => "WebVTT".to_owned(),
                Some([b's', b't', b'p', b'p']) => "TTML".to_owned(),
                Some([b'c', b'6', b'0', b'8']) => "CEA-608".to_owned(),
                Some([b'c', b'7', b'0', b'8']) => "CEA-708".to_owned(),
                Some([b'm', b'p', b'4', b's']) => "VobSub".to_owned(),
                name => printable(&String::from_utf8_lossy(&name.unwrap_or_default())),
            },
            language: mp4_language(track),
        })
        .collect(),
    )
}

fn in_transport_stream(path: &Path) -> Option<Vec<UnusableSubtitle>> {
    let head = ts_streams::head_of(path)?;
    let (_, streams) = ts_streams::programme_map(&head)?;
    let is_any = |(kind, _, info): &(u8, u16, Vec<u8>)| {
        is_captions(*kind, info) || !subtitles_of(*kind, info).is_empty()
    };
    if !streams.iter().any(is_any) {
        return Some(Vec::new());
    }
    let (source, file) = crate::ts_index::open(path)?;
    let mut left = Vec::new();
    for (kind, pid, info) in streams {
        let mut known = file.streams.iter();
        let Some(number) = known.position(|stream| stream.id == StreamId::Pid(pid)) else {
            continue;
        };
        if file
            .streams
            .get(number)
            .is_none_or(|stream| stream.units.is_empty())
        {
            continue;
        }
        left.extend(subtitles_of(kind, &info));
        if is_captions(kind, &info) {
            let languages = caption_languages(path, (&source, &file), (pid, number));
            let unread = languages.into_iter().filter(|language| !language.is_8_bit);
            left.extend(unread.map(|language| UnusableSubtitle {
                format: "ARIB".to_owned(),
                language: language_of(&language.code),
            }));
        }
    }
    Some(left)
}

/// The subtitles a programme map table says are in a stream of the type `kind` with the descriptors `info`: one for each
/// language.
fn subtitles_of(kind: u8, info: &[u8]) -> Vec<UnusableSubtitle> {
    let of = |format: &str, language: Option<&[u8]>| UnusableSubtitle {
        format: format.to_owned(),
        language: language.and_then(language_of),
    };
    match kind {
        PRIVATE_PES => {}
        BLURAY_TEXT => return vec![of("TextST", None)],
        _ => return Vec::new(),
    }
    let mut found = Vec::new();
    for (_, body) in descriptors(info).filter(|(tag, _)| *tag == TELETEXT) {
        let unread =
            subtitle_pages(body).filter(|(code, _)| teletext::Language::of(code).is_none());
        found.extend(unread.map(|(code, _)| of("teletext", Some(&code))));
    }
    found
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use disccraft_test_support::TempDir;
    use disccraft_test_support::broadcast::{Stream, arib, empty, teletext, with_streams};

    fn left(format: &str, language: Option<&str>) -> UnusableSubtitle {
        UnusableSubtitle {
            format: format.to_owned(),
            language: language.map(str::to_owned),
        }
    }

    /// M6.1041: the subtitle pages of a recording's teletext whose letters are not read are named when they have packets; the
    /// others, DVB subtitles and Japanese captions are read (M6.1125 to M6.1127), but for captions in Unicode.
    #[test]
    fn captions_of_a_recording_are_named() {
        let dir = TempDir::new("unusable-ts").unwrap();
        // (The teletext has a page of news and two of subtitles; the last stream has no packets.)
        let pages = [
            (b"ara", 1, 1, 0x00),
            (b"ara", 5, 1, 0x50),
            (b"deu", 2, 1, 0x51),
        ];
        let stream = |pid, descriptors: Vec<u8>, data: Vec<u8>| Stream {
            pid,
            descriptors,
            packets: vec![(90_000, data)],
        };
        let recording = |name: &str, captions: Vec<u8>, caption: Vec<u8>| {
            let mut streams = vec![
                stream(0x130, arib::DESCRIPTORS.to_vec(), captions),
                stream(
                    0x140,
                    b"\x59\x08fra\x10\0\x01\0\x01".to_vec(),
                    vec![0x20, 0, 0x0F],
                ),
                stream(0x150, teletext::descriptor(&pages), vec![0x10, 0xFF, 0x00]),
                stream(0x160, teletext::descriptor(&pages), Vec::new()),
            ];
            streams[0].packets.push((180_000, caption));
            streams[3].packets.clear();
            let path = dir.join(name);
            std::fs::write(&path, with_streams(&empty(), &streams)).unwrap();
            path
        };
        let page = left("teletext", Some("ara"));
        let management = arib::management(&[(b"jpn", 0x80)], &[]);
        let in_unicode = arib::management(&[(b"jpn", 0x84), (b"eng", 0x84)], &[]);
        let statement = || arib::statement(0, b"");
        for (name, captions, caption, unread, read) in [
            (
                "a.ts",
                management.clone(),
                management.clone(),
                vec![page.clone()],
                vec![Some("fra"), Some("deu")],
            ),
            (
                "b.ts",
                management,
                statement(),
                vec![page.clone()],
                vec![Some("jpn"), Some("fra"), Some("deu")],
            ),
            (
                "c.ts",
                in_unicode,
                statement(),
                vec![left("ARIB", Some("jpn")), page],
                vec![Some("fra"), Some("deu")],
            ),
        ] {
            let path = recording(name, captions, caption);
            assert_eq!(unusable_subtitles(&path), unread, "{name}");
            let found = crate::embedded_subtitles(&path);
            let languages: Vec<_> = found
                .iter()
                .map(|track| track.language.as_deref())
                .collect();
            assert_eq!(languages, read, "{name}");
        }
    }

    /// M6.1041: the subtitle tracks of an MKV and an MP4 of formats that are not read are named, those that are read are
    /// not.
    #[test]
    fn tracks_of_unread_formats_are_named() {
        let Some(ffmpeg) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let dir = TempDir::new("unusable-tracks").unwrap();
        let text = "1\n00:00:00,100 --> 00:00:00,900\nText\n";
        std::fs::write(dir.join("a.srt"), text).unwrap();
        let video = "-f lavfi -i testsrc2=s=160x120:r=25:d=1 -i a.srt -i a.srt -map 0 -map 1 -map 2 -c:v mpeg4";
        let languages = "-metadata:s:s:0 language=fra -metadata:s:s:1 language=deu";
        // (The name of the first one's format is written over: ffmpeg writes none of these itself.)
        for (file, codec, own, other, name) in [
            ("a.mkv", "srt", "S_TEXT/UTF8", "S_HDMV/TEXT", "HDMV/TEXT"),
            ("b.mkv", "srt", "S_TEXT/UTF8", "S_TEXT/USF\0", "USF"),
            ("a.mp4", "mov_text", "tx3g", "wvtt", "WebVTT"),
            ("b.mp4", "mov_text", "tx3g", "stpp", "TTML"),
        ] {
            let coding = format!("-v error -nostdin -y {video} -c:s {codec} {languages} {file}");
            let done = std::process::Command::new(&ffmpeg)
                .args(coding.split(' '))
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(done.success(), "{file}");
            let path = dir.join(file);
            assert_eq!(unusable_subtitles(&path), [], "{file}");
            let mut bytes = std::fs::read(&path).unwrap();
            let at = bytes
                .windows(own.len())
                .position(|window| window == own.as_bytes())
                .unwrap();
            bytes.splice(at..at + own.len(), other.bytes());
            let path = dir.join(format!("other-{file}"));
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(
                unusable_subtitles(&path),
                [left(name, Some("fra"))],
                "{file}"
            );
            assert_eq!(crate::embedded_subtitles(&path).len(), 1, "{file}");
        }
    }
}
