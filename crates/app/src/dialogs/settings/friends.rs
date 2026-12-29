//! Who one knows and what they see, with the connection: only while sharing is on.

use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::{
    CollectionId, ConnectionState, Failure, Friend, GroupInfo, IssuedInvitation, MyDevice, PeerRef, Settings,
};

use super::choices::{choices, is_done};
use super::model::{Unit, limit_text, parse_limit};
use super::rows::{checked, group, row, toggle};
use super::{change, current};
use crate::flows::invitation;
use crate::flows::people::folders::{SharedFolder, load_folders};
use crate::flows::people::{Whom, person_menu, unblock, words};
use crate::nav::{self, Dialog};
use crate::store::{Loadable, Loaded, People, StoreEvent, perform_then, run};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::menu::{MenuRow, menu};
use crate::ui::person::Disc;
use crate::ui::{ButtonExt as _, ErrorNotice, SkeletonRows, text_input};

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

pub struct FriendsSettings {
    /// In the order of [`Direction::ALL`].
    limits: [Limit; 2],
    me: Entity<Loaded<MyDevice>>,
    /// Which folders each one can get.
    folders: Entity<Loaded<Arc<Vec<SharedFolder>>>>,
    name: Entity<InputState>,
    /// The name the field was last filled with.
    filled: String,
    name_missing: bool,
    name_failure: Option<Failure>,
    renaming: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl FriendsSettings {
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
            if matches!(event, StoreEvent::People) {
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
        let folders = Loaded::new(cx, load_folders, |event| matches!(event, StoreEvent::Sharing));
        _subscriptions.push(cx.observe(&folders, |_, _, cx| cx.notify()));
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
            folders,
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
            .child(div().w(dp(104.0)).child(text_input(&limit.input, label)))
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

    /// The names of the folders that a friend can get, so that "who can see
    /// this?" has an answer.
    fn shared_with(&self, friend: &Friend, people: &People, cx: &App) -> String {
        // Until it is known nothing is said, rather than that there is none.
        let Some(folders) = self.folders.read(cx).ready() else { return String::new() };
        let shared = folders.iter().filter(|folder| folder.is_for(friend, &people.groups));
        // An offer lets them have one version, also of a folder that is not shared.
        let offered = people.offers.iter().filter(|offer| offer.people.iter().any(|to| to.who.id == friend.id));
        let mut theirs: Vec<(CollectionId, &str)> = shared.map(|folder| (folder.id, folder.name.as_str())).collect();
        for offer in offered {
            if !theirs.iter().any(|(id, _)| *id == offer.item) {
                theirs.push((offer.item, &offer.name));
            }
        }
        match words::name_list(theirs.into_iter().map(|(_, name)| name)) {
            names if names.is_empty() => "No folder shared".into(),
            names => names,
        }
    }

    /// Friends, then groups, then those who were invited and have not come yet.
    fn people(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let store = crate::app::store(cx);
        let people = match store.read(cx).people_state() {
            Loadable::Ready(people) => people.clone(),
            Loadable::Loading => return div().child(SkeletonRows::new(3)),
            Loadable::Failed(failure) => {
                let notice = ErrorNotice::new("people-error", failure.clone());
                return div().child(notice.on_retry(move |_, cx| store.update(cx, |store, cx| store.reload(cx))));
            }
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        for friend in people.friends.iter().filter(|friend| !friend.blocked) {
            let disc = Disc::of(&peer(friend), &people).listed();
            let line = self.shared_with(friend, &people, cx);
            let id = format!("friend-{}", friend.id);
            let more = person_menu(id.clone(), Whom::Friend(friend.clone()), None, Vec::new(), window, cx);
            rows.push(person(id, disc, &friend.name, line, more.into_any_element(), cx));
        }
        for group in &people.groups {
            let line = members(group);
            let id = format!("group-{}", group.id);
            let more = person_menu(id.clone(), Whom::Group(group.clone()), None, Vec::new(), window, cx);
            rows.push(person(id, Disc::group().listed(), &group.name, line, more.into_any_element(), cx));
        }
        for invitation in people.invitations.iter().filter(|invitation| invitation.used_by.is_none()) {
            rows.push(invited(invitation, window, cx));
        }
        if rows.is_empty() {
            let nobody = div().text_support().text_color(tokens(cx).fg_muted).child("Nobody yet.");
            rows.push(nobody.into_any_element());
        }
        let button = |id: &'static str, label: &'static str, dialog: Dialog| {
            Button::new(id).caption(label).on_click(move |_, window, cx| nav::open_dialog(dialog.clone(), window, cx))
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(dp(12.0))
            .pt(dp(12.0))
            .child(button("invite-someone", "Invite someone…", Dialog::Invite { group: None }))
            .child(button("paste-invitation", "Paste invitation", Dialog::AcceptInvitation { text: None }))
            .child(button("new-group", "New group…", Dialog::Group { id: None }));
        div().flex().flex_col().child(group(None, rows, cx)).child(buttons)
    }

    fn blocked(&self, cx: &mut Context<Self>) -> Option<Div> {
        let people = crate::app::store(cx).read(cx).people();
        let rows: Vec<AnyElement> = people
            .friends
            .iter()
            .filter(|friend| friend.blocked)
            .map(|friend| {
                let (id, name) = (friend.id, friend.name.clone());
                let button = Button::new(SharedString::from(format!("unblock-{id}")))
                    .caption("Unblock")
                    .accessibility_label(format!("Unblock {name}"))
                    .on_click(move |_, window, cx| unblock(id, window, cx));
                let disc = Disc::of(&peer(friend), &people).listed();
                person(format!("blocked-{id}"), disc, &friend.name, String::new(), button.into_any_element(), cx)
            })
            .collect();
        (!rows.is_empty()).then(|| group(Some("Blocked"), rows, cx))
    }

    fn seen(&self, settings: &Settings, cx: &App) -> Div {
        let mut rows = Vec::new();
        if self.me.read(cx).ready().is_some() {
            let field = div().w(dp(220.0)).child(text_input(&self.name, "Your name"));
            let problem = self.name_missing.then_some("Enter a name, so that friends know who you are.");
            rows.push(checked(row("Your name", Some("Friends see it.".into()), field, cx), problem, cx));
        }
        let tell = toggle("Tell friends which version I have", settings.tell_installed_version, |on, _, cx| {
            change(cx, |settings| settings.tell_installed_version = on);
        });
        let help = "Only of folders you share with them.";
        rows.push(row("Tell friends which version I have", Some(help.into()), tell, cx).into_any_element());
        group(Some("What friends see"), rows, cx)
    }

    fn connection(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let state = self.me.read(cx).ready().map(|me| me.connection).filter(|state| *state != ConnectionState::Off);
        let mut rows: Vec<AnyElement> = state
            .map(|state| {
                let word = div().text_support().text_color(tokens(cx).fg_muted).child(words::connection(state));
                row("Connection", None, word, cx).into_any_element()
            })
            .into_iter()
            .collect();
        rows.extend(Direction::ALL.map(|direction| self.limit_row(direction, cx)));
        let news = toggle("Tell me about new versions", settings.notify_versions, |on, _, cx| {
            change(cx, |settings| settings.notify_versions = on);
        });
        rows.push(row("Tell me about new versions", None, news, cx).into_any_element());
        group(Some("Connection"), rows, cx)
    }
}

fn peer(friend: &Friend) -> PeerRef {
    PeerRef { id: friend.id, name: friend.name.clone(), presence: friend.presence }
}

/// "5 people", without oneself.
fn members(group: &GroupInfo) -> String {
    match group.members.iter().filter(|member| !member.is_me).count() {
        0 => "Nobody yet".into(),
        others => udm_api::format::plural(others as u64, "person", "people"),
    }
}

/// A disc, a name, one muted line and what can be done.
fn person(id: String, disc: Disc, name: &str, line: String, control: AnyElement, cx: &App) -> AnyElement {
    let muted = tokens(cx).fg_muted;
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(dp(2.0))
        .child(div().truncate().text_item_name().child(name.to_string()))
        .children((!line.is_empty()).then(|| div().truncate().text_support().text_color(muted).child(line.clone())));
    let said = if line.is_empty() { name.to_string() } else { format!("{name}, {line}") };
    div()
        .id(SharedString::from(format!("person-{id}")))
        .role(Role::ListItem)
        .aria_label(said)
        .flex()
        .items_center()
        .gap(dp(14.0))
        .min_w_0()
        .child(disc)
        .child(words)
        .child(control)
        .test_support()
        .into_any_element()
}

/// Somebody who was invited and has not used the invitation yet.
fn invited(invitation: &IssuedInvitation, window: &mut Window, cx: &mut App) -> AnyElement {
    let id = invitation.id;
    let name = match &invitation.group {
        Some((_, group)) => format!("Someone new, into {group}"),
        None => "Someone new".into(),
    };
    let until = words::day(invitation.expires).map_or_else(String::new, |day| format!(", until {day}"));
    let trigger = Button::new(SharedString::from(format!("invitation-{id}")))
        .ghost()
        .icon(Icons::Ellipsis)
        .size(dp(36.0))
        .px(dp(0.0))
        .rounded(px(10.0))
        .accessibility_label(format!("More about the invitation{until}"))
        .tooltip("More");
    let more = menu(
        SharedString::from(format!("invitation-menu-{id}")),
        trigger,
        move |_| {
            let copy = MenuRow::new("Copy again", move |window, cx| {
                perform_then(
                    window,
                    cx,
                    move |b| b.invitation(id),
                    |made, window, cx| {
                        invitation::copy(&made, cx);
                        nav::report("Invitation copied", window, cx);
                    },
                );
            });
            let withdraw = MenuRow::new("Withdraw invitation", move |window, cx| {
                crate::store::perform(window, cx, Some("Invitation withdrawn"), move |b| b.withdraw_invitation(id));
            });
            vec![copy.into(), withdraw.into()]
        },
        window,
        cx,
    );
    let (id, line) = (format!("invited-{id}"), format!("Invited{until}"));
    person(id, Disc::new_person().listed(), &name, line, more.into_any_element(), cx)
}

impl Render for FriendsSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let people = self.people(window, cx);
        let blocked = self.blocked(cx);
        div()
            .flex()
            .flex_col()
            .gap(dp(24.0))
            .child(people)
            .children(blocked)
            .child(self.seen(&settings, cx))
            .children(self.name_failure.clone().map(|failure| ErrorNotice::new("rename-failed", failure)))
            .child(self.connection(&settings, cx))
            .into_any_element()
    }
}
