//! M6.1053: room for the decoded pictures of the videos that are being converted.
//!
//! The media reader keeps the pictures that it decoded ahead, up to 384 MB a file and all its files' together in 1 GB, or in
//! 4 GB where it is told (`filmcraft_codecs::gop`). When they are more, or come from more than eight files, it drops those of a
//! file that nobody has read for a moment, with their decoder, and decodes them again from their key picture. One conversion
//! never comes near it. With more at a time, whose encoders take their pictures in turns, it happened nearly all the time: the
//! scan of twelve 1080p films for a DVD, side by side, took longer than all of their conversion one after another. So there is
//! more room for as long as there are conversions; and of the videos whose key pictures are far apart, no more than eight are
//! gone over at a time. (Those of the others are near: MPEG-2, whose decoder keeps one thread busy, is converted faster with
//! more at a time.)
//!
//! M6.1054: so this is also where a conversion waits until the computer has the memory and the threads for it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use filmcraft_codecs::gop::{active_frame_budget, set_frame_budget};
use filmcraft_frame::VideoFrame;
use filmcraft_time::Tick;

use crate::TranscodeError;
use crate::machine::{memory_for_conversions, threads};
use crate::source::Source;

/// The most decoded pictures that the media reader keeps for one file, bytes.
const OF_ONE: usize = 384 << 20;
/// The most files that the media reader reads at a time without dropping the decoder of one (measured: nothing is decoded twice
/// with eight, and with nine it is).
const MOST: usize = 8;
/// The threads that one encoder of HD video keeps busy: there is another one at a time for as many.
const THREADS_OF_HD: usize = 4;
/// The threads of the processor for which there is another conversion at a time for a DVD, of a video whose key pictures are far
/// apart. (Measured with 1080p H.264: alone it keeps up to sixteen threads busy. On 32 threads, four at a time were up to a
/// quarter faster than eight, which waited for one another in the media reader; on eight threads two took as long as eight.)
const THREADS_OF_DVD: usize = 8;
/// The codecs whose key pictures are often seconds apart, as the media reader names them.
const FAR_APART: [&str; 5] = ["H.264", "HEVC", "VP8", "VP9", "AV1"];
/// How often one that waits looks whether it is to stop.
const LOOK: Duration = Duration::from_millis(100);

/// How many conversions at a time were chosen ([`set_encodes_at_a_time`]); 0: as many as the processor takes.
static AT_A_TIME: AtomicUsize = AtomicUsize::new(0);
static HELD: Mutex<Held> = Mutex::new(Held {
    conversions: 0,
    far_apart: 0,
    hd: 0,
    memory: 0,
    most_memory: 0,
    own: 0,
});
static ONE_LESS: Condvar = Condvar::new();

/// M6.1050: the most encoders of HD video that work at a time (Preferences ▸ Memory: each takes memory of its own), and
/// (M6.1054) conversions of videos whose key pictures are far apart; 0: as many as the processor takes.
pub fn set_encodes_at_a_time(most: usize) {
    AT_A_TIME.store(most, Ordering::Relaxed);
}

/// How many encoders of HD video work at a time.
pub(crate) fn hd_at_a_time() -> usize {
    hd_at_a_time_on(threads(), AT_A_TIME.load(Ordering::Relaxed))
}

/// [`hd_at_a_time`] on `threads`, when `chosen` were chosen (0: none were).
fn hd_at_a_time_on(threads: usize, chosen: usize) -> usize {
    let own = (threads / THREADS_OF_HD).clamp(1, MOST);
    if chosen == 0 { own } else { chosen.min(own) }
}

/// What a conversion makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    Dvd,
    /// HD video.
    Hd,
    /// M6.1098: a moving menu, with the videos behind it and in its buttons.
    Menu,
}

/// What a conversion takes of the computer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Needs {
    /// The videos it reads at the same time whose key pictures are far apart.
    pub(crate) far_apart: usize,
    /// What it makes.
    pub(crate) work: Work,
    /// Its memory, bytes.
    pub(crate) memory: u64,
}

impl Needs {
    /// Those of a conversion of `source` whose encoder takes about so much memory, bytes.
    pub(crate) fn of(source: &Source, work: Work, encoder: u64) -> Self {
        let video = source.info().video.as_ref();
        let far_apart =
            video.is_some_and(|video| FAR_APART.iter().any(|name| video.codec.contains(name)));
        // The pictures decoded ahead of it, with those on the way to the encoder.
        let picture = video.map_or(0, |video| {
            u64::from(video.width) * u64::from(video.height) * 3 / 2
        });
        // (A photo has one, of four bytes a pixel, which is turned or converted to one as large.)
        let pictures = if source.is_photo() { 6 } else { 125 };
        Self {
            far_apart: usize::from(far_apart),
            work,
            memory: encoder.saturating_add(picture.saturating_mul(pictures)),
        }
    }

    /// M6.1098: those of a moving menu that shows `sources` at the same time.
    pub(crate) fn of_a_menu<'a>(sources: impl Iterator<Item = &'a Source>) -> Self {
        let nothing = Self {
            far_apart: 0,
            work: Work::Menu,
            memory: 0,
        };
        sources.fold(nothing, |all, source| {
            let one = Self::of(source, Work::Menu, 0);
            Self {
                far_apart: all.far_apart.saturating_add(one.far_apart),
                memory: all.memory.saturating_add(one.memory),
                ..all
            }
        })
    }

    /// Whether a computer with so much memory `installed` (bytes; 0: not known) has enough for two of them at a time.
    pub(crate) fn twice(&self, installed: u64) -> bool {
        installed == 0 || self.memory.saturating_mul(2) <= installed / 2
    }
}

/// The conversions that there is room for.
struct Held {
    conversions: usize,
    /// Their videos whose key pictures are far apart.
    far_apart: usize,
    /// Those of them that encode HD video.
    hd: usize,
    /// Their memory, bytes.
    memory: u64,
    /// The memory there was for them when the first one began, bytes; 0: not known.
    most_memory: u64,
    /// The room for decoded pictures there was without them, bytes.
    own: usize,
}

impl Held {
    /// Whether there is room for one more, with `far_apart` at a time at most for a DVD and `hd` of HD video. There always is
    /// for one.
    fn takes(&self, needs: &Needs, (far_apart, hd): (usize, usize)) -> bool {
        let far_apart = match needs.work {
            Work::Dvd => far_apart,
            Work::Hd | Work::Menu => MOST,
        };
        self.conversions == 0
            || (needs.far_apart == 0 || self.far_apart.saturating_add(needs.far_apart) <= far_apart)
                && (needs.work != Work::Hd || self.hd < hd)
                && (self.most_memory == 0
                    || self.memory.saturating_add(needs.memory) <= self.most_memory)
    }

    fn set_room(&self) {
        set_frame_budget(room(
            self.own,
            (self.conversions, self.far_apart),
            self.most_memory,
        ));
    }
}

/// The room for the decoded pictures of `conversions` at a time, `far_apart` of them with key pictures that are, in bytes,
/// where there is `own` without them and there are `most` bytes for the conversions (0: not known): theirs comes on top of
/// what there is, unless that is more than half of `most`. (The reader also fills its room with the pictures of files that
/// are done.) Those whose key pictures are far apart have theirs at least, and so has one other file, such as one that plays.
fn room(own: usize, (conversions, far_apart): (usize, usize), most: u64) -> usize {
    if conversions == 0 {
        return own;
    }
    let all = own.saturating_add(conversions.saturating_mul(OF_ONE));
    let needed = far_apart.saturating_add(1).saturating_mul(OF_ONE);
    let half = match most {
        0 => usize::MAX,
        bytes => usize::try_from(bytes / 2).unwrap_or(usize::MAX),
    };
    all.min(needed.max(half))
}

/// How many conversions for a DVD of videos whose key pictures are far apart there are at a time, on `threads`, when `chosen`
/// were chosen (0: none were).
fn far_apart_at_a_time(threads: usize, chosen: usize) -> usize {
    match chosen {
        0 => (threads / THREADS_OF_DVD).clamp(2, MOST),
        chosen => chosen.min(MOST),
    }
}

fn held() -> MutexGuard<'static, Held> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// M6.1105: the one picture of a photo, to be held while it is converted: a large one's source does not keep it (M6.1079), and
/// it was read again for every picture of the title. None of a video.
pub(crate) fn photo_of(source: &Source) -> Option<Arc<VideoFrame>> {
    source
        .is_photo()
        .then(|| source.video_frame(Tick(0)).ok())
        .flatten()
}

/// Room for one conversion, as long as it is held: while it goes over the pictures of its video.
pub(crate) struct DecodedRoom(Needs);

impl DecodedRoom {
    /// The room for a conversion that `needs` so much, once there is some.
    ///
    /// # Errors
    ///
    /// When the conversions are asked to stop meanwhile.
    pub(crate) fn of(needs: Needs) -> Result<Self, TranscodeError> {
        let far_apart = far_apart_at_a_time(threads(), AT_A_TIME.load(Ordering::Relaxed));
        let mut held = held();
        while !held.takes(&needs, (far_apart, hd_at_a_time())) {
            crate::check_stop()?;
            held = ONE_LESS
                .wait_timeout(held, LOOK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if held.conversions == 0 {
            held.own = active_frame_budget();
            held.most_memory = memory_for_conversions();
        }
        held.conversions = held.conversions.saturating_add(1);
        held.far_apart = held.far_apart.saturating_add(needs.far_apart);
        held.hd = held.hd.saturating_add(usize::from(needs.work == Work::Hd));
        held.memory = held.memory.saturating_add(needs.memory);
        held.set_room();
        Ok(Self(needs))
    }
}

impl Drop for DecodedRoom {
    fn drop(&mut self) {
        let mut held = held();
        held.conversions = held.conversions.saturating_sub(1);
        held.far_apart = held.far_apart.saturating_sub(self.0.far_apart);
        held.hd = held.hd.saturating_sub(usize::from(self.0.work == Work::Hd));
        held.memory = held.memory.saturating_sub(self.0.memory);
        held.set_room();
        ONE_LESS.notify_all();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use filmcraft_time::Tick;

    use super::{
        Held, MOST, Needs, OF_ONE, Work, far_apart_at_a_time, hd_at_a_time_on, photo_of, room,
    };
    use crate::source::Source;

    /// M6.1105: a photo of 24 megapixels whose colours are its own (a PNG that notes its gamma) is read once for a title.
    #[test]
    fn a_large_photo_stays_while_it_is_converted() {
        let dir = disccraft_test_support::TempDir::new("transcode-large-photo").unwrap();
        let path = dir.path().join("photo.png");
        let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), 6_000, 4_000);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_source_gamma(png::ScaledFloat::new(1.0 / 1.8));
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&vec![99; 72_000_000]).unwrap();
        writer.finish().unwrap();
        assert!(crate::has_own_colours(&path));
        let source = Source::open(&path).unwrap();
        // (As much memory as that one takes, not as a video that is decoded ahead.)
        let needs = Needs::of(&source, Work::Dvd, 0).memory;
        assert!((150 << 20..300 << 20).contains(&needs), "{needs}");
        let photo = photo_of(&source);
        let picture = Arc::downgrade(&source.video_frame(Tick(0)).unwrap());
        assert!(picture.upgrade().is_some(), "read again for the next one");
        drop(photo);
        assert!(picture.upgrade().is_none(), "kept for good");
    }

    #[test]
    fn the_room_is_for_every_conversion_and_no_more_than_they_need_where_memory_is_short() {
        let own = 1 << 30;
        assert_eq!(room(own, (0, 0), 0), own);
        assert_eq!(room(own, (0, 0), 1 << 30), own);
        assert_eq!(room(own, (3, 1), 0), own + 3 * OF_ONE);
        assert_eq!(room(own, (MOST, MOST), 64 << 30), own + MOST * OF_ONE);
        assert_eq!(room(own, (4, 4), 5 << 30), 5 << 29);
        assert_eq!(room(own, (4, 4), 3 << 30), 5 * OF_ONE);
        assert_eq!(room(own, (1, 1), 1 << 30), 2 * OF_ONE);
        assert_eq!(room(own, (12, 0), 3 << 30), 3 << 29);
    }

    /// One HD encoder for every four threads, and no more than were chosen; two at a time where half of the memory holds them.
    #[test]
    fn hd_encodes_at_a_time_go_by_the_threads_and_the_memory() {
        let on = |threads| hd_at_a_time_on(threads, 0);
        assert_eq!([1, 4, 7, 8, 16, 32, 64].map(on), [1, 1, 1, 2, 4, 8, 8]);
        assert_eq!(
            [1, 3, 20].map(|chosen| hd_at_a_time_on(16, chosen)),
            [1, 3, 4]
        );
        let needs = Needs {
            far_apart: 1,
            work: Work::Hd,
            memory: 700 << 20,
        };
        assert!(!needs.twice(2 << 30) && needs.twice(4 << 30) && needs.twice(0));
    }

    /// Conversions whose decoder keeps many threads busy: two at least, and as many as were chosen up to eight.
    #[test]
    fn far_apart_ones_at_a_time_go_by_the_threads() {
        let on = |threads| far_apart_at_a_time(threads, 0);
        assert_eq!([1, 4, 8, 16, 32, 96].map(on), [2, 2, 2, 2, 4, 8]);
        assert_eq!(
            [1, 6, 20].map(|chosen| far_apart_at_a_time(8, chosen)),
            [1, 6, 8]
        );
    }

    /// As many at a time as the processor takes of their kind, and no more than the memory holds; one always.
    #[test]
    fn conversions_at_a_time_are_bounded_by_number_and_memory() {
        let needs = |far_apart, hd| Needs {
            far_apart: usize::from(far_apart),
            work: if hd { Work::Hd } else { Work::Dvd },
            memory: 4_000,
        };
        let held = |far_apart, hd, memory, most_memory| Held {
            conversions: 3,
            far_apart,
            hd,
            memory,
            most_memory,
            own: 0,
        };
        let limits = (4, 2);
        assert!(held(3, 1, 6_000, 10_000).takes(&needs(true, true), limits));
        assert!(!held(3, 1, 6_001, 10_000).takes(&needs(true, true), limits));
        assert!(!held(3, 2, 0, 10_000).takes(&needs(true, true), limits));
        assert!(held(3, 2, 0, 10_000).takes(&needs(true, false), limits));
        assert!(!held(4, 1, 0, 10_000).takes(&needs(true, false), limits));
        assert!(held(4, 1, 0, 10_000).takes(&needs(true, true), limits));
        assert!(!held(MOST, 1, 0, 10_000).takes(&needs(true, true), limits));
        assert!(held(4, 1, 0, 10_000).takes(&needs(false, true), limits));
        assert!(
            held(0, 0, 60_000, 0).takes(&needs(true, true), limits),
            "not known"
        );
        let none = Held {
            conversions: 0,
            ..held(0, 0, 0, 1)
        };
        assert!(none.takes(&needs(true, true), (0, 0)), "one always");
    }

    /// M6.1098: a moving menu counts with all of its videos, beside others and beside conversions.
    #[test]
    fn menus_at_a_time_have_no_more_videos_than_the_reader_takes() {
        let menu = |far_apart| Needs {
            far_apart,
            work: Work::Menu,
            memory: 0,
        };
        let held = |far_apart| Held {
            conversions: 1,
            far_apart,
            hd: 1,
            memory: 0,
            most_memory: 0,
            own: 0,
        };
        assert!(held(5).takes(&menu(3), (2, 1)) && !held(5).takes(&menu(4), (2, 1)));
        assert!(held(MOST).takes(&menu(0), (2, 1)) && !held(1).takes(&menu(MOST), (2, 1)));
        let none = Held {
            conversions: 0,
            ..held(0)
        };
        assert!(none.takes(&menu(MOST + 4), (2, 1)), "one always");
    }
}
