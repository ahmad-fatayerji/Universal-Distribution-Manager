//! The offer page: who gets a version of a folder. Friends and groups at the left,
//! the version at the right, and below them what became of it with whoever is
//! chosen. Nothing goes out before the main button is pressed.

mod file;
mod invite;
mod model;
mod order;
mod people;
#[cfg(test)]
mod tests;
mod view;

use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::{
    Audience, BuildId, CollectionId, DeviceId, Failure, FriendVersion, Invitation, Offer, OfferId, OfferRequest,
    PatchBase, PatchTarget, Predecessor, SharePreview, VersionEdit, VersionInfo,
};

use self::file::FileFor;
use self::model::{Facts, Row, Size, Standing};
use self::order::Order;
use crate::dialogs::private_files::{Agreed, PrivateFilesDialog};
use crate::flows::invitation::{self, Into as For, Offered, invite};
use crate::nav::{self, OfferTo, PatchSides, Place};
use crate::pages::item::files_here;
use crate::store::{Loadable, Loaded, StoreEvent, run, run_in};

/// A line for a friend is at most this long.
const LONGEST_LINE: usize = 140;

/// How large a patch from their version would be.
struct Ahead {
    between: (BuildId, BuildId),
    /// `None` while it is worked out.
    found: Option<Option<u64>>,
    _task: Task<()>,
}

/// What was done here, until the list of offers says so as well. Meanwhile the page
/// must not offer to do it again.
#[derive(Clone, Copy)]
enum Awaited {
    There(OfferId),
    Gone(OfferId),
}

/// Somebody new, from the button until they come.
enum Coming {
    /// The invitation is on the clipboard.
    Copied(Invitation),
    /// They have used it.
    Came(DeviceId),
}

pub struct OfferPage {
    item: CollectionId,
    /// The version that was asked for, unless it is the installed one.
    wanted: Option<BuildId>,
    /// `None` until everything is known that a suggestion needs.
    chosen: Option<OfferTo>,
    /// The members of the chosen group stand in place of the list.
    inside: bool,
    versions: Entity<Loaded<Vec<VersionInfo>>>,
    have: Entity<Loaded<Vec<FriendVersion>>>,
    access: Entity<Loaded<SharePreview>>,
    ahead: Option<Ahead>,
    /// The line that goes with the offer, while it is written.
    text: Entity<InputState>,
    writing: bool,
    /// What the user says about a version and the one before it: whether it is
    /// newer.
    newer: Option<((BuildId, BuildId), bool)>,
    /// The name of a version that has none.
    name: Entity<InputState>,
    /// What an invitation says who it is from.
    my_name: Entity<InputState>,
    coming: Option<Coming>,
    file: Option<FileFor>,
    /// Something was asked for, and the answer is out.
    asking: Option<Task<()>>,
    awaited: Option<Awaited>,
    failure: Option<Failure>,
    scroll: ScrollHandle,
    members_scroll: ScrollHandle,
    /// Each row, so that the arrows can move the focus.
    rows: HashMap<OfferTo, FocusHandle>,
    /// The page itself, where `Enter` presses the main button.
    resting: FocusHandle,
    _picking: Option<Task<()>>,
    /// The question about private files, while it is open.
    _private: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl OfferPage {
    pub fn new(
        item: CollectionId,
        wanted: Option<BuildId>,
        to: Option<OfferTo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_mine = move |event: &StoreEvent| match event {
            StoreEvent::Item(changed) => *changed == item,
            StoreEvent::Library | StoreEvent::Sharing | StoreEvent::People => true,
            _ => false,
        };
        let versions = Loaded::new(cx, move |backend| backend.versions(item), is_mine);
        let have = Loaded::new(cx, move |backend| backend.friend_versions(item), is_mine);
        let access = Loaded::new(cx, move |backend| backend.preview_share(item, wanted), is_mine);
        let [text, name, my_name] = ["For example: the crash is fixed", "For example: December Update", "Your name"]
            .map(|hint| cx.new(|cx| InputState::new(window, cx).placeholder(hint)));
        let mut _subscriptions = vec![
            cx.observe_in(&versions, window, |page, _, window, cx| page.learnt(window, cx)),
            cx.observe_in(&have, window, |page, _, window, cx| page.learnt(window, cx)),
            cx.observe_in(&access, window, |page, _, window, cx| page.learnt(window, cx)),
            cx.subscribe_in(&crate::app::store(cx), window, |page, _, event: &StoreEvent, window, cx| match event {
                StoreEvent::Settings | StoreEvent::People => page.learnt(window, cx),
                StoreEvent::Library => cx.notify(),
                _ => {}
            }),
        ];
        for field in [&text, &name, &my_name] {
            _subscriptions.push(cx.subscribe_in(
                field,
                window,
                |page, field, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => page.press_main(window, cx),
                    InputEvent::Change if *field == page.text => page.shorten(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ));
        }
        let me = run_in(
            window,
            cx,
            |backend| backend.my_device(),
            |page: &mut Self, me, window, cx| {
                if let Ok(me) = me {
                    page.my_name.update(cx, |name, cx| name.set_value(me.display_name, window, cx));
                }
            },
        );
        me.detach();
        let mut page = Self {
            item,
            wanted,
            chosen: to,
            inside: matches!(to, Some(OfferTo::Group(_))),
            versions,
            have,
            access,
            ahead: None,
            text,
            writing: false,
            newer: None,
            name,
            my_name,
            coming: None,
            file: None,
            asking: None,
            awaited: None,
            failure: None,
            scroll: ScrollHandle::new(),
            members_scroll: ScrollHandle::new(),
            rows: HashMap::new(),
            resting: cx.focus_handle(),
            _picking: None,
            _private: None,
            _subscriptions,
        };
        page.learnt(window, cx);
        page
    }

    /// Where the focus goes when the page opens: the chosen person, or the main
    /// button.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_chosen(cx);
        let row = self.chosen.filter(|_| !self.stands_alone(cx)).and_then(|chosen| self.rows.get(&chosen));
        row.unwrap_or(&self.resting).focus(window, cx);
    }

    /// Brings the chosen one into view, and at an end of what can be seen also the
    /// next one, which the fade then lies on.
    fn show_chosen(&self, cx: &App) {
        let (Some(build), Some(to)) = (self.asked_for(cx), self.chosen) else { return };
        let at = self.with_facts(build, cx, |facts| facts.rows().iter().position(|row| row.to() == to));
        let Some(at) = at else { return };
        if at >= self.scroll.bottom_item() {
            self.scroll.scroll_to_item((at + 1).min(self.rows.len().saturating_sub(1)));
        } else if at <= self.scroll.top_item() {
            self.scroll.scroll_to_item(at.saturating_sub(1));
        }
    }

    /// `Escape`: the field for a line, the members of a group and *Someone new* are
    /// closed before the page is left.
    pub fn close_something(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.writing {
            self.writing = false;
        } else if self.can_go_back_to_list(cx) {
            self.show_list(window, cx);
            return true;
        } else {
            return false;
        }
        self.focus(window, cx);
        cx.notify();
        true
    }

    fn sharing(&self, cx: &App) -> bool {
        crate::app::store(cx).read(cx).settings().ready().is_some_and(|settings| settings.sharing_enabled)
    }

    /// What everybody on the page is judged by, for the version on it.
    fn with_facts<R>(&self, build: BuildId, cx: &App, read: impl FnOnce(&Facts) -> R) -> R {
        let people = crate::app::store(cx).read(cx).people();
        read(&Facts {
            item: self.item,
            build,
            versions: self.versions.read(cx).ready().map_or(&[], Vec::as_slice),
            have: self.have.read(cx).ready().map_or(&[], Vec::as_slice),
            shared_with: self.access.read(cx).ready().map_or(&[], |access| access.shared_with.as_slice()),
            people: &people,
        })
    }

    fn installed(&self, cx: &App) -> Option<BuildId> {
        let versions = self.versions.read(cx).ready()?;
        versions.iter().find(|version| version.is_current).map(|version| version.build)
    }

    /// The version that would be offered to somebody new.
    fn asked_for(&self, cx: &App) -> Option<BuildId> {
        self.wanted.or_else(|| self.installed(cx))
    }

    /// The version on the page: while an offer to the chosen one is open, the one
    /// that was offered.
    fn build(&self, cx: &App) -> Option<BuildId> {
        let build = self.asked_for(cx)?;
        let other = self
            .chosen
            .and_then(|to| self.with_facts(build, cx, |facts| facts.other_offer(to).map(|offer| offer.version.build)));
        Some(other.unwrap_or(build))
    }

    fn title(&self, build: BuildId, cx: &App) -> Option<String> {
        let known = self.versions.read(cx).ready().and_then(|versions| versions.iter().find(|v| v.build == build));
        if let Some(known) = known {
            return known.title.clone();
        }
        // Its files are gone, but what was offered is still called something.
        let people = crate::app::store(cx).read(cx).people();
        let offer = people.offers.iter().find(|offer| offer.item == self.item && offer.version.build == build);
        offer.and_then(|offer| offer.version.title.clone())
    }

    /// Something was read, or somebody has answered.
    fn learnt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let people = crate::app::store(cx).read(cx).people();
        self.awaited = self.awaited.filter(|awaited| match awaited {
            Awaited::There(id) => !people.offers.iter().any(|offer| offer.id == *id),
            Awaited::Gone(id) => people.offers.iter().any(|offer| offer.id == *id),
        });
        self.follow_invitation(window, cx);
        // What was typed was the name of this version, not of the next one without one.
        let has_name = self.asked_for(cx).is_some_and(|build| self.title(build, cx).is_some());
        if has_name && !self.name.read(cx).value().is_empty() {
            self.name.update(cx, |name, cx| name.set_value("", window, cx));
        }
        let known = self.versions.read(cx).ready().is_some()
            && !matches!(self.have.read(cx).value(), Loadable::Loading)
            && !matches!(self.access.read(cx).value(), Loadable::Loading);
        if let Some(build) = self.asked_for(cx).filter(|_| known) {
            let stays = |facts: &Facts, to: OfferTo| to == OfferTo::SomeoneNew || facts.row(to).is_some();
            let chosen = self.chosen;
            let now = self
                .with_facts(build, cx, |facts| chosen.filter(|to| stays(facts, *to)).unwrap_or_else(|| facts.best()));
            if self.chosen != Some(now) {
                // Whoever was chosen is no friend any more, or nobody was yet.
                let had_focus = chosen.and_then(|to| self.rows.get(&to)).is_some_and(|row| row.is_focused(window));
                let first = chosen.is_none() && self.resting.is_focused(window);
                self.chosen = Some(now);
                self.inside = false;
                self.make_rows(cx);
                self.show_chosen(cx);
                if had_focus || first {
                    self.focus(window, cx);
                }
            }
        }
        self.make_rows(cx);
        self.look_ahead(cx);
        cx.notify();
    }

    fn make_rows(&mut self, cx: &mut Context<Self>) {
        let Some(build) = self.asked_for(cx) else { return };
        let listed: Vec<OfferTo> = self.with_facts(build, cx, |facts| facts.rows().iter().map(Row::to).collect());
        self.rows.retain(|to, _| listed.contains(to));
        for to in listed {
            self.rows.entry(to).or_insert_with(|| cx.focus_handle());
        }
    }

    /// Whoever was invited has come: the page is about them from now on.
    fn follow_invitation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waits = match (&self.coming, self.chosen) {
            (Some(Coming::Copied(invitation)), _) => invitation.id,
            (_, Some(OfferTo::Invited(id))) => id,
            _ => return,
        };
        let people = crate::app::store(cx).read(cx).people();
        let used = people.invitations.iter().find(|invitation| invitation.id == waits);
        let Some(who) = used.and_then(|invitation| invitation.used_by.as_ref()).map(|who| who.id) else { return };
        if !people.friends.iter().any(|friend| friend.id == who) {
            // The friend is read a moment later.
            return;
        }
        (self.coming, self.chosen, self.inside) = (Some(Coming::Came(who)), Some(OfferTo::Friend(who)), false);
        self.resting.focus(window, cx);
    }

    /// Asks how large a patch from their version to the one on the page would be,
    /// which also says whether one can be made here.
    fn look_ahead(&mut self, cx: &mut Context<Self>) {
        let between = match (self.build(cx), self.chosen) {
            (Some(build), Some(OfferTo::Friend(who))) => {
                let theirs = self.with_facts(build, cx, |facts| facts.theirs(who).map(|theirs| theirs.version.build));
                theirs.filter(|theirs| *theirs != build).map(|theirs| (theirs, build))
            }
            _ => None,
        };
        let Some(between) = between else {
            self.ahead = None;
            return;
        };
        if self.ahead.as_ref().is_some_and(|ahead| ahead.between == between) {
            return;
        }
        let item = self.item;
        let _task = run(
            cx,
            move |backend| {
                let base = PatchBase::KnownVersion { item, build: between.0 };
                backend.estimate_patch(base, PatchTarget::KnownVersion { item, build: between.1 })
            },
            |page: &mut Self, found, cx| {
                if let Some(ahead) = &mut page.ahead {
                    // Without a size the page says what it is at most.
                    ahead.found = Some(found.unwrap_or_default().map(|found| found.estimated_bytes));
                    cx.notify();
                }
            },
        );
        self.ahead = Some(Ahead { between, found: None, _task });
    }

    /// How much a friend will have to fetch.
    fn size_for(&self, who: DeviceId, build: BuildId, cx: &App) -> Size {
        let exact = self.with_facts(build, cx, |facts| {
            facts.theirs(who).filter(|_| self.installed(cx) == Some(build)).and_then(|theirs| theirs.download_bytes)
        });
        if let Some(bytes) = exact {
            return Size::About(bytes);
        }
        match self.ahead.as_ref().map(|ahead| ahead.found) {
            Some(None) => return Size::Asking,
            Some(Some(Some(bytes))) => return Size::About(bytes),
            Some(Some(None)) | None => {}
        }
        let version = self.versions.read(cx).ready().and_then(|all| all.iter().find(|version| version.build == build));
        version.filter(|version| version.full_size > 0).map_or(Size::Unknown, |version| Size::AtMost(version.full_size))
    }

    /// What friends are told in one line, which only an offer that waits still has.
    fn shorten(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value();
        if text.chars().count() > LONGEST_LINE {
            let cut: String = text.chars().take(LONGEST_LINE).collect();
            self.text.update(cx, |field, cx| field.set_value(cut, window, cx));
        }
        cx.notify();
    }

    /// The engine was asked for something and has not done it yet.
    fn is_asking(&self) -> bool {
        self.asking.is_some() || self.awaited.is_some()
    }

    fn choose(&mut self, to: OfferTo, window: &mut Window, cx: &mut Context<Self>) {
        // What is under way is about the one who is chosen.
        if self.is_asking() || self.file.as_ref().is_some_and(|file| file.is_working(cx)) {
            return;
        }
        let has_offer = self.asked_for(cx).is_some_and(|build| {
            self.with_facts(build, cx, |facts| {
                matches!(facts.standing(to), Standing::Group(_)) || facts.other_offer(to).is_some()
            })
        });
        self.inside = matches!(to, OfferTo::Group(_)) && has_offer;
        (self.chosen, self.coming, self.file, self.failure) = (Some(to), None, None, None);
        self.look_ahead(cx);
        self.focus(window, cx);
        cx.notify();
    }

    /// The arrows choose the next one at once.
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(build) = self.asked_for(cx) else { return };
        let chosen = self.chosen;
        let next = self.with_facts(build, cx, |facts| {
            let rows: Vec<OfferTo> =
                facts.rows().into_iter().filter(|row| facts.can_choose(*row)).map(|row| row.to()).collect();
            let now = rows.iter().position(|to| Some(*to) == chosen)?;
            let next = now.saturating_add_signed(by).min(rows.len() - 1);
            (next != now).then(|| rows[next])
        });
        if let Some(next) = next {
            self.choose(next, window, cx);
            // The members of a group open on a click or `Enter`, not in passing.
            self.inside = false;
            self.focus(window, cx);
        }
    }

    /// `Enter` on the chosen one.
    fn press_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.chosen else { return };
        if matches!(to, OfferTo::Group(_)) && self.group_offer(cx).is_some() {
            return self.choose(to, window, cx);
        }
        self.press_main(window, cx);
    }

    /// The open offer to the chosen group.
    fn group_offer(&self, cx: &App) -> Option<Offer> {
        let (build, to) = (self.build(cx)?, self.chosen?);
        self.with_facts(build, cx, |facts| match facts.standing(to) {
            Standing::Group(offer) => Some(offer.clone()),
            _ => None,
        })
    }

    /// Something stands in place of the list, and there is a list to go back to.
    fn can_go_back_to_list(&self, cx: &App) -> bool {
        !self.rows.is_empty() && self.sharing(cx) && self.stands_alone(cx)
    }

    /// Somebody new, a group with its members, or friends while sharing is off:
    /// not the list.
    fn stands_alone(&self, cx: &App) -> bool {
        !self.sharing(cx)
            || self.rows.is_empty()
            || self.chosen == Some(OfferTo::SomeoneNew)
            || matches!(self.coming, Some(Coming::Copied(_)))
            || (self.inside && self.group_offer(cx).is_some())
    }

    fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inside = false;
        self.failure = None;
        self.coming = None;
        if self.chosen == Some(OfferTo::SomeoneNew) {
            self.chosen = None;
            self.learnt(window, cx);
        }
        self.inside = false;
        self.focus(window, cx);
        cx.notify();
    }

    fn done(&self, window: &mut Window, cx: &mut Context<Self>) {
        nav::finish(Place::Folder { id: self.item, tab: nav::ItemTab::Versions }, window, cx);
    }

    /// Whom the chosen one is for the engine.
    fn audience(&self, cx: &App) -> Option<Audience> {
        let people = crate::app::store(cx).read(cx).people();
        match self.chosen? {
            OfferTo::Friend(id) => {
                let friend = people.friends.iter().find(|friend| friend.id == id)?;
                Some(Audience::Friend { id, name: friend.name.clone() })
            }
            OfferTo::Group(id) => {
                let group = people.groups.iter().find(|group| group.id == id)?;
                Some(Audience::Group { id, name: group.name.clone() })
            }
            OfferTo::Invited(_) | OfferTo::SomeoneNew => None,
        }
    }

    fn typed(field: &Entity<InputState>, cx: &App) -> Option<String> {
        let text = field.read(cx).value().trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// The name that a version without one was given here.
    fn new_name(&self, build: BuildId, cx: &App) -> Option<String> {
        Self::typed(&self.name, cx).filter(|_| self.title(build, cx).is_none())
    }

    /// Asks first about what looks private, the first time that somebody can get
    /// this folder. Then `go_on`.
    fn after_private_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let access = match self.access.read(cx).value() {
            Loadable::Ready(access) => access,
            Loadable::Loading => return,
            // Nothing goes out that nobody could look through.
            Loadable::Failed(failure) => {
                self.failure = Some(failure.clone());
                self.access.update(cx, |access, cx| access.reload(cx));
                return cx.notify();
            }
        };
        if !access.shared_with.is_empty() || access.sensitive.is_empty() {
            return go_on(self, window, cx);
        }
        let (item, files) = (self.item, access.sensitive.clone());
        let question = cx.new(|cx| PrivateFilesDialog::new(item, files, cx));
        let agreed = move |page: &mut Self, _: &Entity<_>, _: &Agreed, window: &mut Window, cx: &mut Context<Self>| {
            go_on(page, window, cx);
        };
        self._private = Some(cx.subscribe_in(&question, window, agreed));
        nav::open_dialog(nav::Dialog::PrivateFiles(question), window, cx);
    }

    fn offer(&mut self, build: BuildId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_asking() {
            self.after_private_files(window, cx, move |page, window, cx| page.send(build, window, cx));
        }
    }

    fn send(&mut self, build: BuildId, window: &mut Window, cx: &mut Context<Self>) {
        let (audience, invitation) = match self.chosen {
            Some(OfferTo::Invited(id)) => (Vec::new(), Some(id)),
            _ => match self.audience(cx) {
                Some(audience) => (vec![audience], None),
                None => return,
            },
        };
        let (item, name) = (self.item, self.new_name(build, cx));
        let (order, text) = (self.order(build, cx), Self::typed(&self.text, cx));
        self.failure = None;
        self.asking = Some(run_in(
            window,
            cx,
            move |backend| {
                if let Some(name) = name {
                    backend.edit_version(item, build, VersionEdit { name: Some(name), ..VersionEdit::default() })?;
                }
                let follows = Order::tell(order, backend, item, build)?;
                backend.offer(OfferRequest { item, build, audience, invitation, follows, text, allow_uploads: true })
            },
            |page, offered, window, cx| {
                page.asking = None;
                match offered {
                    Ok(offer) => {
                        page.awaited = Some(Awaited::There(offer));
                        page.writing = false;
                        page.text.update(cx, |text, cx| text.set_value("", window, cx));
                        page.inside = matches!(page.chosen, Some(OfferTo::Group(_)));
                        // It may be there already.
                        page.learnt(window, cx);
                    }
                    Err(failure) => page.failure = Some(failure),
                }
                // *Done* is the next thing to do.
                page.resting.focus(window, cx);
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Turns sharing on if it is off, makes an invitation that this version goes
    /// with, and copies it.
    fn invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_asking() {
            self.after_private_files(window, cx, Self::make_invitation);
        }
    }

    fn make_invitation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(build) = self.asked_for(cx) else { return };
        let my_name = Self::typed(&self.my_name, cx).filter(|_| !self.sharing(cx));
        let (item, name) = (self.item, self.new_name(build, cx));
        let (order, text) = (self.order(build, cx), Self::typed(&self.text, cx));
        self.failure = None;
        self.asking = Some(run_in(
            window,
            cx,
            move |backend| {
                if let Some(name) = name {
                    backend.edit_version(item, build, VersionEdit { name: Some(name), ..VersionEdit::default() })?;
                }
                let follows = Order::tell(order, backend, item, build)?;
                invite(backend, For::Friends, my_name.as_deref(), Some(Offered { item, build, follows, text }))
            },
            |page, made, window, cx| {
                page.asking = None;
                match made {
                    Ok(made) => {
                        invitation::copy(&made, cx);
                        page.chosen = Some(OfferTo::Invited(made.id));
                        page.coming = Some(Coming::Copied(made));
                        page.writing = false;
                    }
                    Err(failure) => page.failure = Some(failure),
                }
                page.resting.focus(window, cx);
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn turn_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::app::store(cx).update(cx, |store, cx| {
            store.change_settings(|settings| settings.sharing_enabled = true, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// Acts at once: nothing is lost by it, and it can be offered again.
    fn take_back(&mut self, offer: OfferId, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_asking() {
            return;
        }
        (self.coming, self.inside, self.failure) = (None, false, None);
        self.asking = Some(run_in(
            window,
            cx,
            move |backend| backend.withdraw_offer(offer),
            move |page, gone, window, cx| {
                page.asking = None;
                match gone {
                    Ok(()) => page.awaited = Some(Awaited::Gone(offer)),
                    Err(failure) => page.failure = Some(failure),
                }
                page.learnt(window, cx);
                page.focus(window, cx);
            },
        ));
        cx.notify();
    }

    fn make_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(build), Some(OfferTo::Friend(who))) = (self.build(cx), self.chosen) else { return };
        let theirs = self.with_facts(build, cx, |facts| facts.theirs(who).cloned());
        let Some(theirs) = theirs else { return };
        let folder_name = crate::app::store(cx).read(cx).item(self.item).map(|item| item.name.clone());
        let title = self.title(build, cx);
        self.failure = None;
        self.file = Some(FileFor::new(self.item, folder_name.unwrap_or_default(), theirs, (build, title), window, cx));
        self.resting.focus(window, cx);
        cx.notify();
    }

    /// A patch from their version can be made here.
    fn can_make_file(&self) -> bool {
        self.ahead.as_ref().is_some_and(|ahead| matches!(ahead.found, Some(Some(_))))
    }

    /// The create page with this version as the new one.
    fn open_create_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.asked_for(cx).map(|build| PatchTarget::KnownVersion { item: self.item, build });
        nav::new_patch(PatchSides { from: None, to }, window, cx);
    }

    /// The versions that can be offered: those that are complete here.
    fn choices(&self, cx: &App) -> Vec<(BuildId, String, String)> {
        let Some(versions) = self.versions.read(cx).ready() else { return Vec::new() };
        let here = versions.iter().filter(|version| version.is_current || files_here(version));
        here.map(|version| {
            (version.build, version.title().to_string(), crate::pages::item::date_line(version, versions))
        })
        .collect()
    }

    /// The job that is shown here.
    pub fn job(&self, _: &App) -> Option<udm_api::JobId> {
        self.file.as_ref().and_then(FileFor::job)
    }
}
