//! The offer page as it looks: who it goes to upper left, the version lower right,
//! and the foot, which says every state once.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::*;
use udm_api::{BuildId, Offer, OfferState, format};

use super::file::Stage;
use super::model::{Row, Says, Size, Standing, says};
use super::people::copy_again;
use super::{Coming, OfferPage};
use crate::flows::on_page;
use crate::nav::OfferTo;
use crate::pages::item::date_line;
use crate::store::Loadable;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::folder::{FolderSurface, Lines, OFFER, Piece};
use crate::ui::menu::{MenuItem, MenuRow, menu_below};
use crate::ui::page::{Foot, PageFrame};
use crate::ui::room::Room;
use crate::ui::seam::SeamState;
use crate::ui::{ErrorNotice, icon, neutral_button, quiet_button, text_input};

/// What the main button does.
#[derive(Clone, Copy, PartialEq)]
enum Main {
    Nothing,
    LoadAgain,
    TurnOn,
    Invite,
    Offer(BuildId),
    File,
    Done,
}

impl OfferPage {
    /// What the page says about the chosen one.
    fn says(&self, cx: &App) -> Option<Says> {
        let build = self.build(cx)?;
        let to = self.chosen?;
        let size = match to {
            OfferTo::Friend(who) => self.size_for(who, build, cx),
            _ => Size::Unknown,
        };
        let title = self.title(build, cx);
        let mut says = self.with_facts(build, cx, |facts| {
            let row = facts.row(to)?;
            let mut says = says(facts, row, title.as_deref(), size);
            if let (Row::Friend(friend), Some(Coming::Came(who))) = (row, &self.coming)
                && *who == friend.id
                && matches!(facts.standing(to), Standing::Person { state: OfferState::Offered, .. })
            {
                says.line = Some(format!("{} has used your invitation, and decides when to get it.", friend.name));
            }
            Some(says)
        })?;
        if size == Size::Asking && says.offer {
            says.headline = Default::default();
        }
        Some(says)
    }

    /// Sharing is off, but there are friends from before.
    fn is_off_with_friends(&self, cx: &App) -> bool {
        !self.sharing(cx) && !self.rows.is_empty() && !matches!(self.coming, Some(Coming::Copied(_)))
    }

    fn main(&self, says: Option<&Says>, cx: &App) -> Main {
        if matches!(self.versions.read(cx).value(), Loadable::Failed(_)) {
            return Main::LoadAgain;
        }
        if let Some(file) = &self.file {
            return match file.stage(cx) {
                Stage::Failed(_) => Main::File,
                Stage::Done(_) => Main::Done,
                Stage::Starting | Stage::Working(_) => Main::Nothing,
            };
        }
        if self.is_off_with_friends(cx) {
            return Main::TurnOn;
        }
        if matches!(self.coming, Some(Coming::Copied(_))) {
            return Main::Done;
        }
        let Some(asked) = self.asked_for(cx) else { return Main::Nothing };
        if self.chosen == Some(OfferTo::SomeoneNew) {
            return Main::Invite;
        }
        match says {
            Some(says) if says.offer => Main::Offer(asked),
            // Another version is on offer to them than the one that was asked for.
            Some(says) if says.take_back.is_some() && self.build(cx) != Some(asked) => Main::Offer(asked),
            Some(_) => Main::Done,
            None => Main::Nothing,
        }
    }

    pub(super) fn press_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let says = self.says(cx);
        let main = self.main(says.as_ref(), cx);
        if self.is_asking() && main != Main::Done {
            return;
        }
        match main {
            Main::Nothing => {}
            Main::LoadAgain => self.versions.update(cx, |versions, cx| versions.reload(cx)),
            Main::TurnOn => self.turn_on(window, cx),
            Main::Invite => self.invite(window, cx),
            Main::Offer(build) => self.offer(build, window, cx),
            Main::File => self.make_file(window, cx),
            Main::Done => self.done(window, cx),
        }
    }

    fn with_main(&self, foot: Foot, label: impl Into<SharedString>, cx: &mut Context<Self>) -> Foot {
        let page = cx.entity();
        let press = move |window: &mut Window, cx: &mut App| page.update(cx, |page, cx| page.press_main(window, cx));
        foot.main(label, self.is_asking(), press, cx)
    }

    fn foot(&self, says: Option<&Says>, cx: &mut Context<Self>) -> Foot {
        if let Loadable::Failed(failure) = self.versions.read(cx).value() {
            let foot = Foot::failure(failure, cx);
            return self.with_main(foot, "Try again", cx);
        }
        if self.file.is_some() {
            return self.file_foot(cx);
        }
        let main = self.main(says, cx);
        if let Some(failure) = &self.failure {
            let foot = Foot::failure(failure, cx);
            return self.with_main(foot, if main == Main::Done { "Done" } else { "Try again" }, cx);
        }
        let instead = |page: &Self, cx: &mut Context<Self>| {
            let to_page = page.chosen == Some(OfferTo::SomeoneNew);
            neutral_button("file-instead", "Create a file instead").on_click(cx.listener(move |page, _, window, cx| {
                if to_page { page.open_create_page(window, cx) } else { page.make_file(window, cx) }
            }))
        };
        let this_version = || {
            let title = self.asked_for(cx).and_then(|build| self.title(build, cx));
            title.unwrap_or_else(|| "This version".into())
        };
        if main == Main::TurnOn {
            let foot = Foot::new("Sharing is off").line("Your friends and what you offered are still here.", cx);
            return self.with_main(foot, "Turn on sharing", cx);
        }
        if let Some(Coming::Copied(invitation)) = &self.coming {
            let id = invitation.id;
            let line = format!("Send it in a chat. {} is offered as soon as your friend has used it.", this_version());
            let foot = Foot::new("Invitation copied").line(line, cx).button(
                neutral_button("copy-again", "Copy again").on_click(move |_, window, cx| copy_again(id, window, cx)),
            );
            return self.with_main(foot, "Done", cx);
        }
        if main == Main::Invite {
            let foot = Foot::about("", "An invitation", " for one person")
                .line("Send it in a chat. It works once, for 7 days.", cx);
            if self.sharing(cx) {
                return self.with_main(foot, "Copy invitation", cx);
            }
            let foot = foot.button(instead(self, cx));
            return self.with_main(foot, "Turn on and copy invitation", cx);
        }
        let Some(says) = says else { return Foot::new("") };
        let [before, strong, after] = says.headline.clone();
        let mut foot = Foot::about(before, strong, after);
        if let Some(line) = &says.line {
            foot = foot.line(line.clone(), cx);
        }
        if let Some(offer) = says.take_back {
            let busy = self.is_asking();
            foot = foot.button(
                neutral_button("take-back", "Take it back")
                    .on_click(cx.listener(move |page, _, window, cx| page.take_back(offer, window, cx))),
            );
            if busy {
                return self.with_main(foot, "Done", cx);
            }
        }
        let name = self.chosen_name(cx);
        match main {
            Main::Offer(_) if !says.offer => self.with_main(foot, format!("Offer {} instead", this_version()), cx),
            Main::Offer(_) if matches!(self.chosen, Some(OfferTo::Invited(_))) => {
                self.with_main(foot, "Offer it with the invitation", cx)
            }
            Main::Offer(_) => {
                let foot =
                    if self.is_offline(cx) && self.can_make_file() { foot.button(instead(self, cx)) } else { foot };
                self.with_main(foot, format!("Offer to {name}"), cx)
            }
            Main::Nothing => foot,
            _ => self.with_main(foot, "Done", cx),
        }
    }

    fn file_foot(&self, cx: &mut Context<Self>) -> Foot {
        let Some(file) = &self.file else { return Foot::new("") };
        let headline = format!("Creating a file for {}", file.who.name);
        match file.stage(cx) {
            Stage::Starting => Foot::new(headline).line("Getting it ready", cx),
            Stage::Working(job) => on_page::foot(headline, &job, cx),
            Stage::Failed(failure) => {
                let back = neutral_button("leave-file", "Cancel").on_click(cx.listener(|page, _, window, cx| {
                    page.file = None;
                    page.focus(window, cx);
                    cx.notify();
                }));
                self.with_main(Foot::failure(&failure, cx).button(back), "Try again", cx)
            }
            Stage::Done(patch) => {
                let folder = patch.path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
                let line = format!("{}, {}, in {folder}", file.between, format::bytes(patch.patch_bytes));
                let path = patch.path.clone();
                let foot = Foot::new(format!("Patch file for {}", file.who.name)).line(line, cx).button(
                    neutral_button("patch-show", "Show in folder").on_click(move |_, _, cx| cx.reveal_path(&path)),
                );
                self.with_main(foot, "Done", cx)
            }
        }
    }

    fn chosen_name(&self, cx: &App) -> String {
        match self.audience(cx) {
            Some(udm_api::Audience::Friend { name, .. } | udm_api::Audience::Group { name, .. }) => name,
            None => "Someone new".into(),
        }
    }

    fn is_offline(&self, cx: &App) -> bool {
        let Some(OfferTo::Friend(who)) = self.chosen else { return false };
        let people = crate::app::store(cx).read(cx).people();
        people.friends.iter().any(|friend| friend.id == who && friend.presence == udm_api::Presence::Offline)
    }

    /// The offer that the page is about, if there is one.
    fn current_offer(&self, cx: &App) -> Option<Offer> {
        let (build, to) = (self.build(cx)?, self.chosen?);
        self.with_facts(build, cx, |facts| match facts.standing(to) {
            Standing::Person { offer, .. } | Standing::Group(offer) | Standing::Waits(offer) => Some(offer.clone()),
            Standing::NotOffered | Standing::HasIt => None,
        })
    }

    /// The new piece: the version that goes over.
    fn version_piece(&self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Piece {
        let t = tokens(cx);
        let Some(build) = self.build(cx) else { return Piece::new(Empty) };
        let versions = self.versions.read(cx).ready();
        let version = versions.and_then(|versions| versions.iter().find(|version| version.build == build)).cloned();
        let dated = versions.zip(version.as_ref()).map(|(all, version)| date_line(version, all));
        let offer = self.current_offer(cx);
        let label = match (&version, &offer) {
            (Some(version), _) if version.is_current => "Installed",
            (_, Some(offer)) if !offer.available => "No longer on this PC",
            _ => "On this PC",
        };
        let title = self.title(build, cx);
        let ink = if title.is_some() { t.fg } else { t.fg_muted };
        let shown: SharedString = title.clone().unwrap_or_else(|| "Unknown version".into()).into();
        // What goes out can be changed until it was offered.
        let free = offer.is_none()
            && self.file.is_none()
            && self.coming.is_none()
            && !self.is_asking()
            && !self.is_off_with_friends(cx);
        let choices = if free { self.choices(cx) } else { Vec::new() };
        let name = div().flex().min_w_0().items_center().gap(dp(14.0));
        let name = name.child(version_name(shown.clone(), room).min_w_0().truncate().text_color(ink));
        let name = if choices.len() > 1 {
            let page = cx.entity();
            let (opened, chooser) = (page.clone(), page);
            let button = name
                .id("choose-version")
                .role(Role::Button)
                .aria_label(format!("Version: {shown}"))
                .tab_index(0)
                .px(dp(10.0))
                .ml(dp(-10.0))
                .rounded(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .focus_visible(move |s| s.shadow(t.focus_ring_inside()))
                .child(icon(IconName::ChevronDown, 14.0, t.fg_muted).flex_none())
                .on_click(cx.listener(|page, _, _, cx| {
                    page.choosing_version = true;
                    cx.notify();
                }))
                .test_support();
            let entries = move |_: &mut App| {
                let row = |(choice, title, date): &(BuildId, String, String)| {
                    let (page, choice) = (chooser.clone(), *choice);
                    let choose = move |window: &mut Window, cx: &mut App| {
                        page.update(cx, |page, cx| page.choose_version(choice, window, cx));
                    };
                    MenuItem::from(MenuRow::new(title.clone(), choose).second(date.clone()).chosen(choice == build))
                };
                choices.iter().map(row).collect()
            };
            let changed = move |open: bool, _: &mut Window, cx: &mut App| {
                opened.update(cx, |page, cx| {
                    page.choosing_version = open;
                    cx.notify();
                });
            };
            menu_below("versions-to-offer", button, self.choosing_version, changed, entries, window, cx)
                .into_any_element()
        } else {
            name.into_any_element()
        };

        let mut lines = Lines::new(label, name);
        if free && title.is_none() {
            let field = div().w(dp(FIELD)).pt(dp(6.0)).child(text_input(&self.name, "Name"));
            lines = lines.date(field);
        } else {
            // Of a version whose files are gone, the offer still knows the date.
            let offered = || offer.as_ref().map(|offer| crate::ui::date_words(&offer.version.date));
            let date = dated.or_else(offered).unwrap_or_default();
            lines = lines.date(div().text_color(t.fg_muted).child(date));
        }
        match &offer {
            Some(offer) => match &offer.text {
                Some(text) => Piece::lines(lines.note(text)),
                None => Piece::lines(lines),
            },
            None if free && self.can_write(cx) => Piece::lines(lines.action([self.line_field(cx)])),
            None => Piece::lines(lines),
        }
    }

    /// A line goes with an offer, not with nothing.
    fn can_write(&self, cx: &App) -> bool {
        self.is_about_someone_new() || self.says(cx).is_some_and(|says| says.offer)
    }

    /// *Add a line…*, or the field it turns into.
    fn line_field(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.writing {
            let name = match self.chosen {
                Some(OfferTo::Friend(_) | OfferTo::Group(_)) => format!("A line for {}", self.chosen_name(cx)),
                _ => "A line for your friend".into(),
            };
            return div().w(dp(FIELD)).child(text_input(&self.text, name)).into_any_element();
        }
        let add = quiet_button("add-line", Some(IconName::Pencil), "Add a line…", cx);
        let add = add.on_click(cx.listener(|page, _, window, cx| {
            page.writing = true;
            page.text.update(cx, |text, cx| text.focus(window, cx));
            cx.notify();
        }));
        // Its glyph stands below the date.
        div().ml(dp(-12.0)).child(add).into_any_element()
    }

    fn choose_version(&mut self, build: BuildId, window: &mut Window, cx: &mut Context<Self>) {
        (self.wanted, self.choosing_version) = (Some(build), false);
        self.failure = None;
        self.learnt(window, cx);
    }
}

/// The fields in the new piece.
const FIELD: f32 = 240.0;

impl Render for OfferPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Room::of(window);
        let says = self.says(cx);
        let members = self.inside.then(|| self.group_offer(cx)).flatten();
        let (part, left) = if self.versions.read(cx).ready().is_none() {
            let waiting = match self.versions.read(cx).value() {
                Loadable::Failed(failure) => Some(ErrorNotice::new("offer-error", failure.clone())),
                _ => None,
            };
            ("waiting", div().size_full().children(waiting).into_any_element())
        } else if self.is_off_with_friends(cx) {
            ("off", self.your_friends(&room, cx))
        } else if self.is_about_someone_new() || self.rows.is_empty() {
            ("new", self.someone_new(&room, cx))
        } else if let Some(offer) = &members {
            ("members", self.members(offer, &room, window, cx))
        } else {
            ("list", self.list(&room, window, cx))
        };
        let right = self.version_piece(&room, window, cx);
        let foot = self.foot(says.as_ref(), cx);
        let seam = match (&self.file, &self.coming) {
            (Some(file), _) => match file.stage(cx) {
                Stage::Starting => SeamState::Sewing(0.0),
                Stage::Working(job) => on_page::seam(&job),
                Stage::Done(_) => SeamState::Done,
                Stage::Failed(_) => SeamState::Rest,
            },
            (None, Some(Coming::Copied(_))) => SeamState::Waiting,
            (None, _) if self.is_off_with_friends(cx) => SeamState::Rest,
            (None, _) => says.as_ref().map_or(SeamState::Rest, |says| says.seam),
        };
        let work: SharedString = says.map_or_else(String::new, |says| says.headline.concat()).into();
        let about = SharedString::from(format!("{:?}", self.chosen));
        let store = crate::app::store(cx);
        let title = store.read(cx).item(self.item).map(|item| item.name.clone()).unwrap_or_default();
        let frame = PageFrame::new("offer-page", title, move |room| {
            FolderSurface::new("folder", room)
                .pose(OFFER)
                .apart(true)
                .seam(seam)
                .about(about)
                .work(work)
                .part(part)
                .pieces(Piece::filling(left), right)
        });
        let frame = frame.second("Offer to a friend").tall().focus(&self.resting).foot(foot);
        div().id("offer").size_full().text_body().child(frame).on_key_down(cx.listener(
            |page, event: &KeyDownEvent, window, cx| {
                let escape = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
                if escape && page.close_something(window, cx) {
                    cx.stop_propagation();
                }
            },
        ))
    }
}
