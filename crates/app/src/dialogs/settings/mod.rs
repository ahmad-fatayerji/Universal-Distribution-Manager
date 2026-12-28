//! Settings, as Veil's dialog: sections at the left, rows at the right. Every
//! change is saved as it is made; one that fails is taken back and said so.

mod about;
mod advanced;
mod app_update;
mod choices;
mod general;
mod model;
mod rows;
mod sharing;
mod storage;
#[cfg(test)]
mod tests;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::Settings;

use crate::dialogs::DialogView;
use crate::motion;
use crate::nav::SettingsSection;
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::icon;

const HEIGHT: f32 = 600.0;
/// The title row above the sections, and the least room around the dialog.
const TITLE: f32 = 66.0;
const AROUND: f32 = 64.0;
/// The list of the sections, and an entry of it with the gap to the next.
const SECTIONS: f32 = 204.0;
const ENTRY: f32 = 36.0;
const GAP: f32 = 2.0;
/// Narrower than this the sections lie above the rows.
const NARROW: f32 = 700.0;

fn glyph(section: SettingsSection) -> IconName {
    match section {
        SettingsSection::General => IconName::Monitor,
        SettingsSection::Storage => IconName::HardDrive,
        SettingsSection::Sharing => IconName::Share2,
        SettingsSection::Advanced => IconName::SlidersHorizontal,
        SettingsSection::About => IconName::Info,
    }
}

/// The settings as they are on screen, once loaded.
fn current(cx: &App) -> Option<Settings> {
    crate::app::store(cx).read(cx).settings().ready().cloned()
}

/// Changes settings; they are saved in the background.
fn change(cx: &mut App, edit: impl FnOnce(&mut Settings)) {
    crate::app::store(cx).update(cx, |store, cx| store.change_settings(edit, cx));
}

pub struct SettingsDialog {
    section: SettingsSection,
    /// Made when first shown, then kept.
    views: [Option<AnyView>; SettingsSection::ALL.len()],
    /// The entry of the open section, which has the focus when the dialog opens.
    chosen: FocusHandle,
}

impl SettingsDialog {
    pub fn new(section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self { section, views: Default::default(), chosen: cx.focus_handle() };
        dialog.show(section, window, cx);
        dialog
    }

    fn show(&mut self, section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.views[section as usize].get_or_insert_with(|| match section {
            SettingsSection::General => cx.new(|cx| general::GeneralSettings::new(window, cx)).into(),
            SettingsSection::Storage => cx.new(|cx| storage::StorageSettings::new(window, cx)).into(),
            SettingsSection::Sharing => cx.new(|cx| sharing::SharingSettings::new(window, cx)).into(),
            SettingsSection::Advanced => cx.new(|cx| advanced::AdvancedSettings::new(window, cx)).into(),
            SettingsSection::About => cx.new(|cx| about::AboutSettings::new(window, cx)).into(),
        });
        cx.notify();
    }

    fn sections(&self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = tokens(cx);
        let entries = SettingsSection::ALL.map(|section| {
            let on = section == self.section;
            let (fill, ring) = (t.hover_fill(1.0), t.focus_ring_inside());
            div()
                .id(section.label())
                .role(Role::Tab)
                .aria_label(section.label())
                .aria_selected(on)
                .focusable()
                .tab_stop(true)
                .when(on, |entry| entry.track_focus(&self.chosen))
                .flex()
                .items_center()
                .gap(dp(12.0))
                .h(dp(ENTRY))
                .px(dp(12.0))
                .rounded(px(6.0))
                .text_body()
                .cursor_pointer()
                .hover(move |s| s.bg(fill).text_color(t.fg))
                .focus_visible(move |s| s.shadow(ring))
                .on_click(cx.listener(move |dialog, _, window, cx| dialog.show(section, window, cx)))
                .map(|entry| match on {
                    true => entry.bg(fill).font_weight(FontWeight::MEDIUM),
                    false => entry.text_color(t.fg_muted),
                })
                // Above the content the names alone fit in one line.
                .children((!narrow).then(|| icon(glyph(section), 16.0, if on { t.accent } else { t.fg_muted })))
                .child(section.label())
                .test_support()
        });
        let bar = (!narrow).then(|| self.bar(window, cx));
        div()
            .id("settings-sections")
            .role(Role::TabList)
            .aria_label("Sections")
            .relative()
            .flex_none()
            .flex()
            .gap(dp(GAP))
            .border_color(t.border)
            .map(|list| match narrow {
                true => list.flex_wrap().px(dp(12.0)).py(dp(6.0)).border_b_1(),
                false => list.flex_col().w(dp(SECTIONS)).p(dp(12.0)).border_r_1(),
            })
            .children(entries)
            .children(bar)
    }

    /// Veil's bar beside the open section, which stretches to its next place: the
    /// edge in front runs ahead and the other one catches up.
    fn bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let at = self.section as usize;
        let travel = window.use_keyed_state("settings-bar", cx, |_, _| (at, true));
        let downward = travel.update(cx, |(last, downward), _| {
            if *last != at {
                (*downward, *last) = (at > *last, at);
            }
            *downward
        });
        let top = 12.0 + at as f32 * (ENTRY + GAP) + 10.0;
        let bottom = top + 16.0;
        let (first, second) = if downward { (motion::TRAIL, motion::LEAD) } else { (motion::LEAD, motion::TRAIL) };
        let accent = tokens(cx).accent;
        div().absolute().inset_0().with_spring(
            "settings-bar-top",
            SpringAnimation::new(first).to(top),
            move |area, top: f32| {
                area.child(div().absolute().left(dp(12.0)).w(dp(3.0)).rounded_full().bg(accent).with_spring(
                    "settings-bar-bottom",
                    SpringAnimation::new(second).to(bottom),
                    move |bar, bottom: f32| bar.top(dp(top)).h(dp((bottom - top).max(3.0))),
                ))
            },
        )
    }
}

impl DialogView for SettingsDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Settings".into()
    }

    /// Changes are saved as they are made: nothing to answer.
    const HAS_FOOTER: bool = false;
    const FILLS: bool = true;

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.chosen.clone())
    }

    fn width(&self) -> f32 {
        760.0
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, height) = window_size(window);
        let narrow = width < NARROW;
        // The sections scroll, not the dialog, so the height is set here.
        let height = (height - AROUND).min(HEIGHT) - TITLE;
        let title = self.section.label();
        // Right below the names of the sections it would only say the same again.
        let heading = (!narrow).then(|| {
            div().id("section").role(Role::Heading).aria_level(2).aria_label(title).text_page_title().child(title)
        });
        let content = self.views[self.section as usize].clone();
        // Each section scrolls on its own.
        let content = div().id(("settings-content", self.section as usize)).size_full().overflow_y_scrollbar().child(
            div()
                .flex()
                .flex_col()
                .gap(dp(16.0))
                .pt(dp(16.0))
                .px(dp(24.0))
                .pb(dp(24.0))
                .children(heading)
                .children(content),
        );
        let content = motion::rise_in(
            ("settings-section", self.section as usize),
            div().size_full().child(content),
            6.0,
            std::time::Duration::ZERO,
        );
        div()
            .flex()
            .when(narrow, |body| body.flex_col())
            .h(dp(height.max(200.0)))
            .border_t_1()
            .border_color(tokens(cx).border)
            .child(self.sections(narrow, window, cx))
            .child(div().flex_1().min_w_0().min_h_0().child(content))
    }
}
