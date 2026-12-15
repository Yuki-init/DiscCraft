//! M6.1165: video that goes on a Blu-ray as it is, a picture longer or shorter, for the clip after it to start where the
//! timeline has it.
//!
//! A timeline counts frames of the disc's standard, 29.97 or 25 a second, and a film title has 23.976 or 24 pictures a
//! second: a clip that goes on the disc as it is has up to about half a picture more or fewer than its place. Clip after
//! clip that added up, to more than a second on a title of a hundred of them. Now one that would end more than half a picture
//! from its end on the timeline gets one more picture, encoded beside its own ([`Encoded`]), or has its last one left out.
//! That one is the last to be shown, seldom the last to be decoded: then the last group of pictures is encoded without it.

use disccraft_transcode::hd::AccessUnit;

use crate::h264_cut::{Kept, end_before, frame_of};

/// The longest stretch that is encoded for a clip to have a picture fewer, in seconds: a Blu-ray's groups of pictures are up
/// to two seconds long.
pub const LONGEST_AGAIN: u64 = 3;

/// The longest that a clip's last picture is shown for when its file ends before its place does, in seconds: a file's length
/// is what its header says, and these pictures are encoded.
const LONGEST_HELD: u64 = 600;

/// The pictures of a second, `rate` of them rounded up.
fn second(rate: (u32, u32)) -> u64 {
    rate.0.div_ceil(rate.1.max(1)).into()
}

/// The pictures (of `rate` a second) that `units` are shown for: to the end of the last one.
fn pictures(units: &[AccessUnit], rate: (u32, u32)) -> Option<u64> {
    let first = units.iter().map(|unit| unit.pts).min()?;
    let last = units.iter().map(|unit| unit.pts).max()?;
    let last = frame_of(last.checked_sub(first)?, rate)?;
    u64::try_from(last).ok()?.checked_add(1)
}

/// What plays of the stream `units` when the part `kept` of it, with `before` encoded pictures in front, is to be `wanted`
/// pictures of `rate` a second long. Pictures are encoded behind its own if `encodes`; `None` when it cannot be that long.
pub(crate) fn of_length(
    mut kept: Kept,
    units: &[AccessUnit],
    (rate, before, wanted): ((u32, u32), u64, u64),
    encodes: bool,
) -> Option<Kept> {
    if !encodes {
        kept.missed = None;
    }
    let missed = kept.missed.take();
    let own = pictures(&kept.units, rate)?;
    let behind = wanted.checked_sub(before)?;
    let Some(count) = behind.checked_sub(own) else {
        return shorter(kept, units, (rate, behind), encodes);
    };
    if count > 0 {
        if !encodes || count > LONGEST_HELD.saturating_mul(second(rate)) {
            return None;
        }
        // The ones the file shows next; its last one again when there are none.
        let next = || {
            let last = kept.indices.iter().filter_map(|unit| units.get(*unit));
            let last = last.map(|unit| unit.pts).max()?;
            let next = units.iter().map(|unit| unit.pts).filter(|pts| *pts > last);
            Some(next.min().unwrap_or(last))
        };
        let first = missed.map(|(first, _)| first).or_else(next)?;
        kept.missed = Some((first, u32::try_from(count).ok()?));
    }
    Some(kept)
}

/// `kept` of the stream `units` with only the first `wanted` of its own pictures (of `rate` a second): without the units of
/// the others when those are decoded last, else without its last group of pictures, whose first ones are encoded.
fn shorter(
    kept: Kept,
    units: &[AccessUnit],
    (rate, wanted): ((u32, u32), u64),
    encodes: bool,
) -> Option<Kept> {
    let origin = kept.units.iter().map(|unit| unit.pts).min()?;
    let shown = |pts: i64| u64::try_from(frame_of(pts.checked_sub(origin)?, rate)?).ok();
    let goes = |unit: &AccessUnit| shown(unit.pts).is_none_or(|shown| shown >= wanted);
    let first = kept.units.iter().position(goes)?;
    if first > 0 && kept.units.get(first..)?.iter().all(goes) {
        return Some(up_to(kept, first, None));
    }
    if !encodes {
        return None;
    }
    let (group, end, pictures) = (1..kept.units.len()).rev().find_map(|unit| {
        let _ = kept.units.get(unit).filter(|unit| unit.keyframe)?;
        let (end, _) = end_before(&kept.units, unit)?;
        let pictures = wanted.checked_sub(shown(end)?)?;
        // (Nothing of what stays is shown from there on.)
        let apart = kept.units.get(..unit)?.iter().all(|unit| unit.pts < end);
        (pictures > 0 && apart).then_some((unit, end, pictures))
    })?;
    let longest = LONGEST_AGAIN.checked_mul(second(rate))?;
    if pictures > longest {
        return None;
    }
    // When that is in the stream, which the part is timed apart from.
    let (own, whole) = (kept.units.first()?, units.get(*kept.indices.first()?)?);
    let end = end.checked_sub(own.pts)?.checked_add(whole.pts)?;
    let missed = (end, u32::try_from(pictures).ok()?);
    Some(up_to(kept, group, Some(missed)))
}

/// The first `units` units of `kept`, and the pictures `missed` behind them.
fn up_to(mut kept: Kept, units: usize, missed: Option<(i64, u32)>) -> Kept {
    kept.indices.truncate(units);
    kept.units.truncate(units);
    kept.missed = missed;
    kept
}

#[cfg(test)]
mod tests {
    use super::of_length;
    use crate::h264_cut::{Kept, trimmed_units};
    use disccraft_project::ClipTrim;
    use disccraft_transcode::hd::AccessUnit;

    const FILM: (u32, u32) = (24_000, 1001);
    /// A frame of the timeline for each picture.
    const START: i64 = 3754;

    /// The 90 kHz time of picture `picture` of a file of film.
    fn time(picture: i64) -> i64 {
        START + picture * 90_000 * 1001 / 24_000
    }

    /// A stream of the pictures `shown`, in decoding order, `true` for those a group starts with.
    fn stream(shown: &[(i64, bool)]) -> Vec<AccessUnit> {
        let unit = |(at, (picture, keyframe)): (usize, &(i64, bool))| AccessUnit {
            offset: at as u64 * 100,
            len: 100,
            pts: time(*picture),
            dts: time(at as i64 - 2),
            keyframe: *keyframe,
        };
        shown.iter().enumerate().map(unit).collect()
    }

    /// Two groups of six pictures, I P B B P B; the second one's I picture leads two when it is `open`.
    fn groups(open: bool) -> Vec<AccessUnit> {
        let first = [
            (0, true),
            (3, false),
            (1, false),
            (2, false),
            (5, false),
            (4, false),
        ];
        let second = if open {
            [
                (8, true),
                (6, false),
                (7, false),
                (11, false),
                (9, false),
                (10, false),
            ]
        } else {
            [
                (6, true),
                (9, false),
                (7, false),
                (8, false),
                (11, false),
                (10, false),
            ]
        };
        stream(&[first, second].concat())
    }

    /// The whole of `units`, to be `wanted` pictures long: which units play, and what is encoded behind them.
    fn whole(
        units: &[AccessUnit],
        wanted: u64,
        encodes: bool,
    ) -> Option<(usize, Option<(i64, u32)>)> {
        let kept = trimmed_units(units, START, ClipTrim::default(), (30_000, 1001)).unwrap();
        let kept = of_length(kept, units, (FILM, 0, wanted), encodes)?;
        assert_eq!(kept.indices, (0..kept.units.len()).collect::<Vec<_>>());
        Some((kept.units.len(), kept.missed))
    }

    #[test]
    fn a_picture_more_is_encoded_behind_the_last_one() {
        let units = groups(false);
        assert_eq!(whole(&units, 12, true), Some((12, None)));
        assert_eq!(whole(&units, 12, false), Some((12, None)));
        // The file has no other: its last one again.
        assert_eq!(whole(&units, 13, true), Some((12, Some((time(11), 1)))));
        assert_eq!(whole(&units, 13, false), None);
        // However long its header says it is.
        let ten_minutes = 12 + 600 * 24;
        assert!(whole(&units, ten_minutes, true).is_some());
        assert_eq!(whole(&units, ten_minutes + 1, true), None);
        assert_eq!(whole(&units, u64::MAX, true), None);
    }

    #[test]
    fn without_its_last_picture_the_last_group_is_encoded() {
        // That one is mostly decoded before the one shown before it.
        for open in [false, true] {
            let units = groups(open);
            for left in 7..12 {
                let pictures = u32::try_from(left - 6).unwrap();
                // (Or the pictures that stay are those decoded first: the I picture, up to the first P picture, or an open
                // group's I picture and those it leads.)
                let in_turn = if open { [9, 9] } else { [7, 10] };
                let wanted = if in_turn.contains(&left) {
                    [Some((usize::try_from(left).unwrap(), None)); 2]
                } else {
                    [Some((6, Some((time(6), pictures)))), None]
                };
                assert_eq!(whole(&units, left, true), wanted[0], "{open} {left}");
                assert_eq!(whole(&units, left, false), wanted[1], "{open} {left}");
            }
            // None of the second group's, and some of the first one's: there is none before that.
            assert_eq!(whole(&units, 6, true), Some((6, None)));
            assert_eq!(whole(&units, 6, false), Some((6, None)));
            assert_eq!(whole(&units, 5, true), None);
        }
        // One that is decoded last goes by itself.
        let in_turn: Vec<_> = (0..8).map(|picture| (picture, picture % 4 == 0)).collect();
        for encodes in [false, true] {
            assert_eq!(whole(&stream(&in_turn), 7, encodes), Some((7, None)));
        }
    }

    #[test]
    fn a_long_group_is_not_encoded_for_one_picture() {
        let group = |from: i64, long: i64| {
            let pictures = (from..from + long - 2).map(move |picture| (picture, picture == from));
            pictures.chain([(from + long - 1, false), (from + long - 2, false)])
        };
        let units = |long| stream(&group(0, 24).chain(group(24, long)).collect::<Vec<_>>());
        assert_eq!(
            whole(&units(72), 95, true),
            Some((24, Some((time(24), 71))))
        );
        assert_eq!(whole(&units(74), 97, true), None);
    }

    /// A clip cut in front of an open group's I picture, as older projects have it, misses the pictures that one leads.
    #[test]
    fn what_a_cut_misses_is_made_longer_or_shorter() {
        let units = groups(true);
        let kept = || {
            let trim = ClipTrim {
                start: 0,
                end: Some(10),
            };
            trimmed_units(&units, START, trim, (30_000, 1001)).unwrap()
        };
        assert_eq!(kept().missed, Some((time(6), 2)));
        let missed = |wanted: u64, encodes| {
            let kept: Kept = of_length(kept(), &units, (FILM, 3, 3 + wanted), encodes)?;
            assert_eq!(kept.units.len(), 6);
            Some(kept.missed.map(|(first, count)| {
                assert_eq!(first, time(6));
                count
            }))
        };
        let encoded: Vec<_> = (5..10).map(|wanted| missed(wanted, true)).collect();
        assert_eq!(
            encoded,
            [
                None,
                Some(None),
                Some(Some(1)),
                Some(Some(2)),
                Some(Some(3))
            ]
        );
        assert_eq!(missed(6, false), Some(None));
        assert_eq!(missed(7, false), None);
        // Fewer than what is in front of them.
        assert!(of_length(kept(), &units, (FILM, 9, 8), true).is_none());
    }
}
