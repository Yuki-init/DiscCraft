//! The keys of a list drawn by hand while one of its rows has the keyboard (M6.1186), as in a list of Windows and in
//! Encore's panels: ↑ / ↓ choose the row above / below and Home / End the first / last; with Shift they choose the rows
//! from the one chosen last to there, where the list chooses several; with Ctrl only the keyboard moves, and Ctrl+Space
//! chooses the row that has it, or leaves it. The keyboard goes along to the row the keys went to. (Before, ↑ and ↓
//! only moved the keyboard, as egui moves it among widgets, and nothing was chosen until Enter.)
//!
//! A list is one stop of Tab (M6.1187), as a list of Windows is: Tab into it lands on its chosen row, the arrows go
//! through it, and the next Tab leaves it ([`one_stop`], [`tab_out_of_list`]).
//!
//! A list counts its rows as it draws them ([`Rows::row`]) and asks, after the last one, what the keys asked of it
//! ([`Rows::pressed`]). Ctrl+Space is taken at the start of the window's pass ([`begin_pass`]): egui presses the widget
//! with the keyboard on Space, also with Ctrl held, and the press would choose the row alone first. The panels' own
//! keys for the panel last pressed, while nothing has the keyboard ([`crate::panel_keys`]), stay as they are.

use egui::{Context, Event, EventFilter, Id, Key, Response, Ui};

/// What the keys pressed on a row ask of its list; the rows are counted as they were drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pressed {
    /// This row is chosen, and no other.
    Only(usize),
    /// The rows from `from` to `to` (`to` the one with the keyboard; either may be the first) are chosen, and no
    /// others.
    Span { from: usize, to: usize },
    /// This row is chosen if it was not and left if it was; the others stay as they are.
    Flip(usize),
}

impl Pressed {
    /// The row the keyboard is on.
    pub(crate) fn row(self) -> usize {
        match self {
            Self::Only(row) | Self::Flip(row) | Self::Span { to: row, .. } => row,
        }
    }

    /// The rows chosen from first to last; `Flip` gives its row.
    pub(crate) fn rows(self) -> std::ops::RangeInclusive<usize> {
        match self {
            Self::Only(row) | Self::Flip(row) => row..=row,
            Self::Span { from, to } => from.min(to)..=from.max(to),
        }
    }
}

/// The rows of one list as it draws them (see the module's notes).
pub(crate) struct Rows {
    list: Id,
    rows: Vec<Id>,
    focused: Option<usize>,
    /// The first row chosen.
    chosen: Option<usize>,
}

/// Where a key goes from the row with the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Up,
    Down,
    First,
    Last,
    Here,
}

/// What a key does there: choose the row, choose up to it, or move the keyboard only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Choose,
    Extend,
    Move,
}

impl Rows {
    /// The rows of the list `list` (its own name in the window).
    pub(crate) fn new(list: impl std::hash::Hash + std::fmt::Debug) -> Self {
        Self {
            list: Id::unique("disccraft list keys").with(list),
            rows: Vec::new(),
            focused: None,
            chosen: None,
        }
    }

    /// The next row, `response`, as it was drawn in `ui` (the scrolling part of the list), and whether it is `chosen`.
    /// The row with the keyboard keeps ↑ and ↓ from egui's moves among widgets, and is scrolled into sight when it took
    /// the keyboard.
    pub(crate) fn row(&mut self, ui: &Ui, response: &Response, chosen: bool) {
        let index = self.rows.len();
        self.rows.push(response.id);
        if chosen && self.chosen.is_none() {
            self.chosen = Some(index);
        }
        let ctx = ui.ctx();
        if response.clicked() && !ui.input(|input| input.modifiers.shift) {
            ctx.data_mut(|data| data.insert_temp(self.list.with(ANCHOR), index));
        }
        if !response.has_focus() {
            return;
        }
        self.focused = Some(index);
        let key = row_key(ctx);
        ctx.data_mut(|data| data.insert_temp(key, response.id));
        ctx.memory_mut(|memory| {
            let mut filter = memory.focus_lock_filter().unwrap_or_default();
            filter.vertical_arrows = true;
            memory.set_focus_lock_filter(response.id, filter);
        });
        let scroll = self.list.with(SCROLL);
        let wanted = ctx.data(|data| data.get_temp::<Id>(scroll)) == Some(response.id);
        if wanted {
            ctx.data_mut(|data| data.remove::<Id>(scroll));
        }
        if wanted || response.gained_focus() {
            // Down the list only: a row of a table reaches over its whole width.
            let at = ui.clip_rect().left();
            let left = egui::Rect::from_x_y_ranges(at..=at, response.rect.y_range());
            ui.scroll_to_rect(left, None);
        }
    }

    /// After the last row: what the keys pressed on the row with the keyboard ask, where `several` says whether the
    /// list chooses more than one row (in one that does not, Shift chooses as without it, and Ctrl+Space chooses the
    /// row). The keyboard is moved to the row already.
    pub(crate) fn pressed(self, ctx: &Context, several: bool) -> Option<Pressed> {
        let arrows = EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        let stop = Stop {
            list: self.list,
            rows: &self.rows,
            focused: self.focused,
            chosen: self.chosen,
        };
        if one_stop(ctx, &stop, arrows) {
            return None;
        }
        let at = self.focused?;
        let last = self.rows.len().checked_sub(1)?;
        let row = self.rows.get(at).copied();
        let now = (row, ctx.cumulative_pass_nr());
        let key = flip_key(ctx);
        let flip = ctx.data_mut(|data| {
            let taken = data.get_temp::<(Option<Id>, u64)>(key);
            data.remove::<(Option<Id>, u64)>(key);
            taken == Some(now)
        });
        let (step, how) = if flip {
            (Step::Here, How::Move)
        } else {
            ctx.input_mut(|input| take_key(&mut input.events))?
        };
        let to = match step {
            Step::Up => at.saturating_sub(1),
            Step::Down => at.saturating_add(1).min(last),
            Step::First => 0,
            Step::Last => last,
            Step::Here => at,
        };
        if let Some(target) = self.rows.get(to).copied()
            && to != at
        {
            let hold = EventFilter {
                vertical_arrows: true,
                ..Default::default()
            };
            ctx.memory_mut(|memory| {
                memory.request_focus_with_filter(target, hold);
                // egui read an arrow alone as a move among widgets before the row could keep it.
                memory.move_focus(egui::FocusDirection::None);
            });
            ctx.data_mut(|data| data.insert_temp(self.list.with(SCROLL), target));
        }
        ctx.request_repaint();
        let anchor = self.list.with(ANCHOR);
        let from = ctx
            .data(|data| data.get_temp::<usize>(anchor))
            .filter(|from| *from <= last)
            .unwrap_or(at);
        let pressed = match (how, step) {
            (How::Move, Step::Here) if several => Pressed::Flip(at),
            (How::Move, Step::Here) => Pressed::Only(at),
            (How::Move, _) => return None,
            (How::Extend, _) if several => Pressed::Span { from, to },
            _ => Pressed::Only(to),
        };
        if !matches!(pressed, Pressed::Span { .. }) {
            ctx.data_mut(|data| data.insert_temp(anchor, pressed.row()));
        }
        Some(pressed)
    }
}

const ANCHOR: &str = "anchor";
const SCROLL: &str = "scroll to";
const HAD: &str = "had the keyboard";

/// A list as it was drawn in a pass, for its one stop of Tab ([`one_stop`]).
pub(crate) struct Stop<'a> {
    /// The list's own id.
    pub(crate) list: Id,
    /// Its rows (or tiles), in the order Tab goes through them.
    pub(crate) rows: &'a [Id],
    /// The one with the keyboard.
    pub(crate) focused: Option<usize>,
    /// The one chosen (the first of them).
    pub(crate) chosen: Option<usize>,
}

/// The list a row of which has the keyboard in a window, as its last pass drew it: Tab leaves it from its last row,
/// Shift+Tab from its first ([`tab_out_of_list`]).
#[derive(Clone, Copy, Debug)]
struct WithKeyboard {
    pass: u64,
    row: Id,
    first: Id,
    last: Id,
}

fn with_keyboard_key(window: egui::ViewportId) -> Id {
    Id::unique("disccraft list with the keyboard").with(window)
}

/// After the last row of a list (M6.1187): the list is one stop of Tab. Its rows are the list's for the keys (the UI
/// sweeps check that every row is: [`crate::accessible::note_row`]). When the keyboard came into the list in this pass
/// (by Tab or Shift+Tab, or Ctrl+F6) on another row than the chosen one, it goes on to the chosen one, holding the keys
/// `hold` there, and this returns true; not when assistive technology asked for the row. The list is noted for
/// [`tab_out_of_list`].
pub(crate) fn one_stop(ctx: &Context, stop: &Stop<'_>, hold: EventFilter) -> bool {
    if crate::accessible::listens(ctx) {
        for row in stop.rows {
            crate::accessible::note_row(ctx, *row, true);
        }
    }
    let Some(at) = stop.focused else {
        return false;
    };
    let pass = ctx.cumulative_pass_nr();
    let had = stop.list.with(HAD);
    let came = ctx
        .data(|data| data.get_temp::<u64>(had))
        .is_none_or(|last| last.saturating_add(1) < pass);
    ctx.data_mut(|data| data.insert_temp(had, pass));
    let mut row = stop.rows.get(at).copied();
    let target = stop.chosen.filter(|to| *to != at);
    let target = target.and_then(|to| stop.rows.get(to).copied());
    let asked = row.is_some_and(|row| asked_for(ctx, row));
    let moved = if came
        && !asked
        && let Some(target) = target
    {
        ctx.memory_mut(|memory| memory.request_focus_with_filter(target, hold));
        let scroll = stop.list.with(SCROLL);
        ctx.data_mut(|data| data.insert_temp(scroll, target));
        ctx.request_repaint();
        row = Some(target);
        true
    } else {
        false
    };
    if let (Some(row), Some(first), Some(last)) = (row, stop.rows.first(), stop.rows.last()) {
        let key = with_keyboard_key(ctx.viewport_id());
        let found = WithKeyboard {
            pass,
            row,
            first: *first,
            last: *last,
        };
        ctx.data_mut(|data| data.insert_temp(key, found));
    }
    moved
}

/// Whether assistive technology asked in this pass for the keyboard to go to `row`.
fn asked_for(ctx: &Context, row: Id) -> bool {
    let node = row.accesskit_id();
    ctx.input(|input| {
        input.raw.events.iter().any(|event| {
            matches!(
                event,
                Event::AccessKitActionRequest(request)
                    if request.action == egui::accesskit::Action::Focus && request.target_node == node
            )
        })
    })
}

/// From the window's raw input, before the UI runtime moves the keyboard with Tab (M6.1187): Tab on a row of a list
/// goes on from the list's last row, Shift+Tab from its first, so that the keyboard leaves the list (the runtime went
/// to the row beside it).
pub(crate) fn tab_out_of_list(ctx: &Context, input: &egui::RawInput) {
    let back = input.events.iter().find_map(|event| match event {
        Event::Key {
            key: Key::Tab,
            pressed: true,
            modifiers,
            ..
        } if modifiers.is_none() => Some(false),
        Event::Key {
            key: Key::Tab,
            pressed: true,
            modifiers,
            ..
        } if modifiers.shift_only() => Some(true),
        _ => None,
    });
    let Some(back) = back else {
        return;
    };
    let window = input.viewport_id;
    let key = with_keyboard_key(window);
    let Some(list) = ctx.data(|data| data.get_temp::<WithKeyboard>(key)) else {
        return;
    };
    let last_pass = ctx.cumulative_pass_nr_for(window).saturating_sub(1);
    if list.pass != last_pass || ctx.memory(|memory| memory.focused()) != Some(list.row) {
        return;
    }
    let edge = if back { list.first } else { list.last };
    if edge != list.row {
        ctx.memory_mut(|memory| memory.request_focus(edge));
    }
}

/// The row of a list that had the keyboard in the window's last pass.
fn row_key(ctx: &Context) -> Id {
    Id::unique("disccraft list row with the keyboard").with(ctx.viewport_id())
}

/// The row Ctrl+Space was pressed on, and the pass of the window, for its list.
fn flip_key(ctx: &Context) -> Id {
    Id::unique("disccraft list row flipped").with(ctx.viewport_id())
}

/// At the start of a window's pass, before anything is drawn: Ctrl+Space (⌘Space) on the row of a list that has the
/// keyboard is taken for its list ([`Rows::pressed`]). egui presses the widget that has the keyboard on Space, also
/// with Ctrl held, and that press chose the row alone before the list could add it or take it away.
pub(crate) fn begin_pass(ctx: &Context) {
    let key = row_key(ctx);
    let row = ctx.data(|data| data.get_temp::<Id>(key));
    if row.is_none() || ctx.memory(|memory| memory.focused()) != row {
        return;
    }
    let taken = ctx.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| !ctrl_space(event));
        input.events.len() != before
    });
    if taken {
        let now = (row, ctx.cumulative_pass_nr());
        let key = flip_key(ctx);
        ctx.data_mut(|data| data.insert_temp(key, now));
    }
}

/// Whether `event` is a press of Ctrl+Space (⌘Space on a Mac).
fn ctrl_space(event: &Event) -> bool {
    matches!(
        event,
        Event::Key {
            key: Key::Space,
            pressed: true,
            modifiers,
            ..
        } if modifiers.command_only()
    )
}

/// Takes the first key of a list from `events`: ↑, ↓, Home or End alone, with Shift or with Ctrl, or Ctrl+Space.
fn take_key(events: &mut Vec<Event>) -> Option<(Step, How)> {
    let mut found = None;
    events.retain(|event| {
        if found.is_some() {
            return true;
        }
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return true;
        };
        let step = match key {
            Key::ArrowUp => Step::Up,
            Key::ArrowDown => Step::Down,
            Key::Home => Step::First,
            Key::End => Step::Last,
            Key::Space => Step::Here,
            _ => return true,
        };
        let how = if modifiers.is_none() {
            How::Choose
        } else if modifiers.shift_only() {
            How::Extend
        } else if modifiers.command_only() {
            How::Move
        } else {
            return true;
        };
        // Space alone presses the row, as Enter does (egui).
        if step == Step::Here && how != How::Move {
            return true;
        }
        found = Some((step, how));
        false
    });
    found
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]

    use super::{How, Step, take_key};
    use egui::{Event, Key, Modifiers};

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// The keys a list takes, and those it leaves to others (Alt, Space alone, a letter).
    #[test]
    fn a_list_takes_its_keys_only() {
        let ctrl = Modifiers::COMMAND;
        let took = |event: Event| {
            let mut events = vec![event];
            let found = take_key(&mut events);
            assert_eq!(found.is_some(), events.is_empty());
            found
        };
        assert_eq!(
            took(key(Key::ArrowDown, Modifiers::NONE)),
            Some((Step::Down, How::Choose))
        );
        assert_eq!(
            took(key(Key::End, Modifiers::SHIFT)),
            Some((Step::Last, How::Extend))
        );
        assert_eq!(took(key(Key::ArrowUp, ctrl)), Some((Step::Up, How::Move)));
        assert_eq!(took(key(Key::Space, ctrl)), Some((Step::Here, How::Move)));
        assert_eq!(took(key(Key::Space, Modifiers::NONE)), None);
        assert_eq!(took(key(Key::ArrowDown, Modifiers::ALT)), None);
        assert_eq!(took(key(Key::ArrowDown, ctrl | Modifiers::SHIFT)), None);
        assert_eq!(took(key(Key::A, Modifiers::NONE)), None);
    }
}
