//! Settings, one section per module. Every change is saved as it is made, and
//! the page says so quietly at the right of its title.

mod advanced;
mod app_update;
mod controls;
mod general;
mod model;
mod sharing;
mod shortcuts;
mod storage;
#[cfg(test)]
pub(crate) mod tests;

use std::time::Duration;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;
use udm_api::Settings;

pub use shortcuts::ShortcutsDialog;

use crate::nav::{self, Page, SettingsSection};
use crate::store::{AppStore, StoreEvent};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{PageHeader, Tone, page_body};

/// Saving normally takes no time worth mentioning.
const SLOW: Duration = Duration::from_millis(400);

/// The settings as they are on screen, once loaded.
fn current(cx: &App) -> Option<Settings> {
    crate::app::store(cx).read(cx).settings().ready().cloned()
}

/// Changes settings; they are saved in the background.
fn change(cx: &mut App, edit: impl FnOnce(&mut Settings)) {
    crate::app::store(cx).update(cx, |store, cx| store.change_settings(edit, cx));
}

/// How saving goes. Nothing is said before the first change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Saved {
    #[default]
    Untouched,
    Slowly,
    Done,
    Failed,
}

pub struct SettingsPage {
    section: SettingsSection,
    /// Made when first shown, then kept, each with its own scroll position.
    sections: [Option<AnyView>; SettingsSection::ALL.len()],
    scrolls: [ScrollHandle; SettingsSection::ALL.len()],
    saved: Saved,
    /// While a change is on its way: says so if that takes long.
    saving: Option<Task<()>>,
    _subscription: Subscription,
}

impl SettingsPage {
    pub fn new(section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe(&store, Self::on_store);
        let mut page = Self {
            section,
            sections: Default::default(),
            scrolls: Default::default(),
            saved: Saved::default(),
            saving: None,
            _subscription,
        };
        page.show(section, window, cx);
        page
    }

    /// Called by the shell, which decides which section is open; see [`nav::go`].
    pub fn show(&mut self, section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.sections[section as usize].get_or_insert_with(|| match section {
            SettingsSection::General => cx.new(|cx| general::GeneralSettings::new(window, cx)).into(),
            SettingsSection::Storage => cx.new(|cx| storage::StorageSettings::new(window, cx)).into(),
            SettingsSection::Sharing => cx.new(|cx| sharing::SharingSettings::new(window, cx)).into(),
            SettingsSection::Advanced => cx.new(|cx| advanced::AdvancedSettings::new(window, cx)).into(),
        });
        cx.notify();
    }

    fn on_store(&mut self, store: Entity<AppStore>, event: &StoreEvent, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Settings if store.read(cx).saving_settings() => {
                if self.saving.is_none() {
                    self.saving = Some(cx.spawn(async move |page, cx| {
                        cx.background_executor().timer(SLOW).await;
                        let _ = page.update(cx, |page, cx| page.say(Saved::Slowly, cx));
                    }));
                }
            }
            StoreEvent::Settings if self.saving.take().is_some() => self.say(Saved::Done, cx),
            // The shell says why.
            StoreEvent::SettingsNotSaved(_) => {
                self.saving = None;
                self.say(Saved::Failed, cx);
            }
            _ => {}
        }
    }

    fn say(&mut self, saved: Saved, cx: &mut Context<Self>) {
        if self.saved != saved {
            self.saved = saved;
            cx.notify();
        }
    }

    fn saved_line(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let (icon, tone, text) = match self.saved {
            Saved::Untouched => return None,
            Saved::Slowly => (Icons::Hourglass, Tone::Neutral, "Saving…"),
            Saved::Done => (Icons::Check, Tone::Success, "Saved"),
            Saved::Failed => (Icons::CircleAlert, Tone::Danger, "Not saved"),
        };
        let t = tokens(cx);
        Some(
            div()
                .id("settings-saved")
                .role(Role::Group)
                .aria_label(text)
                .flex()
                .items_center()
                .gap(dp(6.0))
                .text_support()
                .text_color(t.secondary)
                .child(Icon::new(icon).size(dp(16.0)).text_color(tone.color(&t)))
                .child(LiveRegion::new("settings-saved-words", text))
                .test_support(),
        )
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = PageHeader::new("Settings").status("Changes are saved as you make them");
        if let Some(saved) = self.saved_line(cx) {
            header = header.action(saved);
        }
        let tabs = TabBar::new("settings-tabs")
            .underline()
            .selected_index(self.section as usize)
            .on_click(|index: &usize, window, cx| {
                if let Some(section) = SettingsSection::ALL.get(*index) {
                    nav::go(Page::Settings(*section), window, cx);
                }
            })
            .children(SettingsSection::ALL.map(|section| Tab::new().label(section.label())));
        let content = div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(header)
            .child(tabs)
            .children(self.sections[self.section as usize].clone().map(|section| div().pt(dp(8.0)).child(section)));
        page_body("settings", &self.scrolls[self.section as usize], content)
    }
}
