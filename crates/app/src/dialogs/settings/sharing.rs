//! Whether this PC talks to others, under which name and how fast. While it does
//! not, there is nothing else to decide.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::{ConnectionState, Failure, MyDevice, Settings};

use super::choices::{choices, is_done};
use super::model::{Unit, limit_text, parse_limit};
use super::rows::{checked, group, row, toggle};
use super::{change, current};
use crate::panels::people::words;
use crate::store::{Loaded, StoreEvent, run};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ErrorNotice, SkeletonRows, text_input};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Download,
    Upload,
}

impl Direction {
    const ALL: [Self; 2] = [Self::Download, Self::Upload];

    /// Its label, and what the choice of its unit is called.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Download => ("Download limit", "Download unit"),
            Self::Upload => ("Upload limit", "Upload unit"),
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
    me: Entity<Loaded<MyDevice>>,
    name: Entity<InputState>,
    /// The name the field was last filled with.
    filled: String,
    name_missing: bool,
    name_failure: Option<Failure>,
    renaming: Option<Task<()>>,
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
        let me = Loaded::new(cx, |backend| backend.my_device(), |event| matches!(event, StoreEvent::Sharing));
        let name = cx.new(|cx| InputState::new(window, cx));
        _subscriptions.push(cx.observe_in(&me, window, |page, me, window, cx| {
            if let Some(me) = me.read(cx).ready().map(|me| me.display_name.clone())
                && page.filled != me
            {
                page.filled = me.clone();
                page.name.update(cx, |name, cx| name.set_value(me, window, cx));
            }
            cx.notify();
        }));
        _subscriptions.push(cx.subscribe(&name, |page, _, event: &InputEvent, cx| match event {
            InputEvent::Change if std::mem::take(&mut page.name_missing) => cx.notify(),
            event if is_done(event) => page.save_name(cx),
            _ => {}
        }));
        let mut page = Self {
            limits,
            me,
            name,
            filled: String::new(),
            name_missing: false,
            name_failure: None,
            renaming: None,
            _subscriptions,
        };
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

    fn limit_row(&self, direction: Direction, cx: &mut Context<Self>) -> AnyElement {
        let limit = &self.limits[direction as usize];
        let (label, unit_name) = direction.words();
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
            .child(choices(unit_name, &Unit::ALL, limit.unit, pick));
        checked(row(label, None, field, cx), limit.problem, cx)
    }

    /// The name friends see, saved when the field is left.
    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(me) = self.me.read(cx).ready() else { return };
        let name = self.name.read(cx).value().trim().to_string();
        self.name_missing = name.is_empty();
        if !name.is_empty() && name != me.display_name {
            let me = self.me.clone();
            self.renaming = Some(run(
                cx,
                move |backend| backend.set_display_name(&name),
                move |page, result, cx| {
                    page.name_failure = result.err();
                    me.update(cx, |me, cx| me.reload(cx));
                    cx.notify();
                },
            ));
        }
        cx.notify();
    }

    fn switch(settings: &Settings, cx: &App) -> AnyElement {
        let switch = toggle("Sharing with friends and groups", settings.sharing_enabled, |on, _, cx| {
            change(cx, |settings| settings.sharing_enabled = on);
        });
        let help = (!settings.sharing_enabled).then(|| "Nothing is sent or received.".into());
        row("Sharing with friends and groups", help, switch, cx).into_any_element()
    }

    /// The name and what is told, once this PC is known.
    fn me(&self, settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let news = toggle("Tell me about new versions", settings.notify_versions, |on, _, cx| {
            change(cx, |settings| settings.notify_versions = on);
        });
        let news = row("Tell me about new versions", None, news, cx).into_any_element();
        let Some(me) = self.me.read(cx).ready() else { return vec![news] };
        let field = div().w(dp(220.0)).child(text_input(&self.name, "Name of this PC", cx));
        let problem = self.name_missing.then_some("Enter a name, so that friends know who you are.");
        let name = checked(row("Name of this PC", Some("Friends see this name.".into()), field, cx), problem, cx);
        // Only as fresh as the last load; the switch is at once.
        let connection = (me.connection != ConnectionState::Off).then(|| {
            let word = div().text_support().text_color(tokens(cx).fg_muted).child(words::connection(me.connection));
            row("Connection", None, word, cx).into_any_element()
        });
        [Some(name), Some(news), connection].into_iter().flatten().collect()
    }
}

impl Render for SharingSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let mut about = vec![Self::switch(&settings, cx)];
        if !settings.sharing_enabled {
            return group(None, about, cx).into_any_element();
        }
        about.extend(self.me(&settings, cx));
        let limits = Direction::ALL.map(|direction| self.limit_row(direction, cx));
        div()
            .flex()
            .flex_col()
            .gap(dp(24.0))
            .child(group(None, about, cx))
            .children(self.name_failure.clone().map(|failure| ErrorNotice::new("rename-failed", failure)))
            .child(group(Some("Speed limits"), limits, cx))
            .into_any_element()
    }
}
