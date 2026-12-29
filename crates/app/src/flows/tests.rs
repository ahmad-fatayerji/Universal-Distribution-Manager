//! The flows as a person uses them: the real shell over the sample backend with
//! a manual clock.

use std::path::PathBuf;

use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{Role, TestAppContext};
use udm_api::{Backend, JobKind, JobState, UpdateSource};

use crate::cli::DemoState;
use crate::nav::{Dialog, ItemTab, Place};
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
    assert!(app.shows(cx, "Project Meridian is V1.4.1 now"));
    let before = app.jobs_of(JobKind::Download);
    // Enter does the main thing without looking for the button.
    app.press(cx, "enter");
    assert_eq!(app.jobs_of(JobKind::Download), before + 1);
    assert!(!app.has_dialog(cx), "the page shows the work");
    let toasts = app.toasts(cx);
    app.advance(cx, 20.0);
    assert_eq!(app.toasts(cx), toasts, "its row on Home says how it ended");
    assert!(app.labels(cx).iter().any(|label| label.starts_with("Project Meridian, V1.4.2, ")));
    let installed = app.backend.library().expect("sample library")[0].version.clone().expect("a version");
    assert_eq!(installed.title(), "V1.4.2");
}

#[gpui_kit::test]
async fn conflicts_wait_for_a_choice(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "December Update");
    let downloads = app.jobs_of(JobKind::Download);
    app.click(cx, "Get it");
    assert_eq!(app.jobs_of(JobKind::Download), downloads, "the button is disabled");
    app.click(cx, "Keep my copies");
    app.click(cx, "Get it");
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
    app.click(cx, "Restore");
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
async fn a_folder_is_added_and_read_in_its_row(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::AddFolder { path: Some(PathBuf::from("D:/Games/Tidewater")) });
    app.click(cx, "Add");
    assert!(!app.has_dialog(cx), "the dialog closes at the start");
    assert_eq!(app.place(cx), Place::Home);
    assert!(app.shows(cx, "Stop adding Tidewater"));
    app.advance(cx, 6.0);
    assert!(!app.shows(cx, "Stop adding Tidewater"), "it has been read");
    let added = app.backend.library().expect("sample library");
    assert!(added.iter().any(|item| item.name == "Tidewater"));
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
    assert!(app.shows(cx, "Put everything back"));
    app.press(cx, "escape");
    assert!(!app.has_dialog(cx));
    assert_eq!(app.backend.interrupted_updates().expect("sample").len(), 1);

    app.dialog(cx, Dialog::Recovery(interrupted));
    app.click(cx, "Finish the update");
    app.advance(cx, 10.0);
    assert!(app.shows(cx, "Open folder"));
    assert!(app.backend.interrupted_updates().expect("sample").is_empty());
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
    app.click(cx, "Hide");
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
    app.go(cx, Place::Folder { id: app.meridian(), tab: ItemTab::Versions });
    app.click(cx, "Review add-ons");
    assert_eq!(app.place(cx), Place::Folder { id: app.meridian(), tab: ItemTab::Profiles });
}

#[gpui_kit::test]
async fn an_install_that_is_refused_can_be_tried_again(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.4.2");
    app.backend.set_mode(DemoState::Error);
    app.press(cx, "enter");
    assert!(app.shows(cx, "Try again"));
    assert!(app.shows(cx, "Project Meridian is V1.4.1 now"), "the preview is still there");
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
    app.click(cx, "Games found on this PC…");
    // The list has the focus; the one that is added already is passed over.
    app.press(cx, "down");
    app.press(cx, "down");
    app.press(cx, "enter");
    // The name has the focus and its text can be replaced at once.
    app.press(cx, "ctrl-a");
    app.input(cx, "Harbour");
    app.press(cx, "enter");
    assert!(app.shows(cx, "Stop adding Harbour"));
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
    app.click(cx, "Add");
    assert_eq!(app.backend.library().expect("sample library").len(), before + 1);
    app.click(cx, "Stop adding Tidewater");
    app.advance(cx, 1.0);
    assert_eq!(app.backend.library().expect("sample library").len(), before);
    let scanning = |job: &udm_api::JobInfo| job.kind == JobKind::Scan && job.state.is_active();
    assert!(!app.backend.jobs().expect("jobs").iter().any(|job| scanning(job) && job.subject == "Tidewater"));
}

#[gpui_kit::test]
async fn a_dropped_folder_is_named_and_can_be_taken_back(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.dialog(cx, Dialog::AddFolder { path: None });
    assert!(!app.shows(cx, "Add"), "nothing to add yet");
    app.drop_on(cx, "Choose a folder…", &["D:/Games/Tidewater"]);
    assert!(app.shows(cx, "Name"));
    assert!(!app.is_disabled(cx, "Add"));
    app.click(cx, "Choose something else");
    assert!(!app.shows(cx, "Add"));
    assert!(app.shows(cx, "Choose a folder…"), "the ways are back");
}

#[gpui_kit::test]
async fn an_add_on_file_asks_which_folder_it_is_for(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let item = app.meridian();
    let before = app.backend.packages(item).expect("add-ons").len();
    let file = PathBuf::from("D:/Downloads/Night Sky.udmaddon");
    app.dialog(cx, Dialog::ImportAddon { file, item: None });
    assert!(app.shows(cx, "Which folder is it for?"));
    app.click(cx, "Project Meridian");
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

    app.click(cx, "Add to a profile");
    app.click(cx, "Photo mode");
    let photo = app.backend.profiles(item).expect("profiles");
    let photo = photo.iter().find(|profile| profile.name == "Photo mode").expect("kept");
    assert!(photo.packages.iter().any(|entry| entry.package == added && !entry.enabled), "added switched off");
    app.click(cx, "Show add-ons");
    assert_eq!(app.place(cx), Place::Folder { id: item, tab: ItemTab::Profiles });
}

#[gpui_kit::test]
async fn the_files_of_a_new_add_on_are_chosen_before_it_is_made(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let item = app.meridian();
    app.dialog(cx, Dialog::NewAddon { item, profile: None });
    app.drop_on(cx, "Drop a folder of changed files here", &["D:/Mods/Night"]);
    app.advance(cx, 2.0);
    // What looks private is named with the reason and left out.
    assert!(app.shows(cx, "5 of 7 files, 254 MB"));
    assert!(app.shows(cx, "Possibly private, 0 of 2"));
    let slot = "saves/slot1.sav, 2.0 MB, Added. Looks like a saved game";
    app.click(cx, slot);
    assert!(app.shows(cx, "Possibly private, 1 of 2"));
    app.click(cx, "Replaced, 3 of 3");
    assert!(app.shows(cx, "Replaced, 0 of 3"), "the whole group is unticked");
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
    app.drop_on(cx, "Drop a folder of changed files here", &["D:/Mods/unchanged"]);
    app.advance(cx, 2.0);
    assert!(!app.shows(cx, "Add add-on"));
    app.click(cx, "Back");
    assert!(app.shows(cx, "Drop a folder of changed files here"), "another can be chosen");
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
    assert!(app.shows(cx, "Project Meridian is V1.4.1 now"));
    app.click(cx, "Free up space…");
    let freed = app.backend.preview_cleanup(None).expect("preview").freed_bytes;
    app.click(cx, &format!("Free up {}", udm_api::format::bytes(freed)));
    app.advance(cx, 20.0);
    app.advance(cx, 1.0);
    assert_eq!(app.backend.preview_cleanup(None).expect("preview").freed_bytes, 0);
    assert!(app.shows(cx, "Project Meridian is V1.4.1 now"), "the preview is worked out again");
}

#[gpui_kit::test]
async fn the_space_check_follows_the_choice_to_keep(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.preview(cx, "V1.3.9");
    assert!(app.is_disabled(cx, "Go back"), "no room while the previous version is kept");
    app.click(cx, "Keep V1.4.1 so I can come back (4.0 GB)");
    assert!(!app.is_disabled(cx, "Go back"));
}

#[gpui_kit::test]
async fn a_profile_is_switched_by_the_same_dialog(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let item = app.meridian();
    let photo = app.backend.profiles(item).expect("profiles");
    let photo = photo.iter().find(|profile| profile.name == "Photo mode").expect("a sample profile").id;
    app.dialog(cx, Dialog::Preview(UpdateSource::Profile { item, profile: Some(photo) }));
    app.advance(cx, 1.0);
    app.click(cx, "Switch");
    assert!(!app.has_dialog(cx));
    app.advance(cx, 30.0);
    let profiles = app.backend.profiles(item).expect("profiles");
    assert!(profiles.iter().any(|profile| profile.id == photo && profile.is_active));
}
