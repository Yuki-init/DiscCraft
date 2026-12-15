//! Projects from before M6.827, when the last one to three pictures of an MP4 file that holds them back (B pictures, and
//! no edit list) were not counted: its clips are that much longer now, and what is behind one on its timeline, the
//! chapters, the sound, the subtitles and the other clips, would no longer be where the project's author put it. Such a
//! clip gets the out point it had.
//!
//! And projects from before M6.859, when a clip of an AVI or an Ogg file went on for as long as the file's sound, its last
//! picture held: such a clip ends with its picture now, and what is behind it moves up to it. The MPEG-2 of a program stream
//! was as long as its pictures make, though the recording was paused between them: such a clip is as long as the recording
//! took now (M6.1082), and what is behind it moves along.
//!
//! M6.1160: other files are counted otherwise too since 0.1.0-alpha.28 (recordings cut in the middle of a GOP, joined ones,
//! film with 3:2 pull-down, H.264 coded in field pictures). What they were is not asked of the file but of the timeline: the
//! sound of the next clip and the chapter at its head are where that clip started then.

use std::collections::{BTreeMap, BTreeSet};

use disccraft_project::{Asset, AssetId, ClipTrim, Project, Timeline, TimelineId, VideoStandard};

use crate::Session;
use crate::commands::ClipPlace;

/// Gives each clip of `project`, when it is from before M6.827, the out point that keeps what is behind it in its
/// place. The last clip of a track has nothing behind it and plays to the last picture of its file.
pub(crate) fn keep(project: &mut Project) {
    if std::mem::replace(&mut project.counts_last_pictures, true) {
        return;
    }
    let rate = project.settings.frame_rate().as_f64();
    let (assets, mut ends) = (&project.assets, BTreeMap::new());
    let mut end_of = |asset: AssetId| {
        *ends
            .entry(asset)
            .or_insert_with(|| assets.get(&asset).and_then(|asset| end_before(asset, rate)))
    };
    for timeline in project.timelines.values_mut() {
        let videos = timeline.videos();
        let behind = videos.len().saturating_sub(1);
        for (clip, video) in videos.into_iter().enumerate().take(behind) {
            let trim = timeline.video_trim(clip);
            if trim.end.is_some() {
                continue;
            }
            let Some(end) = end_of(video).filter(|end| *end > trim.start) else {
                continue;
            };
            if timeline.video_trims.len() <= clip {
                timeline
                    .video_trims
                    .resize(clip.saturating_add(1), ClipTrim::default());
            }
            if let Some(slot) = timeline.video_trims.get_mut(clip) {
                slot.end = Some(end);
            }
        }
        for track in &mut timeline.audio {
            let clips = track.clips();
            let behind = clips.len().saturating_sub(1);
            for (number, mut clip) in clips.into_iter().take(behind) {
                if clip.trim_end.is_none()
                    && let Some(end) = end_of(clip.asset).filter(|end| *end > clip.trim_start)
                {
                    clip.trim_end = Some(end);
                    let _ = track.set_clip(number, clip);
                }
            }
        }
    }
}

/// The frames `asset`'s file was taken to play, `rate` a second, when it is one whose last pictures were not counted.
fn end_before(asset: &Asset, rate: f64) -> Option<u32> {
    let seconds = disccraft_transcode::seconds_without_the_last_pictures(&asset.media_file())?;
    // `as` saturates; a clip's length is far inside the range.
    Some((seconds * rate).round() as u32).filter(|frames| *frames > 0)
}

/// The frames of the timeline that the video `asset` was taken to play by a program from before M6.859 (its sound went on
/// after its picture, or M6.1082 its pictures stopped for a while), and those it plays. The second is only asked of one that
/// another clip follows (`is_followed`): the file is read through to tell, and nothing else is behind it.
fn then_and_now(session: &mut Session, asset: AssetId, is_followed: bool) -> Option<[i64; 2]> {
    let rate = session.project.settings.frame_rate();
    let file = session
        .project
        .assets
        .get(&asset)?
        .media_file()
        .into_owned();
    if let Some(before) = disccraft_transcode::seconds_with_the_sound_after(&file) {
        let now = disccraft_transcode::probe_seconds(&file).ok()?;
        // `as` saturates; a clip's length is far inside the range.
        return Some([before, now].map(|seconds| (seconds * rate.as_f64()).round() as i64));
    }
    let groups = disccraft_transcode::groups(&file).filter(|_| is_followed)?;
    if !disccraft_dvd::is_put_on_time(&file) {
        return None;
    }
    let frame = match session.project.settings.standard {
        VideoStandard::Ntsc => 900_900,
        VideoStandard::Pal => 1_080_000,
    };
    let now = crate::commands::file_frames(session, asset, &file).ok()?;
    Some([groups.gops.counted_in(frame).frames, now])
}

/// Whether the file at `path` is an MPEG program or transport stream (also one with a time in front of each packet).
fn is_stream(path: &std::path::Path) -> bool {
    use std::io::Read as _;
    let mut head = Vec::new();
    let read = std::fs::File::open(path).and_then(|file| file.take(1024).read_to_end(&mut head));
    let packets = |at: usize, size: usize| {
        (0..4_usize).all(|packet| head.get(at.saturating_add(packet * size)) == Some(&0x47))
    };
    read.is_ok()
        && (disccraft_psmux::demux::is_program_stream(&head) || packets(0, 188) || packets(4, 192))
}

/// How long clip `clip` of a timeline, at frame `at` of it then, was when the project was made, as the timeline itself tells:
/// the next clip's sound, and the chapter at its head, are where that clip started then, while its picture starts where the
/// file ends today (M6.1160). `places` are the clips as they are today. `None` where nothing tells.
fn told_by_the_next(
    session: &Session,
    timeline: &Timeline,
    places: &[ClipPlace],
    (clip, at): (usize, i64),
) -> Option<i64> {
    let (place, behind) = (places.get(clip)?, places.get(clip.saturating_add(1)..)?);
    let next = behind.first()?;
    let rate = session.project.settings.frame_rate();
    let is_alike = |asset: AssetId, start: u32| asset == next.asset && start == next.trim_start;
    let sounds: BTreeSet<i64> = timeline
        .audio
        .iter()
        .flat_map(|track| track.clips())
        .filter(|(_, sound)| is_alike(sound.asset, sound.trim_start))
        .map(|(_, sound)| i64::from(sound.start))
        .filter(|start| *start > at)
        .collect();
    // With the sound of one of them gone, or put elsewhere twice, it is not known whose the first is.
    let alike = behind
        .iter()
        .filter(|place| is_alike(place.asset, place.trim_start))
        .count();
    let start = *sounds.first().filter(|_| sounds.len() == alike)?;
    let gap = i64::from(timeline.video_gap(clip.saturating_add(1)));
    let then = start.saturating_sub(gap).saturating_sub(at);
    if then == place.frames {
        return Some(then);
    }
    let has_chapter = |frame: i64| {
        let mut chapters = timeline.chapters.iter().skip(1);
        chapters.any(|chapter| rate.frame_at(chapter.time) == frame)
    };
    if then > 0 && has_chapter(start) {
        return Some(then);
    }
    // Its chapter is where its picture is: the sound was moved by hand.
    if has_chapter(at.saturating_add(place.frames).saturating_add(gap)) {
        return Some(place.frames);
    }
    let file = session.project.assets.get(&place.asset)?.media_file();
    let is_whole = timeline.video_trim(clip).end.is_none();
    (then > 0 && is_whole && is_stream(&file)).then_some(then)
}

/// Moves what is behind the clips of `session`'s project, when it is from before M6.859, whose files' sound runs on
/// after their picture, or whose pictures stop for a while; and what is behind those whose files are counted otherwise since
/// (M6.1160).
pub(crate) fn end_with_pictures(session: &mut Session) {
    if std::mem::replace(&mut session.project.ends_with_pictures, true) {
        return;
    }
    let mut videos: BTreeMap<AssetId, bool> = BTreeMap::new();
    for timeline in session.project.timelines.values() {
        let clips = timeline.videos();
        for video in &clips {
            *videos.entry(*video).or_default() |= clips.len() > 1;
        }
    }
    let lengths: BTreeMap<AssetId, [i64; 2]> = videos
        .into_iter()
        .filter_map(|(video, followed)| Some((video, then_and_now(session, video, followed)?)))
        .collect();
    for (id, timeline) in session.project.timelines.clone() {
        // (Nothing is behind a single clip, and a long file takes a while to read through.)
        let videos = timeline.videos();
        if videos.len() < 2 && !videos.iter().any(|video| lengths.contains_key(video)) {
            continue;
        }
        // A timeline with a file that cannot be read stays as it is.
        let Ok(places) = crate::commands::clip_places(session, id) else {
            continue;
        };
        let mut held = Vec::new();
        let mut halved = Vec::new();
        let mut at = 0_i64;
        for (clip, place) in places.iter().enumerate() {
            at = at.saturating_add(i64::from(timeline.video_gap(clip)));
            let trim = timeline.video_trim(clip);
            let known = lengths.get(&place.asset).map(|ends| {
                let [before, now] =
                    ends.map(|end| trim.end.map_or(end, |trim| end.min(i64::from(trim))));
                before.saturating_sub(now)
            });
            let told = told_by_the_next(session, &timeline, &places, (clip, at))
                .map(|then| then.saturating_sub(place.frames));
            // An out point behind the end the file has today.
            let cut = trim.end.filter(|_| clip.saturating_add(1) < places.len());
            let cut = cut.map(|end| {
                let wanted = i64::from(end).saturating_sub(i64::from(trim.start));
                wanted.saturating_sub(place.frames).max(0)
            });
            let longer = told.or(known).or(cut).unwrap_or(0);
            let then = place.frames.saturating_add(longer);
            if known.is_none() && longer > place.frames / 4 {
                halved.push((at, then, place.frames));
            }
            held.push(longer);
            at = at.saturating_add(then);
        }
        if held.iter().all(|held| *held == 0) {
            continue;
        }
        let before = session.project.clone();
        chapters_with_their_pictures(session, id, &halved);
        if crate::commands::close_up(session, id, &held).is_err() {
            session.project = before;
        }
    }
}

/// Puts the chapters in the clips that were far longer than their files (start and length then, and the length today) at
/// their pictures: H.264 coded in field pictures was counted by the fields, and the monitor showed it at half its speed.
fn chapters_with_their_pictures(session: &mut Session, id: TimelineId, clips: &[(i64, i64, i64)]) {
    let rate = session.project.settings.frame_rate();
    let Some(timeline) = session.project.timeline_mut(id) else {
        return;
    };
    for chapter in timeline.chapters.iter_mut().skip(1) {
        let frame = rate.frame_at(chapter.time);
        let within = |(start, then, _): &&(i64, i64, i64)| {
            frame > *start && frame < start.saturating_add(*then)
        };
        if let Some((start, then, now)) = clips.iter().find(within) {
            let into = frame.saturating_sub(*start).saturating_mul(*now);
            let into = into.checked_div(*then).unwrap_or(0);
            chapter.time = rate.tick_of(start.saturating_add(into));
        }
    }
}
