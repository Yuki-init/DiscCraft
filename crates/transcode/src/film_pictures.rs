//! M6.1148: the pictures of a film that is in a file of more pictures a second (24p or 25p in 50p, 59.94p or 60p, or in
//! 29.97p), on a disc of yet another rate. Each of the disc's pictures used to be the one the file shows at its time.
//! The file's pictures, though, are not at the times of the film's: each of those is there for two of them and for three in
//! turn, so on a disc of 24 pictures a second one film picture was shown twice and the next one not at all, all along (24 in
//! 60) or for half of every second (25 in 59.94). Here the film's pictures are found ([`crate::film_beat`]) and the disc's
//! each get the one of the film that is on at its time, the times being the film's own: never one twice next to one that is
//! left out.
//!
//! Where there is no rhythm for certain (video of the full rate, titles scrolling at it, a dissolve) the file's picture at
//! the time is shown, as before. A picture is never more than one of the film's away from its time, and neither the sound nor
//! the length change.
//!
//! M6.1154: so it is with film in an interlaced file (24p in 59.94i by 3:2 pulldown; 25p that an editing program put in
//! 59.94i), each of whose pictures is in two fields or three. The disc's pictures were made of the moments of single fields
//! ([`crate::deinterlace`]), which double and skip the film's in the same way, and whose other lines had to be made up. Two
//! fields of one picture of the film are all its lines: they are put together, when they fit.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use filmcraft_frame::{PixelData, VideoFrame};
use filmcraft_time::Tick;

use crate::film_beat::{AHEAD, BEFORE, Beat, Rhythm};
use crate::film_fields::{Comb, comb, comb_of, put_together};
use crate::source::Source;
use crate::stream_fields::FieldsFrom;
use crate::{TICKS_PER_SECOND, TranscodeError};

/// The most memory for the pictures read ahead, bytes (the media reader has the same ones: nothing is there twice), and the
/// fewest that are read however large they are.
const MEMORY: usize = 256 << 20;
const FEWEST_AHEAD: i64 = 8;
/// How many pictures behind the one at the disc's time may still be shown.
const BEHIND: i64 = 14;
/// How many of the disc's pictures before the first one are gone through without making them, so that a title encoded in
/// parts goes on as one encoded in one.
const LEAD: i64 = 24;
/// How far (in pictures of the film) a picture may be from the one at its time before the count starts again from that. (Of
/// film in two and three pictures the disc's are at odd tenths of one: none of them is at this edge.)
const ASTRAY: f64 = 0.4;
/// In a file, the places where it is looked for film, and how many pictures are read at each.
const PLACES: i64 = 12;
const AT_A_PLACE: i64 = 64;
/// At how many places the same film is found before the others are left out.
const ENOUGH: usize = 3;
/// The blocks a picture is cut into, across and down, and how many of those that differ most count.
const BLOCKS: (usize, usize) = (16, 9);
const MOST: usize = 8;
/// The lines of a picture that are compared.
const LINES: usize = 270;

/// What the pictures of a film are chosen from: a source's own, or (M6.1166) as much of them as the graphics card gives back
/// ([`crate::film_on_card`]).
pub(crate) trait Shots {
    /// One of them (an interlaced source's frame), and what is shown of them: one of them, or the fields of two.
    type One: Sync;
    type Whole: Clone + Sync;

    /// The one that the source shows at `time`.
    fn at(&self, time: Tick) -> Result<Self::One, TranscodeError>;

    /// How much two of them differ ([`change`]), and how much the top field of one and the bottom one of another do not fit
    /// ([`comb`]).
    fn change(one: &Self::One, other: &Self::One, lines: Lines) -> Option<f32>;
    fn comb(top: &Self::One, bottom: &Self::One) -> Option<Comb>;

    /// One of them as it is, and the fields of two put together.
    fn whole(one: &Self::One) -> Self::Whole;
    fn together(top: &Self::One, bottom: &Self::One) -> Option<Self::Whole>;

    /// The memory that all of one takes, bytes.
    fn bytes(one: &Self::One) -> usize;
}

impl Shots for Source {
    type One = Arc<VideoFrame>;
    type Whole = Arc<VideoFrame>;

    fn at(&self, time: Tick) -> Result<Arc<VideoFrame>, TranscodeError> {
        self.video_frame(time)
    }

    fn change(one: &Arc<VideoFrame>, other: &Arc<VideoFrame>, lines: Lines) -> Option<f32> {
        change(one, other, lines)
    }

    fn comb(top: &Arc<VideoFrame>, bottom: &Arc<VideoFrame>) -> Option<Comb> {
        comb(top, bottom)
    }

    fn whole(one: &Arc<VideoFrame>) -> Arc<VideoFrame> {
        Arc::clone(one)
    }

    fn together(top: &Arc<VideoFrame>, bottom: &Arc<VideoFrame>) -> Option<Arc<VideoFrame>> {
        if Arc::ptr_eq(top, bottom) {
            return Some(Arc::clone(top));
        }
        put_together(top, bottom).map(Arc::new)
    }

    fn bytes(one: &Arc<VideoFrame>) -> usize {
        bytes_of(one)
    }
}

/// The pictures a conversion shows of a source that has a film in more pictures than its own.
pub(crate) struct FilmPictures<S: Shots = Source> {
    /// The source's pictures a second (an interlaced one's fields, M6.1154), and how many of them go by for one of the
    /// disc's.
    rate: f64,
    step: f64,
    /// How far into one of its pictures the source starts: the first of them that is shown may be later ([`Source::lead`]).
    into: f64,
    beat: Beat,
    /// Of an interlaced source, whether the top field of a frame comes first.
    top_first: Option<bool>,
    /// The source's pictures (an interlaced one's frames) that are held, with their numbers; which picture or field is read
    /// next, and how many there are.
    pictures: VecDeque<(i64, S::One)>,
    next: i64,
    count: i64,
    /// The last picture that was put together of two fields, with the number of the first.
    whole: Option<(i64, Option<S::Whole>)>,
    /// Where the disc was last, in the source's pictures, and what it showed there.
    last: Option<(f64, Option<Place>)>,
}

/// A picture of the film: the source's that is shown for it, or the first of the two fields that are (the source's first or
/// last one where it has none there).
#[derive(Debug, Clone, Copy)]
struct Place {
    picture: i64,
}

/// The picture of `source` that the disc shows at `time`: the one that the source shows then, or that of its `film`.
pub(crate) fn picture_at(
    source: &Source,
    film: Option<&mut FilmPictures>,
    time: Tick,
) -> Result<Arc<VideoFrame>, TranscodeError> {
    match film.map(|film| film.picture(source, time)) {
        Some(picture) => picture?.map_or_else(|| source.video_frame(time), Ok),
        None => source.video_frame(time),
    }
}

impl<S: Shots> FilmPictures<S> {
    /// For `source` on a disc of `rate` (numerator, denominator) frames a second whose fields come `from` it; `None` where
    /// every picture of the disc is the source's at its time.
    pub(crate) fn of(source: &Source, rate: (u32, u32), from: Option<FieldsFrom>) -> Option<Self> {
        if source.has_uneven_video_timing() || source.is_photo() {
            return None;
        }
        let (stored, shown) = rates(source.path(), source_rate(source)?, rate, from)?;
        if !look(source.path()).is_uneven {
            return None;
        }
        let top_first = crate::deinterlace::field_order(source);
        Self::at(source, (stored, top_first), shown)
    }

    /// For `source` of `rate` pictures a second, or fields when it is interlaced (`top_first`), on a disc that shows `shown`.
    pub(crate) fn at(
        source: &Source,
        (rate, top_first): (f64, Option<bool>),
        shown: f64,
    ) -> Option<Self> {
        let fields = fields_a_frame(top_first.is_some());
        let length = seconds(source.info().duration);
        Some(Self {
            rate,
            step: rate / shown,
            into: (seconds(source.lead()) * rate / fields).fract() * fields,
            beat: Beat::of(rate, if top_first.is_some() { 2 } else { 1 })?,
            top_first,
            whole: None,
            pictures: VecDeque::new(),
            next: 0,
            count: (length * rate - 0.25).ceil().max(0.0) as i64,
            last: None,
        })
    }

    /// Where the source is at `time`, in its pictures.
    fn position(&self, time: Tick) -> f64 {
        seconds(time) * self.rate - self.into
    }

    /// The picture of the film in `source` that the disc shows at `time`; `None`: what the source shows then.
    pub(crate) fn picture(
        &mut self,
        source: &S,
        time: Tick,
    ) -> Result<Option<S::Whole>, TranscodeError> {
        let position = self.position(time);
        let goes_on = self
            .last
            .is_some_and(|(last, _)| position >= last && position < last + 2.0 * self.step + 2.0);
        if !goes_on {
            self.begin(source, position);
        }
        let place = match self.last {
            Some((last, place)) if last == position => place,
            _ => self.go_to(source, position),
        };
        let Some(place) = place else {
            return Ok(None);
        };
        if let Some(top_first) = self.top_first {
            let last = self.count.saturating_sub(2).max(0);
            return Ok(self.whole_picture(place.picture.clamp(0, last), top_first));
        }
        let shown = place.picture.clamp(0, self.count.saturating_sub(1).max(0));
        match self.held(shown) {
            Some(picture) => Ok(Some(S::whole(picture))),
            None => Ok(Some(S::whole(&source.at(self.middle(shown))?))),
        }
    }

    /// M6.1177: a time in the source at which it shows the first of the two fields of the disc's picture that was asked for last,
    /// when the film has one there: where the two do not fit, that one's moment is shown. The field at the disc's own time may
    /// be of the film's picture before.
    pub(crate) fn field_time(&self) -> Option<Tick> {
        let _ = self.top_first?;
        let (_, place) = self.last?;
        let field = place?.picture.clamp(0, self.count.saturating_sub(1).max(0));
        let seconds = (field as f64 + 0.5 + self.into) / self.rate;
        Some(Tick((seconds * TICKS_PER_SECOND as f64) as i64))
    }

    /// The source's picture (or frame) `number`, when it is held.
    fn held(&self, number: i64) -> Option<&S::One> {
        let mut held = self.pictures.iter();
        held.find(|(held, _)| *held == number)
            .map(|(_, picture)| picture)
    }

    /// M6.1154: the picture that the field `first` and the next one are, `top_first` in each frame; none when they are not
    /// two fields of one picture.
    fn whole_picture(&mut self, first: i64, top_first: bool) -> Option<S::Whole> {
        if let Some((known, whole)) = &self.whole
            && *known == first
        {
            return whole.clone();
        }
        let whole = self.put_together(first, top_first);
        self.whole = Some((first, whole.clone()));
        whole
    }

    fn put_together(&self, first: i64, top_first: bool) -> Option<S::Whole> {
        // The frames that the top and the bottom one of two fields, one after the other, are in.
        let frames = |first: i64| {
            let (one, next) = (first.div_euclid(2), first.saturating_add(1).div_euclid(2));
            let is_top = (first.rem_euclid(2) == 0) == top_first;
            let (top, bottom) = if is_top { (one, next) } else { (next, one) };
            Some((self.held(top)?, self.held(bottom)?))
        };
        let (top, bottom) = frames(first)?;
        let comb = |first: i64| frames(first).and_then(|(top, bottom)| S::comb(top, bottom));
        let (this, (before, after)) = rayon::join(
            || comb(first),
            || {
                rayon::join(
                    || comb(first.saturating_sub(1)),
                    || comb(first.saturating_add(1)),
                )
            },
        );
        let others: Vec<_> = [before, after].into_iter().flatten().collect();
        if !this?.is_of_one_picture(&others) {
            return None;
        }
        S::together(top, bottom)
    }

    /// Starts again at `position`.
    fn begin(&mut self, source: &S, position: f64) {
        self.last = None;
        self.pictures.clear();
        self.next = self.first_of_a_frame((position as i64).saturating_sub(BEFORE));
        self.beat.begin(self.next);
        for before in (1..=LEAD).rev() {
            let position = position - before as f64 * self.step;
            if position >= 0.0 {
                self.go_to(source, position);
            }
        }
    }

    /// The picture `number`, within the source's, or the first field of the frame that it is in.
    fn first_of_a_frame(&self, number: i64) -> i64 {
        let number = number.clamp(0, self.count);
        if self.top_first.is_some() {
            number - number % 2
        } else {
            number
        }
    }

    /// M6.1166: what is asked of the source for what the disc shows at `time`, a whole picture of it being `bytes` large: the
    /// first picture, when the disc begins there; the first that may be shown; and the last one: each by a time within it.
    pub(crate) fn asks_for(&self, time: Tick, bytes: usize) -> [Tick; 3] {
        let now = self.position(time) as i64;
        let last = now
            .saturating_add(self.ahead_of(bytes))
            .min(self.count.saturating_sub(1));
        [now.saturating_sub(BEFORE), now.saturating_sub(BEHIND), last]
            .map(|number| self.middle(self.first_of_a_frame(number)))
    }

    /// M6.1166: the picture that a progressive source shows at `time`, by a time in the middle of it.
    pub(crate) fn shown_at(&self, time: Tick) -> Tick {
        // (One that starts at that time is a little late by the rounding of both. No more than this: a picture of 59.94 a
        // second can start a 400th of one after a frame of 24, which does not show it yet.)
        let number = (self.position(time) + 0.001) as i64;
        self.middle(number.clamp(0, self.count.saturating_sub(1).max(0)))
    }

    /// What the disc shows at `position`, the one after the last.
    fn go_to(&mut self, source: &S, position: f64) -> Option<Place> {
        let now = position as i64;
        self.read_to(source, now);
        self.read_to(source, now.saturating_add(self.ahead()));
        self.let_go(now);
        let rhythm = self
            .beat
            .at(now)
            .filter(|rhythm| !rhythm.is_even())
            .or_else(|| self.rhythm_after(now));
        let before = self.last.and_then(|(_, place)| place);
        let place = rhythm.map(|rhythm| Place {
            picture: self.shown_for(&rhythm, self.film_picture(&rhythm, position, before)),
        });
        self.last = Some((position, place));
        place
    }

    /// M6.1195: the rhythm of the film that the source's first pictures are, up to `now`, where they tell none by themselves:
    /// the first one that those after them tell, within [`AHEAD`] of its start. Nothing is before them to tell it, and the
    /// first of them differ by their coding most (a still picture again just after the key picture), so the disc's first two
    /// pictures were the file's at their times: one of the film's twice, and the next one left out, in every clip that started
    /// there.
    fn rhythm_after(&self, now: i64) -> Option<Rhythm> {
        if now >= AHEAD {
            return None;
        }
        let known = self.next.min(AHEAD.saturating_add(1));
        (now.saturating_add(1)..known)
            .find_map(|later| self.beat.at(later).filter(|rhythm| !rhythm.is_even()))
    }

    /// M6.1195: whether a picture of the source's first ones has its rhythm told only by those after it
    /// ([`FilmPictures::rhythm_after`]), as a clip from its start reads them.
    fn is_told_late(&mut self, source: &S) -> bool {
        self.begin(source, 0.0);
        (0..AHEAD).any(|now| {
            self.read_to(source, now);
            self.read_to(source, now.saturating_add(self.ahead()));
            self.let_go(now);
            let told = self.beat.at(now).filter(|rhythm| !rhythm.is_even());
            told.is_none() && self.rhythm_after(now).is_some()
        })
    }

    /// What is shown for the picture `number` of `rhythm`'s film.
    fn shown_for(&self, rhythm: &Rhythm, number: i64) -> i64 {
        if self.top_first.is_some() {
            rhythm.fields_of(number)
        } else {
            rhythm.middle_of(number)
        }
    }

    /// The number of the picture of `rhythm`'s film for the disc's at `position`, the one before having shown `before`: the
    /// one that is on then, but as many on from that one as every step of the disc goes (or one more, where that is no whole
    /// number).
    fn film_picture(&self, rhythm: &Rhythm, position: f64, before: Option<Place>) -> i64 {
        let here = rhythm.in_the_film(position);
        // (There are no others before the first one and after the last.)
        let first = rhythm.film_picture(0);
        let last = rhythm.film_picture(self.count.saturating_sub(1));
        let on = (here.floor() as i64).clamp(first, last.max(first));
        let Some(before) = before else {
            return on;
        };
        // (The middle of what was shown.)
        let middle = if self.top_first.is_some() { 1.0 } else { 0.5 };
        let last = rhythm.in_the_film(before.picture as f64 + middle).floor() as i64;
        let steps = self.step / rhythm.every();
        let (least, most) = ((steps + 0.01).floor(), (steps - 0.01).ceil());
        let number = on.clamp(
            last.saturating_add(least as i64),
            last.saturating_add((most as i64).max(least as i64)),
        );
        let into = here - number as f64;
        if (-ASTRAY..1.0 + ASTRAY).contains(&into) {
            number
        } else {
            on
        }
    }

    /// Reads the source's pictures up to `last`.
    fn read_to(&mut self, source: &S, last: i64) {
        while self.next < self.count && self.next <= last {
            let Ok(picture) = source.at(self.middle(self.next)) else {
                // (What cannot be read is said when the disc comes to it.)
                self.count = self.next;
                break;
            };
            let before = self.pictures.back().map(|(_, before)| before);
            let Some(top_first) = self.top_first else {
                let change = before.and_then(|before| S::change(before, &picture, Lines::All));
                self.beat.push(change);
                self.pictures.push_back((self.next, picture));
                self.next = self.next.saturating_add(1);
                continue;
            };
            let fields = if top_first {
                [Lines::Top, Lines::Bottom]
            } else {
                [Lines::Bottom, Lines::Top]
            };
            // (M6.1166: beside one another.)
            let change = |lines| before.and_then(|before| S::change(before, &picture, lines));
            let [first, second] = fields;
            let (first, second) = rayon::join(|| change(first), || change(second));
            self.beat.push(first);
            self.beat.push(second);
            self.pictures.push_back((self.next / 2, picture));
            self.next = self.next.saturating_add(2);
        }
    }

    /// How many pictures are read ahead: fewer of large ones.
    fn ahead(&self) -> i64 {
        self.ahead_of(self.pictures.back().map_or(1, |(_, one)| S::bytes(one)))
    }

    /// [`FilmPictures::ahead`] of pictures of `one` bytes each.
    fn ahead_of(&self, one: usize) -> i64 {
        let most = i64::try_from(MEMORY / one.max(1)).unwrap_or(AHEAD);
        // (Two fields a frame.)
        let each = if self.top_first.is_some() { 2 } else { 1 };
        most.saturating_mul(each).clamp(FEWEST_AHEAD, AHEAD)
    }

    /// Lets go of what is not needed from the picture `now` on.
    fn let_go(&mut self, now: i64) {
        self.beat.forget_before(now);
        let mut behind = now.saturating_sub(BEHIND);
        if self.top_first.is_some() {
            behind /= 2;
        }
        while self.pictures.len() > 1
            && let Some((number, _)) = self.pictures.front()
            && *number < behind
        {
            self.pictures.pop_front();
        }
    }

    /// The middle of the time that the source shows its picture `number` for, or the frame whose first field has it.
    fn middle(&self, number: i64) -> Tick {
        let half = if self.top_first.is_some() { 1.0 } else { 0.5 };
        let seconds = (number as f64 + half + self.into) / self.rate;
        Tick((seconds * TICKS_PER_SECOND as f64) as i64)
    }
}

fn seconds(time: Tick) -> f64 {
    time.0 as f64 / TICKS_PER_SECOND as f64
}

/// How many pictures (frames of an interlaced one) a second the file of `source` has.
fn source_rate(source: &Source) -> Option<f64> {
    let rate = source.info().video.as_ref()?.frame_rate;
    (rate.num > 0 && rate.den > 0).then(|| rate.as_f64())
}

/// The pictures a second in the file at `input` (the fields of an interlaced one), which says `said` frames, and those that a
/// disc of `rate` (numerator, denominator) frames a second shows of it, its fields coming `from` it; `None` when a film in it,
/// if there is one, has its pace on the disc by itself: each of the disc's pictures is one of the file's, or every second one.
fn rates(
    input: &Path,
    said: f64,
    rate: (u32, u32),
    from: Option<FieldsFrom>,
) -> Option<(f64, f64)> {
    let stored = stored_rate(input, said) * fields_a_frame(crate::is_interlaced(input));
    let frames = f64::from(rate.0) / f64::from(rate.1.max(1));
    let shown = match from {
        None => frames,
        Some(FieldsFrom::Frames | FieldsFrom::Moments) => frames * 2.0,
        // (Its fields as they are.)
        Some(FieldsFrom::Fields(_)) => return None,
    };
    let step = stored / shown;
    // (No film of 24 a second and no video of 25 can be in fewer than 29 without pictures of it missing.)
    let has_its_pace = [0.5, 1.0, 2.0]
        .iter()
        .any(|even| (step / even - 1.0).abs() < 0.005);
    (stored >= 28.0 && step.is_finite() && !has_its_pace).then_some((stored, shown))
}

/// How many of its pictures a file shows with each of its frames.
fn fields_a_frame(is_interlaced: bool) -> f64 {
    if is_interlaced { 2.0 } else { 1.0 }
}

/// How many pictures a second the file at `input` has, which says `said`: by their times where those say something else (a
/// Matroska file that says no rate is read as one of 25).
fn stored_rate(input: &Path, said: f64) -> f64 {
    const USUAL: [f64; 10] = [
        24_000.0 / 1001.0,
        24.0,
        25.0,
        30_000.0 / 1001.0,
        30.0,
        48_000.0 / 1001.0,
        48.0,
        50.0,
        60_000.0 / 1001.0,
        60.0,
    ];
    let found =
        crate::film_source::rate_by_times(input).filter(|found| (found / said - 1.0).abs() > 0.03);
    let Some(found) = found else {
        return said;
    };
    let off = |usual: &f64| (usual / found - 1.0).abs();
    let nearest = USUAL
        .iter()
        .min_by(|one, other| off(one).total_cmp(&off(other)));
    nearest
        .filter(|usual| off(usual) < 0.002)
        .copied()
        .unwrap_or(found)
}

/// What a file has of film.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    /// The pictures a second of the film (numerator, denominator) that is in most of it, when it is known.
    film: Option<(u32, u32)>,
    /// Whether the pictures of some of it are in more of the file's than others.
    is_uneven: bool,
}

/// Looks for film in the video at `input`, here and there. What is found is remembered.
fn look(input: &Path) -> Look {
    const FACT: &str = "film in more pictures";
    if let Some(known) = crate::media_cache::fact(FACT, input) {
        return read(&known);
    }
    let found = look_now(input).unwrap_or(Look {
        film: None,
        is_uneven: false,
    });
    crate::media_cache::remember(FACT, input, &written(found));
    found
}

fn written(look: Look) -> String {
    let (num, den) = look.film.unwrap_or((0, 1));
    format!("{num}/{den} {}", u8::from(look.is_uneven))
}

fn read(known: &str) -> Look {
    let (film, uneven) = known.split_once(' ').unwrap_or((known, ""));
    let film = film
        .split_once('/')
        .and_then(|(num, den)| Some((num.parse().ok()?, den.parse().ok()?)))
        .filter(|(num, den): &(u32, u32)| *num > 0 && *den > 0);
    Look {
        film,
        is_uneven: uneven == "1",
    }
}

fn look_now(input: &Path) -> Option<Look> {
    // (A reader of its own: the monitor's, which may be playing the file, stays where it is.)
    let source = Source::open_own(input).ok()?;
    let top_first = crate::deinterlace::field_order(&source);
    let rate = stored_rate(input, source_rate(&source)?) * fields_a_frame(top_first.is_some());
    let mut film = FilmPictures::at(&source, (rate, top_first), rate)?;
    let mut found: Vec<Rhythm> = Vec::new();
    for start in places(film.count) {
        // (An interlaced file is read a frame at a time.)
        let start = if top_first.is_some() {
            start - start % 2
        } else {
            start
        };
        film.pictures.clear();
        film.next = start;
        film.beat.begin(start);
        let end = start.saturating_add(AT_A_PLACE - 1).min(film.count - 1);
        for picture in start..=end {
            film.read_to(&source, picture);
            film.let_go(start.max(picture.saturating_sub(BEFORE)));
        }
        let middle = start.saturating_add(end.saturating_sub(start) / 2);
        found.extend(film.beat.at(middle));
        if found.len() >= ENOUGH {
            break;
        }
    }
    let count = |rhythm: &Rhythm| {
        found
            .iter()
            .filter(|other| other.rate == rhythm.rate)
            .count()
    };
    Some(Look {
        film: found
            .iter()
            .max_by_key(|rhythm| count(rhythm))
            .map(|rhythm| rhythm.rate),
        is_uneven: found.iter().any(|rhythm| !rhythm.is_even()),
    })
}

/// The first pictures of the places where a file of `count` is looked at.
fn places(count: i64) -> Vec<i64> {
    let last = count.saturating_sub(AT_A_PLACE).max(0);
    let places = (count / AT_A_PLACE).clamp(1, PLACES);
    (0..places)
        .map(|place| last.saturating_mul(place) / (places - 1).max(1))
        .collect()
}

/// M6.1148: whether the video at `input` has a film whose pictures are in two and three of its own in turn (24p or 25p in
/// 50p, 59.94p or 60p; M6.1154: or in the fields of 59.94i), and goes on a disc of `rate` (numerator, denominator) frames a
/// second, `interlaced` or not, whose pictures are at other times than the file's. One of the film's was shown twice and the
/// next one left out, over and over (the conversions' caches make those again). The answer takes some hundred pictures of
/// the file, once.
#[must_use]
pub fn has_film_in_more_pictures(input: &Path, rate: (u32, u32), interlaced: bool) -> bool {
    let Ok(video) = crate::probe_video(input) else {
        return false;
    };
    let disc = f64::from(rate.0) / f64::from(rate.1.max(1));
    let from = interlaced
        .then(|| FieldsFrom::at(input, video.fps, disc))
        .flatten();
    rates(input, video.fps, rate, from).is_some() && look(input).is_uneven
}

/// M6.1195: whether the film in the video at `input` ([`has_film_in_more_pictures`]) has the rhythm of some of its first pictures
/// told only by those after them. Those were the file's at their times (the film's 0, 0 and 2 in a clip from its start), and
/// the conversions' caches make them again. The answer takes some sixty pictures of the file, once.
#[must_use]
pub fn film_is_told_late(input: &Path) -> bool {
    const FACT: &str = "film told late";
    if let Some(known) = crate::media_cache::fact(FACT, input) {
        return known == "1";
    }
    let found = told_late_now(input).unwrap_or(false);
    crate::media_cache::remember(FACT, input, if found { "1" } else { "0" });
    found
}

fn told_late_now(input: &Path) -> Option<bool> {
    // (A reader of its own, as for [`look`].)
    let source = Source::open_own(input).ok()?;
    let top_first = crate::deinterlace::field_order(&source);
    let rate = stored_rate(input, source_rate(&source)?) * fields_a_frame(top_first.is_some());
    let mut film = FilmPictures::at(&source, (rate, top_first), rate)?;
    Some(film.is_told_late(&source))
}

/// M6.1149: the pictures a second that the video at `input` has, or the fields of an interlaced one (of film with 3:2
/// pulldown, the film's); `None` for a photo, one whose pictures are at uneven times, and one that cannot be read. The answer
/// is remembered.
#[must_use]
pub fn stored_pictures(input: &Path) -> Option<f64> {
    const FACT: &str = "pictures a second";
    if let Some(known) = crate::media_cache::fact(FACT, input) {
        return known.parse().ok();
    }
    let found = stored_pictures_now(input);
    let known = found.map_or_else(|| "none".to_owned(), |found| found.to_string());
    crate::media_cache::remember(FACT, input, &known);
    found
}

fn stored_pictures_now(input: &Path) -> Option<f64> {
    if crate::film_is_pulled_down(input, (24_000, 1001)) {
        return Some(24_000.0 / 1001.0);
    }
    let source = Source::open(input).ok()?;
    if source.is_photo() || source.has_uneven_video_timing() {
        return None;
    }
    let is_interlaced = crate::is_interlaced(input);
    let pictures = stored_rate(input, source_rate(&source)?) * fields_a_frame(is_interlaced);
    (pictures.is_finite() && pictures > 0.0).then_some(pictures)
}

/// M6.1149: the pictures a second (numerator, denominator) of the film that most of the video at `input` is, when the
/// file has more of them than the film ([`has_film_in_more_pictures`]; the answer takes as long).
#[must_use]
pub fn film_in_more_pictures(input: &Path) -> Option<(u32, u32)> {
    look(input).film
}

/// The memory that `picture` takes, bytes.
fn bytes_of(picture: &VideoFrame) -> usize {
    match &picture.data {
        PixelData::Yuv8 { planes, .. } => planes.iter().map(|plane| plane.len()).sum(),
        PixelData::Yuv16 { planes, .. } => planes.iter().map(|plane| plane.len() * 2).sum(),
        PixelData::Rgba8(bytes) => bytes.len(),
        PixelData::RgbaF32(samples) => samples.len() * 16,
    }
}

/// The lines of a picture that are compared: all of them, or those of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lines {
    All,
    Top,
    Bottom,
}

/// How much the `lines` of `other` differ from those of `one`, in levels of 255: where they differ most, so that a small
/// thing that moves counts as a whole picture that does, and apart from how light they are, as a fade goes on from each of
/// the file's pictures to the next one. `None` when they cannot be compared.
fn change(one: &Arc<VideoFrame>, other: &Arc<VideoFrame>, lines: Lines) -> Option<f32> {
    if Arc::ptr_eq(one, other) {
        return Some(0.0);
    }
    if one.width != other.width || one.height != other.height {
        return None;
    }
    let width = usize::try_from(one.width).ok()?;
    let height = usize::try_from(one.height).ok()?;
    match (&one.data, &other.data) {
        (
            PixelData::Yuv8 {
                planes: [a, ..], ..
            },
            PixelData::Yuv8 {
                planes: [b, ..], ..
            },
        ) => Rows::of(width, height, lines).difference([a, b]),
        (
            PixelData::Yuv16 {
                planes: [a, ..],
                bits,
                ..
            },
            PixelData::Yuv16 {
                planes: [b, ..], ..
            },
        ) => {
            let finer = bits.clamp(&8, &16) - 8;
            let difference = Rows::of(width, height, lines).difference([a, b])?;
            Some(difference / (1_u32 << finer) as f32)
        }
        (PixelData::Rgba8(a), PixelData::Rgba8(b)) => {
            // (Four samples a pixel, one of them the same in both.)
            let difference = Rows::of(width.checked_mul(4)?, height, lines).difference([a, b])?;
            Some(difference * 4.0 / 3.0)
        }
        _ => None,
    }
}

/// M6.1166: which lines of a picture `height` high are compared, an interlaced one's being those of both fields (and those
/// that tell whether two fit): the first one's number, and how many each is from the one before.
pub(crate) fn lines_compared(height: usize, is_interlaced: bool) -> (usize, usize) {
    if is_interlaced {
        return (0, 1);
    }
    let rows = Rows::of(0, height, Lines::All);
    (rows.first, rows.apart)
}

/// M6.1166: the luma of a picture of which only some lines are there ([`lines_compared`]).
pub(crate) struct LumaLines {
    samples: Vec<u8>,
    /// How large the picture is (across, down), and which lines there are.
    size: (usize, usize),
    kept: (usize, usize),
    /// How light the lines of each kind are, once it was asked.
    lights: [OnceLock<Option<Light>>; 3],
}

impl LumaLines {
    /// `samples`: the lines `kept` of a picture of `size`, one after another.
    pub(crate) fn new(samples: Vec<u8>, size: (usize, usize), kept: (usize, usize)) -> Self {
        Self {
            samples,
            size,
            kept,
            lights: [const { OnceLock::new() }; 3],
        }
    }

    /// [`change`] from this one to `other`.
    pub(crate) fn change(&self, other: &Self, lines: Lines) -> Option<f32> {
        let (width, height) = self.size;
        let rows = Rows {
            kept: self.kept,
            ..Rows::of(width, height, lines)
        };
        let light = |one: &Self| {
            let of_these = one.lights.get(lines as usize)?;
            *of_these.get_or_init(|| rows.light(&one.samples))
        };
        let lights = [light(self)?, light(other)?];
        rows.difference_in([&self.samples, &other.samples], lights)
    }

    /// [`comb`] of this one's top field and the bottom field of `bottom`, where all lines are there.
    pub(crate) fn comb(&self, bottom: &Self) -> Option<Comb> {
        comb_of([&self.samples, &bottom.samples], self.size, 1.0)
    }
}

/// The lines of two planes that are compared: every `apart`th of `height` from `first` on, of `width` samples each.
struct Rows {
    width: usize,
    height: usize,
    first: usize,
    apart: usize,
    /// The lines that the planes have: the first one's number, and how many each is from the one before.
    kept: (usize, usize),
}

/// How light a plane is: the mean of its samples, and how far they are from it.
#[derive(Clone, Copy)]
struct Light {
    mean: f64,
    spread: f64,
}

/// The fixed-point unit of what makes one plane as light as another.
const UNIT: f64 = 4096.0;

impl Rows {
    fn of(width: usize, height: usize, lines: Lines) -> Self {
        let (first, apart) = if lines == Lines::All {
            let apart = (height / LINES).max(1);
            (apart / 2, apart)
        } else {
            // (A field's are every second one.)
            let apart = (height / 2 / LINES).max(1);
            (
                apart / 2 * 2 + usize::from(lines == Lines::Bottom),
                apart * 2,
            )
        };
        Self {
            width,
            height,
            first,
            apart,
            kept: (0, 1),
        }
    }

    /// The numbers of the lines.
    fn numbers(&self) -> impl Iterator<Item = usize> {
        (self.first..self.height).step_by(self.apart)
    }

    /// Line `row` of `plane`.
    fn line<'a, T>(&self, plane: &'a [T], row: usize) -> Option<&'a [T]> {
        let (first, apart) = self.kept;
        let start = (row.checked_sub(first)? / apart.max(1)).checked_mul(self.width)?;
        plane.get(start..start.checked_add(self.width)?)
    }

    fn light<T: Copy + Into<u32>>(&self, plane: &[T]) -> Option<Light> {
        let (mut sum, mut squares, mut lines) = (0_u64, 0_u64, 0_u64);
        for row in self.numbers() {
            let line = self.line(plane, row)?;
            lines += 1;
            for part in line.chunks(256) {
                let values = part.iter().map(|value| (*value).into());
                sum += u64::from(values.clone().sum::<u32>());
                // (M6.1166: 256 squares of bytes are no more than 32 bits, which takes half the time.)
                squares += if size_of::<T>() == 1 {
                    u64::from(values.map(|value| value * value).sum::<u32>())
                } else {
                    values.map(|value| u64::from(value * value)).sum()
                };
            }
        }
        let samples = (lines * u64::try_from(self.width).ok()?) as f64;
        let mean = sum as f64 / samples;
        let spread = (squares as f64 / samples - mean * mean).max(0.0).sqrt();
        mean.is_finite().then_some(Light { mean, spread })
    }

    /// How much two planes differ, a sample, in the [`MOST`] blocks where they do most.
    fn difference<T: Copy + Into<u32> + Into<i32>>(&self, [one, other]: [&[T]; 2]) -> Option<f32> {
        self.difference_in([one, other], [self.light(one)?, self.light(other)?])
    }

    /// [`Rows::difference`] of two planes that are as light as `lights` say.
    fn difference_in<T: Copy + Into<i32>>(
        &self,
        [one, other]: [&[T]; 2],
        lights: [Light; 2],
    ) -> Option<f32> {
        let (across, down) = BLOCKS;
        let wide = self.width / across;
        if wide == 0 || self.height < down {
            return None;
        }
        let lighter = lighter(lights[0], lights[1]);
        let mut sums = [[0_u64; BLOCKS.0]; BLOCKS.1];
        let mut lines = [0_u64; BLOCKS.1];
        for row in self.numbers() {
            let (one, other) = (self.line(one, row)?, self.line(other, row)?);
            let block = row * down / self.height;
            *lines.get_mut(block)? += 1;
            let blocks = one.chunks_exact(wide).zip(other.chunks_exact(wide));
            for (sum, (one, other)) in sums.get_mut(block)?.iter_mut().zip(blocks) {
                *sum += u64::from(line_difference(one, other, lighter));
            }
        }
        let mut means: Vec<f32> = Vec::with_capacity(across * down);
        for (row, lines) in sums.iter().zip(lines) {
            let samples = (lines.max(1) * u64::try_from(wide).ok()?) as f32;
            means.extend(row.iter().map(|sum| *sum as f32 / samples));
        }
        means.sort_by(|one, other| other.total_cmp(one));
        let most = means.get(..MOST)?;
        Some(most.iter().sum::<f32>() / MOST as f32)
    }
}

/// What a plane's samples are multiplied by, and what is added, to be as light as another's; `None` where they are, and where
/// the planes have nothing to do with one another.
fn lighter(one: Light, other: Light) -> Option<(i32, i32)> {
    let times = if one.spread > 1.0 {
        other.spread / one.spread
    } else {
        1.0
    };
    let more = other.mean - times * one.mean;
    let alike = (times - 1.0).abs() < 1.0 / 512.0 && more.abs() < 0.2;
    (!alike && (0.5..=2.0).contains(&times) && more.is_finite())
        .then_some(((times * UNIT) as i32, ((more + 0.5) * UNIT) as i32))
}

/// How much two lines differ, the first made as light as the second.
fn line_difference<T: Copy + Into<i32>>(
    one: &[T],
    other: &[T],
    lighter: Option<(i32, i32)>,
) -> u32 {
    let pairs = one.iter().zip(other).map(|(one, other)| {
        let pair: (i32, i32) = ((*one).into(), (*other).into());
        pair
    });
    match lighter {
        None => pairs.map(|(one, other)| one.abs_diff(other)).sum(),
        Some((times, more)) => pairs
            .map(|(one, other)| (one.wrapping_mul(times).wrapping_add(more) >> 12).abs_diff(other))
            .sum(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::{FilmPictures, Look, look, places, rates, read, written};
    use crate::source::Source;
    use crate::stream_fields::FieldsFrom;
    use crate::{TICKS_PER_SECOND, test_mkv};
    use filmcraft_color::ColorInfo;
    use filmcraft_frame::{AudioBuffer, Chroma, PixelData, VideoFrame};
    use filmcraft_media::{FrameRequest, MediaError, MediaInfo, MediaSource};
    use filmcraft_time::{FrameRate, Tick};
    use std::path::Path;
    use std::sync::Arc;

    const SIXTY: (i64, i64) = (60, 1);
    pub(crate) const NTSC: (i64, i64) = (60_000, 1001);
    const WIDTH: usize = 128;
    const HEIGHT: usize = 72;

    /// What one of a file's pictures shows: how far the film has moved, and a title over it; and how bright it is.
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub(crate) struct Shows {
        film: i64,
        title: i64,
        light: f32,
    }

    /// A film picture with nothing over it.
    pub(crate) fn film(number: i64) -> Shows {
        Shows {
            film: number,
            title: -1,
            light: 1.0,
        }
    }

    /// A file of pictures made as they are asked for, each with its number as its time.
    struct File {
        info: MediaInfo,
        pictures: Vec<Shows>,
        /// Of an interlaced file, whose frames have two of the pictures each, whether the top field is the first.
        top_first: Option<bool>,
        /// The levels of the film's scene.
        scene: Vec<u8>,
    }

    impl MediaSource for File {
        fn info(&self) -> &MediaInfo {
            &self.info
        }

        fn video_frame(&self, asked: FrameRequest) -> Result<Arc<VideoFrame>, MediaError> {
            let rate = self.info.video.as_ref().unwrap().frame_rate;
            let number = usize::try_from(rate.frame_at(asked.time)).unwrap();
            let mut luma = vec![0_u8; WIDTH * HEIGHT];
            for (at, level) in luma.iter_mut().enumerate() {
                let (x, y) = (at % WIDTH, at / WIDTH);
                let number = match self.top_first {
                    Some(top_first) => 2 * number + usize::from((y % 2 == 0) != top_first),
                    None => number,
                };
                let shows = self.pictures[number.min(self.pictures.len() - 1)];
                let moved = usize::try_from(shows.film * 3).unwrap() + x;
                let mut value = f32::from(self.scene[y * WIDTH + moved % WIDTH]) * shows.light;
                // (The coding changes a picture that is the same again, too.)
                value += ((at * 7 + number * 13) % 5) as f32 * 0.2;
                let up = usize::try_from(shows.title).unwrap_or(0);
                if shows.title >= 0 && (y + up) % 12 < 6 && (x / 4 + y / 3) % 2 == 0 {
                    value = 235.0;
                }
                *level = value as u8;
            }
            let chroma = Arc::new(vec![128; WIDTH * HEIGHT / 4]);
            Ok(Arc::new(VideoFrame {
                width: WIDTH as u32,
                height: HEIGHT as u32,
                data: PixelData::Yuv8 {
                    planes: [Arc::new(luma), chroma.clone(), chroma],
                    chroma: Chroma::C420,
                    alpha: None,
                },
                color: ColorInfo::REC709,
                par: (1, 1),
                pts: Tick(number as i64),
            }))
        }

        fn audio(&self, _: i64, _: usize, _: u32) -> Result<AudioBuffer, MediaError> {
            Err(MediaError::Unsupported("no sound".to_string()))
        }
    }

    /// A source of `pictures`, `rate` a second.
    fn source(pictures: Vec<Shows>, rate: (i64, i64)) -> Source {
        made(pictures, rate, None)
    }

    /// [`source`]; or an interlaced one whose fields, the top one first or not, are `pictures`.
    pub(crate) fn made(
        pictures: Vec<Shows>,
        (num, den): (i64, i64),
        top_first: Option<bool>,
    ) -> Source {
        let dir = disccraft_test_support::TempDir::new("film-pictures").unwrap();
        let path = dir.join("any.mkv");
        std::fs::write(&path, test_mkv::usual()).unwrap();
        let opened = Source::open(&path).unwrap();
        let mut info = opened.info().clone();
        let fields = if top_first.is_some() { 2 } else { 1 };
        let rate = FrameRate {
            num,
            den: den * fields,
        };
        info.duration = rate.tick_of(pictures.len() as i64 / fields);
        if let Some(video) = &mut info.video {
            video.frame_rate = rate;
            (video.width, video.height) = (WIDTH as u32, HEIGHT as u32);
        }
        let mut seed = 1_u32;
        let mut scene: Vec<u8> = (0..WIDTH * HEIGHT)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                40 + (seed >> 24) as u8 / 2
            })
            .collect();
        if top_first.is_some() {
            // (Things of more than one line, as those of a film are.)
            for at in 0..scene.len() {
                scene[at] = scene[at / WIDTH / 8 * 8 * WIDTH + at % WIDTH];
            }
        }
        opened.with_media(Arc::new(File {
            info,
            pictures,
            top_first,
            scene,
        }))
    }

    /// The numbers of the film's pictures, `rate` a second, that a file of `count` at `stored` has, the film starting
    /// `early` of the file's pictures before it.
    pub(crate) fn pulled(
        count: i64,
        stored: (i64, i64),
        rate: (i64, i64),
        early: f64,
    ) -> Vec<Shows> {
        let every = (stored.0 * rate.1) as f64 / (stored.1 * rate.0) as f64;
        (0..count)
            .map(|picture| film(((picture as f64 + early) / every + 1e-9) as i64))
            .collect()
    }

    /// The numbers of the source's pictures that a disc of `shown` (a second) has, the first at `from` seconds; by the
    /// source's times (`false`), or by the film's.
    fn numbers(
        source: &Source,
        shown: (i64, i64),
        (from, count): (i64, i64),
        by_film: bool,
    ) -> Vec<usize> {
        let rate = source.info().video.as_ref().unwrap().frame_rate.as_f64();
        let disc = shown.0 as f64 / shown.1 as f64;
        let mut film = FilmPictures::at(source, (rate, None), disc).filter(|_| by_film);
        (from..from + count)
            .map(|slot| {
                let time = Tick(slot * TICKS_PER_SECOND * shown.1 / shown.0);
                let picture = super::picture_at(source, film.as_mut(), time).unwrap();
                usize::try_from(picture.pts.0).unwrap()
            })
            .collect()
    }

    /// How many of the film's pictures each of the disc's goes on.
    fn steps(pictures: &[Shows], numbers: &[usize]) -> Vec<i64> {
        numbers
            .windows(2)
            .map(|two| pictures[two[1]].film - pictures[two[0]].film)
            .collect()
    }

    /// None of `numbers` is further from its time on a disc of `shown` than a picture of a film of which `every` of the
    /// file's are one.
    fn near_their_times(numbers: &[usize], stored: (i64, i64), shown: (i64, i64), every: f64) {
        let step = (stored.0 * shown.1) as f64 / (stored.1 * shown.0) as f64;
        for (slot, number) in numbers.iter().enumerate() {
            let off = *number as f64 + 0.5 - slot as f64 * step;
            assert!(off.abs() <= every + 0.5, "picture {slot}: {off} away");
        }
    }

    #[test]
    fn film_in_sixty_pictures_is_shown_one_after_the_other() {
        // 24 pictures a second in 60, and 23.976 in 59.94 and in 29.97, on discs of both rates: some of them were shown twice
        // and the next one left out, all the time.
        let half = (30_000, 1001);
        for (stored, rate, every) in [
            (SIXTY, (24, 1), 2.5),
            (NTSC, (24_000, 1001), 2.5),
            (half, (24_000, 1001), 1.25),
        ] {
            for early in 0..5 {
                let early = f64::from(early) * every / 5.0;
                let pictures = pulled(600, stored, rate, early);
                let source = source(pictures.clone(), stored);
                for disc in [(24, 1), (24_000, 1001)] {
                    let numbers = numbers(&source, disc, (0, 236), true);
                    let steps = steps(&pictures, &numbers);
                    let odd = steps.iter().filter(|step| **step != 1).count();
                    // (Between 24 and 23.976 a second one is twice, or left out, in 42 seconds.)
                    let most = usize::from(rate.1 != disc.1);
                    assert!(odd <= most, "{early}: {steps:?}");
                    near_their_times(&numbers, stored, disc, every);
                }
            }
        }
        let pictures = pulled(600, SIXTY, (24, 1), 0.0);
        let source = source(pictures.clone(), SIXTY);
        let before = steps(&pictures, &numbers(&source, (24, 1), (0, 200), false));
        assert!(before.iter().filter(|step| **step == 0).count() > 60);
    }

    #[test]
    fn video_of_25_pictures_leaves_out_one_a_second() {
        for stored in [SIXTY, NTSC] {
            for early in 0..12 {
                let early = f64::from(early) / 5.0;
                let pictures = pulled(1200, stored, (25, 1), early);
                let source = source(pictures.clone(), stored);
                for disc in [(24, 1), (24_000, 1001)] {
                    let numbers = numbers(&source, disc, (0, 470), true);
                    let steps = steps(&pictures, &numbers);
                    assert!(
                        steps[1..].iter().all(|step| matches!(step, 1 | 2)),
                        "{early}: {steps:?}"
                    );
                    let left_out = steps.iter().filter(|step| **step == 2).count();
                    assert!((18..=21).contains(&left_out), "{early}: {left_out}");
                    near_their_times(&numbers, stored, disc, 2.4);
                }
            }
        }
    }

    #[test]
    fn the_fields_of_a_disc_have_the_film_s_pictures_in_turn() {
        // Film in 59.94 pictures a second, or in 29.97, on a disc of 50 fields: two fields each, and three now and then.
        for (stored, every) in [(NTSC, 2.5), ((30_000, 1001), 1.25)] {
            let pictures = pulled(900, stored, (24_000, 1001), 0.0);
            let source = source(pictures.clone(), stored);
            let numbers = numbers(&source, (50, 1), (0, 700), true);
            near_their_times(&numbers, stored, (50, 1), every);
            let shown: Vec<i64> = numbers
                .iter()
                .map(|number| pictures[*number].film)
                .collect();
            let times: Vec<usize> = shown.chunk_by(|a, b| a == b).map(<[i64]>::len).collect();
            let inside = &times[2..times.len() - 1];
            assert!(
                inside.iter().all(|fields| matches!(fields, 2 | 3)),
                "{times:?}"
            );
            assert!(
                steps(&pictures, &numbers)
                    .iter()
                    .all(|step| matches!(step, 0 | 1))
            );
        }
    }

    #[test]
    fn a_cut_may_put_the_film_off() {
        // Recordings that were edited: the film goes on from another of its three and two pictures after each cut.
        let mut pictures = pulled(301, SIXTY, (24, 1), 0.0);
        for early in [1.5, 0.5, 2.0] {
            let next = pictures.last().unwrap().film + 1;
            let part = pulled(241, SIXTY, (24, 1), early);
            pictures.extend(part.iter().map(|shows| film(shows.film + next)));
        }
        let source = source(pictures.clone(), SIXTY);
        let numbers = numbers(&source, (24, 1), (0, 400), true);
        let steps = steps(&pictures, &numbers);
        let odd: Vec<usize> = (1..steps.len()).filter(|at| steps[*at] != 1).collect();
        // (What the cut left of a picture's time may take one away or show one longer.)
        let cuts = [301.0, 542.0, 783.0].map(|cut| cut / 2.5);
        for at in &odd {
            let near = cuts.iter().any(|cut| (*at as f64 - cut).abs() < 2.5);
            assert!(near, "{at}: {steps:?}");
        }
        assert!(odd.len() <= 3, "{odd:?}");
        near_their_times(&numbers, SIXTY, (24, 1), 2.5);
    }

    #[test]
    fn video_of_the_full_rate_is_shown_as_it_was() {
        // Film, then video of 60 pictures a second, then film again.
        let mut pictures = pulled(400, SIXTY, (24, 1), 0.0);
        let next = pictures.last().unwrap().film + 1;
        pictures.extend((0..400).map(|at| film(next + at)));
        pictures.extend(
            pulled(400, SIXTY, (24, 1), 1.0)
                .iter()
                .map(|shows| film(shows.film + next + 400)),
        );
        let source = source(pictures.clone(), SIXTY);
        let now = numbers(&source, (24, 1), (0, 476), true);
        let before = numbers(&source, (24, 1), (0, 476), false);
        near_their_times(&now, SIXTY, (24, 1), 2.5);
        let steps = steps(&pictures, &now);
        assert!(steps[1..158].iter().all(|step| *step == 1), "{steps:?}");
        assert!(steps[323..].iter().all(|step| *step == 1), "{steps:?}");
        assert_eq!(now[162..318], before[162..318]);

        // And a file of nothing else.
        let pictures: Vec<Shows> = (0..900).map(film).collect();
        let source = self::source(pictures, SIXTY);
        for disc in [(24, 1), (50, 1)] {
            let now = numbers(&source, disc, (0, 350), true);
            assert_eq!(now, numbers(&source, disc, (0, 350), false));
        }
    }

    #[test]
    fn a_still_or_a_black_part_says_nothing() {
        // Four seconds of one picture, or of black, and then the film: its first moving picture is at its place already.
        for light in [1.0, 0.0] {
            for early in 0..5 {
                let mut pictures = vec![Shows { light, ..film(0) }; 240 + early];
                pictures.extend(pulled(300, SIXTY, (24, 1), 0.0));
                pictures.extend(vec![*pictures.last().unwrap(); 200]);
                pictures.extend(
                    pulled(300, SIXTY, (24, 1), 1.0)
                        .iter()
                        .map(|shows| film(shows.film + 120)),
                );
                let source = source(pictures.clone(), SIXTY);
                let numbers = numbers(&source, (24, 1), (0, 410), true);
                let steps = steps(&pictures, &numbers);
                near_their_times(&numbers, SIXTY, (24, 1), 2.5);
                let (from, to) = (100, 212);
                let moving = &steps[from..to];
                assert!(moving.iter().all(|step| *step == 1), "{early}: {moving:?}");
                let moving = &steps[300..];
                assert!(moving.iter().all(|step| *step == 1), "{early}: {moving:?}");
            }
        }
    }

    #[test]
    fn a_title_that_scrolls_at_the_full_rate_goes_on_evenly() {
        // Film all along, with a title scrolling over it a line a picture from the third second to the seventh.
        let mut pictures = pulled(600, SIXTY, (24, 1), 0.0);
        for (at, shows) in pictures.iter_mut().enumerate().take(420).skip(180) {
            shows.title = at as i64;
        }
        let source = source(pictures.clone(), SIXTY);
        let now = numbers(&source, (24, 1), (0, 236), true);
        let before = numbers(&source, (24, 1), (0, 236), false);
        // (It is told by the pictures around it, at its ends by too few.)
        assert_eq!(now[88..156], before[88..156]);
        let steps = steps(&pictures, &now);
        assert!(steps[1..68].iter().all(|step| *step == 1), "{steps:?}");
        assert!(steps[172..].iter().all(|step| *step == 1), "{steps:?}");
        near_their_times(&now, SIXTY, (24, 1), 2.5);
    }

    #[test]
    fn fades_are_no_worse_than_they_were() {
        // Out to black and in again, the light going down with each of the file's pictures.
        for early in 0..5 {
            let mut pictures = pulled(900, SIXTY, (24, 1), f64::from(early) / 2.0);
            for (at, shows) in pictures.iter_mut().enumerate() {
                let away = (at as f32 - 450.0).abs();
                shows.light = ((away - 30.0) / 60.0).clamp(0.0, 1.0);
            }
            let source = source(pictures.clone(), SIXTY);
            let now = steps(&pictures, &numbers(&source, (24, 1), (0, 356), true));
            let before = steps(&pictures, &numbers(&source, (24, 1), (0, 356), false));
            let odd = |steps: &[i64]| steps[1..].iter().filter(|step| **step != 1).count();
            assert!(now.iter().all(|step| (0..=2).contains(step)));
            // (On this disc some of the files had one picture after the other by chance: they still do.)
            let odd = [odd(&now), odd(&before)];
            assert!(odd[0] * 4 <= odd[1], "{early}: {odd:?}");
        }
    }

    /// The numbers of the film's pictures that a disc of `shown` (a second) has of `pictures` in the fields of an interlaced
    /// source, each of them whole; `None` where it has the source's moments.
    fn whole(
        pictures: &[Shows],
        (stored, top_first): ((i64, i64), bool),
        shown: (i64, i64),
        count: i64,
    ) -> Vec<Option<i64>> {
        let source = made(pictures.to_vec(), stored, Some(top_first));
        let luma = |frame: &VideoFrame| match &frame.data {
            PixelData::Yuv8 { planes, .. } => Arc::clone(&planes[0]),
            _ => Arc::default(),
        };
        // Each of the film's pictures as a whole one.
        let mut each = pictures.to_vec();
        each.dedup();
        let twice = each.iter().flat_map(|shows| [*shows; 2]).collect();
        let films = made(twice, stored, Some(top_first));
        let rate = films.info().video.as_ref().unwrap().frame_rate;
        let each: Vec<_> = (0..each.len() as i64)
            .map(|number| Tick(rate.tick_of(number).0 + rate.tick_of(1).0 / 2))
            .map(|time| luma(&films.video_frame(time).unwrap()))
            .zip(each)
            .collect();
        let fields = stored.0 as f64 / stored.1 as f64;
        let disc = shown.0 as f64 / shown.1 as f64;
        let mut film = FilmPictures::at(&source, (fields, Some(top_first)), disc).unwrap();
        let mut from = 0;
        (0..count)
            .map(|slot| {
                let time = Tick(slot * TICKS_PER_SECOND * shown.1 / shown.0);
                let lines = luma(&*film.picture(&source, time).unwrap()?);
                let is_it = |one: &Vec<u8>| {
                    let mut apart = lines.iter().zip(one);
                    apart.all(|(line, one)| line.abs_diff(*one) < 3)
                };
                let found = each[from..].iter().position(|(one, _)| is_it(one));
                from += found.expect("a picture of two");
                Some(each[from].1.film)
            })
            .collect()
    }

    #[test]
    fn the_fields_of_a_film_are_put_together() {
        // 23.976 pictures a second in 59.94 fields by 3:2 pulldown, and 25 in them, from each place it can start at.
        for (rate, every) in [((24_000, 1001), 2.5), ((25, 1), 2.4)] {
            for early in 0..5 {
                let top_first = early % 2 == 0;
                let pictures = pulled(480, NTSC, rate, f64::from(early) * every / 5.0);
                for (disc, count) in [((24, 1), 186), ((24_000, 1001), 186), ((50, 1), 390)] {
                    let shown = whole(&pictures, (NTSC, top_first), disc, count);
                    let name = format!("{rate:?} from {early} at {disc:?}: {shown:?}");
                    // (The first field may be one of a picture whose other one is not there.)
                    let shown: Option<Vec<i64>> = shown[3..].iter().copied().collect();
                    let shown = shown.unwrap_or_else(|| panic!("{name}"));
                    let steps = shown.windows(2).map(|two| two[1] - two[0]);
                    if disc.0 == 50 {
                        let each: Vec<usize> =
                            shown.chunk_by(|a, b| a == b).map(<[i64]>::len).collect();
                        let each = &each[1..each.len() - 1];
                        assert!(steps.clone().all(|step| matches!(step, 0 | 1)), "{name}");
                        assert!(each.iter().all(|fields| matches!(fields, 2 | 3)), "{name}");
                        continue;
                    }
                    assert!(steps.clone().all(|step| matches!(step, 1 | 2)), "{name}");
                    let left_out = steps.filter(|step| *step == 2).count();
                    let one_a_second = if rate.0 == 25 { 6..=9 } else { 0..=1 };
                    assert!(one_a_second.contains(&left_out), "{name}");
                }
            }
        }
    }

    #[test]
    fn video_in_an_interlaced_film_keeps_its_moments() {
        // Film, a cut to film that goes on from another field, video of 59.94 fields a second, film after a second of one
        // picture, and film with a title scrolling over it.
        let mut pictures = pulled(301, NTSC, (24_000, 1001), 0.0);
        let after = |pictures: &[Shows]| pictures.last().map_or(0, |last| last.film + 1);
        let more = |pictures: &mut Vec<Shows>, part: Vec<Shows>| {
            let next = after(pictures);
            pictures.extend(part.iter().map(|shows| film(shows.film + next)));
        };
        more(&mut pictures, pulled(299, NTSC, (24_000, 1001), 1.5));
        more(&mut pictures, (0..300).map(film).collect());
        more(&mut pictures, vec![film(0); 60]);
        more(&mut pictures, pulled(540, NTSC, (24_000, 1001), 0.5));
        for (at, shows) in pictures.iter_mut().enumerate().skip(1260) {
            shows.title = at as i64;
        }
        let shown = whole(&pictures, (NTSC, true), (24_000, 1001), 596);
        let is_whole = |from: usize, to: usize| {
            let part = &shown[from * 2 / 5 + 1..to * 2 / 5 - 1];
            let odd = part
                .windows(2)
                .filter(|two| two[0].is_none() || two[0] == two[1]);
            odd.count() == 0
        };
        assert!(is_whole(5, 295) && is_whole(310, 590), "{shown:?}");
        assert!(is_whole(970, 1250), "{shown:?}");
        // (It is told by the pictures around it, at its ends by too few.)
        for part in [610..890, 1270..1480] {
            let part = &shown[part.start * 2 / 5..part.end * 2 / 5];
            assert!(part.iter().all(Option::is_none), "{part:?}");
        }
    }

    /// M6.1177: where two fields of the film's picture do not fit (each is lighter or darker than the next here), one of them
    /// is shown: not the one at the disc's time, which is the last one of the picture before every now and then.
    #[test]
    fn a_film_whose_fields_do_not_fit_is_shown_a_field_a_picture() {
        for early in 0..5 {
            let mut pictures = pulled(480, NTSC, (24_000, 1001), f64::from(early) / 2.0);
            for (at, shows) in pictures.iter_mut().enumerate() {
                shows.light = [1.0, 0.8, 0.95, 0.7, 0.9, 0.75, 0.85][at % 7];
            }
            let source = made(pictures.clone(), NTSC, Some(true));
            let fields = NTSC.0 as f64 / NTSC.1 as f64;
            for disc in [(24, 1), (24_000, 1001)] {
                let rate = disc.0 as f64 / disc.1 as f64;
                let mut film = FilmPictures::at(&source, (fields, Some(true)), rate).unwrap();
                let (mut shown, mut alone) = (Vec::new(), 0);
                for slot in 0..186 {
                    let time = Tick(slot * TICKS_PER_SECOND * disc.1 / disc.0);
                    alone += usize::from(film.picture(&source, time).unwrap().is_none());
                    let time = film.field_time().unwrap_or(time);
                    shown.push((super::seconds(time) * fields) as usize);
                }
                let steps = steps(&pictures, &shown[3..]);
                let odd = steps.iter().filter(|step| **step != 1).count();
                assert!(odd <= 1, "from {early} at {disc:?}: {steps:?}");
                assert!(alone > 40, "{alone}");
            }
        }
    }

    /// M6.1195: from the first of a file's pictures on too, where its film is shown three and two times unevenly (a file made
    /// of film whose times were rounded): the rhythm was not told there yet, and the disc's first pictures were the file's at
    /// their times, the film's 0, 0 and 2.
    #[test]
    fn a_film_is_shown_one_after_the_other_from_its_first_picture() {
        let lengths = [3, 2, 2, 3, 3, 2, 3, 2, 2, 3];
        let mut pictures = Vec::new();
        for number in 0..120 {
            let times = lengths[number % lengths.len()];
            pictures.extend((0..times).map(|_| film(number as i64)));
        }
        let source = source(pictures.clone(), NTSC);
        for from in [0, 1, 4] {
            let shown = numbers(&source, (24_000, 1001), (from, 12), true);
            let films: Vec<i64> = shown.iter().map(|number| pictures[*number].film).collect();
            assert_eq!(films, (from..from + 12).collect::<Vec<_>>(), "from {from}");
        }
        // Such a file is told of (its conversions are made again), and one whose rhythm its first pictures tell is not.
        let rate = 60_000.0 / 1001.0;
        let told_late = |source: &Source| {
            let mut film = FilmPictures::at(source, (rate, None), rate).unwrap();
            film.is_told_late(source)
        };
        assert!(told_late(&source));
        assert!(!told_late(&self::source(
            pulled(300, NTSC, (24_000, 1001), 0.0),
            NTSC
        )));
    }

    #[test]
    fn a_title_made_in_parts_is_the_same() {
        let mut pictures = pulled(500, NTSC, (25, 1), 0.4);
        let next = pictures.last().unwrap().film + 1;
        pictures.extend(
            pulled(700, NTSC, (25, 1), 1.0)
                .iter()
                .map(|shows| film(shows.film + next)),
        );
        let source = source(pictures, NTSC);
        let whole = numbers(&source, (24, 1), (0, 470), true);
        for from in [30, 100, 190, 203, 260, 333] {
            let part = numbers(&source, (24, 1), (from, 60), true);
            let from = usize::try_from(from).unwrap();
            assert_eq!(part, whole[from..from + 60], "from {from}");
        }
    }

    #[test]
    fn only_a_rate_that_is_none_of_the_disc_s_is_looked_at() {
        let nowhere = Path::new("nowhere.mp4");
        let frames = Some(FieldsFrom::Frames);
        let fast = 60_000.0 / 1001.0;
        let is = |said, rate, from| rates(nowhere, said, rate, from).is_some();
        assert!(is(fast, (24, 1), None) && is(fast, (24_000, 1001), None));
        assert!(is(50.0, (24, 1), None) && is(30.0, (24, 1), None));
        assert!(is(fast, (25, 1), frames) && is(50.0, (30_000, 1001), frames));
        // The disc's own rate, a field each, and every second one; and files of no more pictures than a film's.
        assert!(!is(fast, (60_000, 1001), None) && !is(60.0, (60_000, 1001), None));
        assert!(!is(fast, (30_000, 1001), frames) && !is(50.0, (25, 1), frames));
        assert!(!is(fast, (30_000, 1001), None) && !is(30.0, (60_000, 1001), None));
        assert!(!is(25.0, (24, 1), None) && !is(24.0, (25, 1), frames));
        assert!(!is(50.0, (30_000, 1001), Some(FieldsFrom::Fields(true))));
        assert!(!is(f64::NAN, (24, 1), None) && !is(60.0, (0, 0), None));
    }

    #[test]
    fn what_was_found_is_remembered_as_it_was() {
        for film in [None, Some((24_000, 1001)), Some((25, 1))] {
            for is_uneven in [false, true] {
                let look = Look { film, is_uneven };
                assert_eq!(read(&written(look)), look);
            }
        }
        let none = read("0/1 0");
        for wrong in ["", "1", "24/0 x", "a/b 7", "-1/2"] {
            assert_eq!(read(wrong), none, "{wrong}");
        }
        assert_eq!(look(Path::new("nowhere.mp4")), none);
        assert_eq!(places(0), [0]);
        assert_eq!(places(100), [0]);
        assert_eq!(places(200), [0, 68, 136]);
        assert_eq!(places(1_000_000).len(), 12);
    }
}
