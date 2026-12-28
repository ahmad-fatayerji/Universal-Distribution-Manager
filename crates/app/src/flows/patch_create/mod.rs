//! Making a patch file for somebody to install offline, in three steps: the new
//! version, what they have now, and where to save it.

mod view;

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use gpui_kit::component::{Disableable as _, IndexPath};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    BuildId, CollectionId, CreatePatch, Failure, FolderSuggestion, ItemStatus, JobOutcome, PatchBase, PatchSummary,
    Preset, VersionInfo,
};

use super::parts::{Choice, Choices, library_choices, nothing_there};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::store::{StoreEvent, run_in};
use crate::theme::dp;
use crate::ui::{ErrorNotice, PathChanged, PathField, PathKind, Steps, answer_footer, dialog_body, hint};

const STEPS: [&str; 3] = ["New version", "Their version", "Patch file"];

/// What the old version is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Base {
    Folder,
    FileList,
    Known,
}

impl Base {
    const ALL: [Self; 3] = [Self::Known, Self::Folder, Self::FileList];
}

enum Stage {
    Asking(usize),
    Creating(Entity<JobRun>),
}

pub struct PatchCreateDialog {
    stage: Stage,
    new_folder: Entity<PathField>,
    base: Base,
    old_folder: Entity<PathField>,
    file_list: Entity<PathField>,
    items: Choices<CollectionId>,
    versions: Choices<BuildId>,
    /// The item whose versions are offered.
    item: Option<CollectionId>,
    version: Option<BuildId>,
    /// Every version of `item`, of which only some can be the old one.
    known: Vec<VersionInfo>,
    /// Why there is no version to choose.
    no_choice: Option<&'static str>,
    version_failure: Option<Failure>,
    label: Entity<InputState>,
    notes: Entity<TextareaState>,
    /// The name last suggested, so that one the user typed is left alone.
    suggested: String,
    preset: Preset,
    show_preset: bool,
    output: Entity<PathField>,
    /// A folder that turned out not to be there.
    not_there: Option<PathBuf>,
    /// A file list was handed to the dialog: what the other person has is known.
    answered: bool,
    refused: Option<Failure>,
    /// The job asked for, while it is starting.
    request: Option<JobRequest>,
    _loading: Option<Task<()>>,
    _checking: Option<Task<()>>,
    _starting: Option<Task<()>>,
    next: FocusHandle,
    _run_events: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

/// "V1.4.1 · Released: December 12, 2026 · installed now"
fn version_title(version: &VersionInfo) -> SharedString {
    let current = if version.is_current { " · installed now" } else { "" };
    format!("{} · {}{current}", version.title(), version.dates.headline()).into()
}

/// The versions somebody can have who needs a patch to the new folder: all but
/// the one that this folder holds.
fn older_choices(known: &[VersionInfo], is_own_folder: bool) -> Vec<&VersionInfo> {
    known.iter().filter(|version| !(is_own_folder && version.is_current)).collect()
}

/// A name for the patch file that every file system takes.
fn file_name(name: &str, version: Option<&str>) -> String {
    let text = format!("{name} {}", version.unwrap_or("update"));
    let clean: String =
        text.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).take(120).collect();
    format!("{}.udmpatch", clean.trim())
}

impl PatchCreateDialog {
    pub fn new(
        item: Option<CollectionId>,
        file_list: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = |window: &mut Window, cx: &mut Context<Self>, name: &'static str| {
            cx.new(|cx| PathField::new(PathKind::Folder, name, window, cx))
        };
        let new_folder = folder(window, cx, "Folder with the new version");
        let old_folder = folder(window, cx, "Folder with the old version");
        let list = cx.new(|cx| {
            PathField::new(PathKind::OpenFile("File list", &["udmlist"]), "File list of the old version", window, cx)
        });
        let output = cx.new(|cx| {
            PathField::new(
                PathKind::SaveFile("Patch", &["udmpatch"], "update.udmpatch".into()),
                "Save the patch as",
                window,
                cx,
            )
        });
        let items: Choices<CollectionId> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true));
        let versions: Choices<BuildId> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let label = cx.new(|cx| InputState::new(window, cx).placeholder("For example V1.4.2"));
        let notes = cx.new(|cx| TextareaState::new(window, cx).placeholder("What changed").auto_grow(2, 4));

        let store = crate::app::store(cx);
        let mut subscriptions = vec![
            cx.subscribe_in(&store, window, |dialog, _, event: &StoreEvent, window, cx| {
                if matches!(event, StoreEvent::Library) {
                    dialog.fill_items(window, cx);
                }
            }),
            cx.subscribe_in(&items, window, |dialog, _, event: &SelectEvent<_>, window, cx| {
                let SelectEvent::Confirm(chosen) = event;
                dialog.choose_item(*chosen, window, cx);
            }),
            cx.subscribe(&versions, |dialog, _, event: &SelectEvent<_>, cx| {
                let SelectEvent::Confirm(chosen) = event;
                dialog.version = *chosen;
                cx.notify();
            }),
        ];
        for field in [&new_folder, &old_folder, &list, &output] {
            subscriptions.push(cx.subscribe(field, |dialog, _, _: &PathChanged, cx| {
                // What was found out about the path before no longer holds.
                dialog._checking = None;
                dialog.not_there = None;
                cx.notify();
            }));
        }
        subscriptions.push(cx.subscribe(&label, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));
        let answered = file_list.is_some();
        if let Some(path) = &file_list {
            list.update(cx, |field, cx| field.set_path(path, window, cx));
        }
        let mut dialog = Self {
            stage: Stage::Asking(0),
            new_folder,
            base: match (answered, item.is_some()) {
                (true, _) => Base::FileList,
                (false, true) => Base::Known,
                (false, false) => Base::Folder,
            },
            old_folder,
            file_list: list,
            items,
            versions,
            item: None,
            version: None,
            known: Vec::new(),
            no_choice: None,
            version_failure: None,
            label,
            notes,
            suggested: String::new(),
            preset: Preset::default(),
            show_preset: false,
            output,
            not_there: None,
            answered,
            refused: None,
            request: None,
            _loading: None,
            _checking: None,
            _starting: None,
            next: cx.focus_handle(),
            _run_events: None,
            _subscriptions: subscriptions,
        };
        dialog.item = item;
        dialog.fill_items(window, cx);
        if let Some(item) = item {
            dialog.choose_item(Some(item), window, cx);
        }
        dialog
    }

    /// The library as choices; the item given to the dialog is filled in as soon
    /// as the library is there.
    fn fill_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choices) = library_choices(cx) else { return };
        let chosen = self.item;
        self.items.update(cx, |items, cx| {
            items.set_items(SearchableVec::new(choices), window, cx);
            if let Some(chosen) = chosen {
                items.set_selected_value(&chosen, window, cx);
            }
        });
        if self.new_folder.read(cx).path(cx).is_none()
            && let Some(path) = chosen.and_then(|id| Some(crate::app::store(cx).read(cx).item(id)?.path.clone()))
        {
            self.new_folder.update(cx, |field, cx| field.set_path(&path, window, cx));
        }
        cx.notify();
    }

    fn choose_item(&mut self, item: Option<CollectionId>, window: &mut Window, cx: &mut Context<Self>) {
        self.item = item;
        self.version = None;
        self.known.clear();
        self.version_failure = None;
        let Some(item) = item else { return };
        self._loading = Some(run_in(
            window,
            cx,
            move |backend| backend.versions(item),
            |dialog, versions, window, cx| {
                match versions {
                    Ok(versions) => {
                        dialog.known = versions;
                        dialog.fill_versions(window, cx);
                    }
                    Err(failure) => dialog.version_failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn fill_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_folder = self.new_folder.read(cx).path(cx);
        let item = self.item.and_then(|id| crate::app::store(cx).read(cx).item(id));
        let is_own_folder = item.is_some_and(|item| Some(&item.path) == new_folder.as_ref());
        let offered = older_choices(&self.known, is_own_folder);
        // Somebody who needs a patch usually has the version before.
        let chosen = offered
            .iter()
            .position(|version| Some(version.build) == self.version)
            .or_else(|| offered.iter().position(|version| !version.is_current && version.kept_bytes > 0));
        self.version = chosen.map(|at| offered[at].build);
        self.no_choice = (offered.is_empty() && !self.known.is_empty())
            .then_some("No other version of this folder is known here. Use a folder or a file list instead.");
        let choices: Vec<_> =
            offered.iter().map(|version| Choice { value: version.build, title: version_title(version) }).collect();
        self.versions.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(choices), window, cx);
            state.set_selected_index(chosen.map(IndexPath::new), window, cx);
        });
    }

    fn base_choice(&self, cx: &App) -> Option<PatchBase> {
        Some(match self.base {
            Base::Folder => PatchBase::OldFolder(self.old_folder.read(cx).path(cx)?),
            Base::FileList => PatchBase::FileList(self.file_list.read(cx).path(cx)?),
            Base::Known => PatchBase::KnownVersion { item: self.item?, build: self.version? },
        })
    }

    /// Why the step cannot be left yet.
    fn missing(&self, step: usize, cx: &App) -> Option<&'static str> {
        match step {
            0 => self.new_folder.read(cx).path(cx).is_none().then_some("Choose the new version's folder"),
            1 => match (self.base_choice(cx), self.base) {
                (Some(PatchBase::OldFolder(old)), _) if Some(&old) == self.new_folder.read(cx).path(cx).as_ref() => {
                    Some("That is the new version's folder")
                }
                (Some(_), _) => None,
                (None, Base::Folder) => Some("Choose the old version's folder"),
                (None, Base::FileList) => Some("Choose the file list"),
                (None, Base::Known) => Some("Choose an item and a version"),
            },
            _ => self.output.read(cx).path(cx).is_none().then_some("Choose where to save the patch"),
        }
    }

    fn patch(&self, cx: &App) -> Option<CreatePatch> {
        if (0..STEPS.len()).any(|step| self.missing(step, cx).is_some()) {
            return None;
        }
        let label = self.label.read(cx).value().trim().to_string();
        Some(CreatePatch {
            new_folder: self.new_folder.read(cx).path(cx)?,
            base: self.base_choice(cx)?,
            output: with_extension(&self.output.read(cx).path(cx)?),
            preset: self.preset,
            label: (!label.is_empty()).then_some(label),
            notes: self.notes.read(cx).value().trim().to_string(),
        })
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Stage::Asking(step) = self.stage else { return };
        if self.missing(step, cx).is_some() || self._checking.is_some() {
            return;
        }
        let folder = match (step, self.base) {
            (0, _) => self.new_folder.read(cx).path(cx),
            (1, Base::Folder) => self.old_folder.read(cx).path(cx),
            _ => None,
        };
        match folder {
            Some(folder) => self.check(step, folder, window, cx),
            None if step + 1 < STEPS.len() => self.go_to(step + 1, window, cx),
            None => self.create(window, cx),
        }
    }

    /// Looks whether the folder is there before the next step, rather than after
    /// everything was filled in.
    fn check(&mut self, step: usize, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.refused = None;
        self.not_there = None;
        let asked = folder.clone();
        self._checking = Some(run_in(
            window,
            cx,
            move |backend| backend.inspect_path(&asked),
            move |dialog, found, window, cx| {
                dialog._checking = None;
                match found {
                    Ok(found) => {
                        if step == 0 {
                            dialog.suggest(&found, window, cx);
                        }
                        dialog.go_to(step + 1, window, cx);
                    }
                    Err(failure) if nothing_there(&failure).is_some() => dialog.not_there = Some(folder),
                    Err(failure) => dialog.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Names the version and the file after what the new folder is known to be.
    fn suggest(&mut self, found: &FolderSuggestion, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let item = found.already_added.and_then(|id| store.read(cx).item(id));
        // Files that were changed since are not the version that was recorded.
        let version = item
            .filter(|item| item.status != ItemStatus::ChangedLocally)
            .and_then(|item| item.version.as_ref()?.title.clone());
        let name = file_name(item.map_or(&found.name, |item| &item.name), version.as_deref());
        self.output.update(cx, |output, _| output.suggest_name(name));
        let version = version.unwrap_or_default();
        if self.label.read(cx).value().as_ref() == self.suggested {
            self.suggested = version.clone();
            self.label.update(cx, |label, cx| label.set_value(version, window, cx));
        }
    }

    fn go_to(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Asking(step);
        self.refused = None;
        self._checking = None;
        if step == 1 {
            self.fill_versions(window, cx);
        }
        // To the first thing to fill in, or on to the next step.
        let field = match (step, self.base) {
            _ if self.missing(step, cx).is_none() => self.next.clone(),
            (0, _) => self.new_folder.read(cx).focus_handle(cx),
            (1, Base::Folder) => self.old_folder.read(cx).focus_handle(cx),
            (1, Base::FileList) => self.file_list.read(cx).focus_handle(cx),
            (1, Base::Known) => self.items.focus_handle(cx),
            _ => self.label.focus_handle(cx),
        };
        field.focus(window, cx);
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let Some(patch) = self.patch(cx) else { return };
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.refused = None;
        self._starting = Some(run_in(
            window,
            cx,
            move |backend| backend.create_patch(patch).map(|job| ticket.started(backend, job)),
            |dialog, started, window, cx| {
                let request = dialog.request.take();
                match started {
                    Ok(job) => {
                        if let Some(request) = request {
                            request.settle();
                        }
                        let expected = Expected { retry: true, ..Expected::default() };
                        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
                        dialog._run_events = Some(cx.subscribe_in(
                            &run,
                            window,
                            |dialog, _, event: &RunEvent, window, cx| match event {
                                RunEvent::State => cx.notify(),
                                RunEvent::Retry => {
                                    dialog.stage = Stage::Asking(STEPS.len() - 1);
                                    dialog.create(window, cx);
                                }
                            },
                        ));
                        dialog.stage = Stage::Creating(run);
                        dialog.next.focus(window, cx);
                    }
                    Err(failure) => dialog.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn summary(&self, cx: &App) -> Option<PatchSummary> {
        let Stage::Creating(run) = &self.stage else { return None };
        match run.read(cx).outcome()? {
            JobOutcome::PatchCreated(summary) => Some(summary.clone()),
            _ => None,
        }
    }
}

/// Adds `.udmpatch` to a name typed without it, so that opening it works.
fn with_extension(path: &Path) -> PathBuf {
    match path.extension() {
        Some(extension) if extension.eq_ignore_ascii_case("udmpatch") => path.to_path_buf(),
        _ => {
            let mut name = path.as_os_str().to_owned();
            name.push(".udmpatch");
            name.into()
        }
    }
}

impl DialogView for PatchCreateDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Create patch".into()
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let refused = self.refused.clone().map(|failure| ErrorNotice::new("patch-create-error", failure));
        match &self.stage {
            Stage::Asking(step) => {
                let step = *step;
                let last = step + 1 == STEPS.len();
                let reason = self.missing(step, cx);
                let busy = self.request.is_some() || self._checking.is_some();
                let next = Button::new("patch-next")
                    .primary()
                    .label(if last { "Create patch" } else { "Next" })
                    .track_focus(&self.next)
                    .loading(busy)
                    .disabled(reason.is_some() || busy)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.advance(window, cx)));
                let mut buttons = vec![close_button("Cancel")];
                if step > 0 {
                    buttons.push(
                        Button::new("patch-back")
                            .label("Back")
                            .on_click(cx.listener(move |dialog, _, window, cx| dialog.go_to(step - 1, window, cx))),
                    );
                }
                buttons.push(next);
                answer_footer(refused, reason, buttons, cx)
            }
            Stage::Creating(run) => {
                let run = run.read(cx);
                let active = run.is_active();
                let mut buttons = run.controls();
                let close = close_button(run.leave_label()).track_focus(&self.next);
                buttons.push(if active { close } else { close.primary() });
                answer_footer(None, None, buttons, cx)
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.advance(window, cx);
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.new_folder.read(cx).focus_handle(cx))
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for PatchCreateDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.stage {
            Stage::Asking(step) => {
                let step = *step;
                let body = match step {
                    0 => self.new_version(cx),
                    1 => self.their_version(cx),
                    _ => self.file_step(cx),
                };
                dialog_body()
                    .gap_0()
                    .child(Steps::new(STEPS, step))
                    .child(body)
                    .when(step + 1 == STEPS.len(), |column| {
                        column.child(div().pt(dp(16.0)).child(hint("Nothing in your folders is changed.", cx)))
                    })
                    .into_any_element()
            }
            Stage::Creating(run) => match self.summary(cx) {
                Some(summary) => self.result(&summary, cx).into_any_element(),
                None => dialog_body().child(run.clone()).into_any_element(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use udm_api::Backend as _;

    use super::{file_name, older_choices, with_extension};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn a_patch_is_always_saved_as_a_patch() {
        assert_eq!(with_extension(Path::new("D:/x/update")), Path::new("D:/x/update.udmpatch"));
        assert_eq!(with_extension(Path::new("D:/x/v1.4")), Path::new("D:/x/v1.4.udmpatch"));
        assert_eq!(with_extension(Path::new("D:/x/a.UDMPATCH")), Path::new("D:/x/a.UDMPATCH"));
    }

    #[test]
    fn a_suggested_file_name_can_be_saved() {
        assert_eq!(file_name("Project Meridian", Some("V1.4.2")), "Project Meridian V1.4.2.udmpatch");
        assert_eq!(file_name("Tide: Water?", None), "Tide- Water- update.udmpatch");
        assert!(file_name(&"x".repeat(500), None).len() < 200);
    }

    #[test]
    fn a_patch_never_starts_from_the_version_it_leads_to() {
        let backend = DemoBackend::manual(DemoState::Full);
        let item = backend.library().expect("sample library")[0].id;
        let known = backend.versions(item).expect("sample versions");
        assert!(known.iter().any(|version| version.is_current));
        assert!(older_choices(&known, true).iter().all(|version| !version.is_current));
        assert_eq!(older_choices(&known, false).len(), known.len());
    }
}
