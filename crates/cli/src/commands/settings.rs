//! Settings, sharing status and the report for a fault.

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Value, json};
use udm_api::{
    AppUpdatePolicy, Audience, Channel, ConnectionState, IncomingState, JobId, OfferState, Presence, Preset, Role,
    Settings, TextScale, ThemeChoice, format,
};
use udm_core::{Error, ErrorKind};

use super::storage::{parse_policy, policy_word};
use super::words::{label_json, label_text};
use crate::args::SettingsCommand;
use crate::report::{Failed, Report};
use crate::session::Session;

fn wrong(expected: &str) -> Error {
    Error::new(ErrorKind::NotPossible, format!("expected {expected}"))
}

fn switch(value: &str) -> udm_core::Result<bool> {
    match value {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => Err(wrong("on or off")),
    }
}

/// KB per second, or `none` for no limit.
fn limit(value: &str) -> udm_core::Result<Option<u64>> {
    if value == "none" {
        return Ok(None);
    }
    let kb: u64 = value.parse().map_err(|_| wrong("a number of KB per second, or none"))?;
    Ok(Some(kb.saturating_mul(1024)))
}

/// Sets the setting that `key` names, as `show` lists them.
fn set(settings: &mut Settings, key: &str, value: &str) -> udm_core::Result<()> {
    let lower = value.to_ascii_lowercase();
    let lower = lower.as_str();
    match key {
        "theme" => {
            settings.theme = match lower {
                "system" => ThemeChoice::System,
                "light" => ThemeChoice::Light,
                "dark" => ThemeChoice::Dark,
                _ => return Err(wrong("system, light or dark")),
            }
        }
        "text-scale" => {
            settings.text_scale = match lower {
                "normal" => TextScale::Normal,
                "large" => TextScale::Large,
                "larger" => TextScale::Larger,
                _ => return Err(wrong("normal, large or larger")),
            }
        }
        "reduce-motion" => settings.reduce_motion = switch(lower)?,
        "history-folder" => {
            settings.history_folder = match value {
                "default" => None,
                folder => Some(std::path::absolute(folder).map_err(Error::io("could not resolve", folder))?),
            }
        }
        "retention" => settings.default_retention = parse_policy(lower)?,
        "sharing" => settings.sharing_enabled = switch(lower)?,
        "upload-limit" => settings.upload_limit = limit(lower)?,
        "download-limit" => settings.download_limit = limit(lower)?,
        "local-discovery" => settings.local_network_discovery = switch(lower)?,
        "tell-installed-version" => settings.tell_installed_version = switch(lower)?,
        "relays" => settings.use_relays = switch(lower)?,
        "relay" => settings.custom_relay = (value != "none").then(|| value.to_owned()),
        "app-updates" => {
            settings.app_updates = match lower {
                "never" => AppUpdatePolicy::Never,
                "notify" => AppUpdatePolicy::Notify,
                "download" => AppUpdatePolicy::Download,
                _ => return Err(wrong("never, notify or download")),
            }
        }
        "app-channel" => {
            settings.app_channel = Some(match lower {
                "stable" => Channel::Stable,
                "development" => Channel::Development,
                "nightly" => Channel::Nightly,
                _ => return Err(wrong("stable, development or nightly")),
            })
        }
        "notify-versions" => settings.notify_versions = switch(lower)?,
        "preset" => {
            settings.preset = match lower {
                "fast" => Preset::Fast,
                "balanced" => Preset::Balanced,
                "smallest" => Preset::MaximumSavings,
                _ => return Err(wrong("fast, balanced or smallest")),
            }
        }
        "block-kib" => settings.block_kib = lower.parse().map_err(|_| wrong("a number"))?,
        _ => return Err(Error::new(ErrorKind::NotFound, format!("there is no setting \"{key}\""))),
    }
    Ok(())
}

fn show(settings: &Settings) -> Result<Report, Failed> {
    let json = serde_json::to_value(settings).map_err(|e| Error::internal(e.to_string()))?;
    let speed = |limit: Option<u64>| limit.map_or_else(|| "none".to_owned(), format::speed);
    let folder = settings.history_folder.as_ref().map_or_else(|| "default".to_owned(), |f| f.display().to_string());
    let lower = |value: &dyn std::fmt::Debug| format!("{value:?}").to_lowercase();
    let on = |value: bool| if value { "on" } else { "off" }.to_owned();
    let preset = match settings.preset {
        Preset::Fast => "fast",
        Preset::Balanced => "balanced",
        Preset::MaximumSavings => "smallest",
    };
    let lines = [
        ("theme", lower(&settings.theme)),
        ("text-scale", lower(&settings.text_scale)),
        ("reduce-motion", on(settings.reduce_motion)),
        ("history-folder", folder),
        ("retention", policy_word(settings.default_retention)),
        ("sharing", on(settings.sharing_enabled)),
        ("upload-limit", speed(settings.upload_limit)),
        ("download-limit", speed(settings.download_limit)),
        ("local-discovery", on(settings.local_network_discovery)),
        ("tell-installed-version", on(settings.tell_installed_version)),
        ("relays", on(settings.use_relays)),
        ("relay", settings.custom_relay.clone().unwrap_or_else(|| "none".to_owned())),
        ("app-updates", lower(&settings.app_updates)),
        ("app-channel", settings.app_channel.map_or_else(|| "automatic".to_owned(), |channel| lower(&channel))),
        ("notify-versions", on(settings.notify_versions)),
        ("preset", preset.to_owned()),
        ("block-kib", settings.block_kib.to_string()),
    ];
    let text: String = lines.iter().map(|(key, value)| format!("{key:<16} {value}\n")).collect();
    Ok(Report::new(text, json!({ "settings": json })))
}

pub fn run(session: &Session, command: SettingsCommand) -> Result<Report, Failed> {
    match command {
        SettingsCommand::Show => show(&session.backend.settings()?),
        SettingsCommand::Set { key, value } => {
            let mut settings = session.backend.settings()?;
            set(&mut settings, &key, &value)?;
            // Moving the kept versions is a task: it must end before we do, and
            // if it fails, which can be at once, the setting did not change.
            let before: HashSet<JobId> = session.backend.jobs()?.into_iter().map(|job| job.id).collect();
            session.backend.save_settings(settings)?;
            for job in session.backend.jobs()?.into_iter().filter(|job| !before.contains(&job.id)) {
                session.wait(job.id)?;
            }
            show(&session.backend.settings()?)
        }
    }
}

/// For scripts, and in words.
fn connection(state: ConnectionState) -> (&'static str, &'static str) {
    match state {
        ConnectionState::Off => ("off", "sharing is off"),
        ConnectionState::Connecting => ("connecting", "connecting"),
        ConnectionState::Online => ("online", "online"),
        ConnectionState::LocalOnly => ("localOnly", "reachable on this network only"),
    }
}

fn presence(presence: Presence) -> (&'static str, &'static str) {
    match presence {
        Presence::Direct => ("direct", "online"),
        Presence::Relayed => ("relayed", "online through a relay"),
        Presence::Offline => ("offline", "offline"),
    }
}

fn role(role: Role) -> &'static str {
    match role {
        Role::Member => "member",
        Role::Publisher => "publisher",
        Role::Admin => "admin",
        Role::Owner => "owner",
    }
}

fn names(audiences: &[Audience]) -> Vec<&str> {
    let names = audiences.iter().map(|audience| match audience {
        Audience::Friend { name, .. } | Audience::Group { name, .. } => name.as_str(),
    });
    names.collect()
}

fn offer_state(state: OfferState) -> (&'static str, &'static str) {
    match state {
        OfferState::NotReached => ("notReached", "not reached yet"),
        OfferState::Offered => ("offered", "offered"),
        OfferState::Getting { .. } => ("getting", "getting it"),
        OfferState::HasIt => ("hasIt", "has it"),
        OfferState::NotNow => ("notNow", "not now"),
        OfferState::AppTooOld => ("appTooOld", "their app is too old to answer"),
    }
}

fn incoming_state(state: IncomingState) -> (&'static str, &'static str) {
    match state {
        IncomingState::Open => ("open", "not answered"),
        IncomingState::Getting => ("getting", "getting it"),
        IncomingState::HasIt => ("hasIt", "installed"),
        IncomingState::NotNow => ("notNow", "not now"),
    }
}

pub fn share_status(session: &Session) -> Result<Report, Failed> {
    let backend = &*session.backend;
    let me = backend.my_device()?;
    let (friends, groups, offered) = (backend.friends()?, backend.groups()?, backend.shared_items()?);
    let mut shared = Vec::new();
    for item in backend.library()?.into_iter().filter(|item| item.shared_with > 0) {
        let with = backend.item(item.id)?.shared_with;
        shared.push((item, with));
    }

    let mut text = format!("This device: {} ({})\n", me.display_name, connection(me.connection).1);
    for friend in &friends {
        let blocked = if friend.blocked { ", blocked" } else { "" };
        text += &format!("Friend: {} ({}{blocked})\n", friend.name, presence(friend.presence).1);
    }
    for group in &groups {
        let members = format::plural(group.members.len() as u64, "member", "members");
        text += &format!("Group: {} ({members}, your role: {})\n", group.name, role(group.my_role));
    }
    for (item, with) in &shared {
        text += &format!("You share: {} with {}\n", item.name, names(with).join(", "));
    }
    for item in &offered {
        text += &format!("Offered to you: {} by {}\n", item.name, names(&item.via).join(", "));
    }
    let friends: Vec<Value> = friends
        .iter()
        .map(|friend| {
            json!({
                "id": friend.id.to_string(),
                "name": friend.name,
                "presence": presence(friend.presence).0,
                "blocked": friend.blocked,
            })
        })
        .collect();
    let groups: Vec<Value> = groups
        .iter()
        .map(|group| {
            json!({
                "id": group.id.to_string(),
                "name": group.name,
                "role": role(group.my_role),
                "members": group.members.len(),
            })
        })
        .collect();
    let shared: Vec<Value> = shared
        .iter()
        .map(|(item, with)| json!({ "id": item.id.to_string(), "name": item.name, "with": names(with) }))
        .collect();
    let offered: Vec<Value> = offered
        .iter()
        .map(|item| json!({ "id": item.collection.to_string(), "name": item.name, "by": names(&item.via) }))
        .collect();
    let (sent, received) = (backend.offers()?, backend.incoming_offers()?);
    for offer in &sent {
        let gone = if offer.available { "" } else { " (not on this computer any more)" };
        text += &format!("You offered: {}, {}{gone}\n", offer.name, label_text(&offer.version));
        for person in &offer.people {
            text += &format!("  {}: {}\n", person.who.name, offer_state(person.state).1);
        }
        if offer.invitation.is_some() {
            text += "  Whoever uses your invitation: not used yet\n";
        }
    }
    for offer in &received {
        let (from, version) = (&offer.from.name, label_text(&offer.version.label()));
        text += &format!("Offer from {from}: {}, {version} ({})\n", offer.name, incoming_state(offer.state).1);
    }
    let sent: Vec<Value> = sent
        .iter()
        .map(|offer| {
            let people: Vec<Value> = offer
                .people
                .iter()
                .map(|person| json!({ "name": person.who.name, "state": offer_state(person.state).0 }))
                .collect();
            json!({
                "id": offer.id.to_string(),
                "item": offer.item.to_string(),
                "name": offer.name,
                "version": label_json(&offer.version),
                "available": offer.available,
                "waitsForInvitation": offer.invitation.is_some(),
                "people": people,
            })
        })
        .collect();
    let received: Vec<Value> = received
        .iter()
        .map(|offer| {
            json!({
                "id": offer.id.to_string(),
                "item": offer.item.to_string(),
                "name": offer.name,
                "from": offer.from.name,
                "version": label_json(&offer.version.label()),
                "state": incoming_state(offer.state).0,
            })
        })
        .collect();
    let json = json!({
        "device": {
            "id": me.id.to_string(),
            "name": me.display_name,
            "connection": connection(me.connection).0,
        },
        "friends": friends,
        "groups": groups,
        "shared": shared,
        "offered": offered,
        "offers": sent,
        "incomingOffers": received,
    });
    Ok(Report::new(text, json))
}

pub fn diagnostics(session: &Session, output: &Path) -> Result<Report, Failed> {
    session.backend.export_diagnostics(output)?;
    Ok(Report::done(format!("Wrote {}. Read it before you send it.", output.display())))
}
