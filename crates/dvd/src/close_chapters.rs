//! M6.1117: chapters close to each other. Every chapter of a DVD starts a cell, and a cell a GOP of its own, so two chapters
//! take two pictures at the least. Film has four pictures for five frames of the disc (3:2 pulldown): two chapters a frame
//! apart may both be nearest to one of them, and the build stopped there. Now the one of them that is nearer to the picture
//! before or behind it takes that, so that each is there, a picture (1/24 second) beside its own at the most. So do a file's
//! own chapters that are within one frame.
//!
//! Encore's guide ("Adobe Encore DVD 2.0 User Guide", "Adding chapter points"; the same in CS3's): a chapter in MPEG-2 video
//! goes to a GOP, the next one when the one before it has a chapter; chapters are 15 frames apart at the least on an NTSC
//! disc and 12 on a PAL one; video that is yet to be transcoded takes them anywhere and gets a GOP at each, and H.264 on a
//! Blu-ray has no such limit. So two that are nearer are taken here too, and Project Check warns of them.

use disccraft_project::{DiscKind, Project, Tick, TimelineId, VideoStandard};

/// The GOPs of `gops` (when each is shown, in order) that cells wanted at `wanted` (in order) start at: one of its own
/// for each, all together the nearest there are. `None` when there are fewer GOPs than cells.
fn own_gops(gops: &[i64], wanted: &[i64]) -> Option<Vec<usize>> {
    // How far the cells up to one are from their times when they have the GOPs before each one alone.
    let mut before: Vec<Option<i64>> = vec![Some(0); gops.len().saturating_add(1)];
    // Which GOP each cell takes then, with those up to each one.
    let mut taken: Vec<Vec<Option<usize>>> = Vec::with_capacity(wanted.len());
    for time in wanted {
        let mut least: Option<(i64, usize)> = None;
        let mut distances = vec![None];
        let mut row = Vec::with_capacity(gops.len());
        for (number, (gop, before)) in gops.iter().zip(&before).enumerate() {
            let away = gop.saturating_sub(*time).saturating_abs();
            if let Some(distance) = before.map(|before| before.saturating_add(away))
                && least.is_none_or(|(least, _)| distance < least)
            {
                least = Some((distance, number));
            }
            distances.push(least.map(|(distance, _)| distance));
            row.push(least.map(|(_, number)| number));
        }
        before = distances;
        taken.push(row);
    }
    let mut found = Vec::with_capacity(wanted.len());
    let mut left = gops.len();
    for row in taken.iter().rev() {
        left = row.get(left.checked_sub(1)?).copied().flatten()?;
        found.push(left);
    }
    found.reverse();
    Some(found)
}

/// The times `wanted` of a title's chapters (in order, as `gops`, when its GOPs are shown), each at a GOP of its own:
/// as they are when the nearest GOPs of all are different ones, else those of the GOPs they get ([`own_gops`]). `None`
/// when there are fewer GOPs than chapters.
pub(crate) fn on_their_own(gops: &[i64], wanted: &[i64]) -> Option<Vec<i64>> {
    // (The first of equally near ones, as the multiplexer picks it.)
    let nearest = |time: &i64| {
        let away = |gop: &(usize, &i64)| gop.1.saturating_sub(*time).saturating_abs();
        gops.iter().enumerate().min_by_key(away).map(|gop| gop.0)
    };
    let taken: Vec<Option<usize>> = wanted.iter().map(nearest).collect();
    if taken.iter().zip(taken.iter().skip(1)).all(|(a, b)| a < b) {
        return Some(wanted.to_vec());
    }
    let own = own_gops(gops, wanted)?;
    own.iter().map(|gop| gops.get(*gop).copied()).collect()
}

/// The pictures besides `nearest` (those nearest to a clip's chapters, in order) that GOPs have to start on for each of
/// the chapters to have one: none when they are different ones before `end` (the clip's), else those after and those
/// before that the ones too many can take.
pub(crate) fn more_pictures(nearest: &[u64], end: Option<u64>) -> Vec<u64> {
    let different = nearest.iter().zip(nearest.iter().skip(1));
    let last_is_inside = nearest
        .last()
        .zip(end)
        .is_none_or(|(last, end)| *last < end);
    if different.into_iter().all(|(a, b)| a < b) && last_is_inside {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut free = 0;
    for picture in nearest {
        let picture = (*picture).max(free);
        free = picture.saturating_add(1);
        found.push(picture);
    }
    let mut room = end.unwrap_or(u64::MAX);
    for picture in nearest.iter().rev() {
        room = (*picture).min(room.saturating_sub(1));
        found.push(room);
    }
    found
}

/// The least frames there are between two chapters of MPEG-2 video in Encore (module doc).
fn least_apart(standard: VideoStandard) -> i64 {
    match standard {
        VideoStandard::Ntsc => 15,
        VideoStandard::Pal => 12,
    }
}

/// The chapters of `project`'s timelines that are nearer to the one before them than Encore has any, on a DVD: each with
/// its timeline and its number (from 1), and how many frames it is after the other one. They are on the disc; two so near
/// are mostly one set twice. (Not of a timeline with video that goes on the disc as it is: its GOPs say where they can
/// be.)
#[must_use]
pub fn close_chapters(project: &Project) -> Vec<(TimelineId, usize, i64)> {
    if project.settings.kind != DiscKind::Dvd {
        return Vec::new();
    }
    let rate = project.settings.frame_rate();
    let least = least_apart(project.settings.standard);
    let mut found = Vec::new();
    for timeline in project.timelines.values() {
        let times: Vec<Tick> = timeline.chapters.iter().map(|found| found.time).collect();
        let frame = |time: Tick| rate.frame_at(rate.snap_nearest(time));
        let pairs = (2..).zip(times.iter().zip(times.iter().skip(1)));
        // (Two at one time are an error of their own.)
        let mut close = pairs
            .filter(|(_, (one, next))| one < next)
            .map(|(number, (one, next))| (number, frame(*next).saturating_sub(frame(*one))))
            .filter(|(_, apart)| *apart < least)
            .peekable();
        // (The files are read for it only when there are any.)
        if close.peek().is_some() && !crate::stops::has_gops_of_its_own(project, timeline) {
            found.extend(close.map(|(number, apart)| (timeline.id, number, apart)));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn each_cell_gets_a_gop_of_its_own() {
        let gops = [0, 100, 200, 210, 220, 300];
        let on = |wanted: &[i64]| on_their_own(&gops, wanted);
        // As they are when they are apart.
        assert_eq!(on(&[0, 95, 212, 260]), Some(vec![0, 95, 212, 260]));
        // Two at one: the one that is nearer to another takes that, before or behind.
        assert_eq!(on(&[0, 209, 214]), Some(vec![0, 210, 220]));
        assert_eq!(on(&[0, 206, 211]), Some(vec![0, 200, 210]));
        // At the end there is none behind, at the start none before.
        assert_eq!(on(&[0, 299, 301]), Some(vec![0, 220, 300]));
        assert_eq!(on(&[0, 1, 2]), Some(vec![0, 100, 200]));
        // As many as there are, and one more.
        assert_eq!(on(&[0, 1, 2, 3, 4, 5]), Some(gops.to_vec()));
        assert_eq!(on(&[0, 1, 2, 3, 4, 5, 6]), None);
        assert_eq!(on(&[]), Some(Vec::new()));
        assert_eq!(on_their_own(&[], &[0, 1]), None);
    }

    #[test]
    fn pictures_beside_those_of_two_chapters_start_gops_too() {
        assert!(more_pictures(&[0, 4, 5, 9], Some(10)).is_empty());
        assert!(more_pictures(&[], Some(10)).is_empty());
        let sorted = |nearest: &[u64], end| {
            let mut found = more_pictures(nearest, end);
            found.sort_unstable();
            found.dedup();
            found
        };
        assert_eq!(sorted(&[0, 18, 18, 30], Some(60)), [0, 17, 18, 19, 30]);
        // The last one of a clip of 60 pictures, which are 0 to 59.
        assert_eq!(sorted(&[0, 59, 59], Some(60)), [0, 58, 59, 60]);
        assert_eq!(sorted(&[0, 60], Some(60)), [0, 59, 60]);
    }
}
