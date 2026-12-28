//! Technical choices and diagnostics. The only place that speaks of blocks and relays.

use std::path::PathBuf;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::*;
use udm_api::{Preset, Settings};

use super::controls::{checked, is_done, options};
use super::model::parse_relay;
use super::{change, current};
use crate::store::{StoreEvent, perform};
use crate::theme::dp;
use crate::ui::{KeyValueList, Notice, Section, SettingRow, SkeletonRows, card, menu_item, rows, text_input};

/// In KiB.
const DEFAULT_BLOCK: u32 = 64;
const BLOCKS: [u32; 6] = [16, 32, DEFAULT_BLOCK, 128, 256, 1024];

fn block_words(kib: u32) -> String {
    let size = if kib.is_multiple_of(1024) { format!("{} MB", kib / 1024) } else { format!("{kib} KB") };
    if kib == DEFAULT_BLOCK { format!("{size} (recommended)") } else { size }
}

/// A server of the user's own, for friends that cannot be reached directly.
struct Relay {
    input: Entity<InputState>,
    /// What the field was last filled with.
    saved: String,
    problem: Option<&'static str>,
}

pub struct AdvancedSettings {
    relay: Relay,
    _picking: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl AdvancedSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("https://relay.example.com"));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| {
                if matches!(event, StoreEvent::Settings) {
                    page.fill(window, cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&input, |page, _, event: &InputEvent, cx| match event {
                InputEvent::Change if page.relay.problem.take().is_some() => cx.notify(),
                event if is_done(event) => page.save_relay(cx),
                _ => {}
            }),
        ];
        let relay = Relay { input, saved: String::new(), problem: None };
        let mut page = Self { relay, _picking: None, _subscriptions };
        page.fill(window, cx);
        page
    }

    /// Takes over a saved value that changed, e.g. after a save that failed.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(relay) = current(cx).map(|settings| settings.custom_relay.unwrap_or_default()) else { return };
        if self.relay.saved != relay {
            (self.relay.saved, self.relay.problem) = (relay.clone(), None);
            self.relay.input.update(cx, |input, cx| input.set_value(relay, window, cx));
        }
    }

    fn save_relay(&mut self, cx: &mut Context<Self>) {
        match parse_relay(&self.relay.input.read(cx).value()) {
            Ok(relay) => {
                self.relay.problem = None;
                let text = relay.clone().unwrap_or_default();
                if text != self.relay.saved {
                    self.relay.saved = text;
                    change(cx, |settings| settings.custom_relay = relay);
                }
            }
            Err(problem) => self.relay.problem = Some(problem),
        }
        cx.notify();
    }

    fn connection(&self, settings: &Settings, window: &Window, cx: &App) -> Section {
        let field = div().w(dp(320.0)).child(text_input(&self.relay.input, "Your own relay server", cx));
        let help = if settings.use_relays {
            "Passes encrypted data along when two PCs cannot reach each other directly. Empty means the built-in ones."
        } else {
            "Not used now, because connecting through a server is turned off under Sharing."
        };
        let row = SettingRow::new("Your own relay server", field).help(help);
        Section::new("Connection").child(rows([checked(row, self.relay.problem, window, cx)], cx))
    }

    /// Asks where to save, then writes the file.
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_file_name("udm-diagnostics.zip")
            .add_filter("Diagnostics", &["zip"]);
        self._picking = Some(cx.spawn_in(window, async move |_, cx| {
            if let Some(picked) = dialog.save_file().await {
                let path: PathBuf = picked.path().to_path_buf();
                let _ = cx.update(|window, cx| {
                    perform(window, cx, Some("Diagnostics saved"), move |backend| backend.export_diagnostics(&path))
                });
            }
        }));
    }

    fn speed(&self, settings: &Settings, cx: &App) -> Section {
        let presets = [
            (Preset::Fast, "Faster", "Less work for this PC. Downloads can be a little larger."),
            (Preset::Balanced, "Balanced", "A good choice for most folders."),
            (Preset::MaximumSavings, "Smallest download", "Takes much longer to transfer as little as possible."),
        ];
        let list = options(
            "Speed or size",
            &presets,
            settings.preset,
            |value, _, cx| change(cx, |settings| settings.preset = value),
            cx,
        );
        Section::new("Speed or size").description("How updates and patches are prepared.").child(rows([list], cx))
    }

    fn blocks(&self, settings: &Settings, cx: &App) -> Section {
        let current = settings.block_kib;
        let choose = Button::new("block-size")
            .label(block_words(current))
            .accessibility_label(format!("Block size: {}", block_words(current)))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for size in BLOCKS {
                    menu = menu.item(
                        menu_item(block_words(size))
                            .checked(size == current)
                            .on_click(move |_, _, cx| change(cx, |settings| settings.block_kib = size)),
                    );
                }
                menu
            });
        let row = SettingRow::new("Block size", choose).help(
            "Files are compared in pieces of about this size. Smaller pieces find more to reuse but take longer.",
        );
        let section = Section::new("Comparing files").child(rows([row], cx));
        if current == DEFAULT_BLOCK {
            return section;
        }
        section.child(
            Notice::warning("block-warning", "This is not the recommended size")
                .text(
                    "Downloads can get larger: what is on this PC was compared in other pieces, so less can be reused.",
                )
                .action(
                    Button::new("default-block")
                        .label("Use the recommended size")
                        .on_click(|_, _, cx| change(cx, |settings| settings.block_kib = DEFAULT_BLOCK)),
                ),
        )
    }

    fn diagnostics(&self, cx: &mut Context<Self>) -> Section {
        let facts = KeyValueList::new()
            .row("Contains", "A log of what the app did and the errors it met.")
            .row("Removed first", "The places of your folders, names and keys.");
        let button = Button::new("export-diagnostics")
            .label("Export diagnostics…")
            .on_click(cx.listener(|page, _, window, cx| page.export(window, cx)))
            .icon(Icons::FileOutput);
        Section::new("Diagnostics")
            .description("A file to send to somebody who helps you. The app never sends it by itself.")
            .child(card(cx).p(dp(16.0)).gap(dp(16.0)).child(facts).child(div().flex().child(button)))
    }
}

impl Render for AdvancedSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(self.speed(&settings, cx))
            .child(self.blocks(&settings, cx))
            .child(self.connection(&settings, window, cx))
            .child(self.diagnostics(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::block_words;

    #[test]
    fn block_sizes_are_named_and_one_is_recommended() {
        assert_eq!(block_words(64), "64 KB (recommended)");
        assert_eq!(block_words(1024), "1 MB");
        assert_eq!(block_words(48), "48 KB");
    }
}
