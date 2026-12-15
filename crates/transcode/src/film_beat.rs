//! M6.1148: film in a video of more pictures a second: which of its pictures are the same film picture shown again.
//! A 24p film in a file of 60 pictures a second is there for two of them and three in turn, a 25p one in 59.94 for two
//! and two and three. Nothing in the file says so: it is read from how much each picture differs from the one before.
//!
//! The way from those differences to a rhythm is our own, from what pulldown is (film pictures given to the video's two and
//! three at a time, as ISO/IEC 13818-2's `repeat_first_field` has a player do it). A rhythm is a film rate and where one of
//! the film's pictures starts; it says of every picture whether it is new. So many rhythms are possible, and "none that is known". For each
//! picture all of them are weighed by how well they agree with the differences around it, and the cheapest way through
//! them is taken, where going over from one to another costs as much as some eight pictures that disagree (the way of
//! A. Viterbi, "Error bounds for convolutional codes …", IEEE Trans. Inf. Theory 13(2), 1967). So the rhythm is that of
//! the place: a cut may put it off, and it is none where video of the full rate, or a title that scrolls at it, moves.

use std::collections::VecDeque;

/// How many pictures before one tell its rhythm, and how many after it.
pub(crate) const BEFORE: i64 = 60;
pub(crate) const AHEAD: i64 = 30;
/// How many pictures on either side of one say how much the pictures differ there.
const NEAR: usize = 20;
/// The fewest of them that do.
const FEWEST: usize = 6;
/// A difference (of 255 levels, where the pictures differ most) that a still picture has too, by its coding.
const STILL: f32 = 0.7;
/// What going over to another rhythm costs, or to one whose pictures start a little later or earlier: the film's rate and
/// the file's are not quite as two whole numbers.
const ANOTHER: f32 = 5.0;
const A_LITTLE: f32 = 1.5;
/// What a picture costs that is another one where the rhythm shows the same again; that is the same where it has a new one
/// (two pictures of a film can be the same: a drawn one's often are); and that agrees.
const NOT_AGAIN: f32 = 3.0;
const NOT_NEW: f32 = 1.0;
const AGREES: f32 = 0.05;
/// The rates of film (and video) that is found in files of more pictures a second.
const FILMS: [(u32, u32); 6] = [
    (24_000, 1001),
    (24, 1),
    (25, 1),
    (30_000, 1001),
    (30, 1),
    (50, 1),
];

/// A rhythm: the film of `rate` pictures a second, each for `every` of the file's, one of them from its picture `from` on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rhythm {
    pub(crate) rate: (u32, u32),
    every: f64,
    from: f64,
}

impl Rhythm {
    /// The number of the film's picture that the file's picture `picture` is.
    pub(crate) fn film_picture(&self, picture: i64) -> i64 {
        ((picture as f64 - self.from) / self.every).floor() as i64
    }

    /// Where `position` in the file (in pictures from its start) is in the film.
    pub(crate) fn in_the_film(&self, position: f64) -> f64 {
        // (A picture that starts anywhere between two of the file's is first in it at the next one: half a one later.)
        (position - 0.5 - self.from) / self.every
    }

    /// M6.1154: the first of the two fields in the middle of the film's picture `number`: both are the film's.
    pub(crate) fn fields_of(&self, number: i64) -> i64 {
        (self.from + (number as f64 + 0.5) * self.every - 0.5).round() as i64
    }

    /// The picture of the file in the middle of the film's picture `number`.
    pub(crate) fn middle_of(&self, number: i64) -> i64 {
        (self.from + (number as f64 + 0.5) * self.every).round() as i64
    }

    /// Whether each of the film's pictures is in as many of the file's.
    pub(crate) fn is_even(&self) -> bool {
        is_whole(self.every)
    }

    /// How many of the file's pictures each of the film's is in.
    pub(crate) fn every(&self) -> f64 {
        self.every
    }
}

/// Whether so many of a file's pictures to one of a film's are a whole number of them.
fn is_whole(every: f64) -> bool {
    (every - every.round()).abs() < every * 0.005
}

/// The rhythms there are for one film rate: `steps` of them, the numbers from `first` on.
struct Film {
    rate: (u32, u32),
    every: f64,
    first: usize,
    steps: usize,
}

impl Film {
    fn rhythm(&self, step: usize) -> Rhythm {
        Rhythm {
            rate: self.rate,
            every: self.every,
            from: (step as f64 + 0.5) * self.every / self.steps.max(1) as f64,
        }
    }
}

/// The differences between a file's pictures around a place, and the rhythms that they may have.
pub(crate) struct Beat {
    films: Vec<Film>,
    /// How many rhythms there are, number 0 being none.
    rhythms: usize,
    /// How many pictures before each is the one it was compared with: 1, or 2 of fields (those of the other one lie on
    /// other lines).
    apart: i64,
    /// The differences of the pictures from `first` on; below 0 where there is none.
    changes: VecDeque<f32>,
    first: i64,
}

impl Beat {
    /// For a file of `rate` pictures a second, each compared with the one `apart` before it. `None` when there is no film
    /// that it could show.
    pub(crate) fn of(rate: f64, apart: i64) -> Option<Self> {
        let mut films = Vec::new();
        let mut first = 1;
        for (num, den) in FILMS {
            let every = rate * f64::from(den) / f64::from(num);
            // (M6.1154: where each of them has two fields, none is there again two fields later.)
            let fewest = if apart > 1 { 2.02 } else { 1.15 };
            if !(every.is_finite() && (fewest..=5.0).contains(&every)) {
                continue;
            }
            let steps = steps(every);
            films.push(Film {
                rate: (num, den),
                every,
                first,
                steps,
            });
            first = first.saturating_add(steps);
        }
        (!films.is_empty()).then_some(Self {
            films,
            rhythms: first,
            apart,
            changes: VecDeque::new(),
            first: 0,
        })
    }

    /// Begins again, with the file's picture `first` to come.
    pub(crate) fn begin(&mut self, first: i64) {
        self.changes.clear();
        self.first = first;
    }

    /// The next picture differs by `change` from the one it is compared with (`None`: there is none).
    pub(crate) fn push(&mut self, change: Option<f32>) {
        let change = change.filter(|change| change.is_finite() && *change >= 0.0);
        self.changes.push_back(change.unwrap_or(-1.0));
    }

    /// Forgets what tells nothing of the pictures from `picture` on.
    pub(crate) fn forget_before(&mut self, picture: i64) {
        while !self.changes.is_empty() && self.first < picture.saturating_sub(BEFORE) {
            self.changes.pop_front();
            self.first = self.first.saturating_add(1);
        }
    }

    /// The rhythm at `picture`, by the pictures around it that are known; `None` where there is none for certain.
    pub(crate) fn at(&self, picture: i64) -> Option<Rhythm> {
        let place = usize::try_from(picture.checked_sub(self.first)?).ok()?;
        if place >= self.changes.len() {
            return None;
        }
        let path = self.way(place)?;
        let film = self
            .films
            .iter()
            .find(|film| (film.first..film.first + film.steps).contains(&path))?;
        Some(film.rhythm(path - film.first))
    }

    /// The number of the rhythm at `place` on the cheapest way through all the pictures known.
    fn way(&self, place: usize) -> Option<usize> {
        let mut costs = vec![ANOTHER; self.rhythms];
        *costs.first_mut()? = 0.0;
        // Where each way from `place` on was there.
        let mut origins: Vec<usize> = (0..self.rhythms).collect();
        for (index, seen) in self.seen().into_iter().enumerate() {
            let cheapest = least(&costs)?;
            let mut next = Vec::with_capacity(costs.len());
            let mut from = Vec::with_capacity(costs.len());
            self.each_rhythm(|number, film, step| {
                let mut best = (costs.get(number).copied().unwrap_or(f32::MAX), number);
                let mut or = |other: usize, more: f32| {
                    let cost = costs.get(other).copied().unwrap_or(f32::MAX) + more;
                    if cost < best.0 {
                        best = (cost, other);
                    }
                };
                or(cheapest, ANOTHER);
                if let Some(film) = film {
                    or(film.first + (step + 1) % film.steps, A_LITTLE);
                    or(film.first + (step + film.steps - 1) % film.steps, A_LITTLE);
                }
                let cost = match film {
                    None => seen.unknown,
                    Some(film) if self.is_again(film, step, index) => seen.again,
                    Some(_) => seen.new,
                };
                next.push(best.0 + cost);
                from.push(best.1);
            });
            if index > place {
                origins = from
                    .iter()
                    .map(|before| origins.get(*before).copied().unwrap_or(0))
                    .collect();
            }
            costs = next;
        }
        origins.get(least(&costs)?).copied()
    }

    /// `each` of the rhythms' numbers, with its film and which of the film's it is.
    fn each_rhythm(&self, mut each: impl FnMut(usize, Option<&Film>, usize)) {
        each(0, None, 0);
        for film in &self.films {
            for step in 0..film.steps {
                each(film.first + step, Some(film), step);
            }
        }
    }

    /// Whether the rhythm `step` of `film` has the same picture at the place `index` as in the one that it was compared
    /// with.
    fn is_again(&self, film: &Film, step: usize, index: usize) -> bool {
        let rhythm = film.rhythm(step);
        let picture = self
            .first
            .saturating_add(i64::try_from(index).unwrap_or(i64::MAX));
        rhythm.film_picture(picture) == rhythm.film_picture(picture.saturating_sub(self.apart))
    }

    /// What each picture says.
    fn seen(&self) -> Vec<Seen> {
        let changes: Vec<f32> = self.changes.iter().copied().collect();
        let same: Vec<(f32, f32)> = (0..changes.len())
            .map(|index| same_again(&changes, index))
            .collect();
        (0..same.len())
            .map(|index| {
                let (same_here, weight) = same.get(index).copied().unwrap_or_default();
                let around = same.get(near(index, same.len())).unwrap_or_default();
                let all: f32 = around.iter().map(|(_, weight)| weight).sum();
                let again: f32 = around.iter().map(|(same, weight)| same * weight).sum();
                // How likely one of them is the same as before, with no rhythm known.
                let likely = (again + 0.5) / (all + 1.0);
                let mixed =
                    |again: f32, new: f32| weight * (same_here * again + (1.0 - same_here) * new);
                Seen {
                    unknown: mixed(-likely.ln(), -(1.0 - likely).ln()),
                    again: mixed(AGREES, NOT_AGAIN),
                    new: mixed(NOT_NEW, AGREES),
                }
            })
            .collect()
    }
}

/// What a picture costs with no rhythm known, in one that shows the same again there, and in one with a new one there.
struct Seen {
    unknown: f32,
    again: f32,
    new: f32,
}

/// How many places one of the file's pictures is cut into, for where a film's starts with `every` of them to one of its:
/// the rhythms differ only there when `every` is nearly a fraction; so many are there for the whole of a film's picture.
fn steps(every: f64) -> usize {
    let parts = (1..=12)
        .map(f64::from)
        .find(|parts| {
            let all = every * parts;
            (all - all.round()).abs() < 0.03
        })
        .unwrap_or(8.0);
    ((every * parts).round() as usize).max(1)
}

/// The places near `index` of `count`.
fn near(index: usize, count: usize) -> std::ops::Range<usize> {
    index.saturating_sub(NEAR)..index.saturating_add(NEAR + 1).min(count)
}

/// The number of the least of `costs`, the first of equal ones.
fn least(costs: &[f32]) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (number, cost) in costs.iter().enumerate() {
        if best.is_none_or(|(_, least)| *cost < least) {
            best = Some((number, *cost));
        }
    }
    best.map(|(number, _)| number)
}

/// How far (0 to 1) the picture `index` is the same as the one before it, by `changes`, and how much that says: nothing in
/// a still or black part, or next to one.
fn same_again(changes: &[f32], index: usize) -> (f32, f32) {
    let Some(change) = changes.get(index).filter(|change| **change >= 0.0) else {
        return (0.0, 0.0);
    };
    let around = near(index, changes.len());
    let before = usual_change(changes.get(around.start..=index).unwrap_or_default());
    let after = usual_change(changes.get(index..around.end).unwrap_or_default());
    let usual = match (before, after) {
        (Some(before), Some(after)) => before.min(after),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => return (0.0, 0.0),
    };
    let weight = ((usual - STILL) / STILL).clamp(0.0, 1.0);
    let share = change / usual.max(STILL);
    (((0.45 - share) / 0.3).clamp(0.0, 1.0), weight)
}

/// How much two different pictures differ, by `changes`: the third most of them (the most may be cuts); `None` for too few.
fn usual_change(changes: &[f32]) -> Option<f32> {
    let mut most = [0.0_f32; 3];
    let mut known = 0;
    for change in changes.iter().filter(|change| **change >= 0.0) {
        known += 1;
        let mut change = *change;
        for slot in &mut most {
            if change > *slot {
                std::mem::swap(&mut change, slot);
            }
        }
    }
    (known >= FEWEST).then_some(most[2])
}
