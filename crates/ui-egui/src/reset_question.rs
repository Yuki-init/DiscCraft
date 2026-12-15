//! M6.1198: the question asked before the preferences go back to their defaults at start, when Ctrl and Shift are held
//! as DiscCraft starts (M6.1194). On Windows, Ctrl+Shift with a click on a program's icon in the taskbar or in Start
//! runs it as administrator: started that way, DiscCraft would reset the preferences without the user knowing. (Encore
//! resets them without asking: its help, "Reset keys in registry file", Ctrl + Shift while Encore starts.)

use crate::i18n::{Language, tl};
use crate::widgets::DialogAnswer;
use craft_ui::sections::DialogRole;
use craft_ui::shell::embed::CloseDecision;
use std::path::PathBuf;

/// Whether to reset the preferences, asked in the window before DiscCraft starts, and so before anything reads them:
/// [`Self::ui`] draws it until it is answered, and Reset resets them then. Don't Reset is the default button (Enter);
/// Escape and the dialog's close action do not reset either.
pub struct ResetQuestion {
    /// The settings folder whose preferences Reset puts back (`None`: there is none, and nothing is reset).
    dir: Option<PathBuf>,
    /// The language it is asked in: the one the preferences name now.
    language: Language,
}

impl ResetQuestion {
    /// The question, when Ctrl and Shift are held down now.
    pub fn if_held() -> Option<Self> {
        disccraft_platform::control_and_shift_held().then(|| {
            Self::in_dir(
                crate::workspace::settings_dir(),
                crate::workspace::load_language(),
            )
        })
    }

    /// The question for the settings folder `dir`, asked in `language`.
    pub(crate) fn in_dir(dir: Option<PathBuf>, language: Language) -> Self {
        Self { dir, language }
    }

    /// From `raw_input_hook`, before each frame, as DiscCraft's window does: the keys pass the UI runtime first (Enter,
    /// Escape and Tab in the dialog).
    pub fn input(&self, ctx: &egui::Context) {
        let _ = crate::framework::before_input(ctx, self.language);
    }

    /// The window's close (its ×, Alt+F4) while the question is asked: it closes. Nothing has started, nothing is reset.
    pub fn close_decision(&self) -> CloseDecision {
        CloseDecision::Close
    }

    /// Draws the question this pass. Once it is answered: whether the preferences were reset (`None` while it is
    /// asked).
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        crate::i18n::set_current(self.language);
        crate::framework::host_window(ui);
        crate::framework::give_back_escape(ui.ctx());
        // The window behind it as DiscCraft's panels fill it.
        let _ = egui::CentralPanel::default().show(ui, |_| {});
        let answer = crate::widgets::dialog("reset_preferences", "DiscCraft")
            .button(tl!("Don't Reset"), DialogRole::Accept)
            .button(tl!("Reset"), DialogRole::Destructive)
            .show(ui, |ui| {
                ui.label(tl!("Ctrl and Shift were held down as DiscCraft started."));
                ui.label(tl!("Reset the preferences to their defaults?"));
            });
        match answer {
            DialogAnswer::Open => None,
            DialogAnswer::Picked(1) => Some(self.reset()),
            DialogAnswer::Picked(_) | DialogAnswer::Closed => Some(false),
        }
    }

    /// Reset: the preferences in the settings folder back to their defaults; whether they are.
    fn reset(&self) -> bool {
        self.dir
            .as_deref()
            .is_some_and(|dir| crate::workspace::reset_preferences_in(dir).is_ok())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::ResetQuestion;
    use crate::i18n::Language;
    use crate::workspace::{Saved, load_settings_in, save_in};
    use egui::accesskit::Role;
    use std::path::PathBuf;

    /// How the question is answered.
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        /// A key pressed.
        Key(egui::Key),
        /// A click on the button with this name.
        Press(&'static str),
    }

    /// Asks `question` in a window of its own and answers it with `answer`: what the question gave (`None`: it is still
    /// asked).
    fn ask(question: &mut ResetQuestion, answer: Answer) -> Option<bool> {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut pass = |question: &mut ResetQuestion, events: Vec<egui::Event>| {
            time += 0.25;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                ..Default::default()
            };
            question.input(&ctx);
            let mut answered = None;
            let mut output = ctx.run_ui(input, |ui| answered = question.ui(ui));
            output.textures_delta.clear();
            let told = output.platform_output.accesskit_update.take();
            (
                answered,
                told.map(|update| update.nodes).unwrap_or_default(),
            )
        };
        let mut told = Vec::new();
        for _ in 0..3 {
            let (answered, nodes) = pass(question, Vec::new());
            assert_eq!(answered, None, "asked until it is answered");
            told = nodes;
        }
        let mut answers = Vec::new();
        match answer {
            Answer::Key(key) => {
                let event = |pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                };
                answers.push(pass(question, vec![event(true), event(false)]).0);
            }
            Answer::Press(name) => {
                let buttons = told.iter().filter(|(_, node)| node.role() == Role::Button);
                let mut buttons = buttons.map(|(_, node)| node).collect::<Vec<_>>();
                let names: Vec<_> = buttons.iter().map(|node| node.label()).collect();
                buttons.retain(|node| node.label() == Some(name));
                let bounds = buttons
                    .first()
                    .and_then(|node| node.bounds())
                    .unwrap_or_else(|| panic!("no {name} in {names:?}"));
                let at = egui::pos2(
                    ((bounds.x0 + bounds.x1) / 2.0) as f32,
                    ((bounds.y0 + bounds.y1) / 2.0) as f32,
                );
                let button = |pressed| egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                answers.push(pass(question, vec![egui::Event::PointerMoved(at), button(true)]).0);
                answers.push(pass(question, vec![button(false)]).0);
            }
        }
        for _ in 0..2 {
            answers.push(pass(question, Vec::new()).0);
        }
        answers.into_iter().flatten().next()
    }

    /// M6.1198: Ctrl and Shift held as DiscCraft starts ask first, and only Reset puts the preferences in the settings
    /// folder back to their defaults (what Reset keeps stays: the recent projects). Don't Reset, the default button
    /// (Enter), Escape and the dialog's close leave them as they were. (M6.1194 reset them without asking: on Windows
    /// Ctrl+Shift with a click on a program's icon in the taskbar or Start runs it as administrator.)
    #[test]
    fn the_preferences_are_reset_only_when_reset_is_pressed()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = disccraft_test_support::TempDir::new("reset-question")?;
        let dir = folder.path().join("disccraft");
        std::fs::create_dir_all(&dir)?;
        let saved = Saved {
            language: Some(Language::Ja),
            language_chosen: true,
            autosave_minutes: Some(7),
            recent: vec![PathBuf::from("disc.dcproj")],
            ..Saved::default()
        };
        save_in(&dir, &saved)?;
        let kept = [
            Answer::Key(egui::Key::Escape),
            Answer::Key(egui::Key::Enter),
            Answer::Press("Don't Reset"),
            Answer::Press("Close"),
        ];
        for answer in kept {
            let mut question = ResetQuestion::in_dir(Some(dir.clone()), Language::En);
            assert_eq!(ask(&mut question, answer), Some(false), "{answer:?}");
            assert!(load_settings_in(Some(&dir)) == saved, "{answer:?}: kept");
        }
        let mut question = ResetQuestion::in_dir(Some(dir.clone()), Language::En);
        assert_eq!(ask(&mut question, Answer::Press("Reset")), Some(true));
        let back = load_settings_in(Some(&dir));
        assert!(!back.language_chosen && back.language.is_none());
        assert_eq!(back.autosave_minutes, None);
        assert_eq!(back.recent, saved.recent, "the recent projects stay");
        Ok(())
    }
}
