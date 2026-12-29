//! What waits to be applied, which the page shows at its foot.

use gpui_kit::{Entity, TestAppContext};
use udm_api::{Backend, CollectionId, ProfileInfo};

use super::ProfilesTab;
use crate::nav::{ItemTab, Place};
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
