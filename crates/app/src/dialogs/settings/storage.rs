//! Where the space goes, freeing it, and how earlier versions are kept.

use std::mem::discriminant;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{RetentionPolicy, Settings, StorageOverview, format};

use super::choices::choices;
use super::model::{self, FolderSpace, Space, check_history_folder};
use super::rows::{checked, group, row};
use super::{change, current};
use crate::nav::{self, Dialog};
use crate::pages::retention::{RETENTION, retention_words};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::{TextRole as _, dp};
use crate::ui::{
    ButtonExt as _, DataBar, Disclosure, ErrorNotice, Segment, SkeletonRows, menu_item, moves_kept_versions, text_input,
};

/// Folders listed before "Show more".
const PAGE: usize = 20;

pub struct StorageSettings {
    overview: Entity<Loaded<StorageOverview>>,
    /// Added up once per load, not while drawing.
    space: Option<Rc<Space>>,
    shown: usize,
    folders_open: bool,
    history_problem: Option<&'static str>,
    budget: Entity<InputState>,
    budget_problem: Option<&'static str>,
    _picking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl StorageSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let overview = Loaded::new(
            cx,
            |b| b.storage_overview(),
            |event| matches!(event, StoreEvent::Storage | StoreEvent::Library),
        );
        let budget = cx.new(|cx| InputState::new(window, cx).placeholder("20"));
        let store = crate::app::store(cx);
        let _subscriptions = vec![
            cx.observe(&overview, |page, overview, cx| {
                page.space = overview.read(cx).ready().map(|overview| Rc::new(model::space(overview)));
                cx.notify();
            }),
            cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| match event {
                StoreEvent::Settings => {
                    page.fill(window, cx);
                    cx.notify();
                }
                // The kept versions may be on their way to another folder.
                StoreEvent::Jobs => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&budget, window, |page, _, event: &InputEvent, _, cx| match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => page.save_budget(cx),
                InputEvent::Change if page.budget_problem.take().is_some() => cx.notify(),
                _ => {}
            }),
        ];
        let mut page = Self {
            overview,
            space: None,
            shown: PAGE,
            folders_open: false,
            history_problem: None,
            budget,
            budget_problem: None,
            _picking: None,
            _subscriptions,
        };
        page.fill(window, cx);
        page
    }

    /// Shows the saved space limit, unless the person is in the middle of typing.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(RetentionPolicy::Budget { max_bytes }) = current(cx).map(|settings| settings.default_retention)
            && !self.budget.focus_handle(cx).is_focused(window)
        {
            let text = model::budget_text(max_bytes);
            if self.budget.read(cx).value() != text {
                self.budget.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
    }

    fn pick_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(window).set_title("Where to store kept versions");
        if let Some(folder) = current(cx).and_then(|settings| settings.history_folder) {
            dialog = dialog.set_directory(folder);
        }
        self._picking = Some(cx.spawn_in(window, async move |page, cx| {
            if let Some(picked) = dialog.pick_folder().await {
                let folder = picked.path().to_path_buf();
                let _ = page.update(cx, |page, cx| page.set_history(folder, cx));
            }
        }));
    }

    pub(super) fn set_history(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let library = crate::app::store(cx).read(cx).library().ready().cloned().unwrap_or_default();
        self.history_problem = check_history_folder(&folder, library.iter().map(|item| item.path.as_path())).err();
        if self.history_problem.is_none() {
            change(cx, |settings| settings.history_folder = Some(folder));
        }
        cx.notify();
    }

    fn save_budget(&mut self, cx: &mut Context<Self>) {
        // The field may be left because another policy was chosen.
        let Some(saved @ RetentionPolicy::Budget { .. }) = current(cx).map(|s| s.default_retention) else { return };
        match model::parse_budget(&self.budget.read(cx).value()) {
            Ok(wanted) => {
                self.budget_problem = None;
                if wanted != saved {
                    change(cx, |settings| settings.default_retention = wanted);
                }
            }
            Err(problem) => self.budget_problem = Some(problem),
        }
        cx.notify();
    }

    fn disk(&self, space: &Space, cx: &App) -> Div {
        let bar = DataBar::new("disk")
            .when(space.installed > 0, |bar| bar.part(Segment::Here, "Your folders", space.installed))
            .part(Segment::Kept, "Versions, add-ons and app data", space.extra)
            .when(space.other > 0, |bar| bar.other("Other files", space.other))
            .free("Free", space.free);
        let title = if space.reclaimable == 0 {
            "Nothing to free up right now".to_string()
        } else {
            format!("{} can be freed", format::bytes(space.reclaimable))
        };
        let button = Button::new("free-up")
            .label("Free up space…")
            .disabled(space.reclaimable == 0)
            .on_click(|_, window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx));
        group(Some("Disk space"), [bar.into_any_element(), row(title, None, button, cx).into_any_element()], cx)
    }

    fn folder_row(folder: &FolderSpace, cx: &App) -> AnyElement {
        let id = folder.id;
        let key = id.0.as_u128() as u64;
        let mut words = [(folder.installed, "installed"), (folder.addons, "add-ons")]
            .iter()
            .filter(|(bytes, _)| *bytes > 0)
            .map(|(bytes, what)| format!("{} {what}", format::bytes(*bytes)))
            .collect::<Vec<_>>();
        words.extend(folder.kept_words());
        let words = words.join(" · ");
        let free = (folder.kept_versions > 0).then(|| {
            Button::new(("free", key))
                .label("Free up…")
                .accessibility_label(format!("Free up space: {}", folder.name))
                .slim()
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::cleanup(Some(id)), window, cx))
        });
        div()
            .id(("space", key))
            .role(Role::ListItem)
            .aria_label(format!("{}: {words}", folder.name))
            .child(row(folder.name.clone(), Some(words.into()), div().children(free), cx))
            .into_any_element()
    }

    fn folders(&self, space: &Space, cx: &mut Context<Self>) -> Option<Div> {
        if space.folders.is_empty() {
            return None;
        }
        let open = self.folders_open;
        let toggle = Disclosure::new("by-folder", "By folder", open).accessible_name("Space by folder").on_toggle(
            cx.listener(|page, _, _, cx| {
                page.folders_open = !page.folders_open;
                cx.notify();
            }),
        );
        let body = div().flex().flex_col().items_start().gap(dp(8.0)).child(toggle);
        if !open {
            return Some(body);
        }
        let listed = space.folders.iter().take(self.shown).map(|folder| Self::folder_row(folder, cx));
        let list = group(None, listed.collect::<Vec<_>>(), cx).w_full();
        let more = space.folders.len().saturating_sub(self.shown).min(PAGE);
        Some(body.child(list).children((more > 0).then(|| {
            Button::new("more-folders").label(format!("Show {more} more")).slim().on_click(cx.listener(
                |page, _, _, cx| {
                    page.shown += PAGE;
                    cx.notify();
                },
            ))
        })))
    }

    fn keeping(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let policy = settings.default_retention;
        let (name, meaning) = retention_words(policy);
        let choose = Button::new("retention")
            .label(name.clone())
            .accessibility_label(format!("Keep previous versions: {name}"))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (choice, words, _) in RETENTION {
                    // The one in use, whatever its number.
                    let same = discriminant(&choice) == discriminant(&policy);
                    let words = if same { name.clone() } else { words.to_string() };
                    menu = menu.item(menu_item(words).checked(same).on_click(move |_, _, cx| {
                        if !same {
                            change(cx, |settings| settings.default_retention = choice);
                        }
                    }));
                }
                menu
            });
        let mut content = vec![row("What to keep", Some(meaning.into()), choose, cx).into_any_element()];
        content.extend(match policy {
            RetentionPolicy::KeepLast(count) => {
                let counts = [(2, "2"), (3, "3"), (5, "5"), (10, "10")];
                let pick = |count, _: &mut Window, cx: &mut App| {
                    change(cx, |settings| settings.default_retention = RetentionPolicy::KeepLast(count))
                };
                let counts = choices("Versions to keep", &counts, count, pick);
                Some(row("How many", None, counts, cx).into_any_element())
            }
            RetentionPolicy::Budget { .. } => {
                let field = div()
                    .flex()
                    .items_center()
                    .gap(dp(8.0))
                    .child(div().w(dp(96.0)).child(text_input(&self.budget, "Space limit in GB", cx)))
                    .child(div().text_body().child("GB"));
                Some(checked(row("Space limit per folder", None, field, cx), self.budget_problem, cx))
            }
            _ => None,
        });
        content.push(self.location(settings, cx));
        group(Some("Keep previous versions of new folders"), content, cx)
    }

    fn location(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        // The setting changes when everything is there.
        let jobs = crate::app::store(cx).read(cx).jobs();
        if jobs.ready().is_some_and(|jobs| jobs.iter().any(|job| job.state.is_active() && moves_kept_versions(job))) {
            let moving = "They are being moved to the folder you chose. Activity shows how far it is.";
            return row("Where they are stored", Some(moving.into()), div(), cx).into_any_element();
        }
        let place = match &settings.history_folder {
            Some(folder) => folder.display().to_string(),
            None => "In the app's own folder".into(),
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(dp(8.0))
            .children(settings.history_folder.is_some().then(|| {
                Button::new("use-default").label("Use the default").on_click(cx.listener(|page, _, _, cx| {
                    page.history_problem = None;
                    change(cx, |settings| settings.history_folder = None);
                }))
            }))
            .child(
                Button::new("choose-history")
                    .label("Choose folder…")
                    .accessibility_label("Choose where to store kept versions")
                    .on_click(cx.listener(|page, _, window, cx| page.pick_history(window, cx))),
            );
        checked(row("Where they are stored", Some(place.into()), buttons, cx), self.history_problem, cx)
    }
}

impl Render for StorageSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let numbers = match (self.overview.read(cx).value(), self.space.clone()) {
            (Loadable::Failed(failure), _) => {
                let overview = self.overview.clone();
                vec![
                    ErrorNotice::new("storage-error", failure.clone())
                        .on_retry(move |_, cx| overview.update(cx, |overview, cx| overview.reload(cx)))
                        .into_any_element(),
                ]
            }
            (_, Some(space)) => [Some(self.disk(&space, cx)), self.folders(&space, cx)]
                .into_iter()
                .flatten()
                .map(IntoElement::into_any_element)
                .collect(),
            _ => vec![SkeletonRows::new(3).into_any_element()],
        };
        div().flex().flex_col().gap(dp(24.0)).children(numbers).child(self.keeping(&settings, cx)).into_any_element()
    }
}
