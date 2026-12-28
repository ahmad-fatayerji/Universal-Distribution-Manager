//! The flows as a person uses them: the real shell over the sample backend with
//! a manual clock.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{Role, TestAppContext};
use udm_api::{Backend, JobKind, JobState, UpdateSource};

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Page};
use crate::testing::App;

impl App {
    /// Opens the preview of one of Project Meridian's versions.
    fn preview(&self, cx: &mut TestAppContext, title: &str) {
        let (item, build) = self.version(title);
        self.dialog(cx, Dialog::Preview(UpdateSource::Version { item, build }));
        self.advance(cx, 1.0);
    }

    fn jobs_of(&self, kind: JobKind) -> usize {
        self.backend.jobs().expect("jobs").iter().filter(|job| job.kind == kind).count()
    }
}

#[gpui_kit::test]
async fn an_update_is_previewed_installed_and_reported(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.4.2");
    assert!(app.shows(cx, "Update to V1.4.2"));
    let before = app.jobs_of(JobKind::Download);
    // Enter does the main thing without looking for the button.
    app.press(cx, "enter");
    assert_eq!(app.jobs_of(JobKind::Download), before + 1);
    assert!(app.shows(cx, "Continue in the background"));
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "Project Meridian is now V1.4.2"));
    app.click(cx, "View folder");
    assert!(!app.has_dialog(cx));
    assert!(matches!(app.page(cx), Page::Item { id, .. } if id == app.meridian()));
}

#[gpui_kit::test]
async fn conflicts_wait_for_a_choice(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "December Update");
    let downloads = app.jobs_of(JobKind::Download);
    app.click(cx, "Receive this version");
    assert_eq!(app.jobs_of(JobKind::Download), downloads, "the button is disabled");
    app.click(cx, "Keep my copies");
    app.click(cx, "Receive this version");
    assert_eq!(app.jobs_of(JobKind::Download), downloads + 1);
}

#[gpui_kit::test]
async fn enter_does_not_throw_away_edited_files(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    // Hollow Reach was changed here, and nothing would keep those changes.
    let item = app.backend.library().expect("sample library")[1].id;
    let open = |cx: &mut TestAppContext| {
        app.dialog(cx, Dialog::Preview(UpdateSource::Restore { item }));
        app.advance(cx, 1.0);
        app.backend.jobs().expect("jobs").len()
    };
    let jobs = open(cx);
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx), "Cancel has the focus");
    assert_eq!(app.backend.jobs().expect("jobs").len(), jobs);
    let jobs = open(cx);
    app.click(cx, "Restore my files");
    assert_eq!(app.backend.jobs().expect("jobs").len(), jobs + 1);
}

#[gpui_kit::test]
async fn data_that_nobody_offers_blocks_the_install(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "Experimental Multiplayer Build");
    let downloads = app.jobs_of(JobKind::Download);
    app.press(cx, "enter");
    assert_eq!(app.jobs_of(JobKind::Download), downloads);
}

#[gpui_kit::test]
async fn the_installed_version_has_nothing_to_do(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.4.1");
    assert!(!app.shows(cx, "Cancel"), "there is only one thing to do");
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx), "Close is the main button");
}

#[gpui_kit::test]
async fn a_folder_is_added_scanned_and_opened(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::AddFolder { path: Some(PathBuf::from("D:/Games/Tidewater")) });
    assert!(app.shows(cx, "Add folder"));
    app.click(cx, "Add folder");
    assert!(app.shows(cx, "Continue in the background"));
    app.advance(cx, 6.0);
    assert!(!app.has_dialog(cx));
    let added = app.backend.library().expect("sample library");
    let added = added.iter().find(|item| item.name == "Tidewater").expect("in the library").id;
    assert_eq!(app.page(cx), Page::Item { id: added, tab: ItemTab::Overview });
}

#[gpui_kit::test]
async fn a_folder_needs_a_name_and_is_not_added_twice(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let folders = app.backend.library().expect("sample library").len();
    let existing = app.backend.library().expect("sample library")[0].path.clone();
    app.dialog(cx, Dialog::AddFolder { path: Some(existing) });
    assert!(app.shows(cx, "Open it"));
    app.press(cx, "enter");
    assert_eq!(app.backend.library().expect("sample library").len(), folders);

    app.dialog(cx, Dialog::AddFolder { path: Some(PathBuf::from("D:/Games/Tidewater")) });
    app.click(cx, "Name");
    app.press(cx, "ctrl-a");
    app.press(cx, "backspace");
    app.press(cx, "enter");
    assert_eq!(app.backend.library().expect("sample library").len(), folders);
}

#[gpui_kit::test]
async fn an_interrupted_update_is_finished(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let interrupted = app.backend.interrupted_updates().expect("sample")[0].id;
    app.dialog(cx, Dialog::Recovery(interrupted));
    assert!(app.shows(cx, "Put everything back"));
    // Enter does not choose for the user.
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx));
    assert_eq!(app.backend.interrupted_updates().expect("sample").len(), 1);

    app.dialog(cx, Dialog::Recovery(interrupted));
    app.click(cx, "Finish the update");
    app.advance(cx, 10.0);
    assert!(!app.shows(cx, "Decide later"));
    assert!(app.backend.interrupted_updates().expect("sample").is_empty());
}

#[gpui_kit::test]
async fn a_patch_is_made_in_three_steps(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::PatchCreate { item: Some(app.meridian()), file_list: None });
    assert!(!app.shows(cx, "Back"));
    app.click(cx, "Next");
    assert!(app.shows(cx, "Back"));
    app.click(cx, "Next");
    assert!(app.shows(cx, "Create patch"));
    app.click(cx, "Create patch");
    assert_eq!(app.jobs_of(JobKind::CreatePatch), 0, "there is nowhere to save it yet");
    app.click(cx, "Save the patch as");
    app.input(cx, "D:/out/update");
    app.click(cx, "Create patch");
    assert_eq!(app.jobs_of(JobKind::CreatePatch), 1);
    app.advance(cx, 10.0);
    assert!(app.shows(cx, "Copy location"));
    let done = app.backend.jobs().expect("jobs");
    assert!(done.iter().any(|job| job.kind == JobKind::CreatePatch && matches!(job.state, JobState::Completed(_))));
}

#[gpui_kit::test]
async fn an_opened_patch_leads_to_its_preview(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::PatchOpen { file: Some(PathBuf::from("D:/in/update.udmpatch")) });
    app.press(cx, "enter");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Update to V1.4.2") || app.shows(cx, "Apply patch"));
    assert_eq!(app.jobs_of(JobKind::InstallPatch), 1, "only the sample one so far");
    app.press(cx, "enter");
    assert_eq!(app.jobs_of(JobKind::InstallPatch), 2);
}

#[gpui_kit::test]
async fn a_file_that_is_no_patch_explains_itself(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::PatchOpen { file: Some(PathBuf::from("D:/in/notes.txt")) });
    assert!(app.shows(cx, "Details"));
    app.press(cx, "enter");
    assert!(app.has_dialog(cx), "there is nothing to review");
}

#[gpui_kit::test]
async fn a_running_job_can_be_paused_and_left(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let nebula = app.backend.library().expect("sample library")[2].id;
    let job = app.backend.check_files(nebula).expect("started");
    cx.run_until_parked();
    app.dialog(cx, Dialog::Progress(job));
    app.click(cx, "Pause");
    assert!(app.shows(cx, "Resume"));
    app.click(cx, "Resume");
    app.click(cx, "Continue in the background");
    assert!(!app.has_dialog(cx));
    let jobs = app.backend.jobs().expect("jobs");
    assert!(jobs.iter().any(|j| j.id == job && j.state.is_active()), "closing does not stop it");
}

#[gpui_kit::test]
async fn closing_a_preview_stops_the_comparison(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = app.version("V1.4.2");
    app.dialog(cx, Dialog::Preview(UpdateSource::Version { item, build }));
    let comparing = |app: &App| {
        let jobs = app.backend.jobs().expect("jobs");
        jobs.iter().filter(|job| job.kind == JobKind::Preview && job.state.is_active()).count()
    };
    assert_eq!(comparing(&app), 1);
    app.press(cx, "escape");
    assert!(!app.has_dialog(cx));
    assert_eq!(comparing(&app), 0, "nobody waits for it any more");
}

#[gpui_kit::test]
async fn checking_again_leaves_the_keyboard_somewhere_useful(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "Experimental Multiplayer Build");
    let previews = app.jobs_of(JobKind::Preview);
    app.click(cx, "Check again");
    assert_eq!(app.jobs_of(JobKind::Preview), previews + 1);
    app.advance(cx, 1.0);
    // The button that was pressed is a new one now; Cancel has the focus.
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn add_ons_that_no_longer_fit_are_mentioned_afterwards(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.4.2");
    assert!(!app.shows(cx, "Show add-ons"));
    app.press(cx, "enter");
    app.advance(cx, 20.0);
    app.click(cx, "Show add-ons");
    assert!(!app.has_dialog(cx));
    assert_eq!(app.page(cx), Page::Item { id: app.meridian(), tab: ItemTab::Profiles });
}

#[gpui_kit::test]
async fn an_install_that_is_refused_can_be_tried_again(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.4.2");
    app.backend.set_mode(DemoState::Error);
    app.press(cx, "enter");
    assert!(app.shows(cx, "Try again"));
    assert!(app.shows(cx, "Update to V1.4.2"), "the preview is still there");
    app.backend.set_mode(DemoState::Full);
    let downloads = app.jobs_of(JobKind::Download);
    app.click(cx, "Try again");
    app.advance(cx, 1.0);
    app.press(cx, "enter");
    assert_eq!(app.jobs_of(JobKind::Download), downloads + 1);
}

#[gpui_kit::test]
async fn a_found_game_is_chosen_named_and_added_with_the_keyboard(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::AddFolder { path: None });
    let label = "Choose: Tidewater, Steam";
    assert!(app.shows(cx, label));
    app.click(cx, label);
    // The name has the focus and its text can be replaced at once.
    app.press(cx, "ctrl-a");
    app.input(cx, "Harbour");
    app.press(cx, "enter");
    assert!(app.shows(cx, "Stop adding"));
    app.advance(cx, 6.0);
    let library = app.backend.library().expect("sample library");
    let added = library.iter().find(|item| item.name == "Harbour").expect("added under its new name");
    assert!(added.path.ends_with("Tidewater"));
}

#[gpui_kit::test]
async fn adding_can_be_stopped(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let before = app.backend.library().expect("sample library").len();
    app.dialog(cx, Dialog::AddFolder { path: Some(PathBuf::from("D:/Games/Tidewater")) });
    app.click(cx, "Add folder");
    assert_eq!(app.backend.library().expect("sample library").len(), before + 1);
    app.click(cx, "Stop adding");
    assert!(!app.has_dialog(cx));
    assert_eq!(app.backend.library().expect("sample library").len(), before);
    let scanning = |job: &udm_api::JobInfo| job.kind == JobKind::Scan && job.state.is_active();
    assert!(!app.backend.jobs().expect("jobs").iter().any(|job| scanning(job) && job.subject == "Tidewater"));
}

#[gpui_kit::test]
async fn a_typed_path_is_looked_at_when_the_typing_stops(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::AddFolder { path: None });
    for key in ["d", "e", "m", "o"] {
        app.press(cx, key);
    }
    assert!(!app.shows(cx, "Name"), "still typing");
    cx.executor().advance_clock(Duration::from_millis(400));
    assert!(app.shows(cx, "Name"));
}

#[gpui_kit::test]
async fn a_folder_that_cannot_be_read_stops_at_its_step(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::PatchCreate { item: Some(app.meridian()), file_list: None });
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Next");
    assert!(!app.shows(cx, "Back"), "the problem is shown where the folder is chosen");
    assert!(app.shows(cx, "Details"));
    app.backend.set_mode(DemoState::Full);
    app.click(cx, "Next");
    assert!(app.shows(cx, "Back"));
    assert!(!app.shows(cx, "Details"));
}

#[gpui_kit::test]
async fn an_add_on_file_asks_which_folder_it_is_for(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let item = app.meridian();
    let before = app.backend.packages(item).expect("add-ons").len();
    let file = PathBuf::from("D:/Downloads/Night Sky.udmaddon");
    app.dialog(cx, Dialog::ImportAddon { file: file.clone(), item: None });
    assert!(app.is_disabled(cx, "Review files"), "nobody said which folder");

    // Opened from the folder's own page, it is known.
    app.dialog(cx, Dialog::ImportAddon { file, item: Some(item) });
    app.advance(cx, 2.0);
    assert!(!app.shows(cx, "textures/clouds.dds, 24 MB, Looks private"));
    // Enter accepts what is suggested.
    app.press(cx, "enter");
    app.advance(cx, 30.0);
    assert!(app.shows(cx, "Added Night Sky"));
    let packages = app.backend.packages(item).expect("add-ons");
    assert_eq!(packages.len(), before + 1);
    let added = packages.iter().find(|package| package.name == "Night Sky").expect("stored under its name").id;
    let profiles = app.backend.profiles(item).expect("profiles");
    let in_use = profiles.iter().flat_map(|profile| &profile.packages).any(|entry| entry.package == added);
    assert!(!in_use, "importing switches nothing on");

    app.click(cx, "Add it to a profile");
    app.click(cx, "Photo mode");
    app.click(cx, "Add to profile");
    let photo = app.backend.profiles(item).expect("profiles");
    let photo = photo.iter().find(|profile| profile.name == "Photo mode").expect("kept");
    assert!(photo.packages.iter().any(|entry| entry.package == added && !entry.enabled), "added switched off");
    app.click(cx, "Show profiles");
    assert_eq!(app.page(cx), Page::Item { id: item, tab: ItemTab::Profiles });
}

#[gpui_kit::test]
async fn the_files_of_a_new_add_on_are_chosen_before_it_is_made(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let item = app.meridian();
    app.dialog(cx, Dialog::NewAddon { item, profile: None });
    assert!(app.is_disabled(cx, "Review files"), "no folder chosen");
    app.input(cx, "D:/Mods/Night");
    app.press(cx, "enter");
    app.advance(cx, 2.0);
    // What looks private is named with the reason and left out.
    assert!(app.shows(cx, "5 of 7 files in the add-on · 254 MB to store"));
    assert!(app.shows(cx, "Look private · 0 of 2"));
    let slot = "saves/slot1.sav, 2.0 MB, Added · Looks like a saved game";
    app.click(cx, slot);
    assert!(app.shows(cx, "Look private · 1 of 2"));
    app.click(cx, "Replaced · 3 of 3");
    assert!(app.shows(cx, "Replaced · 0 of 3"), "the whole group is unticked");
    app.click(cx, "Add add-on");
    app.advance(cx, 10.0);
    let packages = app.backend.packages(item).expect("add-ons");
    let made = packages.iter().find(|package| package.name == "Night").expect("made");
    assert_eq!((made.added, made.replaced), (3, 0));
}

#[gpui_kit::test]
async fn an_add_on_with_nothing_in_it_is_not_offered(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::NewAddon { item: app.meridian(), profile: None });
    app.input(cx, "D:/Mods/unchanged");
    app.press(cx, "enter");
    app.advance(cx, 2.0);
    assert!(!app.shows(cx, "Add add-on"));
    app.click(cx, "Back");
    assert!(app.shows(cx, "Review files"), "the typed folder is still there");
    assert!(!app.is_disabled(cx, "Review files"));
}

#[gpui_kit::test]
async fn a_progress_opened_from_elsewhere_shows_the_version_and_retries_in_place(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let failed = app.backend.jobs().expect("jobs");
    let failed = failed
        .iter()
        .find(|job| job.can_retry && job.update.is_some() && matches!(job.state, JobState::Failed(_)))
        .expect("a sample failed update")
        .id;
    app.dialog(cx, Dialog::Progress(failed));
    app.click(cx, "Try again");
    assert!(app.has_dialog(cx));
    assert!(app.backend.jobs().expect("jobs").iter().all(|job| job.id != failed), "replaced");
    assert!(!app.shows(cx, "Try again"));
}

#[gpui_kit::test]
async fn a_kept_version_is_removed_after_asking(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let item = app.meridian();
    let kept = app.backend.versions(item).expect("versions");
    let kept = kept.into_iter().find(|v| !v.is_current && v.kept_bytes > 0).expect("a kept one");
    let is_kept = |app: &App| {
        let versions = app.backend.versions(item).expect("versions");
        versions.iter().any(|v| v.build == kept.build && v.kept_bytes > 0)
    };
    app.go(cx, Page::Item { id: item, tab: ItemTab::Versions });
    app.click(cx, &format!("More actions: {}", kept.title()));
    app.click(cx, "Remove from this PC…");
    // Enter keeps it: Cancel has the focus.
    app.press(cx, "enter");
    assert!(!app.has_dialog(cx));
    assert!(is_kept(&app));
    app.click(cx, &format!("More actions: {}", kept.title()));
    app.click(cx, "Remove from this PC…");
    app.click(cx, "Remove from this PC");
    app.advance(cx, 10.0);
    assert!(!is_kept(&app));
}

#[gpui_kit::test]
async fn the_close_these_programs_state_blocks(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let single = app.backend.library().expect("library")[3].id;
    let build = app.backend.versions(single).expect("versions");
    let build = build.iter().find(|v| !v.is_current).expect("another").build;
    app.dialog(cx, Dialog::Preview(UpdateSource::Version { item: single, build }));
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Check again"), "a program holds the file open");
    app.click(cx, "Check again");
    app.advance(cx, 1.0);
    assert!(!app.shows(cx, "Check again"));
}

#[gpui_kit::test]
async fn making_room_leads_back_to_the_update(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.3.9");
    app.click(cx, "Free up space…");
    assert!(app.shows(cx, "Back to the update"));
    // The version that needs the room is only kept here, and would go as well.
    let warned = app.act(cx, |window, _| {
        let notices = window.find_all_by_role(Role::Group);
        notices.iter().any(|notice| notice.label().is_some_and(|l| l.contains("This also removes V1.3.9")))
    });
    assert!(warned);
    app.click(cx, "Back to the update");
    app.advance(cx, 1.0);
    assert!(app.shows(cx, "Go back to V1.3.9"));
    app.click(cx, "Free up space…");
    let freed = app.backend.preview_cleanup(None).expect("preview").freed_bytes;
    app.click(cx, &format!("Free up {}", udm_api::format::bytes(freed)));
    app.advance(cx, 20.0);
    app.advance(cx, 1.0);
    assert_eq!(app.backend.preview_cleanup(None).expect("preview").freed_bytes, 0);
    assert!(app.shows(cx, "Go back to V1.3.9"), "the preview is worked out again");
}

#[gpui_kit::test]
async fn an_update_is_taken_back_from_the_folders_page(cx: &mut TestAppContext) {
    let app = App::open(cx, 1080.0).await;
    let id = app.meridian();
    let installed = |app: &App| {
        let versions = app.backend.versions(id).expect("versions");
        versions.iter().find(|version| version.is_current).expect("an installed one").title().to_string()
    };
    app.go(cx, Page::Item { id, tab: ItemTab::Overview });
    app.click(cx, "Receive this version");
    app.advance(cx, 1.0);
    app.click(cx, "Update to V1.4.2");
    app.advance(cx, 30.0);
    assert_eq!(installed(&app), "V1.4.2");
    app.click(cx, "Done");

    app.go(cx, Page::Item { id, tab: ItemTab::Versions });
    app.click(cx, "Go back to this version: V1.4.1");
    app.advance(cx, 1.0);
    app.click(cx, "Go back to V1.4.1");
    app.advance(cx, 30.0);
    assert_eq!(installed(&app), "V1.4.1");
}

#[gpui_kit::test]
async fn a_profile_is_switched_and_the_original_files_come_back(cx: &mut TestAppContext) {
    let app = App::open(cx, 1080.0).await;
    let id = app.meridian();
    let in_use = |app: &App| {
        let profiles = app.backend.profiles(id).expect("profiles");
        profiles.iter().find(|profile| profile.is_active).map(|profile| profile.name.clone())
    };
    app.go(cx, Page::Item { id, tab: ItemTab::Profiles });
    app.click(cx, "Switch to Photo mode");
    app.advance(cx, 1.0);
    // The dialog's button has the name of the one on the page.
    app.click(cx, "Switch to Photo mode");
    app.advance(cx, 30.0);
    assert_eq!(in_use(&app).as_deref(), Some("Photo mode"));
    app.click(cx, "Done");

    app.click(cx, "Switch to Original files");
    app.advance(cx, 1.0);
    app.click(cx, "Go back to original files");
    app.advance(cx, 30.0);
    assert_eq!(in_use(&app), None);
}

#[gpui_kit::test]
async fn the_space_check_follows_the_choice_to_keep(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.3.9");
    assert!(app.is_disabled(cx, "Go back to V1.3.9"), "no room while the previous version is kept");
    app.click(cx, "Keep the previous version to go back to (4.0 GB more space)");
    assert!(!app.is_disabled(cx, "Go back to V1.3.9"));
}
