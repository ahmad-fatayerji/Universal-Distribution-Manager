//! A folder that its launcher updates by itself, with a safety copy and without.

use udm_api::CopyState;

use super::*;

/// What Steam says it has in the folder of the game.
fn steam_has(t: &TestEngine, build: u32) {
    let text = format!(
        "\"AppState\" {{ \"appid\" \"7\" \"name\" \"Game\" \"installdir\" \"Game\" \"StateFlags\" \"4\" \
         \"buildid\" \"{build}\" }}"
    );
    std::fs::write(t.path("library/steamapps/appmanifest_7.acf"), text).expect("written");
}

async fn game(cx: &mut TestAppContext, t: &TestEngine) -> (Real, CollectionId, PathBuf) {
    let folder = t.folder("library/steamapps/common/Game", &v1());
    steam_has(t, 100);
    let id = t.add(&folder);
    let app = open(cx, t).await;
    app.go(cx, Place::Folder { id, tab: ItemTab::Versions });
    wait_for_button(&app, cx, "More actions");
    (app, id, folder)
}

/// As Steam does it: other files, and then another number.
fn steam_updates(t: &TestEngine, id: CollectionId, folder: &Path) {
    std::fs::remove_dir_all(folder).expect("removed");
    std::fs::create_dir_all(folder).expect("made again");
    v2().write_to(folder);
    steam_has(t, 101);
    t.done(t.engine.check_files(id).expect("started"));
}

#[gpui_kit::test]
async fn with_a_copy_one_goes_back_and_forth_after_an_update(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let (app, id, folder) = game(cx, &t).await;
    let is_copied = |app: &Real| matches!(app.backend.item(id).expect("read").copy, CopyState::Complete(_));
    app.click(cx, "More actions");
    app.click(cx, "Keep a copy before Steam updates…, Off");
    wait_for_button(&app, cx, "Keep a copy");
    app.click(cx, "Keep a copy");
    wait(&app, cx, "the copy", |app, cx| app.labels(cx).iter().any(|label| label.ends_with("on this PC, and a copy")));

    steam_updates(&t, id, &folder);
    wait(&app, cx, "the update", |app, cx| app.shows(cx, "Installed by Steam"));
    let first = installed_build(&t, id);
    app.click_containing(cx, "Go back to");
    wait_for_button(&app, cx, "Go back");
    // Each of Steam's files is in the way of an old one, and none is the user's.
    let labels = app.labels(cx);
    assert!(!labels.iter().any(|label| label.contains("of yours") || label == "Keep my copies"), "{labels:?}");
    assert!(labels.iter().any(|label| label.starts_with("What is installed now is not kept")), "{labels:?}");
    app.click(cx, "Cancel");
    assert_folder(&folder, &v2());

    app.click(cx, "Keep as a new version");
    wait(&app, cx, "the new version", |app, _| installed_build(&t, id) != first && is_copied(app));
    let second = installed_build(&t, id);
    wait(&app, cx, "both", |app, cx| app.shows(cx, "Installed by Steam") && !app.shows(cx, "Keep as a new version"));
    app.click_containing(cx, "Go back to");
    wait_for_button(&app, cx, "Go back");
    app.click(cx, "Go back");
    done(&app, cx, JobKind::SwitchVersion);
    assert_folder(&folder, &v1());
    // And what Steam installed is there to return to.
    let versions = t.engine.versions(id).expect("read");
    let kept = versions.iter().find(|version| version.build == second).expect("known");
    assert_eq!(kept.availability, udm_api::Availability::Offline);
}

#[gpui_kit::test]
async fn an_update_that_was_never_kept_is_undone_from_the_copy(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let (app, id, folder) = game(cx, &t).await;
    t.engine.set_keep_copy(id, true).expect("switched on");
    wait(&app, cx, "the copy", |app, _| matches!(app.backend.item(id).expect("read").copy, CopyState::Complete(_)));
    steam_updates(&t, id, &folder);
    wait(&app, cx, "the update", |app, cx| app.shows(cx, "Installed by Steam"));
    app.click_containing(cx, "Go back to");
    wait_for_button(&app, cx, "Go back");
    app.click(cx, "Go back");
    wait(&app, cx, "the end", |app, cx| app.shows(cx, "Installed") && !app.shows(cx, "Installed by Steam"));
    // What the update added is nobody's to remove.
    for file in v1().0.iter() {
        assert_eq!(std::fs::read(folder.join(file.0)).expect("put back"), *file.1);
    }
}

#[gpui_kit::test]
async fn without_a_copy_the_page_says_so_and_a_patch_can_still_be_made(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let (app, id, folder) = game(cx, &t).await;
    steam_updates(&t, id, &folder);
    wait(&app, cx, "the update", |app, cx| app.shows(cx, "Steam replaced its files. You can\u{2019}t go back to it."));
    assert!(app.shows(cx, "Keep a copy next time…") && !app.shows(cx, "Restore files"));
    let button = app.labels(cx).into_iter().find(|label| label.starts_with("Create patch from")).expect("offered");
    app.click(cx, &button);
    wait_for_button(&app, cx, "Create patch");
    app.click(cx, "Create patch");
    let patch = patch_of(&app, cx);
    // Nothing was recorded for that.
    assert_eq!(t.engine.versions(id).expect("read").len(), 1);

    let copy = t.folder("Elsewhere", &v1());
    let source = UpdateSource::Patch { file: patch.path, folder: copy.clone() };
    let JobOutcome::Preview(preview) = t.done(t.engine.preview_update(source).expect("started")) else {
        panic!("a preview")
    };
    let request = udm_api::InstallRequest { preview: preview.id, keep_previous: false, conflicts: Default::default() };
    t.done(t.engine.install(request).expect("started"));
    assert_folder(&copy, &v2());
}
