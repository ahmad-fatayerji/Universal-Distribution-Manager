//! The create page as a person uses it.

use gpui_kit::{ClipboardItem, Entity, TestAppContext};
use udm_api::{Backend as _, JobKind, JobOutcome, JobState, PatchBase, PatchTarget, Preset};

use super::NewPatchPage;
use crate::cli::DemoState;
use crate::nav::{ItemTab, OfferTo, PatchSides, Place};
use crate::shell::View;
use crate::testing::App;

fn both_versions(app: &App) -> Place {
    let (item, old) = app.version("V1.4.0");
    let (_, new) = app.version("V1.4.1");
    let from = Some(PatchBase::KnownVersion { item, build: old });
    Place::NewPatch(PatchSides { from, to: Some(PatchTarget::KnownVersion { item, build: new }) })
}

/// What stands in the two pieces.
const OLD: &str = "Old: V1.4.0, This PC, Released October 14, 2026";
const NEW: &str = "New: V1.4.1, This PC, Released November 30, 2026";
const NO_OLD: &str = "Old: Choose, A version or a folder on this PC, or a version file";
const NO_NEW: &str = "New: Choose, A version or a folder on this PC";

fn patches(app: &App) -> usize {
    let jobs = app.backend.jobs().expect("jobs");
    jobs.iter().filter(|job| job.kind == JobKind::CreatePatch).count()
}

fn page(app: &App, cx: &TestAppContext) -> Entity<NewPatchPage> {
    match cx.read(|cx| app.shell.read(cx).view()) {
        Some(View::NewPatch(page)) => page,
        _ => panic!("the create page is in front"),
    }
}

/// Finds a version of another folder in the menu of a piece.
fn pick(app: &App, cx: &mut TestAppContext, piece: &str, way: &str, words: &str) {
    app.click(cx, piece);
    app.click(cx, way);
    app.input(cx, words);
    app.press(cx, "enter");
}

#[gpui_kit::test]
async fn a_folder_offers_the_patch_from_the_version_before(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::Folder { id: app.meridian(), tab: ItemTab::default() });
    app.click(cx, "Create patch");
    assert!(app.shows(cx, OLD));
    assert!(app.shows(cx, NEW));
    assert!(app.shows(cx, "About 2.9 GB instead of 48 GB"));
    app.press(cx, "enter");
    assert_eq!(patches(&app), 1, "Enter creates it");
}

#[gpui_kit::test]
async fn from_home_it_begins_with_the_folder_opened_last(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.press(cx, "ctrl-n");
    assert!(app.shows(cx, NO_OLD) && app.shows(cx, NO_NEW), "no folder was opened so far");
    assert!(app.is_disabled(cx, "Create patch"));
    assert!(app.shows(cx, "Choose the old version"));
    app.go(cx, Place::Folder { id: app.meridian(), tab: ItemTab::default() });
    app.press(cx, "ctrl-w");
    app.press(cx, "ctrl-n");
    assert!(app.shows(cx, OLD) && app.shows(cx, NEW));
}

#[gpui_kit::test]
async fn two_versions_become_a_patch_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.press(cx, "ctrl-n");
    app.tab_to(cx, NO_OLD);
    app.press(cx, "enter");
    app.press(cx, "down");
    app.press(cx, "enter");
    app.input(cx, "meridian 1.4.0");
    app.press(cx, "enter");
    assert!(app.shows(cx, OLD));
    assert!(app.shows(cx, NEW), "the installed version is the other side");
    app.press(cx, "enter");
    assert_eq!(patches(&app), 1);
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "Patch created"));
    app.press(cx, "enter");
    assert_eq!(app.place(cx), Place::Home, "Done leads back to where one came from");
}

#[gpui_kit::test]
async fn a_side_that_is_filled_in_is_a_suggestion_only(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    let other = "From another folder in UDM…";
    pick(&app, cx, NO_NEW, "From a folder in UDM…", "meridian 1.4.1");
    assert!(app.shows(cx, OLD), "the version before the installed one");
    app.click(cx, OLD);
    app.click(cx, "V1.3.9, Release date disputed");
    assert!(app.shows(cx, "Old: V1.3.9, This PC, Release date disputed"));
    assert!(app.shows(cx, NEW), "what was chosen stays");
    // Nothing says what a version without an older one could come from.
    pick(&app, cx, NEW, other, "skyline");
    assert!(app.shows(cx, "Old: V1.3.9, This PC, Release date disputed"), "nothing takes the place of a choice");
}

#[gpui_kit::test]
async fn nothing_is_guessed_about_a_folder_with_one_version(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    pick(&app, cx, NO_NEW, "From a folder in UDM…", "skyline");
    assert!(app.shows(cx, NO_OLD));
    assert!(app.shows(cx, "Choose the old version"));
    assert!(app.is_disabled(cx, "Create patch"));
}

#[gpui_kit::test]
async fn leaving_the_menu_of_a_piece_changes_nothing(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.click(cx, OLD);
    assert!(app.shows(cx, "V1.3.9, Release date disputed"));
    app.press(cx, "escape");
    assert!(!app.shows(cx, "V1.3.9, Release date disputed"));
    assert!(app.shows(cx, OLD) && app.shows(cx, NEW));
    assert!(matches!(app.place(cx), Place::NewPatch(_)), "Escape closed the menu and no more");
    // A click on the piece whose menu is open closes it as well.
    app.click(cx, OLD);
    app.click(cx, OLD);
    assert!(!app.shows(cx, "V1.3.9, Release date disputed"));
}

#[gpui_kit::test]
async fn the_work_goes_on_behind_another_page(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    assert_eq!(patches(&app), 1);
    assert!(app.shows(cx, "Creating the patch"));
    assert!(app.shows(cx, "Cancel this task"));
    assert!(!app.shows(cx, "Create patch"));
    app.press(cx, "ctrl-w");
    assert_eq!(app.place(cx), Place::Home);
    app.advance(cx, 2.0);
    app.go(cx, both_versions(&app));
    assert!(app.shows(cx, "Cancel this task"));
    app.advance(cx, 10.0);
    assert!(app.shows(cx, "Patch created"));
    assert!(app.shows(cx, "61 files changed, 12 added, 3 removed"));
    let jobs = app.backend.jobs().expect("jobs");
    assert!(jobs.iter().any(|job| job.kind == JobKind::CreatePatch && matches!(job.state, JobState::Completed(_))));
    app.click(cx, "Done");
    app.go(cx, both_versions(&app));
    assert!(app.shows(cx, "Create patch"), "the next one starts anew");
}

#[gpui_kit::test]
async fn two_dropped_folders_fill_both_sides_and_can_be_swapped(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    app.drop_on(cx, "Choose the old version", &["D:/Before", "D:/After"]);
    assert!(app.shows(cx, "Old: Before, Another folder on this PC, D:/Before"));
    assert!(app.shows(cx, "New: After, Another folder on this PC, D:/After"));
    assert!(app.shows(cx, "Turns Before into After"), "their size cannot be known without reading them");
    assert!(!app.is_disabled(cx, "Create patch"));
    assert!(!app.has_dialog(cx), "the window did not take them too");
    app.click(cx, "Old: Before, Another folder on this PC, D:/Before");
    app.click(cx, "Swap old and new");
    assert!(app.shows(cx, "Old: After, Another folder on this PC, D:/After"));
    assert!(app.shows(cx, "New: Before, Another folder on this PC, D:/Before"));
}

#[gpui_kit::test]
async fn a_folder_dropped_on_a_side_takes_its_place(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides::default()));
    app.drop_on(cx, "Choose the old version", &["D:/Before", "D:/After"]);
    app.drop_on(cx, "Old: Before, Another folder on this PC, D:/Before", &["D:/Earlier"]);
    assert!(app.shows(cx, "Old: Earlier, Another folder on this PC, D:/Earlier"));
    assert!(app.shows(cx, "New: After, Another folder on this PC, D:/After"), "the other side is left alone");
}

#[gpui_kit::test]
async fn a_folder_dropped_on_a_result_starts_the_next_patch(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    app.advance(cx, 20.0);
    app.drop_on(cx, "Patch created", &["D:/Next"]);
    assert!(app.shows(cx, "Old: Next, Another folder on this PC, D:/Next"));
    assert!(app.shows(cx, NO_NEW));
    assert!(!app.has_dialog(cx));
}

#[gpui_kit::test]
async fn the_same_thing_twice_is_not_a_patch(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, build) = app.version("V1.4.1");
    let sides = PatchSides {
        from: Some(PatchBase::KnownVersion { item, build }),
        to: Some(PatchTarget::KnownVersion { item, build }),
    };
    app.go(cx, Place::NewPatch(sides));
    assert!(app.shows(cx, "These are identical."));
    assert!(app.shows(cx, "There is nothing to patch."));
    assert!(app.is_disabled(cx, "Create patch"));
}

#[gpui_kit::test]
async fn a_patch_back_to_an_older_version_says_so(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.click(cx, OLD);
    app.click(cx, "Swap old and new");
    assert!(app.shows(cx, "Goes back from V1.4.1 to V1.4.0"));
    app.press(cx, "enter");
    assert_eq!(patches(&app), 1, "it can still be made");
}

#[gpui_kit::test]
async fn a_patch_that_cannot_be_made_says_why_and_can_be_tried_again(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.backend.set_mode(DemoState::Error);
    app.click(cx, "Create patch");
    assert!(app.shows(cx, "Try again") && app.shows(cx, "Details"));
    assert!(!app.shows(cx, "Create patch"));
    app.backend.set_mode(DemoState::Full);
    assert_eq!(patches(&app), 0);
    app.click(cx, "Details");
    assert!(app.has_dialog(cx));
    app.press(cx, "escape");
    app.click(cx, "Try again");
    assert_eq!(patches(&app), 1);
}

#[gpui_kit::test]
async fn a_cancelled_patch_leads_back_to_what_was_filled_in(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    app.click(cx, "Cancel this task");
    assert!(app.shows(cx, "Cancelled. Nothing was changed."));
    assert!(app.shows(cx, OLD) && app.shows(cx, NEW));
    assert_eq!(app.toasts(cx), 0, "the page says it itself");
    app.click(cx, OLD);
    app.click(cx, "V1.3.9, Release date disputed");
    assert!(!app.shows(cx, "Cancelled. Nothing was changed."), "something was changed since");
}

#[gpui_kit::test]
async fn the_folder_to_save_to_stays_when_a_side_changes(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    let page = page(&app, cx);
    app.act(cx, |window, cx| page.update(cx, |page, cx| page.save_as("E:/Out/mine".as_ref(), window, cx)));
    assert!(app.shows(cx, "Stays on this PC, in E:/Out/mine.udmpatch"));
    app.click(cx, OLD);
    app.click(cx, "Swap old and new");
    assert!(app.shows(cx, "Stays on this PC, in E:/Out"), "the name was for the other direction");
}

#[gpui_kit::test]
async fn speed_or_size_starts_as_in_the_settings(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let mut settings = app.backend.settings().expect("settings");
    settings.preset = Preset::MaximumSavings;
    app.backend.save_settings(settings).expect("saved");
    app.advance(cx, 0.1);
    app.go(cx, both_versions(&app));
    let page = page(&app, cx);
    assert_eq!(page.read_with(cx, |page, cx| page.preset(cx)), 2);
    app.click(cx, "Options…");
    app.click(cx, "Speed or size: Fast");
    assert_eq!(page.read_with(cx, |page, cx| page.preset(cx)), 0);
    app.click(cx, "Done");
    assert!(!app.has_dialog(cx));
    assert_eq!(page.read_with(cx, |page, cx| page.preset(cx)), 0, "nothing has to be confirmed");
}

#[gpui_kit::test]
async fn the_options_say_what_they_do(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    let page = page(&app, cx);
    app.click(cx, "Options…");
    // The name that the new version has stands in the field.
    assert_eq!(page.read_with(cx, super::options::name_hint), "V1.4.1");
    assert!(app.shows(cx, "Right for almost everything."));
    app.click(cx, "Speed or size: Smallest");
    assert!(app.shows(cx, "Takes much longer, good for a slow connection."));
    app.click(cx, "Speed or size: Fast");
    assert!(app.shows(cx, "Done sooner, the patch is larger."));
}

#[gpui_kit::test]
async fn what_is_typed_reaches_the_patch_and_whoever_applies_it(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.click(cx, "Options…");
    app.click(cx, "Name of the new version");
    app.input(cx, "Winter");
    app.click(cx, "What’s new");
    app.input(cx, "Snow on every map.");
    // Another speed leaves what was typed.
    app.click(cx, "Speed or size: Fast");
    let page = page(&app, cx);
    assert_eq!(page.read_with(cx, |page, cx| page.name.read(cx).value().clone()).as_ref(), "Winter");
    app.click(cx, "Done");
    let said = |cx: &mut _| app.labels(cx).iter().any(|label| label.contains("Called “Winter” in the patch"));
    assert!(said(cx), "{:?}", app.labels(cx));
    app.press(cx, "enter");
    app.advance(cx, 20.0);
    let jobs = app.backend.jobs().expect("jobs");
    let patch = jobs.iter().find_map(|job| match &job.state {
        JobState::Completed(JobOutcome::PatchCreated(patch)) => Some(patch.path.clone()),
        _ => None,
    });
    let patch = patch.expect("made");
    let named = page.read_with(cx, |page, cx| page.called(super::Which::New, cx));
    assert_eq!(named.as_deref(), Some("Winter"), "as whoever gets it sees it");
    let told = app.backend.inspect_patch(&patch).expect("opens");
    assert_eq!((told.label.as_deref(), told.notes.as_str()), (Some("Winter"), "Snow on every map."));
    app.go(cx, Place::ApplyPatch { file: Some(patch), folder: None });
    assert!(
        app.labels(cx).iter().any(|label| label.contains("What’s new: Snow on every map.")),
        "{:?}",
        app.labels(cx)
    );
}

/// The engine refuses what is longer, and would do so after all the work.
#[gpui_kit::test]
async fn no_more_can_be_typed_than_a_patch_holds(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    let page = page(&app, cx);
    app.click(cx, "Options…");
    for (field, text) in [("Name of the new version", "é".repeat(130)), ("What’s new", "é\n\u{b}".repeat(10_001))] {
        app.click(cx, field);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        app.press(cx, "ctrl-v");
    }
    let typed = page.read_with(cx, |page, cx| {
        (page.name.read(cx).value().chars().count(), page.notes.read(cx).value().chars().count())
    });
    assert_eq!(typed, (super::LONGEST_NAME, udm_core::version::MAX_NOTES_CHARS));
}

#[gpui_kit::test]
async fn a_folder_with_a_problem_keeps_the_button_off(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.drop_on(cx, NEW, &["D:/Games/New folder"]);
    assert!(app.shows(cx, "New: New folder, Another folder on this PC, There is nothing in it."));
    assert!(app.is_disabled(cx, "Create patch"));
    app.press(cx, "ctrl-w");
    assert_eq!(app.place(cx), Place::Home, "a button that is off does not swallow the keys");
}

#[gpui_kit::test]
async fn a_last_folder_that_is_gone_is_not_offered(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let save_in = |cx: &mut TestAppContext, folder: &str| {
        app.act(cx, |_, cx| {
            let folder = Some(folder.into());
            crate::app::store(cx)
                .update(cx, |store, cx| store.change_settings(|settings| settings.patch_folder = folder, cx));
        });
    };
    save_in(cx, "D:/Missing/Patches");
    app.go(cx, both_versions(&app));
    assert!(app.shows(cx, r"Stays on this PC, in D:\Games"), "next to the folder instead");
    save_in(cx, "D:/Patches");
    assert!(app.shows(cx, "Stays on this PC, in D:/Patches"));
}

#[gpui_kit::test]
async fn a_version_file_is_answered_with_a_file_to_send_back(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, Place::NewPatch(PatchSides { from: Some(PatchBase::FileList("D:/In/Mira.udmlist".into())), to: None }));
    assert!(app.shows(cx, "Old: Mira, From a version file, D:/In/Mira.udmlist"));
    pick(&app, cx, NO_NEW, "From a folder in UDM…", "meridian 1.4.1");
    assert!(app.shows(cx, r"A file to send back, in D:\Games"));
    assert!(!app.shows(cx, "Offer to a friend…"), "nobody knows whose file it is");
    app.press(cx, "enter");
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "Send it back. It opens in UDM."));
}

#[gpui_kit::test]
async fn alone_there_is_nobody_to_offer_it_to(cx: &mut TestAppContext) {
    let app = App::start(cx, DemoState::Alone, Default::default(), 1120.0, 900.0).await;
    app.go(cx, both_versions(&app));
    assert!(app.shows(cx, "Create patch"));
    assert!(!app.shows(cx, "Offer to a friend…"));
}

#[gpui_kit::test]
async fn whoever_has_the_old_version_is_one_click_away(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    let (item, new) = app.version("V1.4.1");
    let friends = app.backend.friend_versions(item).expect("friends");
    // Only somebody who has exactly the old version, and was not offered the new one.
    let offers = app.backend.offers().expect("offers");
    let offered = |who| {
        let mut offers = offers.iter().filter(|offer| offer.item == item && offer.version.build == new);
        offers.any(|offer| offer.people.iter().any(|person| person.who.id == who))
    };
    let (_, old) = app.version("V1.4.0");
    let fits: Vec<_> = friends.iter().filter(|friend| friend.version.build == old && !offered(friend.who.id)).collect();
    app.go(cx, both_versions(&app));
    app.press(cx, "enter");
    app.advance(cx, 20.0);
    assert!(app.shows(cx, "Patch created"));
    match fits.iter().find(|friend| app.shows(cx, &format!("Offer to {}", friend.who.name))) {
        Some(friend) => {
            app.click(cx, &format!("Offer to {}", friend.who.name));
            let to = Some(OfferTo::Friend(friend.who.id));
            assert_eq!(app.place(cx), Place::Offer { item, build: Some(new), to });
            assert!(app.backend.offers().expect("offers").iter().any(|offer| offer.version.build == new));
        }
        None => assert!(fits.is_empty(), "{} fit and nobody was offered it", fits.len()),
    }
}

#[gpui_kit::test]
async fn it_can_be_offered_instead_and_the_way_back_leads_here(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    app.click(cx, "Offer to a friend…");
    let (item, build) = app.version("V1.4.1");
    assert_eq!(app.place(cx), Place::Offer { item, build: Some(build), to: None });
    app.press(cx, "alt-left");
    assert!(app.shows(cx, OLD) && app.shows(cx, NEW));
}

#[gpui_kit::test]
async fn the_new_files_have_to_be_here_and_of_the_old_ones_only_the_list(cx: &mut TestAppContext) {
    let app = App::open(cx, 900.0).await;
    app.go(cx, both_versions(&app));
    for (piece, is_old) in [(NEW, false), (OLD, true)] {
        app.click(cx, piece);
        let labels = app.labels(cx);
        let offers = |words: &str| labels.iter().any(|label| label.starts_with(words));
        assert!(offers("V1.3.9"), "{labels:?}");
        assert_eq!(offers("December Update"), is_old, "its files are elsewhere: {labels:?}");
        assert_eq!(offers("A version file from somebody"), is_old, "only the old side can be a file");
        assert!(offers("Swap old and new"));
        app.press(cx, "escape");
    }
    // It cannot become the new side.
    app.click(cx, OLD);
    app.click_containing(cx, "December Update");
    let labels = app.labels(cx);
    let old = labels.iter().find(|label| label.starts_with("Old: ")).expect("the old side").clone();
    assert!(old.contains("December Update, Not on this PC, and not needed"), "{labels:?}");
    app.click(cx, &old);
    assert!(!app.shows(cx, "Swap old and new"));
}
