//! The logo: a folder of the old and the new version, stitched together. The
//! old half is drawn at 45% of the new one, so one tint does for both themes.

use std::borrow::Cow;

use gpui_kit::*;

use crate::theme::{dp, tokens};

const LOGO: &str = "udm/logo.svg";
/// Three bold stitches instead of four fine ones, for 32 pixels and less.
const LOGO_SMALL: &str = "udm/logo-small.svg";

/// The app's own drawings beside the library's icons.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match path {
            LOGO => Ok(Some(Cow::Borrowed(include_bytes!("../../assets/logo.svg")))),
            LOGO_SMALL => Ok(Some(Cow::Borrowed(include_bytes!("../../assets/logo-small.svg")))),
            _ => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

fn drawing(size: f32, color: Hsla) -> Svg {
    let path = if size <= 32.0 { LOGO_SMALL } else { LOGO };
    svg().path(path).flex_none().size(dp(size)).text_color(color)
}

/// The mark of the app, `size` design pixels square.
pub fn logo(size: f32, color: Hsla) -> Svg {
    drawing(size, color)
}

/// Huge and faint behind Home: 920 square, its left 756 from the right edge of
/// the window and its top at 8.
pub fn ghost_logo(cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .child(drawing(920.0, t.ghost).absolute().top(dp(8.0)).right(dp(756.0 - 920.0)))
}

/// Faint inside a whole folder that has nothing to say: cut off at the lower
/// right of its parent, which must hide what overflows.
#[allow(dead_code)] // For the pages that are built on the folder next.
pub fn ghost_in_folder(cx: &App) -> Svg {
    drawing(760.0, tokens(cx).ghost_surface).absolute().right(dp(-190.0)).bottom(dp(-300.0))
}
