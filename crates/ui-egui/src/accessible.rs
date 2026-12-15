//! What assistive technology (a screen reader, through AccessKit's tree) is told of what DiscCraft draws by hand
//! (M6.1181): the rows of its lists and tables, the slideshow's tiles, and what is painted on the canvases of the
//! Flowchart, the Menu Viewer and the Timeline. egui tells it of its own widgets only: a row that is a rectangle taking
//! clicks, with words painted on it, said nothing, not even whether it is chosen. (The buttons that show a picture alone
//! have [`crate::widgets::CraftTips::named`].)
//!
//! - [`Accessible::item`] says what a widget is, where the thing itself takes the clicks (a row, a tile, a canvas).
//! - [`painted`] puts a thing painted on a canvas under the canvas in the tree: the canvas takes the clicks for all of
//!   them, so it has no widget of its own. A press from assistive technology is the answer.
//! - [`folds`] lets a row that opens and closes do so with ← / → and from assistive technology.
//! - [`mark_focus`] draws the mark of the keyboard on what [`Accessible::item`] tells of, while it has the keyboard
//!   and the keyboard was used last (M6.1186): egui marks only its own widgets.

use egui::accesskit::{Action, Node, Role, Toggled};

/// What a row, a tile, a box or a canvas is for assistive technology: what a user sees there, not what a click does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    role: Role,
    name: String,
    value: Option<String>,
    selected: Option<bool>,
    on: Option<bool>,
    open: Option<bool>,
    level: Option<usize>,
}

impl Item {
    fn new(role: Role, name: String) -> Self {
        Self {
            role,
            name,
            value: None,
            selected: None,
            on: None,
            open: None,
            level: None,
        }
    }

    /// An entry of a list or a table: its `name` and `kind` ("Film, Timeline"), and whether it is chosen.
    pub(crate) fn entry(name: &str, kind: &str, chosen: bool) -> Self {
        Self {
            selected: Some(chosen),
            ..Self::new(Role::ListItem, joined(name, kind))
        }
    }

    /// An entry of a tree (folders, layers), `level` folders in (0 the outermost); `open`: whether what is in it shows
    /// (`None`: it holds nothing).
    pub(crate) fn branch(
        name: &str,
        kind: &str,
        chosen: bool,
        (level, open): (usize, Option<bool>),
    ) -> Self {
        Self {
            role: Role::TreeItem,
            open,
            level: Some(level),
            ..Self::entry(name, kind, chosen)
        }
    }

    /// A canvas, or the empty part of a list, that takes the clicks for what is on it.
    pub(crate) fn area(name: &str, kind: &str) -> Self {
        Self::new(Role::Group, joined(name, kind))
    }

    /// A mark that is on or off with a click (a layer's eye, its lock).
    pub(crate) fn mark(name: &str, on: bool) -> Self {
        Self {
            on: Some(on),
            ..Self::new(Role::CheckBox, name.to_owned())
        }
    }

    /// A slider drawn by hand (a scrub bar, a zoom bar), at `value` as it is shown.
    pub(crate) fn slider(name: &str, value: String) -> Self {
        Self {
            value: Some(value),
            ..Self::new(Role::Slider, name.to_owned())
        }
    }

    /// A value that is dragged, or pressed to be typed (Encore's hot text).
    pub(crate) fn number(name: &str, value: &str) -> Self {
        Self {
            value: Some(value.to_owned()),
            ..Self::new(Role::SpinButton, name.to_owned())
        }
    }

    /// A scroll bar.
    pub(crate) fn scroll_bar() -> Self {
        Self::new(Role::ScrollBar, String::new())
    }

    /// What is dragged to move an edge; `name` is whose edge it is (a column's).
    pub(crate) fn edge(name: &str) -> Self {
        Self::new(Role::Splitter, name.to_owned())
    }

    fn tell(self, node: &mut Node) {
        node.set_role(self.role);
        if !self.name.is_empty() {
            node.set_label(self.name);
        }
        if let Some(value) = self.value {
            node.set_value(value);
        }
        if let Some(selected) = self.selected {
            node.set_selected(selected);
        }
        if let Some(on) = self.on {
            node.set_toggled(if on { Toggled::True } else { Toggled::False });
        }
        if let Some(level) = self.level {
            node.set_level(level);
        }
        if let Some(open) = self.open {
            node.set_expanded(open);
            node.add_action(if open {
                Action::Collapse
            } else {
                Action::Expand
            });
        }
    }
}

/// A name and what comes after it, as a row shows them beside each other; what is empty is left out, and so is a kind
/// that is the name (a disc not named yet is "Disc").
pub(crate) fn joined(name: &str, more: &str) -> String {
    match (name.trim(), more.trim()) {
        ("", more) => more.to_owned(),
        (name, "") => name.to_owned(),
        (name, more) if name == more => name.to_owned(),
        (name, more) => format!("{name}, {more}"),
    }
}

/// Whether anything listens (the names are only put together then).
pub(crate) fn listens(ctx: &egui::Context) -> bool {
    ctx.with_accesskit_parents(|_| ()).is_some()
}

/// What a widget drawn by hand is (see the module's notes).
pub(crate) trait Accessible {
    /// `what` is asked only while something listens.
    fn item(self, what: impl FnOnce() -> Item) -> Self;
}

impl Accessible for egui::Response {
    fn item(self, what: impl FnOnce() -> Item) -> Self {
        // What has the keyboard is asked of too (M6.1187: a row's or a canvas's keys are the window's).
        let listening = listens(&self.ctx);
        if !listening && !self.has_focus() {
            return self;
        }
        let what = what();
        note_focus(&self, &what);
        if listening {
            if matches!(what.role, Role::TreeItem | Role::ListItem) && self.sense.is_focusable() {
                note_row(&self.ctx, self.id, false);
            }
            let place = bounds(self.rect);
            let _ = self.ctx.accesskit_node_builder(self.id, |node| {
                what.tell(node);
                if node.bounds().is_none() {
                    node.set_bounds(place);
                }
            });
        }
        self
    }
}

/// The rows told of in a pass (what is a row or a tile and takes the keyboard), and those of them whose list takes the
/// keys ([`crate::list_keys`]), while something listens: the UI sweeps find a row the keys pass over (M6.1186).
#[derive(Clone, Debug, Default)]
pub(crate) struct RowsSeen {
    pass: u64,
    pub(crate) told: Vec<egui::Id>,
    pub(crate) keyed: Vec<egui::Id>,
}

fn rows_key() -> egui::Id {
    egui::Id::unique("disccraft rows seen")
}

/// Notes the row `id` as told of, or (`keyed`) as one whose list takes the keys.
pub(crate) fn note_row(ctx: &egui::Context, id: egui::Id, keyed: bool) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| {
        let seen = data.get_temp_mut_or_default::<RowsSeen>(rows_key());
        if seen.pass != pass {
            *seen = RowsSeen {
                pass,
                ..RowsSeen::default()
            };
        }
        if keyed {
            seen.keyed.push(id);
        } else {
            seen.told.push(id);
        }
    });
}

/// A row that is not one of a list's ([`rows_without_keys`] passes over it): the boxes of the Flowchart's tray, whose
/// keys wait for what Encore does with the keyboard on its flowchart, as the boxes on the flowchart do (M6.1186).
pub(crate) fn keys_elsewhere(response: &egui::Response) {
    if listens(&response.ctx) {
        note_row(&response.ctx, response.id, true);
    }
}

/// The rows of the last pass that were told of and whose list does not take the keys.
#[cfg(test)]
pub(crate) fn rows_without_keys(ctx: &egui::Context) -> Vec<egui::Id> {
    let seen = ctx.data(|data| data.get_temp::<RowsSeen>(rows_key()));
    let seen = seen.unwrap_or_default();
    let told = seen.told.iter().copied();
    told.filter(|id| !seen.keyed.contains(id)).collect()
}

/// A field with no label beside it (the subtitle typed on the Monitor's picture): `name` is what assistive technology
/// reads for it, as for a field with a label.
pub(crate) fn name_field(field: &egui::Response, name: &str) {
    if listens(&field.ctx) {
        let _ = field
            .ctx
            .accesskit_node_builder(field.id, |node| node.set_label(name));
    }
}

/// The thing `key` painted at `rect` on `canvas`; returns whether assistive technology pressed it. What is out of sight
/// is left out, as egui leaves out a row scrolled away.
pub(crate) fn painted(
    ui: &egui::Ui,
    canvas: &egui::Response,
    key: impl std::hash::Hash + std::fmt::Debug,
    rect: egui::Rect,
    what: impl FnOnce() -> Item,
) -> bool {
    let ctx = ui.ctx();
    let seen = rect.intersect(canvas.rect).intersect(ui.clip_rect());
    if !seen.is_positive() || !listens(ctx) {
        return false;
    }
    let id = canvas.id.with(("painted", key));
    let what = what();
    ctx.register_accesskit_parent(id, canvas.id);
    let _ = ctx.accesskit_node_builder(id, |node| {
        what.tell(node);
        node.set_bounds(bounds(seen));
        if canvas.enabled() {
            node.add_action(Action::Click);
        } else {
            node.set_disabled();
        }
    });
    canvas.enabled() && ui.input(|input| input.has_accesskit_action_request(id, Action::Click))
}

/// Whether the row `response`, `open` now, is to be the other way: → opens and ← closes the row that has the keyboard,
/// as in every tree; assistive technology has an action for each. (↑ and ↓ go on to the rows above and below.)
pub(crate) fn folds(response: &egui::Response, open: bool) -> bool {
    let ctx = &response.ctx;
    let (action, key) = if open {
        (Action::Collapse, egui::Key::ArrowLeft)
    } else {
        (Action::Expand, egui::Key::ArrowRight)
    };
    let mut asked = ctx.input(|input| input.has_accesskit_action_request(response.id, action));
    if response.has_focus() {
        ctx.memory_mut(|memory| {
            // ↑ and ↓ may be the list's too (crate::list_keys).
            let mut across = memory.focus_lock_filter().unwrap_or_default();
            across.horizontal_arrows = true;
            memory.set_focus_lock_filter(response.id, across);
        });
        asked |= ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
    }
    asked
}

/// What a widget drawn by hand is, for the keys ([`hand_drawn`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hand {
    /// A row of a list or a tree, or a tile: its list's keys are its own, the window's others work on what is chosen.
    Row,
    /// A canvas, or the empty part of a list: the panel's keys and the window's work there.
    Canvas,
    /// Something else drawn by hand (a mark, a slider, a scroll bar).
    Other,
}

/// The widget drawn by hand that has the keyboard, as [`Accessible::item`] saw it in a pass of a window.
#[derive(Clone, Copy, Debug)]
struct Focused {
    id: egui::Id,
    hand: Hand,
    window: egui::ViewportId,
    pass: u64,
    layer: egui::LayerId,
    rect: egui::Rect,
    /// What is in sight of it.
    seen: egui::Rect,
    marked: bool,
}

fn focused_key() -> egui::Id {
    egui::Id::unique("disccraft focused by hand")
}

fn note_focus(response: &egui::Response, what: &Item) {
    if !response.has_focus() {
        return;
    }
    let ctx = &response.ctx;
    let hand = match what.role {
        Role::TreeItem | Role::ListItem => Hand::Row,
        Role::Group => Hand::Canvas,
        _ => Hand::Other,
    };
    let found = Focused {
        id: response.id,
        hand,
        window: ctx.viewport_id(),
        pass: ctx.cumulative_pass_nr(),
        layer: response.layer_id,
        rect: response.rect,
        seen: response.interact_rect,
        marked: false,
    };
    ctx.data_mut(|data| data.insert_temp(focused_key(), found));
}

/// M6.1187: what the widget `id` with the keyboard is, when it is drawn by hand and was seen in this pass of the window
/// or the one before (the window's keys are read before its panels are drawn).
pub(crate) fn hand_drawn(ctx: &egui::Context, id: egui::Id) -> Option<Hand> {
    let found = ctx.data(|data| data.get_temp::<Focused>(focused_key()))?;
    let recent = found.pass.saturating_add(1) >= ctx.cumulative_pass_nr();
    (found.id == id && found.window == ctx.viewport_id() && recent).then_some(found.hand)
}

/// Whether the keyboard was used last in the window, not the pointer: a key pressed, or a move asked by assistive
/// technology, shows the mark; a press of a mouse button hides it (as Windows hides the marks of the keyboard after a
/// click). Read from what the window got this pass, before anything took a key.
fn keyboard_used(ctx: &egui::Context) -> bool {
    let key = egui::Id::unique("disccraft keyboard used").with(ctx.viewport_id());
    let (pressed, keyed) = ctx.input(|input| {
        let keyed = input.raw.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key { pressed: true, .. } | egui::Event::AccessKitActionRequest(_)
            )
        });
        (input.pointer.any_pressed(), keyed)
    });
    let used = ctx.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    let used = if pressed { false } else { keyed || used };
    ctx.data_mut(|data| data.insert_temp(key, used));
    used
}

/// Last in a window's pass: the mark of the keyboard (Craft's focus line, as round the panel being worked in) round the
/// row, tile or canvas drawn by hand that has it (M6.1186), in what is in sight of it, over what was drawn there. Only
/// while the keyboard was used last ([`keyboard_used`]): egui's own widgets show their focus so too.
pub(crate) fn mark_focus(ctx: &egui::Context) {
    let used = keyboard_used(ctx);
    let Some(mut found) = ctx.data(|data| data.get_temp::<Focused>(focused_key())) else {
        return;
    };
    let here = found.window == ctx.viewport_id() && found.pass == ctx.cumulative_pass_nr();
    if !used || !here || found.marked || ctx.memory(|memory| memory.focused()) != Some(found.id) {
        return;
    }
    found.marked = true;
    ctx.data_mut(|data| data.insert_temp(focused_key(), found));
    let line = egui::Stroke::new(crate::theme::HAIRLINE, crate::theme::FOCUS_OUTLINE);
    ctx.layer_painter(found.layer)
        .with_clip_rect(found.seen)
        .rect_stroke(found.rect, 0.0, line, egui::StrokeKind::Inside);
}

fn bounds(rect: egui::Rect) -> egui::accesskit::Rect {
    egui::accesskit::Rect {
        x0: rect.min.x.into(),
        y0: rect.min.y.into(),
        x1: rect.max.x.into(),
        y1: rect.max.y.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]

    use crate::app::Selection;
    use crate::ui_test::Window;
    use crate::workspace::Panel;
    use egui::accesskit::{Action, Node, NodeId, Role};
    use egui::{Key, Modifiers};
    use serde_json::json;

    #[test]
    fn a_name_and_its_kind_are_said_once() {
        assert_eq!(super::joined("Film", "Timeline"), "Film, Timeline");
        assert_eq!(super::joined("Disc", "Disc"), "Disc");
        assert_eq!(super::joined(" ", "Chapter 1"), "Chapter 1");
        assert_eq!(super::joined("Play", ""), "Play");
    }

    /// The sweep's project (something of everything), its main menu chosen, with assistive technology listening.
    fn window(dir: &disccraft_test_support::TempDir) -> Window {
        let (ctx, mut app) = crate::sweep_tests::filled(dir.path());
        app.language = crate::i18n::Language::En;
        ctx.enable_accesskit();
        let mut window = Window::around(ctx, app, (egui::vec2(1600.0, 1000.0), 1.0));
        // The keys pass the UI runtime first, as in the app.
        window.runtime_keys = true;
        let _ = window.settle();
        window
    }

    /// What is told under the canvas `canvas` (its name) of the last pass: each thing's id, name and whether it is chosen.
    fn on_canvas(window: &Window, canvas: &str) -> Vec<(NodeId, String, bool)> {
        let told = window.told();
        let is_canvas = |node: &Node| node.role() == Role::Group && node.label() == Some(canvas);
        let (_, group) = told
            .iter()
            .find(|(_, node)| is_canvas(node))
            .unwrap_or_else(|| panic!("no canvas named {canvas:?}"));
        let thing = |id: &NodeId| {
            let (_, node) = told.iter().find(|(told, _)| told == id)?;
            let name = node.label().unwrap_or("").to_owned();
            Some((*id, name, node.is_selected() == Some(true)))
        };
        group.children().iter().filter_map(thing).collect()
    }

    /// Presses the thing named `name` on the canvas `canvas`, and says whether it is the only one chosen then.
    fn choose(window: &mut Window, canvas: &str, name: &str) {
        let things = on_canvas(window, canvas);
        let (id, ..) = things
            .iter()
            .find(|(_, told, _)| told == name)
            .unwrap_or_else(|| panic!("no {name:?} on {canvas:?}: {things:?}"));
        window.ask_of(*id, Action::Click);
        let things = on_canvas(window, canvas);
        let chosen: Vec<&str> = things
            .iter()
            .filter(|(_, _, chosen)| *chosen)
            .map(|(_, name, _)| name.as_str())
            .collect();
        assert_eq!(chosen, [name], "{things:?}");
    }

    /// The names of what is on the canvas `canvas`.
    fn names(window: &Window, canvas: &str) -> Vec<String> {
        let things = on_canvas(window, canvas);
        things.into_iter().map(|(_, name, _)| name).collect()
    }

    /// M6.1181: the rows of the Project panel and of the Library say what they are, which one is chosen and whether a
    /// folder is open; a press from assistive technology is a click.
    #[test]
    fn the_rows_of_the_lists_say_what_they_are() {
        let dir = disccraft_test_support::TempDir::new("rows-say").unwrap();
        let mut window = window(&dir);
        // (The Menu Viewer's canvas has the name of its menu's row: the rows are found by their role.)
        let node = |window: &Window, name: &str| {
            let id = row(window, name);
            let told = window.told().iter().find(|(told, _)| *told == id);
            told.map(|(_, node)| (node.role(), node.is_selected()))
        };
        assert_eq!(
            node(&window, "Main, Timeline"),
            Some((Role::TreeItem, Some(false)))
        );
        assert_eq!(
            node(&window, "Main Menu, Menu"),
            Some((Role::TreeItem, Some(true)))
        );
        window.ask_of(row(&window, "Main, Timeline"), Action::Click);
        assert!(matches!(window.app.selection, Selection::Timeline(_)));
        // The timeline's canvas, shown now, has the same name: the row's.
        let selected = |window: &Window, name: &str| {
            let told = window.told().iter().map(|(_, node)| node);
            let mut rows =
                told.filter(|node| matches!(node.role(), Role::TreeItem | Role::ListItem));
            let row = rows.find(|node| node.label() == Some(name));
            row.unwrap_or_else(|| panic!("no row {name:?}"))
                .is_selected()
        };
        assert_eq!(selected(&window, "Main, Timeline"), Some(true));
        assert_eq!(selected(&window, "Main Menu, Menu"), Some(false));

        let _ = window.run("project.createFolder", json!({ "name": "Extras" }));
        let _ = window.settle();
        let open = |window: &Window| window.told_as("Extras, Folder").unwrap().is_expanded();
        assert_eq!(open(&window), Some(true));
        window.ask("Extras, Folder", Action::Collapse);
        assert_eq!(open(&window), Some(false));
        window.ask("Extras, Folder", Action::Focus);
        let _ = window.press(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(open(&window), Some(true));
        let _ = window.press(Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(open(&window), Some(false));

        window.app.show_panel(Panel::Library);
        let _ = window.settle();
        let bodies = window.app.panel_bodies.iter();
        let mut library = bodies.filter(|(panel, _)| *panel == Panel::Library);
        let (_, body) = *library.next().expect("the Library");
        let in_library = |node: &Node| {
            let at = node
                .bounds()
                .map(|b| egui::pos2(b.x0 as f32 + 1.0, b.y0 as f32 + 1.0));
            at.is_some_and(|at| body.contains(at))
        };
        let (row, _) = *window
            .told()
            .iter()
            .find(|(_, node)| node.role() == Role::ListItem && in_library(node))
            .expect("a row in the Library");
        window.ask_of(row, Action::Click);
        let told = window.told().iter().find(|(id, _)| *id == row);
        assert_eq!(told.and_then(|(_, node)| node.is_selected()), Some(true));
        assert!(window.app.library.selected.is_some());
    }

    /// M6.1181: a row of the Layers panel takes a press without a pointer (Enter, Space, assistive technology): nothing
    /// came of it. ← and → close and open a button's set, and the eye and the lock are marks on the row.
    #[test]
    fn the_layers_take_the_keyboard() {
        let dir = disccraft_test_support::TempDir::new("layers-keys").unwrap();
        let mut window = window(&dir);
        window.app.show_panel(Panel::Layers);
        let _ = window.settle();
        window.app.selected_buttons.clear();
        let _ = window.settle();
        let state = |window: &Window| {
            let node = window.told_as("(+) Play").unwrap();
            (node.role(), node.is_selected(), node.is_expanded())
        };
        assert_eq!(state(&window), (Role::TreeItem, Some(false), Some(true)));
        window.ask("(+) Play", Action::Focus);
        let _ = window.press(Key::Enter, Modifiers::NONE);
        assert_eq!(state(&window), (Role::TreeItem, Some(true), Some(true)));
        let _ = window.press(Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(state(&window).2, Some(false));
        let _ = window.press(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(state(&window).2, Some(true));
        window.ask("(+) Play", Action::Collapse);
        assert_eq!(state(&window).2, Some(false));
        // Its eye.
        let row = window.told_as("(+) Play").unwrap();
        let eye = row.children()[0];
        window.ask_of(eye, Action::Click);
        let hidden = window
            .told_as("(+) Play, hidden")
            .expect("the row says it is hidden");
        assert_eq!(hidden.is_expanded(), Some(false));
    }

    /// M6.1181: the flowchart's boxes and the rows of the buttons in them are under the flowchart, and a press on one is a
    /// click on it.
    #[test]
    fn the_flowchart_says_its_boxes() {
        let dir = disccraft_test_support::TempDir::new("boxes-say").unwrap();
        let mut window = window(&dir);
        window.app.show_panel(Panel::Flowchart);
        // Every box in sight (a box out of it is not told of: the tests' real video, when it is there, is a timeline
        // more, and the slideshow went past the panel's edge).
        window.app.flow_zoom = 0.5;
        let _ = window.settle();
        let told = names(&window, "Flowchart");
        for name in [
            "sweep, Disc",
            "Main Menu, Menu",
            "Main, Timeline",
            "Photos, Slideshow",
        ] {
            assert!(told.iter().any(|told| told == name), "{name}: {told:?}");
        }
        choose(&mut window, "Flowchart", "Photos, Slideshow");
        assert!(matches!(window.app.selection, Selection::Slideshow(_)));
        let button = told
            .iter()
            .find(|name| name.starts_with("Chapters") && name.ends_with(", Button"))
            .expect("the button's row");
        let (id, ..) = *on_canvas(&window, "Flowchart")
            .iter()
            .find(|(_, name, _)| name == button)
            .unwrap();
        window.ask_of(id, Action::Click);
        let project = &window.app.session.project;
        let Selection::Menu(menu) = window.app.selection else {
            panic!("{:?}", window.app.selection);
        };
        let chosen = project.menu(menu).unwrap().buttons[window.app.selected_buttons[0]].clone();
        assert_eq!(chosen.label, "Chapters");
    }

    /// M6.1181: what is on the menu in the viewer is under the menu; a press selects it, not one that is locked, and one
    /// that is hidden is not there.
    #[test]
    fn the_menu_viewer_says_what_is_on_the_menu() {
        let dir = disccraft_test_support::TempDir::new("menu-says").unwrap();
        let mut window = window(&dir);
        window.app.show_panel(Panel::MenuViewer);
        let _ = window.settle();
        let menu = "Main Menu, Menu";
        let told = names(&window, menu);
        assert!(told.iter().any(|name| name == "Photos, Button"), "{told:?}");
        choose(&mut window, menu, "Photos, Button");
        assert_eq!(window.app.selected_buttons.len(), 1);
        choose(&mut window, menu, "Welcome, Text");
        assert!(window.app.selected_text.is_some());
        let Selection::Menu(id) = window.app.selection else {
            panic!("{:?}", window.app.selection);
        };
        for (index, state) in [(1, "locked"), (2, "hidden")] {
            let layer = json!({ "menu": id.0, "kind": "button", "index": index, state: true });
            let _ = window.run("menu.setLayer", layer);
        }
        let labels: Vec<String> = {
            let buttons = &window.app.session.project.menu(id).unwrap().buttons;
            buttons.iter().map(|button| button.label.clone()).collect()
        };
        let _ = window.settle();
        let told = names(&window, menu);
        let locked = format!("{}, Button, locked", labels[1]);
        assert!(told.contains(&locked), "{told:?}");
        assert!(
            !told.iter().any(|name| name.starts_with(&labels[2])),
            "{told:?}"
        );
        let things = on_canvas(&window, menu);
        let (node, ..) = *things.iter().find(|(_, name, _)| *name == locked).unwrap();
        window.ask_of(node, Action::Click);
        assert!(window.app.selected_buttons.is_empty());
    }

    /// M6.1181: the clips, the subtitles and the chapter points are under the timeline, and a press chooses one.
    #[test]
    fn the_timeline_says_its_clips() {
        let dir = disccraft_test_support::TempDir::new("clips-say").unwrap();
        let mut window = window(&dir);
        window.ask_of(row(&window, "Main, Timeline"), Action::Click);
        let _ = window.settle_media();
        let canvas = "Main, Timeline";
        let told = names(&window, canvas);
        let ending = |end: &str| {
            let found = told.iter().find(|name| name.ends_with(end));
            found
                .unwrap_or_else(|| panic!("no {end:?}: {told:?}"))
                .clone()
        };
        choose(&mut window, canvas, &ending(", Video"));
        assert!(window.app.clip_selection.is_some());
        choose(&mut window, canvas, &ending(", Audio 1"));
        assert!(window.app.clip_selection.is_some());
        let subtitle = ending(", Subtitle 1");
        choose(&mut window, canvas, &subtitle);
        assert!(window.app.cue_focus.is_some() && window.app.clip_selection.is_none());
        let chapter = ending("Chapter 1");
        choose(&mut window, canvas, &chapter);
        assert!(window.app.chapter_focus.is_some() && window.app.cue_focus.is_none());
    }

    /// The row named `name` (a canvas can have the name of its row).
    fn row(window: &Window, name: &str) -> NodeId {
        let rows = window.told().iter();
        let mut rows =
            rows.filter(|(_, node)| matches!(node.role(), Role::TreeItem | Role::ListItem));
        let found = rows.find(|(_, node)| node.label() == Some(name));
        found
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no row {name:?}"))
    }

    /// The canvas named `name` (a row and a box can have its name).
    fn canvas(window: &Window, name: &str) -> NodeId {
        let told = window.told().iter();
        let mut canvases = told.filter(|(_, node)| node.role() == Role::Group);
        let found = canvases.find(|(_, node)| node.label() == Some(name));
        found
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("no canvas {name:?}"))
    }

    /// What has the keyboard: its role and name.
    fn focused(window: &Window) -> Option<(Role, String)> {
        let id = window.ctx.memory(|memory| memory.focused())?;
        let told = window
            .told()
            .iter()
            .find(|(node, _)| *node == id.accesskit_id());
        told.map(|(_, node)| (node.role(), node.label().unwrap_or("").to_owned()))
    }

    /// Whether a menu row starting with `start` is shown.
    fn shows(window: &Window, start: &str) -> bool {
        window.shown.iter().any(|(text, _)| text.starts_with(start))
    }

    /// M6.1181: the panel a row that has the keyboard is in is the one being worked in, as after a press. The context-
    /// menu key and Shift+F10 open the menu of what has the keyboard; ↓ goes into it and Escape gives the keyboard back
    /// to the row. Shift+F10 is no Window ▸ Progress then, F10 still is.
    #[test]
    fn the_keyboard_opens_the_menus() {
        let dir = disccraft_test_support::TempDir::new("menu-keys").unwrap();
        let mut window = window(&dir);
        window.app.active_panel = Some(Panel::MenuViewer);
        let menu = row(&window, "Main Menu, Menu");
        window.ask_of(menu, Action::Focus);
        assert_eq!(window.app.active_panel, Some(Panel::Project));
        let on_row = Some((Role::TreeItem, "Main Menu, Menu".to_owned()));
        for (key, held) in [(Key::Menu, Modifiers::NONE), (Key::F10, Modifiers::SHIFT)] {
            assert!(!shows(&window, "Rename"));
            let _ = window.press(key, held);
            assert!(shows(&window, "Rename"), "{key:?}: {:?}", focused(&window));
            assert!(!window.app.panel_front(Panel::Progress), "{key:?}");
            let _ = window.press(Key::ArrowDown, Modifiers::NONE);
            assert_eq!(focused(&window).map(|(role, _)| role), Some(Role::MenuItem));
            let _ = window.press(Key::Escape, Modifiers::NONE);
            assert!(!shows(&window, "Rename"), "{key:?}");
            assert_eq!(focused(&window), on_row, "{key:?}");
        }
        // F10 alone is Encore's.
        let _ = window.press(Key::F10, Modifiers::NONE);
        assert!(window.app.panel_front(Panel::Progress));

        // The flowchart's: the chosen box's.
        window.app.show_panel(Panel::Flowchart);
        let _ = window.settle();
        window.ask_of(canvas(&window, "Flowchart"), Action::Focus);
        let _ = window.press(Key::Menu, Modifiers::NONE);
        assert!(shows(&window, "Auto Layout") && shows(&window, "Rename"));
        let _ = window.press(Key::Escape, Modifiers::NONE);
        // The timeline's: at the playhead. (The flowchart has a box of that name, and the Project panel a row.)
        window.ask_of(row(&window, "Main, Timeline"), Action::Click);
        window.ask_of(canvas(&window, "Main, Timeline"), Action::Focus);
        assert_eq!(
            focused(&window),
            Some((Role::Group, "Main, Timeline".to_owned()))
        );
        let _ = window.press(Key::Menu, Modifiers::NONE);
        assert!(shows(&window, "Add Chapter Point Here"));
    }

    /// M6.1181: Ctrl+F6 takes the keyboard to the next panel of the window and Shift+Ctrl+F6 to the one before: each
    /// is then the one being worked in, and Tab goes on to its controls. Nothing took the keyboard into the panels
    /// (Tab from the bars stops at the docking's own group); F6 stays Encore's Window ▸ Layers.
    #[test]
    fn ctrl_f6_goes_from_panel_to_panel() {
        let dir = disccraft_test_support::TempDir::new("panel-keys").unwrap();
        let mut window = window(&dir);
        let drawn: Vec<Panel> = window
            .app
            .panel_bodies
            .iter()
            .map(|(panel, _)| *panel)
            .collect();
        assert!(drawn.len() > 3, "{drawn:?}");
        let mut went = Vec::new();
        for _ in 0..=drawn.len() {
            let _ = window.press(Key::F6, Modifiers::COMMAND);
            went.extend(window.app.active_panel);
        }
        let mut expected = drawn.clone();
        expected.extend(drawn.first());
        assert_eq!(went, expected);
        let _ = window.press(Key::F6, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(window.app.active_panel, drawn.last().copied());
        // In the Menu Viewer, Shift+Tab goes to its bar's buttons (M6.1187: from its canvas, which Ctrl+F6 gives the
        // keyboard to).
        while window.app.active_panel != Some(Panel::MenuViewer) {
            let _ = window.press(Key::F6, Modifiers::COMMAND);
        }
        let _ = window.press(Key::Tab, Modifiers::SHIFT);
        let body = window
            .app
            .panel_bodies
            .iter()
            .find(|(panel, _)| *panel == Panel::MenuViewer);
        let body = body.map(|(_, rect)| *rect).unwrap();
        let id = window.ctx.memory(|memory| memory.focused()).unwrap();
        let at = window.ctx.read_response(id).unwrap().interact_rect;
        assert!(
            body.contains_rect(at),
            "{:?} at {at:?}, not in {body:?}",
            focused(&window)
        );
        assert_eq!(focused(&window).map(|(role, _)| role), Some(Role::Button));
        // F6 alone.
        assert!(!window.app.panel_front(Panel::Layers));
        let _ = window.press(Key::F6, Modifiers::NONE);
        assert!(window.app.panel_front(Panel::Layers));
    }

    /// The rows (and tiles) told of in the body of `panel`, from the top: each one's id, name and whether it is chosen.
    fn rows_in(window: &Window, panel: Panel) -> Vec<(NodeId, String, bool)> {
        let bodies = window.app.panel_bodies.iter();
        let mut bodies = bodies.filter(|(drawn, _)| *drawn == panel);
        let (_, body) = *bodies.next().unwrap_or_else(|| panic!("no {panel:?}"));
        let top = |node: &Node| node.bounds().map(|b| egui::pos2(b.x0 as f32, b.y0 as f32));
        let mut rows: Vec<(egui::Pos2, NodeId, String, bool)> = window
            .told()
            .iter()
            .filter(|(_, node)| matches!(node.role(), Role::TreeItem | Role::ListItem))
            .filter(|(_, node)| node.supports_action(Action::Focus))
            .filter_map(|(id, node)| {
                let at = top(node)?;
                body.contains(at + egui::vec2(1.0, 1.0)).then(|| {
                    let name = node.label().unwrap_or("").to_owned();
                    (at, *id, name, node.is_selected() == Some(true))
                })
            })
            .collect();
        rows.sort_by(|a, b| (a.0.y, a.0.x).partial_cmp(&(b.0.y, b.0.x)).unwrap());
        rows.into_iter()
            .map(|(_, id, name, chosen)| (id, name, chosen))
            .collect()
    }

    /// The names of the rows of `panel` that are chosen.
    fn chosen_in(window: &Window, panel: Panel) -> Vec<String> {
        let rows = rows_in(window, panel).into_iter();
        rows.filter(|(.., chosen)| *chosen)
            .map(|(_, name, _)| name)
            .collect()
    }

    /// The name of what has the keyboard.
    fn keyboard(window: &Window) -> String {
        focused(window).map(|(_, name)| name).unwrap_or_default()
    }

    /// How many times the widget with the keyboard is outlined in the line of the keyboard's mark (Craft's controls
    /// draw boxes in the same colour elsewhere).
    fn marked(window: &Window) -> usize {
        let id = window.ctx.memory(|memory| memory.focused());
        let Some(rect) = id
            .and_then(|id| window.ctx.read_response(id))
            .map(|widget| widget.rect)
        else {
            return 0;
        };
        window
            .focus_marks
            .iter()
            .filter(|mark| **mark == rect)
            .count()
    }

    /// M6.1186: ↑ and ↓ on the row of the Project panel that has the keyboard choose the row above and below (they
    /// only moved the keyboard), Home and End the first and the last; the keyboard goes along. Ctrl with them moves
    /// only the keyboard, and Ctrl+Space chooses the row it is on.
    #[test]
    fn the_arrows_choose_rows() {
        let dir = disccraft_test_support::TempDir::new("arrows-choose").unwrap();
        let mut window = window(&dir);
        let rows = rows_in(&window, Panel::Project);
        let names: Vec<String> = rows.iter().map(|(_, name, _)| name.clone()).collect();
        assert!(names.len() > 3, "{names:?}");
        let start = names
            .iter()
            .position(|name| name == "Main Menu, Menu")
            .unwrap();
        window.ask_of(rows[start].0, Action::Focus);
        let down = (start + 1).min(names.len() - 1);
        let _ = window.press(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(keyboard(&window), names[down]);
        assert_eq!(chosen_in(&window, Panel::Project), [names[down].clone()]);
        let _ = window.press(Key::ArrowUp, Modifiers::NONE);
        assert_eq!(chosen_in(&window, Panel::Project), [names[start].clone()]);
        let _ = window.press(Key::End, Modifiers::NONE);
        let last = names.last().unwrap().clone();
        assert_eq!(
            (keyboard(&window), chosen_in(&window, Panel::Project)),
            (last.clone(), vec![last])
        );
        let _ = window.press(Key::Home, Modifiers::NONE);
        assert_eq!(chosen_in(&window, Panel::Project), [names[0].clone()]);
        // Ctrl: the keyboard alone; Ctrl+Space chooses there.
        let _ = window.press(Key::ArrowDown, Modifiers::COMMAND);
        assert_eq!(keyboard(&window), names[1]);
        assert_eq!(chosen_in(&window, Panel::Project), [names[0].clone()]);
        let _ = window.press(Key::Space, Modifiers::COMMAND);
        assert_eq!(chosen_in(&window, Panel::Project), [names[1].clone()]);
        assert_eq!(window.app.active_panel, Some(Panel::Project));

        // The Library: the same, one item at a time.
        window.app.show_panel(Panel::Library);
        let _ = window.settle();
        let rows = rows_in(&window, Panel::Library);
        assert!(rows.len() > 2, "{rows:?}");
        window.ask_of(rows[0].0, Action::Focus);
        let _ = window.press(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(keyboard(&window), rows[1].1);
        assert_eq!(chosen_in(&window, Panel::Library), [rows[1].1.clone()]);
        let _ = window.press(Key::ArrowDown, Modifiers::SHIFT);
        assert_eq!(
            chosen_in(&window, Panel::Library),
            [rows[2].1.clone()],
            "one only"
        );
    }

    /// M6.1186: Shift with the keys chooses the rows from the one chosen last where a list chooses several (a menu's
    /// buttons in the Menus panel, the Layers panel's button sets, a chapter playlist's chapters); Ctrl+Space adds a
    /// row or takes it away.
    #[test]
    fn shift_and_the_arrows_choose_several() {
        let dir = disccraft_test_support::TempDir::new("arrows-several").unwrap();
        let mut window = window(&dir);
        let buttons = |window: &Window| {
            let mut chosen = window.app.selected_buttons.clone();
            chosen.sort_unstable();
            chosen
        };
        let count = window.app.viewer_menu().and_then(|menu| {
            let menu = window.app.session.project.menu(menu)?;
            Some(menu.buttons.len())
        });
        let count = count.unwrap();
        assert!(count >= 3, "{count}");

        // The Menus panel's lower table: the buttons.
        window.app.show_panel(Panel::Menus);
        let _ = window.settle();
        let rows = rows_in(&window, Panel::Menus);
        let first = rows
            .iter()
            .find(|(_, name, _)| !name.ends_with(", Menu"))
            .unwrap();
        window.ask_of(first.0, Action::Focus);
        let _ = window.press(Key::Home, Modifiers::NONE);
        assert_eq!(buttons(&window), [0]);
        let _ = window.press(Key::ArrowDown, Modifiers::SHIFT);
        let _ = window.press(Key::ArrowDown, Modifiers::SHIFT);
        assert_eq!(buttons(&window), [0, 1, 2]);
        let _ = window.press(Key::ArrowUp, Modifiers::SHIFT);
        assert_eq!(buttons(&window), [0, 1], "back towards the first");
        let _ = window.press(Key::ArrowDown, Modifiers::COMMAND);
        let _ = window.press(Key::Space, Modifiers::COMMAND);
        assert_eq!(buttons(&window), [0, 1, 2]);
        let _ = window.press(Key::Space, Modifiers::COMMAND);
        assert_eq!(buttons(&window), [0, 1]);
        let _ = window.press(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(buttons(&window).len(), 1);

        // The Layers panel: every button set from the first.
        window.app.show_panel(Panel::Layers);
        let _ = window.settle();
        let rows = rows_in(&window, Panel::Layers);
        let set = rows
            .iter()
            .find(|(_, name, _)| name.starts_with("(+)"))
            .unwrap();
        window.ask_of(set.0, Action::Focus);
        let _ = window.press(Key::Enter, Modifiers::NONE);
        assert_eq!(buttons(&window).len(), 1);
        let _ = window.press(Key::End, Modifiers::SHIFT);
        assert_eq!(buttons(&window).len(), count, "{:?}", keyboard(&window));
        let _ = window.press(Key::ArrowUp, Modifiers::NONE);
        assert!(buttons(&window).len() <= 1);
    }

    /// M6.1186: a slide's tile with the keyboard takes the Slideshow Viewer's keys, and the keyboard goes along to the
    /// slide they choose (the arrows took the keyboard to the widget beside the tile and chose nothing, and the
    /// viewer's keys did nothing while a tile had the keyboard).
    #[test]
    fn a_tile_takes_the_slide_keys() {
        let dir = disccraft_test_support::TempDir::new("tile-keys").unwrap();
        let mut window = window(&dir);
        let project = &window.app.session.project;
        let (show, slides) = project.slideshows.iter().next().unwrap();
        let (show, picture) = (*show, slides.slides[0].asset);
        for _ in 0..2 {
            let add = json!({ "slideshow": show, "asset": picture });
            window
                .app
                .run_command_for("slideshow.addSlide", add)
                .unwrap();
        }
        window.app.select(Selection::Slideshow(show));
        window.app.show_panel(Panel::SlideshowViewer);
        let _ = window.settle();
        let tiles = rows_in(&window, Panel::SlideshowViewer);
        assert_eq!(tiles.len(), 3, "{tiles:?}");
        let slide = |window: &Window| window.app.slide_focus.map(|(_, index)| index);
        window.ask_of(tiles[0].0, Action::Focus);
        let _ = window.press(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(slide(&window), Some(1));
        assert_eq!(keyboard(&window), tiles[1].1);
        let _ = window.press(Key::End, Modifiers::NONE);
        assert_eq!(slide(&window), Some(2));
        assert_eq!(keyboard(&window), tiles[2].1);
        let _ = window.press(Key::Home, Modifiers::NONE);
        assert_eq!(
            (slide(&window), keyboard(&window)),
            (Some(0), tiles[0].1.clone())
        );
    }

    /// The node told of under `name`, of a row's role.
    fn row_named(window: &Window, name: &str) -> Option<NodeId> {
        let told = window.told().iter();
        let mut rows =
            told.filter(|(_, node)| matches!(node.role(), Role::TreeItem | Role::ListItem));
        rows.find(|(_, node)| node.label() == Some(name))
            .map(|(id, _)| *id)
    }

    /// M6.1187: while a row of a list has the keyboard, the window's keys work on what is chosen, as after a click on
    /// the row: Delete clears it, Ctrl+Z undoes, Ctrl+D duplicates. (They did nothing: the keys were the row's, as if it
    /// were a field typed in.) Space stays the row's: it presses the row, and does not play.
    #[test]
    fn a_row_with_the_keyboard_leaves_the_window_keys() {
        let dir = disccraft_test_support::TempDir::new("row-window-keys").unwrap();
        let mut window = window(&dir);
        let menus = |window: &Window| window.app.session.project.menus.len();
        let before = menus(&window);
        let row = row_named(&window, "No Buttons, Menu").unwrap();
        window.ask_of(row, Action::Focus);
        let _ = window.press(Key::Space, Modifiers::COMMAND);
        assert_eq!(keyboard(&window), "No Buttons, Menu");
        assert!(matches!(window.app.selection, Selection::Menu(_)));
        let _ = window.press(Key::Delete, Modifiers::NONE);
        assert_eq!(menus(&window), before - 1, "Delete");
        let _ = window.press(Key::Z, Modifiers::COMMAND);
        assert_eq!(menus(&window), before, "Ctrl+Z");
        // The keyboard back on a row, chosen with the keys.
        let rows = rows_in(&window, Panel::Project);
        let at = rows
            .iter()
            .position(|(_, name, _)| name == "No Buttons, Menu")
            .unwrap();
        window.ask_of(rows[at].0, Action::Focus);
        let _ = window.press(Key::Space, Modifiers::COMMAND);
        let _ = window.press(Key::D, Modifiers::COMMAND);
        assert_eq!(menus(&window), before + 1, "Ctrl+D");
        // Space presses the row, as Enter does; the timeline does not play.
        let row = row_named(&window, "Main, Timeline").unwrap();
        window.ask_of(row, Action::Focus);
        let _ = window.press(Key::Space, Modifiers::NONE);
        assert!(matches!(window.app.selection, Selection::Timeline(_)));
        assert!(window.app.playback.is_none(), "Space played");
    }

    /// M6.1187: the Menu Viewer's canvas and the Flowchart's take the keyboard with Ctrl+F6, and their panel's keys
    /// there, as after a press on them: the arrows move the chosen buttons, Delete clears them. (Ctrl+F6 gave the
    /// keyboard to the first control of the panel, and a canvas with it took none of the panel's keys.)
    #[test]
    fn the_canvases_take_their_panels_keys() {
        let dir = disccraft_test_support::TempDir::new("canvas-keys").unwrap();
        let mut window = window(&dir);
        let menu = window.app.viewer_menu().unwrap();
        let buttons = |window: &Window| {
            window
                .app
                .session
                .project
                .menu(menu)
                .unwrap()
                .buttons
                .clone()
        };
        let count = buttons(&window).len();
        window.app.set_button_selection(menu, vec![0]);
        let mut tries = 0;
        while window.app.active_panel != Some(Panel::MenuViewer) && tries < 20 {
            let _ = window.press(Key::F6, Modifiers::COMMAND);
            tries += 1;
        }
        assert_eq!(window.app.active_panel, Some(Panel::MenuViewer));
        assert_eq!(
            focused(&window).map(|(role, _)| role),
            Some(Role::Group),
            "{:?}",
            focused(&window)
        );
        let before = buttons(&window)[0].rect;
        let _ = window.press(Key::ArrowRight, Modifiers::NONE);
        let after = buttons(&window)[0].rect;
        assert_eq!(
            (after.x, after.y),
            (before.x + 1, before.y),
            "→ moves the button"
        );
        assert_eq!(
            focused(&window).map(|(role, _)| role),
            Some(Role::Group),
            "the arrows stay"
        );
        let _ = window.press(Key::Delete, Modifiers::NONE);
        assert_eq!(buttons(&window).len(), count - 1, "Delete");

        // The Flowchart is behind the Monitor in the sweep's layout.
        window.app.show_panel(Panel::Flowchart);
        let _ = window.settle();
        loop {
            let _ = window.press(Key::F6, Modifiers::COMMAND);
            tries += 1;
            if window.app.active_panel == Some(Panel::Flowchart) || tries > 40 {
                break;
            }
        }
        assert_eq!(window.app.active_panel, Some(Panel::Flowchart));
        assert_eq!(
            focused(&window),
            Some((Role::Group, "Flowchart".to_owned()))
        );
    }

    /// Presses Tab (or Shift+Tab) and says the name of what has the keyboard then.
    fn tab(window: &mut Window, back: bool) -> String {
        let modifiers = if back {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        let _ = window.press(Key::Tab, modifiers);
        keyboard(window)
    }

    /// M6.1187: a list is one stop of Tab, as a list of Windows is: Tab leaves it from any of its rows, and Shift+Tab
    /// back into it lands on its chosen row. (Tab went through every row.) So for every list drawn by hand: the Project
    /// panel, the Library, the tables of the Menus and Timelines panels, Layers and the slides' tiles.
    #[test]
    fn a_list_is_one_stop_of_tab() {
        let dir = disccraft_test_support::TempDir::new("one-tab-stop").unwrap();
        let mut window = window(&dir);
        // The Project panel: "Main, Timeline" chosen, the keyboard on the first row.
        window.ask_of(row(&window, "Main, Timeline"), Action::Click);
        let rows = rows_in(&window, Panel::Project);
        let names: Vec<String> = rows.iter().map(|(_, name, _)| name.clone()).collect();
        window.ask_of(rows[0].0, Action::Focus);
        let out = tab(&mut window, false);
        assert!(!names.contains(&out), "Tab left the list: {out:?}");
        let back = tab(&mut window, true);
        assert_eq!(back, "Main, Timeline", "Shift+Tab: the chosen row");
        let out = tab(&mut window, true);
        assert!(!names.contains(&out), "Shift+Tab left the list: {out:?}");

        // The other lists: Tab from their first row leaves them.
        let show = more_slides(&mut window);
        let lists: [(Panel, fn(&str) -> bool); 6] = [
            (Panel::Library, |_| true),
            (Panel::Menus, |name| name.ends_with(", Menu")),
            (Panel::Menus, |name| !name.ends_with(", Menu")),
            (Panel::Timelines, |name| name.ends_with(", Timeline")),
            (Panel::Layers, |_| true),
            (Panel::SlideshowViewer, |_| true),
        ];
        for (panel, of_list) in lists {
            if panel == Panel::SlideshowViewer {
                window.app.select(Selection::Slideshow(show));
            }
            window.app.show_panel(panel);
            let _ = window.settle();
            let rows: Vec<(NodeId, String, bool)> = rows_in(&window, panel)
                .into_iter()
                .filter(|(_, name, _)| of_list(name))
                .collect();
            assert!(!rows.is_empty(), "{panel:?}");
            let names: Vec<String> = rows.iter().map(|(_, name, _)| name.clone()).collect();
            window.ask_of(rows[0].0, Action::Focus);
            assert_eq!(keyboard(&window), names[0], "{panel:?}");
            let out = tab(&mut window, false);
            assert!(
                !names.contains(&out) || names.len() == 1,
                "{panel:?}: Tab to {out:?} in {names:?}"
            );
        }
    }

    /// Two more slides in the sweep's slideshow (it has one): its id.
    fn more_slides(window: &mut Window) -> u64 {
        let project = &window.app.session.project;
        let (show, slides) = project.slideshows.iter().next().unwrap();
        let (show, picture) = (*show, slides.slides[0].asset);
        for _ in 0..2 {
            let add = json!({ "slideshow": show, "asset": picture });
            window
                .app
                .run_command_for("slideshow.addSlide", add)
                .unwrap();
        }
        show
    }

    /// M6.1187: Delete clears the slide chosen in the Slideshow Viewer (Edit ▸ Clear), after a click on its tile and
    /// while its tile has the keyboard. (The window's Clear took the key and cleared nothing there.)
    #[test]
    fn delete_clears_the_chosen_slide() {
        let dir = disccraft_test_support::TempDir::new("slide-delete").unwrap();
        let mut window = window(&dir);
        let show = more_slides(&mut window);
        let count = |window: &Window| window.app.session.project.slideshows[&show].slides.len();
        window.app.select(Selection::Slideshow(show));
        window.app.show_panel(Panel::SlideshowViewer);
        let _ = window.settle();
        let tiles = rows_in(&window, Panel::SlideshowViewer);
        let place = |window: &Window, node: NodeId| {
            let mut told = window.told().iter();
            let (_, node) = told.find(|(id, _)| *id == node).unwrap();
            let bounds = node.bounds().unwrap();
            egui::pos2(bounds.x0 as f32 + 8.0, bounds.y0 as f32 + 8.0)
        };
        let _ = window.click_at(place(&window, tiles[1].0), egui::PointerButton::Primary);
        assert_eq!(window.app.slide_focus.map(|(_, index)| index), Some(1));
        let _ = window.press(Key::Delete, Modifiers::NONE);
        assert_eq!(count(&window), 2, "after a click");
        let tiles = rows_in(&window, Panel::SlideshowViewer);
        window.ask_of(tiles[0].0, Action::Focus);
        let _ = window.press(Key::ArrowRight, Modifiers::NONE);
        let _ = window.press(Key::Delete, Modifiers::NONE);
        assert_eq!(count(&window), 1, "with the keyboard");
    }

    /// Where to click the thing told of as `node`: inside its top left corner.
    fn inside(window: &Window, node: NodeId) -> egui::Pos2 {
        let mut told = window.told().iter();
        let (_, node) = told.find(|(id, _)| *id == node).unwrap();
        let bounds = node.bounds().unwrap();
        egui::pos2(bounds.x0 as f32 + 8.0, bounds.y0 as f32 + 8.0)
    }

    /// M6.1194: Enter in the Project panel opens the chosen item in its viewer, as a double-click does (Encore's help:
    /// "Open selected asset", Enter or Return; "Open asset", double-click): the viewer comes forward also when the item
    /// was chosen already, from the panel pressed last and from the row with the keyboard. Space only chooses. (Enter
    /// chose what was chosen already, and nothing came forward; so did a double-click.)
    #[test]
    fn enter_opens_the_chosen_item() {
        let dir = disccraft_test_support::TempDir::new("enter-opens").unwrap();
        let mut window = window(&dir);
        let timeline = |window: &Window| window.app.panel_front(Panel::TimelineViewer);
        let behind = |window: &mut Window| {
            // The Slideshow Viewer shares the Timeline Viewer's group.
            window.app.show_panel(Panel::SlideshowViewer);
            window.app.active_panel = Some(Panel::Project);
            let _ = window.settle();
            assert!(
                !timeline(window),
                "the Slideshow Viewer before the Timeline Viewer"
            );
        };
        let row = row_named(&window, "Main, Timeline").unwrap();
        let at = inside(&window, row);
        let _ = window.click_at(at, egui::PointerButton::Primary);
        assert!(matches!(window.app.selection, Selection::Timeline(_)));
        assert!(timeline(&window), "a click on a timeline shows it");
        behind(&mut window);
        let _ = window.press(Key::Enter, Modifiers::NONE);
        assert!(timeline(&window), "Enter in the panel pressed last");
        behind(&mut window);
        window.ask_of(row, Action::Focus);
        let _ = window.press(Key::Space, Modifiers::NONE);
        assert!(!timeline(&window), "Space only chooses");
        let _ = window.press(Key::Enter, Modifiers::NONE);
        assert!(timeline(&window), "Enter on the row with the keyboard");
        behind(&mut window);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let twice = vec![
            egui::Event::PointerMoved(at),
            button(true),
            button(false),
            button(true),
            button(false),
        ];
        let _ = window.pass(twice);
        let _ = window.settle();
        assert!(timeline(&window), "a double-click on the chosen row");
        assert!(matches!(window.app.selection, Selection::Timeline(_)));
    }

    /// M6.1194: a double-click on a menu in the Menus panel opens it in the Menu Viewer (Encore's help: "double-click
    /// the menu to open it in the Menu Viewer"), also when it was chosen already. A timeline's in the Timelines panel
    /// likewise.
    #[test]
    fn a_double_click_in_the_menus_panel_opens_the_menu() {
        let dir = disccraft_test_support::TempDir::new("menus-double-click").unwrap();
        let mut window = window(&dir);
        let twice = |at: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            vec![
                egui::Event::PointerMoved(at),
                button(true),
                button(false),
                button(true),
                button(false),
            ]
        };
        for (panel, kind, viewer, other) in [
            // (The Monitor shares the Menu Viewer's group, the Slideshow Viewer the Timeline Viewer's.)
            (Panel::Menus, ", Menu", Panel::MenuViewer, Panel::Monitor),
            (
                Panel::Timelines,
                ", Timeline",
                Panel::TimelineViewer,
                Panel::SlideshowViewer,
            ),
        ] {
            window.app.show_panel(panel);
            let _ = window.settle();
            let rows = rows_in(&window, panel);
            let (row, name, _) = rows
                .iter()
                .find(|(_, name, _)| name.ends_with(kind))
                .unwrap()
                .clone();
            let at = inside(&window, row);
            let _ = window.click_at(at, egui::PointerButton::Primary);
            assert!(window.app.panel_front(viewer), "{name}: a click shows it");
            window.app.show_panel(other);
            let _ = window.settle();
            assert!(!window.app.panel_front(viewer), "{name}: behind");
            let _ = window.pass(twice(at));
            let _ = window.settle();
            assert!(
                window.app.panel_front(viewer),
                "{name}: a double-click opens it"
            );
        }
    }

    /// A double-click at `at`: two presses and releases in one pass.
    fn twice(at: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![
            egui::Event::PointerMoved(at),
            button(true),
            button(false),
            button(true),
            button(false),
        ]
    }

    /// The middle of the thing told of as `node`.
    fn middle(window: &Window, node: NodeId) -> egui::Pos2 {
        let mut told = window.told().iter();
        let (_, node) = told.find(|(id, _)| *id == node).unwrap();
        let bounds = node.bounds().unwrap();
        egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        )
    }

    /// The middle of the name `name` shown on the row told of as `node` (a row is as wide as all its columns, which
    /// can go on under the panel beside it, so its middle can be outside the panel).
    fn on_name(window: &Window, node: NodeId, name: &str) -> egui::Pos2 {
        let mut told = window.told().iter();
        let (_, node) = told.find(|(id, _)| *id == node).unwrap();
        let bounds = node.bounds().unwrap();
        let (top, bottom) = (bounds.y0 as f32, bounds.y1 as f32);
        let shown = window.shown.iter();
        let on_row =
            shown.filter(|(text, rect)| text == name && (top..bottom).contains(&rect.center().y));
        // (The first from the left: the panel's, before any beside it.)
        let (_, rect) = on_row
            .min_by(|a, b| a.1.left().total_cmp(&b.1.left()))
            .unwrap();
        rect.center()
    }

    /// The sweep's project with a folder "Extras" holding the timeline "Main": the folder's id and the timeline's.
    fn with_folder(window: &mut Window) -> (u64, disccraft_project::TimelineId) {
        let made = window.run("project.createFolder", json!({ "name": "Extras" }));
        let folder = made["folder"].as_u64().unwrap();
        let project = &window.app.session.project;
        let main = project.timelines.values().find(|item| item.name == "Main");
        let main = main.unwrap().id;
        let _ = window.run(
            "project.moveToFolder",
            json!({ "id": main.0, "folder": folder }),
        );
        let _ = window.settle();
        (folder, main)
    }

    /// M6.1197: a click on a folder of the Project panel chooses it, a double-click and Enter open and close it, ← and →
    /// close and open the chosen one, and its triangle shows or hides what is in it, as Encore's help has it ("Select a
    /// folder in the Project panel"; "Open/close folders: Double-click"; "Close selected folder: Left Arrow"; "Click the
    /// triangle to the left of the folder icon"). The keys of the list go through the folders too. (A click opened or
    /// closed it, a double-click renamed it, and a folder could not be chosen.)
    #[test]
    fn a_click_chooses_a_folder_and_a_double_click_opens_it() {
        let dir = disccraft_test_support::TempDir::new("folder-chosen").unwrap();
        let mut window = window(&dir);
        let (folder, main) = with_folder(&mut window);
        let state = |window: &Window| {
            let node = window.told_as("Extras, Folder").unwrap();
            (node.is_selected(), node.is_expanded())
        };
        let row = row(&window, "Extras, Folder");
        let at = on_name(&window, row, "Extras");
        let _ = window.click_at(at, egui::PointerButton::Primary);
        assert_eq!(window.app.selection, Selection::Folder(folder));
        assert_eq!(
            state(&window),
            (Some(true), Some(true)),
            "a click chooses it"
        );
        assert_eq!(window.app.active_panel, Some(Panel::Project));
        let _ = window.pass(twice(at));
        let _ = window.settle();
        assert_eq!(state(&window), (Some(true), Some(false)), "a double-click");
        assert!(window.app.renaming_folder.is_none(), "and no name typed");
        let _ = window.press(Key::Enter, Modifiers::NONE);
        assert_eq!(state(&window).1, Some(true), "Enter in the panel");
        let _ = window.press(Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(state(&window).1, Some(false), "← closes the chosen folder");
        let _ = window.press(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(state(&window).1, Some(true), "→ opens it");

        // Its triangle (told of by the folder's name) shows or hides what is in it, and chooses nothing.
        let _ = window.click_at(
            on_name(
                &window,
                row_named(&window, "Main, Timeline").unwrap(),
                "Main",
            ),
            egui::PointerButton::Primary,
        );
        assert_eq!(window.app.selection, Selection::Timeline(main));
        let triangle = window
            .told()
            .iter()
            .find(|(_, node)| node.label() == Some("Extras") && node.role() == Role::Button);
        let triangle = triangle.map(|(id, _)| *id).unwrap();
        let _ = window.click_at(middle(&window, triangle), egui::PointerButton::Primary);
        assert_eq!(state(&window), (Some(false), Some(false)), "the triangle");
        assert_eq!(window.app.selection, Selection::Timeline(main));

        // The list's keys: Home goes to the folder, the first row; with the keyboard on the row Space chooses it and
        // Enter opens it.
        let _ = window.press(Key::Home, Modifiers::NONE);
        assert_eq!(window.app.selection, Selection::Folder(folder), "Home");
        window.app.select(Selection::Timeline(main));
        let _ = window.settle();
        window.ask_of(row_named(&window, "Extras, Folder").unwrap(), Action::Focus);
        let _ = window.press(Key::Space, Modifiers::NONE);
        assert_eq!(window.app.selection, Selection::Folder(folder), "Space");
        assert_eq!(state(&window), (Some(true), Some(false)));
        let _ = window.press(Key::Enter, Modifiers::NONE);
        assert_eq!(state(&window), (Some(true), Some(true)), "Enter on the row");
    }

    /// M6.1197: the chosen folder is renamed with Edit ▸ Rename (Encore's help: "Select a folder in the Project panel,
    /// and then choose Edit > Rename") and in its sheet in the Properties panel; Delete takes it away, what was in it
    /// going up to the root, and Undo brings it back as it was. Copy and Duplicate are grey for it.
    #[test]
    fn a_chosen_folder_is_renamed_and_cleared() {
        let dir = disccraft_test_support::TempDir::new("folder-cleared").unwrap();
        let mut window = window(&dir);
        let (folder, main) = with_folder(&mut window);
        let at = on_name(&window, row(&window, "Extras, Folder"), "Extras");
        let _ = window.click_at(at, egui::PointerButton::Primary);
        assert_eq!(window.app.selection, Selection::Folder(folder));
        assert!(window.app.copyable_item(window.app.selection).is_none());

        window.app.show_panel(Panel::Properties);
        let _ = window.settle();
        let bodies = window.app.panel_bodies.iter();
        let mut properties = bodies.filter(|(panel, _)| *panel == Panel::Properties);
        let (_, body) = *properties.next().expect("the Properties panel");
        let titled = window
            .shown
            .iter()
            .any(|(text, rect)| text == "Folder" && body.contains(rect.center()));
        assert!(titled, "the folder's sheet");
        window.app.rename_selection("Bonus");
        let name = |window: &Window| window.app.session.project.folders[&folder].name.clone();
        assert_eq!(name(&window), "Bonus");

        // Edit ▸ Rename: the name is typed in the folder's row.
        window.app.start_rename();
        let _ = window.settle();
        assert_eq!(
            window.app.renaming_folder,
            Some((folder, "Bonus".to_owned()))
        );
        let _ = window.press(Key::Escape, Modifiers::NONE);
        assert!(window.app.renaming_folder.is_none());

        // Delete in the Project panel.
        window.app.active_panel = Some(Panel::Project);
        let _ = window.press(Key::Delete, Modifiers::NONE);
        let project = &window.app.session.project;
        assert!(project.folders.is_empty(), "the folder went");
        assert_eq!(
            project.folder_of(main.0),
            None,
            "what was in it is at the root"
        );
        assert!(project.timeline(main).is_some());
        assert_eq!(window.app.selection, Selection::None);
        let _ = window.press(Key::Z, Modifiers::COMMAND);
        let project = &window.app.session.project;
        assert_eq!(project.folder_of(main.0), Some(folder), "undone");
    }

    /// M6.1197: a new folder goes where the chosen row is (Encore's help: "To create a folder at a specific level of the
    /// hierarchy, select an item currently at that level, and then choose File > New > Folder"): beside a chosen item,
    /// inside a chosen folder, at the root with nothing chosen. (It always went to the root.)
    #[test]
    fn a_new_folder_goes_where_the_chosen_row_is() {
        let dir = disccraft_test_support::TempDir::new("folder-where").unwrap();
        let mut window = window(&dir);
        let (folder, main) = with_folder(&mut window);
        let new_folder = |window: &mut Window, chosen: Selection| {
            window.app.select(chosen);
            let before: Vec<u64> = window.app.session.project.folders.keys().copied().collect();
            let _ = window.press(Key::N, Modifiers::COMMAND.plus(Modifiers::SHIFT));
            let _ = window.press(Key::Escape, Modifiers::NONE);
            let folders = &window.app.session.project.folders;
            let made = folders.values().find(|item| !before.contains(&item.id));
            made.expect("a new folder").parent
        };
        assert_eq!(
            new_folder(&mut window, Selection::Timeline(main)),
            Some(folder),
            "beside the chosen item"
        );
        assert_eq!(
            new_folder(&mut window, Selection::Folder(folder)),
            Some(folder),
            "inside the chosen folder"
        );
        assert_eq!(
            new_folder(&mut window, Selection::None),
            None,
            "at the root"
        );
    }

    /// M6.1186: the keyboard's mark is round the row, tile or canvas drawn by hand that has it, while the keyboard was
    /// used last: not after a click, until a key again. (egui marked only its own widgets: nothing showed where the
    /// keyboard was in a list.)
    #[test]
    fn the_keyboard_is_marked() {
        let dir = disccraft_test_support::TempDir::new("keyboard-mark").unwrap();
        let mut window = window(&dir);
        let rows = rows_in(&window, Panel::Project);
        window.ask_of(rows[0].0, Action::Focus);
        let _ = window.press(Key::ArrowDown, Modifiers::NONE);
        let id = window.ctx.memory(|memory| memory.focused()).unwrap();
        let row = window.ctx.read_response(id).unwrap().rect;
        assert_eq!(marked(&window), 1, "{row:?} in {:?}", window.focus_marks);
        // A click on it: no mark, the keyboard still there.
        let _ = window.click_at(
            row.left_center() + egui::vec2(8.0, 0.0),
            egui::PointerButton::Primary,
        );
        assert_eq!(window.ctx.memory(|memory| memory.focused()), Some(id));
        assert_eq!(marked(&window), 0);
        let _ = window.press(Key::ArrowDown, Modifiers::COMMAND);
        assert_ne!(window.ctx.memory(|memory| memory.focused()), Some(id));
        assert_eq!(marked(&window), 1);
    }

    /// M6.1186: Ctrl+F6 into the Timeline Viewer gives the keyboard to its timeline (it gave it to its scroll bar, or to
    /// nothing), and the viewer's keys stay its own there: Home goes to the start, ← a frame back.
    #[test]
    fn ctrl_f6_lands_on_the_timeline() {
        let dir = disccraft_test_support::TempDir::new("timeline-keys").unwrap();
        let mut window = window(&dir);
        window.ask_of(row(&window, "Main, Timeline"), Action::Click);
        let timeline = match window.app.selection {
            Selection::Timeline(id) => id,
            other => panic!("{other:?}"),
        };
        let mut tries = 0;
        while window.app.active_panel != Some(Panel::TimelineViewer) && tries < 20 {
            let _ = window.press(Key::F6, Modifiers::COMMAND);
            tries += 1;
        }
        assert_eq!(window.app.active_panel, Some(Panel::TimelineViewer));
        assert_eq!(
            focused(&window),
            Some((Role::Group, "Main, Timeline".to_owned()))
        );
        // (The sweep's Main has no video of a known length to step on into: the keys go back from half a second.)
        let at = |window: &Window| crate::timeline_view::playhead_seconds(&window.ctx, timeline);
        crate::timeline_view::set_playhead_seconds(&window.ctx, timeline, 0.5);
        let _ = window.press(Key::Home, Modifiers::NONE);
        assert_eq!(at(&window), 0.0);
        crate::timeline_view::set_playhead_seconds(&window.ctx, timeline, 0.5);
        let _ = window.press(Key::ArrowLeft, Modifiers::NONE);
        assert!(at(&window) < 0.5, "{}", at(&window));
        assert_eq!(
            focused(&window),
            Some((Role::Group, "Main, Timeline".to_owned())),
            "the arrows stay"
        );
        assert_eq!(marked(&window), 1, "its mark");
    }

    /// M6.1181: nothing that takes a press in the panels drawn by hand (rows, tiles, canvases) is without a name for
    /// assistive technology, by the rule the UI sweeps apply to every state ([`crate::sweep_tests::unnamed_widgets`]).
    /// M6.1186: and no row is one the keys of its list pass over ([`crate::sweep_tests::rows_without_keys`]).
    #[test]
    fn nothing_drawn_by_hand_is_unnamed() {
        let dir = disccraft_test_support::TempDir::new("unnamed-rows").unwrap();
        let mut window = window(&dir);
        let project = &window.app.session.project;
        let timeline = project.timelines.keys().next().copied().unwrap();
        let slideshow = project.slideshows.keys().next().copied().unwrap();
        let playlist = project.chapter_playlists.keys().next().copied();
        let mut found = Vec::new();
        let mut look = |window: &mut Window, what: &str| {
            let _ = window.settle();
            let unnamed = window.unnamed().into_iter();
            found.extend(
                unnamed.map(|unnamed| format!("{what}: {} at {:?}", unnamed.what, unnamed.at)),
            );
            // M6.1186: nor a row whose list's keys do not go to it.
            let unkeyed = window.unkeyed().into_iter();
            found.extend(unkeyed.map(|row| format!("{what}: keys: {} at {:?}", row.what, row.at)));
        };
        look(&mut window, "start");
        for panel in [
            Panel::Library,
            Panel::Layers,
            Panel::Flowchart,
            Panel::Menus,
            Panel::Timelines,
        ] {
            window.app.show_panel(panel);
            look(&mut window, &format!("{panel:?}"));
        }
        window.app.select(Selection::Timeline(timeline));
        look(&mut window, "timeline");
        window.app.select(Selection::Slideshow(slideshow));
        window.app.show_panel(Panel::SlideshowViewer);
        look(&mut window, "slideshow");
        if let Some(playlist) = playlist {
            window.app.select(Selection::ChapterPlaylist(playlist));
            window.app.show_panel(Panel::ChapterPlaylist);
            look(&mut window, "chapter playlist");
        }
        window.app.welcome.open = true;
        look(&mut window, "welcome");
        assert!(found.is_empty(), "{found:#?}");
    }

    /// M6.1205: Ctrl+wheel over the Timeline Viewer moves the playhead a frame a notch, back when the wheel rolls up
    /// and forward when it rolls down, as Encore's help has it ("Move current-time indicator one frame left: Ctrl +
    /// scroll wheel roll up"; "… one frame right: Ctrl + scroll wheel roll down"). A trackpad's points add up to whole
    /// frames while Ctrl stays down (what is short of a frame goes when Ctrl is let go), and its momentum after the
    /// fingers leave counts for nothing. The plain wheel does not move the playhead. (Ctrl+wheel scrolled the timeline
    /// sideways, and the playhead stayed.)
    #[test]
    fn ctrl_wheel_steps_the_playhead_a_frame() {
        use egui::{MouseWheelSource as Source, MouseWheelUnit as Unit};
        let dir = disccraft_test_support::TempDir::new("ctrl-wheel").unwrap();
        let mut window = window(&dir);
        let project = &window.app.session.project;
        let main = project.timelines.values().find(|item| item.name == "Main");
        let (main, video) = main.map(|item| (item.id, item.video)).unwrap();
        let (num, den) = crate::timeline_view::frame_rate(project.settings.standard);
        let fps = f64::from(num) / f64::from(den);
        let probe = crate::project_panel::ProbeInfo {
            seconds: Some(30.0),
            ..Default::default()
        };
        window.app.durations.insert(video.0, probe);
        window.ask_of(row(&window, "Main, Timeline"), Action::Click);
        window.app.show_panel(Panel::TimelineViewer);
        let _ = window.settle();
        let at = inside(&window, canvas(&window, "Main, Timeline"));
        let frame = |window: &Window| {
            let seconds = crate::timeline_view::playhead_seconds(&window.ctx, main);
            (seconds * fps).round() as i64
        };
        let wheel = |unit, y: f32, source, modifiers| egui::Event::MouseWheel {
            unit,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source,
            modifiers,
        };
        let turn = |window: &mut Window, event: egui::Event| {
            let _ = window.pass(vec![egui::Event::PointerMoved(at), event]);
            let _ = window.settle();
            frame(window)
        };
        let held = |window: &mut Window, modifiers: Modifiers| {
            let moved = egui::Event::PointerMoved(at);
            let _ = window.pass(vec![moved, egui::Event::ModifiersChanged(modifiers)]);
        };
        let ctrl = Modifiers::COMMAND;
        held(&mut window, ctrl);
        assert_eq!(frame(&window), 0);
        assert_eq!(
            turn(&mut window, wheel(Unit::Line, -1.0, Source::Wheel, ctrl)),
            1
        );
        assert_eq!(
            turn(&mut window, wheel(Unit::Line, -3.0, Source::Wheel, ctrl)),
            4
        );
        assert_eq!(
            turn(&mut window, wheel(Unit::Line, 2.0, Source::Wheel, ctrl)),
            2
        );
        // A trackpad: 15 points are short of a notch (a line, 40 points), three of them add up to one frame.
        for expected in [2, 2, 3] {
            let event = wheel(Unit::Point, -15.0, Source::Trackpad, ctrl);
            assert_eq!(turn(&mut window, event), expected);
        }
        let event = wheel(Unit::Point, -400.0, Source::Momentum, ctrl);
        assert_eq!(turn(&mut window, event), 3, "momentum");
        // Ctrl let go: the 5 points left over are gone, and 35 more are short of a frame again.
        held(&mut window, Modifiers::NONE);
        let event = wheel(Unit::Line, -1.0, Source::Wheel, Modifiers::NONE);
        assert_eq!(turn(&mut window, event), 3, "the plain wheel");
        held(&mut window, ctrl);
        let event = wheel(Unit::Point, -35.0, Source::Trackpad, ctrl);
        assert_eq!(turn(&mut window, event), 3);
    }
}
