//! The tokens of `docs/design/MASTER.md`. This is the only file with literal
//! colours. They are written onto gpui-component's theme so that its controls
//! follow them, and the extra ones are read through [`tokens`].

use std::sync::{Arc, LazyLock};

use gpui_kit::component::theme::{Theme, ThemeColor, ThemeMode};
use gpui_kit::{Anchor, App, FontFeatures, Global, Hsla, Rems, Window, WindowAppearance, px, rems, rgb, rgba};
use udm_api::{Settings, TextScale, ThemeChoice};

/// Base rem size; gpui-component measures its controls in rems, so scaling it
/// scales text and controls together.
const BASE_FONT: f32 = 16.0;

/// In design pixels; see [`dp`].
pub const SIDEBAR_WIDTH: f32 = 208.0;
/// Content is at most this wide, and centred from there on.
pub const CONTENT_WIDTH: f32 = 960.0;

/// Colours that gpui-component has no slot for.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub background: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    pub muted: Hsla,
    pub foreground: Hsla,
    pub secondary: Hsla,
    pub border: Hsla,
    pub control_border: Hsla,
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub link: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub bar_here: Hsla,
    pub bar_download: Hsla,
    /// Kept versions: on this PC like `bar_here`, so a quieter tone of it.
    pub bar_kept: Hsla,
    pub bar_other: Hsla,
    /// Quiet tint and its ink for item tiles, picked by name.
    pub tiles: [(Hsla, Hsla); 6],
}

impl Global for Tokens {}

pub fn tokens(cx: &App) -> Tokens {
    *cx.global::<Tokens>()
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn light() -> Tokens {
    Tokens {
        background: hex(0xF6F8FB),
        surface: hex(0xFFFFFF),
        raised: hex(0xFFFFFF),
        muted: hex(0xEDF1F7),
        foreground: hex(0x0F172A),
        secondary: hex(0x475569),
        border: hex(0xD5DDE8),
        control_border: hex(0x75839A),
        primary: hex(0x2563EB),
        on_primary: hex(0xFFFFFF),
        link: hex(0x1D4ED8),
        success: hex(0x047857),
        warning: hex(0x9A4A05),
        danger: hex(0xB91C1C),
        bar_here: hex(0x0F766E),
        bar_download: hex(0xD97706),
        bar_kept: hex(0x4F9C94),
        bar_other: hex(0x6B7A90),
        tiles: [
            (hex(0xDBEAFE), hex(0x1E40AF)),
            (hex(0xCCFBF1), hex(0x115E59)),
            (hex(0xFEF3C7), hex(0x92400E)),
            (hex(0xEDE9FE), hex(0x5B21B6)),
            (hex(0xFFE4E6), hex(0x9F1239)),
            (hex(0xE2E8F0), hex(0x334155)),
        ],
    }
}

impl Tokens {
    /// Behind a row of a list under the pointer. Weaker than `muted`, so that the
    /// badges on the row stay visible.
    pub fn row_hover(&self) -> Hsla {
        self.surface.blend(self.muted.opacity(0.5))
    }
}

fn dark() -> Tokens {
    Tokens {
        background: hex(0x0B1120),
        surface: hex(0x131C2E),
        raised: hex(0x1B2740),
        muted: hex(0x1E2A42),
        foreground: hex(0xF1F5F9),
        secondary: hex(0xA3B1C6),
        border: hex(0x2A3852),
        control_border: hex(0x66768F),
        primary: hex(0x2F6BF0),
        on_primary: hex(0xFFFFFF),
        link: hex(0x7FB0FF),
        success: hex(0x4ADE9B),
        warning: hex(0xFBBF4A),
        danger: hex(0xFF8A8A),
        bar_here: hex(0x14A394),
        bar_download: hex(0xFBBF4A),
        bar_kept: hex(0x0F766A),
        bar_other: hex(0x7D8CA3),
        tiles: [
            (hex(0x1E3A6E), hex(0xBFD6FF)),
            (hex(0x0F3D3A), hex(0x99F6E4)),
            (hex(0x45330F), hex(0xFDE68A)),
            (hex(0x312653), hex(0xDDD6FE)),
            (hex(0x4A1D2C), hex(0xFECDD3)),
            (hex(0x26344D), hex(0xCBD5E1)),
        ],
    }
}

/// The colours of one theme, whatever is applied now: for a preview of it.
pub fn palette(dark_theme: bool) -> Tokens {
    if dark_theme { dark() } else { light() }
}

fn apply_colors(c: &mut ThemeColor, t: &Tokens, is_dark: bool) {
    let clear: Hsla = rgba(0x00000000).into();
    // Hover and pressed states shade towards the text colour.
    let shade = |color: Hsla, amount: f32| {
        let mut shaded = color;
        shaded.l = if is_dark { (color.l + amount).min(1.0) } else { (color.l - amount).max(0.0) };
        shaded
    };
    let on_primary = t.on_primary;
    let on_status = if is_dark { t.background } else { hex(0xFFFFFF) };

    c.background = t.background;
    c.foreground = t.foreground;
    c.border = t.border;
    c.input = t.control_border;
    c.ring = t.link;
    c.caret = t.foreground;
    c.selection = t.primary.opacity(0.35);
    c.muted = t.muted;
    c.muted_foreground = t.secondary;
    c.accent = t.muted;
    c.accent_foreground = t.foreground;
    c.popover = t.raised;
    c.popover_foreground = t.foreground;
    c.group_box = t.surface;
    c.group_box_foreground = t.foreground;
    c.overlay = rgba(if is_dark { 0x00000099 } else { 0x0F172A66 }).into();
    c.window_border = t.border;
    c.drag_border = t.primary;
    c.drop_target = t.primary.opacity(0.12);
    c.skeleton = t.border;

    c.primary = t.primary;
    c.primary_hover = shade(t.primary, 0.05);
    c.primary_active = shade(t.primary, 0.1);
    c.primary_foreground = on_primary;
    c.button_primary = c.primary;
    c.button_primary_hover = c.primary_hover;
    c.button_primary_active = c.primary_active;
    c.button_primary_foreground = on_primary;

    c.secondary = t.surface;
    c.secondary_hover = t.muted;
    c.secondary_active = shade(t.muted, 0.05);
    c.secondary_foreground = t.foreground;
    c.button = t.surface;
    c.button_hover = t.muted;
    c.button_active = shade(t.muted, 0.05);
    c.button_foreground = t.foreground;
    c.button_secondary = t.surface;
    c.button_secondary_hover = t.muted;
    c.button_secondary_active = c.button_active;
    c.button_secondary_foreground = t.foreground;

    c.link = t.link;
    c.link_hover = t.link;
    c.link_active = t.link;

    c.danger = t.danger;
    c.danger_hover = shade(t.danger, 0.05);
    c.danger_active = shade(t.danger, 0.1);
    c.danger_foreground = on_status;
    c.button_danger = c.danger;
    c.button_danger_hover = c.danger_hover;
    c.button_danger_active = c.danger_active;
    c.button_danger_foreground = on_status;
    c.success = t.success;
    c.success_hover = shade(t.success, 0.05);
    c.success_active = shade(t.success, 0.1);
    c.success_foreground = on_status;
    c.warning = t.warning;
    c.warning_hover = shade(t.warning, 0.05);
    c.warning_active = shade(t.warning, 0.1);
    c.warning_foreground = on_status;
    c.info = t.primary;
    c.info_hover = c.primary_hover;
    c.info_active = c.primary_active;
    c.info_foreground = on_primary;

    c.title_bar = t.surface;
    c.title_bar_border = t.border;
    c.sidebar = t.surface;
    c.sidebar_border = t.border;
    c.sidebar_foreground = t.foreground;
    c.sidebar_accent = t.muted;
    c.sidebar_accent_foreground = t.foreground;
    c.sidebar_primary = t.primary;
    c.sidebar_primary_foreground = on_primary;

    c.list = t.surface;
    c.list_hover = t.muted;
    c.list_active = t.muted;
    c.list_active_border = t.primary;

    c.tab = clear;
    c.tab_bar = clear;
    c.tab_foreground = t.secondary;
    c.tab_active = t.background;
    c.tab_active_foreground = t.foreground;

    c.switch = t.control_border;
    c.switch_thumb = hex(0xFFFFFF);
    c.progress_bar = t.primary;
    c.slider_bar = t.primary;
    c.slider_thumb = on_primary;
    c.scrollbar = clear;
    c.scrollbar_thumb = t.control_border.opacity(0.55);
    c.scrollbar_thumb_hover = t.control_border;
}

pub fn scale_factor(scale: TextScale) -> f32 {
    match scale {
        TextScale::Normal => 1.0,
        TextScale::Large => 1.15,
        TextScale::Larger => 1.3,
    }
}

/// What the theme was last built from, to do nothing when that did not change:
/// building it redraws every window.
#[derive(Clone, Copy, PartialEq)]
struct Applied(ThemeMode, TextScale, bool);

impl Global for Applied {}

pub fn init(cx: &mut App) {
    apply_parts(Applied(ThemeMode::Light, TextScale::Normal, false), cx);
}

/// Applies the user's appearance settings. `window` supplies the system theme.
pub fn apply(settings: &Settings, window: Option<&Window>, cx: &mut App) {
    let mode = match settings.theme {
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
        ThemeChoice::System => match window.map_or_else(|| cx.window_appearance(), |window| window.appearance()) {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            _ => ThemeMode::Light,
        },
    };
    let wanted = Applied(mode, settings.text_scale, settings.reduce_motion);
    if cx.try_global::<Applied>() != Some(&wanted) {
        apply_parts(wanted, cx);
    }
}

fn apply_parts(wanted: Applied, cx: &mut App) {
    cx.set_global(wanted);
    let Applied(mode, scale, reduce_motion) = wanted;
    let tokens = if mode.is_dark() { dark() } else { light() };
    cx.set_global(tokens);
    cx.set_reduce_motion(reduce_motion);
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        apply_colors(&mut theme.colors, &tokens, mode.is_dark());
        theme.radius = px(6.0);
        theme.radius_lg = px(10.0);
        theme.font_size = px(BASE_FONT * scale_factor(scale));
        theme.shadow = false;
        theme.focus_ring = true;
        // Away from the main actions of a page, which are at the top right.
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.width = px(382.0 * scale_factor(scale));
    });
}

/// A length in design pixels at normal text size; grows with the text.
pub fn dp(pixels: f32) -> Rems {
    rems(pixels / BASE_FONT)
}

/// The window's size in design pixels. Decide layouts from this rather than from
/// real pixels: larger text then behaves like a smaller window.
pub fn window_size(window: &Window) -> (f32, f32) {
    let scale = window.rem_size() / px(BASE_FONT);
    let size = window.viewport_size();
    (size.width / px(1.0) / scale, size.height / px(1.0) / scale)
}

/// Room around a page's content, in design pixels.
pub fn page_padding(window: &Window) -> f32 {
    match window_size(window).0 {
        width if width >= 1200.0 => 32.0,
        width if width < 720.0 => 16.0,
        _ => 24.0,
    }
}

/// The type scale of the design system.
pub trait TextRole: gpui_kit::Styled + Sized {
    fn text_page_title(self) -> Self {
        self.text_size(dp(24.0)).line_height(dp(32.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_section_title(self) -> Self {
        self.text_size(dp(16.0)).line_height(dp(24.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_item_name(self) -> Self {
        self.text_size(dp(15.0)).line_height(dp(22.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_body(self) -> Self {
        self.text_size(dp(14.0)).line_height(dp(21.0))
    }
    fn text_support(self) -> Self {
        self.text_size(dp(13.0)).line_height(dp(19.0))
    }
    fn text_badge(self) -> Self {
        self.text_size(dp(12.0)).line_height(dp(16.0)).font_weight(gpui_kit::FontWeight::MEDIUM)
    }
    /// Digits of equal width, for numbers that change or stand in a column.
    fn tabular(self) -> Self {
        static TABULAR: LazyLock<FontFeatures> =
            LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".to_string(), 1)])));
        self.font_features(TABULAR.clone())
    }
}

impl<T: gpui_kit::Styled> TextRole for T {}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let luminance = |color: Hsla| {
            let rgb = color.to_rgb();
            let channel = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            0.2126 * channel(rgb.r) + 0.7152 * channel(rgb.g) + 0.0722 * channel(rgb.b)
        };
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_pairs_stay_readable_in_both_themes() {
        for t in [light(), dark()] {
            for ground in [t.background, t.surface, t.raised] {
                for ink in [t.foreground, t.secondary, t.link, t.success, t.warning, t.danger] {
                    assert!(contrast(ink, ground) >= 4.5);
                }
                assert!(contrast(t.control_border, ground) >= 3.0);
            }
            assert!(contrast(t.on_primary, t.primary) >= 4.5);
            for bar in [t.bar_here, t.bar_download, t.bar_kept, t.bar_other] {
                assert!(contrast(bar, t.surface) >= 3.0);
            }
            assert!(contrast(t.bar_here, t.bar_kept) >= 1.5, "told apart side by side");
            for (tint, ink) in t.tiles {
                assert!(contrast(ink, tint) >= 4.5);
            }
        }
    }
}
