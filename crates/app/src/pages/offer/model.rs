//! Whom a version can be offered to, and what is true of each of them: what they
//! have, what became of an offer, and what the foot says about it.

use udm_api::{
    Audience, BuildId, CollectionId, DeviceId, Friend, FriendVersion, GroupInfo, IssuedInvitation, Offer, OfferId,
    OfferState, OfferedTo, PeerRef, Presence, Relationship, Role, VersionInfo, format,
};

use crate::flows::parts::join_names;
use crate::nav::OfferTo;
use crate::pages::friend_lines::how_many;
use crate::pages::item::day;
use crate::store::People;
use crate::ui::seam::SeamState;

/// What the page knows, about one version of one folder.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    pub item: CollectionId,
    pub build: BuildId,
    pub versions: &'a [VersionInfo],
    /// Which versions friends were last heard to have.
    pub have: &'a [FriendVersion],
    pub shared_with: &'a [Audience],
    pub people: &'a People,
}

/// Somebody in the list.
#[derive(Clone, Copy)]
pub enum Row<'a> {
    Friend(&'a Friend),
    Group(&'a GroupInfo),
    /// Whoever will use this invitation.
    Invited(&'a IssuedInvitation),
}

impl Row<'_> {
    pub fn to(&self) -> OfferTo {
        match self {
            Self::Friend(friend) => OfferTo::Friend(friend.id),
            Self::Group(group) => OfferTo::Group(group.id),
            Self::Invited(invitation) => OfferTo::Invited(invitation.id),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Friend(friend) => &friend.name,
            Self::Group(group) => &group.name,
            Self::Invited(_) => "Someone new",
        }
    }
}

/// What became of the version with one person or one group.
#[derive(Clone, Copy)]
pub enum Standing<'a> {
    NotOffered,
    /// They have it, and nobody offered it to them from here.
    HasIt,
    Person {
        offer: &'a Offer,
        state: OfferState,
        who: &'a PeerRef,
        /// The group it was offered with, if it was not to them alone.
        with: Option<&'a str>,
    },
    Group(&'a Offer),
    /// For whoever uses the invitation.
    Waits(&'a Offer),
}

fn is_open(state: OfferState) -> bool {
    !matches!(state, OfferState::HasIt | OfferState::NotNow)
}

fn is_to(offer: &Offer, to: OfferTo) -> bool {
    match to {
        OfferTo::Friend(who) => {
            offer.audience.iter().any(|audience| matches!(audience, Audience::Friend { id, .. } if *id == who))
        }
        OfferTo::Group(group) => {
            offer.audience.iter().any(|audience| matches!(audience, Audience::Group { id, .. } if *id == group))
        }
        OfferTo::Invited(invitation) => offer.invitation == Some(invitation),
        OfferTo::SomeoneNew => false,
    }
}

fn entry(offer: &Offer, who: DeviceId) -> Option<&OfferedTo> {
    offer.people.iter().find(|person| person.who.id == who)
}

impl<'a> Facts<'a> {
    pub fn version(&self, build: BuildId) -> Option<&'a VersionInfo> {
        self.versions.iter().find(|version| version.build == build)
    }

    pub fn theirs(&self, who: DeviceId) -> Option<&'a FriendVersion> {
        self.have.iter().find(|friend| friend.who.id == who)
    }

    /// Before, at or after what is installed here, if that is known.
    fn place(&self, build: BuildId) -> Option<i8> {
        let version = self.version(build)?;
        match version.relationship {
            _ if version.is_current => Some(0),
            Relationship::Same => Some(0),
            Relationship::Newer(_) => Some(1),
            Relationship::Older(_) => Some(-1),
            _ => None,
        }
    }

    /// How their version stands to the one on the page. Two versions on the same
    /// side of what is installed are not compared: nobody knows.
    fn theirs_against_ours(&self, who: DeviceId) -> Option<std::cmp::Ordering> {
        let (theirs, ours) = (self.place(self.theirs(who)?.version.build)?, self.place(self.build)?);
        (theirs != ours).then(|| theirs.cmp(&ours))
    }

    pub fn has_newer(&self, who: DeviceId) -> bool {
        self.theirs_against_ours(who).is_some_and(std::cmp::Ordering::is_gt)
    }

    fn has_older(&self, who: DeviceId) -> bool {
        self.theirs_against_ours(who).is_some_and(std::cmp::Ordering::is_lt)
    }

    /// The folder is shared with them, not only with a group they are in.
    pub fn is_direct(&self, to: OfferTo) -> bool {
        self.shared_with.iter().any(|audience| match (audience, to) {
            (Audience::Friend { id, .. }, OfferTo::Friend(who)) => *id == who,
            (Audience::Group { id, .. }, OfferTo::Group(group)) => *id == group,
            _ => false,
        })
    }

    fn shares_with(&self, to: OfferTo) -> bool {
        let in_group = |who: DeviceId| {
            let groups = self.people.groups.iter().filter(|group| self.is_direct(OfferTo::Group(group.id)));
            groups.flat_map(|group| &group.members).any(|member| member.device == who)
        };
        self.is_direct(to) || matches!(to, OfferTo::Friend(who) if in_group(who))
    }

    /// Everybody the page lists: friends the folder is shared with, other friends,
    /// groups, and whoever was invited and has not come yet.
    pub fn rows(&self) -> Vec<Row<'a>> {
        let friends = self.people.friends.iter().filter(|friend| !friend.blocked);
        let (shared, others): (Vec<_>, Vec<_>) =
            friends.partition(|friend| self.shares_with(OfferTo::Friend(friend.id)));
        let friends = shared.into_iter().chain(others).map(Row::Friend);
        let groups = self.people.groups.iter().map(Row::Group);
        // Only an invitation for a friend can bring an offer along.
        let open = |invitation: &&IssuedInvitation| invitation.used_by.is_none() && invitation.group.is_none();
        let invited = self.people.invitations.iter().filter(open).map(Row::Invited);
        friends.chain(groups).chain(invited).collect()
    }

    pub fn row(&self, to: OfferTo) -> Option<Row<'a>> {
        self.rows().into_iter().find(|row| row.to() == to)
    }

    fn offers(&self) -> impl Iterator<Item = &'a Offer> {
        let (item, people) = (self.item, self.people);
        people.offers.iter().filter(move |offer| offer.item == item)
    }

    pub fn standing(&self, to: OfferTo) -> Standing<'a> {
        let build = self.build;
        let of_this = || self.offers().filter(|offer| offer.version.build == build);
        match to {
            OfferTo::SomeoneNew => Standing::NotOffered,
            OfferTo::Invited(_) => {
                of_this().find(|offer| is_to(offer, to)).map_or(Standing::NotOffered, Standing::Waits)
            }
            OfferTo::Group(_) => of_this().find(|offer| is_to(offer, to)).map_or(Standing::NotOffered, Standing::Group),
            OfferTo::Friend(id) => {
                let person = |offer: &'a Offer, with: Option<&'a str>| {
                    let person = entry(offer, id)?;
                    Some(Standing::Person { offer, state: person.state, who: &person.who, with })
                };
                let alone = of_this().filter(|offer| is_to(offer, to)).find_map(|offer| person(offer, None));
                let with_group = || {
                    of_this().find_map(|offer| {
                        let group = offer.audience.iter().find_map(|audience| match audience {
                            Audience::Group { name, .. } => Some(name.as_str()),
                            Audience::Friend { .. } => None,
                        })?;
                        person(offer, Some(group))
                    })
                };
                let has_it = || self.theirs(id).is_some_and(|friend| friend.version.build == build);
                alone
                    .or_else(with_group)
                    .unwrap_or_else(|| if has_it() { Standing::HasIt } else { Standing::NotOffered })
            }
        }
    }

    /// Another version of this folder that was offered to them and still waits for
    /// an answer.
    pub fn other_offer(&self, to: OfferTo) -> Option<&'a Offer> {
        if !matches!(self.standing(to), Standing::NotOffered) {
            return None;
        }
        self.offers().filter(|offer| offer.version.build != self.build && is_to(offer, to)).find(|offer| match to {
            OfferTo::Friend(who) => entry(offer, who).is_some_and(|person| is_open(person.state)),
            _ => !offer.is_answered(),
        })
    }

    pub fn can_choose(&self, row: Row) -> bool {
        let to = row.to();
        match row {
            Row::Friend(friend) => {
                !self.has_newer(friend.id) || !matches!(self.standing(to), Standing::NotOffered | Standing::HasIt)
            }
            Row::Group(group) => {
                let anybody = group.members.iter().any(|member| !member.is_me);
                anybody && (group.my_role >= Role::Publisher || self.shares_with(to))
            }
            Row::Invited(_) => true,
        }
    }

    /// Whom the page is about when nobody was named: a suggestion.
    pub fn best(&self) -> OfferTo {
        let rows = self.rows();
        let free = |row: &&Row| {
            !matches!(row, Row::Invited(_))
                && self.can_choose(**row)
                && matches!(self.standing(row.to()), Standing::NotOffered)
                && self.other_offer(row.to()).is_none()
        };
        let good = |row: &&Row| match row {
            Row::Friend(friend) => (0, friend.presence == Presence::Offline, !self.has_older(friend.id)),
            Row::Group(_) => (1, false, false),
            Row::Invited(_) => (2, true, true),
        };
        let best = rows.iter().filter(free).min_by_key(good);
        // With nobody left to offer it to, what became of it with somebody.
        let known = |row: &&Row| !matches!(row, Row::Invited(_)) && self.can_choose(**row);
        let best = best.or_else(|| rows.iter().find(known));
        best.map_or(OfferTo::SomeoneNew, Row::to)
    }

    /// "Online, has V1.4.0"
    pub fn line(&self, row: Row) -> String {
        match row {
            Row::Friend(friend) => {
                let is = if friend.presence == Presence::Offline { "Offline" } else { "Online" };
                let has = match self.theirs(friend.id) {
                    Some(theirs) => match &theirs.version.title {
                        Some(title) if self.has_newer(friend.id) => format!(", has the newer {title}"),
                        Some(title) => format!(", has {title}"),
                        None => ", has an unknown version".into(),
                    },
                    None if self.shares_with(row.to()) => String::new(),
                    None => ", not shared yet".into(),
                };
                format!("{is}{has}")
            }
            Row::Group(group) => {
                let people = group.members.iter().filter(|member| !member.is_me).count();
                if people == 0 {
                    return "Nobody is in it yet".into();
                }
                let people = format::plural(people as u64, "person", "people");
                if self.can_choose(row) { people } else { format!("{people}. Only some may offer here.") }
            }
            Row::Invited(invitation) => format!("Invited, until {}", day(invitation.expires)),
        }
    }

    /// The word at the right of somebody who is not chosen.
    pub fn value(&self, to: OfferTo) -> Option<String> {
        match self.standing(to) {
            Standing::NotOffered => {
                let offer = self.other_offer(to)?;
                Some(match &offer.version.title {
                    Some(title) => format!("Offered {title}"),
                    None => "Offered another version".into(),
                })
            }
            Standing::HasIt => Some("Has it".into()),
            Standing::Person { state, .. } => Some(state_word(state)),
            Standing::Group(offer) => Some(counted(offer)),
            Standing::Waits(_) => Some("Waits".into()),
        }
    }
}

/// One word, or the amount.
fn state_word(state: OfferState) -> String {
    match state {
        OfferState::NotReached => "Waits".into(),
        OfferState::Offered | OfferState::AppTooOld => "Offered".into(),
        OfferState::Getting { done_bytes, total_bytes } => amount(done_bytes, total_bytes),
        OfferState::HasIt => "Has it".into(),
        OfferState::NotNow => "Not now".into(),
    }
}

/// "0.6 of 1.4 GB"
pub fn amount(done: u64, total: u64) -> String {
    let (done, total) = (format::bytes(done.min(total)), format::bytes(total));
    match (done.rsplit_once(' '), total.rsplit_once(' ')) {
        (Some((number, unit)), Some((_, other))) if unit == other => format!("{number} of {total}"),
        _ => format!("{done} of {total}"),
    }
}

pub fn part(done: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (done as f64 / total as f64).clamp(0.0, 1.0) as f32 }
}

fn counted(offer: &Offer) -> String {
    let have = offer.people.iter().filter(|person| person.state == OfferState::HasIt).count();
    how_many(have, offer.people.len())
}

/// The people of a group offer as they are listed: whoever has it first, then who
/// is getting it, was offered it, said not now, and who was not reached.
pub fn members(offer: &Offer) -> Vec<&OfferedTo> {
    let mut people: Vec<&OfferedTo> = offer.people.iter().collect();
    people.sort_by_key(|person| match person.state {
        OfferState::HasIt => 0,
        OfferState::Getting { .. } => 1,
        OfferState::Offered | OfferState::AppTooOld => 2,
        OfferState::NotNow => 3,
        OfferState::NotReached => 4,
    });
    people
}

/// What is said of a member.
pub fn member_word(person: &OfferedTo) -> String {
    match person.state {
        OfferState::NotReached if person.who.presence == Presence::Offline => "Offline, it waits".into(),
        state => state_word(state),
    }
}

/// How much one of them will have to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    About(u64),
    AtMost(u64),
    /// It is being worked out.
    Asking,
    Unknown,
}

/// What the foot and the seam say about the one who is chosen.
#[derive(Debug, PartialEq)]
pub struct Says {
    /// Only what is in the middle is strong.
    pub headline: [String; 3],
    pub line: Option<String>,
    pub seam: SeamState,
    /// What *Take it back* ends.
    pub take_back: Option<OfferId>,
    /// It can still be offered: the main button does that.
    pub offer: bool,
}

const NOT_BEFORE: &str = "Nothing changes there before that.";

impl Says {
    fn new(headline: impl Into<String>) -> Self {
        let headline = [String::new(), headline.into(), String::new()];
        Self { headline, line: None, seam: SeamState::Rest, take_back: None, offer: false }
    }

    fn line(self, line: impl Into<String>) -> Self {
        Self { line: Some(line.into()), ..self }
    }

    fn seam(self, seam: SeamState) -> Self {
        Self { seam, ..self }
    }
}

/// `title` is the version on the page, if it has a name.
pub fn says(facts: &Facts, row: Row, title: Option<&str>, size: Size) -> Says {
    let name = row.name();
    let version = title.unwrap_or("this version");
    let has = format!("{name} has {}", title.unwrap_or("this version"));
    let not_reached = |presence: Presence| match presence {
        Presence::Offline => format!("{name} is offline. It goes out once both PCs have UDM open."),
        _ => "It goes out in a moment.".to_string(),
    };
    match facts.standing(row.to()) {
        Standing::HasIt => Says::new(has).line("There is nothing to offer.").seam(SeamState::Done),
        Standing::NotOffered => {
            let mut says = match row {
                Row::Group(group) => {
                    let people = group.members.iter().filter(|member| !member.is_me).count();
                    let who = if people == 1 { "Whoever is in it".into() } else { format!("Each of the {people}") };
                    let mut says = Says::new(title.unwrap_or("This version"))
                        .line(format!("{who} decides when to get it. {NOT_BEFORE}"));
                    says.headline[2] = format!(" for {name}");
                    says
                }
                Row::Invited(_) => Says::new("An invitation is open")
                    .line(format!("It has not been used yet. {} can go with it.", capital(version))),
                Row::Friend(friend) => {
                    let (before, strong) = match size {
                        Size::About(0) => ("", title.unwrap_or("This version").to_string()),
                        Size::About(bytes) => ("About ", format::bytes(bytes)),
                        Size::AtMost(bytes) => ("At most ", format::bytes(bytes)),
                        Size::Asking | Size::Unknown => ("", title.unwrap_or("This version").to_string()),
                    };
                    let mut says = Says::new(strong);
                    says.headline[0] = before.into();
                    says.headline[2] = format!(" for {name}");
                    let line = match size {
                        _ if friend.presence == Presence::Offline => not_reached(friend.presence),
                        Size::AtMost(_) => {
                            format!("Less if {name} has an older version. Nothing changes there before {name} gets it.")
                        }
                        _ => format!("{name} decides when to get it. {NOT_BEFORE}"),
                    };
                    says.line(line)
                }
            };
            says.offer = true;
            says
        }
        Standing::Waits(offer) => Says::new("The invitation was not used yet")
            .line(format!("{} is offered as soon as your friend has used it.", capital(version)))
            .seam(SeamState::Waiting)
            .take_back(offer),
        Standing::Person { state: OfferState::HasIt, .. } => Says::new(has).seam(SeamState::Done),
        Standing::Person { offer, .. } | Standing::Group(offer) if !offer.available && !offer.is_answered() => {
            let who = if matches!(row, Row::Group(_)) { "Nobody" } else { name };
            let cannot =
                if who == "Nobody" { "Nobody can get it now.".into() } else { format!("{who} cannot get it now.") };
            Says::new(format!("{} is no longer on this PC", capital(version))).line(cannot).take_back(offer)
        }
        Standing::Person { offer, state, who, with } => {
            let says = match state {
                OfferState::NotReached => Says::new(format!("Waits for {name}")).line(not_reached(who.presence)),
                OfferState::Offered => Says::new(format!("Offered to {name}"))
                    .line(format!("{name} decides when to get it. Keep UDM open until then."))
                    .seam(SeamState::Waiting),
                OfferState::Getting { done_bytes, total_bytes } => Says::new(format!("{name} is getting it"))
                    .line(amount(done_bytes, total_bytes))
                    .seam(SeamState::Sewing(part(done_bytes, total_bytes))),
                OfferState::NotNow => Says::new(format!("{name} said not now"))
                    .line(format!("{name} can still get it for as long as you offer it.")),
                OfferState::AppTooOld => Says::new(format!("Offered to {name}"))
                    .line(format!("{name}'s UDM is too old to answer, so you will not see here what becomes of it.")),
                OfferState::HasIt => Says::new(has),
            };
            match (with, state) {
                (None, _) => says.take_back(offer),
                (Some(group), OfferState::Getting { done_bytes, total_bytes }) => {
                    says.line(format!("{}. Offered with {group}.", amount(done_bytes, total_bytes)))
                }
                (Some(group), _) => says.line(format!("Offered with {group}.")),
            }
        }
        Standing::Group(offer) => group_says(offer, name),
    }
}

impl Says {
    fn take_back(self, offer: &Offer) -> Self {
        Self { take_back: Some(offer.id), ..self }
    }
}

fn group_says(offer: &Offer, name: &str) -> Says {
    let who = |is: &dyn Fn(&OfferedTo) -> bool| {
        offer.people.iter().filter(|person| is(person)).map(|person| person.who.name.clone()).collect::<Vec<_>>()
    };
    let have = who(&|person| person.state == OfferState::HasIt);
    if !have.is_empty() && have.len() == offer.people.len() {
        return Says::new(counted(offer)).seam(SeamState::Done);
    }
    let getting = who(&|person| matches!(person.state, OfferState::Getting { .. }));
    let offline = who(&|person| person.state == OfferState::NotReached && person.who.presence == Presence::Offline);
    let refused = who(&|person| person.state == OfferState::NotNow);
    if have.is_empty() && getting.is_empty() && refused.is_empty() {
        let line = "Each of them decides when to get it. Keep UDM open until then.";
        return Says::new(format!("Offered to {name}")).line(line).seam(SeamState::Waiting).take_back(offer);
    }
    // Two names at most, then only how many.
    let say = |who: &[String], one: &str, many: &str| match who.len() {
        0 => None,
        1 => Some(format!("{} {one}", who[0])),
        2 => Some(format!("{} {many}", join_names(who))),
        count => Some(format!("{count} {many}")),
    };
    let missing = [
        say(&getting, "is getting it", "are getting it"),
        say(&offline, "is offline", "are offline"),
        say(&refused, "said not now", "said not now"),
    ];
    let missing: Vec<String> = missing.into_iter().flatten().collect();
    let says = Says::new(counted(offer)).take_back(offer);
    let says = if missing.is_empty() { says } else { says.line(format!("{}.", missing.join(", "))) };
    if getting.is_empty() {
        let part = have.len() as f32 / offer.people.len() as f32;
        return says.seam(if have.is_empty() { SeamState::Waiting } else { SeamState::Held(part) });
    }
    let done: f32 = offer
        .people
        .iter()
        .map(|person| match person.state {
            OfferState::HasIt => 1.0,
            OfferState::Getting { done_bytes, total_bytes } => part(done_bytes, total_bytes),
            _ => 0.0,
        })
        .sum();
    says.seam(SeamState::Sewing(done / offer.people.len().max(1) as f32))
}

/// "This version" at the beginning of a sentence.
fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}
