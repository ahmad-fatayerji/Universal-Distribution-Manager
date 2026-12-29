//! The left piece of the offer page without a list: somebody new, who gets an
//! invitation, and friends while sharing is off.

use gpui_kit::*;

use super::people::{after_disc, beside_disc};
use super::{Coming, OfferPage};
use crate::nav::OfferTo;
use crate::pages::item::day;
use crate::theme::{dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::person::Disc;
use crate::ui::room::Room;
use crate::ui::text_input;

impl OfferPage {
    /// Whoever is invited, before and after.
    pub(super) fn someone_new(&self, room: &Room, cx: &mut Context<Self>) -> AnyElement {
        let sharing = self.sharing(cx);
        let words = match (&self.coming, sharing) {
            (Some(Coming::Copied(invitation)), _) => format!(
                "Waiting for your friend. The invitation can be used once, until {}. Whoever has it can use it.",
                day(invitation.expires)
            ),
            (_, false) => {
                "This turns on sharing: friends can then get what you offer them, straight from this PC, and \
                           nothing else."
                    .into()
            }
            (_, true) => "You can then offer each other versions of your folders. Nobody gets anything else.".into(),
        };
        // The inviter's name is only asked for the first time.
        let field = (!sharing && self.coming.is_none()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(dp(14.0))
                .pt(dp(18.0))
                .child(div().flex_none().text_color(tokens(cx).fg_muted).child("They see you as"))
                .child(div().w(dp(180.0)).child(text_input(&self.my_name, "They see you as")))
                .into_any_element()
        });
        self.by_themselves(Disc::new_person(), "Someone new", words, field, room, cx)
    }

    /// Sharing is off, and there are friends from before.
    pub(super) fn your_friends(&self, room: &Room, cx: &mut Context<Self>) -> AnyElement {
        let words = "They can get what you offer them, straight from this PC, and nothing else.".to_string();
        self.by_themselves(Disc::group(), "Your friends", words, None, room, cx)
    }

    fn by_themselves(
        &self,
        disc: Disc,
        name: &'static str,
        words: String,
        field: Option<AnyElement>,
        room: &Room,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = tokens(cx);
        let line = div().max_w(dp(400.0)).pt(dp(6.0)).text_color(t.fg_muted).child(words);
        let block = div()
            .flex()
            .flex_none()
            .pl(dp(beside_disc(room)))
            .gap(dp(after_disc(room)))
            .child(disc.large())
            .child(div().flex_1().min_w_0().child(version_name(name, room).truncate()).child(line).children(field));
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .children(self.can_go_back_to_list(cx).then(|| self.all_friends(room, cx)))
            .child(block)
            .into_any_element()
    }

    /// The chosen one is somebody who has still to come.
    pub(super) fn is_about_someone_new(&self) -> bool {
        matches!(self.coming, Some(Coming::Copied(_))) || self.chosen == Some(OfferTo::SomeoneNew)
    }
}
