//! The installed version, and beside it, with the same weight, what somebody
//! else offers.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Availability, CollectionId, ItemDetail, ItemStatus, Relationship, UpdateSource, VersionInfo, format, peer_names,
};

use crate::nav::{self, Dialog, ItemTab, Page};
use crate::pages::item::words;
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::{DataBar, Section, StatusBadge, VersionTitle, card};

pub(super) fn section(data: &ItemDetail, window: &Window, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let Some(mine) = data.versions.iter().find(|v| v.is_current) else {
        let empty = words::is_still_empty(data);
        let text = if empty {
            "The folder is empty. Receive a version to fill it."
        } else {
            "Not recorded yet. It appears once the files are read."
        };
        let id = data.item.id;
        let versions = (empty && !data.versions.is_empty()).then(|| {
            div().flex().child(
                Button::new("see-versions")
                    .label("See versions")
                    .on_click(move |_, window, cx| nav::go(Page::Item { id, tab: ItemTab::Versions }, window, cx)),
            )
        });
        return Section::new("Installed version")
            .child(
                card(cx)
                    .p(dp(16.0))
                    .gap(dp(12.0))
                    .child(div().text_body().text_color(t.secondary).child(text))
                    .children(versions),
            )
            .into_any_element();
    };
    if let ItemStatus::OtherVersionAvailable { version, relationship, .. } = &data.item.status
        && let Some(theirs) = data.versions.iter().find(|v| v.build == version.build)
    {
        return comparison(data, mine, theirs, *relationship, window, cx).into_any_element();
    }
    Section::new("Installed version")
        .child(
            card(cx)
                .p(dp(16.0))
                .gap(dp(12.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap(dp(12.0))
                        .child(div().flex_1().min_w(dp(200.0)).child(VersionTitle::new(mine.label()).wrap()))
                        .child(StatusBadge::version(mine.status())),
                )
                .child(fact(Icons::Users, words::who_else_has_it(&mine.peers), t.secondary))
                .child(footer(data).border_t_1().border_color(t.border).pt(dp(12.0)).text_color(t.secondary)),
        )
        .into_any_element()
}

fn fact(icon: Icons, text: String, ink: Hsla) -> Div {
    div()
        .flex()
        .gap(dp(8.0))
        .text_support()
        .text_color(ink)
        .child(
            div().flex().flex_none().items_center().h(dp(19.0)).child(Icon::new(icon).size(dp(16.0)).text_color(ink)),
        )
        .child(div().flex_1().min_w_0().child(text))
}

/// "Ahmad has", "Ahmad and Alex have"
fn who_has(version: &VersionInfo) -> Option<String> {
    let verb = if version.peers.len() == 1 { "has" } else { "have" };
    (!version.peers.is_empty()).then(|| format!("{} {verb}", peer_names(&version.peers)))
}

fn heading(theirs: &VersionInfo, relationship: Relationship) -> String {
    let (what, alone) = match relationship {
        Relationship::Newer(_) => ("a newer version", "A newer version is available"),
        Relationship::Older(_) => ("an earlier version", "An earlier version is available"),
        _ => ("a different version", "A different version is available"),
    };
    who_has(theirs).map_or_else(|| alone.to_string(), |who| format!("{who} {what}"))
}

/// Both sides of "somebody has something different", with equal weight.
fn comparison(
    data: &ItemDetail,
    mine: &VersionInfo,
    theirs: &VersionInfo,
    relationship: Relationship,
    window: &Window,
    cx: &App,
) -> Section {
    let t = tokens(cx);
    let (id, build) = (data.item.id, theirs.build);
    let side = |caption: &'static str, version: &VersionInfo, about: AnyElement, button: Button| {
        card(cx)
            .flex_1()
            .min_w_0()
            .gap(dp(12.0))
            .p(dp(16.0))
            .child(
                div()
                    .child(div().text_badge().text_color(t.secondary).pb(dp(2.0)).child(caption))
                    .child(VersionTitle::new(version.label()).wrap()),
            )
            // Pushes both buttons to the same line.
            .child(div().flex_1().child(about))
            .child(button.w_full().h(dp(36.0)))
    };
    let share = Button::new("share-mine")
        .icon(Icons::Upload)
        .label("Share my version")
        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Share { item: id }, window, cx));
    let (label, icon) = match relationship {
        Relationship::Older(_) => ("Go back to this version", Icons::RotateCcwClock),
        _ => ("Receive this version", Icons::Download),
    };
    let receive = Button::new("receive-theirs").icon(icon).label(label).on_click(move |_, window, cx| {
        nav::open_dialog(Dialog::Preview(UpdateSource::Version { item: id, build }), window, cx)
    });
    let also = fact(Icons::Users, words::who_else_has_it(&mine.peers), t.secondary).into_any_element();
    let narrow = window_size(window).0 < 760.0;
    Section::new(heading(theirs, relationship))
        .description("Nothing changes until you choose.")
        .child(
            div()
                .flex()
                .gap(dp(12.0))
                .map(|sides| if narrow { sides.flex_col() } else { sides.items_stretch() })
                .child(side("On this PC", mine, also, share))
                .child(side("On offer", theirs, cost(theirs, cx), receive)),
        )
        .child(footer(data).text_color(t.secondary))
}

/// What receiving the version would take.
fn cost(version: &VersionInfo, cx: &App) -> AnyElement {
    let t = tokens(cx);
    if version.availability == Availability::Unavailable {
        let text = "Nobody who has all of it can be reached right now.";
        return fact(Icons::CloudOff, text.into(), t.warning).into_any_element();
    }
    match version.download_bytes {
        Some(bytes) if version.full_size > 0 => {
            // Moving and unpacking can make a download larger than the version.
            let bar = DataBar::new("offer-data").here(version.full_size.saturating_sub(bytes));
            if bytes > 0 { bar.download(bytes) } else { bar }.into_any_element()
        }
        _ => {
            let text =
                format!("{} in full. How much has to be downloaded is shown first.", format::bytes(version.full_size));
            fact(Icons::Download, text, t.secondary).into_any_element()
        }
    }
}

/// The way to all versions, and whether the files are still as recorded.
fn footer(data: &ItemDetail) -> Div {
    let id: CollectionId = data.item.id;
    let checked =
        data.last_checked.map_or_else(|| "Never checked".into(), |at| format!("Last checked {}", words::day(at)));
    let all = (data.versions.len() > 1).then(|| {
        Button::new("see-all")
            .icon(Icons::RotateCcwClock)
            .ghost()
            .label(format!("See all {} versions", data.versions.len()))
            .on_click(move |_, window, cx| nav::go(Page::Item { id, tab: ItemTab::Versions }, window, cx))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(dp(12.0))
        .gap_y(dp(4.0))
        .children(all.map(|button| button.ml(dp(-12.0))))
        .child(div().flex_1())
        .child(div().text_support().child(checked))
        .child(
            Button::new("check")
                .icon(Icons::ShieldCheck)
                .label("Check files")
                .disabled(!words::is_idle(&data.item.status))
                .tooltip("Reads every file and compares it with this version")
                .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.check_files(id))),
        )
}
