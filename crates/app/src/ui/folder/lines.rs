//! What stands in the two pieces beside a steep seam, line by line: label beside
//! label, name beside name, button beside button. Where one piece has a line more,
//! such as what a friend wrote with their offer, the other leaves its place empty,
//! and both are centred together.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::beside_seam;
use crate::theme::{TextRole as _, Tokens, dp, tokens};
use crate::ui::room::Room;

/// Names longer than this are written smaller, ...
const LONG_NAME: usize = 18;
/// ... and in a tight window those longer than this.
const LONG_IN_TIGHT: usize = 14;
/// ... and those in the smaller one of two pieces.
const LONG_IN_SMALL: usize = 12;
/// The text of a note and the words beside a button are no wider, ...
const WIDEST: f32 = 330.0;
/// ... and a note no higher.
const NOTE_LINES: usize = 3;
/// Columns that the two pieces share out: the seam lies on a tenth of the width.
const COLUMNS: i16 = 10;

/// Words that a screen reader finds too: it is told only of what has a role. Those
/// beside each other must differ.
pub fn said(words: impl Into<SharedString>) -> AnyElement {
    let words: SharedString = words.into();
    let text = div().id(ElementId::Name(words.clone())).role(Role::Label).aria_label(words.clone());
    text.min_w_0().max_w_full().child(words).test_support().into_any_element()
}

/// What a piece is called: words, or words with a disc or a glyph.
pub struct Caption(AnyElement);

macro_rules! caption_from {
    ($($words:ty),*) => {
        $(impl From<$words> for Caption {
            fn from(words: $words) -> Self {
                Self(said(words))
            }
        })*
    };
}
caption_from!(&'static str, String, SharedString);

impl From<Div> for Caption {
    fn from(caption: Div) -> Self {
        Self(caption.into_any_element())
    }
}

impl From<AnyElement> for Caption {
    fn from(caption: AnyElement) -> Self {
        Self(caption)
    }
}

pub struct Lines {
    label: AnyElement,
    name: AnyElement,
    date: Option<AnyElement>,
    note: Option<SharedString>,
    action: Option<AnyElement>,
}

impl Lines {
    /// `label` says what it is ("Installed", or a person with [`crate::ui::person`]),
    /// `name` is a [`version_name`] or a button with one.
    pub fn new(label: impl Into<Caption>, name: impl IntoElement) -> Self {
        Self { label: label.into().0, name: name.into_any_element(), date: None, note: None, action: None }
    }

    /// A date with its word, or another muted line or two.
    pub fn date(mut self, line: impl IntoElement) -> Self {
        self.date = Some(line.into_any_element());
        self
    }

    /// What a person wrote, in quotes. It is text from somebody else: it stays one
    /// paragraph, and is cut after three lines with the rest in the tooltip.
    pub fn note(mut self, words: &str) -> Self {
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        self.note = (!words.is_empty()).then(|| format!("“{words}”").into());
        self
    }

    /// What UDM says about it, where [`Self::note`] is for a person's words.
    pub fn note_plain(mut self, words: &str) -> Self {
        self.note = Some(words.to_string().into());
        self
    }

    /// The buttons and the words beside them, from left to right.
    pub fn action(mut self, controls: impl IntoIterator<Item = AnyElement>) -> Self {
        let row = div().flex().flex_wrap().min_h(dp(44.0)).items_center().gap_x(dp(12.0)).gap_y(dp(8.0));
        self.action = Some(row.children(controls).into_any_element());
        self
    }

    /// Puts the name into the button that the piece is.
    pub(super) fn name_in(mut self, button: impl FnOnce(AnyElement) -> AnyElement) -> Self {
        self.name = button(self.name);
        self
    }

    /// Each line with its number, from 1.
    fn numbered(self, room: &Room, t: &Tokens) -> Vec<(i16, Stateful<Div>)> {
        let line = |above: f32| div().min_w_0().max_w_full().pt(dp(above)).text_color(t.fg_muted);
        let label = line(0.0).flex().items_center().min_h(dp(26.0)).child(self.label);
        let name = line(4.0).flex().text_color(t.fg).child(div().flex_1().min_w_0().max_w_full().child(self.name));
        let date = self.date.map(|date| line(4.0).child(date));
        let note = self.note.map(|words| line(10.0).text_color(t.fg).child(note(words)));
        let action = self.action.map(|action| line(if room.tight() { 18.0 } else { 26.0 }).child(action));
        let lines = [Some(label), Some(name), date, note, action];
        (1..).zip(lines).filter_map(|(at, line)| Some((at, line?.id(("line", at as usize))))).collect()
    }

    /// One below the other, in a folder that is in one piece.
    pub fn alone(self, room: &Room, cx: &App) -> AnyElement {
        let block = div().w_full().pl(dp(room.text)).pr(dp(room.pad)).child(self.stacked(room, &tokens(cx)));
        div().size_full().flex().flex_col().justify_center().child(block).into_any_element()
    }

    /// One below the other, where no other piece stands beside it.
    pub(super) fn stacked(self, room: &Room, t: &Tokens) -> AnyElement {
        div().w_full().children(self.numbered(room, t).into_iter().map(|(_, line)| line)).into_any_element()
    }
}

fn note(words: SharedString) -> impl IntoElement {
    // About as much as three lines hold.
    let cut = words.chars().count() > 100;
    let whole = words.clone();
    div()
        .id("note")
        .role(Role::Label)
        .aria_label(words.clone())
        .max_w(dp(WIDEST))
        .line_clamp(NOTE_LINES)
        .text_ellipsis()
        .when(cut, |note| note.tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx)))
        .child(words)
        .test_support()
}

/// The name of a version in a piece.
pub fn version_name(name: impl Into<SharedString>, room: &Room) -> Div {
    sized_name(name.into(), if room.tight() { LONG_IN_TIGHT } else { LONG_NAME }, room)
}

/// The same in a piece that is smaller than the other one.
pub fn version_name_in_small(name: impl Into<SharedString>, room: &Room) -> Div {
    sized_name(name.into(), LONG_IN_SMALL, room)
}

fn sized_name(name: SharedString, longest: usize, room: &Room) -> Div {
    let (size, line) = match (name.chars().count() > longest, room.tight()) {
        (true, true) => (22.0, 30.0),
        (true, false) => (26.0, 34.0),
        (false, true) => (28.0, 36.0),
        (false, false) => (34.0, 44.0),
    };
    div().text_display(size, line).child(name)
}

/// The lines of one piece or of both, each with where its seam is, as a layer over
/// the body of the folder.
pub(super) fn beside(pieces: Vec<(usize, f32, Lines)>, room: &Room, t: &Tokens) -> Div {
    let (past, clear) = beside_seam(room);
    let cells = pieces.into_iter().flat_map(|(at, share, lines)| {
        // Of the lines between the columns, the one the seam is on.
        let seam = (share * f32::from(COLUMNS)).round() as i16 + 1;
        let (first, last) = if at == 0 { (1, seam) } else { (seam, COLUMNS + 1) };
        let (left, right) = if at == 0 { (room.text, clear) } else { (past, room.pad) };
        lines.numbered(room, t).into_iter().map(move |(row, line)| {
            let cell = div().id(("piece", at)).col_start(first).col_end(last).row_start(row);
            cell.min_w_0().pl(dp(left)).pr(dp(right)).child(line)
        })
    });
    let grid = div().grid().grid_cols(COLUMNS as u16).w_full().children(cells.collect::<Vec<_>>());
    div().absolute().inset_0().flex().flex_col().justify_center().child(grid)
}
