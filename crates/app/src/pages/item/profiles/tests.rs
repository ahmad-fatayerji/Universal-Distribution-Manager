//! What waits to be applied, which the page shows at its foot.

use gpui_kit::{Entity, TestAppContext};
use udm_api::{Backend, CollectionId, ProfileInfo, UpdateSource};

use super::ProfilesTab;
use crate::nav::{Dialog, ItemTab, Place};
use crate::shell::View;
use crate::testing::App;

/// The add-ons of the first sample folder, chosen after its page has read it.
async fn opened_late(cx: &mut TestAppContext) -> (App, CollectionId, Entity<ProfilesTab>) {
    let app = App::open(cx, 900.0).await;
    let id = app.backend.library().expect("sample library")[0].id;
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    app.click(cx, "Add-ons");
    let part = cx.read(|cx| {
        let Some(View::Folder(page)) = app.shell.read(cx).view() else { panic!("the page of the folder") };
        page.read(cx).addons.as_ref().expect("made when chosen").0.clone()
    });
    (app, id, part)
}

#[gpui_kit::test]
async fn what_was_switched_is_named_and_can_be_discarded(cx: &mut TestAppContext) {
    let (app, id, part) = opened_late(cx).await;
    let in_use = |cx: &mut TestAppContext| {
        cx.read(|cx| part.read(cx).data(cx).expect("read").profiles.iter().find(|p| p.is_active).cloned())
            .expect("a profile is in use")
    };
    let before = in_use(cx);
    assert!(cx.read(|cx| part.read(cx).waiting_change(cx).is_none()), "nothing was switched");

    let on = before.packages.iter().find(|entry| entry.enabled).expect("one is on").package;
    let list = before.packages.iter().map(|entry| (entry.package, entry.enabled && entry.package != on)).collect();
    app.act(cx, |window, cx| part.update(cx, |part, cx| part.set_entries(before.id, list, window, cx)));
    let name = app.backend.packages(id).expect("add-ons").into_iter().find(|p| p.id == on).expect("known").name;
    let waiting = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let (profile, ready): (ProfileInfo, bool) = part.read(cx).waiting_change(cx)?;
            Some((part.read(cx).change_line(&profile, cx), ready))
        })
    };
    assert_eq!(waiting(cx), Some((format!("{name} goes off."), true)));

    app.act(cx, |window, cx| part.update(cx, |part, cx| part.discard(before.id, window, cx)));
    assert_eq!(in_use(cx).packages, before.packages, "as before");
    assert_eq!(waiting(cx), None);
}

#[gpui_kit::test]
async fn while_it_is_applied_the_foot_shows_the_work(cx: &mut TestAppContext) {
    let (app, id, part) = opened_late(cx).await;
    let applying = |app: &App, cx: &mut TestAppContext| {
        app.dialog(cx, Dialog::Preview(UpdateSource::Profile { item: id, profile: None }));
        app.advance(cx, 1.0);
        app.click(cx, "Go back");
        app.advance(cx, 0.3);
    };
    applying(&app, cx);
    assert!(app.shows(cx, "Changing the add-ons"), "{:?}", app.labels(cx));
    assert!(!app.shows(cx, "Not applied yet") && !app.shows(cx, "Discard"));
    app.click(cx, "Cancel this task");
    app.advance(cx, 2.0);
    assert!(!app.shows(cx, "Changing the add-ons"));
    let kept = cx.read(|cx| part.read(cx).data(cx).expect("read").profiles.iter().any(|profile| profile.is_active));
    assert!(kept, "cancelled, the profile is still in use");
    assert!(!app.shows(cx, "2 files cannot be put back as they were"), "nothing was lost");
}

#[gpui_kit::test]
async fn what_could_not_be_put_back_is_said_until_it_was_read(cx: &mut TestAppContext) {
    let (app, id, _) = opened_late(cx).await;
    let said = "2 files cannot be put back as they were";
    app.dialog(cx, Dialog::Preview(UpdateSource::Profile { item: id, profile: None }));
    app.advance(cx, 1.0);
    assert!(app.labels(cx).iter().any(|label| label.contains(said)), "before it is done: {:?}", app.labels(cx));
    app.click(cx, "Details");
    assert!(app.shows(cx, "2 files not put back \u{b7} 12 MB"), "with their names: {:?}", app.labels(cx));
    app.click(cx, "Go back");
    app.advance(cx, 60.0);
    assert!(!app.has_dialog(cx));
    assert!(app.shows(cx, said), "and at the foot afterwards");
    app.click(cx, "OK");
    assert!(!app.shows(cx, said));
}

#[gpui_kit::test]
async fn an_add_on_can_be_switched_on_without_knowing_about_profiles(cx: &mut TestAppContext) {
    let (app, id, _) = opened_late(cx).await;
    app.dialog(cx, Dialog::Preview(UpdateSource::Profile { item: id, profile: None }));
    app.advance(cx, 1.0);
    app.click(cx, "Go back");
    app.advance(cx, 60.0);
    for profile in app.backend.profiles(id).expect("profiles") {
        app.backend.delete_profile(profile.id).expect("not in use");
    }
    cx.run_until_parked();
    app.click(cx, "Use Better Lighting");
    let profiles = app.backend.profiles(id).expect("profiles");
    assert_eq!(profiles.iter().map(|profile| profile.name.as_str()).collect::<Vec<_>>(), ["With add-ons"]);
    app.advance(cx, 1.0);
    assert!(app.has_dialog(cx), "what it changes is shown first");
    app.press(cx, "enter");
    app.advance(cx, 60.0);
    let profiles = app.backend.profiles(id).expect("profiles");
    assert!(profiles[0].is_active && !profiles[0].needs_apply, "{profiles:?}");
}
