//! Why a build failed, in the window's language (M6.1146): the errors a user can meet and do something about. The engine's
//! own words for them, which are English (and the system's), stay below for the details, and are what Copy takes.

use crate::app::DiscCraftApp;
use crate::build_panel::stop_rows;
use crate::check_window::CheckRow;
use crate::i18n::{tl, tlf};
use crate::widgets::CraftWidgets as _;

/// The dialog's width, and the most of it the reasons take before they scroll.
const WIDTH: f32 = 480.0;
const REASON_HEIGHT: f32 = 160.0;

/// Why a build failed, for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// In words.
    Words(String),
    /// Items of the project that cannot go on a disc as they are.
    Items(Vec<CheckRow>),
}

/// What an error of the system, by the number it has here, means for a build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SystemError {
    Full,
    Denied,
    InUse,
    Missing,
    TooLong,
}

impl SystemError {
    /// The one in `error`: "… (os error 112)", as the standard library writes it.
    fn of(error: &str) -> Option<Self> {
        let (_, number) = error.rsplit_once("(os error ")?;
        let (number, _) = number.split_once(')')?;
        Self::numbered(number.parse().ok()?, cfg!(windows))
    }

    fn numbered(number: i32, windows: bool) -> Option<Self> {
        Some(match (windows, number) {
            // Windows: ERROR_HANDLE_DISK_FULL and ERROR_DISK_FULL. Elsewhere ENOSPC, and EDQUOT of Linux and macOS.
            (true, 39 | 112) | (false, 28 | 69 | 122) => Self::Full,
            // ERROR_ACCESS_DENIED, ERROR_WRITE_PROTECT; EPERM, EACCES, EROFS.
            (true, 5 | 19) | (false, 1 | 13 | 30) => Self::Denied,
            // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION; EBUSY, ETXTBSY.
            (true, 32 | 33) | (false, 16 | 26) => Self::InUse,
            // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_NOT_READY; ENOENT.
            (true, 2 | 3 | 21) | (false, 2) => Self::Missing,
            // ERROR_FILENAME_EXCED_RANGE; ENAMETOOLONG of Linux and macOS.
            (true, 206) | (false, 36 | 63) => Self::TooLong,
            _ => return None,
        })
    }

    fn words(self) -> &'static str {
        match self {
            Self::Full => tl!(
                "The drive the build writes to is full. Make room on it, or choose a Location on another drive."
            ),
            Self::Denied => tl!(
                "DiscCraft may not write there, or may not read a file it needs. Choose another Location, or allow it in the folder."
            ),
            Self::InUse => tl!(
                "Another program has a file of the build open, a player that plays the disc built before for example. Close it and build again."
            ),
            Self::Missing => tl!(
                "A file or folder the build needs is not there any more: it was moved, renamed or deleted, or its drive is not connected."
            ),
            Self::TooLong => {
                tl!(
                    "The path of a file is too long for the system. Choose a Location with a shorter path."
                )
            }
        }
    }
}

/// `error`, the engine's, in the window's language, when it is one of those a user can meet.
fn words_of(error: &str) -> Option<String> {
    let timeline = || {
        let (_, rest) = error.split_once("timeline \"")?;
        let (name, _) =
            rest.split_once("\": its video and sound are more than a DVD plays in time")?;
        Some(tlf!(
            "The video and the sound of “{name}” together are more than a DVD plays in time. Lower the video's bit rate in Transcode Settings, or use fewer or smaller audio tracks.",
            name = name
        ))
    };
    if let Some(words) = timeline() {
        return Some(words);
    }
    let known = [
        (
            ": a folder of that name is there; choose a file name",
            tl!("A folder has the name chosen for the image: choose another file name."),
        ),
        (
            ": a file of that name is there; choose a folder",
            tl!("A file has the name chosen for the folder: choose another folder."),
        ),
        (
            "ends with a dot or a space, which Windows does not keep",
            tl!(
                "A name in the Location ends with a dot or a space, which Windows does not keep: choose another name."
            ),
        ),
        (
            "a DDP image is made for a DVD only",
            tl!("A DDP image is made for a DVD only: build a Blu-ray folder or a Blu-ray image."),
        ),
        (
            "a name is too long for a disc's file system",
            tl!("A name in the ROM content is too long for a disc: shorten it."),
        ),
        (
            "internal error during build",
            tl!(
                "DiscCraft met an error of its own. Please report it with the log files (Help ▸ Reveal Log Files…)."
            ),
        ),
    ];
    let found = known.iter().find(|(words, _)| error.contains(words));
    found
        .map(|(_, words)| *words)
        .or_else(|| SystemError::of(error).map(SystemError::words))
        .map(str::to_owned)
}

impl DiscCraftApp {
    /// A build ended with `error`: said in the dialog and in the status bar.
    pub(crate) fn tell_build_failure(&mut self, error: String) {
        let reason = words_of(&error).map(Reason::Words).or_else(|| {
            // What the build refused at its start, by item. (A build from a disc made before has none.)
            if self.source_kind() != crate::build_source::SourceKind::Project {
                return None;
            }
            let stops = crate::check_window::stops_named_in(&self.session.project, &error);
            (!stops.is_empty()).then_some(Reason::Items(stops))
        });
        self.status = match &reason {
            Some(Reason::Words(words)) => words.clone(),
            Some(Reason::Items(items)) => {
                let names: Vec<String> = items.iter().map(|item| item.name.clone()).collect();
                tlf!(
                    "The disc cannot be built as it is: {names}",
                    names = crate::build_panel::names_text(&names)
                )
            }
            None => error.clone(),
        };
        self.build_reason = reason;
        self.build_failure = Some(error);
    }

    /// The dialog of a build that failed (M6.503): why, until **OK**; **Copy** puts the error on the clipboard. A
    /// build that was stopped does not show it.
    pub(crate) fn show_build_failure(&mut self, ui: &mut egui::Ui) {
        let Some(error) = self.build_failure.clone() else {
            self.build_reason = None;
            return;
        };
        let reason = self.build_reason.clone();
        let answer = crate::widgets::dialog("build_failure", tl!("Build Failed"))
            .button(tl!("OK"), craft_ui::sections::DialogRole::Accept)
            .footer(|ui| {
                if ui.push_button(tl!("Copy")).clicked() {
                    ui.ctx().copy_text(error.clone());
                }
            })
            .show(ui, |ui| {
                ui.set_width(WIDTH);
                ui.label(match &reason {
                    Some(Reason::Items(_)) => {
                        tl!("The disc cannot be built until this is put right:")
                    }
                    _ => tl!(
                        "The build stopped with this error. What was already transcoded stays for the next build."
                    ),
                });
                ui.add_space(crate::theme::GAP);
                egui::ScrollArea::vertical()
                    .max_height(REASON_HEIGHT)
                    .show(ui, |ui| {
                        let told = match &reason {
                            Some(Reason::Items(items)) => {
                                stop_rows(ui, items);
                                true
                            }
                            Some(Reason::Words(words)) => {
                                crate::theme::status_label(
                                    ui,
                                    crate::theme::Status::Error,
                                    words.as_str(),
                                );
                                true
                            }
                            None => false,
                        };
                        if told {
                            ui.add_space(crate::theme::GAP);
                            ui.weak(error.as_str());
                        } else {
                            crate::theme::status_label(
                                ui,
                                crate::theme::Status::Error,
                                error.as_str(),
                            );
                        }
                    });
            });
        if answer.accepted().is_some() {
            self.build_failure = None;
            self.build_reason = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::{SystemError, words_of};
    use crate::i18n::{Language, tl};
    use crate::ui_test::Window;
    use serde_json::json;

    /// The system's numbers on each system, and what is none of them.
    #[test]
    fn the_systems_errors_are_told_by_number() {
        let of = SystemError::numbered;
        assert_eq!(of(112, true), Some(SystemError::Full));
        assert_eq!(of(28, false), Some(SystemError::Full));
        assert_eq!(of(5, true), Some(SystemError::Denied));
        assert_eq!(of(13, false), Some(SystemError::Denied));
        assert_eq!(of(32, true), Some(SystemError::InUse));
        assert_eq!(of(3, true), Some(SystemError::Missing));
        assert_eq!(of(206, true), Some(SystemError::TooLong));
        // (28 is "the printer is out of paper" on Windows, 112 "the host is down" on Linux.)
        assert_eq!((of(28, true), of(112, false)), (None, None));
        assert_eq!(words_of("mux error: mux rate exceeded at 2.5 s"), None);
        assert_eq!(words_of("I/O error for D:/x: something (os error x)"), None);
    }

    /// M6.1146: a build that fails for something a user can meet says it in the window's language (the dialog had the
    /// engine's English words alone), the engine's words below it.
    #[test]
    fn a_failed_build_is_told_in_the_windows_language() {
        let mut window = Window::new();
        window.app.language = Language::Ja;
        let _ = window.settle();
        let full = if cfg!(windows) { 112 } else { 28 };
        let error = format!("I/O error for D:/Disc/VIDEO_TS/VTS_01_1.VOB: full (os error {full})");
        window.app.handle_build_result(Err(error.clone()));
        let _ = window.settle();
        let words = tl!(
            "The drive the build writes to is full. Make room on it, or choose a Location on another drive."
        );
        assert!(!words.is_ascii(), "not in Japanese: {words}");
        assert!(
            window.shows(words) && window.shows(&error),
            "{:?}",
            window.shown
        );
        assert_eq!(window.app.status, words);
        let _ = window.click("OK");
        assert!(window.app.build_failure.is_none() && !window.shows(tl!("Build Failed")));

        // What the build refuses at its start: the item by its name, with Check Project's words.
        let menu = window.run("menu.create", json!({ "name": "Extras" }))["menu"].clone();
        let link = json!({ "target": { "menu": menu, "button": null } });
        let _ = window.run("nav.setFirstPlay", link);
        let refused = disccraft_build::build(
            &window.app.session.project,
            &disccraft_build::BuildOptions {
                output: disccraft_build::OutputKind::Folder,
                path: std::path::PathBuf::from("nowhere"),
                cache: None,
                audio_language: None,
                project_cache: None,
            },
        );
        window.app.handle_build_result(refused);
        let _ = window.settle();
        let row = format!("Extras: {}", tl!("The menu has no buttons."));
        assert!(window.shows(&row), "{:?}", window.shown);
    }
}
