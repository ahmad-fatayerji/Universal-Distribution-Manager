//! The words for people, roles and presence, shared by the panel, the settings and the dialogs
//! so that the same thing is always called the same way.

use udm_api::{CalendarDate, ConnectionState, GroupMember, Presence, Role, UnixTime};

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
        Role::Member => "Can get what is shared.",
        Role::Publisher => "Can get and share versions.",
        Role::Admin => "Can also invite people, remove them and change roles.",
        Role::Owner => "Can do everything. A group has one owner.",
    }
}

pub fn member_name(member: &GroupMember) -> &str {
    if member.is_me { "You" } else { &member.name }
}

/// The roles that somebody with the role `mine` can give and take: nobody
/// changes their equals. Empty for those who manage nobody.
pub fn below(mine: Role) -> &'static [Role] {
    match mine {
        Role::Owner => &[Role::Member, Role::Publisher, Role::Admin],
        Role::Admin => &[Role::Member, Role::Publisher],
        Role::Member | Role::Publisher => &[],
    }
}

/// Whether friends can reach this PC.
pub fn connection(state: ConnectionState) -> &'static str {
    match state {
        ConnectionState::Off => "Sharing is off",
        ConnectionState::Connecting => "Connecting",
        ConnectionState::Online => "Online",
        ConnectionState::LocalOnly => "On this network only",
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
