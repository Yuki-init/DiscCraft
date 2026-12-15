//! DiscCraft whole-project checks (L2).
//!
//! This crate combines document validation with reachability, navigation,
//! capacity, and platform-support checks before a build starts.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable,
    clippy::cognitive_complexity,
    clippy::indexing_slicing
)]

mod capacity;
mod menu_exits;
mod reach;
mod routing;
mod streams;

pub use disccraft_dvd::Estimate;
pub use disccraft_project::{Problem, Severity, has_errors};

use disccraft_dvd::StopItem;
use disccraft_project::{DiscKind, Project};

/// Checks the whole project before building.
pub fn check_project(project: &Project) -> Vec<Problem> {
    // Its questions are all of the files as they are now.
    let _look = disccraft_dvd::OneLook::new();
    // Transcoded files located for the disc's kind are what the build takes (a source that is gone with them is
    // fine, as in Encore after Locate Transcoded File).
    let located;
    let project = if project.has_located_transcodes() {
        located = project
            .with_located_transcodes()
            .unwrap_or_else(|_| project.clone());
        &located
    } else {
        project
    };
    let mut problems = project.check();
    // M6.1143: what nothing leads to and would stop the build is left off the disc; what is wrong with it is told all the
    // same, but stops nothing.
    let left = disccraft_dvd::left_off(project);
    let trimmed = (!left.is_empty()).then(|| disccraft_dvd::without(project, &left));
    let disc = trimmed.as_ref().unwrap_or(project);
    if trimmed.is_some() {
        let stay = disc.check();
        for problem in &mut problems {
            if problem.severity == Severity::Error && !stay.contains(problem) {
                problem.severity = Severity::Warning;
            }
        }
    }
    let base_errors = has_errors(&problems);

    reach::check(project, &mut problems);
    say_left_off(&left, &mut problems);
    // What would stop the build at its files, clips and chapters (M6.867): an error, also where the project's own check
    // only warns of it (a menu without buttons, a slideshow without slides, a file that is offline).
    let stops = disccraft_dvd::build_stops(project);
    let of_the_disc = trimmed.as_ref().map(disccraft_dvd::build_stops);
    let undecodable = trimmed.as_ref().map(disccraft_dvd::undecodable_videos);
    let stopped = |asset| stops.iter().any(|stop| stop.item == StopItem::Asset(asset));
    // A video the build would have to convert but whose picture does not decode: the build would stop at it.
    problems.extend(
        disccraft_dvd::undecodable_videos(project)
            .into_iter()
            .filter(|(asset, _)| !stopped(*asset))
            .map(|(asset, name)| {
                let on_the_disc = undecodable
                    .as_ref()
                    .is_none_or(|found| found.iter().any(|(id, _)| *id == asset));
                let told = if on_the_disc { error } else { warning };
                told(
                    "undecodableVideo",
                    disccraft_dvd::undecodable_message(asset, &name),
                )
            }),
    );

    if !base_errors {
        // (A DVD's commands; a Blu-ray has no limit on its titles.)
        if project.settings.kind == DiscKind::Dvd {
            check_navigation(disc, &mut problems);
        }
        // M6.698: buttons the arrow keys never reach.
        routing::check(disc, &mut problems);
        capacity::check(disc, &mut problems);
        streams::check(disc, &mut problems);
        // The estimate failed at what is said above.
        let of_the_same = |code: &str| {
            [
                "assetOffline",
                "unreadableFile",
                "undecodedSound",
                "emptySlideshow",
            ]
            .contains(&code)
        };
        let on_the_disc = of_the_disc.as_ref().unwrap_or(&stops);
        if on_the_disc.iter().any(|stop| of_the_same(stop.code)) {
            problems.retain(|problem| problem.code != "unsupportedMedia");
        }
    }
    // M6.962: a title that plays without sound its video has.
    for (timeline, kinds) in disccraft_dvd::sound_left_out(project) {
        problems.push(warning(
            "soundLeftOut",
            format!(
                "timeline {} plays without the {} sound of its video, which DiscCraft cannot decode",
                timeline.0,
                kinds.join(" / ")
            ),
        ));
    }
    // M6.1117: chapters nearer to each other than Encore has any.
    for (timeline, chapter, apart) in disccraft_dvd::close_chapters(project) {
        problems.push(warning(
            "chaptersClose",
            format!(
                "timeline {} chapters {} and {chapter} are less than half a second apart (frames: {apart})",
                timeline.0,
                chapter - 1
            ),
        ));
    }
    // (And those of them that take the GOP beside theirs in video that goes on the disc as it is.)
    let moved = disccraft_dvd::chapters_moved(project).into_iter();
    problems.extend(moved.map(|moved| warning(moved.code, moved.message())));
    for stop in &stops {
        let message = stop.message();
        let known = problems
            .iter_mut()
            .find(|problem| problem.code == stop.code && problem.message == message);
        let on_the_disc = of_the_disc.as_ref().is_none_or(|all| all.contains(stop));
        match known {
            Some(problem) if on_the_disc => problem.severity = Severity::Error,
            Some(_) => {}
            None if on_the_disc => problems.push(error(stop.code, message)),
            None => problems.push(warning(stop.code, message)),
        }
    }

    problems
}

/// Says which items are left off the disc, in place of that nothing leads to them.
fn say_left_off(left: &[disccraft_dvd::LeftOff], problems: &mut Vec<Problem>) {
    for left in left {
        let item = match left.item {
            StopItem::Timeline(id) => format!("timeline {}", id.0),
            StopItem::Slideshow(id) => format!("slideshow {id}"),
            StopItem::Menu(id) => format!("menu {}", id.0),
            StopItem::Disc | StopItem::Asset(_) => continue,
        };
        let orphan = format!("{item} is unreachable");
        problems.retain(|problem| problem.message != orphan);
        problems.push(warning(
            "leftOff",
            format!(
                "{item} is left off the disc: nothing leads to it, and it would stop the build"
            ),
        ));
    }
}

/// Returns the estimated disc usage for a project (M6.1143: without what the build leaves off).
pub fn usage(project: &Project) -> Result<Estimate, String> {
    let expanded = disccraft_dvd::of_the_disc(project)
        .map(|(expanded, _)| expanded)
        .map_err(|err| err.to_string())?;
    disccraft_dvd::estimate(&expanded).map_err(|err| err.to_string())
}

/// Appends a navigation problem if compilation fails.
fn check_navigation(project: &Project, problems: &mut Vec<Problem>) {
    if let Err(err) = disccraft_nav::compile(project) {
        problems.push(error("navigation", err.to_string()));
    }
}

/// Builds an error problem.
pub(crate) fn error(code: &str, message: String) -> Problem {
    Problem {
        severity: Severity::Error,
        code: code.to_string(),
        message,
    }
}

/// Builds a warning problem.
pub(crate) fn warning(code: &str, message: String) -> Problem {
    Problem {
        severity: Severity::Warning,
        code: code.to_string(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::{check_project, usage};
    use disccraft_project::{DiscKind, Link, Problem, Project, Severity, Tick, VideoStandard};
    use std::error::Error;
    use std::path::Path;

    fn has_warning_code(problems: &[Problem], code: &str) -> bool {
        problems
            .iter()
            .any(|problem| problem.code == code && problem.severity == Severity::Warning)
    }

    #[test]
    fn bluray_project_with_menu_has_no_bluray_warning() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        project.settings.kind = DiscKind::BluRay;
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let timeline = project.add_timeline(asset, None)?;
        project.settings.first_play = Link::Timeline {
            id: timeline,
            chapter: 0,
        };
        project.add_menu(None)?;

        let problems = check_project(&project);
        assert!(!has_warning_code(&problems, "blurayMenusIgnored"));
        assert!(!has_warning_code(&problems, "blurayNotSupported"));
        Ok(())
    }

    /// M6.579: an empty timeline (no video yet) adds nothing to the estimate instead of failing it; the check reports
    /// it.
    #[test]
    fn an_empty_timeline_is_left_out_of_the_estimate() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let _ = project.add_empty_timeline(None)?;
        let estimate = usage(&project)?;
        assert!(estimate.timelines.is_empty());
        assert!(
            check_project(&project)
                .iter()
                .any(|problem| problem.code == "emptyTimeline"
                    && problem.severity == Severity::Error)
        );
        Ok(())
    }

    /// M6.867: what the model only warns about, as a project on its way has it, is an error here when the build stops at
    /// it; and what stops a DVD alone is not said of a Blu-ray (its hundredth title).
    #[test]
    fn what_stops_the_build_is_an_error() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let _ = project.add_slideshow(None)?;
        let _ = project.add_menu(None)?;
        let gone = project.add_asset(Path::new("not-there.m2v"))?;
        let _ = project.add_timeline(gone, None)?;
        let errors = |project: &Project| -> Vec<String> {
            check_project(project)
                .into_iter()
                .filter(|problem| problem.severity == Severity::Error)
                .map(|problem| problem.code)
                .collect()
        };
        for kind in [DiscKind::Dvd, DiscKind::BluRay] {
            project.settings.kind = kind;
            let errors = errors(&project);
            for code in ["emptySlideshow", "menuWithoutButtons", "assetOffline"] {
                assert_eq!(
                    errors.iter().filter(|at| *at == code).count(),
                    1,
                    "{kind:?} {code}"
                );
            }
        }

        for _ in 0..99 {
            let _ = project.add_timeline(gone, None)?;
        }
        assert!(!errors(&project).iter().any(|code| code == "tooManyTitles"));
        project.settings.kind = DiscKind::Dvd;
        assert!(errors(&project).iter().any(|code| code == "tooManyTitles"));
        Ok(())
    }

    /// M6.1143: an item nothing leads to that would stop the build is left off the disc: a warning that names it, for the
    /// errors there were; led to, it stops the build as before.
    #[test]
    fn what_is_left_off_the_disc_is_only_warned_about() -> Result<(), Box<dyn Error>> {
        let dir = disccraft_test_support::TempDir::new("check-left-off")?;
        let video = dir.join("film.m2v");
        let frame = disccraft_mpeg2venc::rgb_to_frame420(720, 480, &vec![128; 720 * 480 * 3])?;
        let options = disccraft_mpeg2venc::StillOptions {
            standard: disccraft_mpeg2venc::Standard::Ntsc,
            max_bytes: 200_000,
            wide: false,
        };
        std::fs::write(&video, disccraft_mpeg2venc::encode_still(&frame, &options)?)?;
        for kind in [DiscKind::Dvd, DiscKind::BluRay] {
            let mut project = Project::default();
            project.settings.kind = kind;
            let film = project.add_asset(&video)?;
            let film = project.add_timeline(film, None)?;
            project.settings.first_play = Link::Timeline {
                id: film,
                chapter: 0,
            };
            // (The first menu is where the Title button goes when it is set to none.)
            let main = project.add_menu(None)?;
            let play = project.settings.first_play.clone();
            let _ = project.add_button(main, "Play".to_owned(), None, play)?;
            let show = project.add_slideshow(None)?;
            let bare = project.add_menu(None)?;
            let of = |project: &Project, severity: Severity| -> Vec<Problem> {
                let all = check_project(project).into_iter();
                all.filter(|problem| problem.severity == severity).collect()
            };
            let errors = of(&project, Severity::Error);
            assert!(errors.is_empty(), "{kind:?} {errors:?}");
            let warnings = of(&project, Severity::Warning);
            let left: Vec<&str> = warnings
                .iter()
                .filter(|problem| problem.code == "leftOff")
                .map(|problem| problem.message.as_str())
                .collect();
            let why = "is left off the disc: nothing leads to it, and it would stop the build";
            let expected = [
                format!("slideshow {show} {why}"),
                format!("menu {} {why}", bare.0),
            ];
            assert_eq!(left, expected, "{kind:?}");
            let orphan = format!("menu {} is unreachable", bare.0);
            assert!(!warnings.iter().any(|problem| problem.message == orphan));

            let end = Link::Menu {
                id: bare,
                button: None,
            };
            project.timeline_mut(film).ok_or("film")?.end_action = end;
            let errors = of(&project, Severity::Error);
            assert!(
                errors
                    .iter()
                    .any(|problem| problem.code == "menuWithoutButtons"),
                "{kind:?} {errors:?}"
            );
        }
        Ok(())
    }

    /// M6.1117: chapters nearer to each other than Encore has any on a DVD (15 frames on an NTSC one, 12 on a PAL one) are
    /// pointed out, not of a Blu-ray.
    #[test]
    fn chapters_close_to_each_other_are_pointed_out() -> Result<(), Box<dyn Error>> {
        for (standard, least) in [(VideoStandard::Ntsc, 15), (VideoStandard::Pal, 12)] {
            let mut project = Project::default();
            project.settings.standard = standard;
            let rate = project.settings.frame_rate();
            let asset = project.add_asset(Path::new("movie.mp4"))?;
            let timeline = project.add_timeline(asset, None)?;
            // Each as far behind the one before: just enough, a frame less, and a frame.
            let mut frame = 0;
            for apart in [least, least - 1, least, 1] {
                frame += apart;
                project.add_chapter(timeline, rate.tick_of(frame), None)?;
            }
            let said = |project: &Project| -> Vec<String> {
                let close = check_project(project).into_iter();
                let close = close.filter(|problem| problem.code == "chaptersClose");
                close.map(|problem| problem.message).collect()
            };
            // (A file's own chapters can be within one frame.)
            let last = Tick(rate.tick_of(frame).0 + 1_000);
            project.add_chapter(timeline, last, None)?;
            let name = format!("timeline {} chapters", timeline.0);
            let near = "are less than half a second apart";
            let expected = [
                format!("{name} 2 and 3 {near} (frames: {})", least - 1),
                format!("{name} 4 and 5 {near} (frames: 1)"),
                format!("{name} 5 and 6 {near} (frames: 0)"),
            ];
            assert_eq!(said(&project), expected, "{standard:?}");
            let problems = check_project(&project);
            assert!(has_warning_code(&problems, "chaptersClose"));
            project.settings.kind = DiscKind::BluRay;
            assert!(said(&project).is_empty(), "{standard:?}");
        }
        Ok(())
    }

    #[test]
    fn usage_reports_missing_asset() -> Result<(), Box<dyn Error>> {
        let path = std::env::temp_dir().join(format!(
            "disccraft-check-lib-missing-{}.m2v",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        let mut project = Project::default();
        let asset = project.add_asset(&path)?;
        let _timeline = project.add_timeline(asset, None)?;

        assert!(usage(&project).is_err());
        Ok(())
    }
}
