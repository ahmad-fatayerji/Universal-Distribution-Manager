//! One module per screen. The shell builds them through [`build`].

pub mod actions;
pub mod friends;
pub mod gallery;
pub mod item;
pub mod library;
pub mod retention;
pub mod settings;
pub mod transfers;

use gpui_kit::{AnyView, App, AppContext as _, Window};

use crate::nav::Page;

/// Central registration of pages. The library lives as long as the shell and is
/// not built here again.
pub fn build(page: Page, window: &mut Window, cx: &mut App) -> AnyView {
    match page {
        Page::Library => cx.new(|cx| library::LibraryPage::new(window, cx)).into(),
        Page::Item { id, tab } => cx.new(|cx| item::ItemPage::new(id, tab, window, cx)).into(),
        Page::Friends => cx.new(|cx| friends::FriendsPage::new(window, cx)).into(),
        Page::Transfers => cx.new(|cx| transfers::TransfersPage::new(window, cx)).into(),
        Page::Settings(section) => cx.new(|cx| settings::SettingsPage::new(section, window, cx)).into(),
        Page::Gallery => cx.new(|cx| gallery::GalleryPage::new(window, cx)).into(),
    }
}

/// Shows another tab of the page that is already open. `false` when `page` is a
/// different place and needs a view of its own.
pub fn show_tab(open: &AnyView, page: Page, window: &mut Window, cx: &mut App) -> bool {
    match page {
        Page::Item { id, tab } => match open.clone().downcast::<item::ItemPage>() {
            Ok(open) if open.read(cx).id() == id => {
                open.update(cx, |open, cx| open.show(tab, window, cx));
                true
            }
            _ => false,
        },
        Page::Settings(section) => match open.clone().downcast::<settings::SettingsPage>() {
            Ok(open) => {
                open.update(cx, |open, cx| open.show(section, window, cx));
                true
            }
            Err(_) => false,
        },
        _ => false,
    }
}
