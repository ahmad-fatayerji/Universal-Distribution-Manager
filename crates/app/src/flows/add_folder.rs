//! Add a folder or a single file: choose or drop it, and press *Add*. Nothing is
//! moved or copied; everything else can be set later in the folder's tab.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    AddFolder, Backend, CollectionId, DiscoveredGame, ErrorKind, Failure, FolderSuggestion, JobId, JobOutcome,
};

use super::choose::{Choice, ChoiceList, Chosen};
use super::parts::{muted, show_folder};
use super::pick::{Pick, pick};
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::store::{perform, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, DropZone, ErrorNotice, FormField, IconButton, advice, answer_footer, dialog_body, link, text_input,
};

enum Stage {
    Choosing,
    /// Added; the first scan is running.
    Scanning {
        item: CollectionId,
        /// The name it was added with.
        name: SharedString,
        run: Entity<JobRun>,
    },
}

pub struct AddFolderDialog {
    path: Option<PathBuf>,
    name: Entity<InputState>,
    /// What was found at `path`, once the engine has looked.
    found: Option<Result<FolderSuggestion, Failure>>,
    games: Option<Entity<ChoiceList>>,
    show_games: bool,
    stage: Stage,
    refused: Option<Failure>,
    adding: bool,
    _inspecting: Option<Task<()>>,
    _working: Option<Task<()>>,
    _picking: Option<Task<()>>,
    _looking: Task<()>,
    choose: FocusHandle,
    close: FocusHandle,
    _run_events: Option<Subscription>,
    _games: Option<Subscription>,
    _name_changed: Subscription,
}

impl AddFolderDialog {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("What to call it"));
        let _name_changed = cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let _looking = run_in(
            window,
            cx,
            |backend| backend.discover_games(),
            |dialog, found, window, cx| {
                // Without a launcher there is simply nothing to offer.
                let games = in_order(found.unwrap_or_default());
                if games.is_empty() {
                    return;
                }
                let choices = games.iter().map(|game| Choice {
                    name: game.name.clone().into(),
                    detail: Some(format!("{} · {}", game.launcher, game.path.display()).into()),
                    off: game.already_added.then_some("Already added"),
                });
                let list = cx.new(|cx| ChoiceList::new("Games found on this PC", choices.collect(), window, cx));
                dialog._games = Some(cx.subscribe_in(&list, window, move |dialog, _, chosen: &Chosen, window, cx| {
                    if let Some(game) = games.get(chosen.0) {
                        dialog.choose(game.path.clone(), window, cx);
                    }
                }));
                dialog.games = Some(list);
                cx.notify();
            },
        );
        let mut dialog = Self {
            path: None,
            name,
            found: None,
            games: None,
            show_games: false,
            stage: Stage::Choosing,
            refused: None,
            adding: false,
            _inspecting: None,
            _working: None,
            _picking: None,
            _looking,
            choose: cx.focus_handle(),
            close: cx.focus_handle(),
            _run_events: None,
            _games: None,
            _name_changed,
        };
        if let Some(path) = path {
            dialog.choose(path, window, cx);
        }
        dialog
    }

    /// Looks at what was chosen and fills in its name.
    fn choose(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.path = Some(path.clone());
        self.found = None;
        self.refused = None;
        self.show_games = false;
        self._inspecting = Some(run_in(
            window,
            cx,
            move |backend| backend.inspect_path(&path),
            |dialog, found, window, cx| {
                if let Ok(found) = &found {
                    let suggested = found.name.clone();
                    dialog.name.update(cx, |name, cx| name.set_value(suggested, window, cx));
                    if found.already_added.is_none() && !is_bare(found) {
                        dialog.name.focus_handle(cx).focus(window, cx);
                    }
                }
                dialog.found = Some(found);
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn unchoose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.path, self.found, self._inspecting) = (None, None, None);
        self.choose.focus(window, cx);
        cx.notify();
    }

    fn found(&self) -> Option<&FolderSuggestion> {
        self.found.as_ref().and_then(|found| found.as_ref().ok())
    }

    fn request(&self, cx: &App) -> Option<AddFolder> {
        let found = self.found().filter(|found| !is_bare(found) && found.already_added.is_none())?;
        let name = self.name.read(cx).value().trim().to_string();
        (!name.is_empty()).then(|| AddFolder { path: found.path.clone(), name, exclude: Vec::new() })
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding || !matches!(self.stage, Stage::Choosing) {
            return;
        }
        let Some(request) = self.request(cx) else { return };
        self.adding = true;
        self.refused = None;
        let name = SharedString::from(request.name.clone());
        self._working = Some(run_in(
            window,
            cx,
            move |backend| backend.add_folder(request),
            |dialog, added, window, cx| {
                dialog.adding = false;
                match added {
                    Ok((item, job)) => dialog.follow(item, name, job, window, cx),
                    Err(failure) => dialog.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn follow(
        &mut self,
        item: CollectionId,
        name: SharedString,
        scan: JobId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expected = Expected { retry: true, ..Expected::default() };
        let run = cx.new(|cx| JobRun::new(scan, expected, window, cx));
        self._run_events = Some(cx.subscribe_in(&run, window, |dialog, _, event: &RunEvent, window, cx| match event {
            RunEvent::State => dialog.on_scan(window, cx),
            RunEvent::Retry => dialog.scan_again(window, cx),
        }));
        self.stage = Stage::Scanning { item, name, run };
        self.close.focus(window, cx);
        cx.notify();
    }

    fn on_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Stage::Scanning { item, name, run } = &self.stage else { return };
        if matches!(run.read(cx).outcome(), Some(JobOutcome::Scanned { .. })) {
            crate::nav::report(format!("Added {name}"), window, cx);
            show_folder(*item, window, cx);
        }
        cx.notify();
    }

    fn scan_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Stage::Scanning { item, name, .. } = &self.stage else { return };
        let (item, name) = (*item, name.clone());
        self.refused = None;
        self._working = Some(run_in(
            window,
            cx,
            move |backend| backend.scan(item),
            move |dialog, started, window, cx| match started {
                Ok(job) => dialog.follow(item, name, job, window, cx),
                Err(failure) => {
                    dialog.refused = Some(failure);
                    cx.notify();
                }
            },
        ));
    }

    fn browse(&mut self, what: Pick, window: &mut Window, cx: &mut Context<Self>) {
        self._picking = Some(pick(what, None, window, cx, |dialog, path, window, cx| dialog.choose(path, window, cx)));
    }

    /// Where to drop it, or what was chosen.
    fn target(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(path) = &self.path else {
            let dialog = cx.entity();
            return DropZone::new("add-drop", "Drop a folder or a file here", move |paths, window, cx| {
                if let Some(path) = paths.into_iter().next() {
                    dialog.update(cx, |dialog, cx| dialog.choose(path, window, cx));
                }
            })
            .action(
                Button::new("add-choose-folder")
                    .caption("Choose folder")
                    .track_focus(&self.choose)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.browse(Pick::Folder, window, cx))),
            )
            .action(
                Button::new("add-choose-file")
                    .ghost()
                    .caption("Choose a file")
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.browse(Pick::AnyFile, window, cx))),
            )
            .into_any_element();
        };
        let text: SharedString = path.display().to_string().into();
        div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .child(
                div()
                    .id("add-path")
                    .role(Role::Label)
                    .aria_label(text.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_support()
                    .text_color(tokens(cx).fg_muted)
                    .child(text),
            )
            .child(
                IconButton::new("add-unchoose", gpui_kit::assets::IconName::X, "Choose something else")
                    .small()
                    .on_click({
                        let dialog = cx.entity();
                        move |_, window, cx| dialog.update(cx, |dialog, cx| dialog.unchoose(window, cx))
                    }),
            )
            .into_any_element()
    }

    /// What there is to say about the chosen thing.
    fn chosen(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let problem = |text: SharedString, cx: &App| {
            div()
                .id("add-problem")
                .role(Role::Alert)
                .aria_label(text.clone())
                .text_support()
                .text_color(tokens(cx).danger)
                .child(text)
                .into_any_element()
        };
        Some(match self.found.as_ref()? {
            Err(failure) => problem(advice(failure), cx),
            Ok(found) if found.already_added.is_some() => {
                muted("This is already in your library.", cx).into_any_element()
            }
            Ok(found) if is_bare(found) => problem("There is nothing in it.".into(), cx),
            Ok(_) => {
                let empty = self.name.read(cx).value().trim().is_empty();
                FormField::new("Name")
                    .error(empty.then_some("Give it a name"))
                    .child(text_input(&self.name, "Name"))
                    .into_any_element()
            }
        })
    }

    /// The games that launchers know of, one click away.
    fn games(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let games = self.games.clone().filter(|_| self.path.is_none())?;
        if self.show_games {
            return Some(games.into_any_element());
        }
        let dialog = cx.entity();
        let t = tokens(cx);
        let open = link("add-games", "Games found on this PC", &t, move |_, window, cx| {
            dialog.update(cx, |dialog, cx| {
                dialog.show_games = true;
                if let Some(games) = &dialog.games {
                    games.read(cx).focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            })
        });
        Some(div().flex().text_support().child(open).into_any_element())
    }
}

/// How long a scan may take to notice that it was cancelled.
const STOPPING: Duration = Duration::from_secs(10);

/// Forgets a folder whose first scan may still be running: it has the folder
/// until it has stopped. Waits for that, so not on the UI thread.
pub(crate) fn stop_adding(backend: &dyn Backend, item: CollectionId, scan: Option<JobId>) -> udm_api::Result<()> {
    if let Some(scan) = scan {
        let _ = backend.cancel_job(scan);
    }
    let until = Instant::now() + STOPPING;
    loop {
        match backend.remove_item(item) {
            Err(error) if error.kind() == ErrorKind::Busy && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            removed => return removed,
        }
    }
}

/// Those that can be added come first, each group by name.
fn in_order(mut games: Vec<DiscoveredGame>) -> Vec<DiscoveredGame> {
    games.sort_by_cached_key(|game| (game.already_added, game.name.to_lowercase()));
    games
}

/// Nothing to make a version of.
fn is_bare(found: &FolderSuggestion) -> bool {
    found.is_empty && found.already_added.is_none()
}

impl DialogView for AddFolderDialog {
    fn title(&self, _cx: &App) -> SharedString {
        match &self.stage {
            Stage::Choosing => "Add a folder".into(),
            Stage::Scanning { name, .. } => format!("Adding {name}").into(),
        }
    }

    fn holds_work(&self, _cx: &App) -> bool {
        matches!(self.stage, Stage::Choosing) && self.path.is_some()
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let refused = self.refused.clone().map(|failure| ErrorNotice::new("add-error", failure));
        match &self.stage {
            Stage::Choosing => {
                let main = match self.found().and_then(|found| found.already_added) {
                    Some(existing) => Button::new("add-open")
                        .primary()
                        .caption("Open it")
                        .on_click(move |_, window, cx| show_folder(existing, window, cx)),
                    None => {
                        let ready = self.request(cx).is_some();
                        Button::new("add-folder")
                            .primary()
                            .caption("Add")
                            .loading(self.adding)
                            .main_off(!ready || self.adding, &tokens(cx))
                            .on_click(cx.listener(|dialog, _, window, cx| dialog.add(window, cx)))
                    }
                };
                answer_footer(refused, None, [close_button("Cancel").track_focus(&self.close), main], cx)
            }
            Stage::Scanning { item, run, .. } => {
                let item = *item;
                let run = run.read(cx);
                let active = run.is_active();
                let scan = run.job().map(|job| job.id);
                let mut buttons = Vec::new();
                if !run.has_succeeded() {
                    buttons.push(Button::new("add-stop").caption("Stop adding").on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        // Forgets the item; the files were only read.
                        perform(window, cx, Some("Stopped. Nothing was changed"), move |backend| {
                            stop_adding(backend, item, scan.filter(|_| active))
                        });
                    }));
                }
                let open = Button::new("add-open-item")
                    .caption(if active { "Hide" } else { "Open folder" })
                    .track_focus(&self.close)
                    .on_click(move |_, window, cx| show_folder(item, window, cx));
                buttons.push(if active { open } else { open.primary() });
                answer_footer(refused, None, buttons, cx)
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(window, cx);
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(match self.path {
            Some(_) => self.name.focus_handle(cx),
            None => self.choose.clone(),
        })
    }
}

impl Render for AddFolderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Stage::Scanning { run, .. } = &self.stage {
            return dialog_body().child(run.clone()).into_any_element();
        }
        dialog_body()
            .id("add-body")
            // Dropping onto the filled-in dialog replaces the choice.
            .on_drop(cx.listener(|dialog, paths: &ExternalPaths, window, cx| {
                cx.stop_propagation();
                if let Some(path) = paths.paths().first() {
                    dialog.choose(path.clone(), window, cx);
                }
            }))
            .child(self.target(cx))
            .when(self.path.is_some(), |body| body.children(self.chosen(cx)))
            .children(self.games(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use udm_api::DiscoveredGame;

    use super::in_order;

    #[test]
    fn games_that_can_be_added_come_first() {
        let game = |name: &str, already_added| DiscoveredGame {
            name: name.into(),
            path: name.into(),
            launcher: "Steam".into(),
            launcher_version: None,
            already_added,
        };
        let sorted = in_order(vec![game("Alpha", true), game("tide", false), game("Ember", false)]);
        let names: Vec<_> = sorted.iter().map(|game| game.name.as_str()).collect();
        assert_eq!(names, ["Ember", "tide", "Alpha"]);
    }
}
