//! The library's rows: items, shared folders and the interrupted-update notice.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, ItemStatus, LibraryItem, TransactionId, format};

use super::LibraryPage;
use crate::nav::{self, Dialog};
use crate::pages::actions::NextStep;
use crate::pages::friends::offer_line;
use crate::theme::{CONTENT_WIDTH, TextRole as _, dp, tokens};
use crate::ui::{IconTile, StatusBadge};

/// One line of the list; the numbers are positions in the page's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    Interrupted(usize),
    Item(usize),
    SharedHeading,
    Shared(usize),
    NoMatch,
    /// Room below the last row.
    End,
}

/// What a row is about, whatever its position. The selection is kept by this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowKey {
    Interrupted(TransactionId),
    Item(CollectionId),
    Shared(CollectionId),
}

/// How much room a row has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Density {
    Columns,
    Compact,
    Stacked,
}

impl Density {
    /// From the width beside the sidebar, in design pixels.
    pub fn for_width(width: f32) -> Self {
        if width >= 860.0 {
            Self::Columns
        } else if width >= 540.0 {
            Self::Compact
        } else {
            Self::Stacked
        }
    }
}

const BUTTON_WIDTH: f32 = 148.0;

impl Row {
    /// Height in design pixels, including the room below a card.
    pub fn height(self, density: Density) -> f32 {
        match (self, density) {
            (Self::Item(_), Density::Columns) => 72.0,
            (Self::Item(_), Density::Compact) => 92.0,
            (Self::Item(_), Density::Stacked) => 108.0,
            (Self::Interrupted(_), Density::Stacked) => 136.0,
            (Self::Interrupted(_), _) => 80.0,
            (Self::SharedHeading, _) => 76.0,
            (Self::Shared(_), Density::Stacked) => 108.0,
            (Self::Shared(_), _) => 72.0,
            (Self::NoMatch, _) => 160.0,
            (Self::End, _) => 24.0,
        }
    }

    pub fn is_selectable(self) -> bool {
        matches!(self, Self::Interrupted(_) | Self::Item(_) | Self::Shared(_))
    }

    /// Rows of the same kind form one surface.
    fn joins(self, other: Option<&Self>) -> bool {
        matches!((self, other), (Self::Item(_), Some(Self::Item(_))) | (Self::Shared(_), Some(Self::Shared(_))))
    }
}

/// "320 GB · 9.0 GB to download": what the row is sorted by, then what the
/// offered version would cost.
fn size_line(item: &LibraryItem) -> String {
    let size = format::bytes(item.size);
    match (&item.status, &item.active_profile) {
        (ItemStatus::OtherVersionAvailable { download_bytes: Some(bytes), .. }, _) => {
            format!("{size} · {} to download", format::bytes(*bytes))
        }
        (_, Some(profile)) => format!("{size} · {profile}"),
        _ => size,
    }
}

fn version_line(item: &LibraryItem) -> (String, String) {
    match &item.version {
        Some(version) => (version.title().to_string(), version.date.to_string()),
        None if item.status == ItemStatus::Preparing => ("Not recorded yet".into(), "Reading its files".into()),
        // Linked to a new folder that nothing has been put into.
        None if item.file_count == 0 => ("No version yet".into(), "The folder is empty".into()),
        None => ("Not recorded yet".into(), "Its files have not been read".into()),
    }
}

/// Everything the row shows, for assistive technology.
fn describe(item: &LibraryItem) -> String {
    let (version, date) = version_line(item);
    let status = match &item.status {
        ItemStatus::OtherVersionAvailable { version, .. } => {
            format!("{}: {}", StatusBadge::item_text(&item.status), version.title())
        }
        status => StatusBadge::item_text(status).to_string(),
    };
    format!("{}, {status}, {version}, {date}, {}, {}", item.name, size_line(item), item.path.display())
}

impl LibraryPage {
    fn is_selected(&self, row: usize) -> bool {
        self.selected == row
    }

    /// Only the selected row's button is a tab stop: Tab goes from the list to
    /// that button and then on, rather than through every row.
    fn row_button(&self, row: usize, id: &'static str, label: &'static str, about: &str) -> Button {
        Button::new(id)
            .label(label)
            .accessibility_label(format!("{}: {about}", label.trim_end_matches('…')))
            .tab_stop(self.is_selected(row))
            // In columns the buttons form one; under a text they are as wide as needed.
            .when(self.density != Density::Stacked, |button| button.w(dp(BUTTON_WIDTH)))
    }

    fn action_button(&self, item: &LibraryItem, row: usize, cx: &App) -> Button {
        let quiet = tokens(cx).link;
        let action = NextStep::of(&item.status);
        let id = item.id;
        self.row_button(row, "row-action", action.label(), &item.name)
            // Where nothing needs doing, the button stays in the background.
            .when(!action.is_pressing(), |button| button.ghost().text_color(quiet))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if let Some(item) = crate::app::store(cx).read(cx).item(id).cloned() {
                    action.take(&item, window, cx);
                }
            })
    }

    fn recover_button(&self, id: TransactionId, name: &str, row: usize) -> Button {
        self.row_button(row, "recover", NextStep::Recover.label(), name).on_click(move |_, window, cx| {
            cx.stop_propagation();
            nav::open_dialog(Dialog::Recovery(id), window, cx);
        })
    }

    fn item_row(&self, at: usize, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(at) else { return div().into_any_element() };
        let t = tokens(cx);
        let id = item.id;
        let (version, date) = version_line(item);
        let badge = StatusBadge::item(&item.status);
        let name = div().text_item_name().truncate().child(item.name.clone());
        let quiet = |text: String| div().text_support().text_color(t.secondary).truncate().child(text);
        let unnamed = item.version.as_ref().is_none_or(|v| v.title.is_none());
        let action = self.action_button(item, row, cx);
        let line = div().flex().w_full().items_center().gap(dp(12.0));
        let body = match self.density {
            Density::Columns => line
                .child(IconTile::item(item))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(name)
                        // The start and the end of a path both say where something is.
                        .child(quiet(item.path.display().to_string()).text_ellipsis_middle()),
                )
                .child(
                    div()
                        .w(dp(184.0))
                        .flex_none()
                        .child(
                            div()
                                .text_body()
                                .line_height(dp(22.0))
                                .truncate()
                                .when(unnamed, |title| title.text_color(t.secondary))
                                .child(version),
                        )
                        .child(quiet(date)),
                )
                .child(
                    div()
                        .w(dp(196.0))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(dp(2.0))
                        .child(badge)
                        .child(quiet(size_line(item)).max_w_full()),
                )
                .child(action),
            Density::Compact => line
                .child(IconTile::item(item))
                .child(
                    div().flex_1().min_w_0().child(name).child(quiet(format!("{version} · {date}"))).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(8.0))
                            .pt(dp(4.0))
                            .child(badge)
                            .child(quiet(size_line(item)).min_w_0()),
                    ),
                )
                .child(action),
            Density::Stacked => line.items_start().child(IconTile::item(item)).child(
                div().flex_1().min_w_0().child(name).child(quiet(format!("{version} · {date}"))).child(
                    div().flex().items_center().justify_between().gap(dp(8.0)).pt(dp(8.0)).child(badge).child(action),
                ),
            ),
        };
        self.surface(row, cx)
            .id(("item", id.0.as_u128() as u64))
            .role(Role::ListItem)
            .aria_label(describe(item))
            .aria_position_in_set(at + 1)
            .aria_size_of_set(self.items.len())
            .when(self.is_selected(row), |frame| frame.aria_active_descendant())
            .cursor_pointer()
            .hover(move |style| style.bg(t.row_hover()))
            .on_click(cx.listener(move |page, _, window, cx| page.open_item(id, window, cx)))
            .child(body)
            .into_any_element()
    }

    /// One row of a list surface: rounded at the ends of its group, a hairline
    /// between rows, and an outline on the selected one while the list has focus.
    fn surface(&self, row: usize, cx: &App) -> Div {
        let t = tokens(cx);
        let kind = self.rows[row];
        let first = !kind.joins(row.checked_sub(1).and_then(|before| self.rows.get(before)));
        let last = !kind.joins(self.rows.get(row + 1));
        div()
            .relative()
            .size_full()
            .flex()
            .items_center()
            .px(dp(16.0))
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .map(|row| if last { row.rounded_b(dp(10.0)) } else { row.border_b_0() })
            .when(first, |row| row.rounded_t(dp(10.0)))
            .children(self.selection_ring(row, cx))
    }

    fn selection_ring(&self, row: usize, cx: &App) -> Option<Div> {
        (self.show_selection && self.is_selected(row))
            .then(|| div().absolute().inset(px(2.0)).rounded(dp(7.0)).border_2().border_color(tokens(cx).link))
    }

    fn interrupted_row(&self, at: usize, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(update) = self.interrupted.get(at) else { return div().into_any_element() };
        let t = tokens(cx);
        let title = format!("An update of {} was interrupted", update.item_name);
        let text = "Nothing is lost. Finish it, or put the previous files back.";
        let stacked = self.density == Density::Stacked;
        let button = self.recover_button(update.id, &update.item_name, row);
        let (below, beside) = if stacked { (Some(button), None) } else { (None, Some(button)) };
        div()
            .id(("interrupted", update.id.0.as_u128() as u64))
            .role(Role::ListItem)
            .aria_label(format!("{title}. {text}"))
            .when(self.is_selected(row), |frame| frame.aria_active_descendant())
            .relative()
            .size_full()
            .flex()
            .items_center()
            .px(dp(16.0))
            .bg(t.surface)
            .rounded(dp(10.0))
            .border_1()
            .border_color(t.warning)
            .children(self.selection_ring(row, cx))
            .child(
                div()
                    .flex()
                    .w_full()
                    .gap(dp(12.0))
                    .map(|body| if stacked { body.items_start() } else { body.items_center() })
                    // As wide as a tile, so that the text lines up with the rows.
                    .child(
                        div()
                            .w(dp(40.0))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .child(Icon::new(Icons::TriangleAlert).size(dp(24.0)).text_color(t.warning)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_item_name().truncate().child(title))
                            .child(div().text_support().text_color(t.secondary).line_clamp(2).child(text))
                            .children(below.map(|button| div().flex().pt(dp(8.0)).child(button))),
                    )
                    .children(beside),
            )
            .into_any_element()
    }

    fn shared_row(&self, at: usize, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(shared) = self.shared.get(at) else { return div().into_any_element() };
        let t = tokens(cx);
        let collection = shared.collection;
        let line = offer_line(shared);
        let receive = self.row_button(row, "receive", "Get this folder…", &shared.name).on_click(cx.listener(
            move |page, _, window, cx| {
                cx.stop_propagation();
                page.receive(collection, window, cx);
            },
        ));
        let text = div()
            .flex_1()
            .min_w_0()
            .child(div().text_item_name().truncate().child(shared.name.clone()))
            .child(div().text_support().text_color(t.secondary).truncate().child(line.clone()));
        let body = div().flex().w_full().gap(dp(12.0)).child(IconTile::new(shared.name.clone()));
        let body = if self.density == Density::Stacked {
            body.items_start().child(text.child(div().flex().justify_end().pt(dp(8.0)).child(receive)))
        } else {
            body.items_center().child(text).child(receive)
        };
        self.surface(row, cx)
            .id(("shared", collection.0.as_u128() as u64))
            .role(Role::ListItem)
            .aria_label(format!("{}, shared with you. {line}", shared.name))
            .when(self.is_selected(row), |frame| frame.aria_active_descendant())
            .cursor_pointer()
            .hover(move |style| style.bg(t.row_hover()))
            .on_click(cx.listener(move |page, _, window, cx| page.receive(collection, window, cx)))
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(&kind) = self.rows.get(row) else { return div().into_any_element() };
        let t = tokens(cx);
        let content = match kind {
            Row::Item(at) => self.item_row(at, row, cx),
            Row::Interrupted(at) => self.interrupted_row(at, row, cx),
            Row::Shared(at) => self.shared_row(at, row, cx),
            Row::SharedHeading => div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .pb(dp(8.0))
                .child(
                    div()
                        .id("shared-with-you")
                        .role(Role::Heading)
                        .aria_level(2)
                        .text_section_title()
                        .child("Shared with you"),
                )
                .child(
                    div()
                        .text_support()
                        .text_color(t.secondary)
                        .truncate()
                        .child("Folders that friends offer and you do not have yet."),
                )
                .into_any_element(),
            Row::NoMatch => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(dp(8.0))
                .text_body()
                .text_color(t.secondary)
                .child("Nothing in your library matches this search.")
                .child(
                    Button::new("clear-search")
                        .label("Clear search")
                        .on_click(cx.listener(|page, _, window, cx| page.clear_search(window, cx))),
                )
                .into_any_element(),
            Row::End => div().into_any_element(),
        };
        // The room below a notice belongs to it, so that lists can touch.
        let below = if matches!(kind, Row::Interrupted(_)) { 12.0 } else { 0.0 };
        div()
            .w_full()
            .h(dp(kind.height(self.density)))
            .px(dp(self.padding))
            .child(div().mx_auto().max_w(dp(CONTENT_WIDTH)).h_full().pb(dp(below)).child(content))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{Backend as _, ItemStatus, LinkTarget};

    use super::describe;
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn a_folder_without_a_version_says_why() {
        let backend = DemoBackend::manual(DemoState::Full);
        let offer = backend.shared_items().expect("offers")[0].collection;
        backend.link_shared_item(offer, LinkTarget::NewFolder("D:/Voxel new".into())).expect("linked");
        let mut item = backend.item(offer).expect("linked").item;
        assert!(describe(&item).contains("No version yet, The folder is empty"), "{}", describe(&item));
        item.file_count = 3;
        assert!(describe(&item).contains("have not been read"), "{}", describe(&item));
        item.status = ItemStatus::Preparing;
        assert!(describe(&item).contains("Reading its files"), "{}", describe(&item));
        // Taking part in it lets nobody receive from this PC.
        assert!(backend.item(offer).expect("linked").shared_with.is_empty());
    }
}
