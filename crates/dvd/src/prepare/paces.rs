//! M6.1149: the videos that have more pictures a second than the Blu-ray format they are made in shows, and not a whole
//! number of times as many (25 in 23.976 or 24, 29.97 in 25): some of their pictures are left out, and what moves jerks.
//! Each with the formats that show all of its pictures. Neither the footage nor the format is at fault, and a build goes on;
//! it is the choice of the format that nothing else in the program speaks of. (What Encore does: docs/encore-behavior.md.)

use std::path::Path;

use disccraft_project::{
    AssetId, AssetKind, BdVideo, DiscKind, Menu, MenuBackground, MenuId, Project, TimelineId,
};

use super::{asset_goes_as_is, rendering_of, video_frames};

/// Where a video plays that loses some of its pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayedIn {
    /// A timeline's title.
    Timeline(TimelineId),
    /// A menu: behind it, or (M6.1167) in a button of it that moves.
    Menu(MenuId),
}

/// A video whose pictures the format it is made in does not show all of.
#[derive(Clone, Debug, PartialEq)]
pub struct PaceMisfit {
    /// Where it plays.
    pub played_in: PlayedIn,
    /// The video's name.
    pub name: String,
    /// The pictures a second it has: a film's in a file of more, or an interlaced video's fields.
    pub pictures: f64,
    /// The format it is made in, and the pictures or fields a second that this one shows.
    pub format: BdVideo,
    /// See `format`.
    pub shown: f64,
    /// The formats that show all of its pictures, the one of the same size first.
    pub fits: Vec<BdVideo>,
}

impl PaceMisfit {
    /// What the project's check says of it.
    #[must_use]
    pub fn message(&self) -> String {
        let place = match self.played_in {
            PlayedIn::Timeline(id) => format!("timeline {}", id.0),
            PlayedIn::Menu(id) => format!("menu {}", id.0),
        };
        let fits: Vec<&str> = self.fits.iter().map(|format| format.id()).collect();
        let fits = if fits.is_empty() {
            String::new()
        } else {
            format!("; all of them are shown by {}", fits.join(" / "))
        };
        format!(
            "{place}: \"{}\" has {} pictures a second, {} shows {}, and some are left out{fits}",
            self.name,
            rate_text(self.pictures),
            self.format.id(),
            rate_text(self.shown)
        )
    }
}

/// `rate` with as many places as it needs, three at the most ("25", "29.97", "23.976").
fn rate_text(rate: f64) -> String {
    let text = format!("{rate:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The videos of `project`'s titles and menus on an HD Blu-ray that lose some of their pictures there ([`PaceMisfit`]): one
/// for each title or menu that plays each.
#[must_use]
pub fn pace_misfits(project: &Project) -> Vec<PaceMisfit> {
    if project.settings.kind != DiscKind::BluRay || project.settings.bd_video.hd().is_none() {
        return Vec::new();
    }
    let mut misfits = Vec::new();
    for timeline in project.timelines.values() {
        let format = project.title_bd_video(timeline);
        let mut seen: Vec<AssetId> = Vec::new();
        for video in timeline.videos() {
            if seen.contains(&video) {
                continue;
            }
            seen.push(video);
            let place = PlayedIn::Timeline(timeline.id);
            misfits.extend(misfit(project, video, format, place));
        }
    }
    for menu in project.menus.values() {
        // (A menu is made in the disc's format.)
        let format = project.settings.bd_video;
        for video in menu_videos(project, menu) {
            misfits.extend(misfit(project, video, format, PlayedIn::Menu(menu.id)));
        }
    }
    misfits
}

/// The videos that play in `menu`, each once: the one behind it and (M6.1167) those in its buttons when these move.
fn menu_videos(project: &Project, menu: &Menu) -> Vec<AssetId> {
    let mut videos = Vec::new();
    if let MenuBackground::Video { asset, .. } = &menu.background {
        videos.push(*asset);
    }
    if menu.plays_buttons() {
        for thumbnail in project.menu_thumbnails(menu, &|video| video_frames(project, video)) {
            let source = thumbnail.source;
            if !source.still && !videos.contains(&source.asset) {
                videos.push(source.asset);
            }
        }
    }
    videos
}

/// What video `asset` loses in `format` where it is `played_in`.
fn misfit(
    project: &Project,
    asset: AssetId,
    format: BdVideo,
    played_in: PlayedIn,
) -> Option<PaceMisfit> {
    let video = project.assets.get(&asset)?;
    let path = video.media_file();
    let shown = shown_by(format)?;
    if video.kind != AssetKind::Video {
        return None;
    }
    let stored = disccraft_transcode::stored_pictures(&path)?;
    if !leaves_some_out(stored, shown) {
        return None;
    }
    // (A title's video that goes on the disc as it is is not made in the format, and with frame blending none of the
    // pictures is left out. A menu's are always drawn, and never blended.)
    if matches!(played_in, PlayedIn::Timeline(_))
        && (asset_goes_as_is(project, asset) || rendering_of(project, &path).frame_blend)
    {
        return None;
    }
    let pictures = film_in(&path).unwrap_or(stored);
    leaves_some_out(pictures, shown).then(|| PaceMisfit {
        played_in,
        name: video.name.clone(),
        pictures,
        format,
        shown,
        fits: that_fit(pictures, format),
    })
}

/// The pictures a second of the film in the file at `path`, when it has one in more pictures than the film's.
fn film_in(path: &Path) -> Option<f64> {
    let (num, den) = disccraft_transcode::film_in_more_pictures(path)?;
    Some(f64::from(num) / f64::from(den.max(1)))
}

/// The pictures a second that `format` shows: its frames, or an interlaced one's fields.
fn shown_by(format: BdVideo) -> Option<f64> {
    let (_, _, num, den) = format.hd()?;
    let frames = f64::from(num) / f64::from(den.max(1));
    Some(if format.interlaced() {
        frames * 2.0
    } else {
        frames
    })
}

/// Whether a disc of `shown` pictures a second leaves some of a video's `pictures` out, and not every second or third one
/// (which is even, and 24 in 23.976 is the one for the other).
fn leaves_some_out(pictures: f64, shown: f64) -> bool {
    let times = pictures / shown;
    times > 1.005 && (times / times.round() - 1.0).abs() > 0.005
}

/// The formats that show each of `pictures` a second, and each for as long: those of the size of `format`, and for as many
/// as a smaller one's, that too.
fn that_fit(pictures: f64, format: BdVideo) -> Vec<BdVideo> {
    let is_even = |other: &BdVideo| {
        shown_by(*other).is_some_and(|shown| {
            let times = shown / pictures;
            [1.0, 2.0]
                .iter()
                .any(|even| (times / even - 1.0).abs() < 0.005)
        })
    };
    let has_size = |other: &BdVideo| other.video_width() == format.video_width();
    let is_smaller = |other: &BdVideo| other.video_width() == Some(1280) && !has_size(other);
    let same = BdVideo::ALL.into_iter().filter(has_size);
    let smaller = BdVideo::ALL.into_iter().filter(is_smaller);
    // (Of 1080 lines there is no progressive format of more than 24 a second: 1280 x 720 shows 50 and 59.94 whole.)
    let smaller = smaller.filter(|_| pictures > 45.0);
    same.chain(smaller).filter(is_even).collect()
}

#[cfg(test)]
mod tests {
    use super::{leaves_some_out, rate_text, shown_by, that_fit};
    use disccraft_project::BdVideo;

    const FILM: f64 = 24_000.0 / 1001.0;
    const VIDEO: f64 = 30_000.0 / 1001.0;

    #[test]
    fn only_what_is_left_out_unevenly_is_said() {
        for (pictures, shown) in [
            (25.0, 24.0),
            (25.0, FILM),
            (VIDEO, 24.0),
            (VIDEO, 25.0),
            (50.0, 24.0),
            (2.0 * VIDEO, 50.0),
            (2.0 * VIDEO, FILM),
        ] {
            assert!(leaves_some_out(pictures, shown), "{pictures} in {shown}");
        }
        for (pictures, shown) in [
            (FILM, 24.0),
            (24.0, FILM),
            (30.0, VIDEO),
            (25.0, 50.0),
            (FILM, 2.0 * VIDEO),
            (25.0, 2.0 * VIDEO),
            (50.0, 2.0 * VIDEO),
            (50.0, 25.0),
            (48.0, 24.0),
            (4.0 * VIDEO, 2.0 * VIDEO),
        ] {
            assert!(!leaves_some_out(pictures, shown), "{pictures} in {shown}");
        }
    }

    #[test]
    fn the_format_that_fits_is_named() {
        let fits = |pictures, format| -> Vec<&str> {
            that_fit(pictures, format)
                .iter()
                .map(|fit| fit.id())
                .collect()
        };
        assert_eq!(fits(25.0, BdVideo::Hd1080p24), ["1080i50"]);
        assert_eq!(fits(VIDEO, BdVideo::Hd1080p23), ["1080i59.94"]);
        assert_eq!(fits(30.0, BdVideo::Hd1080i50), ["1080i59.94"]);
        assert_eq!(fits(25.0, BdVideo::Hd720p24), ["720p50"]);
        assert_eq!(fits(25.0, BdVideo::Hd1440p24), ["1440i50"]);
        assert_eq!(fits(50.0, BdVideo::Hd1080p24), ["1080i50", "720p50"]);
        assert_eq!(
            fits(2.0 * VIDEO, BdVideo::Hd1080p23),
            ["1080i59.94", "720p59.94"]
        );
        assert!(fits(37.0, BdVideo::Hd1080p24).is_empty());
        assert_eq!(shown_by(BdVideo::Hd1080i50), Some(50.0));
        assert_eq!(shown_by(BdVideo::Sd), None);
        assert_eq!(
            [25.0, VIDEO, FILM, 50.0].map(rate_text),
            ["25", "29.97", "23.976", "50"]
        );
    }
}
