//! Everything known about one version, below its row. What a person wants to know
//! comes first; where it comes from and what is technical waits under *Advanced*.

use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Confidence, DeviceId, Relationship, VersionInfo, basis_label, confidence_label, format};
use udm_core::version::{Field, Resolved};

use super::VersionsTab;
use super::model::removal_words;
use crate::nav::{self, Dialog};
use crate::pages::item::words;
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, ConfirmSpec, Disclosure, KeyValueList, confirm};

fn field_words(field: Field) -> &'static str {
    match field {
        Field::Number => "version number",
        Field::Name => "name",
        Field::ReleaseDate => "release date",
        Field::Notes => "notes",
    }
}

impl VersionsTab {
    /// The name of a device that contributed information.
    fn contributor(&self, device: Option<DeviceId>, cx: &App) -> Option<String> {
        let device = device?;
        let friends = self.friends.read(cx).ready();
        let friend = friends.and_then(|friends| friends.iter().find(|friend| friend.id == device));
        Some(friend.map_or_else(|| "another person".into(), |friend| friend.name.clone()))
    }

    /// "Officially verified, from a release record by Robin"
    fn provenance<T>(&self, claim: &Resolved<T>, cx: &App) -> String {
        let text = format!("{}, {}", confidence_label(Some(claim.confidence)), words::source_words(&claim.source));
        match self.contributor(claim.contributor, cx) {
            Some(who) => format!("{text} by {who}"),
            None => text,
        }
    }

    pub(super) fn version_details(&self, version: &VersionInfo, indent: f32, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let id = self.item;
        let build = version.build;
        let title = version.title().to_string();
        let dates = &version.dates;

        // Only what is known or has happened: an empty fact is not worth a line.
        let mut facts = KeyValueList::new();
        // Otherwise the number is the title of the row.
        if let (Some(_), Some(number)) = (&version.custom_name, &version.number) {
            facts = facts.row("Version number", number.value.clone());
        }
        // The row says when it was released already. Somebody else's word is said
        // to be theirs, and a guess to be one.
        if let Some(released) = &dates.released {
            let said_by = self.contributor(released.contributor, cx).map(|who| format!(", according to {who}"));
            let guess = (released.confidence == Confidence::Estimate).then_some(", only an estimate");
            if let Some(more) = guess.map(String::from).or(said_by) {
                facts = facts.row("Released", format!("{}{more}", released.value));
            }
        }
        if let Some(shared) = dates.shared {
            facts = facts.row("Shared", words::day(shared));
        }
        if let Some(installed) = dates.installed {
            facts = facts.row("Installed", words::day(installed));
        }
        if let Some(scanned) = dates.scanned {
            facts = facts.row("Last scanned", words::day(scanned));
        }
        if let Some(order) = words::order_words(version).filter(|_| !version.is_current) {
            facts = facts.row("Order", order);
        }
        // Stable says nothing.
        if version.channel.is_some_and(|channel| channel != udm_api::Channel::Stable) {
            facts = facts.row("Early version", "Not finished yet");
        }
        if !version.peers.is_empty() {
            facts = facts.row("Who has it", words::peers_with_presence(&version.peers));
        }
        let kept = !version.is_current && version.kept_bytes > 0;
        if kept {
            facts = facts.row("Keeping it uses", format::bytes(version.kept_bytes));
        }

        let disagreement = version.conflicts.first().map(|conflict| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(dp(12.0))
                .child(div().text_body().child(format!("People disagree about the {}.", field_words(conflict.field))))
                .child(
                    Button::new("settle")
                        .caption("Choose which is right…")
                        .accessibility_label(format!("Choose which is right: {title}"))
                        .on_click(move |_, window, cx| {
                            nav::open_dialog(Dialog::VersionInfo { item: id, build }, window, cx)
                        }),
                )
        });

        let remove = kept.then(|| {
            let question: SharedString = match &version.title {
                Some(title) => format!("Remove {title} from this PC?"),
                None => "Remove this version from this PC?".into(),
            }
            .into();
            let message: SharedString = removal_words(version).into();
            Button::new("remove-kept")
                .caption("Remove from this PC…")
                .accessibility_label(format!("Remove from this PC: {title}"))
                .on_click(move |_, window, cx| {
                    let spec = ConfirmSpec {
                        title: question.clone(),
                        message: message.clone(),
                        action: "Remove from this PC".into(),
                        destructive: true,
                    };
                    confirm(spec, window, cx, move |window, cx| {
                        // The store says when the job has freed the space.
                        perform(window, cx, None, move |b| b.remove_kept_version(id, build));
                    });
                })
        });
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(dp(8.0))
            .child(
                Button::new("edit-information")
                    .caption("Edit…")
                    .accessibility_label(format!("Edit version information: {title}"))
                    .on_click(move |_, window, cx| {
                        nav::open_dialog(Dialog::VersionInfo { item: id, build }, window, cx)
                    }),
            )
            .child(
                Button::new("relate")
                    .caption("Newer or older…")
                    .accessibility_label(format!("Newer or older than another version: {title}"))
                    .on_click(move |_, window, cx| nav::open_dialog(Dialog::Relate { item: id, build }, window, cx)),
            )
            .children(remove);

        let advanced = self.advanced.contains(&build);
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(12.0))
            // In line with the names above.
            .pl(dp(indent))
            .pr(dp(16.0))
            .pt(dp(4.0))
            .pb(dp(12.0))
            .children(version.notes.as_ref().map(|notes| div().text_body().child(notes.value.clone())))
            .children(disagreement)
            .child(div().w_full().child(facts))
            .child(buttons)
            .child(
                Disclosure::new("advanced", "Advanced", advanced)
                    .accessible_name(format!("Advanced: {title}"))
                    .on_toggle(cx.listener(move |tab, _, _, cx| tab.toggle_advanced(build, cx))),
            )
            .when(advanced, |details| {
                details
                    .child(div().w_full().text_color(t.fg_muted).child(self.technical(version, cx)))
                    .children((version.is_current || kept || version.pinned).then(|| self.pin(version, cx)))
            })
    }

    /// Where the information comes from, and what identifies the version.
    fn technical(&self, version: &VersionInfo, cx: &App) -> KeyValueList {
        let mut facts = KeyValueList::new().row("First seen", words::day(version.dates.first_seen));
        if let Some(name) = &version.custom_name {
            facts = facts.row("Name", self.provenance(name, cx));
        }
        if let Some(number) = &version.number {
            facts = facts.row("Number", self.provenance(number, cx));
        }
        if let Some(released) = &version.dates.released {
            facts = facts.row("Release date", self.provenance(released, cx));
        }
        if let Relationship::Newer(basis) | Relationship::Older(basis) = version.relationship {
            let by = match version.order_from.as_deref() {
                Some(words::ME) => ", by you".into(),
                Some(who) => format!(", by {who}"),
                None => String::new(),
            };
            facts = facts.row("Order known", format!("{}{by}", basis_label(basis)));
        }
        let files = format::plural(version.file_count, "file", "files");
        let fingerprint: String = version.build.0.iter().map(|byte| format!("{byte:02x}")).collect();
        facts
            .row("Size in full", format!("{}, {files}", format::bytes(version.full_size)))
            .row("Content fingerprint", fingerprint)
    }

    /// Whether freeing up space may take the version away.
    fn pin(&self, version: &VersionInfo, cx: &mut Context<Self>) -> Div {
        let (id, build, pinned) = (self.item, version.build, version.pinned);
        let set = cx.listener(move |_, on: &bool, window, cx| {
            let on = *on;
            let done = if on { "This version is never removed" } else { "It can be removed to free up space" };
            perform(window, cx, Some(done), move |b| b.set_version_pinned(id, build, on));
        });
        div().child(
            Checkbox::new("pin")
                .label("Always keep on this PC")
                .accessibility_label(format!("Always keep on this PC: {}", version.title()))
                .checked(pinned)
                .on_change(set),
        )
    }
}
