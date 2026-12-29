//! What a program writes into its own folder: one quiet line below the folder.
//! Where UDM can say which files those are, they can be left out with one click and
//! taken back with another; otherwise the line only says what differs. Nothing is
//! said about what a launcher changed by updating the program.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, ItemStatus, JobState, LibraryItem, LocalChanges, format};
use udm_core::{ContentHash, TrackedScope};

use super::pieces::LINE_BELOW;
use super::{Below, ItemPage, Surface};
use crate::flows::parts::join_names;
use crate::store::{JobWatch, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::room::{Room, Step};
use crate::ui::{IconButton, quiet_button, toast_failure, toast_undo};

/// Paths named in the line, and in the tooltip that has more of them.
const NAMED: usize = 2;
const LISTED: usize = 12;

/// Whether all that differs is what the program writes for itself, as far as UDM
/// can tell. The folder is then as usual, and the line below it says the rest.
pub(super) fn is_own_writing(data: &ItemDetail) -> bool {
    let Some(changes) = data.changes.as_ref().filter(|changes| changes.updated_by.is_none()) else { return false };
    let rules = TrackedScope { only: None, exclude: changes.leave_out.clone() }.compile();
    // Those that no pattern covers come first.
    let first = changes.files.examples.first();
    first.is_some_and(|first| rules.is_ok_and(|rules| !rules.is_tracked(first)))
}

/// What is said after the name of the folder.
fn own_words(origin: Option<&str>) -> &'static str {
    match origin {
        Some(_) => "saved its own files here while you played",
        None => "saves its own files in this folder",
    }
}

/// The same where the name and all of that would not fit. The tab above has the
/// name.
fn short_words(origin: Option<&str>) -> &'static str {
    match origin {
        Some(_) => "It saved its own files here",
        None => "It saves its own files here",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    /// With patterns that would leave them out, and what differs now.
    Own {
        patterns: Vec<String>,
        key: u64,
    },
    Differs {
        words: String,
        all: String,
    },
}

/// What differs, so that a line that was closed comes back for something else.
fn key_of(changes: &LocalChanges) -> u64 {
    let files = &changes.files;
    let mut text = format!("{} {}", files.count, files.bytes);
    // No name has a line break in it.
    let names = files.examples.iter().map(|path| path.as_str()).chain(changes.leave_out.iter().map(String::as_str));
    names.for_each(|name| {
        text.push('\n');
        text.push_str(name);
    });
    // It is remembered, so it has to be the same in every version of the app.
    let [a, b, c, d, e, f, g, h, ..] = ContentHash::of(text.as_bytes()).0;
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

/// "3 files differ from this version: a.ini, b.sav and 1 more"
fn differs_words(changes: &LocalChanges) -> String {
    let count = changes.files.count;
    let verb = if count == 1 { "differs" } else { "differ" };
    let mut named: Vec<String> =
        changes.files.examples.iter().take(NAMED).map(|path| path.as_str().to_owned()).collect();
    let more = count.saturating_sub(named.len() as u64);
    if more > 0 {
        named.push(format!("{} more", format::count(more)));
    }
    let mut words = format!("{} {verb} from this version", format::plural(count, "file", "files"));
    if !changes.files.examples.is_empty() {
        words = format!("{words}: {}", join_names(&named));
    }
    words
}

fn line(item: &LibraryItem, data: &ItemDetail, dismissed: &[(CollectionId, u64)]) -> Option<Line> {
    let changes = data.changes.as_ref().filter(|changes| changes.updated_by.is_none() && changes.files.count > 0)?;
    if item.status != ItemStatus::ChangedLocally || item.active_job.is_some() {
        return None;
    }
    if changes.leave_out.is_empty() {
        let listed: Vec<&str> = changes.files.examples.iter().take(LISTED).map(|path| path.as_str()).collect();
        return Some(Line::Differs { words: differs_words(changes), all: listed.join("\n") });
    }
    let key = key_of(changes);
    let closed = dismissed.contains(&(item.id, key));
    (!closed).then(|| Line::Own { patterns: changes.leave_out.clone(), key })
}

/// What a pattern means: "the folder “saves”", "files in “data” that begin with
/// “dynamic_”" or a file's own name.
fn meaning(pattern: &str) -> String {
    if let Some(folder) = pattern.strip_suffix("/**") {
        return format!("the folder \u{201c}{folder}\u{201d}");
    }
    if let Some(start) = pattern.strip_suffix('*') {
        return match start.rsplit_once('/') {
            Some((folder, start)) => {
                format!("files in \u{201c}{folder}\u{201d} that begin with \u{201c}{start}\u{201d}")
            }
            None => format!("files that begin with \u{201c}{start}\u{201d}"),
        };
    }
    format!("\u{201c}{pattern}\u{201d}")
}

/// What the toast says after leaving out: "The folder “saves”. No file was
/// deleted."
fn left_out_words(patterns: &[String]) -> String {
    let names: Vec<String> = patterns.iter().map(|pattern| meaning(pattern)).collect();
    let named = join_names(&names);
    let mut letters = named.chars();
    let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}. No file was deleted.", letters.as_str())
}

/// Leaves files out and says so when it is done. It is not part of a page: one can
/// go elsewhere meanwhile, and take it back from there.
#[derive(Default)]
struct LeavingOut {
    starting: HashSet<CollectionId>,
    watches: HashMap<CollectionId, JobWatch>,
}

struct Shared(Entity<LeavingOut>);

impl Global for Shared {}

fn leaving_out(cx: &mut App) -> Entity<LeavingOut> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let shared = cx.new(|_| LeavingOut::default());
    cx.set_global(Shared(shared.clone()));
    shared
}

/// Changes what is left out. `adding` names the patterns that are new, which is
/// told with *Undo* once it is done; without any, `patterns` are the rules from
/// before.
fn leave_out(id: CollectionId, patterns: Vec<String>, adding: Vec<String>, window: &mut Window, cx: &mut App) {
    leaving_out(cx).update(cx, |leaving, cx| {
        if leaving.starting.insert(id) {
            start(id, patterns, adding, window, cx);
        }
    });
}

fn start(
    id: CollectionId,
    patterns: Vec<String>,
    adding: Vec<String>,
    window: &mut Window,
    cx: &mut Context<LeavingOut>,
) {
    run_in(
        window,
        cx,
        move |backend| {
            let before = backend.file_scope(id)?.patterns;
            let mut next = before.clone();
            match adding.is_empty() {
                true => next = patterns,
                false => next.extend(adding.iter().filter(|pattern| !before.contains(pattern)).cloned()),
            }
            let said = (!adding.is_empty()).then(|| left_out_words(&adding));
            Ok((backend.leave_out(id, next)?, said.map(|said| (said, before))))
        },
        move |leaving: &mut LeavingOut, result, window, cx| {
            leaving.starting.remove(&id);
            let (job, undo) = match result {
                Ok(started) => started,
                Err(failure) => return toast_failure(window, cx, &failure),
            };
            // While it is watched, no toast says something else about it.
            let watch = JobWatch::new(job, window, cx, move |_, job, window, cx| match &job.state {
                JobState::Completed(_) => {
                    let Some((said, before)) = undo.clone() else { return };
                    toast_undo(window, cx, "Left out from now on".into(), said.into(), move |window, cx| {
                        leave_out(id, before.clone(), Vec::new(), window, cx);
                    });
                }
                JobState::Failed(failure) => toast_failure(window, cx, failure),
                _ => {}
            });
            // The one before in this folder has said what it had to say.
            leaving.watches.insert(id, watch);
        },
    )
    .detach();
}

/// The folder of *Versions* and what stands below it, with the line first.
pub(super) fn versions(
    page: &mut ItemPage,
    item: &LibraryItem,
    room: &Room,
    cx: &mut Context<ItemPage>,
) -> (Surface, Option<Below>) {
    let store = crate::app::store(cx).read(cx);
    let shown = page.detail.read(cx).ready().and_then(|data| line(item, data, store.dismissed()));
    let Some(shown) = shown else { return page.versions_page(item, room, cx) };
    // The list below is measured with the line taken into account.
    let height = LINE_BELOW + room.gap / 2.0;
    let less = Room { height: room.height - height, ..*room };
    let (surface, below) = page.versions_page(item, &less, cx);
    let content = draw(item, shown, room, cx);
    let (rest, rest_height) = below.map_or((None, 0.0), |below| (Some(below.content), below.height));
    let content = div()
        .size_full()
        .flex()
        .flex_col()
        .gap(dp(room.gap / 2.0))
        .child(content)
        .children(rest.map(|rest| div().flex_1().min_h_0().child(rest)))
        .into_any_element();
    let height = if rest_height > 0.0 { height + rest_height } else { LINE_BELOW };
    (surface, Some(Below { content, height }))
}

fn draw(item: &LibraryItem, shown: Line, room: &Room, cx: &mut Context<ItemPage>) -> AnyElement {
    let t = tokens(cx);
    let id = item.id;
    let row = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(dp(20.0))
        .h(dp(LINE_BELOW))
        .pl(dp(room.text))
        .pr(dp(room.pad))
        .text_body()
        .text_color(t.fg_muted);
    match shown {
        Line::Differs { words, all } => {
            let text = div().id("differs").role(Role::Label).aria_label(words.clone()).min_w_0().truncate();
            let text = text.child(words).tooltip(move |window, cx| Tooltip::new(all.clone()).build(window, cx));
            row.child(text.test_support()).into_any_element()
        }
        Line::Own { patterns, key } => {
            let name: SharedString = item.name.clone().into();
            let rest = own_words(item.origin.as_deref());
            let said = format!("{name} {rest}");
            let text = div().id("own-files").role(Role::Label).aria_label(said).min_w_0();
            let text = match room.step {
                Step::Small => text.truncate().child(short_words(item.origin.as_deref())),
                // The name is shortened, never what is said about it.
                _ => text
                    .flex()
                    .gap(dp(4.0))
                    .child(div().min_w_0().truncate().child(name))
                    .child(div().flex_none().child(rest)),
            };
            let text = text.test_support();
            let leave = quiet_button("leave-out", None, "Leave them out", cx)
                .flex_none()
                .on_click(move |_, window, cx| leave_out(id, Vec::new(), patterns.clone(), window, cx));
            let close = IconButton::new("close-own-files", gpui_kit::assets::IconName::X, "Close this line").on_click(
                move |_, _, cx| {
                    crate::app::store(cx).update(cx, |store, cx| store.dismiss_line(id, key, cx));
                },
            );
            row.child(text).child(leave).child(close).into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use gpui_kit::TestAppContext;
    use udm_api::{Backend as _, ChangeList, CollectionId, LocalChanges, RelPath};

    use super::{Line, differs_words, is_own_writing, key_of, left_out_words, line, meaning, own_words};
    use crate::cli::DemoState;
    use crate::nav::{ItemTab, Place};
    use crate::testing::App;

    fn changes(count: u64, names: &[&str]) -> LocalChanges {
        let examples = names.iter().map(|name| RelPath::parse(name).expect("valid")).collect();
        LocalChanges { files: ChangeList { count, bytes: 10, examples }, leave_out: Vec::new(), updated_by: None }
    }

    /// The sample's ordinary day, on the page of the game that saved.
    async fn racers(cx: &mut TestAppContext) -> (App, CollectionId) {
        let app = App::start(cx, DemoState::Calm, Default::default(), 1120.0, 740.0).await;
        let library = app.backend.library().expect("library");
        let id = library.iter().find(|item| item.name == "Skyline Racers").expect("in the sample").id;
        app.go(cx, Place::Folder { id, tab: ItemTab::default() });
        (app, id)
    }

    const SAID: &str = "Skyline Racers saved its own files here while you played";

    fn patterns(app: &App, id: CollectionId) -> Vec<String> {
        app.backend.file_scope(id).expect("scope").patterns
    }

    #[gpui_kit::test]
    async fn they_are_left_out_with_one_click_and_back_with_another(cx: &mut TestAppContext) {
        let (app, id) = racers(cx).await;
        assert!(app.shows(cx, SAID));
        assert!(!app.shows(cx, "Keep as a new version"), "nothing has to be done");
        app.click(cx, "Leave them out");
        app.advance(cx, 2.0);
        assert_eq!(patterns(&app, id), ["saves/**"]);
        assert!(!app.shows(cx, SAID));
        let named = "Left out from now on The folder \u{201c}saves\u{201d}. No file was deleted.";
        assert!(app.shows(cx, named), "{:?}", app.labels(cx));
        assert_eq!(app.toasts(cx), 1, "nothing else is said about it");
        // Also from another page.
        app.go(cx, Place::Home);
        app.click(cx, "Undo");
        app.advance(cx, 2.0);
        assert!(patterns(&app, id).is_empty());
        app.go(cx, Place::Folder { id, tab: ItemTab::default() });
        assert!(app.shows(cx, SAID));
    }

    #[gpui_kit::test]
    async fn leaving_the_page_meanwhile_loses_neither_the_news_nor_the_way_back(cx: &mut TestAppContext) {
        let (app, id) = racers(cx).await;
        app.click(cx, "Leave them out");
        app.go(cx, Place::Home);
        app.advance(cx, 2.0);
        assert!(app.shows(cx, "Undo"));
        app.click(cx, "Undo");
        app.advance(cx, 2.0);
        assert!(patterns(&app, id).is_empty());
    }

    #[gpui_kit::test]
    async fn cancelled_it_is_as_before(cx: &mut TestAppContext) {
        let (app, id) = racers(cx).await;
        app.click(cx, "Leave them out");
        let job = app.backend.jobs().expect("jobs").into_iter().find(|job| job.collection == Some(id)).expect("runs");
        app.backend.cancel_job(job.id).expect("cancelled");
        app.advance(cx, 2.0);
        assert!(patterns(&app, id).is_empty());
        assert!(app.shows(cx, SAID) && !app.shows(cx, "Undo"));
    }

    #[gpui_kit::test]
    async fn a_closed_line_stays_closed(cx: &mut TestAppContext) {
        let (app, id) = racers(cx).await;
        app.click(cx, "Close this line");
        app.advance(cx, 0.5);
        assert!(!app.shows(cx, SAID));
        app.go(cx, Place::Home);
        app.go(cx, Place::Folder { id, tab: ItemTab::default() });
        assert!(!app.shows(cx, SAID));
        assert!(patterns(&app, id).is_empty(), "closing leaves nothing out");
    }

    #[gpui_kit::test]
    async fn nothing_is_said_about_an_update_of_a_launcher(cx: &mut TestAppContext) {
        let app = App::open(cx, 900.0).await;
        let library = app.backend.library().expect("library");
        let id = library.iter().find(|item| item.name == "Hollow Reach").expect("in the sample").id;
        app.go(cx, Place::Folder { id, tab: ItemTab::default() });
        assert!(
            !app.labels(cx).iter().any(|label| label.contains("its own files") || label.contains("from this version"))
        );
    }

    #[gpui_kit::test]
    async fn without_a_pattern_it_only_says_what_differs(cx: &mut TestAppContext) {
        let (app, id) = racers(cx).await;
        let mut data = app.backend.item(id).expect("detail");
        data.changes.as_mut().expect("changed").leave_out.clear();
        let shown = line(&data.item, &data, &[]);
        assert!(
            matches!(&shown, Some(Line::Differs { words, .. }) if words.starts_with("3 files differ")),
            "{shown:?}"
        );
        data.changes.as_mut().expect("changed").updated_by = Some("Steam".into());
        assert_eq!(line(&data.item, &data, &[]), None);
    }

    #[gpui_kit::test]
    async fn an_update_of_other_files_is_not_taken_for_the_programs_own(cx: &mut TestAppContext) {
        let (app, id) = racers(cx).await;
        let mut data = app.backend.item(id).expect("detail");
        assert!(is_own_writing(&data));
        // What no pattern covers comes first.
        let files = &mut data.changes.as_mut().expect("changed").files;
        files.examples.insert(0, RelPath::parse("racers.exe").expect("valid"));
        assert!(!is_own_writing(&data));
        assert!(matches!(line(&data.item, &data, &[]), Some(Line::Own { .. })), "they can still be left out");
    }

    #[test]
    fn only_a_game_is_played() {
        assert_eq!(own_words(Some("Steam")), "saved its own files here while you played");
        assert_eq!(own_words(None), "saves its own files in this folder");
    }

    #[test]
    fn what_differs_is_counted_and_some_of_it_named() {
        assert_eq!(differs_words(&changes(1, &["a.ini"])), "1 file differs from this version: a.ini");
        assert_eq!(
            differs_words(&changes(5, &["a.ini", "b/c.sav", "d"])),
            "5 files differ from this version: a.ini, b/c.sav and 3 more"
        );
        assert_eq!(differs_words(&changes(3, &[])), "3 files differ from this version");
    }

    #[test]
    fn patterns_are_said_in_plain_words() {
        assert_eq!(meaning("users/**"), "the folder “users”");
        assert_eq!(meaning("data/packs/dynamic_*"), "files in “data/packs” that begin with “dynamic_”");
        assert_eq!(meaning("save-*"), "files that begin with “save-”");
        assert_eq!(meaning("options.ini"), "“options.ini”");
        assert_eq!(
            left_out_words(&["users/**".into(), "options.ini".into()]),
            "The folder “users” and “options.ini”. No file was deleted."
        );
    }

    #[test]
    fn a_closed_line_comes_back_for_something_else() {
        let first = changes(2, &["a", "b"]);
        assert_eq!(key_of(&first), key_of(&first.clone()));
        assert_ne!(key_of(&first), key_of(&changes(2, &["a", "c"])));
        assert_ne!(key_of(&first), key_of(&changes(3, &["a", "b"])));
    }
}
