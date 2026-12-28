//! One version of the history: a line of facts, its action, and on demand
//! everything known about it.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Availability, BuildId, Channel, CollectionId, Confidence, DeviceId, UpdateSource, VersionInfo, basis_label,
    confidence_label, format, peer_names,
};
use udm_core::version::{Field, Resolved};

use super::VersionsTab;
use super::model::{availability_words, removal_words, switch_label};
use crate::nav::{self, Dialog};
use crate::pages::item::words;
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::{ConfirmSpec, DataBar, KeyValueList, StatusBadge, VersionTitle, confirm, menu_item, reveal_line};

/// A stable element id for a version.
pub(super) fn key(build: BuildId) -> u64 {
    let mut first = [0; 8];
    first.copy_from_slice(&build.0[..8]);
    u64::from_be_bytes(first)
}

fn field_words(field: Field) -> &'static str {
    match field {
        Field::Number => "version number",
        Field::Name => "name",
        Field::ReleaseDate => "release date",
        Field::Notes => "notes",
    }
}

/// Where a row is on its surface.
pub(super) struct Edges {
    pub first: bool,
    pub last: bool,
    /// On a separate line of development, which is drawn beside the main one.
    pub apart: bool,
}

/// Where the text of a row starts: after the button that opens it.
const TEXT_START: f32 = 40.0;

impl VersionsTab {
    pub(super) fn version_row(
        &self,
        version: &VersionInfo,
        edges: Edges,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = tokens(cx);
        let id = self.item;
        let build = version.build;
        let open = self.expanded.contains(&build);
        let title = version.title().to_string();
        let what = format!("{title}, {}", version.dates.headline());

        let toggle = Button::new("expand")
            .ghost()
            .flex_none()
            .w(dp(32.0))
            .icon(if open { Icons::ChevronDown } else { Icons::ChevronRight })
            .accessibility_label(format!("Details: {what}"))
            .tooltip(if open { "Hide details" } else { "Show details" })
            .aria_expanded(open)
            .on_click(cx.listener(move |tab, _, _, cx| tab.toggle(build, cx)));

        let switch = switch_label(version).map(|label| {
            Button::new("switch").label(label).accessibility_label(format!("{label}: {title}")).on_click(
                move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Version { item: id, build }), window, cx)
                },
            )
        });
        let kept = !version.is_current && version.kept_bytes > 0;
        let facts = MenuFacts {
            item: id,
            build,
            current: version.is_current,
            pinned: version.pinned,
            kept,
            removal: kept.then(|| {
                let title = match &version.title {
                    Some(title) => format!("Remove {title} from this PC?"),
                    None => "Remove this version from this PC?".into(),
                };
                (title.into(), removal_words(version).into())
            }),
        };
        let more = Button::new("version-more")
            .ghost()
            .flex_none()
            .w(dp(32.0))
            .icon(Icons::Ellipsis)
            .accessibility_label(format!("More actions: {title}"))
            .tooltip("More actions")
            .dropdown_menu(move |menu, _, _| version_menu(menu, &facts));
        // With little room, or large text, the button gets a line of its own
        // instead of squeezing the date away.
        let narrow = window_size(window).0 < 780.0;
        let (beside, below) = if narrow { (None, switch) } else { (switch, None) };

        // The text opens the details for the mouse, like the button before it.
        let text = div()
            .id("open")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(dp(6.0))
            .cursor_pointer()
            .on_click(cx.listener(move |tab, _, _, cx| tab.toggle(build, cx)))
            .child(VersionTitle::new(version.label()).wrap())
            .child(self.facts_line(version, cx));

        let head = div()
            .flex()
            .items_start()
            .gap(dp(8.0))
            .child(toggle)
            .child(text)
            .child(div().flex().flex_none().gap(dp(4.0)).children(beside).child(more));

        let disagreement = version.conflicts.first().map(|conflict| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(dp(12.0))
                .gap_y(dp(4.0))
                .pl(dp(TEXT_START))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(6.0))
                        .text_support()
                        .text_color(t.secondary)
                        .child(Icon::new(Icons::MessageCircleQuestionMark).size(dp(14.0)).text_color(t.secondary))
                        .child(format!("People disagree about the {}", field_words(conflict.field))),
                )
                .child(
                    Button::new("settle")
                        .label("Choose which is right…")
                        .accessibility_label(format!("Choose which is right: {title}"))
                        .on_click(move |_, window, cx| {
                            nav::open_dialog(Dialog::VersionInfo { item: id, build }, window, cx)
                        }),
                )
        });

        let reveal = (self.reveal == Some(build)).then(|| {
            let tab = cx.weak_entity();
            reveal_line(&self.list, move |cx| {
                let _ = tab.update(cx, |tab, _| tab.reveal = None);
            })
        });
        let row = div()
            .id(("version", key(build)))
            .relative()
            .role(Role::Group)
            .aria_label(format!("{what}, {}", version.status().label()))
            .flex()
            .flex_col()
            .gap(dp(8.0))
            .px(dp(12.0))
            .py(dp(12.0))
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .map(|row| if edges.last { row.rounded_b(dp(10.0)) } else { row.border_b_0() })
            .when(edges.first, |row| row.rounded_t(dp(10.0)))
            .hover(move |style| style.bg(t.row_hover()))
            .child(head)
            .children(disagreement)
            .children(below.map(|button| div().flex().pl(dp(TEXT_START)).child(button)))
            .when(open, |row| row.child(self.version_details(version, cx)))
            .children(reveal);
        // A rail at the side: this is not the line that the installed version is on.
        div()
            .when(edges.apart, |line| line.pl(dp(16.0)).border_l_2().border_color(t.control_border))
            .child(row)
            .into_any_element()
    }

    /// Badge, availability with its price, who has it, and what keeping it takes.
    fn facts_line(&self, version: &VersionInfo, cx: &App) -> Div {
        let t = tokens(cx);
        let fact = |icon: Icons, ink: Hsla, text: String| {
            div()
                .flex()
                .items_center()
                .gap(dp(6.0))
                .min_w_0()
                .text_color(ink)
                .child(Icon::new(icon).flex_none().size(dp(14.0)).text_color(ink))
                .child(div().min_w_0().child(text))
        };
        let availability = availability_words(version).map(|words| {
            let (icon, ink) = match version.availability {
                Availability::Installed => (Icons::CircleCheck, t.secondary),
                Availability::Offline => (Icons::HardDrive, t.secondary),
                Availability::NeedsDownload => (Icons::Download, t.secondary),
                Availability::Unavailable => (Icons::CloudOff, t.warning),
            };
            fact(icon, ink, words)
        });
        let people = match peer_names(&version.peers) {
            names if names.is_empty() => "Only this PC".into(),
            names => names,
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(dp(16.0))
            .gap_y(dp(4.0))
            .text_support()
            .child(StatusBadge::version(version.status()))
            .children(availability)
            .child(fact(Icons::Users, t.secondary, people))
            .when(version.kept_bytes > 0, |facts| {
                let words = format!("Keeping it uses {}", format::bytes(version.kept_bytes));
                facts.child(fact(Icons::Archive, t.secondary, words))
            })
            .when(version.pinned, |facts| facts.child(fact(Icons::Pin, t.secondary, "Always kept".into())))
    }

    /// The name of a device that contributed information.
    fn contributor(&self, device: Option<DeviceId>, cx: &App) -> String {
        let Some(device) = device else { return String::new() };
        self.friends
            .read(cx)
            .ready()
            .and_then(|friends| friends.iter().find(|friend| friend.id == device))
            .map_or_else(|| "another person".into(), |friend| friend.name.clone())
    }

    /// "1.4.2 · Officially verified, from a release record"
    fn claim<T>(&self, value: String, claim: &Resolved<T>, cx: &App) -> String {
        let mut text =
            format!("{value} · {}, {}", confidence_label(Some(claim.confidence)), words::source_words(&claim.source));
        let who = self.contributor(claim.contributor, cx);
        if !who.is_empty() {
            text.push_str(&format!(" by {who}"));
        }
        text
    }

    fn version_details(&self, version: &VersionInfo, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let id = self.item;
        let build = version.build;
        let title = version.title().to_string();
        let dates = &version.dates;
        let unknown = || "Unknown".to_string();
        let released = dates.released.as_ref().map_or_else(unknown, |r| self.claim(r.value.to_string(), r, cx));
        let mut facts = KeyValueList::new()
            .row("Notes", version.notes.as_ref().map_or_else(|| "None".to_string(), |n| n.value.clone()));
        if let Some(name) = &version.custom_name {
            facts = facts.row("Name", self.claim(name.value.clone(), name, cx));
        }
        facts = facts
            .row("Version number", version.number.as_ref().map_or_else(unknown, |n| self.claim(n.value.clone(), n, cx)))
            .row("Released", released)
            .row("Shared", dates.shared.map_or_else(|| "Not shared yet".to_string(), words::day))
            .row("First seen", words::day(dates.first_seen))
            .row("Installed", dates.installed.map_or_else(|| "Never on this PC".to_string(), words::day))
            .row("Last scanned", dates.scanned.map_or_else(|| "Never".to_string(), words::day));
        if let udm_api::Relationship::Newer(basis) | udm_api::Relationship::Older(basis) = version.relationship {
            facts = facts.row("Order known", basis_label(basis));
        }
        if let Some(channel) = version.channel {
            facts = facts.row(
                "Channel",
                match channel {
                    Channel::Stable => "Stable",
                    Channel::Development => "Development",
                    Channel::Nightly => "Nightly test builds",
                },
            );
        }
        if version.dates.released.as_ref().is_some_and(|r| r.confidence == Confidence::Estimate) {
            facts = facts.row("Note", "The release date is only an estimate. Edit it if you know better.");
        }
        facts = facts.row("Who has it", words::peers_with_presence(&version.peers)).row(
            "Size in full",
            format!("{}, {}", format::bytes(version.full_size), format::plural(version.file_count, "file", "files")),
        );

        let advanced = self.advanced.contains(&build);
        let fingerprint: String = version.build.0.iter().map(|byte| format!("{byte:02x}")).collect();
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(dp(8.0))
            .child(
                Button::new("edit-information")
                    .icon(Icons::Pencil)
                    .label("Edit version information…")
                    .accessibility_label(format!("Edit version information: {title}"))
                    .on_click(move |_, window, cx| {
                        nav::open_dialog(Dialog::VersionInfo { item: id, build }, window, cx)
                    }),
            )
            .child(
                Button::new("relate")
                    .icon(Icons::GitCompare)
                    .label("Mark how it relates…")
                    .accessibility_label(format!("Mark how it relates: {title}"))
                    .on_click(move |_, window, cx| nav::open_dialog(Dialog::Relate { item: id, build }, window, cx)),
            )
            .child(
                Button::new("advanced")
                    .ghost()
                    .icon(if advanced { Icons::ChevronUp } else { Icons::ChevronDown })
                    .label("Advanced")
                    .accessibility_label(format!("Advanced: {title}"))
                    .aria_expanded(advanced)
                    .on_click(cx.listener(move |tab, _, _, cx| tab.toggle_advanced(build, cx))),
            );
        // What switching to it would take; its price in words is in the row.
        let bar = version.download_bytes.filter(|_| !version.is_current && version.full_size > 0).map(|bytes| {
            let bar = DataBar::new("version-data").here(version.full_size.saturating_sub(bytes));
            if bytes > 0 { bar.download(bytes) } else { bar }
        });
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .ml(dp(TEXT_START))
            .pt(dp(16.0))
            .border_t_1()
            .border_color(t.border)
            .children(bar)
            .child(facts)
            .child(buttons)
            .when(advanced, |details| {
                details.child(
                    div()
                        .p(dp(12.0))
                        .rounded(dp(6.0))
                        .bg(t.muted)
                        .text_support()
                        .child(div().text_color(t.secondary).child("Content fingerprint"))
                        .child(fingerprint),
                )
            })
    }
}

/// What the menu of a version needs to know.
struct MenuFacts {
    item: CollectionId,
    build: BuildId,
    current: bool,
    pinned: bool,
    /// An earlier version whose files are here and take space.
    kept: bool,
    /// Title and text of the question before its files are removed.
    removal: Option<(SharedString, SharedString)>,
}

fn version_menu(mut menu: PopupMenu, facts: &MenuFacts) -> PopupMenu {
    let MenuFacts { item, build, current, pinned, kept, .. } = *facts;
    if current {
        menu = menu.item(
            menu_item("Share my version…")
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::Share { item }, window, cx)),
        );
    }
    // Only files that are here can be kept.
    if current || kept || pinned {
        let (label, done) = if pinned {
            ("Allow removing it", "It can be removed to free up space")
        } else {
            ("Always keep on this PC", "This version is never removed")
        };
        menu = menu.item(menu_item(label).on_click(move |_, window, cx| {
            perform(window, cx, Some(done), move |b| b.set_version_pinned(item, build, !pinned))
        }));
    }
    if let Some((title, message)) = facts.removal.clone() {
        menu = menu.item(menu_item("Remove from this PC…").on_click(move |_, window, cx| {
            let spec = ConfirmSpec {
                title: title.clone(),
                message: message.clone(),
                action: "Remove from this PC".into(),
                destructive: true,
            };
            confirm(spec, window, cx, move |window, cx| {
                // The store says when the job has freed the space.
                perform(window, cx, None, move |b| b.remove_kept_version(item, build).map(|_| ()));
            });
        }));
    }
    menu.item(
        menu_item("Edit version information…")
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::VersionInfo { item, build }, window, cx)),
    )
    .item(
        menu_item("Mark how it relates…")
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::Relate { item, build }, window, cx)),
    )
}
