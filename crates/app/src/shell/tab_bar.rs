//! The title bar: Home, one tab for each thing that is open, the two buttons for
//! a new one, People and the window controls.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Shell;
use super::tabs::Tab;
use super::window_controls::window_controls;
use crate::nav::{self, Dialog, Panel, PatchSides, Place};
use crate::theme::{TITLE_BAR, TextRole as _, Tokens, dp, tokens, window_size};
use crate::ui::{IconButton, icon, key_hint};

/// The frame every tab has, so that choosing one moves nothing.
fn frame(active: bool, t: &Tokens) -> Div {
    let (accent, bg, hover, fg) = (t.accent, t.bg, t.hover, t.fg);
    div()
        .h(dp(32.))
        .rounded_t(px(8.))
        .border_t_1()
        .border_l_1()
        .border_r_1()
        .border_color(accent.opacity(if active { 0.85 } else { 0. }))
        .when(active, |tab| tab.bg(bg))
        .when(!active, |tab| tab.hover(move |s| s.bg(hover).text_color(fg).border_color(accent.opacity(0.28))))
}

/// What it does and its shortcut, in the measures of the app's other rows.
fn menu_row(glyph: IconName, label: &'static str, keys: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let t = tokens(cx);
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(dp(10.))
            .h(dp(32.))
            .text_support()
            .child(icon(glyph, 16., t.fg_muted))
            .child(div().flex_1().pr(dp(24.)).child(label))
            .child(key_hint(keys, &t))
    })
    .accessibility_label(label)
}

impl Shell {
    pub(super) fn label(&self, place: &Place, cx: &App) -> SharedString {
        match place {
            Place::Home => "Home".into(),
            Place::Folder { id, .. } => {
                let store = crate::app::store(cx);
                store.read(cx).item(*id).map_or_else(|| "Folder".into(), |item| item.name.clone().into())
            }
            Place::NewPatch(_) => "New patch".into(),
            Place::ApplyPatch { file } => file
                .as_deref()
                .and_then(|file| file.file_name())
                .map_or_else(|| "Apply a patch".into(), |name| name.to_string_lossy().into_owned().into()),
        }
    }

    fn tab(&self, at: usize, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let active = at == self.tabs.active();
        let key = tab.key;
        let label = self.label(&tab.place, cx);
        let details = match &tab.place {
            Place::Folder { id, .. } => {
                let store = crate::app::store(cx);
                store.read(cx).item(*id).map(|item| item.path.display().to_string())
            }
            Place::ApplyPatch { file: Some(file) } => Some(file.display().to_string()),
            _ => None,
        };
        let tooltip: SharedString = details.map_or_else(|| label.clone(), |path| format!("{label}\n{path}").into());
        let group: SharedString = format!("tab-{key}").into();
        let ring = t.focus_ring_inside();
        let close = div()
            .flex_none()
            .mr(dp(4.))
            .opacity(if active { 1. } else { 0. })
            .group_hover(group.clone(), |s| s.opacity(1.))
            .child(
                IconButton::new(("close-tab", key), IconName::X, format!("Close {label}"))
                    .tooltip("Close (Ctrl+W)")
                    .small()
                    .tab_stop(active)
                    .on_click(cx.listener(move |shell, _, window, cx| shell.close_key(key, window, cx))),
            );
        frame(active, &t)
            .group(group)
            .relative()
            .flex()
            .items_center()
            .w(dp(200.))
            .flex_shrink(1.)
            .min_w(dp(112.))
            .when(active, |tab| tab.flex_shrink_0())
            .text_color(if active { t.fg } else { t.fg_muted })
            .child(
                div()
                    .id(("tab", key))
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .focusable()
                    .tab_stop(true)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .pl(dp(12.))
                    .pr(dp(4.))
                    .rounded_t(px(8.))
                    .text_size(dp(12.))
                    .when(active, |tab| tab.font_weight(FontWeight::MEDIUM))
                    .focus_visible(move |s| s.shadow(ring))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .on_click(cx.listener(move |shell, _, window, cx| shell.activate_key(key, window, cx)))
                    .child(div().min_w_0().truncate().child(label))
                    .test_support(),
            )
            .child(close)
            .on_mouse_up(MouseButton::Middle, cx.listener(move |shell, _, window, cx| shell.close_key(key, window, cx)))
            .into_any_element()
    }

    fn home_tab(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = tokens(cx);
        let active = self.tabs.active() == 0;
        let ring = t.focus_ring_inside();
        frame(active, &t)
            .id("home-tab")
            .role(Role::Tab)
            .aria_label("Home")
            .aria_selected(active)
            .focusable()
            .tab_stop(true)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .w(dp(40.))
            .mr(dp(2.))
            .focus_visible(move |s| s.shadow(ring))
            .child(icon(IconName::House, 16., if active { t.accent } else { t.fg_muted }))
            .tooltip(|window, cx| Tooltip::new("Home").build(window, cx))
            .on_click(cx.listener(|shell, _, window, cx| shell.go(Place::Home, window, cx)))
            .test_support()
    }

    pub(super) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = tokens(cx);
        let tabs: Vec<AnyElement> =
            self.tabs.all().iter().enumerate().skip(1).map(|(at, tab)| self.tab(at, tab, cx)).collect();
        let new_tab = div()
            .flex()
            .flex_none()
            .items_center()
            .h(dp(32.))
            .gap(dp(2.))
            .ml(dp(6.))
            .child(
                IconButton::new("new-tab", IconName::Plus, "New patch")
                    .tooltip("New patch (Ctrl+N)")
                    .small()
                    .turn_on_hover(std::f32::consts::FRAC_PI_2)
                    .on_click(|_, window, cx| nav::new_patch(PatchSides::default(), window, cx)),
            )
            .child(
                Button::new("more-tabs")
                    .ghost()
                    .small()
                    .size(dp(28.))
                    .icon(icon(IconName::ChevronDown, 14., t.fg_muted))
                    .accessibility_label("Apply a patch or add a folder")
                    .dropdown_menu(|menu, _, _| {
                        menu.item(
                            menu_row(IconName::PackageOpen, "Apply a patch…", "Ctrl+O")
                                .on_click(|_, window, cx| nav::apply_patch(None, window, cx)),
                        )
                        .item(
                            menu_row(IconName::FolderPlus, "Add a folder…", "Ctrl+D").on_click(|_, window, cx| {
                                nav::open_dialog(Dialog::AddFolder { path: None }, window, cx)
                            }),
                        )
                    }),
            );
        div()
            .id("title-bar")
            .flex_none()
            .flex()
            .items_end()
            .h(dp(TITLE_BAR))
            .pl(dp(8.))
            .bg(t.surface_sunken)
            .child(self.home_tab(cx))
            .child(
                div()
                    .id("tab-strip")
                    .role(Role::TabList)
                    .aria_label("Open tabs")
                    .flex()
                    .items_end()
                    .gap(dp(2.))
                    .min_w_0()
                    .flex_shrink(1.)
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            )
            .child(new_tab)
            // What is left is where the window is dragged.
            .child(
                div()
                    .flex_1()
                    .min_w(dp(48.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(dp(8.))
                    .text_size(dp(12.))
                    .text_color(t.fg_muted)
                    .window_control_area(WindowControlArea::Drag)
                    .when(self.is_sample && window_size(window).0 >= 900., |spacer| {
                        spacer.child(div().truncate().child("Sample data"))
                    }),
            )
            .child(
                div().flex_none().flex().items_center().h_full().pr(dp(4.)).child(
                    IconButton::new("people", IconName::Users, "People")
                        .pressed(self.panel == Some(Panel::People))
                        .dot(self.people_news)
                        .on_click(|_, window, cx| nav::toggle_panel(Panel::People, window, cx)),
                ),
            )
            .child(window_controls(window, cx))
    }
}
