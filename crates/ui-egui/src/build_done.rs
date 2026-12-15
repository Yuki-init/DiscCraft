//! The end of a build or of a disc writing (M6.1144): the Build Progress dialog stays, says what was made and where, and is
//! closed with OK, as Encore's; and the system's sound is heard, unless Preferences ▸ General has it off. (The dialog went
//! and only the status bar said that the build was done.) A build run by the command line or over the control channel has
//! no dialog.

use crate::app::DiscCraftApp;
use crate::i18n::{tl, tlf};
use crate::widgets::CraftWidgets as _;
use disccraft_build::BuildReport;
use std::path::PathBuf;

/// What was made, for the dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BuildDone {
    /// What ended: "The disc folder is ready."
    text: String,
    /// Where it is (not for a written disc).
    place: Option<PathBuf>,
    /// How much it is: titles, chapters, size.
    summary: Option<String>,
    /// How long it took, seconds.
    seconds: Option<u64>,
    /// The names of the items left off the disc (M6.1143).
    left_off: Vec<String>,
}

impl BuildDone {
    /// A disc folder, an image or a DDP image.
    pub(crate) fn built(report: &BuildReport) -> Self {
        Self {
            text: tl!("The build is done.").to_owned(),
            place: Some(report.output.clone()),
            summary: Some(summary_of(report)),
            // `as` saturates.
            seconds: Some(report.seconds as u64),
            left_off: report
                .left_off
                .iter()
                .map(|left| left.name.clone())
                .collect(),
        }
    }

    /// A disc, or several: `text` says which.
    pub(crate) fn written(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

/// Titles, chapters and size, as the Build panel's Result has them.
pub(crate) fn summary_of(report: &BuildReport) -> String {
    let size = crate::build_panel::format_bytes(report.total_bytes);
    // M6.754: a build from a disc made before counts no titles (the project's are not that disc's).
    if report.titles == 0 {
        return size;
    }
    tlf!(
        "Titles {titles} / chapters {chapters} / {size}",
        titles = report.titles,
        chapters = report.chapters,
        size = size
    )
}

impl DiscCraftApp {
    /// Says that a build or a writing has ended: `done` in the dialog (not while the manual's pictures are taken: the
    /// window behind it is their subject).
    pub(crate) fn say_done(&mut self, done: BuildDone) {
        if self.doc_capture.is_none() {
            self.build_done = Some(done);
        }
    }

    /// The system's sound at the end of a job that went `well` or not, when the preference has it on.
    pub(crate) fn sound_the_end(&mut self, well: bool) {
        if crate::workspace::load_sound_at_end() {
            self.progress_watch.sounded = Some(well);
            if crate::sandbox::allows("play a system sound") {
                disccraft_platform::alert::job_ended(well);
            }
        }
    }

    /// The dialog of the end, until OK. Open Folder shows what was made in the system's file manager.
    pub(crate) fn show_build_done(&mut self, ui: &mut egui::Ui) {
        if self.job_running() {
            self.build_done = None;
            return;
        }
        let Some(done) = self.build_done.clone() else {
            return;
        };
        let mut open_folder = false;
        let answer = crate::widgets::dialog("build_done", tl!("Build Progress"))
            .button(tl!("OK"), craft_ui::sections::DialogRole::Accept)
            .footer(|ui| {
                if done.place.is_some() {
                    open_folder = ui.push_button(tl!("Open Folder")).clicked();
                }
            })
            .show(ui, |ui| {
                ui.set_width(480.0);
                crate::theme::status_label(ui, crate::theme::Status::Good, done.text.as_str());
                let _ = ui.progress(Some(1.0));
                if let Some(place) = &done.place {
                    ui.add_space(crate::theme::TIGHT_GAP);
                    ui.add(egui::Label::new(place.display().to_string()).wrap());
                }
                if let Some(summary) = &done.summary {
                    ui.label(summary.as_str());
                }
                if let Some(seconds) = done.seconds {
                    ui.label(tlf!(
                        "Elapsed: {time}",
                        time = crate::build_panel::elapsed_text(seconds)
                    ));
                }
                if !done.left_off.is_empty() {
                    ui.add_space(crate::theme::GAP);
                    crate::theme::status_label(
                        ui,
                        crate::theme::Status::Warning,
                        tlf!(
                            "Left off the disc, as nothing leads there and it would stop the build: {names}",
                            names = crate::build_panel::names_text(&done.left_off)
                        ),
                    );
                }
            });
        if open_folder && let Some(place) = &done.place {
            self.reveal_in_file_manager(place);
        }
        if answer.accepted().is_some() {
            self.build_done = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use crate::build_source::SourceKind;
    use crate::i18n::Language;
    use crate::ui_test::Window;
    use disccraft_test_support::TempDir;
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// Passes until no job runs (two minutes at most).
    fn until_done(window: &mut Window) {
        let started = Instant::now();
        while window.app.job_running() {
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "{}",
                window.app.status
            );
            let _ = window.pass(Vec::new());
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = window.settle();
    }

    /// A window that makes a disc folder from a disc made before.
    fn window(dir: &Path) -> Window {
        let video_ts = dir.join("made").join("VIDEO_TS");
        std::fs::create_dir_all(&video_ts).unwrap();
        for (name, bytes) in disccraft_test_support::dvd_files() {
            std::fs::write(video_ts.join(name), bytes).unwrap();
        }
        let mut window = Window::new();
        window.app.language = Language::En;
        window.app.build_source.kind = SourceKind::Folder;
        window.app.build_source.folder = video_ts.display().to_string();
        window.app.build_path = dir.join("disc.iso").display().to_string();
        window.app.build_output = disccraft_build::OutputKind::Iso;
        window
    }

    /// M6.1144: at its end a build says so in the dialog, with where the disc is, until OK (only the status bar said it);
    /// Open Folder shows it, and the next build starts with the dialog gone.
    #[test]
    fn a_finished_build_stays_on_the_screen_until_ok() {
        let dir = TempDir::new("build-done").unwrap();
        let mut window = window(dir.path());
        window.app.request_build();
        assert!(window.app.build_job.is_running(), "{}", window.app.status);
        until_done(&mut window);
        let place = dir.join("disc.iso");
        assert!(place.is_file(), "{}", window.app.status);
        for _ in 0..40 {
            let _ = window.pass(Vec::new());
        }
        for text in [
            "Build Progress",
            "The build is done.",
            place.to_str().unwrap(),
            "Open Folder",
        ] {
            assert!(window.shows(text), "{text}: {:?}", window.shown);
        }
        assert_eq!(window.app.progress_watch.sounded, Some(true));
        let _ = window.click("Open Folder");
        let shown = "show a file in the file manager";
        assert!(
            crate::sandbox::Sandbox::noted()
                .iter()
                .any(|what| what == shown)
        );
        assert!(window.shows("The build is done."), "it stays until OK");
        let _ = window.click("OK");
        assert!(!window.shows("The build is done."), "{:?}", window.shown);

        // A build that fails sounds too, also when it ends before a frame has seen it run, and has its own dialog.
        window.app.build_source.folder = dir.join("not there").display().to_string();
        window.app.request_build();
        std::thread::sleep(Duration::from_millis(500));
        until_done(&mut window);
        assert!(window.shows("Build Failed") && !window.shows("The build is done."));
        assert_eq!(window.app.progress_watch.sounded, Some(false));

        // One the user stops ends without a sound.
        window.app.progress_watch.sounded = None;
        window.app.build_failure = None;
        window.app.build_job.begin();
        let _ = window.pass(Vec::new());
        window
            .app
            .build_job
            .finish(Err("the transcode was stopped".to_owned()));
        until_done(&mut window);
        assert_eq!(window.app.progress_watch.sounded, None);
    }
}
