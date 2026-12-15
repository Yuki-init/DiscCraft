//! Reachability checks for navigation links.

use crate::warning;
use disccraft_project::{Problem, Project, Reached};

/// Appends warnings for timelines and menus that cannot be reached.
pub(crate) fn check(project: &Project, problems: &mut Vec<Problem>) {
    let reached = project.reached();
    add_warnings(project, &reached, problems);
    // M6.699: reachable menus that never lead out of the menus.
    crate::menu_exits::check(project, &reached.menus, problems);
}

/// Appends warnings for unreached objects.
fn add_warnings(project: &Project, state: &Reached, problems: &mut Vec<Problem>) {
    for timeline in project.timelines.values() {
        if !state.timelines.contains(&timeline.id) {
            problems.push(warning(
                "unreachableTimeline",
                format!("timeline {} is unreachable", timeline.id.0),
            ));
        }
    }

    for menu in project.menus.values() {
        if !state.menus.contains(&menu.id) {
            problems.push(warning(
                "unreachableMenu",
                format!("menu {} is unreachable", menu.id.0),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)]

    use super::check;
    use disccraft_project::{Link, Problem, Project, Severity};
    use std::error::Error;
    use std::path::Path;

    fn has_warning_code(problems: &[Problem], code: &str) -> bool {
        problems
            .iter()
            .any(|problem| problem.code == code && problem.severity == Severity::Warning)
    }

    fn has_warning_message(problems: &[Problem], code: &str, needle: &str) -> bool {
        problems
            .iter()
            .any(|problem| problem.code == code && problem.message.contains(needle))
    }

    #[test]
    fn unreachable_timeline_when_menu_links_to_one() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let first = project.add_timeline(asset, Some("First".to_string()))?;
        let second = project.add_timeline(asset, Some("Second".to_string()))?;
        let menu = project.add_menu(Some("Main".to_string()))?;

        project.settings.first_play = Link::Menu {
            id: menu,
            button: None,
        };
        project.add_button(
            menu,
            "Play".to_string(),
            None,
            Link::Timeline {
                id: first,
                chapter: 0,
            },
        )?;

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(has_warning_message(
            &problems,
            "unreachableTimeline",
            &format!("timeline {}", second.0)
        ));
        assert!(!has_warning_code(&problems, "unreachableMenu"));
        Ok(())
    }

    #[test]
    fn unreachable_menu_when_no_links_to_it() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let timeline = project.add_timeline(asset, None)?;
        let menu = project.add_menu(Some("Extra".to_string()))?;

        project.settings.first_play = Link::Timeline {
            id: timeline,
            chapter: 0,
        };

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(has_warning_message(
            &problems,
            "unreachableMenu",
            &format!("menu {}", menu.0)
        ));
        assert!(!has_warning_code(&problems, "unreachableTimeline"));
        Ok(())
    }

    #[test]
    fn title_remote_makes_menu_reachable() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let timeline = project.add_timeline(asset, None)?;
        let menu = project.add_menu(Some("Title".to_string()))?;

        project.settings.first_play = Link::Timeline {
            id: timeline,
            chapter: 0,
        };
        project.settings.title_remote = Link::Menu {
            id: menu,
            button: None,
        };

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(!has_warning_code(&problems, "unreachableMenu"));
        assert!(!has_warning_code(&problems, "unreachableTimeline"));
        Ok(())
    }

    /// M6.557: a playlist reaches the timelines in it and its end action; a chapter playlist and a slideshow reach
    /// what their end actions (and a chapter playlist's override) go to.
    #[test]
    fn reachability_follows_playlists() -> Result<(), Box<dyn Error>> {
        use disccraft_project::PlaylistItem;
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let first = project.add_timeline(asset, Some("First".to_string()))?;
        let second = project.add_timeline(asset, Some("Second".to_string()))?;
        let after = project.add_timeline(asset, Some("After".to_string()))?;
        let menu = project.add_menu(Some("Menu".to_string()))?;
        let show = project.add_slideshow(None)?;
        let chapters = project.add_chapter_playlist(first, None)?;
        let list = project.add_playlist(None)?;
        for item in [
            PlaylistItem::Timeline(first),
            PlaylistItem::Slideshow(show),
            PlaylistItem::ChapterPlaylist(chapters),
            PlaylistItem::Timeline(second),
        ] {
            project.add_playlist_entry(list, item, None)?;
        }
        project.settings.first_play = Link::Playlist { id: list };
        // Only the slideshow's end action leads to the menu, only the chapter playlist's to the last timeline.
        project
            .slideshows
            .get_mut(&show)
            .ok_or("missing slideshow")?
            .end_action = Link::Menu {
            id: menu,
            button: None,
        };
        project
            .chapter_playlists
            .get_mut(&chapters)
            .ok_or("missing chapter playlist")?
            .end_action = Link::Timeline {
            id: after,
            chapter: 0,
        };

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(
            !has_warning_code(&problems, "unreachableTimeline"),
            "{problems:?}"
        );
        assert!(
            !has_warning_code(&problems, "unreachableMenu"),
            "{problems:?}"
        );
        Ok(())
    }

    /// M6.866: what only an override or a parental alternative leads to is reached; an override beside a link that
    /// plays no title does nothing, so what only it names is not.
    #[test]
    fn reachability_follows_overrides_and_alternatives() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let timeline = |project: &mut Project| project.add_timeline(asset, None);
        let menu = |project: &mut Project| project.add_menu(None);
        let play = |id| Link::Timeline { id, chapter: 0 };
        let show = |id| Link::Menu { id, button: None };
        let (title, other) = (timeline(&mut project)?, timeline(&mut project)?);
        let main = menu(&mut project)?;
        let after: Vec<_> = (0..5)
            .map(|_| menu(&mut project))
            .collect::<Result<_, _>>()?;
        project.settings.first_play = play(title);
        project.settings.first_play_override = Some(show(after[0]));
        project.settings.title_remote = show(main);
        let found = project.timeline_mut(title).ok_or("no timeline")?;
        found.parental_alternative = play(other);
        // Beside an end action that plays a title, and one that stops.
        let found = project.timeline_mut(other).ok_or("no timeline")?;
        found.end_action = Link::Stop;
        found.override_link = Some(show(after[3]));
        let button = project.add_button(main, "Play".to_string(), None, play(title))?;
        let found = project.menu_mut(main).ok_or("no menu")?;
        found.buttons[button].override_link = Some(show(after[1]));
        found.end_action = play(title);
        found.override_link = Some(show(after[2]));
        // A slideshow's counts in the same way.
        let pictures = project.add_slideshow(None)?;
        project.add_button(
            main,
            "Look".to_string(),
            None,
            Link::Slideshow { id: pictures },
        )?;
        let found = project
            .slideshows
            .get_mut(&pictures)
            .ok_or("no slideshow")?;
        found.end_action = Link::Stop;
        found.override_link = Some(show(after[4]));

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(!has_warning_code(&problems, "unreachableTimeline"));
        let orphaned: Vec<&str> = problems
            .iter()
            .filter(|problem| problem.code == "unreachableMenu")
            .map(|problem| problem.message.as_str())
            .collect();
        let unread = [after[3], after[4]].map(|id| format!("menu {} is unreachable", id.0));
        assert_eq!(orphaned, unread);
        Ok(())
    }

    #[test]
    fn reachability_follows_end_actions() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let first = project.add_timeline(asset, Some("First".to_string()))?;
        let second = project.add_timeline(asset, Some("Second".to_string()))?;

        project.settings.first_play = Link::Timeline {
            id: first,
            chapter: 0,
        };
        project
            .timeline_mut(first)
            .ok_or("missing timeline")?
            .end_action = Link::Timeline {
            id: second,
            chapter: 0,
        };

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(!has_warning_code(&problems, "unreachableTimeline"));
        Ok(())
    }

    #[test]
    fn not_set_first_play_uses_first_menu() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let asset = project.add_asset(Path::new("movie.mp4"))?;
        let timeline = project.add_timeline(asset, None)?;
        let _menu = project.add_menu(Some("Main".to_string()))?;

        let mut problems = Vec::new();
        check(&project, &mut problems);

        assert!(!has_warning_code(&problems, "unreachableMenu"));
        assert!(has_warning_message(
            &problems,
            "unreachableTimeline",
            &format!("timeline {}", timeline.0)
        ));
        Ok(())
    }
}
