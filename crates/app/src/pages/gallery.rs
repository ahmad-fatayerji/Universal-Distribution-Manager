//! `--page gallery`: every shared component with sample content, to be reviewed
//! together and copied from. Not linked from the interface.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::*;
use udm_api::{
    Availability, BuildId, CalendarDate, DateKind, DateLabel, Failure, ItemStatus, Relationship, VersionLabel,
    VersionStatus, explain,
};

use crate::store::StoreEvent;
use crate::theme::dp;
use crate::ui::{
    ConfirmSpec, DataBar, EmptyState, ErrorNotice, FormField, IconTile, JobProgressBar, JobRow, KeyValueList, Notice,
    PageHeader, PathField, PathKind, Section, SettingRow, SkeletonRows, StatusBadge, Steps, VersionArrow, VersionTitle,
    card, confirm, main_button, page_body, rows, text_input, toast, toast_failure, toast_info, toast_warning,
};

pub struct GalleryPage {
    scroll: ScrollHandle,
    path: Entity<PathField>,
    name: Entity<InputState>,
    jobs: Vec<Entity<JobRow>>,
    _subscription: Subscription,
}

impl GalleryPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe(&store, |page, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Jobs) && page.jobs.is_empty() {
                page.fill(cx);
            }
        });
        let mut page = Self {
            scroll: ScrollHandle::new(),
            path: cx.new(|cx| PathField::new(PathKind::Folder, "Folder", window, cx)),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("For example: December Update")),
            jobs: Vec::new(),
            _subscription,
        };
        page.fill(cx);
        page
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let ids: Vec<_> = store.read(cx).jobs().ready().into_iter().flatten().map(|job| job.id).collect();
        self.jobs = ids.into_iter().map(|id| cx.new(|cx| JobRow::new(id, cx))).collect();
        cx.notify();
    }
}

fn label(title: Option<&str>, day: u8) -> VersionLabel {
    VersionLabel {
        build: BuildId([day; 32]),
        title: title.map(Into::into),
        date: DateLabel {
            kind: if title.is_some() { DateKind::Released } else { DateKind::Shared },
            date: CalendarDate::new(2026, 12, day).expect("day is between 1 and 28"),
            confidence: None,
        },
    }
}

fn no_space() -> Failure {
    explain::failure(&udm_core::Error::new(udm_core::ErrorKind::InsufficientSpace, "needs 4 GB more on D:"))
}

fn badges() -> Div {
    let offered = |relationship| ItemStatus::OtherVersionAvailable {
        version: label(None, 1),
        relationship,
        download_bytes: None,
    };
    let items = [
        ItemStatus::Ready,
        ItemStatus::Preparing,
        ItemStatus::ChangedLocally,
        ItemStatus::NeedsRecovery,
        ItemStatus::Missing,
        ItemStatus::Busy,
        offered(Relationship::Unknown),
    ];
    let versions = [
        VersionStatus::Current,
        VersionStatus::Newer,
        VersionStatus::Previous,
        VersionStatus::Different,
        VersionStatus::Unknown,
        VersionStatus::Alternative,
        VersionStatus::Same,
    ];
    let availabilities =
        [Availability::Installed, Availability::Offline, Availability::NeedsDownload, Availability::Unavailable];
    let line = || div().flex().flex_wrap().gap(dp(8.0));
    div()
        .flex()
        .flex_col()
        .gap(dp(8.0))
        .child(line().children(items.iter().map(StatusBadge::item)))
        .child(line().children(versions.map(StatusBadge::version)))
        .child(line().children(availabilities.map(StatusBadge::availability)))
}

fn feedback() -> Div {
    let question = |destructive| ConfirmSpec {
        title: if destructive { "Remove from the library?" } else { "Check the files?" }.into(),
        message: "One or two sentences that say what happens, and what does not.".into(),
        action: if destructive { "Remove" } else { "Check files" }.into(),
        destructive,
    };
    div()
        .flex()
        .flex_wrap()
        .gap(dp(8.0))
        .child(Button::new("toast").label("Toast").on_click(|_, window, cx| toast(window, cx, "Renamed")))
        .child(
            Button::new("toast-info")
                .label("News")
                .on_click(|_, window, cx| toast_info(window, cx, "Ahmad shared V1.4.2 of Project Meridian")),
        )
        .child(
            Button::new("toast-warning")
                .label("Warning")
                .on_click(|_, window, cx| toast_warning(window, cx, "Hollow Reach: 2 files are different")),
        )
        .child(
            Button::new("toast-failure")
                .label("Failure")
                .on_click(|_, window, cx| toast_failure(window, cx, &no_space())),
        )
        .children([false, true].map(|destructive| {
            Button::new(if destructive { "confirm-remove" } else { "confirm" })
                .label(if destructive { "Ask before removing" } else { "Ask" })
                .on_click(move |_, window, cx| {
                    confirm(question(destructive), window, cx, |window, cx| toast(window, cx, "Done"));
                })
        }))
}

impl Render for GalleryPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(
                PageHeader::new("Component gallery")
                    .status("Every shared component")
                    .action(main_button("primary", "Main action")),
            )
            .child(
                Section::new("Data bar")
                    .description("DataBar: what is here, what has to be downloaded")
                    .child(DataBar::new("bar").here(44_000_000_000).download(1_900_000_000))
                    .child(DataBar::new("bar-live").here(20 << 30).download(10 << 30).progress(Some(0.4)))
                    .child(DataBar::new("bar-zero").here(0).download(0))
                    .child(
                        DataBar::new("bar-disk")
                            .other("Your files", 1 << 40)
                            .other("Kept versions", 12 << 30)
                            .free("Free", 1 << 38),
                    ),
            )
            .child(Section::new("Status").description("StatusBadge").child(badges()))
            .child(
                Section::new("Versions")
                    .description("VersionArrow, VersionTitle and a list of rows")
                    .child(VersionArrow::new(label(Some("V1.4.1"), 3), label(Some("December Update"), 20)))
                    .child(rows([label(Some("V1.4.2"), 28), label(None, 8)].map(VersionTitle::new), cx)),
            )
            .child(
                Section::new("Tiles, facts and steps")
                    .description("IconTile, KeyValueList and Steps")
                    .child(
                        div()
                            .flex()
                            .gap(dp(8.0))
                            .children(
                                ["Project Meridian", "Hollow Reach", "Nebula", "Lisbon Archive"].map(IconTile::new),
                            )
                            .child(IconTile::new("studio.mkv").glyph(Icons::File)),
                    )
                    .child(KeyValueList::new().row("Size", "48 GB").row("Files", "1,204"))
                    .child(Steps::new(["Choose folder", "Name", "Done"], 1)),
            )
            .child(
                Section::new("Jobs")
                    .description("JobRow and JobProgressBar")
                    .children(self.jobs.iter().cloned())
                    .child(JobProgressBar::new("progress", Some(0.62))),
            )
            .child(
                Section::new("Form")
                    .description("FormField, PathField, text_input and SettingRow")
                    .child(FormField::new("Folder").help("Nothing is moved or copied.").child(self.path.clone()))
                    .child(
                        FormField::new("Name").error(Some("Enter a name.")).child(text_input(&self.name, "Name", cx)),
                    )
                    .child(
                        card(cx).p(dp(16.0)).child(
                            SettingRow::new("Reduce motion", Switch::new("switch").checked(true))
                                .help("Nothing slides or fades."),
                        ),
                    ),
            )
            .child(
                Section::new("Notices")
                    .description("Notice for what is worth knowing, ErrorNotice for failures")
                    .child(
                        Notice::warning("notice", "Two add-ons were switched off")
                            .text("They do not fit V1.4.2. They stay stored, and you can switch them on again.")
                            .action(Button::new("review").label("Review")),
                    )
                    .child(Notice::info("notice-info", "Sharing is off").text("Everything on this PC still works."))
                    .child(ErrorNotice::new("gallery-error", no_space()).on_retry(|_, _| {})),
            )
            .child(Section::new("Feedback").description("toast, confirm").child(feedback()))
            .child(
                Section::new("Empty and loading")
                    .description("EmptyState and SkeletonRows")
                    .child(
                        card(cx).child(
                            EmptyState::new(Icons::FolderPlus, "Nothing here yet", "One sentence, one way forward.")
                                .action(main_button("add", "Add folder")),
                        ),
                    )
                    .child(SkeletonRows::new(2)),
            );
        page_body("gallery", &self.scroll, content)
    }
}
