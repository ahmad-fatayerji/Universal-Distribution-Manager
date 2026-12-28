//! What is installed, who has something else, the space it takes and what needs
//! attention.

mod installed;

use std::sync::Arc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, FollowMode, ItemDetail, ItemStatus, JobId, JobInfo, JobKind, UpdateSource, format};

use super::words::{self, Damage};
use super::{Detail, Packages, waiting};
use crate::nav::{self, Dialog, ItemTab, Page};
use crate::pages::actions::{NextStep, record_changes};
use crate::pages::friends::audience_names;
use crate::store::StoreEvent;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{DataBar, JobRow, Notice, Section, Segment, card};

/// The latest job of one sort, kept after it ends so that its result stays
/// readable.
type Shown = Option<(JobId, Entity<JobRow>)>;

pub struct OverviewTab {
    item: CollectionId,
    detail: Detail,
    packages: Packages,
    /// What is done with the files in the folder.
    work: Shown,
    /// What is sent to others, which goes on beside it.
    sending: Shown,
    damage: Option<Damage>,
    _subscriptions: [Subscription; 3],
}

fn is_sending(kind: JobKind) -> bool {
    matches!(kind, JobKind::Upload | JobKind::Share)
}

impl OverviewTab {
    pub fn new(item: CollectionId, detail: Detail, packages: Packages, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.observe(&detail, |_, _, cx| cx.notify()),
            cx.observe(&packages, |_, _, cx| cx.notify()),
            // Not `Job`: the rows follow their own progress.
            cx.subscribe(&store, |tab, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Jobs) {
                    tab.follow_jobs(cx);
                }
            }),
        ];
        let mut tab = Self { item, detail, packages, work: None, sending: None, damage: None, _subscriptions };
        tab.follow_jobs(cx);
        tab
    }

    fn follow_jobs(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let jobs = store.read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
        let mine = |job: &&JobInfo| job.collection == Some(self.item);
        // Previews answer in their own dialog; everything else shows here.
        let running = |sending: bool| {
            jobs.iter()
                .filter(mine)
                .find(|job| job.kind != JobKind::Preview && job.state.is_active() && is_sending(job.kind) == sending)
                .map(|job| job.id)
        };
        let (work, sending) = (running(false), running(true));
        self.damage = Damage::of(jobs.iter().filter(mine));
        Self::keep_row(&mut self.work, work, cx);
        Self::keep_row(&mut self.sending, sending, cx);
        cx.notify();
    }

    fn keep_row(shown: &mut Shown, running: Option<JobId>, cx: &mut Context<Self>) {
        match running {
            Some(id) if shown.as_ref().is_none_or(|(known, _)| *known != id) => {
                *shown = Some((id, cx.new(|cx| JobRow::new(id, cx))));
            }
            Some(_) => {}
            // Gone once it was cleared from the list of transfers.
            None => {
                let store = crate::app::store(cx);
                if shown.as_ref().is_some_and(|(known, _)| store.read(cx).job(*known).is_none()) {
                    *shown = None;
                }
            }
        }
    }

    /// What has to be decided before anything else makes sense.
    fn pressing(&self, data: &ItemDetail) -> Option<AnyElement> {
        let id = self.item;
        let status = &data.item.status;
        if *status == ItemStatus::ChangedLocally {
            let item = data.item.clone();
            let found = self.damage.as_ref().map(|damage| format!("{} ", damage.sentence())).unwrap_or_default();
            return Some(
                Notice::warning("changed", "Files changed since this version was recorded")
                    .text(format!(
                        "{found}Keep the changes by recording them as a version, or put the recorded files back. \
                         Nothing happens until you choose.",
                    ))
                    .action(
                        Button::new("record")
                            .label(NextStep::Record.label())
                            .on_click(move |_, window, cx| record_changes(&item, window, cx)),
                    )
                    .action(restore_button(id))
                    .into_any_element(),
            );
        }
        let damage = self.damage.as_ref().filter(|_| words::is_idle(status))?;
        Some(
            Notice::warning("damaged", "The last check found files that are different")
                .text(format!("{} You can put the recorded files back.", damage.sentence()))
                .action(restore_button(id))
                .into_any_element(),
        )
    }

    /// Worth knowing, but nothing waits for it.
    fn quiet_notices(&self, data: &ItemDetail, cx: &App) -> Vec<AnyElement> {
        let id = self.item;
        let mut notices = Vec::new();
        let switched_off = self.switched_off(data, cx);
        if !switched_off.is_empty() {
            let (title, text) = match switched_off.as_slice() {
                [one] => (
                    format!("{one} was switched off by an update"),
                    "It does not fit the installed version. It stays stored.",
                ),
                all => (
                    format!("{} add-ons were switched off by an update", all.len()),
                    "They do not fit the installed version. They stay stored.",
                ),
            };
            notices.push(
                Notice::info("switched-off", title)
                    .text(text)
                    .action(
                        Button::new("review-addons").label("Review").accessibility_label("Review add-ons").on_click(
                            move |_, window, cx| nav::go(Page::Item { id, tab: ItemTab::Profiles }, window, cx),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if let Some(version) = data.versions.iter().find(|v| !v.conflicts.is_empty()) {
            let build = version.build;
            notices.push(
                Notice::info("conflict", format!("People disagree about {}", version.title()))
                    .text("Different information was entered for this version. You can still install it.")
                    .action(Button::new("choose-right").label("Choose which is right…").on_click(
                        move |_, window, cx| nav::open_dialog(Dialog::VersionInfo { item: id, build }, window, cx),
                    ))
                    .into_any_element(),
            );
        }
        notices
    }

    fn switched_off(&self, data: &ItemDetail, cx: &App) -> Vec<String> {
        let Some(packages) = self.packages.read(cx).ready() else { return Vec::new() };
        data.profiles
            .iter()
            .filter(|profile| profile.is_active)
            .flat_map(|profile| &profile.packages)
            .filter(|entry| entry.switched_off_by_update)
            .filter_map(|entry| packages.iter().find(|p| p.id == entry.package))
            .map(|package| package.name.clone())
            .collect()
    }

    fn space(&self, data: &ItemDetail, cx: &App) -> Section {
        let kept: u64 = data.versions.iter().map(|v| v.kept_bytes).sum();
        let addons: u64 =
            self.packages.read(cx).ready().map_or(0, |packages| packages.iter().map(|p| p.stored_bytes).sum());
        // Nothing kept and no add-ons is not worth a "0 B" each.
        let bar = DataBar::new("item-space").part(Segment::Here, "Your files", data.item.size);
        let bar = if kept > 0 { bar.part(Segment::Kept, "Kept versions", kept) } else { bar };
        let bar = if addons > 0 { bar.other("Add-ons", addons) } else { bar };
        Section::new("Space used")
            .description(format::plural(data.item.file_count, "file", "files"))
            .child(card(cx).p(dp(16.0)).child(bar))
    }

    fn sharing(&self, data: &ItemDetail, cx: &App) -> Section {
        let t = tokens(cx);
        let id = self.item;
        let (line, help) = if words::is_still_empty(data) {
            ("Not shared".to_string(), "There is nothing to share until a version is in the folder.")
        } else if data.shared_with.is_empty() {
            ("Not shared".to_string(), "Only you have these files. Sharing lets friends receive your version.")
        } else {
            (
                format!("Shared with {}", audience_names(&data.shared_with)),
                "They can receive the versions that you share.",
            )
        };
        let follow = data.following.filter(|f| f.mode != FollowMode::Off).map(|following| {
            let who = data
                .versions
                .iter()
                .flat_map(|v| &v.peers)
                .find(|peer| peer.id == following.publisher)
                .map_or_else(|| "a friend".to_string(), |peer| peer.name.clone());
            match following.mode {
                FollowMode::Install => format!("New versions from {who} are installed automatically."),
                _ => format!("You are told when {who} shares a new version."),
            }
        });
        let support = |text: String| div().text_support().text_color(t.secondary).child(text);
        Section::new("Sharing")
            .child(
                card(cx).p(dp(16.0)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(dp(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(240.0))
                                .child(div().text_body().font_weight(FontWeight::MEDIUM).child(line))
                                .child(support(help.into()))
                                .children(follow.map(support)),
                        )
                        .child(
                            Button::new("share")
                                .label("Share…")
                                .accessibility_label("Share this folder")
                                .disabled(!words::is_idle(&data.item.status) || words::is_still_empty(data))
                                .on_click(move |_, window, cx| {
                                    nav::open_dialog(Dialog::Share { item: id }, window, cx)
                                }),
                        ),
                ),
            )
            .children(self.sending.as_ref().map(|(_, row)| row.clone()))
    }
}

fn restore_button(id: CollectionId) -> Button {
    Button::new("restore").label("Restore files…").on_click(move |_, window, cx| {
        nav::open_dialog(Dialog::Preview(UpdateSource::Restore { item: id }), window, cx)
    })
}

impl Render for OverviewTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(waiting) = waiting("overview-error", &self.detail, cx) {
            return waiting;
        }
        let Some(data) = self.detail.read(cx).ready().map(Arc::clone) else { return Empty.into_any_element() };
        let now: Vec<AnyElement> = self
            .pressing(&data)
            .into_iter()
            .chain(self.work.as_ref().map(|(_, row)| row.clone().into_any_element()))
            .collect();
        let quiet = self.quiet_notices(&data, cx);
        let group = |parts: Vec<AnyElement>| div().flex().flex_col().gap(dp(12.0)).children(parts);
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .when(!now.is_empty(), |page| page.child(group(now)))
            .child(installed::section(&data, window, cx))
            .when(!quiet.is_empty(), |page| page.child(group(quiet)))
            .child(self.space(&data, cx))
            .child(self.sharing(&data, cx))
            .into_any_element()
    }
}
