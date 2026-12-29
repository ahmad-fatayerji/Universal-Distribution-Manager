//! Invitations that take a detour, and groups whose members are away.

use udm_api::{Audience, Backend, ErrorKind, JobState, Role};
use udm_engine::testing::{TestEngine, wait_for};

use super::support::*;

#[test]
fn an_invitation_can_be_presented_again_by_the_same_person_only() {
    let (mut alex, mut sam) = (person("Alex"), person("Sam"));
    let invitation = alex.engine.create_invitation(None, Role::Member).unwrap().text;
    sam.done(sam.engine.accept_invitation(&invitation).unwrap());
    // As if the answer had got lost on the way, and both had been closed then.
    sam.engine.remove_friend(id_of(&alex)).unwrap();
    alex.reopen();
    sam.reopen();
    sam.done(sam.engine.accept_invitation(&invitation).unwrap());
    assert_eq!((alex.engine.friends().unwrap().len(), sam.engine.friends().unwrap().len()), (1, 1));
    // It does not undo a decision.
    alex.engine.remove_friend(id_of(&sam)).unwrap();
    sam.engine.remove_friend(id_of(&alex)).unwrap();
    let JobState::Failed(failure) = sam.finish(sam.engine.accept_invitation(&invitation).unwrap()) else {
        panic!("a friend again")
    };
    assert_eq!(failure.kind, ErrorKind::Unauthorized);
    assert!(alex.engine.friends().unwrap().is_empty());
}

#[test]
fn an_invitation_of_somebody_who_is_away_ends_with_what_to_do() {
    let alex = person("Alex");
    let sam = TestEngine::with(|config| {
        let network = config.network.as_mut().expect("tests set their own network");
        network.connect_timeout = std::time::Duration::from_millis(300);
    });
    let invitation = alex.engine.create_invitation(None, Role::Member).unwrap().text;
    alex.engine.close();
    let JobState::Failed(failure) = sam.finish(sam.engine.accept_invitation(&invitation).unwrap()) else {
        panic!("nobody was there")
    };
    assert_eq!(failure.kind, ErrorKind::Network);
    assert!(failure.detail.contains("ask them to open the app"), "{failure:?}");
    assert!(sam.engine.friends().unwrap().is_empty());
}

#[test]
fn who_is_removed_while_away_learns_it_later_and_starts_from_nothing_when_back() {
    let (owner, mut member) = (person("Olga"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &member, group, Role::Publisher);
    let to_group = || vec![Audience::Group { id: group, name: "Crew".into() }];
    let item = member.add(&member.folder("Mod", &game(400)));
    share(&member, item, to_group(), "1", &[]);
    offered(&owner, "Mod");

    member.engine.close();
    owner.engine.remove_member(group, id_of(&member)).unwrap();
    assert!(owner.engine.shared_items().unwrap().is_empty());
    member.reopen();
    wait_for("to learn of it", || member.engine.groups().unwrap().is_empty().then_some(()));
    wait_for("nothing to be shared there", || member.engine.item(item).unwrap().shared_with.is_empty().then_some(()));

    join(&owner, &member, group, Role::Publisher);
    wait_for("the group", || (member.engine.groups().unwrap().first()?.members.len() == 2).then_some(()));
    assert!(member.engine.item(item).unwrap().shared_with.is_empty(), "sharing it was agreed to before the break");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(owner.engine.shared_items().unwrap().is_empty());
    share(&member, item, to_group(), "1", &[]);
    offered(&owner, "Mod");
}

#[test]
fn others_learn_later_that_somebody_left() {
    let (mut owner, mut member) = (person("Olga"), person("Mia"));
    let group = owner.engine.create_group("Crew").unwrap();
    join(&owner, &member, group, Role::Member);
    wait_for("the group", || (!member.engine.groups().unwrap().is_empty()).then_some(()));
    owner.engine.close();
    member.engine.leave_group(group).unwrap();
    assert!(member.engine.groups().unwrap().is_empty());
    // The app that has to tell it is closed in between, so nothing but what it
    // wrote down can make it do so.
    member.engine.close();
    owner.reopen();
    assert_eq!(owner.engine.groups().unwrap()[0].members.len(), 2);
    member.reopen();
    wait_for("the others to hear", || (owner.engine.groups().unwrap()[0].members.len() == 1).then_some(()));
}
