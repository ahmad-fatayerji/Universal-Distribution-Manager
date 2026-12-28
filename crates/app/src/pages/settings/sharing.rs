//! Whether and how this PC talks to others. Its name and its connection are on
//! the Friends page.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::Settings;

use super::controls::{checked, choices, is_done, toggle};
use super::model::{Unit, limit_text, parse_limit};
use super::{change, current};
use crate::nav::{self, Destination};
use crate::store::StoreEvent;
use crate::theme::dp;
use crate::ui::{Section, SettingRow, SkeletonRows, rows, text_input};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Download,
    Upload,
}

impl Direction {
    const ALL: [Self; 2] = [Self::Download, Self::Upload];

    /// Its label, what the choice of its unit is called, and what it limits.
    fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Download => ("Download limit", "Download unit", "How fast this PC receives. Empty means no limit."),
            Self::Upload => ("Upload limit", "Upload unit", "How fast this PC sends to others. Empty means no limit."),
        }
    }

    fn of(self, settings: &Settings) -> Option<u64> {
        match self {
            Self::Download => settings.download_limit,
            Self::Upload => settings.upload_limit,
        }
    }
}

struct Limit {
    input: Entity<InputState>,
    unit: Unit,
    /// The saved value the field was last filled from.
    saved: Option<u64>,
    problem: Option<&'static str>,
}

pub struct SharingSettings {
    /// In the order of [`Direction::ALL`].
    limits: [Limit; 2],
    _subscriptions: Vec<Subscription>,
}

impl SharingSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |placeholder: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let limits = Direction::ALL.map(|_| Limit {
            input: field("No limit"),
            unit: Unit::Megabytes,
            saved: None,
            problem: None,
        });
        let store = crate::app::store(cx);
        let mut _subscriptions = vec![cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| {
            if matches!(event, StoreEvent::Settings) {
                page.fill(window, cx);
                cx.notify();
            }
        })];
        _subscriptions.extend(Direction::ALL.map(|direction| {
            cx.subscribe(&limits[direction as usize].input, move |page, _, event: &InputEvent, cx| match event {
                InputEvent::Change if page.limits[direction as usize].problem.take().is_some() => cx.notify(),
                event if is_done(event) => page.save_limit(direction, cx),
                _ => {}
            })
        }));
        let mut page = Self { limits, _subscriptions };
        page.fill(window, cx);
        page
    }

    /// Takes over saved values that changed, e.g. after a save that failed.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = current(cx) else { return };
        for direction in Direction::ALL {
            let limit = &mut self.limits[direction as usize];
            let value = direction.of(&settings);
            if limit.saved != value {
                let (text, unit) = limit_text(value);
                (limit.saved, limit.unit, limit.problem) = (value, unit, None);
                limit.input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
    }

    fn save_limit(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let limit = &mut self.limits[direction as usize];
        match parse_limit(&limit.input.read(cx).value(), limit.unit) {
            Ok(value) => {
                limit.problem = None;
                if value != limit.saved {
                    limit.saved = value;
                    change(cx, |settings| match direction {
                        Direction::Download => settings.download_limit = value,
                        Direction::Upload => settings.upload_limit = value,
                    });
                }
            }
            Err(problem) => limit.problem = Some(problem),
        }
        cx.notify();
    }

    fn limit_row(&self, direction: Direction, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let limit = &self.limits[direction as usize];
        let (label, unit_name, help) = direction.words();
        let page = cx.entity().downgrade();
        let pick = move |unit, _: &mut Window, cx: &mut App| {
            let _ = page.update(cx, |page, cx| {
                page.limits[direction as usize].unit = unit;
                page.save_limit(direction, cx);
            });
        };
        let field = div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .child(div().w(dp(104.0)).child(text_input(&limit.input, label, cx)))
            .child(choices(unit_name, &Unit::ALL, Some(limit.unit), pick, cx));
        checked(SettingRow::new(label, field).help(help), limit.problem, window, cx)
    }

    fn sharing(&self, settings: &Settings, cx: &App) -> Section {
        let switch = toggle("Sharing", settings.sharing_enabled, |on, _, cx| {
            change(cx, |settings| settings.sharing_enabled = on);
        });
        let help = if settings.sharing_enabled {
            "Friends and groups you choose can receive what you share, and you can receive what they share."
        } else {
            "Nothing is sent or received, and nobody can see this PC. Everything on it works as usual."
        };
        let friends = Button::new("to-friends")
            .label("Friends & groups")
            .on_click(|_, window, cx| nav::go(Destination::Friends.page(), window, cx));
        Section::new("Sharing with friends and groups").child(rows(
            [
                SettingRow::new("Sharing", switch).help(help),
                SettingRow::new("Name and connection of this PC", friends)
                    .help("What friends see, and whether they can reach you."),
            ],
            cx,
        ))
    }

    fn network(&self, settings: &Settings, cx: &App) -> Section {
        let local = toggle("Find friends on this network", settings.local_network_discovery, |on, _, cx| {
            change(cx, |settings| settings.local_network_discovery = on);
        });
        let relays = toggle("Connect through a server when needed", settings.use_relays, |on, _, cx| {
            change(cx, |settings| settings.use_relays = on)
        });
        Section::new("Connection").child(rows(
            [
                SettingRow::new("Find friends on this network", local)
                    .help("PCs at home or at work then exchange data directly, which is fastest."),
                SettingRow::new("Connect through a server when needed", relays).help(
                    "It passes the encrypted data along when two PCs cannot reach each other directly. Without it, \
                     some friends may not be able to connect.",
                ),
            ],
            cx,
        ))
    }
}

impl Render for SharingSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let limits = Direction::ALL.map(|direction| self.limit_row(direction, window, cx));
        let speed = Section::new("Speed").child(rows(limits, cx));
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(self.sharing(&settings, cx))
            .child(speed)
            .child(self.network(&settings, cx))
            .into_any_element()
    }
}
