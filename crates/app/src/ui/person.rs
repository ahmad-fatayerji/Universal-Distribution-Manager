//! People: a round disc with the first letter of a name, filled while their PC can
//! be reached and hollow while it cannot, and the lines in which they are named. A
//! disc never stands without a name or a sentence beside it, so it is decoration
//! for screen readers.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{PeerRef, Presence};

use crate::store::People;
use crate::theme::{Tokens, dp, tokens};
use crate::ui::folder::lines::said;
use crate::ui::icon;

/// In a row of discs the last one says how many more there are.
const SHOWN: usize = 3;

/// The first letter of a name, or two where somebody else one knows begins with
/// the same one.
pub fn initials<'a>(name: &str, others: impl IntoIterator<Item = &'a str>) -> String {
    let letters = |name: &str| {
        let mut letters = name.chars().filter(|c| c.is_alphanumeric());
        let first = letters.next().or_else(|| name.trim().chars().next()).unwrap_or('?');
        // What stays one letter, as "ß" would become two.
        (first.to_uppercase().next().unwrap_or(first), letters.next())
    };
    let (first, second) = letters(name);
    let shared = others.into_iter().any(|other| letters(other).0 == first);
    std::iter::once(first).chain(second.filter(|_| shared)).collect()
}

#[derive(Clone)]
enum Face {
    Letters(SharedString),
    Group,
    /// Whoever will use an invitation.
    New,
    More(usize),
}

/// 26 across in lines and buttons.
#[derive(IntoElement, Clone)]
pub struct Disc {
    face: Face,
    reachable: bool,
    size: f32,
}

impl Disc {
    /// A friend or a member of a group. Everybody else in `people` decides whether
    /// one letter is enough.
    pub fn of(who: &PeerRef, people: &People) -> Self {
        let letters = initials(&who.name, people.others(who.id));
        Self::with(Face::Letters(letters.into()), who.presence != Presence::Offline)
    }

    pub fn group() -> Self {
        Self::with(Face::Group, true)
    }

    /// Somebody whose name is not known yet.
    pub fn new_person() -> Self {
        Self::with(Face::New, true)
    }

    fn with(face: Face, reachable: bool) -> Self {
        Self { face, reachable, size: 26.0 }
    }

    /// 32 across, in the lists of dialogs and for the members of a group.
    pub fn listed(mut self) -> Self {
        self.size = 32.0;
        self
    }

    /// 44 across, as a tile is.
    pub fn large(mut self) -> Self {
        self.size = 44.0;
        self
    }
}

impl RenderOnce for Disc {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let ink = if self.reachable { t.fg } else { t.fg_muted };
        let (letter, glyph) = if self.size > 40.0 { (17.0, 18.0) } else { (13.0, 13.0) };
        let disc = div()
            .flex_none()
            .size(dp(self.size))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(dp(letter))
            .line_height(dp(letter))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .map(|disc| match (&self.face, self.reachable) {
                (Face::More(_), _) => disc.bg(t.tile).text_color(t.fg_muted),
                (_, true) => disc.bg(t.face),
                (_, false) => disc.border(px(1.5)).border_color(t.fg_faint),
            });
        match self.face {
            Face::Letters(letters) => disc.child(letters),
            Face::More(count) => disc.child(SharedString::from(format!("+{count}"))),
            Face::Group => disc.child(icon(IconName::Users, glyph, ink)),
            Face::New => disc.child(icon(IconName::UserPlus, glyph, ink)),
        }
    }
}

/// Several people as one mark: at most three, then how many more. `ground` is what
/// they lie on, which shows between them.
pub fn discs(mut people: Vec<Disc>, ground: Hsla) -> Div {
    if people.len() > SHOWN {
        let more = people.len() - SHOWN;
        let size = people[0].size;
        people.truncate(SHOWN);
        people.push(Disc { face: Face::More(more), reachable: true, size });
    }
    // Each lies 6 over the one before it, with a ring of 2 around it.
    div().flex().flex_none().children(people.into_iter().enumerate().map(|(at, disc)| {
        let ring = div().flex_none().p(dp(2.0)).rounded_full().bg(ground).child(disc);
        ring.my(dp(-2.0)).mr(dp(-2.0)).ml(dp(if at == 0 { -2.0 } else { -8.0 }))
    }))
}

/// "Robin offers" with their disc: what a piece of the folder is called.
pub fn person_label(disc: impl IntoElement, words: impl Into<SharedString>) -> Div {
    after_disc(disc, said(words))
}

fn after_disc(disc: impl IntoElement, words: impl IntoElement) -> Div {
    div().flex().min_w_0().items_center().gap(dp(10.0)).child(disc).child(div().min_w_0().truncate().child(words))
}

/// A line about somebody that leads to them. The disc stands where text would.
pub fn person_line(
    id: impl Into<ElementId>,
    disc: impl IntoElement,
    words: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let t: Tokens = tokens(cx);
    let (id, words) = (id.into(), words.into());
    let group = SharedString::from(id.to_string());
    let button = Button::new(id).ghost().rounded(px(10.0)).h(dp(36.0)).px(dp(10.0)).ml(dp(-8.0)).max_w_full();
    button.accessibility_label(words.clone()).group(group.clone()).child(
        after_disc(disc, words)
            .text_size(dp(15.0))
            .line_height(dp(22.0))
            .font_weight(FontWeight::NORMAL)
            .text_color(t.fg_muted)
            .group_hover(group, move |line| line.text_color(t.fg)),
    )
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::initials;

    #[test]
    fn one_letter_is_enough_unless_somebody_shares_it() {
        assert_eq!(initials("Robin", ["Sam", "Kim"]), "R");
        assert_eq!(initials("robin", []), "R");
        assert_eq!(initials("Robin", ["Rita", "Sam"]), "Ro");
        assert_eq!(initials("Rita", ["robin"]), "Ri");
        assert_eq!(initials("Robin", ["Röschen"]), "Ro");
        // Two people of one name look alike; the name stands beside it anyway.
        assert_eq!(initials("Sam", ["Sam"]), "Sa");
    }

    #[test]
    fn any_name_has_a_letter() {
        assert_eq!(initials("  “Ada” L.", []), "A");
        assert_eq!(initials("J", ["Jo"]), "J");
        assert_eq!(initials("ßen", []), "S");
        assert_eq!(initials("中村", ["中田"]), "中村");
        assert_eq!(initials("✦✦", []), "✦");
        assert_eq!(initials("   ", []), "?");
        assert_eq!(initials("", [""]), "?");
    }
}
