//! The words for people, roles and presence, shared by the page and the dialogs
//! so that the same thing is always called the same way.

use gpui_kit::assets::IconName as Icons;
use udm_api::{CalendarDate, ConnectionState, GroupMember, Presence, Role, UnixTime};

use crate::ui::Tone;

pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::Member => "Member",
        Role::Publisher => "Publisher",
        Role::Admin => "Administrator",
        Role::Owner => "Owner",
    }
}

/// What a role may do, as one sentence.
pub fn role_ability(role: Role) -> &'static str {
    match role {
        Role::Member => "Can receive what is shared.",
        Role::Publisher => "Can receive, and share new versions.",
        Role::Admin => "Can also invite people, remove them and change roles.",
        Role::Owner => "Created the group and can do everything.",
    }
}

/// The role of the person at this PC.
pub fn my_role(role: Role) -> &'static str {
    match role {
        Role::Member => "You are a member and receive what is shared.",
        Role::Publisher => "You are a publisher: you receive what is shared, and can share new versions.",
        Role::Admin => "You are an administrator: you can share, invite and remove people, and change roles.",
        Role::Owner => "You are the owner and can do everything.",
    }
}

pub fn member_name(member: &GroupMember) -> &str {
    if member.is_me { "You" } else { &member.name }
}

/// Everybody in a group, "You" first.
pub fn members(members: &[GroupMember]) -> String {
    let (me, others): (Vec<_>, Vec<_>) = members.iter().partition(|member| member.is_me);
    name_list(me.into_iter().chain(others).map(member_name))
}

/// Inviting, removing and changing roles.
pub fn can_manage(role: Role) -> bool {
    role >= Role::Admin
}

pub fn connection(state: ConnectionState) -> (&'static str, Icons, Tone) {
    match state {
        ConnectionState::Off => ("Sharing is off", Icons::CircleSlash, Tone::Neutral),
        ConnectionState::Connecting => ("Connecting", Icons::LoaderCircle, Tone::Info),
        ConnectionState::Online => ("Online", Icons::CircleCheck, Tone::Success),
        ConnectionState::LocalOnly => ("On this network only", Icons::Network, Tone::Warning),
    }
}

/// `Online`, `Offline, last seen December 27, 2026`.
pub fn presence(presence: Presence, last_seen: Option<UnixTime>) -> String {
    match presence {
        Presence::Direct => "Online".into(),
        Presence::Relayed => "Online, connection may be slower".into(),
        Presence::Offline => match last_seen.and_then(day) {
            Some(day) => format!("Offline, last seen {day}"),
            None => "Offline".into(),
        },
    }
}

pub fn presence_icon(presence: Presence) -> (Icons, Tone) {
    match presence {
        Presence::Direct => (Icons::Wifi, Tone::Success),
        Presence::Relayed => (Icons::Cloud, Tone::Success),
        Presence::Offline => (Icons::WifiOff, Tone::Neutral),
    }
}

/// The calendar day of a moment, in words.
pub fn day(at: UnixTime) -> Option<CalendarDate> {
    Some(crate::ui::local_day(at))
}

/// `You`, `You and Alex`, `You, Alex and Sam`, `You, Alex, Sam and 4 others`. Never "1 others".
pub fn name_list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    match names.as_slice() {
        [] => String::new(),
        [a] => (*a).into(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, c, d] => format!("{a}, {b}, {c} and {d}"),
        [a, b, c, rest @ ..] => format!("{a}, {b}, {c} and {} others", rest.len()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_lists_of_names_are_shortened() {
        assert_eq!(super::name_list(["You"]), "You");
        assert_eq!(super::name_list(["You", "Alex", "Sam"]), "You, Alex and Sam");
        assert_eq!(super::name_list(["a", "b", "c", "d"]), "a, b, c and d");
        assert_eq!(super::name_list(["a", "b", "c", "d", "e"]), "a, b, c and 2 others");
    }
}
