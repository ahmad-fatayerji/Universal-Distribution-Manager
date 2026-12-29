//! The new piece at rest: the version that could come next, from whom, and what
//! getting it takes.

use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Availability, CollectionId, IncomingOffer, IncomingState, LibraryItem, OfferAnswer, OfferedFolder, Presence,
    Relationship, UpdateSource, VersionInfo, format, peer_names,
};

use super::super::ItemPage;
use super::super::versions::{date_line, files_here};
use super::{Scene, muted, named, plain_name};
use crate::nav;
use crate::store::perform_then;
use crate::theme::dp;
use crate::ui::folder::Lines;
use crate::ui::folder::lines::said;
use crate::ui::person::{Disc, person_label};
use crate::ui::room::Step;
use crate::ui::{big, main_button, neutral_button, quiet_button};

/// A version with a longer title gets *Get it* on its button.
const BUTTON_NAME: usize = 18;

/// The version that stands in the new piece, and the offer it came with.
#[derive(Clone, Copy)]
pub(in super::super) struct Next<'a> {
    pub version: &'a VersionInfo,
    pub offer: Option<&'a IncomingOffer>,
    /// It is offered for a folder that this one only looks like.
    pub elsewhere: bool,
}

/// Whether an offer is for that folder, or for one that it looks like.
pub(crate) fn is_for(offer: &IncomingOffer, item: &LibraryItem) -> bool {
    offer.item == item.id || matches!(&offer.folder, OfferedFolder::LooksLike(path) if *path == item.path)
}

/// Which version that is: the newest one that somebody offers and that is not
/// older; else another one that can be got and is not older, one that is known to
/// be newer before the others; else the newest one that is known to be newer and
/// complete here. The versions come with the newest first, where that is known.
pub(in super::super) fn next_version<'a>(
    item: &LibraryItem,
    versions: &'a [VersionInfo],
    offers: &'a [IncomingOffer],
) -> Option<Next<'a>> {
    let fits = |version: &VersionInfo| !version.is_current && !matches!(version.relationship, Relationship::Older(_));
    let is_newer = |version: &&VersionInfo| matches!(version.relationship, Relationship::Newer(_));
    let offered = offers.iter().filter(|offer| is_for(offer, item) && offer.state != IncomingState::HasIt);
    let offered = offered.filter_map(|offer| {
        let elsewhere = offer.item != item.id;
        let version = match elsewhere {
            // This folder knows nothing about it but what came with the offer.
            true => (!versions.iter().any(|known| known.build == offer.version.build)).then_some(&offer.version),
            false => versions.iter().find(|version| version.build == offer.version.build),
        }?;
        fits(version).then_some(Next { version, offer: Some(offer), elsewhere })
    });
    let place = |next: &Next| versions.iter().position(|version| version.build == next.version.build);
    offered.min_by_key(|next| place(next).unwrap_or(usize::MAX)).or_else(|| {
        let mut to_get = versions.iter().filter(|v| fits(v) && v.availability == Availability::NeedsDownload);
        let found = to_get.clone().find(is_newer).or_else(|| to_get.next());
        let version = found.or_else(|| versions.iter().filter(is_newer).find(|version| files_here(version)))?;
        Some(Next { version, offer: None, elsewhere: false })
    })
}

/// What can be said about the order, where it is not known.
fn order_sentence(relationship: Relationship) -> Option<&'static str> {
    match relationship {
        Relationship::Newer(_) | Relationship::Older(_) | Relationship::Same => None,
        Relationship::Divergent | Relationship::Alternative => Some("Neither one is newer."),
        Relationship::Unknown => Some("Which one is newer is not known."),
    }
}

/// What getting a version is called, before its name and alone. That it is an
/// update is only said if it is known to be newer.
pub(crate) fn verbs(relationship: Relationship, here: bool) -> (&'static str, &'static str) {
    match relationship {
        Relationship::Newer(_) => ("Update to", "Update"),
        _ if here => ("Switch to", "Switch"),
        _ => ("Get", "Get it"),
    }
}

/// What the button says, and all of what it stands for.
pub(in super::super) fn get_label(version: &VersionInfo, (verb, alone): (&str, &str)) -> (String, String) {
    let whole = format!("{verb} {}", version.title());
    match &version.title {
        Some(title) if title.chars().count() <= BUTTON_NAME => (whole.clone(), whole),
        _ => (alone.into(), whole),
    }
}

/// How much getting it takes, and from whom where no offer says it.
fn price(version: &VersionInfo, offered: bool) -> String {
    let size = match (version.download_bytes, version.full_size) {
        (Some(0), _) => return "Nothing to download".into(),
        (Some(bytes), _) => format::bytes(bytes),
        (None, 0) => "Size not known yet".into(),
        (None, full) => format!("At most {}", format::bytes(full)),
    };
    match version.peers.as_slice() {
        peers if !offered && !peers.is_empty() => format!("{size} from {}", peer_names(peers)),
        _ => size,
    }
}

/// *Not now*: asks nothing, and says what happened once it has.
fn not_now(offer: &IncomingOffer, still: &'static str, alone: bool, cx: &App) -> Button {
    let (id, who) = (offer.id, offer.from.name.clone());
    refuse_button(alone, cx).on_click(move |_, window, cx| {
        let told = format!("{who} is told: not now. {still}");
        perform_then(
            window,
            cx,
            move |backend| backend.answer_offer(id, OfferAnswer::NotNow),
            move |(), window, cx| nav::report(told, window, cx),
        );
    })
}

/// Its words begin on the text line where no button is before it, or where it may be
/// on a line of its own.
pub(in super::super) fn refuse_button(alone: bool, cx: &App) -> Button {
    quiet_button("not-now", None, "Not now", cx).when(alone, |button| button.ml(dp(-12.0)))
}

impl ItemPage {
    pub(super) fn available(&self, scene: &Scene, next: Next, cx: &mut Context<Self>) -> (Lines, bool) {
        let id: CollectionId = scene.item.id;
        let Next { version, offer, elsewhere } = next;
        let here = !elsewhere && files_here(version);
        let holders = offer.map(|offer| &offer.from).into_iter().chain(&version.peers);
        let offline =
            !here && holders.clone().next().is_some() && holders.clone().all(|peer| peer.presence == Presence::Offline);
        let turned_down = offer.is_some_and(|offer| offer.state == IncomingState::NotNow);
        let label = match offer {
            Some(offer) => {
                let words = match turned_down {
                    true => format!("Available from {}", offer.from.name),
                    false => format!("{} offers", offer.from.name),
                };
                person_label(Disc::of(&offer.from, &scene.people), words).into_any_element()
            }
            None => said("Available"),
        };
        let date = div().flex().flex_col().child(muted(date_line(version, &scene.data.versions), cx));
        let date =
            date.children(order_sentence(version.relationship).filter(|_| !elsewhere).map(|line| muted(line, cx)));
        let name = match elsewhere {
            true => {
                plain_name(version.title().to_string(), &scene.room, cx, version.title.is_none()).into_any_element()
            }
            false => named(version, &scene.room, &scene.page, cx),
        };
        let mut lines = Lines::new(label, name).date(date);
        if offline {
            let who = offer.map_or_else(|| peer_names(&version.peers), |offer| offer.from.name.clone());
            let is = if offer.is_none() && version.peers.len() > 1 { "are" } else { "is" };
            lines = lines.note_plain(&format!("{who} {is} offline. You can get it once both PCs have UDM open."));
        } else if let Some(text) = offer.and_then(|offer| offer.text.as_deref()) {
            lines = lines.note(text);
        }

        let (mut text, spoken) = get_label(version, verbs(version.relationship, here));
        if elsewhere {
            text.push('…');
        }
        let build = version.build;
        let offered_as = offer.map(|offer| offer.item).filter(|_| elsewhere);
        let get = (!offline && version.availability != Availability::Unavailable).then(|| {
            let button = match turned_down {
                true => neutral_button("get-next", text),
                false => main_button("get-next", text),
            };
            big(button).accessibility_label(spoken).on_click(cx.listener(move |page, _, window, cx| {
                match offered_as {
                    // Its page says first where it goes.
                    Some(item) => nav::open_folder(item, window, cx),
                    None => page.start(UpdateSource::Version { item: id, build }, window, cx),
                }
            }))
        });
        let refuse = offer.filter(|_| !turned_down).map(|offer| {
            not_now(offer, "You can still get it here.", get.is_none() || scene.room.step == Step::Small, cx)
        });
        let beside = match here {
            true => Some("On this PC".to_string()),
            false if offline => None,
            false if version.availability == Availability::Unavailable => Some("Not available right now".into()),
            false => Some(price(version, offer.is_some())),
        };
        let controls = get.map(IntoElement::into_any_element).into_iter();
        let controls = controls.chain(refuse.map(IntoElement::into_any_element));
        let controls = controls.chain(beside.map(|text| beside_words(text, cx)));
        (lines.action(controls), !here)
    }
}

/// Words at the end of a row of buttons. They are set back by the same as a quiet
/// button before them stands out.
pub(in super::super) fn beside_words(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    muted(text, cx).min_h(dp(22.0)).into_any_element()
}

#[cfg(test)]
mod tests {
    use udm_api::Backend as _;

    use super::next_version;
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn what_is_offered_comes_before_what_can_only_be_got() {
        let backend = DemoBackend::manual(DemoState::Full);
        let item = backend.library().expect("sample library").remove(0);
        let versions = backend.versions(item.id).expect("versions");
        let mut offers = backend.incoming_offers().expect("offers");
        let next = next_version(&item, &versions, &offers).expect("an offer");
        assert!(next.offer.is_some() && !next.elsewhere);
        let without = next_version(&item, &versions, &[]).expect("one that can be got");
        assert_eq!(without.version.title(), "V1.4.2");
        assert!(without.offer.is_none());

        // For a folder that this one only looks like.
        offers.retain(|offer| offer.item == item.id);
        offers[0].item = udm_api::CollectionId::new();
        offers[0].folder = udm_api::OfferedFolder::LooksLike(item.path.clone());
        let known = next_version(&item, &versions, &offers).expect("one that can be got");
        assert!(!known.elsewhere, "it has that version among its own");
        let others: Vec<_> = versions.iter().filter(|v| v.build != offers[0].version.build).cloned().collect();
        assert!(next_version(&item, &others, &offers).expect("the offer").elsewhere);
    }
}
