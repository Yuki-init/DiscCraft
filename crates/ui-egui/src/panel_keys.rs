//! The keys of Encore's help that no menu shows and that belong to a panel (M6.1002): the slides of the Slideshow
//! Viewer, the rows of the Project panel, the workspaces. (The playhead's are in [`crate::monitor_controls`], the
//! preview window's in [`crate::project_preview`], the tools' in [`crate::menu_text`].) A panel's keys are its own
//! while it is the one last pressed, and nobody's while something is typed, a menu or list is open, or a dialog is.

use crate::app::{DiscCraftApp, Selection};
use crate::workspace::Panel;

use egui::{Context, Key, Modifiers, Rect};

/// The digit keys of the workspaces, in their order.
const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// A key that moves among slides or rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    First,
    Last,
    Before,
    After,
    Above,
    Below,
}

/// The steps of the Slideshow Viewer's keys.
const SLIDE_KEYS: [(Key, Step); 8] = [
    (Key::Home, Step::First),
    (Key::End, Step::Last),
    (Key::PageUp, Step::Before),
    (Key::PageDown, Step::After),
    (Key::ArrowLeft, Step::Before),
    (Key::ArrowRight, Step::After),
    (Key::ArrowUp, Step::Above),
    (Key::ArrowDown, Step::Below),
];

/// The steps of the Project panel's keys.
const ROW_KEYS: [(Key, Step); 4] = [
    (Key::Home, Step::First),
    (Key::End, Step::Last),
    (Key::ArrowUp, Step::Before),
    (Key::ArrowDown, Step::After),
];

impl DiscCraftApp {
    /// Whether the window's keys are the panels': nothing is typed, no list, menu or dialog is open. (A canvas that
    /// has the keyboard keeps them its panel's: [`panel_canvas`]. M6.1187: so does a row or a tile drawn by hand, but
    /// for its list's own keys: [`row_has_keys`].)
    pub(crate) fn keys_are_the_panels(&self, ctx: &Context) -> bool {
        !self.modal_open && !typing_has_keys(ctx) && !egui::Popup::is_any_open(ctx)
    }

    /// Ctrl+F6 and Shift+Ctrl+F6 (M6.1181): the keyboard goes to the next and the previous panel of the window, in the
    /// order they are drawn, from the one it is in (else the one being worked in). Tab moves only inside the panel it is
    /// in, and F6 is Encore's Window ▸ Layers: nothing else took the keyboard into the panels. The panel takes it as it
    /// is drawn ([`Self::keyboard_to`]).
    pub(crate) fn panel_step_keys(&mut self, ctx: &Context) {
        let back = Modifiers::COMMAND | Modifiers::SHIFT;
        let back = ctx.input_mut(|input| input.consume_key(back, Key::F6));
        if !back && !ctx.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F6)) {
            return;
        }
        let drawn = self.panel_bodies.iter();
        let mut panels: Vec<(Panel, Rect)> = drawn
            .filter(|(panel, _)| !self.floating(*panel))
            .copied()
            .collect();
        if back {
            panels.reverse();
        }
        let focused = ctx.memory(|memory| memory.focused());
        let at = focused
            .and_then(|id| ctx.read_response(id))
            .map(|widget| widget.interact_rect);
        let here = at.and_then(|at| panels.iter().position(|(_, rect)| rect.contains_rect(at)));
        let here = here.or_else(|| {
            let active = self.active_panel?;
            panels.iter().position(|(panel, _)| *panel == active)
        });
        let next = here.map_or(0, |here| here.saturating_add(1));
        let next = panels.get(next).or(panels.first());
        self.keyboard_to = next.map(|(panel, _)| *panel);
    }

    /// Alt+Shift+1 to 9: the workspaces in the order of Window ▸ Workspace.
    pub(crate) fn workspace_keys(&mut self, ctx: &Context) {
        let wanted = ctx.input_mut(|input| {
            let mut found = None;
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                } = event
                else {
                    return true;
                };
                if !(modifiers.alt && modifiers.shift) || modifiers.command || modifiers.ctrl {
                    return true;
                }
                // With Shift held a digit key types another character ("!" for 1): its place tells the digit.
                let key = physical_key.unwrap_or(*key);
                let digit = DIGITS.iter().position(|digit| *digit == key);
                found = found.or(digit);
                digit.is_none()
            });
            found
        });
        let chosen = wanted.and_then(|index| self.workspace_ids().into_iter().nth(index));
        if let Some(id) = chosen {
            self.set_workspace(id);
        }
    }

    /// The slide the keys go to in the Slideshow Viewer, whose `tiles` are where the slides are drawn and `focused`
    /// the one chosen, or the one with the keyboard (`on_tile`, M6.1186: the keys are the tile's then).
    pub(crate) fn slide_by_key(
        &self,
        ctx: &Context,
        tiles: &[Rect],
        focused: Option<usize>,
        on_tile: bool,
    ) -> Option<usize> {
        let panel = self.active_panel == Some(Panel::SlideshowViewer)
            && self.keys_are_the_panels(ctx)
            && !row_has_keys(ctx);
        if !on_tile && !panel {
            return None;
        }
        let step = pressed_step(ctx, &SLIDE_KEYS)?;
        stepped(tiles, focused, step)
    }

    /// The row the keys go to in the Project panel: `rows` are its rows as it lists them (M6.1197: a folder's row too;
    /// it was passed over), `chosen` the one it shows as chosen.
    pub(crate) fn project_row_by_key(
        &self,
        ctx: &Context,
        rows: &[Selection],
        chosen: Selection,
    ) -> Option<Selection> {
        // (A row with the keyboard goes by its list's keys: crate::list_keys.)
        if self.active_panel != Some(Panel::Project)
            || !self.keys_are_the_panels(ctx)
            || row_has_keys(ctx)
        {
            return None;
        }
        let step = pressed_step(ctx, &ROW_KEYS)?;
        let items: Vec<Selection> = rows
            .iter()
            .copied()
            .filter(|row| *row != Selection::None)
            .collect();
        let at = items.iter().position(|row| *row == chosen);
        let last = items.len().checked_sub(1)?;
        let to = match (step, at) {
            (Step::First, _) | (Step::After, None) => 0,
            (Step::Last, _) | (Step::Before, None) => last,
            (Step::Before | Step::Above, Some(at)) => at.saturating_sub(1),
            (_, Some(at)) => at.saturating_add(1).min(last),
            (_, None) => 0,
        };
        items.get(to).copied()
    }

    /// M6.1194: Enter in the Project panel (the one pressed last, or the one the keyboard went into) opens the item it
    /// shows as chosen, `chosen` (Encore's "Open selected asset": Enter or Return). Not while a row has the keyboard:
    /// its own Enter opens it (crate::project_panel).
    pub(crate) fn project_opens_by_key(&self, ctx: &Context, chosen: Selection) -> bool {
        if self.active_panel != Some(Panel::Project)
            || chosen == Selection::None
            || !self.keys_are_the_panels(ctx)
            || row_has_keys(ctx)
        {
            return false;
        }
        ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter))
    }

    /// M6.1197: ← and → in the Project panel close and open the folder it shows as chosen, `chosen` (Encore's "Close
    /// selected folder: Left Arrow", "Open selected folder: Right Arrow"): `Some(false)` to close, `Some(true)` to open.
    /// Not while a row has the keyboard: the row's own arrows do it ([`crate::accessible::folds`]).
    pub(crate) fn project_folds_by_key(&self, ctx: &Context, chosen: Selection) -> Option<bool> {
        if self.active_panel != Some(Panel::Project)
            || !matches!(chosen, Selection::Folder(_))
            || !self.keys_are_the_panels(ctx)
            || row_has_keys(ctx)
        {
            return None;
        }
        ctx.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                Some(false)
            } else if input.consume_key(Modifiers::NONE, Key::ArrowRight) {
                Some(true)
            } else {
                None
            }
        })
    }
}

/// The canvas `response` of a panel, the one place the keyboard stops in it (M6.1186: the Timeline Viewer's, where
/// Ctrl+F6 found nothing to give the keyboard to; M6.1187: the Menu Viewer's and the Flowchart's). Ctrl+F6 into the
/// panel gives it the keyboard ([`land_on_canvas`]), and its keys are as after a press on it ([`canvas_keys`]).
pub(crate) fn panel_canvas(response: &egui::Response) {
    let ctx = &response.ctx;
    let pass = ctx.cumulative_pass_nr();
    let key = landing_key(ctx);
    ctx.data_mut(|data| {
        let drawn = data.get_temp_mut_or_default::<Vec<(egui::Id, u64, egui::Rect)>>(key);
        drawn.retain(|(id, at, _)| *at == pass && *id != response.id);
        drawn.push((response.id, pass, response.interact_rect));
    });
    canvas_keys(response);
}

/// While the canvas `response` (or the empty part of a list, which takes the clicks for it) has the keyboard, the
/// panel's keys are as after a press on the panel: the arrows, Home, End, Page Up, Page Down, Space, Delete (egui
/// would have taken the arrows to the widgets around it, and kept the keys from the panel). Tab and Escape leave it.
pub(crate) fn canvas_keys(response: &egui::Response) {
    if !response.has_focus() {
        return;
    }
    hold_arrows(response);
    let pass = response.ctx.cumulative_pass_nr();
    let ctx = &response.ctx;
    ctx.data_mut(|data| data.insert_temp(canvas_key(), (response.id, pass)));
}

fn canvas_key() -> egui::Id {
    egui::Id::unique("disccraft panel canvas")
}

/// The panel canvases drawn in the window's pass, the pass and where.
fn landing_key(ctx: &Context) -> egui::Id {
    egui::Id::unique("disccraft panel canvas drawn").with(ctx.viewport_id())
}

/// Ctrl+F6 into a panel drawn in `area` in this pass (M6.1186): when it has a canvas ([`panel_canvas`]), the keyboard
/// goes to the canvas, not to the panel's first control (the Timeline Viewer's scroll bar). Returns whether it did.
pub(crate) fn land_on_canvas(ctx: &Context, area: egui::Rect) -> bool {
    let key = landing_key(ctx);
    let pass = ctx.cumulative_pass_nr();
    let drawn = ctx.data(|data| data.get_temp::<Vec<(egui::Id, u64, egui::Rect)>>(key));
    let found = drawn
        .unwrap_or_default()
        .into_iter()
        .find(|(_, at, rect)| *at == pass && area.intersect(*rect).is_positive());
    let Some((id, ..)) = found else {
        return false;
    };
    give_arrows(ctx, id);
    ctx.data_mut(|data| data.insert_temp(canvas_key(), (id, pass)));
    true
}

/// The arrows stay with `response`, which has the keyboard (egui would take them to the widgets around it): a tile
/// of the Slideshow Viewer, whose keys choose the slides (M6.1186).
pub(crate) fn hold_arrows(response: &egui::Response) {
    let held = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    response
        .ctx
        .memory_mut(|memory| memory.set_focus_lock_filter(response.id, held));
}

/// The keyboard goes to `id` (a tile the keys chose), and keeps the arrows there from the start.
pub(crate) fn give_arrows(ctx: &Context, id: egui::Id) {
    let held = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    ctx.memory_mut(|memory| {
        memory.request_focus_with_filter(id, held);
        memory.move_focus(egui::FocusDirection::None);
    });
}

/// What has the keyboard, for the window's and the panels' keys (M6.1187).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyboard {
    /// Nothing.
    Free,
    /// A panel's canvas ([`panel_canvas`]), or another canvas drawn by hand: the keys are as after a press on it.
    Canvas,
    /// A row or a tile drawn by hand: its list's keys are its own (the arrows, Home, End, Enter, Space, Ctrl+Space),
    /// the others are as after a click on it.
    Row,
    /// A field typed in, or a control: only the window's keys that hold Ctrl or Alt, or a function key.
    Taken,
}

/// What has the keyboard ([`Keyboard`]), as it was drawn in this pass or the one before: the window's keys are read
/// before the panels are drawn.
pub(crate) fn keyboard(ctx: &Context) -> Keyboard {
    let Some(focused) = ctx.memory(|memory| memory.focused()) else {
        return Keyboard::Free;
    };
    let canvas = ctx.data(|data| data.get_temp::<(egui::Id, u64)>(canvas_key()));
    if canvas.is_some_and(|(id, pass)| {
        id == focused && pass.saturating_add(1) >= ctx.cumulative_pass_nr()
    }) {
        return Keyboard::Canvas;
    }
    match crate::accessible::hand_drawn(ctx, focused) {
        Some(crate::accessible::Hand::Row) => Keyboard::Row,
        Some(crate::accessible::Hand::Canvas) => Keyboard::Canvas,
        Some(crate::accessible::Hand::Other) | None => Keyboard::Taken,
    }
}

/// Whether something has the keyboard for itself: a field typed in, a control, a row; not a panel's canvas
/// ([`panel_canvas`]). The arrows, Home and End are not the panel's then.
pub(crate) fn keys_taken(ctx: &Context) -> bool {
    matches!(keyboard(ctx), Keyboard::Row | Keyboard::Taken)
}

/// Whether a field typed in or a control has the keyboard (M6.1187): the window's keys without Ctrl or Alt are not
/// the window's then. A row, a tile or a canvas drawn by hand leaves them to the window.
pub(crate) fn typing_has_keys(ctx: &Context) -> bool {
    keyboard(ctx) == Keyboard::Taken
}

/// Whether a row or a tile drawn by hand has the keyboard (M6.1187): the arrows, Home, End, Enter and Space are its
/// list's then.
pub(crate) fn row_has_keys(ctx: &Context) -> bool {
    keyboard(ctx) == Keyboard::Row
}

/// Whether Shift+Ctrl+N was pressed (and takes it): a new folder in the Project panel.
pub(crate) fn new_folder_key(ctx: &Context) -> bool {
    let held = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    ctx.input_mut(|input| input.consume_key(held, Key::N))
}

/// The step of the first of `keys` pressed alone this pass (taken from the input: nothing behind uses it too).
fn pressed_step(ctx: &Context, keys: &[(Key, Step)]) -> Option<Step> {
    ctx.input_mut(|input| {
        if !input.modifiers.is_none() {
            return None;
        }
        keys.iter()
            .find(|(key, _)| input.consume_key(Modifiers::NONE, *key))
            .map(|(_, step)| *step)
    })
}

/// Where `step` goes from the tile `from` among `tiles`, laid out in rows: above and below to the tile nearest across
/// in the next row, or nowhere at the first and last row. Without a tile to start from, to the first or the last.
fn stepped(tiles: &[Rect], from: Option<usize>, step: Step) -> Option<usize> {
    let last = tiles.len().checked_sub(1)?;
    let Some(at) = from.filter(|at| *at <= last) else {
        return Some(match step {
            Step::Last | Step::Before | Step::Above => last,
            _ => 0,
        });
    };
    let here = tiles.get(at)?.center();
    // The nearest in the row beyond: first the row, then the place across it.
    let nearest = |beyond: fn(f32) -> bool| {
        tiles
            .iter()
            .enumerate()
            .map(|(index, tile)| (index, tile.center() - here))
            .filter(|(_, way)| way.y.abs() > 1.0 && beyond(way.y))
            .min_by(|(_, a), (_, b)| {
                (a.y.abs().round(), a.x.abs())
                    .partial_cmp(&(b.y.abs().round(), b.x.abs()))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map_or(at, |(index, _)| index)
    };
    Some(match step {
        Step::First => 0,
        Step::Last => last,
        Step::Before => at.saturating_sub(1),
        Step::After => at.saturating_add(1).min(last),
        Step::Above => nearest(|way| way < 0.0),
        Step::Below => nearest(|way| way > 0.0),
    })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]

    use super::{Step, stepped};
    use crate::app::Selection;
    use crate::ui_test::Window;
    use crate::workspace::Panel;
    use egui::{Key, Modifiers};
    use serde_json::json;

    const SECOND: i64 = 254_016_000_000;

    /// A slideshow of twelve slides and four pictures ("a.png" to "d.png") in the project.
    fn pictures(window: &mut Window) -> (u64, [disccraft_project::AssetId; 4]) {
        let show = window.run("slideshow.create", json!({ "name": "Show" }))["slideshow"]
            .as_u64()
            .unwrap();
        let project = &mut window.app.session.project;
        let names = ["a.png", "b.png", "c.png", "d.png"];
        let assets = names.map(|name| project.add_asset(std::path::Path::new(name)).unwrap());
        for _ in 0..12 {
            let length = disccraft_project::Tick(5 * SECOND);
            project.add_slide(show, assets[0], length).unwrap();
        }
        (show, assets)
    }

    /// M6.1002: the keys Encore's help gives for the slides choose a slide, while the viewer is the panel last pressed.
    #[test]
    fn the_keys_choose_slides() {
        let mut window = Window::new();
        let (show, _) = pictures(&mut window);
        window.app.select(Selection::Slideshow(show));
        window.app.active_panel = Some(Panel::SlideshowViewer);
        let _ = window.settle();
        let slide = |window: &mut Window, key: Key| {
            let _ = window.press(key, Modifiers::NONE);
            window.app.slide_focus.map(|(_, index)| index)
        };
        assert_eq!(slide(&mut window, Key::PageDown), Some(0));
        assert_eq!(slide(&mut window, Key::PageDown), Some(1));
        assert_eq!(slide(&mut window, Key::ArrowRight), Some(2));
        assert_eq!(slide(&mut window, Key::ArrowLeft), Some(1));
        assert_eq!(slide(&mut window, Key::PageUp), Some(0));
        assert_eq!(slide(&mut window, Key::ArrowUp), Some(0), "the first row");
        let below = slide(&mut window, Key::ArrowDown).unwrap();
        assert!((2..12).contains(&below), "a row of slides: {below}");
        assert_eq!(slide(&mut window, Key::ArrowUp), Some(0));
        assert_eq!(slide(&mut window, Key::End), Some(11));
        assert_eq!(slide(&mut window, Key::Home), Some(0));

        // Another panel was pressed: the keys are its own.
        window.app.active_panel = Some(Panel::Layers);
        assert_eq!(slide(&mut window, Key::PageDown), Some(0));
    }

    /// M6.1002: the arrows, Home and End go through the Project panel's list (its rows by name), and Shift+Ctrl+N makes
    /// a folder there.
    #[test]
    fn the_keys_choose_rows_and_make_a_folder() {
        let mut window = Window::new();
        let (show, assets) = pictures(&mut window);
        window.app.select(Selection::Asset(assets[1]));
        window.app.active_panel = Some(Panel::Project);
        let _ = window.settle();
        let row = |window: &mut Window, key: Key| {
            let _ = window.press(key, Modifiers::NONE);
            window.app.selection
        };
        assert_eq!(
            row(&mut window, Key::ArrowDown),
            Selection::Asset(assets[2])
        );
        assert_eq!(row(&mut window, Key::ArrowUp), Selection::Asset(assets[1]));
        assert_eq!(row(&mut window, Key::Home), Selection::Asset(assets[0]));
        assert_eq!(row(&mut window, Key::ArrowUp), Selection::Asset(assets[0]));
        assert_eq!(row(&mut window, Key::End), Selection::Slideshow(show));
        assert_eq!(
            row(&mut window, Key::ArrowUp),
            Selection::Asset(assets[3]),
            "the list keeps the keys when a viewer came forward"
        );

        // Shift+Ctrl+N: a folder there (Ctrl+N's New Project took it), its name asked for.
        let _ = window.press(Key::N, Modifiers::COMMAND.plus(Modifiers::SHIFT));
        assert_eq!(window.app.session.project.folders.len(), 1);
        assert!(window.app.renaming_folder.is_some());
        assert!(window.app.welcome.new_project.is_none());
        let _ = window.press(Key::Escape, Modifiers::NONE);
        assert!(window.app.renaming_folder.is_none(), "the name stays");
    }

    /// M6.1002: Page Up and Page Down go to the chapters and the clip's end (a timeline of 30 s with chapters at 0, 10
    /// and 20 s), and not behind a dialog.
    #[test]
    fn the_keys_go_from_chapter_to_chapter() {
        let mut window = Window::new();
        let timeline = disccraft_project::TimelineId(window.timeline_with_video());
        let project = &mut window.app.session.project;
        for seconds in [10, 20] {
            let time = disccraft_project::Tick(seconds * SECOND);
            project.add_chapter(timeline, time, None).unwrap();
        }
        let video = project.timeline(timeline).unwrap().video;
        let probe = crate::project_panel::ProbeInfo {
            seconds: Some(30.0),
            ..Default::default()
        };
        window.app.durations.insert(video.0, probe);
        window.app.select(Selection::Timeline(timeline));
        window.app.active_panel = Some(Panel::TimelineViewer);
        let _ = window.settle();
        let at = |window: &mut Window, key: Key| {
            let _ = window.press(key, Modifiers::NONE);
            crate::timeline_view::playhead_seconds(&window.ctx, timeline).round() as i64
        };
        let down = [Key::PageDown; 4].map(|key| at(&mut window, key));
        assert_eq!(down, [10, 20, 30, 30]);
        let up = [Key::PageUp; 4].map(|key| at(&mut window, key));
        assert_eq!(up, [20, 10, 0, 0]);
        window.app.build_failure = Some("stopped".to_owned());
        let _ = window.settle();
        assert_eq!(at(&mut window, Key::End), 0, "behind a dialog");
    }

    /// Above and below go to the tile nearest across, also in a last row with fewer tiles; without a slide chosen the
    /// keys begin at the ends.
    #[test]
    fn a_step_among_tiles_keeps_its_column() {
        let tiles: Vec<egui::Rect> = (0..8_u8)
            .map(|index| {
                let (row, column) = (f32::from(index / 3), f32::from(index % 3));
                egui::Rect::from_min_size(
                    egui::pos2(column * 140.0, row * 100.0),
                    egui::vec2(132.0, 92.0),
                )
            })
            .collect();
        let go = |from, step| stepped(&tiles, from, step);
        assert_eq!(go(Some(1), Step::Below), Some(4));
        assert_eq!(go(Some(5), Step::Below), Some(7), "the last row is shorter");
        assert_eq!(go(Some(7), Step::Below), Some(7));
        assert_eq!(go(Some(7), Step::Above), Some(4));
        assert_eq!(go(Some(2), Step::Above), Some(2));
        assert_eq!(go(Some(7), Step::After), Some(7));
        assert_eq!(go(None, Step::After), Some(0));
        assert_eq!(go(None, Step::Last), Some(7));
        assert_eq!(stepped(&[], None, Step::First), None);
    }

    /// M6.1002: Alt+Shift+1 to 9 take the workspaces in the menu's order, with the characters Shift makes of the
    /// digits ("!" for 1).
    #[test]
    fn alt_shift_and_a_digit_choose_a_workspace() {
        let mut window = Window::new();
        let ids = window.app.workspace_ids();
        let held = Modifiers::ALT.plus(Modifiers::SHIFT);
        let press = |window: &mut Window, key: Key, place: Key| {
            let event = egui::Event::Key {
                key,
                physical_key: Some(place),
                pressed: true,
                repeat: false,
                modifiers: held,
            };
            let _ = window.pass(vec![egui::Event::ModifiersChanged(held), event]);
            let _ = window.pass(vec![egui::Event::ModifiersChanged(Modifiers::NONE)]);
            window.app.workspace.clone()
        };
        assert_eq!(press(&mut window, Key::Num2, Key::Num2), ids[1]);
        assert_eq!(press(&mut window, Key::Exclamationmark, Key::Num1), ids[0]);
    }

    /// M6.1002: a tool's key pressed and let go chooses the tool (also without the toolbar); held while the mouse is
    /// used, the tool before it comes back when it is let go.
    #[test]
    fn a_tool_key_held_is_a_tool_for_a_while() {
        use crate::menu_text::Tool;
        let mut window = Window::new();
        window.app.show_tools = false;
        let key = |key: Key, pressed: bool| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let _ = window.press(Key::T, Modifiers::NONE);
        assert_eq!(window.app.tool, Tool::Text);
        let _ = window.press(Key::V, Modifiers::NONE);
        assert_eq!(window.app.tool, Tool::Selection);

        let _ = window.pass(vec![key(Key::Z, true)]);
        let _ = window.pass(vec![key(Key::Z, true)]);
        assert_eq!(window.app.tool, Tool::Zoom);
        // The window's lower left corner: nothing to press there.
        let at = egui::pos2(2.0, 998.0);
        for pressed in [true, false] {
            let _ = window.pass(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert_eq!(window.app.tool, Tool::Zoom, "still held");
        let _ = window.pass(vec![key(Key::Z, false)]);
        assert_eq!(window.app.tool, Tool::Selection);
    }

    /// M6.1002: the keys of Encore's preview window: a digit presses the menu's button of that number, Ctrl+arrow goes
    /// to the chapter before or after, Insert to the menu, Home to the title menu, End runs the end action; Ctrl+- and
    /// Ctrl+= change the magnification.
    #[test]
    fn the_preview_takes_the_keys_of_a_remote() {
        use crate::monitor::MonitorZoom;
        let mut window = Window::new();
        let timeline = disccraft_project::TimelineId(window.timeline_with_video());
        let project = &mut window.app.session.project;
        let time = disccraft_project::Tick(10 * SECOND);
        project.add_chapter(timeline, time, None).unwrap();
        let menu = |window: &mut Window, name: &str| {
            let made = window.run("menu.create", json!({ "name": name }));
            let id = made["menu"].as_u64().unwrap();
            let menus = &mut window.app.session.project.menus;
            let menu = menus.get_mut(&disccraft_project::MenuId(id)).unwrap();
            menu.buttons.clear();
            id
        };
        let main = menu(&mut window, "Main");
        let extras = menu(&mut window, "Extras");
        for (on, target) in [
            (main, json!({ "timeline": timeline.0, "chapter": 0 })),
            (main, json!({ "menu": extras })),
            (extras, json!({ "menu": main })),
        ] {
            let _ = window.run(
                "menu.addButton",
                json!({ "menu": on, "label": "Go", "target": target }),
            );
        }
        let link = |id: u64| disccraft_project::Link::Menu {
            id: disccraft_project::MenuId(id),
            button: None,
        };
        let project = &mut window.app.session.project;
        project.settings.first_play = link(main);
        project.settings.title_remote = link(main);
        let found = project.timeline_mut(timeline).unwrap();
        found.menu_remote = link(extras);
        found.end_action = link(extras);
        window
            .app
            .select(Selection::Menu(disccraft_project::MenuId(main)));
        window.app.open_project_preview(json!({}));
        let _ = window.settle();
        // Where the preview is: the menu's number, or minus the chapter.
        let press = |window: &mut Window, key: Key, modifiers: Modifiers| {
            let _ = window.press(key, modifiers);
            let preview = &window.app.preview;
            match (&preview.menu, preview.title) {
                (Some(menu), _) => i32::from(menu.pgcn),
                (None, Some((_, chapter))) => -i32::from(chapter),
                (None, None) => 0,
            }
        };
        let (none, command) = (Modifiers::NONE, Modifiers::COMMAND);
        assert_eq!(press(&mut window, Key::Num3, none), 1, "no third button");
        assert_eq!(press(&mut window, Key::Num2, none), 2);
        assert_eq!(press(&mut window, Key::Home, none), 1);
        assert_eq!(press(&mut window, Key::Num1, none), -1, "the timeline");
        assert_eq!(press(&mut window, Key::ArrowRight, command), -2);
        assert_eq!(press(&mut window, Key::ArrowLeft, command), -1);
        assert_eq!(press(&mut window, Key::Insert, none), 2, "the menu key");
        assert_eq!(press(&mut window, Key::Num1, none), 1);
        assert_eq!(press(&mut window, Key::Num1, none), -1);
        assert_eq!(press(&mut window, Key::End, none), 2, "the end action");

        let zoom = |window: &Window| window.app.project_preview.as_ref().map(|open| open.zoom);
        let _ = press(&mut window, Key::Minus, command);
        assert_eq!(zoom(&window), Some(MonitorZoom::Percent(50)));
        let _ = press(&mut window, Key::Equals, command);
        assert_eq!(zoom(&window), Some(MonitorZoom::Percent(100)));
    }
}
