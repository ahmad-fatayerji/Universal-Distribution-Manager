//! What a program writes into its own folder: one quiet line below the folder.
//! Where UDM can say which files those are, they can be left out with one click and
//! taken back with another; otherwise the line only says what differs. Nothing is
//! said about what a launcher changed by updating the program.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, ItemStatus, JobOutcome, JobState, LibraryItem, LocalChanges, format};

use super::pieces::LINE_BELOW;
use super::{Below, ItemPage, Surface};
use crate::flows::parts::join_names;
use crate::store::{JobWatch, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::room::Room;
use crate::ui::{IconButton, quiet_button, toast_failure, toast_undo};

/// Paths named in the line, and in the tooltip that has more of them.
const NAMED: usize = 2;
const LISTED: usize = 12;

/// Whether what differs is what the program writes for itself, as far as UDM can
/// tell. The folder is then as usual, and the line below it says the rest.
pub(super) fn is_own_writing(data: &ItemDetail) -> bool {
    data.changes.as_ref().is_some_and(|changes| changes.updated_by.is_none() && !changes.leave_out.is_empty())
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
    let mut hasher = DefaultHasher::new();
    (changes.files.count, changes.files.bytes, &changes.leave_out).hash(&mut hasher);
    for path in &changes.files.examples {
        path.as_str().hash(&mut hasher);
    }
    hasher.finish()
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

/// What a pattern means: "the folder saves", "files in data that begin with
/// dynamic_" or a file's own name.
fn meaning(pattern: &str) -> String {
    if let Some(folder) = pattern.strip_suffix("/**") {
        return format!("the folder {folder}");
    }
    if let Some(start) = pattern.strip_suffix('*') {
        return match start.rsplit_once('/') {
            Some((folder, start)) => format!("files in {folder} that begin with {start}"),
            None => format!("files that begin with {start}"),
        };
    }
    pattern.to_owned()
}

/// What the toast says after leaving out.
fn left_out_words(patterns: &[String]) -> String {
    let names: Vec<String> = patterns.iter().map(|pattern| meaning(pattern)).collect();
    format!("UDM no longer looks at {} or changes them.", join_names(&names))
}

/// Jobs that this page watches, so that no toast says something else about them.
#[derive(Default)]
struct Watched(Vec<JobWatch>);

impl Global for Watched {}

/// Changes what is left out. `adding` names the patterns that are new, which is
/// told with *Undo* once it is done.
fn leave_out(
    id: CollectionId,
    patterns: Vec<String>,
    adding: Vec<String>,
    window: &mut Window,
    cx: &mut Context<ItemPage>,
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
        move |_, result, window, cx| match result {
            Ok((job, undo)) => {
                let watch = JobWatch::new(job, window, cx, move |_, job, window, cx| match &job.state {
                    JobState::Completed(JobOutcome::Scanned { .. }) => {
                        let Some((said, before)) = undo.clone() else { return };
                        let page = cx.weak_entity();
                        toast_undo(window, cx, "Left out from now on".into(), said.into(), move |window, cx| {
                            let before = before.clone();
                            let _ = page.update(cx, |_, cx| leave_out(id, before, Vec::new(), window, cx));
                        });
                    }
                    JobState::Failed(failure) => toast_failure(window, cx, failure),
                    _ => {}
                });
                let watched = cx.default_global::<Watched>();
                // The one before has said what it had to say.
                watched.0.clear();
                watched.0.push(watch);
            }
            Err(failure) => toast_failure(window, cx, &failure),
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
            let rest = match item.origin {
                Some(_) => "saved its own files here while you played",
                None => "saves its own files in this folder",
            };
            let said = format!("{name} {rest}");
            // The name is shortened, never what is said about it.
            let text = div()
                .id("own-files")
                .role(Role::Label)
                .aria_label(said)
                .min_w_0()
                .flex()
                .gap(dp(4.0))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_none().child(rest))
                .test_support();
            let leave = quiet_button("leave-out", None, "Leave them out", cx)
                .flex_none()
                .on_click(cx.listener(move |_, _, window, cx| leave_out(id, Vec::new(), patterns.clone(), window, cx)));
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

    use super::{Line, differs_words, key_of, left_out_words, line, meaning};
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
        assert!(app.labels(cx).iter().any(|label| label.contains("the folder saves")), "what is left out is named");
        app.click(cx, "Undo");
        app.advance(cx, 2.0);
        assert!(patterns(&app, id).is_empty());
        assert!(app.shows(cx, SAID));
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
        assert_eq!(meaning("users/**"), "the folder users");
        assert_eq!(meaning("data/packs/dynamic_*"), "files in data/packs that begin with dynamic_");
        assert_eq!(meaning("save-*"), "files that begin with save-");
        assert_eq!(meaning("options.ini"), "options.ini");
        assert_eq!(
            left_out_words(&["users/**".into(), "options.ini".into()]),
            "UDM no longer looks at the folder users and options.ini or changes them."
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
