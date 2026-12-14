//! M6.1054: who goes through a media file now. Everything that asks for a file is given the one opened reader of it
//! (`crate::media_cache`), and that has one decoder, which stands in one place. A file that was played while it was converted
//! (Transcode Now, then Play) had it go back and forth, each time from the key picture before: one or two pictures a second
//! were shown, and the conversion waited for them. So a conversion and what plays in the window, and two conversions, have
//! readers of their own. One that is not used any more goes to the next that asks, while the file is still gone through:
//! opening a transport stream of hours takes seconds.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::TranscodeError;
use crate::media_cache::FileKey;
use crate::source::Source;

/// What a reader is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum For {
    Conversion,
    Window,
}

/// A file that is gone through now.
struct File {
    key: FileKey,
    /// Whether a conversion has the shared reader.
    converted: bool,
    /// How many of the window's have the shared reader: these use it together, as one shows where another will play.
    shown: usize,
    /// How many conversions there are, with the shared reader or without.
    conversions: usize,
    /// Readers that were somebody's own and that nobody uses now.
    spare: Vec<Source>,
}

static FILES: Mutex<Vec<File>> = Mutex::new(Vec::new());

fn files() -> MutexGuard<'static, Vec<File>> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Held by what goes through a file, while it does.
pub(crate) struct Reading {
    /// `None` for a file that could not be looked at.
    key: Option<FileKey>,
    reads: For,
    shares: bool,
    /// The reader it has for itself.
    own: Option<Source>,
}

/// `path` for a conversion, which goes through it from some place on.
pub(crate) fn to_convert(path: &Path) -> Result<(Source, Reading), TranscodeError> {
    open(path, For::Conversion)
}

/// `path` for what shows or plays it in the window.
pub(crate) fn to_show(path: &Path) -> Result<(Source, Reading), TranscodeError> {
    open(path, For::Window)
}

fn open(path: &Path, reads: For) -> Result<(Source, Reading), TranscodeError> {
    let mut reading = Reading::begin(FileKey::of(crate::session::resolved(path)?.as_ref()), reads);
    if reading.shares {
        return Ok((Source::open(path)?, reading));
    }
    let source = match reading.own.take() {
        Some(spare) => spare,
        None => Source::open_own(path)?,
    };
    reading.own = Some(source.clone());
    Ok((source, reading))
}

impl Reading {
    /// Notes that the file is gone through once more: with the shared reader, or with a spare one or one still to be opened.
    fn begin(key: Option<FileKey>, reads: For) -> Self {
        let mut reading = Self {
            key,
            reads,
            shares: true,
            own: None,
        };
        let Some(key) = &reading.key else {
            return reading;
        };
        let mut files = files();
        let at = files.iter().position(|file| file.key == *key);
        let at = at.unwrap_or_else(|| {
            files.push(File {
                key: key.clone(),
                converted: false,
                shown: 0,
                conversions: 0,
                spare: Vec::new(),
            });
            files.len() - 1
        });
        let Some(file) = files.get_mut(at) else {
            return reading;
        };
        reading.shares = !file.converted && (reads == For::Window || file.shown == 0);
        match reads {
            For::Conversion => {
                file.conversions += 1;
                file.converted |= reading.shares;
            }
            For::Window => file.shown += usize::from(reading.shares),
        }
        if !reading.shares {
            reading.own = file.spare.pop();
        }
        reading
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        let Some(key) = &self.key else {
            return;
        };
        // (Closed once nobody waits for the list.)
        let mut closed: Vec<Source> = self.own.take().into_iter().collect();
        let mut files = files();
        let Some(at) = files.iter().position(|file| file.key == *key) else {
            return;
        };
        if let Some(file) = files.get_mut(at) {
            match self.reads {
                For::Conversion => {
                    file.conversions = file.conversions.saturating_sub(1);
                    file.converted &= !self.shares;
                }
                For::Window => {
                    file.shown = file.shown.saturating_sub(usize::from(self.shares));
                }
            }
            file.spare.append(&mut closed);
            // Between two conversions of a file that the window shows, one is kept for the next.
            let kept = match (file.conversions, file.shown) {
                (0, 0) => 0,
                (0, _) => 1,
                _ => file.spare.len(),
            };
            closed = file.spare.split_off(kept.min(file.spare.len()));
            if file.conversions == 0 && file.shown == 0 {
                let _ = files.swap_remove(at);
            }
        }
        drop(files);
        drop(closed);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    /// A video of two pictures.
    fn video() -> Vec<u8> {
        use disccraft_mpeg2venc::encoder::{Encoder, EncoderConfig, Format};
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
        let frame = disccraft_mpeg2venc::Frame420 {
            width: 720,
            height: 480,
            y: vec![80; 720 * 480],
            cb: vec![128; 360 * 240],
            cr: vec![128; 360 * 240],
        };
        let mut stream = encoder.encode_frame(&frame).unwrap();
        stream.extend(encoder.encode_frame(&frame).unwrap());
        stream.extend(encoder.finish());
        stream
    }

    /// Whether two sources read with the same reader.
    fn same(one: &Source, other: &Source) -> bool {
        std::sync::Arc::ptr_eq(&one.media(), &other.media())
    }

    #[test]
    fn a_conversion_and_the_window_do_not_share_a_decoder() {
        let dir = disccraft_test_support::TempDir::new("readers").unwrap();
        let film = dir.path().join("film.m2v");
        std::fs::write(&film, video()).unwrap();

        let (shown, loader) = to_show(&film).unwrap();
        let (played, player) = to_show(&film).unwrap();
        assert!(same(&shown, &played), "the window's go together");
        let (first, one) = to_convert(&film).unwrap();
        let (second, other) = to_convert(&film).unwrap();
        assert!(!same(&first, &shown) && !same(&second, &shown) && !same(&first, &second));
        drop(one);
        let (third, one) = to_convert(&film).unwrap();
        assert!(same(&third, &first), "the spare one is taken");
        drop((one, other, loader, player));
        let key = FileKey::of(&film).unwrap();
        assert!(files().iter().all(|file| file.key != key));

        // The conversion begins while nothing shows the file.
        let (first, one) = to_convert(&film).unwrap();
        assert!(same(&first, &shown), "the shared one");
        let (played, player) = to_show(&film).unwrap();
        assert!(!same(&played, &first));
        drop((one, player));
        let (played, _player) = to_show(&film).unwrap();
        assert!(same(&played, &shown));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_kept_count_of() {
        let dir = disccraft_test_support::TempDir::new("readers-none").unwrap();
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "not a film").unwrap();
        assert!(to_convert(&text).is_err());
        assert!(to_show(&dir.path().join("none.mp4")).is_err());
        let key = FileKey::of(&text).unwrap();
        assert!(files().iter().all(|file| file.key != key));
    }
}
