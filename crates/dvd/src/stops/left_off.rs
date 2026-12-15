//! M6.1143: an item that nothing on the disc leads to and that would stop the build is left off the disc: the rest can be
//! built all the same. One that builds is on the disc, as it always was.

use super::{StopItem, build_stops};
use disccraft_project::{AssetId, DiscKind, Project, ProjectError, Severity};
use std::collections::BTreeSet;

/// An item a build leaves off the disc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOff {
    /// A timeline, a slideshow or a menu.
    pub item: StopItem,
    /// Its name.
    pub name: String,
}

impl LeftOff {
    /// What it is and its name, as the command line says it: `menu "Extras"`.
    #[must_use]
    pub fn named(&self) -> String {
        let kind = match self.item {
            StopItem::Timeline(_) => "timeline",
            StopItem::Slideshow(_) => "slideshow",
            StopItem::Menu(_) => "menu",
            StopItem::Disc | StopItem::Asset(_) => "item",
        };
        format!("{kind} \"{}\"", self.name)
    }
}

/// The timelines, slideshows and menus of `project` that nothing leads to ([`Project::reached_at_most`]) and that would stop
/// its build, each at a fault of its own. None when the disc would have nothing to play without them: the build says what
/// is wrong with them then. (A file that is gone stops nothing where its transcode was located.)
#[must_use]
pub fn left_off(project: &Project) -> Vec<LeftOff> {
    match project.with_located_transcodes() {
        Ok(located) => of_located(&located),
        Err(_) => Vec::new(),
    }
}

/// [`left_off`] of a project whose transcoded files are in their assets' place.
fn of_located(project: &Project) -> Vec<LeftOff> {
    let alone = unreached(project);
    if alone.is_empty() {
        return Vec::new();
    }
    let all = faults(project);
    if all.is_empty() {
        return Vec::new();
    }
    let reached = without(project, alone.iter().flatten());
    let known = faults(&reached);
    if all.is_subset(&known) {
        return Vec::new();
    }
    // Each beside the reached ones only: two that are wrong in the same way are both found.
    let mut found = Vec::new();
    for (index, items) in alone.iter().enumerate() {
        let others = alone.iter().enumerate();
        let others = others.filter(|(other, _)| *other != index);
        let beside = without(project, others.flat_map(|(_, items)| items));
        let own = faults(&beside).into_iter();
        let stops = own
            .filter(|fault| !known.contains(fault))
            .any(|fault| match fault.item {
                // Too many titles and the like are not one item's fault.
                StopItem::Disc => false,
                StopItem::Asset(_) => true,
                about => items.iter().any(|item| item.item == about),
            });
        if stops {
            found.extend(items.iter().cloned());
        }
    }
    let rest = without(project, &found);
    if rest.timelines.is_empty() && rest.slideshows.is_empty() {
        return Vec::new();
    }
    found
}

/// `project` as it is put on a disc: without what is left off it ([`left_off`], which is given too), with its button
/// transitions as hidden titles (Encore's button Transition) and the transcoded files located for the disc's kind in their
/// assets' place (Encore's Locate Transcoded File).
///
/// # Errors
///
/// When the project has no room for the transitions.
pub fn of_the_disc(project: &Project) -> Result<(Project, Vec<LeftOff>), ProjectError> {
    let left = left_off(project);
    let rest = (!left.is_empty()).then(|| without(project, &left));
    let disc = rest
        .as_ref()
        .unwrap_or(project)
        .with_transitions_expanded()?
        .with_located_transcodes()?;
    Ok((disc, left))
}

/// `project` without the items of `left`, and without the playlists that have nothing left to play.
#[must_use]
pub fn without<'a>(project: &Project, left: impl IntoIterator<Item = &'a LeftOff>) -> Project {
    let mut rest = project.clone();
    let playing = |project: &Project| -> BTreeSet<u64> {
        let lists = project.playlists.iter();
        lists
            .filter(|(_, list)| !list.items.is_empty())
            .map(|(id, _)| *id)
            .collect()
    };
    for left in left {
        // (A later page of a menu goes with the first one.)
        let _ = match left.item {
            StopItem::Timeline(id) => rest.remove_timeline(id),
            StopItem::Slideshow(id) => rest.remove_slideshow(id),
            StopItem::Menu(id) => rest.remove_menu(id),
            StopItem::Disc | StopItem::Asset(_) => Ok(()),
        };
    }
    let still = playing(&rest);
    for id in playing(project).difference(&still) {
        let _ = rest.remove_playlist(*id);
    }
    rest
}

/// The items nothing leads to: each timeline, each slideshow, and each menu with its pages.
fn unreached(project: &Project) -> Vec<Vec<LeftOff>> {
    let reached = project.reached_at_most();
    let mut alone = Vec::new();
    for timeline in project.timelines.values() {
        if !reached.timelines.contains(&timeline.id) {
            alone.push(vec![LeftOff {
                item: StopItem::Timeline(timeline.id),
                name: timeline.name.clone(),
            }]);
        }
    }
    for show in project.slideshows.values() {
        if !reached.lists.contains(&show.id) {
            alone.push(vec![LeftOff {
                item: StopItem::Slideshow(show.id),
                name: show.name.clone(),
            }]);
        }
    }
    for menu in project.menus.values() {
        if project.is_menu_page(menu.id) {
            continue;
        }
        let pages = project.menu_pages(menu.id);
        if pages.iter().any(|page| reached.menus.contains(page)) {
            continue;
        }
        let pages = pages.iter().filter_map(|page| project.menu(*page));
        alone.push(
            pages
                .map(|page| LeftOff {
                    item: StopItem::Menu(page.id),
                    name: page.name.clone(),
                })
                .collect(),
        );
    }
    alone
}

/// A fault that stops a build for certain.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fault {
    /// Its code in Project Check.
    pub code: String,
    /// The item it is about.
    pub item: StopItem,
    /// What Project Check says of it: "menu 5 has no buttons".
    pub message: String,
}

/// What stops a build of `project` for certain, as it is known before the conversions (M6.1143): what is left off the disc
/// stops nothing.
#[must_use]
pub fn certain_stops(project: &Project) -> Vec<Fault> {
    let Ok(located) = project.with_located_transcodes() else {
        return Vec::new();
    };
    let disc = without(&located, &of_located(&located));
    faults(&disc).into_iter().collect()
}

/// What stops a build of `project`, all of it being on the disc.
fn faults(project: &Project) -> BTreeSet<Fault> {
    let stops = build_stops(project).into_iter().map(|stop| Fault {
        code: stop.code.to_owned(),
        item: stop.item,
        message: stop.message(),
    });
    let mut found: BTreeSet<Fault> = stops.collect();
    // (Of a file that is gone, that says it all.)
    let known: BTreeSet<StopItem> = found.iter().map(|fault| fault.item).collect();
    let undecodable = crate::undecodable_videos(project).into_iter();
    let undecodable = undecodable.filter(|(asset, _)| !known.contains(&StopItem::Asset(*asset)));
    found.extend(undecodable.map(|(asset, name)| Fault {
        code: "undecodableVideo".to_owned(),
        item: StopItem::Asset(asset),
        message: undecodable_message(asset, &name),
    }));
    // A DVD's build refuses every error of the project's check; a Blu-ray's goes on with what it can make.
    let dvd = project.settings.kind == DiscKind::Dvd;
    let errors = project.check().into_iter().filter(|problem| {
        problem.severity == Severity::Error && (dvd || problem.code == "missingAsset")
    });
    found.extend(errors.map(|problem| Fault {
        item: subject(project, &problem.message).0,
        code: problem.code,
        message: problem.message,
    }));
    found
}

/// What Project Check says of the video `asset` named `name` whose picture does not decode.
#[must_use]
pub fn undecodable_message(asset: AssetId, name: &str) -> String {
    format!(
        "asset {} \"{name}\": the picture cannot be decoded, so the video cannot be converted for this disc",
        asset.0
    )
}

/// The item a message of the project's check is about, and what it says of it: "menu 5 has overlapping buttons". The disc
/// and the whole message when it starts with no item of the project.
pub(super) fn subject<'a>(project: &Project, message: &'a str) -> (StopItem, &'a str) {
    let found = || {
        let (kind, rest) = message.split_once(' ')?;
        let (id, rest) = rest.split_once(' ')?;
        let id: u64 = id.parse().ok()?;
        let item = match kind {
            "timeline" => StopItem::Timeline(*project.timelines.keys().find(|of| of.0 == id)?),
            "menu" => StopItem::Menu(*project.menus.keys().find(|of| of.0 == id)?),
            "slideshow" => StopItem::Slideshow(project.slideshow(id)?.id),
            _ => return None,
        };
        Some((item, rest))
    };
    found().unwrap_or((StopItem::Disc, message))
}

#[cfg(test)]
mod tests {
    use super::{left_off, without};
    use disccraft_project::{
        DiscKind, Link, MenuId, PlaylistItem, Project, Rect, Tick, TimelineId,
    };
    use std::error::Error;
    use std::path::Path;

    /// One second.
    const SECOND: i64 = 254_016_000_000;

    /// A disc of a film (a slideshow, so that nothing is looked for in files) and a menu that plays it.
    fn disc(kind: DiscKind, picture: &Path) -> Result<(Project, MenuId), Box<dyn Error>> {
        let mut project = Project::default();
        project.settings.kind = kind;
        let slide = project.add_asset(picture)?;
        let show = project.add_slideshow(Some("Film".to_owned()))?;
        project.add_slide(show, slide, Tick(SECOND))?;
        let main = project.add_menu(Some("Main".to_owned()))?;
        let _ = project.add_button(main, "Play".to_owned(), None, Link::Slideshow { id: show })?;
        project.settings.first_play = Link::Menu {
            id: main,
            button: None,
        };
        project.settings.title_remote = project.settings.first_play.clone();
        Ok((project, main))
    }

    fn names(project: &Project) -> Vec<String> {
        left_off(project)
            .iter()
            .map(super::LeftOff::named)
            .collect()
    }

    /// M6.1143: what nothing leads to and would stop the build is left off; what builds stays, and what something leads to
    /// stops the build as before.
    #[test]
    fn only_what_nothing_leads_to_and_would_stop_the_build_is_left_off()
    -> Result<(), Box<dyn Error>> {
        let dir = disccraft_test_support::TempDir::new("left-off")?;
        let picture = dir.join("slide.png");
        {
            let mut encoder = png::Encoder::new(std::fs::File::create(&picture)?, 16, 16);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()?
                .write_image_data(&[90; 16 * 16 * 3])?;
        }
        for kind in [DiscKind::Dvd, DiscKind::BluRay] {
            let (mut project, main) = disc(kind, &picture)?;
            assert_eq!(names(&project), Vec::<String>::new());

            // An orphan that builds: a menu whose button goes to the main menu.
            let fine = project.add_menu(Some("Old".to_owned()))?;
            let back = Link::Menu {
                id: main,
                button: None,
            };
            let _ = project.add_button(fine, "Back".to_owned(), None, back.clone())?;
            assert_eq!(names(&project), Vec::<String>::new());

            // Those that stop it: a menu without buttons (with its page), a timeline without video, one whose file is gone,
            // a slideshow without slides. A playlist of one of them has nothing left.
            let bare = project.add_menu(Some("Bare".to_owned()))?;
            let page = project.add_menu_page(bare)?;
            project.menu_mut(page).ok_or("no page")?.name = "Bare 2".to_owned();
            let empty = project.add_empty_timeline(Some("Empty".to_owned()))?;
            let gone = project.add_asset(&dir.join("gone.m2v"))?;
            let lost = project.add_timeline(gone, Some("Lost".to_owned()))?;
            let blank = project.add_slideshow(Some("Blank".to_owned()))?;
            let list = project.add_playlist(None)?;
            project.add_playlist_entry(list, PlaylistItem::Timeline(empty), None)?;
            // One wrong in the same way as another.
            let twice = project.add_timeline(gone, Some("Lost too".to_owned()))?;
            let expected = [
                "timeline \"Empty\"",
                "timeline \"Lost\"",
                "timeline \"Lost too\"",
                "slideshow \"Blank\"",
                "menu \"Bare\"",
                "menu \"Bare 2\"",
            ];
            assert_eq!(names(&project), expected, "{kind:?}");
            let rest = without(&project, &left_off(&project));
            assert_eq!(rest.menus.keys().copied().collect::<Vec<_>>(), [main, fine]);
            assert!(rest.timelines.is_empty() && rest.playlists.is_empty());
            assert_eq!(rest.slideshows.len(), 1);
            assert_eq!(super::super::refusal(&rest), None);

            // Buttons over each other stop a DVD only.
            let over = project.add_menu(Some("Over".to_owned()))?;
            let rect = Rect {
                x: 100,
                y: 100,
                w: 200,
                h: 80,
            };
            for label in ["One", "Two"] {
                let _ = project.add_button(over, label.to_owned(), Some(rect), back.clone())?;
            }
            let dvd = kind == DiscKind::Dvd;
            assert_eq!(names(&project).contains(&"menu \"Over\"".to_owned()), dvd);

            // Something leads to it: the first menu's button, and an override.
            for link in [
                Link::Menu {
                    id: bare,
                    button: None,
                },
                Link::Timeline {
                    id: empty,
                    chapter: 0,
                },
            ] {
                let mut project = project.clone();
                let _ = project.add_button(main, "More".to_owned(), None, link)?;
                let left = names(&project);
                let menu = left.iter().any(|name| name.starts_with("menu \"Bare"));
                let timeline = left.contains(&"timeline \"Empty\"".to_owned());
                assert!(menu != timeline, "{left:?}");
                assert!(super::super::refusal(&without(&project, &left_off(&project))).is_some());
            }
            let ids: Vec<TimelineId> = project.timelines.keys().copied().collect();
            assert_eq!(ids, [empty, lost, twice]);
            assert!(
                project.slideshow(blank).is_some(),
                "the project itself is as it was"
            );
        }
        Ok(())
    }

    /// With nothing else to play, nothing is left off: the build says what is wrong.
    #[test]
    fn the_only_title_is_not_left_off() -> Result<(), Box<dyn Error>> {
        let mut project = Project::default();
        let menu = project.add_menu(None)?;
        let _ = project.add_button(menu, "Play".to_owned(), None, Link::NotSet)?;
        let _ = project.add_empty_timeline(None)?;
        assert_eq!(left_off(&project), []);
        Ok(())
    }
}
