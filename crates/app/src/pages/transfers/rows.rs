//! How the lines of the Transfers page look, apart from the active transfers,
//! which are [`super::card::TransferCard`]s.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, ErrorKind, InterruptedUpdate, JobInfo, JobKind, JobState, format};

use super::TransfersPage;
use super::model::Totals;
use super::words;
use crate::nav::{self, Dialog, ItemTab, Page};
use crate::theme::{TextRole as _, Tokens, dp, tokens, window_size};
use crate::ui::{DataBar, Segment, Tone, card, show_item};

fn row_key(prefix: &'static str, id: u128) -> ElementId {
    (prefix, id as u64).into()
}

/// The end of a card, level with its title and the line below it.
pub(super) fn lane(show: Button) -> Div {
    div().flex_none().h(dp(41.0)).flex().items_center().child(show)
}

pub(super) fn heading(title: &'static str) -> AnyElement {
    div()
        .id(title)
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(title)
        .pt(dp(16.0))
        .pb(dp(4.0))
        .text_section_title()
        .child(title)
        .into_any_element()
}

/// What all updates so far needed, against downloading everything.
pub(super) fn totals(totals: Totals, cx: &App) -> AnyElement {
    let downloaded = format::bytes(totals.downloaded);
    let text = match format::saved_percent(totals.downloaded, totals.full()) {
        Some(percent) => {
            format!("{downloaded} downloaded instead of {}, {percent}% less", format::bytes(totals.full()))
        }
        None => format!("{downloaded} downloaded"),
    };
    card(cx)
        .id("transfer-totals")
        .role(Role::Group)
        .aria_label(text.clone())
        .p(dp(16.0))
        .gap(dp(12.0))
        .child(div().text_item_name().child(text))
        .child(DataBar::new("totals-bar").part(Segment::Here, "Already on this PC", totals.saved).part(
            Segment::Download,
            "Downloaded",
            totals.downloaded,
        ))
        .test_support()
        .into_any_element()
}

pub(super) fn day(label: String, cx: &App) -> AnyElement {
    div().pt(dp(8.0)).text_badge().text_color(tokens(cx).secondary).child(label).into_any_element()
}

/// What can be done about a failed transfer: the flow it came from.
fn try_again(job: &JobInfo) -> Option<Button> {
    let JobState::Failed(failure) = &job.state else { return None };
    let folder = job.collection;
    let dialog = match job.kind {
        JobKind::InstallPatch => Some(Dialog::PatchOpen { file: None }),
        JobKind::CreatePatch => Some(Dialog::PatchCreate { item: folder, file_list: None }),
        JobKind::Share => folder.map(|item| Dialog::Share { item }),
        _ => None,
    };
    // A download is started again by choosing the version on the folder's page.
    let versions = folder.filter(|_| job.kind == JobKind::Download);
    if !failure.can_retry || (dialog.is_none() && versions.is_none()) {
        return None;
    }
    let button = Button::new(row_key("retry", job.id.0.as_u128()))
        .label("Try again")
        .accessibility_label(format!("Try again: {}", words::title(job)));
    Some(button.on_click(move |_, window, cx| match (&dialog, versions) {
        (Some(dialog), _) => nav::open_dialog(dialog.clone(), window, cx),
        (None, Some(id)) => nav::go(Page::Item { id, tab: ItemTab::Versions }, window, cx),
        (None, None) => {}
    }))
}

/// Something that waits for a decision: what happened, what to do, the buttons
/// for it, and the way to the folder.
struct Attention {
    id: ElementId,
    icon: Icons,
    tone: Tone,
    title: String,
    text: String,
    buttons: Vec<Button>,
    show: Option<Button>,
    details: Option<Div>,
}

impl Attention {
    fn draw(self, cx: &App) -> AnyElement {
        let ink = self.tone.color(&tokens(cx));
        card(cx)
            .id(self.id)
            .role(Role::Group)
            .aria_label(format!("{}. {}", self.title, self.text))
            .border_color(ink)
            .flex_row()
            .gap(dp(12.0))
            .p(dp(16.0))
            .child(
                div()
                    .flex_none()
                    .h(dp(22.0))
                    .flex()
                    .items_center()
                    .child(Icon::new(self.icon).size(dp(20.0)).text_color(ink)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(dp(12.0))
                    .child(
                        div()
                            .child(div().text_item_name().truncate().child(self.title))
                            .child(div().text_body().text_color(tokens(cx).secondary).child(self.text)),
                    )
                    .child(div().flex().flex_wrap().gap(dp(8.0)).children(self.buttons))
                    .children(self.details),
            )
            .children(self.show.map(lane))
            .into_any_element()
    }
}

pub(super) fn failed(
    job: &JobInfo,
    details: bool,
    item: Option<CollectionId>,
    cx: &mut Context<TransfersPage>,
) -> AnyElement {
    let JobState::Failed(failure) = &job.state else { return Empty.into_any_element() };
    let id = job.id;
    let key = id.0.as_u128();
    let title = words::title(job);
    let mut buttons = Vec::new();
    if failure.kind == ErrorKind::InsufficientSpace {
        buttons.push(
            Button::new(row_key("free", key))
                .label("Free up space…")
                .accessibility_label(format!("Free up space: {title}"))
                .on_click(|_, window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx)),
        );
    }
    buttons.extend(try_again(job));
    let (toggle, chevron) = if details { ("Hide details", Icons::ChevronUp) } else { ("Details", Icons::ChevronDown) };
    buttons.push(
        Button::new(row_key("details", key))
            .label(toggle)
            .icon(chevron)
            .accessibility_label(format!("{toggle}: {title}"))
            .on_click(cx.listener(move |page, _, _, cx| page.toggle_details(id, cx))),
    );
    let details = details
        .then(|| div().p(dp(12.0)).rounded(dp(6.0)).bg(tokens(cx).muted).text_support().child(failure.detail.clone()));
    Attention {
        id: row_key("failed", key),
        icon: Icons::CircleAlert,
        tone: Tone::Danger,
        text: words::ending(job),
        title,
        buttons,
        show: item.map(|item| show_item(row_key("show", key), item, ItemTab::Overview, &job.subject)),
        details,
    }
    .draw(cx)
}

pub(super) fn interrupted(update: &InterruptedUpdate, item: Option<CollectionId>, cx: &App) -> AnyElement {
    let id = update.id;
    let key = id.0.as_u128();
    let name = &update.item_name;
    let decide = Button::new(row_key("decide", key))
        .label("Resume or restore…")
        .accessibility_label(format!("Resume or restore: {name}"))
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Recovery(id), window, cx));
    Attention {
        id: row_key("interrupted", key),
        icon: Icons::TriangleAlert,
        tone: Tone::Warning,
        title: format!("An update of {name} was interrupted"),
        text: "Nothing is lost. Finish it, or put the previous files back.".into(),
        buttons: vec![decide],
        show: item.map(|item| show_item(row_key("show", key), item, ItemTab::Overview, name)),
        details: None,
    }
    .draw(cx)
}

/// What was needed of the whole, as a small data bar with its words.
fn saving(needed: u64, full: u64, t: &Tokens) -> Option<Div> {
    let percent = format::saved_percent(needed, full)?;
    let share = (needed as f64 / full as f64) as f32;
    let bar = div()
        .flex()
        .w(dp(88.0))
        .h(dp(6.0))
        .gap(px(2.0))
        .child(div().flex_1().h_full().rounded_l_full().bg(t.bar_here))
        .child(div().h_full().w(relative(share)).min_w(dp(4.0)).rounded_r_full().bg(t.bar_download));
    let words = div().w(dp(64.0)).text_right().text_badge().tabular().child(format!("{percent}% less"));
    Some(div().flex().flex_none().items_center().gap(dp(8.0)).child(bar).child(words))
}

/// A finished job as part of its day's card. The whole row leads to its folder;
/// the arrow keys go from row to row.
pub(super) fn done(
    job: &JobInfo,
    (first, last): (bool, bool),
    item: Option<CollectionId>,
    focus: &FocusHandle,
    window: &Window,
    cx: &mut Context<TransfersPage>,
) -> AnyElement {
    let t = tokens(cx);
    let title = words::title(job);
    let ending = words::ending(job);
    let (icon, tone) = match job.state {
        JobState::Cancelled => (Icons::Ban, Tone::Neutral),
        _ => (Icons::CircleCheck, Tone::Success),
    };
    // Where it is narrow the words below the title have to do.
    let saving = words::saving(job)
        .filter(|_| window_size(window).0 >= 800.0)
        .and_then(|(needed, full)| saving(needed, full, &t));
    let ring = BoxShadow::new(px(0.0), px(0.0), t.link).spread_radius(px(2.0)).inset();
    BaseButton::new(row_key("done", job.id.0.as_u128()))
        .track_focus(focus)
        .accessibility_label(format!("{title}. {ending}"))
        .when_none(&item, |row| row.role(Role::ListItem))
        .when_some(item, |row, id| {
            row.cursor_pointer()
                .hover(move |style| style.bg(t.row_hover()))
                .on_click(move |_, window, cx| nav::go(Page::Item { id, tab: ItemTab::Overview }, window, cx))
        })
        .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
            let step = match event.keystroke.key.as_str() {
                "up" => -1,
                "down" => 1,
                _ => return,
            };
            page.step(step, window, cx);
            cx.stop_propagation();
        }))
        .focus_visible(move |style| style.shadow(vec![ring]))
        .w_full()
        .gap(dp(12.0))
        .px(dp(16.0))
        .py(dp(12.0))
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .when(!last, |row| row.border_b_0())
        .when(first, |row| row.rounded_t(dp(10.0)))
        .when(last, |row| row.rounded_b(dp(10.0)))
        .child(Icon::new(icon).flex_none().size(dp(20.0)).text_color(tone.color(&t)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_item_name().truncate().child(title))
                .child(div().text_support().text_color(t.secondary).truncate().child(ending)),
        )
        .children(saving)
        // Below the arrows of the cards. Where there is no folder to go to the
        // room stays, so that the savings stand in a column.
        .child(
            div()
                .flex_none()
                .w(dp(32.0))
                .flex()
                .justify_center()
                .children(item.map(|_| Icon::new(Icons::ChevronRight).size(dp(16.0)).text_color(t.secondary))),
        )
        .into_any_element()
}
