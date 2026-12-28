//! Add a folder or a single file: choose it, name it, and watch the first scan.
//! Nothing is moved or copied.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{AddFolder, CollectionId, Failure, FolderSuggestion, JobId, JobOutcome};

use super::games::{GameChosen, GameList};
use super::parts::{self, Typing, nothing_there, say, show_item};
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::store::{perform, run_in};
use crate::theme::{dp, tokens};
use crate::ui::{
    ErrorNotice, FormField, Notice, PathChanged, PathField, PathKind, answer_footer, dialog_body, dialog_part, hint,
    text_input,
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
    field: Entity<PathField>,
    name: Entity<InputState>,
    /// The name last suggested, so that a name the user typed is left alone.
    suggested: String,
    name_edited: bool,
    /// The path asked about and what was found there.
    inspected: Option<(PathBuf, Result<FolderSuggestion, Failure>)>,
    /// Patterns the user chose to leave out.
    excluded: Vec<String>,
    show_exclusions: bool,
    games: Option<Entity<GameList>>,
    typing: Typing,
    /// The path was chosen from the games: the name comes next.
    name_next: bool,
    stage: Stage,
    refused: Option<Failure>,
    adding: bool,
    _inspecting: Option<Task<()>>,
    _working: Option<Task<()>>,
    _picking: Option<Task<()>>,
    _looking: Option<Task<()>>,
    close: FocusHandle,
    _run_events: Option<Subscription>,
    _games: Option<Subscription>,
    _subscriptions: [Subscription; 2],
}

impl AddFolderDialog {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| PathField::new(PathKind::Folder, "Folder or file", window, cx));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("What to call it"));
        let _subscriptions = [
            cx.subscribe_in(&field, window, |dialog, _, _: &PathChanged, window, cx| dialog.path_changed(window, cx)),
            cx.subscribe(&name, |dialog, name, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    dialog.name_edited = name.read(cx).value().as_ref() != dialog.suggested;
                    cx.notify();
                }
            }),
        ];
        if let Some(path) = path {
            field.update(cx, |field, cx| field.set_path(&path, window, cx));
        }
        let looking = run_in(
            window,
            cx,
            |backend| backend.discover_games(),
            |dialog, found, window, cx| {
                // Without a launcher there is simply nothing to offer.
                let games = found.unwrap_or_default();
                if games.is_empty() {
                    return;
                }
                let list = cx.new(|cx| GameList::new(games, window, cx));
                dialog._games = Some(cx.subscribe_in(&list, window, |dialog, _, chosen: &GameChosen, window, cx| {
                    dialog.choose(chosen.0.clone(), window, cx)
                }));
                dialog.games = Some(list);
                cx.notify();
            },
        );
        Self {
            field,
            name,
            suggested: String::new(),
            name_edited: false,
            inspected: None,
            excluded: Vec::new(),
            show_exclusions: false,
            games: None,
            typing: Typing::default(),
            name_next: false,
            stage: Stage::Choosing,
            refused: None,
            adding: false,
            _inspecting: None,
            _working: None,
            _picking: None,
            _looking: Some(looking),
            close: cx.focus_handle(),
            _run_events: None,
            _games: None,
            _subscriptions,
        }
    }

    fn path_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.field.read(cx).path(cx);
        let Some(pause) = self.typing.pause(path.as_deref()) else { return };
        self.refused = None;
        self._inspecting = match path {
            Some(path) if pause.is_zero() => return self.inspect(path, window, cx),
            Some(path) => Some(cx.spawn_in(window, async move |dialog, cx| {
                cx.background_executor().timer(pause).await;
                let _ = dialog.update_in(cx, |dialog, window, cx| dialog.inspect(path, window, cx));
            })),
            None => {
                self.inspected = None;
                None
            }
        };
        cx.notify();
    }

    fn inspect(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let asked = path.clone();
        self._inspecting = Some(run_in(
            window,
            cx,
            move |backend| backend.inspect_path(&path),
            move |dialog, found, window, cx| {
                if let Ok(found) = &found {
                    dialog.suggested = found.name.clone();
                    if !dialog.name_edited {
                        let suggested = found.name.clone();
                        dialog.name.update(cx, |name, cx| name.set_value(suggested, window, cx));
                    }
                    dialog.excluded.retain(|pattern| found.suggested_exclusions.contains(pattern));
                }
                let has_name_field = found.as_ref().is_ok_and(|found| found.already_added.is_none());
                dialog.inspected = Some((asked, found));
                if std::mem::take(&mut dialog.name_next) && has_name_field {
                    dialog.name.focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// What was found at the path now in the field.
    fn found(&self, cx: &App) -> Option<&Result<FolderSuggestion, Failure>> {
        let path = self.field.read(cx).path(cx)?;
        self.inspected.as_ref().filter(|(asked, _)| *asked == path).map(|(_, found)| found)
    }

    fn request(&self, cx: &App) -> Option<AddFolder> {
        let found = self.found(cx)?.as_ref().ok().filter(|found| !is_bare(found))?;
        let name = self.name.read(cx).value().trim().to_string();
        (found.already_added.is_none() && !name.is_empty()).then(|| AddFolder {
            path: found.path.clone(),
            name,
            exclude: self.excluded.clone(),
        })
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
            crate::ui::toast(window, cx, format!("Added {name}"));
            show_item(*item, window, cx);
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

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new().set_parent(window);
        self._picking = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(picked) = dialog.pick_file().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.field.update(cx, |field, cx| field.set_path(picked.path(), window, cx));
                });
            }
        }));
    }

    fn choose(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.name_edited = false;
        self.name_next = true;
        self.field.update(cx, |field, cx| field.set_path(&path, window, cx));
    }

    fn chosen(&self, found: &FolderSuggestion, cx: &mut Context<Self>) -> Div {
        let what = if found.is_file { "A single file" } else { "A folder" };
        let kind = match &found.origin {
            Some(origin) => format!("{what}, installed by {origin}"),
            None => what.to_string(),
        };
        let column = div().flex().flex_col().gap(dp(16.0));
        if is_bare(found) {
            // Said below the field already.
            return column;
        }
        if let Some(existing) = found.already_added {
            return column.child(
                Notice::info("add-already", "This is already in your library")
                    .text("Open it to check for other versions or to share it.")
                    .action(
                        Button::new("add-open")
                            .label("Open it")
                            .on_click(move |_, window, cx| show_item(existing, window, cx)),
                    ),
            );
        }
        let empty = self.name.read(cx).value().trim().is_empty();
        column
            .child(
                FormField::new("Name")
                    .help(format!("{kind}. You can rename it later."))
                    .error(empty.then_some("Give it a name"))
                    .child(text_input(&self.name, "Name", cx)),
            )
            .when(!found.suggested_exclusions.is_empty(), |column| column.child(self.exclusions(found, cx)))
    }

    fn exclusions(&self, found: &FolderSuggestion, cx: &mut Context<Self>) -> Div {
        let open = self.show_exclusions;
        let count = self.excluded.len();
        let label = match count {
            0 => "Leave some files out".to_string(),
            _ => format!("Leave some files out ({count} chosen)"),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(4.0))
            .child(parts::disclosure("add-exclusions", label, open).ml(dp(-10.0)).on_click(cx.listener(
                |dialog, _, _, cx| {
                    dialog.show_exclusions = !dialog.show_exclusions;
                    cx.notify();
                },
            )))
            .when(open, |column| {
                column.child(hint("These files stay on your PC. They are just not part of versions.", cx)).children(
                    found.suggested_exclusions.iter().enumerate().map(|(at, pattern)| {
                        let pattern = pattern.clone();
                        let chosen = self.excluded.contains(&pattern);
                        Checkbox::new(("add-exclude", at))
                            .label(in_words(&pattern))
                            .checked(chosen)
                            .py(dp(6.0))
                            .on_click(cx.listener(move |dialog, checked: &bool, _, cx| {
                                dialog.excluded.retain(|p| *p != pattern);
                                if *checked {
                                    dialog.excluded.push(pattern.clone());
                                }
                                cx.notify();
                            }))
                    }),
                )
            })
    }
}

const NOTHING_IN_IT: &str = "This folder is empty or does not exist yet. Choose one that has files.";

/// Nothing to make a version of.
fn is_bare(found: &FolderSuggestion) -> bool {
    found.is_empty && found.already_added.is_none()
}

/// A pattern the way a person would say it; an unusual one stays as it is.
fn in_words(pattern: &str) -> String {
    let plain = |text: &str| !text.is_empty() && !text.contains(['*', '?', '[', '{', '!']);
    if let Some(extension) = pattern.strip_prefix("*.").filter(|text| plain(text) && !text.contains('/')) {
        return format!("All .{extension} files");
    }
    let folder = pattern.strip_suffix("/**").or_else(|| pattern.strip_suffix('/'));
    match folder.map(|folder| folder.strip_prefix("**/").unwrap_or(folder)).filter(|folder| plain(folder)) {
        Some(folder) => format!("Everything in the folder {folder}"),
        None => pattern.to_string(),
    }
}

impl DialogView for AddFolderDialog {
    fn title(&self, _cx: &App) -> SharedString {
        match &self.stage {
            Stage::Choosing => "Add folder".into(),
            Stage::Scanning { name, .. } => format!("Adding {name}").into(),
        }
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let refused = self.refused.clone().map(|failure| ErrorNotice::new("add-error", failure));
        match &self.stage {
            Stage::Choosing => {
                let found = self.found(cx).and_then(|found| found.as_ref().ok());
                let is_file = found.is_some_and(|found| found.is_file);
                let already_added = found.is_some_and(|found| found.already_added.is_some());
                let ready = self.request(cx).is_some();
                let reason = match self.field.read(cx).path(cx) {
                    None => Some("Choose what to add"),
                    Some(_) if already_added => Some("Already in your library"),
                    Some(_) if found.is_some_and(is_bare) => Some("There is nothing to add there"),
                    Some(_) => None,
                };
                let add = Button::new("add-folder")
                    .primary()
                    .label(if is_file { "Add file" } else { "Add folder" })
                    .loading(self.adding)
                    .disabled(!ready || self.adding)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.add(window, cx)));
                answer_footer(refused, reason, [close_button("Cancel").track_focus(&self.close), add], cx)
            }
            Stage::Scanning { item, run, .. } => {
                let item = *item;
                let run = run.read(cx);
                let active = run.is_active();
                let scan = run.job().map(|job| job.id);
                let mut buttons = Vec::new();
                if !run.has_succeeded() {
                    buttons.push(Button::new("add-stop").label("Stop adding").on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        // Forgets the item; the files were only read.
                        perform(window, cx, Some("Stopped. Nothing was changed"), move |backend| {
                            if let Some(scan) = scan.filter(|_| active) {
                                let _ = backend.cancel_job(scan);
                            }
                            backend.remove_item(item)
                        });
                    }));
                }
                buttons.extend(run.pause_button());
                buttons.push(
                    Button::new("add-open-item")
                        .primary()
                        .label(if active { "Continue in the background" } else { "Open folder" })
                        .track_focus(&self.close)
                        .on_click(move |_, window, cx| show_item(item, window, cx)),
                );
                answer_footer(refused, None, buttons, cx)
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(window, cx);
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.field.read(cx).focus_handle(cx))
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for AddFolderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Stage::Scanning { run, .. } = &self.stage {
            return dialog_body().child(run.clone()).into_any_element();
        }
        let found = self.found(cx).cloned();
        let empty = self.field.read(cx).path(cx).is_none();
        let error = found.as_ref().and_then(|found| match found {
            Ok(found) if is_bare(found) => Some(SharedString::from(NOTHING_IN_IT)),
            Ok(_) => None,
            Err(failure) => Some(nothing_there(failure).map_or_else(|| failure.advice.clone().into(), Into::into)),
        });
        dialog_body()
            .child(say("add-promise", "Nothing is moved, copied or renamed. UDM only reads what you choose."))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(dp(4.0))
                    .child(
                        div().w_full().child(
                            FormField::new("Folder or file")
                                .help("Drop one here, type its location, or browse.")
                                .error(error)
                                .child(self.field.clone()),
                        ),
                    )
                    .child(
                        Button::new("add-file")
                            .ghost()
                            .ml(dp(-10.0))
                            .text_color(tokens(cx).link)
                            .label("Choose a single file instead…")
                            .h(dp(32.0))
                            .on_click(cx.listener(|dialog, _, window, cx| dialog.pick_file(window, cx))),
                    ),
            )
            .children(found.and_then(Result::ok).map(|found| self.chosen(&found, cx)))
            .children(
                self.games
                    .clone()
                    .filter(|_| empty)
                    .map(|games| dialog_part("games", "Games found on this PC").child(games)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::in_words;

    #[test]
    fn patterns_are_said_in_words() {
        assert_eq!(in_words("*.log"), "All .log files");
        assert_eq!(in_words("saves/**"), "Everything in the folder saves");
        assert_eq!(in_words("**/cache/"), "Everything in the folder cache");
        assert_eq!(in_words("data/*.tmp"), "data/*.tmp");
        assert_eq!(in_words("*.{log,tmp}"), "*.{log,tmp}");
    }
}
