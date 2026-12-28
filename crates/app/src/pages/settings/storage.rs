//! Where the space goes, freeing it, and how earlier versions are kept.

use std::mem::discriminant;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{RetentionPolicy, Settings, StorageOverview, format};

use super::controls::{checked, choices};
use super::model::{self, FolderSpace, Space, check_history_folder};
use super::{change, current};
use crate::nav::{self, Dialog, ItemTab};
use crate::pages::retention::{RETENTION, retention_words};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::{SIDEBAR_WIDTH, TextRole as _, dp, page_padding, tokens, window_size};
use crate::ui::{
    DataBar, ErrorNotice, IconTile, Section, Segment, SettingRow, SkeletonRows, card, menu_item, rows, show_item,
    text_input,
};

/// Folders listed before "Show more".
const PAGE: usize = 20;
/// Design pixels: a column of amounts, and the buttons at the end of a row.
const AMOUNT: f32 = 92.0;
const BUTTONS: f32 = 156.0;
/// From this content width on the amounts stand in columns.
const COLUMNS_FROM: f32 = 700.0;

pub struct StorageSettings {
    overview: Entity<Loaded<StorageOverview>>,
    /// Added up once per load, not while drawing.
    space: Option<Rc<Space>>,
    shown: usize,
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
            cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| {
                if matches!(event, StoreEvent::Settings) {
                    page.fill(window, cx);
                    cx.notify();
                }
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

    fn disk(&self, space: &Space, cx: &App) -> Section {
        let t = tokens(cx);
        let bar = DataBar::new("disk")
            .when(space.installed > 0, |bar| bar.part(Segment::Here, "Your folders", space.installed))
            .part(Segment::Kept, "Versions, add-ons and app data", space.extra)
            .when(space.other > 0, |bar| bar.other("Other files", space.other))
            .free("Free", space.free);
        let (title, help) = if space.reclaimable == 0 {
            ("Nothing to free up right now".to_string(), "No earlier versions or leftovers can be removed.".to_string())
        } else {
            let mut help = "You see which versions would go before anything is removed.".to_string();
            if space.temporary > 0 {
                help.insert_str(0, &format!("Includes {} of temporary files. ", format::bytes(space.temporary)));
            }
            (format!("{} can be freed", format::bytes(space.reclaimable)), help)
        };
        let button = Button::new("free-up")
            .label("Free up space…")
            .disabled(space.reclaimable == 0)
            .on_click(|_, window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx));
        let bar = div()
            .flex()
            .flex_col()
            .gap(dp(8.0))
            .py(dp(4.0))
            .child(bar)
            .children(space.saving().map(|saving| div().text_support().text_color(t.secondary).child(saving)));
        Section::new("Disk space")
            .child(rows([bar.into_any_element(), SettingRow::new(title, button).help(help).into_any_element()], cx))
    }

    /// The header above the amounts, where they stand in columns.
    fn folder_header(cx: &App) -> Div {
        let t = tokens(cx);
        let amount = |caption: &'static str| div().w(dp(AMOUNT)).flex_none().text_right().child(caption);
        div()
            .flex()
            .gap(dp(12.0))
            .px(dp(16.0))
            .py(dp(8.0))
            .border_b_1()
            .border_color(t.border)
            .text_badge()
            .text_color(t.secondary)
            .child(div().flex_1().child("Folder"))
            .child(amount("Installed"))
            .child(amount("Kept versions"))
            .child(amount("Add-ons"))
            .child(div().w(dp(BUTTONS)).flex_none())
    }

    fn folder_row(&self, folder: &FolderSpace, columns: bool, cx: &App) -> AnyElement {
        let t = tokens(cx);
        let id = folder.id;
        let key = id.0.as_u128() as u64;
        let words = [(folder.installed, "installed"), (folder.addons, "add-ons")]
            .iter()
            .filter(|(bytes, _)| *bytes > 0)
            .map(|(bytes, what)| format!("{} {what}", format::bytes(*bytes)))
            .collect::<Vec<_>>()
            .join(" · ");
        let kept = folder.kept_words();
        let described = format!("{}: {words}. {}", folder.name, kept.as_deref().unwrap_or("No earlier versions kept"));
        // The columns say the rest.
        let kept = if columns { folder.copies_words() } else { kept };
        let support = |text: String| div().text_support().text_color(t.secondary).child(text);
        // Beside the arrow, or below the name where there is no room for it.
        let mut free = (folder.kept_versions > 0).then(|| {
            Button::new(("free", key))
                .ghost()
                .text_color(t.link)
                .label("Free up…")
                .accessibility_label(format!("Free up space: {}", folder.name))
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::cleanup(Some(id)), window, cx))
        });
        let name = div()
            .flex_1()
            .min_w_0()
            .child(div().text_item_name().truncate().child(folder.name.clone()))
            .when(!columns, |name| name.child(support(words)))
            .children(kept.map(support))
            .when(!columns, |name| {
                // Level with the words above, apart from its own margin.
                name.children(free.take().map(|free| div().ml(dp(-12.0)).flex().child(free)))
            });
        div()
            .id(("space", key))
            .role(Role::ListItem)
            .aria_label(described)
            .flex()
            .items_center()
            .gap(dp(12.0))
            .min_h(dp(40.0))
            .child(IconTile::of(folder.id, &folder.name, cx))
            .child(name)
            .when(columns, |row| {
                row.children([folder.installed, folder.kept, folder.addons].map(|bytes| {
                    let amount = div().w(dp(AMOUNT)).flex_none().text_right().text_body().tabular();
                    if bytes > 0 {
                        amount.child(format::bytes(bytes))
                    } else {
                        amount.text_color(t.secondary).child("–")
                    }
                }))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .gap(dp(4.0))
                    .when(columns, |buttons| buttons.w(dp(BUTTONS)))
                    .children(free)
                    .child(show_item(("open", key), id, ItemTab::Versions, &folder.name)),
            )
            .into_any_element()
    }

    fn folders(&self, space: &Space, columns: bool, cx: &mut Context<Self>) -> Section {
        let t = tokens(cx);
        let section = Section::new("By folder").description("Sorted by the space they take besides their own files.");
        if space.folders.is_empty() {
            return section.child(
                card(cx)
                    .p(dp(16.0))
                    .text_body()
                    .text_color(t.secondary)
                    .child("Folders you add to the library are listed here with the space they take."),
            );
        }
        let listed: Vec<_> = space.folders.iter().take(self.shown).map(|f| self.folder_row(f, columns, cx)).collect();
        let more = space.folders.len().saturating_sub(self.shown).min(PAGE);
        let list = card(cx)
            .id("space-by-folder")
            .role(Role::List)
            .aria_label("Space by folder")
            .when(columns, |list| list.child(Self::folder_header(cx)))
            .children(listed.into_iter().enumerate().map(|(at, row)| {
                let frame = div().px(dp(16.0)).py(dp(12.0)).child(row);
                if at == 0 { frame } else { frame.border_t_1().border_color(t.border) }
            }));
        section.child(list).children((more > 0).then(|| {
            div().flex().child(Button::new("more-folders").label(format!("Show {more} more")).on_click(cx.listener(
                |page, _, _, cx| {
                    page.shown += PAGE;
                    cx.notify();
                },
            )))
        }))
    }

    fn keeping(&self, settings: &Settings, window: &Window, cx: &mut Context<Self>) -> Section {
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
        let mut content = vec![SettingRow::new("What to keep", choose).help(meaning).into_any_element()];
        content.extend(match policy {
            RetentionPolicy::KeepLast(count) => {
                let counts = [(2, "2"), (3, "3"), (5, "5"), (10, "10")];
                let pick = |count, _: &mut Window, cx: &mut App| {
                    change(cx, |settings| settings.default_retention = RetentionPolicy::KeepLast(count))
                };
                let counts = choices("Versions to keep", &counts, Some(count), pick, cx);
                Some(SettingRow::new("How many", counts).into_any_element())
            }
            RetentionPolicy::Budget { .. } => {
                let field = div()
                    .flex()
                    .items_center()
                    .gap(dp(8.0))
                    .child(div().w(dp(96.0)).child(text_input(&self.budget, "Space limit in GB", cx)))
                    .child(div().text_body().child("GB"));
                Some(checked(SettingRow::new("Space limit per folder", field), self.budget_problem, window, cx))
            }
            _ => None,
        });
        content.push(self.location(settings, window, cx));
        Section::new("Keep previous versions")
            .description("For folders you add from now on. Every folder has its own choice on its Versions tab.")
            .child(rows(content, cx))
    }

    fn location(&self, settings: &Settings, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let place = match &settings.history_folder {
            Some(folder) => folder.display().to_string(),
            None => "In the app's own folder on this PC.".into(),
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
                    .icon(Icons::FolderOpen)
                    .accessibility_label("Choose where to store kept versions")
                    .on_click(cx.listener(|page, _, window, cx| page.pick_history(window, cx))),
            );
        checked(SettingRow::new("Where they are stored", buttons).help(place), self.history_problem, window, cx)
    }
}

impl Render for StorageSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let columns = window_size(window).0 - SIDEBAR_WIDTH - 2.0 * page_padding(window) >= COLUMNS_FROM;
        let numbers = match (self.overview.read(cx).value(), self.space.clone()) {
            (Loadable::Failed(failure), _) => {
                let overview = self.overview.clone();
                vec![
                    ErrorNotice::new("storage-error", failure.clone())
                        .on_retry(move |_, cx| overview.update(cx, |overview, cx| overview.reload(cx)))
                        .into_any_element(),
                ]
            }
            (_, Some(space)) => {
                vec![self.disk(&space, cx).into_any_element(), self.folders(&space, columns, cx).into_any_element()]
            }
            _ => vec![SkeletonRows::new(3).into_any_element()],
        };
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .children(numbers)
            .child(self.keeping(&settings, window, cx))
            .into_any_element()
    }
}
