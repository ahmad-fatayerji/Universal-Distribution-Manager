//! The colours, type and measures of `docs/design/MASTER.md`, which follow Veil
//! (`veil-theme`). This is the only file with literal colours. The tokens are
//! written onto gpui-component's theme so that its controls follow them, and are
//! read through [`tokens`].

use std::sync::{Arc, LazyLock};

use gpui_kit::component::Edges;
use gpui_kit::component::theme::{Theme, ThemeColor, ThemeMode};
use gpui_kit::{
    Anchor, App, BoxShadow, FontFeatures, Global, Hsla, Rems, Rgba, Window, WindowAppearance, point, px, rems, rgb,
    rgba,
};
use udm_api::{Settings, TextScale, ThemeChoice};

use crate::system::{AccentPalette, System};

/// Base rem size; gpui-component measures its controls in rems, so scaling it
/// scales text and controls together.
const BASE_FONT: f32 = 16.0;

/// Content is at most this wide, and centred from there on.
pub const CONTENT_WIDTH: f32 = 760.0;
/// The side panel.
pub const PANEL_WIDTH: f32 = 300.0;
pub const TITLE_BAR: f32 = 40.0;
pub const STATUS_BAR: f32 = 36.0;

pub const FONT_UI: &str = "Segoe UI Variable Text";
pub const FONT_DISPLAY: &str = "Segoe UI Variable Display";
pub const FONT_MONO: &str = "Cascadia Code";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    pub bg: Hsla,
    pub surface: Hsla,
    pub surface_raised: Hsla,
    pub surface_sunken: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub on_accent: Hsla,
    pub accent_soft: Hsla,
    pub danger: Hsla,
    pub danger_hover: Hsla,
    pub on_danger: Hsla,
    pub caption_close: Hsla,
    pub on_caption_close: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub scrim: Hsla,
}

impl Global for Tokens {}

pub fn tokens(cx: &App) -> Tokens {
    *cx.global::<Tokens>()
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn alpha(value: u32) -> Hsla {
    rgba(value).into()
}

fn light() -> Tokens {
    Tokens {
        dark: false,
        bg: hex(0xF3F3F3),
        surface: hex(0xFFFFFF),
        surface_raised: hex(0xFFFFFF),
        surface_sunken: hex(0xEBEBEB),
        fg: hex(0x1A1A1A),
        fg_muted: hex(0x5C5C5C),
        border: hex(0xE5E5E5),
        border_strong: hex(0xD1D1D1),
        hover: alpha(0x0000000A),
        pressed: alpha(0x00000012),
        accent: hex(0x0F62D6),
        accent_hover: hex(0x0D55BB),
        on_accent: hex(0xFFFFFF),
        accent_soft: hex(0xE8F0FC),
        danger: hex(0xC42B1C),
        danger_hover: hex(0xA92416),
        on_danger: hex(0xFFFFFF),
        caption_close: hex(0xC42B1C),
        on_caption_close: hex(0xFFFFFF),
        success: hex(0x0F7B0F),
        warning: hex(0x9D5D00),
        scrim: alpha(0x00000066),
    }
}

fn dark() -> Tokens {
    Tokens {
        dark: true,
        bg: hex(0x1C1C1C),
        surface: hex(0x242424),
        surface_raised: hex(0x2C2C2C),
        surface_sunken: hex(0x171717),
        fg: hex(0xF0F0F0),
        fg_muted: hex(0xA8A8A8),
        border: hex(0x333333),
        border_strong: hex(0x454545),
        hover: alpha(0xFFFFFF0F),
        pressed: alpha(0xFFFFFF17),
        accent: hex(0x6EA8FF),
        accent_hover: hex(0x8CBAFF),
        on_accent: hex(0x0B1A33),
        accent_soft: hex(0x1F2F47),
        danger: hex(0xFF99A4),
        danger_hover: hex(0xFFB3BB),
        on_danger: hex(0x2B0A0E),
        caption_close: hex(0xC42B1C),
        on_caption_close: hex(0xFFFFFF),
        success: hex(0x6CCB5F),
        warning: hex(0xFCE100),
        scrim: alpha(0x00000099),
    }
}

/// The tokens of one theme with the Windows accent, if there is one.
pub fn palette(dark_theme: bool, accent: Option<&AccentPalette>) -> Tokens {
    let mut t = if dark_theme { dark() } else { light() };
    if let Some(accent) = accent {
        let shades = accent_shades(accent, dark_theme);
        let color = |[r, g, b]: Color| Hsla::from(Rgba { r: channel(r), g: channel(g), b: channel(b), a: 1.0 });
        t.accent = color(shades.accent);
        t.accent_hover = color(shades.accent_hover);
        t.on_accent = color(shades.on_accent);
        t.accent_soft = color(shades.accent_soft);
    }
    t
}

type Color = [u8; 3];

fn channel(value: u8) -> f32 {
    f32::from(value) / 255.0
}

struct Shades {
    accent: Color,
    accent_hover: Color,
    on_accent: Color,
    accent_soft: Color,
}

/// Veil's `accent_shades` for the Windows accent: Windows uses Dark1 as the
/// accent in light mode and Light2 in dark mode, and both are moved until text
/// in them has 4.5:1. Unlike Veil it is measured against the darkest light and
/// the lightest dark surface text sits on, not only the window.
fn accent_shades(ramp: &AccentPalette, dark_theme: bool) -> Shades {
    const WHITE: Color = [0xFF; 3];
    const BLACK: Color = [0x00; 3];
    if dark_theme {
        let ink: Color = [0x11; 3];
        let readable_on_surface = readable(ramp[1], WHITE, [0x2C; 3]);
        let accent = readable(readable_on_surface, WHITE, ink);
        Shades {
            accent,
            accent_hover: mix(accent, WHITE, 0.16),
            on_accent: ink,
            accent_soft: mix([0x1C; 3], accent, 0.22),
        }
    } else {
        let accent = readable(ramp[4], BLACK, [0xF3; 3]);
        Shades {
            accent,
            accent_hover: mix(accent, BLACK, 0.14),
            on_accent: WHITE,
            accent_soft: mix(WHITE, accent, 0.12),
        }
    }
}

/// Each channel moved `amount` toward `other`.
fn mix(color: Color, other: Color, amount: f64) -> Color {
    let at = |i: usize| {
        let (a, b) = (f64::from(color[i]), f64::from(other[i]));
        (a + (b - a) * amount + 0.5).floor().clamp(0.0, 255.0) as u8
    };
    [at(0), at(1), at(2)]
}

fn luminance(color: Color) -> f64 {
    let [r, g, b] = color.map(|value| {
        let c = f64::from(value) / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: Color, b: Color) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Moves `color` toward `target` until it reaches 4.5:1 against `against`.
fn readable(color: Color, target: Color, against: Color) -> Color {
    (0..=25)
        .map(|step| mix(color, target, f64::from(step) * 0.04))
        .find(|candidate| contrast(*candidate, against) >= 4.5)
        .unwrap_or(target)
}

impl Tokens {
    /// Behind a row or a flat button under the pointer.
    pub fn row_hover(&self) -> Hsla {
        self.surface.blend(self.hover)
    }

    /// The surface of a group of rows inside a dialog: Veil's settings card.
    pub fn raised_card(&self) -> Hsla {
        self.surface_raised.blend(self.fg.opacity(0.02))
    }

    /// The overlay for a hovered control, `amount` of the way in.
    pub fn hover_fill(&self, amount: f32) -> Hsla {
        let hover = if self.dark { self.pressed } else { self.hover };
        hover.opacity(amount)
    }

    /// The brand mark behind Home. Fainter than Veil's V, because it is two filled
    /// shapes rather than strokes.
    pub fn watermark(&self) -> Hsla {
        self.accent.opacity(if self.dark { 0.055 } else { 0.05 })
    }

    /// Neutral button fills (normal, hover, pressed). In the dark theme buttons
    /// sit on raised cards, so they start a step above them.
    pub fn button_fills(&self) -> (Hsla, Hsla, Hsla) {
        let base = if self.dark { self.surface_raised.blend(self.fg.opacity(0.05)) } else { self.surface };
        (base, base.blend(self.fg.opacity(0.05)), base.blend(self.fg.opacity(0.08)))
    }

    /// Under menus, dialogs and a card under the pointer; nothing else has one.
    pub fn shadow(&self, depth: f32) -> Vec<BoxShadow> {
        let ink: Hsla = alpha(if self.dark { 0x00000066 } else { 0x00000024 });
        vec![BoxShadow {
            color: ink,
            offset: point(px(0.), px(depth)),
            blur_radius: px(depth * 3.),
            spread_radius: px(0.),
            inset: false,
        }]
    }

    /// The ring of the keyboard focus around something we draw ourselves.
    pub fn focus_ring(&self) -> Vec<BoxShadow> {
        self.ring(false)
    }

    /// The same inside the edge, for rows that touch each other.
    pub fn focus_ring_inside(&self) -> Vec<BoxShadow> {
        self.ring(true)
    }

    fn ring(&self, inset: bool) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.accent,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset,
        }]
    }
}

fn apply_colors(c: &mut ThemeColor, t: &Tokens) {
    let clear: Hsla = alpha(0x00000000);
    let (button, button_hover, button_active) = t.button_fills();

    c.background = t.bg;
    c.foreground = t.fg;
    c.border = t.border;
    c.input = t.border_strong;
    c.ring = t.accent;
    c.caret = t.fg;
    c.selection = t.accent.opacity(0.3);
    c.muted = t.surface_sunken;
    c.muted_foreground = t.fg_muted;
    // gpui-component halves this for ghost buttons in the dark theme, so it gets
    // the stronger overlay to keep hover visible.
    c.accent = if t.dark { t.pressed } else { t.hover };
    c.accent_foreground = t.fg;
    c.popover = t.surface_raised;
    c.popover_foreground = t.fg;
    c.group_box = t.surface;
    c.group_box_foreground = t.fg;
    c.overlay = t.scrim;
    c.window_border = t.border_strong;
    c.drag_border = t.accent;
    c.drop_target = t.accent.opacity(0.12);
    c.skeleton = t.border;

    c.primary = t.accent;
    c.primary_hover = t.accent_hover;
    c.primary_active = t.accent_hover;
    c.primary_foreground = t.on_accent;
    c.button_primary = t.accent;
    c.button_primary_hover = t.accent_hover;
    c.button_primary_active = t.accent_hover;
    c.button_primary_foreground = t.on_accent;

    c.secondary = button;
    c.secondary_hover = button_hover;
    c.secondary_active = button_active;
    c.secondary_foreground = t.fg;
    c.button = button;
    c.button_hover = button_hover;
    c.button_active = button_active;
    c.button_foreground = t.fg;
    c.button_secondary = button;
    c.button_secondary_hover = button_hover;
    c.button_secondary_active = button_active;
    c.button_secondary_foreground = t.fg;

    c.link = t.accent;
    c.link_hover = t.accent_hover;
    c.link_active = t.accent_hover;

    c.danger = t.danger;
    c.danger_hover = t.danger_hover;
    c.danger_active = t.danger_hover;
    c.danger_foreground = t.on_danger;
    c.button_danger = t.danger;
    c.button_danger_hover = t.danger_hover;
    c.button_danger_active = t.danger_hover;
    c.button_danger_foreground = t.on_danger;
    c.success = t.success;
    c.success_hover = t.success;
    c.success_active = t.success;
    c.success_foreground = t.bg;
    c.warning = t.warning;
    c.warning_hover = t.warning;
    c.warning_active = t.warning;
    c.warning_foreground = t.bg;
    c.info = t.accent;
    c.info_hover = t.accent_hover;
    c.info_active = t.accent_hover;
    c.info_foreground = t.on_accent;

    c.title_bar = t.surface_sunken;
    c.title_bar_border = t.border;

    c.list = t.surface;
    c.list_hover = t.hover;
    c.list_active = t.accent_soft;
    c.list_active_border = t.accent;

    c.tab = clear;
    c.tab_bar = clear;
    c.tab_foreground = t.fg_muted;
    c.tab_active = t.bg;
    c.tab_active_foreground = t.fg;

    c.switch = t.border_strong;
    c.switch_thumb = t.surface;
    c.progress_bar = t.accent;
    c.slider_bar = t.accent;
    c.slider_thumb = t.accent;
    c.scrollbar = clear;
    c.scrollbar_thumb = t.fg_muted.opacity(0.35);
    c.scrollbar_thumb_hover = t.fg_muted.opacity(0.6);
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
struct Applied {
    mode: ThemeMode,
    scale: TextScale,
    reduce_motion: bool,
    accent: Option<AccentPalette>,
}

impl Global for Applied {}

pub fn init(cx: &mut App) {
    cx.set_global(System::default());
    apply_parts(Applied { mode: ThemeMode::Light, scale: TextScale::Normal, reduce_motion: false, accent: None }, cx);
}

/// What Windows says about colour and motion, and whether that is news. It takes
/// effect with the next [`apply`].
pub fn set_system(system: System, cx: &mut App) -> bool {
    let news = cx.try_global::<System>() != Some(&system);
    cx.set_global(system);
    news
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
    let system = *cx.global::<System>();
    let wanted = Applied {
        mode,
        scale: settings.text_scale,
        reduce_motion: settings.reduce_motion || system.reduce_motion,
        accent: system.accent,
    };
    if cx.try_global::<Applied>() != Some(&wanted) {
        apply_parts(wanted, cx);
    }
}

fn apply_parts(wanted: Applied, cx: &mut App) {
    cx.set_global(wanted);
    let t = palette(wanted.mode.is_dark(), wanted.accent.as_ref());
    cx.set_global(t);
    cx.set_reduce_motion(wanted.reduce_motion);
    Theme::change(wanted.mode, None, cx);
    Theme::update(cx, |theme| {
        apply_colors(&mut theme.colors, &t);
        theme.font_family = FONT_UI.into();
        theme.mono_font_family = FONT_MONO.into();
        theme.radius = px(6.0);
        theme.radius_lg = px(8.0);
        theme.font_size = px(BASE_FONT * scale_factor(wanted.scale));
        theme.shadow = false;
        theme.focus_ring = true;
        let scale = scale_factor(wanted.scale);
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.width = px(360.0 * scale);
        // Above the status bar, which goes on saying what is running.
        theme.notification.margins = Edges {
            top: px((TITLE_BAR + 12.0) * scale),
            bottom: px((STATUS_BAR + 12.0) * scale),
            ..Edges::all(px(12.0 * scale))
        };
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
    if window_size(window).0 >= 1200.0 { 32.0 } else { 24.0 }
}

/// The type roles of the design system.
pub trait TextRole: gpui_kit::Styled + Sized {
    fn text_home_title(self) -> Self {
        self.font_family(FONT_DISPLAY)
            .text_size(dp(28.0))
            .line_height(dp(36.0))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    /// Page and dialog titles.
    fn text_page_title(self) -> Self {
        self.font_family(FONT_DISPLAY)
            .text_size(dp(20.0))
            .line_height(dp(28.0))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_card_title(self) -> Self {
        self.text_size(dp(16.0)).line_height(dp(22.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_section_title(self) -> Self {
        self.text_size(dp(14.0)).line_height(dp(20.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    /// The name of a row.
    fn text_item_name(self) -> Self {
        self.text_size(dp(14.0)).line_height(dp(20.0)).font_weight(gpui_kit::FontWeight::MEDIUM)
    }
    fn text_body(self) -> Self {
        self.text_size(dp(14.0)).line_height(dp(20.0))
    }
    /// Muted lines and segmented controls.
    fn text_support(self) -> Self {
        self.text_size(dp(13.0)).line_height(dp(20.0))
    }
    /// Tabs, the status bar and values at the right.
    fn text_small(self) -> Self {
        self.text_size(dp(12.0)).line_height(dp(16.0))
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

    fn bytes(color: Hsla) -> Color {
        let color = color.to_rgb();
        [color.r, color.g, color.b].map(|c| (c * 255.0).round() as u8)
    }

    fn ratio(a: Hsla, b: Hsla) -> f64 {
        contrast(bytes(a), bytes(b))
    }

    /// The Windows Personalisation colour grid.
    const WINDOWS_COLORS: [u32; 48] = [
        0xffb900, 0xff8c00, 0xf7630c, 0xca5010, 0xda3b01, 0xef6950, 0xd13438, 0xff4343, 0xe74856, 0xe81123, 0xea005e,
        0xc30052, 0xe3008c, 0xbf0077, 0xc239b3, 0x9a0089, 0x0078d4, 0x0063b1, 0x8e8cd8, 0x6b69d6, 0x8764b8, 0x744da9,
        0xb146c2, 0x881798, 0x0099bc, 0x2d7d9a, 0x00b7c3, 0x038387, 0x00b294, 0x018574, 0x00cc6a, 0x10893e, 0x7a7574,
        0x5d5a58, 0x68768a, 0x515c6b, 0x567c73, 0x486860, 0x498205, 0x107c10, 0x767676, 0x4c4a48, 0x69797e, 0x4a5459,
        0x647c64, 0x525e54, 0x847545, 0x7e735f,
    ];

    fn check(t: Tokens, accent: u32) {
        for ground in [t.bg, t.surface, t.surface_raised] {
            for ink in [t.fg, t.fg_muted, t.accent, t.danger] {
                assert!(ratio(ink, ground) >= 4.5, "text of {accent:06x}, dark {}", t.dark);
            }
        }
        assert!(ratio(t.on_accent, t.accent) >= 4.5, "{accent:06x}");
        assert!(ratio(t.on_danger, t.danger) >= 4.5);
        assert!(ratio(t.accent, t.accent_soft) >= 3.0, "the glyph on its tile, {accent:06x}");
        assert!(ratio(t.on_caption_close, t.caption_close) >= 4.5);
    }

    #[test]
    fn text_stays_readable_with_every_windows_accent() {
        for dark_theme in [false, true] {
            check(palette(dark_theme, None), 0);
            for accent in WINDOWS_COLORS {
                let [_, r, g, b] = accent.to_be_bytes();
                check(palette(dark_theme, Some(&[[r, g, b]; 7])), accent);
            }
        }
    }

    #[test]
    fn the_windows_ramp_gives_dark1_in_light_and_light2_in_dark() {
        let ramp: AccentPalette = [
            [0xfb, 0x9d, 0x8b],
            [0xf4, 0x67, 0x62],
            [0xef, 0x27, 0x33],
            [0xe8, 0x11, 0x23],
            [0xd2, 0x0e, 0x1e],
            [0x9e, 0x09, 0x12],
            [0x6f, 0x03, 0x06],
        ];
        // Already readable, so the light accent is Dark1 as it is.
        assert_eq!(bytes(palette(false, Some(&ramp)).accent), [0xd2, 0x0e, 0x1e]);
        let dark = bytes(palette(true, Some(&ramp)).accent);
        assert!(dark[0] >= 0xf4 && dark[1] >= 0x67, "Light2, lifted where needed: {dark:?}");
    }
}
