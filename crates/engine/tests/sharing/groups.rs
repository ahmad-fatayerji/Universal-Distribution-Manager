use udm_api::{Audience, Backend, ConnectionState, Event, FollowMode, Following, JobState, LinkTarget, Presence, Role};
use udm_core::{CollectionId, ErrorKind};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};

use super::support::*;

#[test]
fn a_group_has_roles_and_members_share_with_each_other() {
    let (owner, publisher, member) = (person("Olga"), person("Pat"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &publisher, group, Role::Publisher);
    join(&owner, &member, group, Role::Member);
    for test in [&owner, &publisher, &member] {
        wait_for("everybody in the group", || {
            let groups = test.engine.groups().unwrap();
            (groups.len() == 1 && groups[0].members.len() == 3).then_some(())
        });
    }
    let info = &member.engine.groups().unwrap()[0];
    assert_eq!((info.name.as_str(), info.my_role), ("Crew", Role::Member));
    let names: Vec<_> = info.members.iter().map(|m| (m.name.as_str(), m.role, m.is_me)).collect();
    assert!(names.contains(&("Olga", Role::Owner, false)) && names.contains(&("Mia", Role::Member, true)));
    // Members neither invite nor change roles.
    let refused = member.engine.create_invitation(Some(group), Role::Member).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Unauthorized);
    assert!(member.engine.set_role(group, id_of(&publisher), Role::Member).is_err());

    let to_group = vec![Audience::Group { id: group, name: "Crew".into() }];
    let first = game(100);
    let folder = owner.folder("Mod", &first);
    let item = owner.add(&folder);
    share(&owner, item, to_group.clone(), "1.0", &[]);
    let for_publisher = publisher.path("Mod");
    receive(&publisher, "Mod", &for_publisher);
    let for_member = member.path("Mod");
    receive(&member, "Mod", &for_member);
    assert_folder(&for_member, &first);
    let version_1 = current(&member, item).build;
    assert_eq!(member.engine.groups().unwrap()[0].shared_items, ["Mod"]);

    // A publisher's version is a release: it can be installed by itself.
    let id = id_of(&publisher);
    member.engine.follow(item, Following { publisher: id, mode: FollowMode::Install }).unwrap();
    let second = patched(&first, 900);
    second.write_to(&for_publisher);
    share(&publisher, item, to_group.clone(), "1.1", &[version_1]);
    installed(&member, item, "1.1");
    assert_folder(&for_member, &second);
    let version_2 = current(&member, item).build;
    let sources = wait_for("both who have it", || {
        let detail = member.engine.item(item).unwrap();
        let peers = detail.versions.into_iter().find(|v| v.build == version_1)?.peers;
        (!peers.is_empty()).then_some(peers)
    });
    assert!(!sources.is_empty());

    // Removed: nothing more arrives, and nothing of the others stays listed.
    owner.engine.remove_member(group, id_of(&member)).unwrap();
    wait_for("to learn of it", || member.engine.groups().unwrap().is_empty().then_some(()));
    wait_for("the offers to go", || {
        let detail = member.engine.item(item).unwrap();
        detail.versions.iter().all(|v| v.peers.is_empty()).then_some(())
    });
    let third = patched(&second, 901);
    third.write_to(&folder);
    share(&owner, item, to_group, "1.2", &[version_2]);
    version(&publisher, item, "1.2");
    assert!(
        member.engine.item(item).unwrap().versions.iter().all(|v| v.number.as_ref().is_none_or(|n| n.value != "1.2"))
    );
}

/// Waits for the signed release of a version. Its number alone can be here a
/// moment earlier, as something that its publisher says.
fn released(test: &TestEngine, item: CollectionId, number: &str) {
    wait_for(&format!("the release of {number}"), || {
        let mut known = test.engine.item(item).unwrap().versions.into_iter();
        known.find(|v| v.channel.is_some() && v.number.as_ref().is_some_and(|n| n.value == number)).map(drop)
    });
}

/// Members pass on what publishers sign, so a release can be here long before
/// anybody who has the version.
#[test]
fn a_followed_version_is_told_of_or_installed_once_somebody_has_it() {
    let (owner, mut publisher, mut member) = (person("Olga"), person("Pat"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &publisher, group, Role::Publisher);
    join(&owner, &member, group, Role::Member);
    let to_group = || vec![Audience::Group { id: group, name: "Crew".into() }];
    let mut content = game(110);
    let item = owner.add(&owner.folder("Mod", &content));
    share(&owner, item, to_group(), "1", &[]);
    receive(&publisher, "Mod", &publisher.path("Mod"));
    receive(&member, "Mod", &member.path("Mod"));

    for (number, mode) in [("2", FollowMode::Notify), ("3", FollowMode::Install)] {
        member.engine.follow(item, Following { publisher: id_of(&publisher), mode }).unwrap();
        member.engine.close();
        let before = current(&publisher, item).build;
        content = patched(&content, 910 + before.0[0] as u64);
        content.write_to(&publisher.path("Mod"));
        share(&publisher, item, to_group(), number, &[before]);
        released(&owner, item, number);
        publisher.engine.close();

        member.reopen();
        let mut events = member.engine.subscribe();
        released(&member, item, number);
        // Waiting outlasts the app.
        member.engine.close();
        while let Ok(event) = events.try_recv() {
            let in_vain = match &event {
                Event::VersionOffered { .. } => true,
                Event::JobChanged(job) => matches!(job.state, JobState::Failed(_)),
                _ => false,
            };
            assert!(!in_vain, "nobody has it yet: {event:?}");
        }
        member.reopen();

        let mut events = member.engine.subscribe();
        publisher.reopen();
        if mode == FollowMode::Install {
            installed(&member, item, number);
            assert_folder(&member.path("Mod"), &content);
        } else {
            wait_for("to be told", || {
                let told = std::iter::from_fn(|| events.try_recv().ok());
                told.filter(|e| matches!(e, Event::VersionOffered { from, .. } if from == "Pat")).count().checked_sub(1)
            });
            version(&member, item, number);
            assert_eq!(current(&member, item).number.unwrap().value, "1");
        }
    }
}

#[test]
fn an_owner_hands_the_group_on_before_leaving() {
    let (owner, heir) = (person("Olga"), person("Hana"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &heir, group, Role::Member);
    assert_eq!(owner.engine.leave_group(group).unwrap_err().kind(), ErrorKind::Unauthorized);
    owner.engine.set_role(group, id_of(&heir), Role::Owner).unwrap();
    assert_eq!(owner.engine.groups().unwrap()[0].my_role, Role::Admin);
    wait_for("the new owner to hear of it", || {
        heir.engine.groups().unwrap().iter().any(|group| group.my_role == Role::Owner).then_some(())
    });
    owner.engine.leave_group(group).unwrap();
    assert!(owner.engine.groups().unwrap().is_empty());
}

#[test]
fn a_member_who_may_not_publish_cannot_add_items_but_can_offer_versions() {
    let (owner, member) = (person("Olga"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &member, group, Role::Member);
    let to_group = vec![Audience::Group { id: group, name: "Crew".into() }];
    let own = member.add(&member.folder("Mine", &game(110)));
    let request = udm_api::ShareRequest {
        item: own,
        audience: to_group.clone(),
        version: udm_api::VersionEdit::default(),
        follows: Vec::new(),
        channel: udm_api::Channel::Stable,
        allow_uploads: true,
    };
    wait_for("membership", || (!member.engine.groups().unwrap().is_empty()).then_some(()));
    assert_eq!(member.engine.share(request).unwrap_err().kind(), ErrorKind::Unauthorized);

    let first = game(120);
    let item = owner.add(&owner.folder("Mod", &first));
    share(&owner, item, to_group.clone(), "1.0", &[]);
    let shared = offered(&member, "Mod");
    let target = member.path("Mod");
    member.engine.link_shared_item(item, LinkTarget::NewFolder(target.clone())).unwrap();
    install(&member, item, shared.versions[0].build);
    let changed = patched(&first, 920);
    changed.write_to(&target);
    share(&member, item, to_group, "my take", &[]);
    let theirs = version(&owner, item, "my take");
    assert_eq!((theirs.channel, theirs.peers[0].name.as_str()), (None, "Mia"));
    let refused = owner.engine.follow(item, Following { publisher: id_of(&member), mode: FollowMode::Install });
    assert_eq!(refused.unwrap_err().kind(), ErrorKind::Unauthorized);
}

#[test]
fn roles_change_members_leave_and_sharing_is_taken_back() {
    let (owner, member) = (person("Olga"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &member, group, Role::Member);
    wait_for("membership", || (!member.engine.groups().unwrap().is_empty()).then_some(()));

    owner.engine.set_role(group, id_of(&member), Role::Publisher).unwrap();
    wait_for("the new role", || (member.engine.groups().unwrap()[0].my_role == Role::Publisher).then_some(()));
    owner.engine.set_display_name("Olga B").unwrap();
    wait_for("the new name", || {
        let members = member.engine.groups().unwrap().remove(0).members;
        members.iter().any(|m| m.name == "Olga B").then_some(())
    });

    let item = owner.add(&owner.folder("Mod", &game(150)));
    let audience = Audience::Group { id: group, name: "Crew".into() };
    share(&owner, item, vec![audience.clone()], "1.0", &[]);
    offered(&member, "Mod");
    owner.engine.stop_sharing(item, audience).unwrap();
    wait_for("the offer to go", || member.engine.shared_items().unwrap().is_empty().then_some(()));
    assert!(owner.engine.item(item).unwrap().shared_with.is_empty());

    assert!(owner.engine.leave_group(group).is_err(), "the owner stays");
    member.engine.leave_group(group).unwrap();
    assert!(member.engine.groups().unwrap().is_empty());
    wait_for("the others to hear", || (owner.engine.groups().unwrap()[0].members.len() == 1).then_some(()));
}

#[test]
fn switching_sharing_off_goes_quiet_and_on_again() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    befriend(&alex, &sam);
    let mut settings = alex.engine.settings().unwrap();
    wait_for("contact", || (sam.engine.friends().unwrap()[0].presence != Presence::Offline).then_some(()));
    settings.sharing_enabled = false;
    alex.engine.save_settings(settings.clone()).unwrap();
    assert_eq!(alex.engine.my_device().unwrap().connection, ConnectionState::Off);
    wait_for("to be gone", || (sam.engine.friends().unwrap()[0].presence == Presence::Offline).then_some(()));
    settings.sharing_enabled = true;
    alex.engine.save_settings(settings).unwrap();
    assert_eq!(alex.engine.my_device().unwrap().connection, ConnectionState::LocalOnly);
}
