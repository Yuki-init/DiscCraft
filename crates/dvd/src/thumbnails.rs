//! The pictures of a menu's video thumbnails (Encore's `(%)` layers) on a disc: each thumbnail's still picture
//! (its chapter's poster frame), read from its video.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::prepare::video_frames;
use disccraft_menu::ThumbnailPicture;
use disccraft_project::{Menu, Project};
use disccraft_transcode::{FrameReader, TranscodeError};
use rayon::prelude::*;

/// One thumbnail's decoded picture (RGB24).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailFrame {
    /// The button's index.
    pub button: usize,
    /// The pixels.
    pub rgb: Vec<u8>,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
}

impl ThumbnailFrame {
    /// Makes it `size` large, as it is drawn, when that is smaller.
    fn fit(&mut self, size: (u16, u16)) {
        if usize::from(size.0) * usize::from(size.1) * 3 >= self.rgb.len() {
            return;
        }
        if let Some(rgb) = disccraft_menu::fitted_thumbnail(&self.picture(), size) {
            self.rgb = rgb;
            (self.width, self.height) = (usize::from(size.0), usize::from(size.1));
        }
    }

    /// The picture for the menu renderer.
    pub fn picture(&self) -> ThumbnailPicture<'_> {
        ThumbnailPicture {
            button: self.button,
            rgb: &self.rgb,
            width: self.width,
            height: self.height,
        }
    }
}

/// The still pictures of `menu`'s video thumbnails: the poster frame, or without one the chapter's first bright
/// (non-black) frame (Encore). A video that cannot be read leaves its thumbnail without a picture (the menu's own
/// pixels show there), as a missing picture should not stop a build.
pub fn still_thumbnails(project: &Project, menu: &Menu) -> Vec<ThumbnailFrame> {
    project
        .menu_thumbnails(menu, &|video| video_frames(project, video))
        .into_iter()
        .filter_map(|thumbnail| {
            if thumbnail.source.still {
                return still_frame(project, thumbnail.button, thumbnail.source.asset);
            }
            let asset = project.assets.get(&thumbnail.source.asset)?;
            let reader = FrameReader::open(&asset.media_file())
                .ok()?
                .on_a_disc_of(crate::prepare::disc_rate(project.settings.standard))
                .with_same_times();
            let start = thumbnail.source.start.seconds();
            let time = if thumbnail.source.poster {
                start
            } else {
                reader.first_bright_time(start).ok()?
            };
            // The picture without letterbox bars, stretched over the area (Encore).
            let least = (u32::from(thumbnail.rect.w), u32::from(thumbnail.rect.h));
            let (width, height, rgb) = reader.pictures(&[time], least).pop()?.ok()?;
            Some(ThumbnailFrame {
                button: thumbnail.button,
                rgb,
                width: usize::try_from(width).ok()?,
                height: usize::try_from(height).ok()?,
            })
        })
        .collect()
}

/// A still picture (a slideshow's first slide) for `button`'s thumbnail.
fn still_frame(
    project: &Project,
    button: usize,
    asset: disccraft_project::AssetId,
) -> Option<ThumbnailFrame> {
    let (rgb, width, height) = disccraft_menu::image_rgb(project, asset)?;
    Some(ThumbnailFrame {
        button,
        rgb,
        width,
        height,
    })
}

/// The renderer's view of `frames`.
pub(crate) fn pictures(frames: &[ThumbnailFrame]) -> Vec<ThumbnailPicture<'_>> {
    frames.iter().map(ThumbnailFrame::picture).collect()
}

/// The video thumbnails of a menu whose motion buttons play (Encore's モーションボタン): each one plays its video from
/// its still picture (the poster frame) to the video's end, then starts again from there. A still picture (a
/// slideshow's slide) stays.
pub(crate) struct MovingThumbnails {
    thumbnails: Vec<MovingThumbnail>,
    stills: Vec<ThumbnailFrame>,
    /// M6.1098: the pictures of a menu with more than [`READ_AT_ONCE`] videos, read ahead.
    ahead: Mutex<Ahead>,
}

/// M6.1098: pictures read ahead of the menu.
#[derive(Default)]
struct Ahead {
    /// The menu's frame the first of them are for.
    next: u64,
    /// Those of each thumbnail.
    pictures: Vec<VecDeque<Shown>>,
    /// Whether the last thumbnails were read last: the next ones then begin with them, whose decoders are still where they
    /// were.
    last_ones_last: bool,
}

/// A thumbnail's picture in the two fields of a frame; the second only of one whose fields are two moments. None where it
/// cannot be read.
type Shown = [Option<ThumbnailFrame>; 2];

struct MovingThumbnail {
    button: usize,
    /// M6.815: with a decoder of its own, so that the buttons of one video's chapters do not move one decoder back and
    /// forth for every frame. Only thumbnails that are not read at the same time share one ([`READ_AT_ONCE`]).
    reader: Arc<FrameReader>,
    /// The least its pictures are made, in pixels: its place in the menu.
    least: (u32, u32),
    /// The size it is drawn at; none when nothing of it is seen.
    drawn: Option<(u16, u16)>,
    /// Where it starts and loops back to, in seconds of its video.
    start: f64,
    /// How many of the disc's frames one play of it is ([`frames_of`]).
    frames: u64,
    /// The disc's frames a second (numerator, denominator).
    rate: (u32, u32),
    /// M6.958: whether the two fields of a disc's frame are two moments of it, as a title's are.
    fields: bool,
    /// How many seconds after a field's time its picture is asked for.
    late: f64,
}

/// Every thumbnail's picture in a frame of the disc, and in the frame's second field where any is another there.
pub(crate) type InFields = (Vec<ThumbnailFrame>, Option<Vec<ThumbnailFrame>>);

/// Whether the video of `thumbnail`, playing from its still picture on, is over before `seconds` and starts again.
pub(crate) fn starts_again(
    project: &Project,
    thumbnail: &disccraft_project::MenuThumbnail,
    seconds: f64,
) -> bool {
    let source = &thumbnail.source;
    let Some(asset) = project.assets.get(&source.asset).filter(|_| !source.still) else {
        return false;
    };
    let probe = disccraft_transcode::probe_video(&asset.media_file());
    let whole = probe.map_or(0.0, |video| video.seconds);
    let end = source.end.map_or(whole, |end| end.seconds().min(whole));
    end - source.start.seconds().max(0.0) < seconds
}

/// M6.1098: the most videos of a menu's buttons that are read at a time, each with a decoder of its own. With that of the
/// background it is as many as the media reader reads without dropping one's decoder (`disccraft_transcode::decoded_room`):
/// twelve videos, a few frames of each in turns, were decoded again from their key pictures each time, seven times over.
const READ_AT_ONCE: usize = 7;
/// The frames that a thumbnail's pictures are read for before they are made smaller.
const STEP: usize = 16;
/// The most frames read ahead.
const MOST_AHEAD: usize = 900;

/// The memory for the pictures read ahead, bytes.
fn memory_ahead() -> u64 {
    match disccraft_transcode::memory_for_conversions() {
        0 => 256 << 20,
        bytes => (bytes / 8).clamp(64 << 20, 1 << 30),
    }
}

impl MovingThumbnails {
    /// Opens the videos of `menu`'s thumbnails for a disc of `rate` (numerator, denominator) frames a second, each two
    /// fields when `interlaced` (a video that cannot be read leaves its thumbnail still and empty).
    pub(crate) fn open(project: &Project, menu: &Menu, rate: (u32, u32), interlaced: bool) -> Self {
        let all = project.menu_thumbnails(menu, &|video| video_frames(project, video));
        let stills = all
            .iter()
            .filter(|thumbnail| thumbnail.source.still)
            .filter_map(|thumbnail| still_frame(project, thumbnail.button, thumbnail.source.asset))
            .collect();
        let mut thumbnails: Vec<MovingThumbnail> = Vec::new();
        // Each file's readers, and how many of them those have that are read at the same time.
        let mut readers: HashMap<PathBuf, (Vec<Arc<FrameReader>>, usize)> = HashMap::new();
        for thumbnail in all.into_iter().filter(|found| !found.source.still) {
            let Some(asset) = project.assets.get(&thumbnail.source.asset) else {
                continue;
            };
            if thumbnails.len().is_multiple_of(READ_AT_ONCE) {
                for (_, taken) in readers.values_mut() {
                    *taken = 0;
                }
            }
            let file = asset.media_file().into_owned();
            let (opened, taken) = readers.entry(file.clone()).or_default();
            let reader = match opened.get(*taken) {
                Some(reader) => reader.clone(),
                None => {
                    let Ok(reader) = FrameReader::open_own(&file) else {
                        continue;
                    };
                    let reader = reader.on_a_disc_of(rate).with_same_times();
                    // M6.1167: a film in more pictures than its own, by its own.
                    let reader = Arc::new(reader.with_the_films_own_pictures(rate, interlaced));
                    opened.push(reader.clone());
                    reader
                }
            };
            *taken = taken.saturating_add(1);
            let start = thumbnail.source.start.seconds().max(0.0);
            // Only the part the timeline plays (M6.863).
            let whole = reader.duration_seconds();
            let end = thumbnail
                .source
                .end
                .map_or(whole, |end| end.seconds().min(whole));
            let button = menu.buttons.get(thumbnail.button);
            thumbnails.push(MovingThumbnail {
                button: thumbnail.button,
                fields: interlaced && reader.has_two_moments(rate),
                late: reader.field_lateness(),
                reader,
                least: (u32::from(thumbnail.rect.w), u32::from(thumbnail.rect.h)),
                drawn: button.and_then(|button| disccraft_menu::thumbnail_size(project, button)),
                start,
                frames: frames_of(end - start, rate),
                rate,
            });
        }
        Self {
            thumbnails,
            stills,
            ahead: Mutex::default(),
        }
    }

    /// Whether the two fields of a frame show two moments of any of them.
    pub(crate) fn has_fields(&self) -> bool {
        self.thumbnails.iter().any(|thumbnail| thumbnail.fields)
    }

    /// The readers of the videos that are read at the same time.
    pub(crate) fn read_at_once(&self) -> impl Iterator<Item = &FrameReader> {
        let most = self.thumbnails.iter().take(READ_AT_ONCE);
        most.map(|thumbnail| thumbnail.reader.as_ref())
    }

    /// The thumbnails' pictures in each of the menu's frames `frames`, in that order, of a menu that goes on to the frame
    /// `end`. The thumbnails are read beside each other, each a few pictures at a time; of more than [`READ_AT_ONCE`] so
    /// many, for as many frames ahead as there is memory for, then the next ones.
    ///
    /// # Errors
    ///
    /// When the conversions are asked to stop.
    pub(crate) fn frames_at(
        &self,
        frames: Range<u64>,
        end: u64,
    ) -> Result<Vec<InFields>, TranscodeError> {
        let asked = usize::try_from(frames.end.saturating_sub(frames.start)).unwrap_or(usize::MAX);
        if self.thumbnails.len() <= READ_AT_ONCE {
            let read = self
                .thumbnails
                .par_iter()
                .map(|thumbnail| thumbnail.shown(frames.clone()).into())
                .collect();
            return Ok(self.together(&mut Ahead::of(read), asked));
        }
        let mut ahead = std::mem::take(&mut *self.ahead());
        let there = ahead.pictures.iter().map(VecDeque::len).min().unwrap_or(0);
        if ahead.next != frames.start || there < asked {
            // (What is left of them goes first.)
            ahead.pictures.clear();
            ahead = self.read_ahead(frames.start, asked, end, ahead.last_ones_last)?;
        }
        let shown = self.together(&mut ahead, asked);
        ahead.next = frames.end;
        *self.ahead() = ahead;
        Ok(shown)
    }

    fn ahead(&self) -> MutexGuard<'_, Ahead> {
        self.ahead.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the pictures of the frames from `first` on, `asked` at least, up to `end`: [`READ_AT_ONCE`] thumbnails after the
    /// others, the last ones first when `backwards`.
    fn read_ahead(
        &self,
        first: u64,
        asked: usize,
        end: u64,
        backwards: bool,
    ) -> Result<Ahead, TranscodeError> {
        let bytes: u64 = self.thumbnails.iter().map(MovingThumbnail::bytes).sum();
        let held = usize::try_from(memory_ahead() / bytes.max(1)).unwrap_or(usize::MAX);
        // A whole number of times what is asked for, so that nothing is left over at the end of them.
        let asked = asked.max(1);
        let frames = (held.min(MOST_AHEAD) / asked).max(1).saturating_mul(asked);
        let last = first.saturating_add(u64::try_from(frames).unwrap_or(u64::MAX));
        let frames = first..last.min(end.max(first));
        let mut groups: Vec<(usize, &[MovingThumbnail])> =
            self.thumbnails.chunks(READ_AT_ONCE).enumerate().collect();
        if backwards {
            groups.reverse();
        }
        let mut read = Vec::with_capacity(groups.len());
        for (number, group) in groups {
            let pictures: Result<Vec<VecDeque<Shown>>, TranscodeError> = group
                .par_iter()
                .map(|thumbnail| thumbnail.read_ahead(frames.clone()))
                .collect();
            read.push((number, pictures?));
        }
        read.sort_by_key(|(number, _)| *number);
        Ok(Ahead {
            next: first,
            pictures: read
                .into_iter()
                .flat_map(|(_, pictures)| pictures)
                .collect(),
            last_ones_last: !backwards,
        })
    }

    /// The pictures of the next `frames` frames, taken out of `ahead`: those of all thumbnails together.
    fn together(&self, ahead: &mut Ahead, frames: usize) -> Vec<InFields> {
        (0..frames)
            .map(|_| {
                let [mut first, mut second] = [self.stills.clone(), self.stills.clone()];
                for (thumbnail, pictures) in self.thumbnails.iter().zip(&mut ahead.pictures) {
                    let [one, other] = pictures.pop_front().unwrap_or_default();
                    second.extend(if thumbnail.fields { other } else { one.clone() });
                    first.extend(one);
                }
                let moved = first != second;
                (first, moved.then_some(second))
            })
            .collect()
    }
}

impl Ahead {
    fn of(pictures: Vec<VecDeque<Shown>>) -> Self {
        Self {
            pictures,
            ..Self::default()
        }
    }
}

impl MovingThumbnail {
    /// The bytes of its pictures in one frame of the menu, read ahead.
    fn bytes(&self) -> u64 {
        let (width, height) = self.drawn.unwrap_or_default();
        u64::from(width) * u64::from(height) * if self.fields { 6 } else { 3 }
    }

    /// M6.1098: its pictures in the menu's frames `frames`, made as small as they are drawn.
    fn read_ahead(&self, frames: Range<u64>) -> Result<VecDeque<Shown>, TranscodeError> {
        let Some(size) = self.drawn else {
            return Ok(frames.map(|_| Shown::default()).collect());
        };
        let mut read = VecDeque::new();
        let mut first = frames.start;
        while first < frames.end {
            if disccraft_transcode::stop_requested() {
                return Err(TranscodeError::Stopped);
            }
            let next = first.saturating_add(STEP as u64).min(frames.end);
            let mut shown = self.shown(first..next);
            shown
                .par_iter_mut()
                .flatten()
                .flatten()
                .for_each(|picture| picture.fit(size));
            read.extend(shown);
            first = next;
        }
        Ok(read)
    }

    /// Its pictures in the menu's frames `frames`.
    fn shown(&self, frames: Range<u64>) -> Vec<Shown> {
        let half = f64::from(self.rate.1) / f64::from(self.rate.0.max(1)) / 2.0;
        let times: Vec<f64> = frames
            .clone()
            .flat_map(|index| {
                let frame = self.start + loop_time(index, self.frames, self.rate);
                if self.fields {
                    vec![frame + self.late, frame + half + self.late]
                } else {
                    vec![frame]
                }
            })
            .collect();
        let mut pictures = self
            .reader
            .pictures(&times, self.least)
            .into_iter()
            .map(|picture| {
                let (width, height, rgb) = picture.ok()?;
                Some(ThumbnailFrame {
                    button: self.button,
                    rgb,
                    width: usize::try_from(width).ok()?,
                    height: usize::try_from(height).ok()?,
                })
            });
        frames
            .map(|_| {
                let first = pictures.next().flatten();
                let second = self.fields.then(|| pictures.next().flatten()).flatten();
                [first, second]
            })
            .collect()
    }
}

/// How many frames of a disc of `rate` (numerator, denominator) frames a second a thumbnail plays that has `span`
/// seconds of its video to show, at least one. M6.957: a whole number of them, the nearest: gone back by the seconds, a
/// play that was not one was now a frame longer, now one shorter, and one that was showed now and then, by a rounding
/// of the seconds, the picture after its last.
fn frames_of(span: f64, (num, den): (u32, u32)) -> u64 {
    let frames = (span * f64::from(num) / f64::from(den.max(1))).round();
    // `as`: from 1 to 2^32.
    if frames >= 1.0 {
        frames.min(f64::from(u32::MAX)) as u64
    } else {
        1
    }
}

/// How far in its video a thumbnail that plays `frames` frames, again and again, is in the menu's frame `index`, in
/// seconds.
fn loop_time(index: u64, frames: u64, (num, den): (u32, u32)) -> f64 {
    // (Small numbers: the float holds them exactly.)
    let frame = index.checked_rem(frames).unwrap_or(0) as f64;
    frame * f64::from(den) / f64::from(num.max(1))
}

#[cfg(test)]
mod tests {
    use super::{MovingThumbnails, READ_AT_ONCE, frames_of, loop_time, still_thumbnails};
    use disccraft_mpeg2venc::encoder::{Encoder, EncoderConfig, Format};
    use disccraft_project::{Link, Project};
    use std::collections::VecDeque;
    use std::sync::Arc;

    /// An NTSC elementary stream of flat pictures of these lumas.
    fn video(lumas: impl Iterator<Item = u8>) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        coded(lumas.map(|luma| vec![luma; 720 * 480]))
    }

    /// An NTSC elementary stream of grey pictures of these luma samples.
    fn coded(
        pictures: impl Iterator<Item = Vec<u8>>,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut encoder = Encoder::new(EncoderConfig {
            standard: disccraft_mpeg2venc::Standard::Ntsc,
            gop_size: 1,
            bitrate: 4_000_000,
            max_bitrate: 8_000_000,
            wide: false,
            format: Format::Sd,
            pulldown: false,
        })?;
        let mut stream = Vec::new();
        for y in pictures {
            stream.extend(encoder.encode_frame(&disccraft_mpeg2venc::Frame420 {
                width: 720,
                height: 480,
                y,
                cb: vec![128; 360 * 240],
                cr: vec![128; 360 * 240],
            })?);
        }
        stream.extend(encoder.finish());
        Ok(stream)
    }

    /// M6.863: a button's thumbnail shows the clip that plays at its chapter, trimmed and moved, and a moving one plays
    /// no more of its file than the timeline does.
    #[test]
    fn thumbnails_show_the_clips_that_play() -> Result<(), Box<dyn std::error::Error>> {
        let dir = disccraft_test_support::TempDir::new("clip-thumbnails")?;
        let (first, second) = (dir.path().join("a.m2v"), dir.path().join("b.m2v"));
        // Lighter by 2 a picture, the second file where the first is at its lightest.
        std::fs::write(&first, video((0..40).map(|n| 40 + 2 * n))?)?;
        std::fs::write(&second, video((0..40).map(|n| 140 + 2 * n))?)?;
        let mut project = Project::default();
        let (a, b) = (project.add_asset(&first)?, project.add_asset(&second)?);
        let timeline = project.add_timeline(a, None)?;
        let rate = project.settings.frame_rate();
        let found = project.timeline_mut(timeline).ok_or("no timeline")?;
        // a from its picture 10, all of it (30 frames); b behind 5 black frames, its pictures 20 to 30.
        found.more_video = vec![b];
        found.video_trims = vec![
            disccraft_project::ClipTrim {
                start: 10,
                end: None,
            },
            disccraft_project::ClipTrim {
                start: 20,
                end: Some(30),
            },
        ];
        found.video_gaps = vec![0, 5];
        let _ = project.add_chapter(timeline, rate.tick_of(20), None)?;
        let _ = project.add_chapter(timeline, rate.tick_of(35), None)?;
        project.set_poster_frame(timeline, 2, Some(rate.tick_of(39)))?;
        let menu = project.add_menu(None)?;
        for chapter in 0..3 {
            let link = Link::Timeline {
                id: timeline,
                chapter,
            };
            let area = Some(disccraft_project::Rect {
                x: 100,
                y: 60 + 120 * u16::try_from(chapter)?,
                w: 120,
                h: 90,
            });
            let button = project.add_button(menu, String::new(), area, link)?;
            project
                .menu_mut(menu)
                .and_then(|menu| menu.buttons.get_mut(button))
                .ok_or("no button")?
                .thumbnail = Some(disccraft_project::ThumbnailArea {
                x: 0,
                y: 0,
                w: 10_000,
                h: 10_000,
            });
        }
        let menu = project.menu(menu).ok_or("no menu")?.clone();
        // Video levels as full ones: (luma - 16) * 255 / 219.
        let luma = |rgb: &[u8]| -> f64 {
            let sum: f64 = rgb.iter().map(|byte| f64::from(*byte)).sum();
            sum / rgb.len().max(1) as f64 * 219.0 / 255.0 + 16.0
        };
        let near = |found: Vec<f64>, expected: &[f64]| {
            let close = found.len() == expected.len()
                && found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1.6);
            assert!(close, "{found:?}, not {expected:?}");
        };
        // Pictures 10 and 30 of the first file, 24 of the second.
        let stills = still_thumbnails(&project, &menu);
        near(
            stills.iter().map(|frame| luma(&frame.rgb)).collect(),
            &[60.0, 100.0, 188.0],
        );
        // Moving: the last one's clip ends at picture 30, 6 pictures on; then 24 again.
        let moving = MovingThumbnails::open(&project, &menu, (30_000, 1001), false);
        let last: Vec<f64> = moving
            .frames_at(0..7, 7)?
            .iter()
            .enumerate()
            .filter(|(index, _)| [0, 5, 6].contains(index))
            .filter_map(|(_, (first, second))| {
                assert!(second.is_none());
                Some(luma(&first.iter().find(|found| found.button == 2)?.rgb))
            })
            .collect();
        near(last, &[188.0, 198.0, 188.0]);
        Ok(())
    }

    /// M6.1098: of a menu with more moving buttons than are read at the same time, each shows its own pictures, and those of
    /// the next frames are read ahead, as small as they are drawn, so that a decoder goes on where it is.
    #[test]
    fn the_videos_of_many_buttons_are_read_ahead() -> Result<(), Box<dyn std::error::Error>> {
        const BUTTONS: u16 = 9;
        let dir = disccraft_test_support::TempDir::new("many-thumbnails")?;
        let film = dir.path().join("film.m2v");
        // Lighter by 2 a picture.
        std::fs::write(&film, video((0..90).map(|n| 40 + 2 * n))?)?;
        let mut project = Project::default();
        let asset = project.add_asset(&film)?;
        let timeline = project.add_timeline(asset, None)?;
        let rate = project.settings.frame_rate();
        let menu = project.add_menu(None)?;
        for number in 0..BUTTONS {
            // Every fifth picture a chapter.
            let chapter = u32::from(number);
            if chapter > 0 {
                let _ = project.add_chapter(timeline, rate.tick_of(5 * i64::from(number)), None)?;
            }
            let area = Some(disccraft_project::Rect {
                x: 60 + 200 * (number % 3),
                y: 60 + 120 * (number / 3),
                w: 120,
                h: 90,
            });
            let link = Link::Timeline {
                id: timeline,
                chapter,
            };
            let button = project.add_button(menu, String::new(), area, link)?;
            project
                .menu_mut(menu)
                .and_then(|menu| menu.buttons.get_mut(button))
                .ok_or("no button")?
                .thumbnail = Some(disccraft_project::ThumbnailArea::WHOLE);
        }
        let menu = project.menu(menu).ok_or("no menu")?.clone();
        let moving = MovingThumbnails::open(&project, &menu, (30_000, 1001), false);
        // (Two of them take turns at a reader with two others.)
        let reader = |at: usize| moving.thumbnails.get(at).map(|one| one.reader.clone());
        let same = |one, other| {
            let readers = reader(one).zip(reader(other));
            readers.is_some_and(|(one, other)| Arc::ptr_eq(&one, &other))
        };
        assert!(same(0, READ_AT_ONCE) && same(1, READ_AT_ONCE + 1) && !same(0, 1));

        let left = || moving.ahead().pictures.iter().map(VecDeque::len).min();
        for (frames, then) in [
            (0..16, 24),
            (16..32, 8),
            (32..40, 0),
            (3..19, 21),
            (30..35, 5),
        ] {
            let shown = moving.frames_at(frames.clone(), 40)?;
            assert_eq!(shown.len() as u64, frames.end - frames.start);
            for (frame, (pictures, second)) in frames.clone().zip(shown) {
                assert!(second.is_none());
                assert_eq!(pictures.len(), usize::from(BUTTONS));
                for (number, picture) in pictures.iter().enumerate() {
                    assert_eq!((picture.button, picture.width), (number, 120));
                    let middle = picture.rgb.get(45 * 120 * 3).copied().unwrap_or(0);
                    let luma = f64::from(middle) * 219.0 / 255.0 + 16.0;
                    let expected = 40.0 + 2.0 * (5 * number) as f64 + 2.0 * frame as f64;
                    let near = (luma - expected).abs() < 1.6;
                    assert!(near, "{number} in {frame}: {luma}, not {expected}");
                }
            }
            assert_eq!(left(), Some(then), "after {frames:?}");
        }
        Ok(())
    }

    /// M6.1167: of a film that its file has in more pictures (in 29.97 a second every fourth one twice), a button on a disc of
    /// the film's rate shows one after the other, and the same ones each time that it plays. (Chosen by the clock, every
    /// fourth one came twice, and the next one was left out.)
    #[test]
    fn a_film_in_a_button_is_shown_one_picture_after_the_other()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = disccraft_test_support::TempDir::new("film-thumbnail")?;
        let film = dir.path().join("film.m2v");
        // A bar goes on by 8 pixels in each picture of the film, and is back after 80 of them.
        let picture = |index: usize| -> Vec<u8> {
            let bar = 24 + index * 4 / 5 % 80 * 8;
            let line = (0..720).map(|x| {
                if (bar..bar + 16).contains(&x) {
                    235
                } else {
                    16
                }
            });
            line.cycle().take(720 * 480).collect()
        };
        std::fs::write(&film, coded((0..150).map(picture))?)?;
        let mut project = Project::default();
        let asset = project.add_asset(&film)?;
        let timeline = project.add_timeline(asset, None)?;
        let menu = project.add_menu(None)?;
        let area = Some(disccraft_project::Rect {
            x: 60,
            y: 60,
            w: 360,
            h: 240,
        });
        let link = Link::Timeline {
            id: timeline,
            chapter: 0,
        };
        let button = project.add_button(menu, String::new(), area, link)?;
        project
            .menu_mut(menu)
            .and_then(|menu| menu.buttons.get_mut(button))
            .ok_or("no button")?
            .thumbnail = Some(disccraft_project::ThumbnailArea::WHOLE);
        let menu = project.menu(menu).ok_or("no menu")?.clone();
        // Where the bar is, in the film's pictures.
        let shown = |frame: &super::ThumbnailFrame| -> Option<i64> {
            let line = frame.rgb.chunks(frame.width * 3).nth(frame.height / 2)?;
            let levels: Vec<f64> = line
                .iter()
                .step_by(3)
                .map(|byte| f64::from(*byte))
                .collect();
            let sum: f64 = levels.iter().sum();
            let middle: f64 = levels
                .iter()
                .enumerate()
                .map(|(x, v)| (x as f64 + 0.5) * v)
                .sum();
            let middle = middle / sum * 720.0 / frame.width as f64;
            Some(((middle - 32.0) / 8.0).round() as i64)
        };
        let moving = MovingThumbnails::open(&project, &menu, (24_000, 1001), false);
        let mut numbers = Vec::new();
        for frames in [0..50, 50..120, 120..180] {
            for (pictures, _) in moving.frames_at(frames, 180)? {
                numbers.push(pictures.first().and_then(shown).ok_or("no picture")?);
            }
        }
        // (It plays for 120 of the disc's frames.)
        let (first, second) = numbers.split_at(120);
        let on =
            |two: &[i64]| (two.last().unwrap_or(&0) - two.first().unwrap_or(&0)).rem_euclid(80);
        let steps: Vec<i64> = first.windows(2).map(on).collect();
        assert!(steps.iter().skip(1).all(|step| *step == 1), "{steps:?}");
        assert_eq!(first.get(..second.len()), Some(second));
        Ok(())
    }

    #[test]
    fn a_thumbnail_loops_back_to_its_poster_frame() {
        let (pal, ntsc) = ((25, 1), (30_000, 1001));
        // 13 s to play, then its start again.
        assert_eq!(frames_of(13.0, pal), 325);
        for (index, seconds) in [(0, 0.0), (125, 5.0), (324, 12.96), (325, 0.0), (327, 0.08)] {
            let found = loop_time(index, 325, pal);
            assert!((found - seconds).abs() < 1e-9, "{index}: {found}");
        }
        // A poster frame at the very end, or a broken length, stays still.
        for span in [0.0, -3.0, 0.01, f64::NAN, f64::NEG_INFINITY] {
            assert_eq!(frames_of(span, pal), 1, "{span}");
        }
        assert_eq!(frames_of(f64::INFINITY, pal), u64::from(u32::MAX));
        assert!(loop_time(70, 1, ntsc).abs() < 1e-9 && loop_time(70, 0, ntsc).abs() < 1e-9);
    }

    /// M6.957: every play of a button's video is as long as the others and has the same pictures, whether or not the
    /// video's length is a whole number of the disc's frames.
    #[test]
    fn every_play_of_a_thumbnail_is_the_same() {
        for rate in [(30_000, 1001), (25, 1), (24_000, 1001)] {
            let frame = f64::from(rate.1) / f64::from(rate.0);
            for pictures in [2_u64, 7, 10, 71, 449] {
                for more in [0.0, 1e-9, -1e-9, 0.02, 0.3, -0.3] {
                    let frames = frames_of((pictures as f64 + more) * frame, rate);
                    assert_eq!(frames, pictures, "{pictures} and {more} at {rate:?}");
                    for index in 0..3 * pictures + 2 {
                        let found = loop_time(index, frames, rate) / frame;
                        let expected = (index % pictures) as f64;
                        assert!(
                            (found - expected).abs() < 1e-6,
                            "{pictures} and {more} at {rate:?}: frame {index} shows {found}"
                        );
                    }
                }
            }
        }
    }
}
