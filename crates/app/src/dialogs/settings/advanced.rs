//! Technical choices, ids and diagnostics. The only place that speaks of blocks and relays.

use std::path::PathBuf;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::*;
use udm_api::{MyDevice, Preset, Settings};

use super::choices::{choices, is_done};
use super::model::parse_relay;
use super::rows::{checked, group, row, toggle};
use super::{change, current};
use crate::pages::new_patch::PRESETS;
use crate::store::{Loaded, StoreEvent, perform};
use crate::theme::{dp, tokens};
use crate::ui::{ButtonExt as _, SkeletonRows, menu_item, text_input};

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
    me: Entity<Loaded<MyDevice>>,
    _picking: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl AdvancedSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("https://"));
        let store = crate::app::store(cx);
        let me = Loaded::new(cx, |backend| backend.my_device(), |_| false);
        let _subscriptions = [
            cx.observe(&me, |_, _, cx| cx.notify()),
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
        let mut page = Self { relay, me, _picking: None, _subscriptions };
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

    fn connection(&self, settings: &Settings, cx: &App) -> Div {
        let local = toggle("Find friends on this network", settings.local_network_discovery, |on, _, cx| {
            change(cx, |settings| settings.local_network_discovery = on);
        });
        let relays = toggle("Connect through a server when needed", settings.use_relays, |on, _, cx| {
            change(cx, |settings| settings.use_relays = on)
        });
        let help = "Passes encrypted data on when two PCs cannot connect.";
        let mut rows = vec![
            row("Find friends on this network", None, local, cx).into_any_element(),
            row("Connect through a server when needed", Some(help.into()), relays, cx).into_any_element(),
        ];
        if settings.use_relays {
            let field = div().w(dp(240.0)).child(text_input(&self.relay.input, "A server of your own"));
            let row = row("A server of your own", None, field, cx);
            rows.push(checked(row, self.relay.problem, cx));
        }
        group(None, rows, cx).border_t_1().border_color(tokens(cx).border)
    }

    /// Asks where to save, then writes the file.
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_file_name("udm-diagnostics.txt")
            .add_filter("Text", &["txt"]);
        self._picking = Some(cx.spawn_in(window, async move |_, cx| {
            if let Some(picked) = dialog.save_file().await {
                let path: PathBuf = picked.path().to_path_buf();
                let _ = cx.update(|window, cx| {
                    perform(window, cx, Some("Diagnostics saved"), move |backend| backend.export_diagnostics(&path))
                });
            }
        }));
    }

    fn comparing(&self, settings: &Settings, cx: &App) -> Div {
        let help = match settings.preset {
            Preset::Fast => Some("Less work for this PC, downloads can be larger."),
            Preset::Balanced => None,
            Preset::MaximumSavings => Some("Takes much longer to transfer less."),
        };
        let preset = choices("Speed or size", &PRESETS, settings.preset, |value, _, cx| {
            change(cx, |settings| settings.preset = value)
        });
        let current = settings.block_kib;
        let choose = Button::new("block-size")
            .caption(block_words(current))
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
        let warning = (current != DEFAULT_BLOCK).then(|| "Another size can make downloads larger.".into());
        group(
            None,
            [
                row("Speed or size", help.map(Into::into), preset, cx).into_any_element(),
                row("Block size", warning, choose, cx).into_any_element(),
            ],
            cx,
        )
    }

    fn diagnostics(&self, cx: &mut Context<Self>) -> Div {
        let button = Button::new("export-diagnostics")
            .caption("Export diagnostics…")
            .on_click(cx.listener(|page, _, window, cx| page.export(window, cx)));
        let help = "Folder places, names and keys are left out.";
        let export = row("File for somebody who helps you", Some(help.into()), button, cx).into_any_element();
        let id = self.me.read(cx).ready().map(|me| {
            let id = me.id.to_string();
            row("ID of this PC", Some(id.into()), div(), cx).into_any_element()
        });
        group(None, std::iter::once(export).chain(id), cx).border_t_1().border_color(tokens(cx).border)
    }
}

impl Render for AdvancedSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        div()
            .flex()
            .flex_col()
            .child(self.comparing(&settings, cx))
            .child(self.connection(&settings, cx))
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
