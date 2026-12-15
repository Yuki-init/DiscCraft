//! M6.1166: the pictures of a film that is in more pictures of its file than its own ([`crate::film_pictures`]), chosen from
//! those that the graphics card decodes and keeps. The choice goes by how much the pictures differ, which some lines of
//! their luma tell: those come back from the card, and the pictures stay there. (Before, the processor decoded, compared and
//! scaled the pictures of such a source.) The card's decoder gives the same samples as the processor's, so the choice is the
//! same.

use std::collections::VecDeque;
use std::sync::Arc;

use filmcraft_time::Tick;

use crate::TranscodeError;
use crate::deinterlace::Woven;
use crate::film_fields::Comb;
use crate::film_pictures::{FilmPictures, Lines, LumaLines, Shots, lines_compared};
use crate::hd::{GpuPicture, GpuShown, GpuShows, ticks_to_100ns};

/// A picture that the card has decoded: its number there, when it is shown (100 ns) and the lines of it that came back.
pub(crate) struct Seen {
    number: u64,
    time: i64,
    luma: LumaLines,
    shape: Shape,
}

/// How large the pictures are (across, down), and which of their lines come back ([`lines_compared`]).
#[derive(Clone, Copy)]
struct Shape {
    size: (usize, usize),
    kept: (usize, usize),
}

impl Shape {
    /// What a whole picture takes of memory: 8-bit 4:2:0.
    fn bytes(&self) -> usize {
        self.size.0.saturating_mul(self.size.1).saturating_mul(3) / 2
    }
}

/// The pictures that the card has decoded, as long as they may be asked for.
pub(crate) struct Decoded(VecDeque<Arc<Seen>>);

impl Decoded {
    /// The one shown at `time` (100 ns); before the first one, that.
    fn at_time(&self, time: i64) -> Option<&Arc<Seen>> {
        let after = self.0.partition_point(|seen| seen.time <= time);
        self.0.get(after.saturating_sub(1))
    }

    /// Lets go of those before the one shown at `time`.
    fn let_go(&mut self, time: i64) {
        while self.0.get(1).is_some_and(|next| next.time <= time) {
            self.0.pop_front();
        }
    }
}

impl Shots for Decoded {
    type One = Arc<Seen>;
    type Whole = GpuPicture;

    fn at(&self, time: Tick) -> Result<Arc<Seen>, TranscodeError> {
        let time = ticks_to_100ns(time);
        self.at_time(time)
            .filter(|seen| seen.time <= time || seen.number == 0)
            .map(Arc::clone)
            .ok_or_else(|| TranscodeError::Decode("a picture is not on the card".to_string()))
    }

    fn change(one: &Arc<Seen>, other: &Arc<Seen>, lines: Lines) -> Option<f32> {
        if Arc::ptr_eq(one, other) {
            return Some(0.0);
        }
        one.luma.change(&other.luma, lines)
    }

    fn comb(top: &Arc<Seen>, bottom: &Arc<Seen>) -> Option<Comb> {
        top.luma.comb(&bottom.luma)
    }

    fn whole(one: &Arc<Seen>) -> GpuPicture {
        GpuPicture::Decoded(one.number)
    }

    fn together(top: &Arc<Seen>, bottom: &Arc<Seen>) -> Option<GpuPicture> {
        Some(GpuPicture::Fields {
            top: top.number,
            bottom: bottom.number,
        })
    }

    fn bytes(one: &Arc<Seen>) -> usize {
        one.shape.bytes()
    }
}

/// When a picture (or a field) of the stream, by its number, is coded (100 ns) and what time it shows of the source; none
/// after the last one.
pub(crate) type Times<'a> = Box<dyn Fn(u64) -> Option<(i64, Tick)> + 'a>;

/// What the card codes of a source with such a film.
pub(crate) struct FilmOnCard<'a> {
    film: FilmPictures<Decoded>,
    decoded: Decoded,
    /// How many pictures the card has decoded, and the number of the stream's next one.
    count: u64,
    next: u64,
    times: Times<'a>,
    shape: Shape,
    /// How much later than its time (ticks) a progressive source is asked for a picture where the film has none.
    late: i64,
    /// The fields of an interlaced one.
    fields: Option<Woven>,
}

impl<'a> FilmOnCard<'a> {
    /// For the `film` in a source of pictures of `size` (across, down), with the `fields` of an interlaced one, which looks
    /// `late` (ticks) after the time that it is asked for by itself; shown at `times`.
    pub(crate) fn new(
        film: FilmPictures<Decoded>,
        (size, fields): ((u32, u32), Option<Woven>),
        (times, late): (Times<'a>, i64),
    ) -> Option<Self> {
        let size = (usize::try_from(size.0).ok()?, usize::try_from(size.1).ok()?);
        Some(Self {
            film,
            decoded: Decoded(VecDeque::new()),
            count: 0,
            next: 0,
            times,
            late,
            shape: Shape {
                size,
                kept: lines_compared(size.1, fields.is_some()),
            },
            fields,
        })
    }

    /// The lines of the pictures that are to come back: the first one's number, and how many each is from the one before.
    pub(crate) fn lines(&self) -> Option<(u32, u32)> {
        let (first, apart) = self.shape.kept;
        Some((u32::try_from(first).ok()?, u32::try_from(apart).ok()?))
    }

    /// From when on (100 ns) the source's pictures are needed for the stream's `number`, the first of them; and until when.
    pub(crate) fn needs(&self, number: u64) -> Option<(i64, i64)> {
        let (_, at) = (self.times)(number)?;
        let [first, _, last] = self.film.asks_for(at, self.shape.bytes());
        Some((ticks_to_100ns(first), ticks_to_100ns(last)))
    }

    /// The pictures of the stream that can be chosen: those that enough of the source's are decoded for, or all that are left
    /// when there are no more (`ended`).
    fn choose(&mut self, ended: bool) -> Result<Vec<GpuShown>, String> {
        let mut shown = Vec::new();
        while let Some((time, at)) = (self.times)(self.next) {
            let Some((_, last)) = self.needs(self.next) else {
                break;
            };
            let is_there = |seen: &Arc<Seen>| ended || seen.time > last;
            if !self.decoded.0.back().is_some_and(is_there) {
                break;
            }
            let picture = match self.film.picture(&self.decoded, at) {
                Ok(Some(picture)) => picture,
                Ok(None) => self.shown_at(self.film.field_time().unwrap_or(at))?,
                Err(error) => return Err(error.to_string()),
            };
            shown.push(GpuShown { time, picture });
            self.next = self.next.saturating_add(1);
        }
        Ok(shown)
    }

    /// What the source shows at `time`.
    fn shown_at(&self, time: Tick) -> Result<GpuPicture, String> {
        let number = |middle: Tick| {
            let seen = self.decoded.at_time(ticks_to_100ns(middle));
            seen.map(|seen| seen.number).ok_or("no picture was decoded")
        };
        let Some(fields) = &self.fields else {
            let late = Tick(time.0.saturating_add(self.late));
            return Ok(GpuPicture::Decoded(number(self.film.shown_at(late))?));
        };
        let (middle, is_second) = fields.field_at(time);
        Ok(GpuPicture::Moment {
            frame: number(middle)?,
            is_second,
        })
    }
}

impl GpuShows for FilmOnCard<'_> {
    fn decoded(&mut self, time: i64, lines: Vec<u8>) -> Result<Vec<GpuShown>, String> {
        self.decoded.0.push_back(Arc::new(Seen {
            number: self.count,
            time,
            luma: LumaLines::new(lines, self.shape.size, self.shape.kept),
            shape: self.shape,
        }));
        self.count = self.count.saturating_add(1);
        let shown = self.choose(false)?;
        // (Those before the first one that the film is looked for in are never asked for; after that, it has its own.)
        if let Some((_, at)) = (self.times)(self.next) {
            let [first, held, _] = self.film.asks_for(at, self.shape.bytes());
            let from = if self.next == 0 { first } else { held };
            self.decoded.let_go(ticks_to_100ns(from));
        }
        Ok(shown)
    }

    fn ended(&mut self) -> Result<Vec<GpuShown>, String> {
        self.choose(true)
    }

    fn needed(&self) -> u64 {
        let Some((_, at)) = (self.times)(self.next) else {
            return self.count;
        };
        let [_, held, _] = self.film.asks_for(at, self.shape.bytes());
        let seen = self.decoded.at_time(ticks_to_100ns(held));
        let first = seen.map_or(self.count, |seen| seen.number);
        // (The moments of a frame are made with the one before it.)
        first.saturating_sub(u64::from(self.fields.is_some()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::FilmOnCard;
    use crate::TICKS_PER_SECOND;
    use crate::deinterlace::Woven;
    use crate::film_fields::put_together;
    use crate::film_pictures::tests::{NTSC, Shows, film, made, pulled};
    use crate::film_pictures::{FilmPictures, lines_compared, picture_at};
    use crate::hd::{GpuPicture, GpuShown, GpuShows, ticks_to_100ns};
    use crate::source::Source;
    use filmcraft_frame::{PixelData, VideoFrame};
    use filmcraft_time::Tick;
    use std::sync::Arc;

    /// Film, video of the full rate, and film again from another place.
    fn pictures() -> Vec<Shows> {
        let mut pictures = pulled(260, NTSC, (24_000, 1001), 0.0);
        pictures.extend((0..150).map(|number| film(200 + number)));
        pictures.extend(pulled(260, NTSC, (24_000, 1001), 1501.0));
        pictures
    }

    fn luma(picture: &VideoFrame) -> Arc<Vec<u8>> {
        let PixelData::Yuv8 { planes, .. } = &picture.data else {
            return Arc::default();
        };
        Arc::clone(&planes[0])
    }

    /// The time of the picture `slot` of a disc of `disc` pictures a second.
    fn time(slot: u64, disc: (i64, i64)) -> Tick {
        Tick(i64::try_from(slot).unwrap() * TICKS_PER_SECOND * disc.1 / disc.0)
    }

    /// What the card shows of `source` for the pictures `slots` of a disc of `disc`, each picture given to it as it is decoded;
    /// none is asked for that is not held any more, nor more held than the card has room for.
    fn on_the_card(
        source: &Source,
        top_first: Option<bool>,
        disc: (i64, i64),
        slots: std::ops::Range<u64>,
    ) -> Vec<GpuPicture> {
        let video = source.info().video.as_ref().unwrap();
        let rate = video.frame_rate;
        let fields = if top_first.is_some() { 2.0 } else { 1.0 };
        let shown = disc.0 as f64 / disc.1 as f64;
        let film = FilmPictures::at(source, (rate.as_f64() * fields, top_first), shown).unwrap();
        let of_slot = |number: u64| {
            let slot = slots.start + number;
            (slot < slots.end).then(|| (slot as i64, time(slot, disc)))
        };
        let shape = (
            (video.width, video.height),
            top_first.map(|top_first| Woven::made(rate, top_first)),
        );
        let mut card = FilmOnCard::new(film, shape, (Box::new(of_slot), 0)).unwrap();
        let (first, apart) = lines_compared(video.height as usize, top_first.is_some());
        let mut all: Vec<GpuShown> = Vec::new();
        let count = rate.frame_at(source.info().duration);
        for number in 0..count {
            let half = rate.tick_of(1).0 / 2;
            let start = rate.tick_of(number);
            let frame = source.video_frame(Tick(start.0 + half)).unwrap();
            let plane = luma(&frame);
            let lines = plane.chunks_exact(video.width as usize);
            let lines: Vec<u8> = lines
                .skip(first)
                .step_by(apart)
                .flatten()
                .copied()
                .collect();
            let needed = card.needed();
            assert!(
                number as u64 - needed.min(number as u64) < 60,
                "{needed} at {number}"
            );
            let shown = card.decoded(ticks_to_100ns(start), lines).unwrap();
            let is_held = |one: &u64| (needed..=number as u64).contains(one);
            for GpuShown { picture, .. } in &shown {
                let held = match picture {
                    GpuPicture::Decoded(one) => is_held(one),
                    GpuPicture::Fields { top, bottom } => is_held(top) && is_held(bottom),
                    GpuPicture::Moment { frame, .. } => {
                        is_held(frame) && (*frame == 0 || is_held(&(frame - 1)))
                    }
                };
                assert!(held, "{picture:?} at {number}, from {needed}");
            }
            all.extend(shown);
        }
        all.extend(card.ended().unwrap());
        let slots = slots.clone().map(|slot| slot as i64);
        assert!(all.iter().map(|shown| shown.time).eq(slots));
        all.into_iter().map(|shown| shown.picture).collect()
    }

    #[test]
    fn the_cards_pictures_are_the_processors() {
        let source = made(pictures(), NTSC, None);
        for disc in [(24, 1), (24_000, 1001), (25, 1), (50, 1)] {
            let rate = NTSC.0 as f64 / NTSC.1 as f64;
            let shown = disc.0 as f64 / disc.1 as f64;
            let last = (670.0 / rate * shown) as u64;
            // (The second part starts in the middle of the film, as a part of a title does.)
            for slots in [0..last, last / 3..last] {
                let mut film = FilmPictures::at(&source, (rate, None), shown);
                let on_card = on_the_card(&source, None, disc, slots.clone());
                for (slot, on_card) in slots.zip(on_card) {
                    let picture = picture_at(&source, film.as_mut(), time(slot, disc)).unwrap();
                    let number = u64::try_from(picture.pts.0).unwrap();
                    assert_eq!(on_card, GpuPicture::Decoded(number), "{slot} of {disc:?}");
                }
            }
        }
    }

    #[test]
    fn the_fields_on_the_card_are_the_processors() {
        for top_first in [true, false] {
            let source = made(pictures(), NTSC, Some(top_first));
            let rate = source.info().video.as_ref().unwrap().frame_rate;
            for disc in [(24, 1), (24_000, 1001), (50, 1)] {
                let fields = NTSC.0 as f64 / NTSC.1 as f64;
                let shown = disc.0 as f64 / disc.1 as f64;
                let slots = 0..(670.0 / fields * shown) as u64;
                let mut film = FilmPictures::at(&source, (fields, Some(top_first)), shown).unwrap();
                let frame = |number: u64| {
                    let start = rate.tick_of(i64::try_from(number).unwrap());
                    let middle = Tick(start.0 + rate.tick_of(1).0 / 2);
                    source.video_frame(middle).unwrap()
                };
                let on_card = on_the_card(&source, Some(top_first), disc, slots.clone());
                let (mut whole, mut moments) = (0, 0);
                for (slot, on_card) in slots.zip(on_card) {
                    let time = time(slot, disc);
                    match (film.picture(&source, time).unwrap(), on_card) {
                        (Some(picture), GpuPicture::Fields { top, bottom }) => {
                            let on_card = put_together(&frame(top), &frame(bottom)).unwrap();
                            assert_eq!(luma(&picture), luma(&on_card), "{slot} of {disc:?}");
                            whole += 1;
                        }
                        (None, GpuPicture::Moment { frame, is_second }) => {
                            let field = 2 * frame + u64::from(is_second);
                            let time = film.field_time().unwrap_or(time);
                            let of_time = time.0 as f64 / TICKS_PER_SECOND as f64 * fields;
                            assert_eq!(field, (of_time + 1e-6) as u64, "{slot} of {disc:?}");
                            moments += 1;
                        }
                        (picture, on_card) => {
                            let is_whole = picture.is_some();
                            panic!("{slot} of {disc:?}: {is_whole} and {on_card:?}");
                        }
                    }
                }
                assert!(whole > 100 && moments > 20, "{whole}, {moments}");
            }
        }
    }
}
