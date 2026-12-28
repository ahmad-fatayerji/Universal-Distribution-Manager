//! Freeing space, and where kept versions are stored.

use udm_api::{InstallRequest, Settings};

use super::*;
use crate::nav::SettingsSection;

/// Three versions without a name, the first two of them kept.
fn with_two_kept() -> (TestEngine, CollectionId, PathBuf) {
    let t = TestEngine::new();
    let folder = t.folder("Game", &v1());
    let id = t.add(&folder);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).expect("saved");
    let third = v2().file("game.exe", random_bytes(30, 45_000));
    let mut before = folder.clone();
    for (name, tree) in [("Second", v2()), ("Third", third)] {
        let new = t.folder(name, &tree);
        let file = t.path(&format!("{name}.udmpatch"));
        let request = CreatePatch {
            new: PatchTarget::Folder(new.clone()),
            base: PatchBase::OldFolder(before),
            output: file.clone(),
            preset: Preset::Fast,
            label: None,
            notes: String::new(),
        };
        t.done(t.engine.create_patch(request).expect("started"));
        let source = UpdateSource::Patch { file, folder: folder.clone() };
        let JobOutcome::Preview(preview) = t.done(t.engine.preview_update(source).expect("started")) else {
            panic!("a preview")
        };
        let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: Default::default() };
        t.done(t.engine.install(request).expect("started"));
        before = new;
    }
    (t, id, folder)
}

fn kept(t: &TestEngine, id: CollectionId) -> u32 {
    let overview = t.engine.storage_overview().expect("read");
    overview.items.iter().find(|item| item.id == id).expect("listed").kept_versions
}

#[gpui_kit::test]
async fn freeing_space_warns_about_the_version_that_is_wanted(cx: &mut TestAppContext) {
    let (t, id, folder) = with_two_kept();
    let now = Tree::read_from(&folder);
    assert_eq!(kept(&t, id), 2);
    t.engine.set_retention(id, RetentionPolicy::LatestOnly).expect("saved");
    let wanted = t.engine.versions(id).expect("versions").iter().find(|v| !v.is_current).expect("kept").build;
    let app = open(cx, &t).await;
    let back_to = Some(UpdateSource::Version { item: id, build: wanted });
    app.dialog(cx, Dialog::Cleanup { item: Some(id), back_to });
    wait_for_button(&app, cx, "Back to the update");
    wait(&app, cx, "the list", |app, cx| app.shows(cx, "Versions that will be removed: 2"));
    // Both are called the same, so they are listed with a date.
    let warning = "This also removes Unknown version, which you want to use. \
                   Going back to it would then need somebody who has it.";
    assert!(app.shows(cx, warning));

    let freed = t.engine.preview_cleanup(Some(id)).expect("read").freed_bytes;
    app.click(cx, &format!("Free up {}", udm_api::format::bytes(freed)));
    assert!(matches!(done(&app, cx, JobKind::CleanUp), JobOutcome::CleanedUp { freed_bytes } if freed_bytes > 0));
    assert_eq!(kept(&t, id), 0);
    assert_folder(&folder, &now);
}

#[gpui_kit::test]
async fn kept_versions_move_to_the_folder_that_is_chosen(cx: &mut TestAppContext) {
    let (t, id, folder) = with_two_kept();
    let app = open(cx, &t).await;
    app.dialog(cx, Dialog::Settings(SettingsSection::Storage));
    wait_for_button(&app, cx, "Choose where to store kept versions");
    // The system's dialog aside, as choosing a folder there does it.
    let choose = |cx: &mut TestAppContext, place: &Path| {
        let place = place.to_owned();
        app.act(cx, |_, cx| {
            crate::app::store(cx)
                .update(cx, |store, cx| store.change_settings(|settings| settings.history_folder = Some(place), cx));
        });
    };
    // Refused by the engine: the setting is as before, and the reason is said.
    choose(cx, &t.config.data_dir);
    wait(&app, cx, "the refusal", |app, cx| app.toasts(cx) == 1);
    let shown = |cx: &mut TestAppContext| {
        app.act(cx, |_, cx| crate::app::store(cx).read(cx).settings().ready().map(|s| s.history_folder.clone()))
    };
    assert_eq!(shown(cx), Some(None));

    let place = t.path("Kept");
    std::fs::create_dir_all(&place).expect("made");
    choose(cx, &place);
    done(&app, cx, JobKind::CleanUp);
    wait_for_button(&app, cx, "Use the default");
    assert_eq!(shown(cx), Some(Some(place.clone())));
    assert!(place.read_dir().expect("read").next().is_some(), "they are there now");
    assert_eq!(kept(&t, id), 2);

    // And back, with everything still usable.
    app.tab_to(cx, "Use the default");
    app.press(cx, "enter");
    wait(&app, cx, "the way back", |app, _| {
        let settings: Settings = app.backend.settings().expect("read");
        settings.history_folder.is_none() && app.backend.jobs().expect("jobs").iter().all(|j| !j.state.is_active())
    });
    let first = t.engine.versions(id).expect("versions").into_iter().find(|v| !v.is_current).expect("kept").build;
    app.dialog(cx, Dialog::Preview(UpdateSource::Version { item: id, build: first }));
    wait_for_button(&app, cx, "Switch");
    app.click(cx, "Switch");
    done(&app, cx, JobKind::SwitchVersion);
    assert_eq!(installed_build(&t, id), first);
    let now = Tree::read_from(&folder);
    assert!(now == v1() || now == v2());
}
