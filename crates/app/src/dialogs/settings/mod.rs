//! Settings, over the page one was on: sections at the left, rows at the right.
//! Every change is saved as it is made; one that fails is taken back and said so.
//! What stands in a field is taken when the field is left, also by closing.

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
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::Settings;

use super::{DialogView, close_cross};
use crate::motion;
use crate::nav::{OpenSettings, SettingsSection};
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::icon;
use crate::ui::room::Room;

const WIDTH: f32 = 760.0;
const HEIGHT: f32 = 560.0;
/// To the edges of a small window.
const MARGIN: f32 = 24.0;
/// The list of the sections, and an entry of it with the gap to the next.
const SECTIONS: f32 = 212.0;
const ENTRY: f32 = 40.0;
const GAP: f32 = 2.0;
/// The line of the title and of the X.
const HEAD: f32 = 36.0;
/// The accent bar, from the top and bottom of an entry.
const BAR_INSET: f32 = 11.0;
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
    /// Whether another section was opened since. The first one comes with the
    /// dialog and has no way in of its own.
    turned: bool,
    /// Made when first shown, then kept.
    views: [Option<AnyView>; SettingsSection::ALL.len()],
    /// The whole view: a click on its ground leaves the focus in it, so that it
    /// goes on hearing its shortcut.
    ground: FocusHandle,
    /// The entries of the sections. That of the open one has the focus when the
    /// dialog opens.
    entries: [FocusHandle; SettingsSection::ALL.len()],
}

impl SettingsDialog {
    pub fn new(section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let entries = std::array::from_fn(|_| cx.focus_handle());
        let mut dialog = Self { section, turned: false, views: Default::default(), ground: cx.focus_handle(), entries };
        dialog.show(section, window, cx);
        dialog
    }

    fn show(&mut self, section: SettingsSection, window: &mut Window, cx: &mut Context<Self>) {
        self.turned |= section != self.section;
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

    /// The arrow keys go from section to section, as in every list of tabs.
    fn step(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (at, last) = (self.section as usize, SettingsSection::ALL.len() - 1);
        let next = match key {
            "up" | "left" => at.checked_sub(1),
            "down" | "right" => Some(at + 1).filter(|next| *next <= last),
            "home" => Some(0),
            "end" => Some(last),
            _ => return false,
        };
        if let Some(next) = next {
            self.show(SettingsSection::ALL[next], window, cx);
            self.entries[next].focus(window, cx);
        }
        true
    }

    fn sections(&self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = tokens(cx);
        let entries = SettingsSection::ALL.map(|section| {
            let on = section == self.section;
            let (fill, ring) = (if on { t.tile } else { t.hover_fill(1.0) }, t.focus_ring_inside());
            div()
                .id(section.label())
                .role(Role::Tab)
                .aria_label(section.label())
                .aria_selected(on)
                .test_support()
                .track_focus(&self.entries[section as usize].clone().tab_stop(on))
                .flex()
                .items_center()
                .gap(dp(12.0))
                .h(dp(ENTRY))
                .px(dp(14.0))
                .rounded(px(10.0))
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
                .children((!narrow).then(|| icon(glyph(section), 18.0, if on { t.on_tile } else { t.fg_muted })))
                .child(section.label())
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
            .map(|list| if narrow { list.flex_wrap() } else { list.flex_col() })
            .on_key_down(cx.listener(|dialog, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified() && dialog.step(&event.keystroke.key, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .children(entries)
            .children(bar)
    }

    /// The bar beside the open section, which stretches to its next place: the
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
        let top = at as f32 * (ENTRY + GAP) + BAR_INSET;
        let bottom = top + ENTRY - 2.0 * BAR_INSET;
        let (first, second) = if downward { (motion::TRAIL, motion::LEAD) } else { (motion::LEAD, motion::TRAIL) };
        let accent = tokens(cx).accent;
        div().absolute().inset_0().with_spring(
            "settings-bar-top",
            SpringAnimation::new(first).to(top),
            move |area, top: f32| {
                area.child(div().absolute().left_0().w(dp(3.0)).rounded_full().bg(accent).with_spring(
                    "settings-bar-bottom",
                    SpringAnimation::new(second).to(bottom),
                    move |bar, bottom: f32| bar.top(dp(top)).h(dp((bottom - top).max(3.0))),
                ))
            },
        )
    }

    /// The rows of the open section, which scroll on their own.
    fn rows(&self, pad: f32) -> impl IntoElement + use<> {
        let at = self.section as usize;
        let content = div()
            .id(("settings-content", at))
            .size_full()
            .overflow_y_scrollbar()
            .child(div().px(dp(pad)).pb(dp(pad)).children(self.views[at].clone()));
        let content = div().size_full().child(content);
        div().flex_1().min_h_0().w_full().map(|rows| match self.turned {
            true => rows.child(motion::fade_in(("settings-section", at), content)),
            false => rows.child(content),
        })
    }
}

fn heading(id: &'static str, level: usize, text: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(level)
        .aria_label(text)
        .flex()
        .items_center()
        .h(dp(HEAD))
        .text_page_title()
        .child(text)
}

impl DialogView for SettingsDialog {
    const HAS_FOOTER: bool = false;
    const FILLS: bool = true;

    fn title(&self, _: &App) -> SharedString {
        "Settings".into()
    }

    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.entries[self.section as usize].clone())
    }

    fn width(&self) -> f32 {
        WIDTH
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, height) = window_size(window);
        let narrow = width < NARROW;
        let pad = Room::of(window).pad;
        let line = tokens(cx).border;
        let sections = self.sections(narrow, window, cx);
        let title = heading("settings-title", 1, "Settings");
        let rows = self.rows(pad);
        let body = div()
            .id("settings")
            .role(Role::Group)
            .aria_label("Settings")
            .track_focus(&self.ground)
            // The way in is also the way out.
            .on_action(|_: &OpenSettings, window, cx| window.close_dialog(cx))
            // The box around it has a line of its own.
            .h(dp(HEIGHT.min(height - 2.0 * MARGIN) - 2.0))
            .flex();
        if narrow {
            let head = div().flex().items_center().justify_between().child(title).child(close_cross());
            let above = div().flex_none().flex().flex_col().gap(dp(12.0)).border_b_1().border_color(line);
            return body
                .flex_col()
                .child(above.pt(dp(16.0)).px(dp(pad)).pb(dp(12.0)).child(head).child(sections))
                .child(rows);
        }
        let left = div().flex_none().w(dp(SECTIONS)).flex().flex_col().gap(dp(16.0)).p(dp(12.0)).pt(dp(20.0));
        let right = div().flex_1().min_w_0().flex().flex_col().gap(dp(8.0)).pt(dp(20.0));
        let head = div().flex_none().flex().items_center().justify_between().pl(dp(pad)).pr(dp(20.0));
        body.child(left.border_r_1().border_color(line).child(title.px(dp(14.0))).child(sections)).child(
            right.child(head.child(heading("section", 2, self.section.label())).child(close_cross())).child(rows),
        )
    }
}
