//! The colours, type and measures of `docs/design/MASTER.md`. This is the only
//! file with literal colours. The tokens are written onto gpui-component's theme
//! so that its controls follow them, and are read through [`tokens`].

use std::sync::{Arc, LazyLock};

use gpui_kit::component::Edges;
use gpui_kit::component::theme::{Theme, ThemeColor, ThemeMode};
use gpui_kit::{
    Anchor, App, BoxShadow, FontFeatures, Global, Hsla, Rems, Rgba, Window, WindowAppearance, point, px, rems, rgb,
    rgba,
};
use udm_api::{AccentChoice, Settings, TextScale, ThemeChoice};

use crate::system::{AccentPalette, System};

/// Base rem size; gpui-component measures its controls in rems, so scaling it
/// scales text and controls together.
const BASE_FONT: f32 = 16.0;

/// Content is at most this wide, and centred from there on.
pub const CONTENT_WIDTH: f32 = 760.0;
pub const TITLE_BAR: f32 = 44.0;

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
    /// Neutral buttons, inputs and the chosen segment.
    pub button: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    /// Entries that are off, hollow marks.
    pub fg_faint: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub on_accent: Hsla,
    /// Text in the accent colour.
    pub accent_text: Hsla,
    pub danger: Hsla,
    pub danger_hover: Hsla,
    pub on_danger: Hsla,
    pub caption_close: Hsla,
    pub on_caption_close: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub scrim: Hsla,
    /// The old piece of the folder.
    pub piece_old: Hsla,
    /// Rows on Home; lets the faint logo through.
    pub panel: Hsla,
    /// Icon tiles.
    pub tile: Hsla,
    /// The disc of a person.
    pub face: Hsla,
    /// What the accent marks without shouting: the button that gets a version, the
    /// open section of the settings.
    pub tint: Hsla,
    pub tint_hover: Hsla,
    pub tint_border: Hsla,
    /// Words and glyphs on a tint: the accent, moved until it is readable there.
    pub on_tint: Hsla,
    /// The new piece of the folder, and the whole one.
    pub piece: Hsla,
    /// The new piece of the folder under the pointer.
    pub piece_hover: Hsla,
    /// The old piece under the pointer.
    pub piece_old_hover: Hsla,
    /// A stitch that is not sewn.
    pub hole: Hsla,
    /// A seam that is done.
    pub calm: Hsla,
    /// The small chain of versions.
    pub thread: Hsla,
    /// The faint logo on the window.
    pub ghost: Hsla,
    /// The faint logo inside a folder.
    pub ghost_surface: Hsla,
}

impl Global for Tokens {}

pub fn tokens(cx: &App) -> Tokens {
    *cx.global::<Tokens>()
}

type Color = [u8; 3];

fn channel(value: u8) -> f32 {
    f32::from(value) / 255.0
}

fn color([r, g, b]: Color) -> Hsla {
    Rgba { r: channel(r), g: channel(g), b: channel(b), a: 1.0 }.into()
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn alpha(value: u32) -> Hsla {
    rgba(value).into()
}

const fn bytes_of(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    [r, g, b]
}

/// The accent, the ink on it and the colour of text in it.
#[derive(Clone, Copy)]
struct Accent {
    accent: Color,
    on: Color,
    text: Color,
}

const fn accent(accent: u32, on: u32, text: u32) -> Accent {
    Accent { accent: bytes_of(accent), on: bytes_of(on), text: bytes_of(text) }
}

/// The named accents, dark theme first. "Like Windows" is worked out from the
/// ramp; without one it is Graphite.
fn named(choice: AccentChoice, dark_theme: bool) -> Accent {
    let [dark, light] = match choice {
        AccentChoice::Graphite | AccentChoice::Windows => {
            [accent(0xF0F0F0, 0x1A1A1A, 0xF0F0F0), accent(0x1B1B1B, 0xFFFFFF, 0x1B1B1B)]
        }
        AccentChoice::Teal => [accent(0x4FD1C0, 0x00201C, 0x6ADCCC), accent(0x00756A, 0xFFFFFF, 0x00695F)],
        AccentChoice::SlateBlue => [accent(0x6CB8FF, 0x00223D, 0x8CC8FF), accent(0x0063B1, 0xFFFFFF, 0x005A9E)],
        AccentChoice::Moss => [accent(0x9BD67A, 0x10240A, 0xAEE092), accent(0x3A7A1C, 0xFFFFFF, 0x336B19)],
        AccentChoice::Amber => [accent(0xF5B461, 0x2B1A00, 0xF8C27E), accent(0x9A5200, 0xFFFFFF, 0x8A4A00)],
    };
    if dark_theme { dark } else { light }
}

const BLACK: Color = [0x00; 3];
const WHITE: Color = [0xFF; 3];

/// The accent of Windows, in the very shade that Windows fills its own buttons
/// with: Light2 in dark mode, Dark1 in light mode. The text on it is Windows' own,
/// black or white, unless that cannot be read there; one of the two always can, so
/// the shade itself stays. Only text written *in* the accent is moved until it has
/// 4.5:1 on the window.
fn windows(ramp: &AccentPalette, dark_theme: bool) -> Accent {
    // The lightest dark surface and the darkest light one that text sits on.
    let (shade, own, other, toward, ground) =
        if dark_theme { (ramp[1], BLACK, WHITE, WHITE, [0x2C; 3]) } else { (ramp[4], WHITE, BLACK, BLACK, [0xF3; 3]) };
    let on = if contrast(own, shade) >= 4.5 { own } else { other };
    let text = (0..=25)
        .map(|step| mix(shade, toward, f64::from(step) * 0.04))
        .find(|&c| contrast(c, ground) >= 4.5)
        .unwrap_or(toward);
    Accent { accent: shade, on, text }
}

/// The accent under the pointer: a step into the window behind it, or away from
/// the text on it where that step would take too much from the text.
fn hovered(a: Accent, bg: Color) -> Color {
    let into = mix(a.accent, bg, 0.08);
    if contrast(a.on, into) >= 4.5 {
        return into;
    }
    let away = if contrast(a.on, BLACK) > contrast(a.on, WHITE) { BLACK } else { WHITE };
    mix(a.accent, away, 0.08)
}

struct Neutral {
    bg: Color,
    surface: Color,
    raised: Color,
    sunken: Color,
    button: Color,
    fg: Color,
    muted: Color,
    faint: Color,
    border: Color,
    border_strong: Color,
}

fn neutral(dark_theme: bool) -> Neutral {
    let values: [u32; 10] = if dark_theme {
        [0x1C1C1C, 0x242424, 0x2C2C2C, 0x171717, 0x2F2F2F, 0xF0F0F0, 0xA8A8A8, 0x9A9A9A, 0x333333, 0x454545]
    } else {
        [0xF3F3F3, 0xFFFFFF, 0xFFFFFF, 0xEBEBEB, 0xFFFFFF, 0x1A1A1A, 0x5C5C5C, 0x696969, 0xE5E5E5, 0xD1D1D1]
    };
    let [bg, surface, raised, sunken, button, fg, muted, faint, border, border_strong] = values.map(bytes_of);
    Neutral { bg, surface, raised, sunken, button, fg, muted, faint, border, border_strong }
}

/// The tokens of one theme with one accent. `ramp` is the Windows accent, if
/// Windows has one.
pub fn palette(dark_theme: bool, choice: AccentChoice, ramp: Option<&AccentPalette>) -> Tokens {
    let n = neutral(dark_theme);
    let a = match (choice, ramp) {
        (AccentChoice::Windows, Some(ramp)) => windows(ramp, dark_theme),
        _ => named(choice, dark_theme),
    };
    // Derived tones are mixed from the neutrals and the accent, so that they follow
    // both. On white the accent needs less to be seen than on dark grey.
    let tone = |of: Color, into: Color, amount: f64| color(mix(into, of, amount));
    let amount = |dark: f64, light: f64| if dark_theme { dark } else { light };
    let piece = mix(n.surface, a.accent, 0.035);
    let tint_hover = mix(n.surface, a.accent, amount(0.20, 0.15));
    Tokens {
        dark: dark_theme,
        bg: color(n.bg),
        surface: color(n.surface),
        surface_raised: color(n.raised),
        surface_sunken: color(n.sunken),
        button: color(n.button),
        fg: color(n.fg),
        fg_muted: color(n.muted),
        fg_faint: color(n.faint),
        border: color(n.border),
        border_strong: color(n.border_strong),
        hover: alpha(if dark_theme { 0xFFFFFF0F } else { 0x0000000A }),
        pressed: alpha(if dark_theme { 0xFFFFFF17 } else { 0x00000012 }),
        accent: color(a.accent),
        accent_hover: color(hovered(a, n.bg)),
        on_accent: color(a.on),
        accent_text: color(a.text),
        danger: hex(if dark_theme { 0xFF99A4 } else { 0xC42B1C }),
        danger_hover: hex(if dark_theme { 0xFFB3BB } else { 0xA92416 }),
        on_danger: hex(if dark_theme { 0x2B0A0E } else { 0xFFFFFF }),
        caption_close: hex(0xC42B1C),
        on_caption_close: hex(0xFFFFFF),
        success: hex(if dark_theme { 0x6CCB5F } else { 0x0F7B0F }),
        warning: hex(if dark_theme { 0xFCE100 } else { 0x9D5D00 }),
        scrim: alpha(if dark_theme { 0x00000099 } else { 0x00000066 }),
        piece_old: tone(n.surface, n.bg, 0.45),
        panel: color(n.surface).opacity(0.62),
        tile: tone(n.fg, n.surface, 0.05),
        face: tone(n.fg, n.surface, 0.19),
        tint: tone(a.accent, n.surface, amount(0.12, 0.09)),
        tint_hover: color(tint_hover),
        tint_border: tone(a.accent, n.surface, amount(0.24, 0.22)),
        on_tint: color(readable(a.text, n.fg, tint_hover)),
        piece: color(piece),
        piece_hover: tone(n.fg, piece, 0.04),
        piece_old_hover: if dark_theme { color(n.surface) } else { tone(n.surface, n.bg, 0.8) },
        hole: if dark_theme { color(n.sunken) } else { tone(n.fg, n.bg, 0.10) },
        calm: tone(a.accent, n.surface, amount(0.28, 0.24)),
        thread: tone(n.fg, n.surface, 0.50),
        ghost: tone(a.accent, n.bg, amount(0.06, 0.04)),
        ghost_surface: tone(a.accent, n.surface, amount(0.05, 0.04)),
    }
}

/// `ink` moved toward `toward`, the colour of text, until it has 4.5:1 on `ground`.
fn readable(ink: Color, toward: Color, ground: Color) -> Color {
    (0..=20)
        .map(|step| mix(ink, toward, f64::from(step) * 0.05))
        .find(|&ink| contrast(ink, ground) >= 4.5)
        .unwrap_or(toward)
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

impl Tokens {
    /// Behind a row or a flat button under the pointer.
    pub fn row_hover(&self) -> Hsla {
        self.surface.blend(self.hover)
    }

    /// The overlay for a hovered control, `amount` of the way in.
    pub fn hover_fill(&self, amount: f32) -> Hsla {
        let hover = if self.dark { self.pressed } else { self.hover };
        hover.opacity(amount)
    }

    /// Neutral button fills (normal, hover, pressed).
    pub fn button_fills(&self) -> (Hsla, Hsla, Hsla) {
        (self.button, self.button.blend(self.hover), self.button.blend(self.pressed))
    }

    /// The ring of the keyboard focus, inside the edge of something we draw
    /// ourselves.
    pub fn focus_ring_inside(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.fg,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: true,
        }]
    }
    /// Under menus and toasts, which lie above the page.
    pub fn float_shadow(&self) -> Vec<BoxShadow> {
        shadow(8., 24., if self.dark { 0x00000066 } else { 0x0000002e })
    }

    /// Under dialogs, over the dimmed page.
    pub fn dialog_shadow(&self) -> Vec<BoxShadow> {
        shadow(32., 64., 0x00000047)
    }
}

fn shadow(down: f32, blur: f32, color: u32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: alpha(color),
        offset: point(px(0.), px(down)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }]
}

fn apply_colors(c: &mut ThemeColor, t: &Tokens) {
    let clear: Hsla = alpha(0x00000000);
    let (button, button_hover, button_active) = t.button_fills();

    c.background = t.bg;
    c.foreground = t.fg;
    c.border = t.border;
    c.input = t.border_strong;
    c.ring = t.fg;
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

    c.link = t.accent_text;
    c.link_hover = t.accent_text;
    c.link_active = t.accent_text;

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
    c.list_active = t.hover;
    c.list_active_border = t.accent;

    c.tab = clear;
    c.tab_bar = clear;
    c.tab_foreground = t.fg_muted;
    c.tab_active = t.bg;
    c.tab_active_foreground = t.fg;

    c.switch = t.surface_sunken;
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
    accent: AccentChoice,
    ramp: Option<AccentPalette>,
}

impl Global for Applied {}

pub fn init(cx: &mut App) {
    cx.set_global(System::default());
    let plain = Applied {
        mode: ThemeMode::Light,
        scale: TextScale::Normal,
        reduce_motion: false,
        accent: AccentChoice::Graphite,
        ramp: None,
    };
    apply_parts(plain, cx);
}

/// The accents that can be chosen now, each with its name and its colour.
/// "Like Windows" only where Windows says its colour.
pub fn accents(cx: &App) -> Vec<(AccentChoice, &'static str, Hsla)> {
    use AccentChoice::{Amber, Graphite, Moss, SlateBlue, Teal, Windows};
    let ramp = cx.global::<System>().accent;
    let dark = tokens(cx).dark;
    [
        (Windows, "Like Windows"),
        (Graphite, "Graphite"),
        (Teal, "Teal"),
        (SlateBlue, "Slate blue"),
        (Moss, "Moss"),
        (Amber, "Amber"),
    ]
    .into_iter()
    .filter(|(choice, _)| *choice != Windows || ramp.is_some())
    .map(|(choice, name)| (choice, name, palette(dark, choice, ramp.as_ref()).accent))
    .collect()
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
        accent: settings.accent,
        ramp: system.accent,
    };
    if cx.try_global::<Applied>() != Some(&wanted) {
        apply_parts(wanted, cx);
    }
}

fn apply_parts(wanted: Applied, cx: &mut App) {
    cx.set_global(wanted);
    let t = palette(wanted.mode.is_dark(), wanted.accent, wanted.ramp.as_ref());
    cx.set_global(t);
    cx.set_reduce_motion(wanted.reduce_motion);
    Theme::change(wanted.mode, None, cx);
    Theme::update(cx, |theme| {
        apply_colors(&mut theme.colors, &t);
        theme.font_family = FONT_UI.into();
        theme.mono_font_family = FONT_MONO.into();
        theme.radius = px(10.0);
        theme.radius_lg = px(14.0);
        theme.font_size = px(BASE_FONT * scale_factor(wanted.scale));
        theme.shadow = false;
        theme.focus_ring = true;
        let scale = scale_factor(wanted.scale);
        // Centred at the lower edge, one at a time.
        theme.notification.placement = Anchor::BottomCenter;
        theme.notification.width = px(480.0 * scale);
        theme.notification.max_items = 1;
        theme.notification.margins = Edges { top: px((TITLE_BAR + 12.0) * scale), ..Edges::all(px(24.0 * scale)) };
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

/// Room around the content of a page that is not rebuilt yet, in design pixels.
pub fn page_padding(window: &Window) -> f32 {
    if window_size(window).0 >= 1200.0 { 32.0 } else { 24.0 }
}

/// The type roles of the design system.
pub trait TextRole: gpui_kit::Styled + Sized {
    fn text_display(self, size: f32, line: f32) -> Self {
        self.font_family(FONT_DISPLAY)
            .text_size(dp(size))
            .line_height(dp(line))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    /// Names of pages, folders and dialogs.
    fn text_page_title(self) -> Self {
        self.text_display(22.0, 30.0)
    }
    /// The headline of the foot.
    fn text_headline(self) -> Self {
        self.text_display(26.0, 34.0)
    }
    fn text_card_title(self) -> Self {
        self.text_size(dp(15.0)).line_height(dp(22.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_section_title(self) -> Self {
        self.text_size(dp(15.0)).line_height(dp(22.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    /// The name of a row.
    fn text_item_name(self) -> Self {
        self.text_size(dp(15.0)).line_height(dp(22.0)).font_weight(gpui_kit::FontWeight::SEMIBOLD)
    }
    fn text_body(self) -> Self {
        self.text_size(dp(15.0)).line_height(dp(22.0))
    }
    /// Muted lines, paths, dates, keys. Nothing is smaller.
    fn text_support(self) -> Self {
        self.text_size(dp(13.0)).line_height(dp(18.0))
    }
    fn text_small(self) -> Self {
        self.text_support()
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

    fn check(t: Tokens, what: &str) {
        for ground in [t.bg, t.surface, t.surface_raised] {
            for ink in [t.fg, t.fg_muted, t.fg_faint, t.accent_text, t.danger] {
                assert!(ratio(ink, ground) >= 4.5, "text on a ground, {what}, dark {}", t.dark);
            }
        }
        for ground in [t.tint, t.tint_hover] {
            assert!(ratio(t.on_tint, ground) >= 4.5, "on a tint, {what}, dark {}", t.dark);
        }
        // Text on what the accent only breathes on: the faint logo, a row over it and
        // the pieces of the folder.
        for ground in [t.ghost, t.ghost.blend(t.panel), t.ghost_surface, t.piece, t.piece_hover, t.piece_old] {
            assert!(ratio(t.fg_muted, ground) >= 4.5, "behind text, {what}, dark {}", t.dark);
        }
        assert!(ratio(t.fg, t.face) >= 4.5, "the letter of a person, {what}, dark {}", t.dark);
        assert!(ratio(t.thread, t.surface) >= 3.0);
        assert!(ratio(t.on_accent, t.accent) >= 4.5, "{what}, dark {}", t.dark);
        assert!(ratio(t.on_accent, t.accent_hover) >= 4.5, "hovered, {what}, dark {}", t.dark);
        assert!(ratio(t.on_danger, t.danger) >= 4.5);
        assert!(ratio(t.on_caption_close, t.caption_close) >= 4.5);
    }

    #[test]
    fn text_stays_readable_with_every_accent() {
        use AccentChoice::{Amber, Graphite, Moss, SlateBlue, Teal, Windows};
        for dark_theme in [false, true] {
            for choice in [Graphite, Teal, SlateBlue, Moss, Amber, Windows] {
                check(palette(dark_theme, choice, None), &format!("{choice:?}"));
            }
            for accent in WINDOWS_COLORS {
                let ramp = [bytes_of(accent); 7];
                check(palette(dark_theme, Windows, Some(&ramp)), &format!("{accent:06x}"));
            }
        }
    }

    #[test]
    fn the_derived_tones_are_those_of_the_design() {
        let dark = palette(true, AccentChoice::Graphite, None);
        let light = palette(false, AccentChoice::Graphite, None);
        let hex = |color: Hsla| {
            let [r, g, b] = bytes(color);
            u32::from_be_bytes([0, r, g, b])
        };
        assert_eq!([hex(dark.piece_old), hex(dark.tile), hex(dark.calm)], [0x202020, 0x2e2e2e, 0x5d5d5d]);
        assert_eq!([hex(dark.thread), hex(dark.ghost), hex(dark.hole)], [0x8a8a8a, 0x292929, 0x171717]);
        assert_eq!([hex(dark.tint), hex(dark.piece), hex(dark.piece_hover)], [0x3c3c3c, 0x2b2b2b, 0x333333]);
        assert_eq!([hex(dark.face), hex(light.face)], [0x4b4b4b, 0xd3d3d3]);
        assert_eq!([hex(light.hole), hex(light.calm), hex(light.ghost)], [0xdddddd, 0xc8c8c8, 0xeaeaea]);
        assert_eq!([hex(light.tint), hex(light.tint_border), hex(light.piece)], [0xeaeaea, 0xcdcdcd, 0xf7f7f7]);
    }

    /// Ramps as Windows keeps them, Light3 to Dark3. The first is the one of
    /// its default blue; the others are of its kind for a red, a very light, a very
    /// dark and a grey colour.
    const RAMPS: [(&str, [u32; 7]); 5] = [
        ("blue", [0x99EBFF, 0x4CC2FF, 0x0091F8, 0x0078D4, 0x0067C0, 0x003E92, 0x001A68]),
        ("red", [0xFB9D8B, 0xF46762, 0xEF2733, 0xE81123, 0xD20E1E, 0x9E0912, 0x6F0306]),
        ("very light", [0xFFF8D6, 0xFFEF9E, 0xFFE14D, 0xFFD400, 0xE6BC00, 0xA88600, 0x6E5600]),
        ("very dark", [0x8C8CC8, 0x5C5C9E, 0x33336E, 0x1C1C4A, 0x151538, 0x0E0E28, 0x07071A]),
        ("grey", [0xCCCCCC, 0xA6A6A6, 0x8C8C8C, 0x767676, 0x636363, 0x474747, 0x2B2B2B]),
    ];

    #[test]
    fn the_windows_accent_is_the_very_shade_windows_uses() {
        for (name, ramp) in RAMPS {
            let ramp: AccentPalette = ramp.map(bytes_of);
            for (dark_theme, shade) in [(true, ramp[1]), (false, ramp[4])] {
                let t = palette(dark_theme, AccentChoice::Windows, Some(&ramp));
                assert_eq!(bytes(t.accent), shade, "{name}, dark {dark_theme}");
                check(t, name);
            }
        }
        // Without the choice, Windows' colour is left alone.
        let red: AccentPalette = RAMPS[1].1.map(bytes_of);
        assert_eq!(bytes(palette(false, AccentChoice::Graphite, Some(&red)).accent), [0x1b; 3]);
    }

    #[test]
    fn the_text_on_the_windows_accent_is_that_of_windows_where_it_can_be_read() {
        let on = |index: usize, dark_theme| {
            let ramp: AccentPalette = RAMPS[index].1.map(bytes_of);
            bytes(palette(dark_theme, AccentChoice::Windows, Some(&ramp)).on_accent)
        };
        // Black on the accent in dark mode, white in light mode.
        assert_eq!([on(0, true), on(0, false)], [BLACK, WHITE]);
        // White cannot be read on the very light one, nor black on the very dark one.
        assert_eq!([on(2, false), on(3, true)], [BLACK, WHITE]);
    }
}
