//! M6.1109: files whose pictures come at one rate, but whose times waver by some milliseconds: what phones, webcams,
//! browsers and the screen recorders of graphics cards write, which note when each picture arrived. On a disc of nearly
//! that rate a picture written a little late was left out for the one before it, which was shown twice, and the next one
//! came in its place: a picture in four stuttered (at 29.97 frames a second with times 3 ms off on average). [`times`]
//! tells when such pictures would be shown evenly: each on the straight line through the times of the pictures around it.

use std::ops::{Range, RangeInclusive};

use filmcraft_time::Tick;

use crate::TICKS_PER_SECOND;

/// The fewest pictures in a row a rate is told by.
const FEWEST: usize = 90;
/// How far from their places pictures are, of a picture's length, all but one in [`LATE_ONE_OF`] of them: beyond that the
/// rate is another one.
const OFF: f64 = 0.35;
const LATE_ONE_OF: usize = 50;
/// And each of them at most, of a picture's length and in ticks (12 ms, less than is seen against the sound): a recorder
/// that lost its step is a whole picture off.
const MOST_OFF: f64 = 0.75;
const MOST_TICKS: f64 = (TICKS_PER_SECOND / 1000 * 12) as f64;
/// The shortest and the longest picture looked for (ticks): 250 and 5 a second.
const LENGTHS: RangeInclusive<f64> =
    (TICKS_PER_SECOND / 250) as f64..=(TICKS_PER_SECOND / 5) as f64;

/// When the pictures whose times in the file are `stored` (in order, no two alike) are shown evenly, and how far the
/// farthest of them is moved (ticks); `None` when nowhere [`FEWEST`] of them come at one rate. Pictures may be missing
/// between them. Where a file has no rate, its own times stay.
pub(crate) fn times(stored: &[Tick]) -> Option<(Vec<Tick>, i64)> {
    let first = stored.first()?.0;
    // Ticks from the first one: the numbers stay small enough to be exact.
    let times: Vec<f64> = stored
        .iter()
        .map(|time| time.0.saturating_sub(first) as f64)
        .collect();
    let mut shown = times.clone();
    let mut even: Vec<Range<usize>> = Vec::new();
    let mut runs: Vec<Range<usize>> = std::iter::once(0..times.len()).collect();
    while let Some(run) = runs.pop() {
        if run.len() < FEWEST {
            continue;
        }
        match times.get(run.clone()).map(evenly) {
            Some(Ok(_)) => even.push(run),
            Some(Err(near)) => {
                // Not at an end: that is a step lost there, and a long file without a rate is told in a few rounds.
                let end = run.len() / 8;
                let middle = run.start + near.clamp(end, run.len() - end);
                runs.push(middle..run.end);
                runs.push(run.start..middle);
            }
            None => {}
        }
    }
    if even.is_empty() {
        return None;
    }
    let mut free = 0;
    for (number, run) in even.iter().enumerate() {
        let until = even.get(number + 1).map_or(times.len(), |next| next.start);
        let run = grown(&times, run.clone(), free..until);
        free = run.end;
        let line = times.get(run.clone()).and_then(|own| evenly(own).ok());
        if let (Some(shown), Some(line)) = (shown.get_mut(run), line) {
            shown.copy_from_slice(&line);
        }
    }
    let mut farthest = 0i64;
    let mut before = None;
    let shown = shown
        .iter()
        .zip(stored)
        .map(|(shown, stored)| {
            // (One after the other also where two runs meet. `as` saturates.)
            let mut time = first.saturating_add(shown.round() as i64);
            if let Some(before) = before {
                time = time.max(i64::saturating_add(before, 1));
            }
            before = Some(time);
            farthest = farthest.max(time.saturating_sub(stored.0).saturating_abs());
            Tick(time)
        })
        .collect();
    Some((shown, farthest))
}

/// The pictures `run`, which come at one rate, and those beside them that do too, of the ones in `free`.
fn grown(times: &[f64], mut run: Range<usize>, free: Range<usize>) -> Range<usize> {
    let is_even = |run: &Range<usize>| {
        times
            .get(run.clone())
            .is_some_and(|own| evenly(own).is_ok())
    };
    // (Twice as far each time, then half as far.)
    let (mut step, mut doubles) = (run.len(), true);
    while step > 0 {
        let sooner = run.start.saturating_sub(step).max(free.start)..run.end;
        let later = run.start..run.end.saturating_add(step).min(free.end);
        let mut grew = false;
        for wider in [sooner, later] {
            let wider = wider.start.min(run.start)..wider.end.max(run.end);
            if wider != run && is_even(&wider) {
                run = wider;
                grew = true;
            }
        }
        doubles &= grew;
        step = if doubles { run.len() } else { step / 2 };
    }
    run
}

/// When pictures shown at `times` would be at one rate, or which of them is the farthest from that: near it another rate
/// begins, or a step was lost.
fn evenly(times: &[f64]) -> Result<Vec<f64>, usize> {
    // (Over some pictures first: long and short ones may take turns. That is too long when many are missing.)
    at_rate(times, length(times, 8)).or_else(|near| {
        let next = at_rate(times, length(times, 1));
        next.map_err(|_| near)
    })
}

/// [`evenly`] of pictures that are about `length` long.
fn at_rate(times: &[f64], length: Option<f64>) -> Result<Vec<f64>, usize> {
    let middle = times.len() / 2;
    let places = places(times, length.ok_or(middle)?);
    let line = Line::through(&places, times).ok_or(middle)?;
    let even: Vec<f64> = places.iter().map(|place| line.at(*place)).collect();
    let off = |(time, even): (&f64, &f64)| (time - even).abs();
    let late = times.iter().zip(&even).map(off);
    let late = late.filter(|off| *off > OFF * line.step).count();
    let (worst, off) = times
        .iter()
        .zip(&even)
        .map(off)
        .enumerate()
        .max_by(|one, other| one.1.total_cmp(&other.1))
        .ok_or(middle)?;
    let is_near = off <= (MOST_OFF * line.step).min(MOST_TICKS);
    if is_near && late <= times.len() / LATE_ONE_OF {
        Ok(even)
    } else {
        Err(worst)
    }
}

/// How long most of the pictures shown at `times` are, each `over` of them taken together, when that may be a rate.
fn length(times: &[f64], over: usize) -> Option<f64> {
    let mut lengths: Vec<f64> = times
        .iter()
        .zip(times.iter().skip(over))
        .map(|(one, next)| (next - one) / over as f64)
        .collect();
    let middle = lengths.len() / 2;
    if lengths.is_empty() {
        return None;
    }
    let (_, length, _) = lengths.select_nth_unstable_by(middle, f64::total_cmp);
    let mut length = *length;
    // Pictures that are missing make the middle one too long: the mean of those near it, a few times.
    for _ in 0..3 {
        let near = |own: &&f64| (0.7 * length..=1.3 * length).contains(*own);
        let (count, sum) = lengths
            .iter()
            .filter(near)
            .fold((0.0, 0.0), |(count, sum), own| (count + 1.0, sum + own));
        length = sum / count;
    }
    LENGTHS.contains(&length).then_some(length)
}

/// How many pictures of `length` there would be before each one shown at `times`, were none missing. Both where the
/// pictures are and how long they are is learnt on the way: the rate may be a little off.
fn places(times: &[f64], mut length: f64) -> Vec<f64> {
    /// How much of a picture's distance from its place moves the places after it, and their distance from each other.
    const MOVES: f64 = 1.0 / 8.0;
    const LENGTHENS: f64 = 1.0 / 256.0;
    let (mut place, mut at) = (0.0, times.first().copied().unwrap_or(0.0));
    let mut places: Vec<f64> = times
        .iter()
        .map(|time| {
            let steps = ((time - at) / length).round();
            place += steps;
            at += steps * length;
            let off = time - at;
            at += off * MOVES;
            length += off * LENGTHENS;
            place
        })
        .collect();
    // One that came so late or so early that it is nearer to the next or to the last one's place has the one left empty.
    for number in 1..places.len() {
        let next = places.get(number + 1).copied().unwrap_or(f64::INFINITY);
        if let Some([before, place]) = places.get_mut(number - 1..=number)
            && *place <= *before
            && *before + 1.0 < next
        {
            *place = *before + 1.0;
        }
    }
    let mut next = f64::INFINITY;
    for place in places.iter_mut().rev() {
        *place = place.min(next - 1.0);
        next = *place;
    }
    places
}

/// A straight line: the time of the picture at each place.
struct Line {
    start: f64,
    step: f64,
}

impl Line {
    /// The one nearest to `times` at `places` (least squares).
    fn through(places: &[f64], times: &[f64]) -> Option<Self> {
        let count = places.len() as f64;
        let mean = |values: &[f64]| values.iter().sum::<f64>() / count;
        let (place, time) = (mean(places), mean(times));
        let (mut along, mut across) = (0.0, 0.0);
        for (at, own) in places.iter().zip(times) {
            along += (at - place) * (at - place);
            across += (at - place) * (own - time);
        }
        let step = across / along;
        (step.is_finite() && step > 0.0).then_some(Self {
            start: time - step * place,
            step,
        })
    }

    fn at(&self, place: f64) -> f64 {
        self.start + self.step * place
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::times;
    use crate::TICKS_PER_SECOND;
    use filmcraft_time::Tick;

    const MILLISECOND: i64 = TICKS_PER_SECOND / 1000;

    /// Seconds in ticks.
    fn ticks(seconds: f64) -> Tick {
        Tick((seconds * TICKS_PER_SECOND as f64).round() as i64)
    }

    /// The same numbers each time, up to `most` either way.
    fn wavering(most: f64) -> impl FnMut() -> f64 {
        let mut noise = 5u32;
        move || {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(noise >> 8) / f64::from(1u32 << 24) * 2.0 - 1.0) * most
        }
    }

    /// M6.1109: pictures at one rate are shown evenly whatever their times say, with some missing too, and over a long file
    /// whose rate is not the nominal one.
    #[test]
    fn wavering_pictures_are_shown_evenly() {
        for (rate, most, missing) in [
            (30.0, 0.0085, 0),
            (29.98, 0.006, 0),
            (60.0, 0.005, 0),
            (59.94, 0.004, 7),
            (15.0, 0.0085, 0),
        ] {
            let mut off = wavering(most);
            let numbers: Vec<i64> = (0..20_000)
                .filter(|index| missing == 0 || index % missing != 3)
                .collect();
            let stored: Vec<Tick> = numbers
                .iter()
                .map(|index| {
                    // (One now and then comes later still.)
                    let late = if index % 211 == 100 { 0.003 } else { 0.0 };
                    ticks(*index as f64 / rate + off() + late)
                })
                .collect();
            let (shown, farthest) = times(&stored).unwrap();
            for (number, shown) in numbers.iter().zip(&shown) {
                let own = ticks(*number as f64 / rate);
                assert!(
                    (shown.0 - own.0).abs() < MILLISECOND / 4,
                    "{rate}: {number} at {} ms",
                    (shown.0 - own.0) as f64 / MILLISECOND as f64
                );
            }
            assert!(farthest > ticks(most * 0.9).0 && farthest < ticks(most * 1.1 + 0.003).0);
        }
    }

    /// Where the rate changes, each part is even by itself; pictures without a rate keep their times, and so do too few.
    #[test]
    fn pictures_without_a_rate_keep_their_times() {
        let mut off = wavering(0.004);
        let mut at = 0.0;
        let own: Vec<f64> = (0..1200)
            .map(|index| {
                // 30 a second, then 24, then one now and then.
                at += match index {
                    0..500 => 1.0 / 30.0,
                    500..1000 => 1.0 / 24.0,
                    _ => [0.05, 0.31, 0.12, 0.07, 0.83][index % 5],
                };
                at
            })
            .collect();
        let stored: Vec<Tick> = own.iter().map(|at| ticks(at + off())).collect();
        let (shown, _) = times(&stored).unwrap();
        for (index, (shown, own)) in shown.iter().zip(&own).enumerate() {
            let off = (shown.0 - ticks(*own).0).abs();
            // (Beside a change some keep theirs.)
            let even = matches!(index, 0..490 | 510..990);
            assert!(off < MILLISECOND * if even { 2 } else { 13 }, "{index}");
            assert!(index < 1010 || *shown == stored[index], "{index}");
        }
        assert!(shown.windows(2).all(|pair| pair[0] < pair[1]));

        let few: Vec<Tick> = (0..80)
            .map(|index| ticks(f64::from(index) / 30.0))
            .collect();
        assert!(times(&few).is_none());
        let at_once: Vec<Tick> = (0..500).map(Tick).collect();
        assert!(times(&at_once).is_none());
        assert!(times(&[]).is_none());
    }
}
