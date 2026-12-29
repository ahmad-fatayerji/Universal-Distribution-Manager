//! The store against the sample backend, without a window. `iterations` runs
//! the tasks in many different orders.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::{Entity, TestAppContext};
use udm_api::{Backend, JobState, LiveProgress, Phase, Progress, TextScale, ThemeChoice};

use super::{AppStore, Loaded, StoreEvent, keep_progress};
use crate::cli::DemoState;
use crate::demo::DemoBackend;

fn open(cx: &mut TestAppContext, mode: DemoState) -> (Arc<DemoBackend>, Entity<AppStore>) {
    let backend = Arc::new(DemoBackend::manual(mode));
    let store = cx.update(|cx| {
        crate::app::init(backend.clone(), None, cx);
        crate::app::store(cx)
    });
    cx.run_until_parked();
    (backend, store)
}

/// Counts what the store says, until the returned subscription is dropped.
fn count(
    cx: &mut TestAppContext,
    store: &Entity<AppStore>,
    wanted: impl Fn(&StoreEvent) -> bool + 'static,
) -> (Rc<RefCell<usize>>, gpui_kit::Subscription) {
    let seen = Rc::new(RefCell::new(0));
    let counter = seen.clone();
    let subscription =
        cx.update(|cx| cx.subscribe(store, move |_, event, _| *counter.borrow_mut() += usize::from(wanted(event))));
    (seen, subscription)
}

#[gpui_kit::test(iterations = 30)]
async fn a_job_that_ends_while_the_list_is_loaded_stays_ended(cx: &mut TestAppContext) {
    let (backend, store) = open(cx, DemoState::Full);
    let item = backend.library().expect("sample library")[2].id;
    let job = backend.check_files(item).expect("started");
    cx.run_until_parked();
    let (finished, _subscription) =
        count(cx, &store, move |event| matches!(event, StoreEvent::JobFinished(ended) if ended.id == job));

    // The old list may be read before the end of the job and arrive after it.
    store.update(cx, |store, cx| store.reload(cx));
    backend.advance(10.0);
    cx.run_until_parked();

    let state = store.read_with(cx, |store, _| store.job(job).expect("known").state.clone());
    assert!(matches!(state, JobState::Completed(_)), "{state:?}");
    assert!(*finished.borrow() <= 1);
}

#[gpui_kit::test]
async fn a_finished_job_does_not_run_again_because_of_late_news(cx: &mut TestAppContext) {
    let (backend, store) = open(cx, DemoState::Full);
    let item = backend.library().expect("sample library")[2].id;
    let id = backend.check_files(item).expect("started");
    let known = |backend: &DemoBackend| backend.jobs().expect("jobs").into_iter().find(|job| job.id == id);
    let late = known(&backend).expect("running");
    backend.advance(10.0);
    cx.run_until_parked();
    store.update(cx, |store, cx| store.on_job(late, cx));
    let state = store.read_with(cx, |store, _| store.job(id).expect("known").state.clone());
    assert!(matches!(state, JobState::Completed(_)), "{state:?}");
    // Taken off the list it is gone, also from here.
    backend.dismiss_job(id).expect("removed");
    cx.run_until_parked();
    assert!(store.read_with(cx, |store, _| store.job(id).is_none()));
}

#[gpui_kit::test(iterations = 30)]
async fn quick_changes_of_settings_are_all_saved(cx: &mut TestAppContext) {
    let (backend, store) = open(cx, DemoState::Full);
    store.update(cx, |store, cx| {
        store.change_settings(|settings| settings.theme = ThemeChoice::Dark, cx);
        store.change_settings(|settings| settings.text_scale = TextScale::Larger, cx);
        store.change_settings(|settings| settings.theme = ThemeChoice::Light, cx);
    });
    // On screen at once, before anything was saved.
    let shown = store.read_with(cx, |store, _| store.settings().ready().cloned()).expect("loaded");
    assert_eq!((shown.theme, shown.text_scale), (ThemeChoice::Light, TextScale::Larger));
    cx.run_until_parked();
    let saved = backend.settings().expect("settings");
    assert_eq!((saved.theme, saved.text_scale), (ThemeChoice::Light, TextScale::Larger));
}

#[gpui_kit::test]
async fn settings_that_cannot_be_saved_come_back(cx: &mut TestAppContext) {
    let (_backend, store) = open(cx, DemoState::Error);
    let (complaints, _subscription) = count(cx, &store, |event| matches!(event, StoreEvent::SettingsNotSaved(_)));
    store.update(cx, |store, cx| store.change_settings(|settings| settings.theme = ThemeChoice::Dark, cx));
    cx.run_until_parked();
    assert_eq!(*complaints.borrow(), 1);
    let shown = store.read_with(cx, |store, _| store.settings().ready().map(|settings| settings.theme));
    assert_eq!(shown, Some(ThemeChoice::System));
}

#[gpui_kit::test(iterations = 30)]
async fn loaded_data_follows_the_events_it_depends_on(cx: &mut TestAppContext) {
    let (backend, _store) = open(cx, DemoState::Full);
    let friends =
        cx.update(|cx| Loaded::new(cx, |backend| backend.friends(), |event| matches!(event, StoreEvent::Sharing)));
    let first = backend.friends().expect("friends")[0].id;
    // During the first load, which may or may not see the change.
    backend.remove_friend(first).expect("removed");
    cx.run_until_parked();
    let names = friends.read_with(cx, |friends, _| friends.ready().map(|friends| friends.len()));
    assert_eq!(names, Some(3));
}

#[gpui_kit::test]
async fn a_burst_of_news_is_read_once_after_a_pause(cx: &mut TestAppContext) {
    let (backend, _store) = open(cx, DemoState::Full);
    let clock = cx.executor();
    let loads = Arc::new(AtomicUsize::new(0));
    let (counted, slow) = (loads.clone(), clock.clone());
    let friends = cx.update(|cx| {
        let load = move |backend: &dyn Backend| {
            counted.fetch_add(1, Ordering::Relaxed);
            slow.advance_clock(Duration::from_millis(50));
            backend.friends()
        };
        Loaded::new(cx, load, |event| matches!(event, StoreEvent::Sharing))
    });
    cx.run_until_parked();
    assert_eq!(loads.load(Ordering::Relaxed), 1);
    for friend in backend.friends().expect("friends") {
        backend.remove_friend(friend.id).expect("removed");
        cx.run_until_parked();
    }
    assert_eq!(loads.load(Ordering::Relaxed), 1, "in the pause after the first load");
    clock.advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(loads.load(Ordering::Relaxed), 2);
    let left = backend.friends().expect("friends").len();
    assert!(left < 4, "all but the blocked one are gone");
    assert_eq!(friends.read_with(cx, |friends, _| friends.ready().map(Vec::len)), Some(left));
}

#[test]
fn progress_goes_back_only_with_a_new_phase() {
    let running = |phase, done, overall| {
        let mut progress = Progress::new(phase);
        progress.done_bytes = done;
        JobState::Running(LiveProgress { progress, overall, bytes_per_second: None, seconds_left: None, peers: 0 })
    };
    let done = |state: &JobState| match state {
        JobState::Running(live) => live.progress.done_bytes,
        _ => unreachable!("made above"),
    };
    let whole = |state: &JobState| match state {
        JobState::Running(live) => live.overall,
        _ => unreachable!("made above"),
    };
    let shown = running(Phase::Downloading, 60, Some(0.6));
    let mut late = running(Phase::Downloading, 40, Some(0.4));
    keep_progress(&shown, &mut late);
    assert_eq!((done(&late), whole(&late)), (60, Some(0.6)));
    // The amounts start again; the whole job does not.
    let mut next = running(Phase::Installing, 0, Some(0.5));
    keep_progress(&shown, &mut next);
    assert_eq!((done(&next), whole(&next)), (0, Some(0.6)));
}

#[gpui_kit::test]
async fn friends_are_spoken_of_only_where_there_are_some(cx: &mut TestAppContext) {
    let social = |cx: &mut TestAppContext, store: &Entity<AppStore>| store.read_with(cx, |store, _| store.is_social());
    let (_, private) = open(cx, DemoState::Private);
    assert!(!social(cx, &private), "sharing is off");
    let (_, crowd) = open(cx, DemoState::Full);
    assert!(social(cx, &crowd));
    crowd.read_with(cx, |store, _| {
        let people = store.people();
        assert!(!people.friends.is_empty() && !people.groups.is_empty() && !people.offers.is_empty());
        let one = &people.friends[0];
        assert!(!people.others(one.id).any(|name| name == one.name));
    });

    let (backend, alone) = open(cx, DemoState::Alone);
    let (news, _subscription) = count(cx, &alone, |event| matches!(event, StoreEvent::People));
    assert!(!social(cx, &alone));
    // Read again without anybody in it, which is no news to any page.
    alone.update(cx, |store, cx| store.reload(cx));
    cx.run_until_parked();
    assert_eq!(*news.borrow(), 0);
    let invitation = backend.create_invitation(None, udm_api::Role::Member).expect("made");
    cx.run_until_parked();
    assert!(social(cx, &alone), "somebody may come");
    assert!(*news.borrow() > 0);
    backend.withdraw_invitation(invitation.id).expect("open");
    cx.run_until_parked();
    assert!(!social(cx, &alone));
}
