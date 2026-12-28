# udm-app

The desktop app. It knows the engine only as `udm_api::Backend`. `src/backend.rs`
chooses the implementation; today both a normal start and `--demo` use the
in-memory one in `src/demo/`, and the title bar says "Sample data".

## Starting

- `backend::create` returns `Result`. It runs in the background; a failure is
  shown by `shell::StartupScreen` with `udm_api::explain`'s words, except where
  those speak of folders or pages that are not there yet, *Try again* and *Save
  details…* (without the user's own folder names).
- `instance.rs`: one instance per data folder (`backend::data_folder`, which is
  `%APPDATA%\UDM`). A second start hands its file to the first, which comes to the
  front, and ends. It ends only when the first has confirmed; otherwise it says
  after a few seconds that UDM is already running. `--demo` and `--background`
  starts are independent of it. The mutex and pipe are for the same user only,
  and a message is opened only if it names an existing folder or one of our
  files; anything else is answered with what the app can open.
- A file from the command line, dropped on the window or handed over all go
  through `Shell::open_path`, which only opens the dialog that previews it. If a
  dialog with something to fill in is open (`Dialog::is_form`), it asks first.

## Where things are, and who changes them

| Path | What | Changed by |
| --- | --- | --- |
| `pages/`, `dialogs/`, `flows/` | One module per screen | whoever builds that screen, only its own files |
| `pages/actions.rs` | `NextStep`: the one thing to do next with a folder, in the same words in the library, its header and its Overview | |
| `pages/retention.rs` | The words for "Keep previous versions" | |
| `ui/` | Shared components; `--page gallery` shows all of them | everyone may add, nobody changes what others use |
| `nav.rs`, `dialogs/mod.rs`, `pages/mod.rs`, `shell/` | `Page`, `Dialog`, routing, title bar, sidebar, drop, toasts | nobody has to: every screen is registered |
| `store/` | Library, shared items, interrupted updates, jobs, settings | |
| `app.rs`, `backend.rs`, `instance.rs` | Starting; see above | |
| `theme.rs` | Design tokens; the only file with literal colours | |
| `demo/` | The sample backend | |

`pages/library/` is the example to copy: `model.rs` decides, `rows.rs` draws,
`mod.rs` holds the state.

## Fill in a screen

Constructors are fixed, so nobody else's file has to change.

**An item tab** (`pages/item/*`) gets the item's id and `detail`, the
`Entity<Loaded<Arc<ItemDetail>>>` that all tabs share. It loads and reloads by
itself; clone the `Arc`, never the detail:

```rust
match self.detail.read(cx).value() {
    Loadable::Loading => SkeletonRows::new(3).into_any_element(),
    Loadable::Failed(failure) => ErrorNotice::new("versions-error", failure.clone())
        .on_retry({
            let detail = self.detail.clone();
            move |_, cx| detail.update(cx, |detail, cx| detail.reload(cx))
        })
        .into_any_element(),
    Loadable::Ready(detail) => self.list(detail, cx).into_any_element(),
}
```

**Tabs and settings sections** are drawn inside a scrolling page, so return
content only: `Section`s with 32 px between them. They are made when first shown
and then kept.

**A whole page** returns `ui::page_body(id, &self.scroll, content)` and starts
with a `PageHeader`. Keep the `ScrollHandle` in the view: that is what brings the
scroll position back.

**A long list** must be virtualised: `v_virtual_list` as in `pages/library/` for
rows of known height, `gpui_kit::list` or `ui::long_page` for others. To bring
a line that has just opened into view, lay `ui::reveal_line` over it; in a
`page_body` use `ui::reveal_by`.

**A dialog** implements `dialogs::DialogView`:

- `render` is the body, in a `ui::dialog_body`. A question or titled part of it is
  a `ui::dialog_part`, supporting text a `ui::hint`. The dialog scrolls it if it
  is too high and fades its lower edge while there is more.
- `footer` returns the button row, usually
  `ui::dialog_footer(back, [close_button("Cancel"), primary])`. With
  `ui::answer_footer(failure, reason, buttons, cx)` it also shows why the main
  button cannot be pressed yet, as a phrase without a full stop, and above the
  buttons what went wrong. There is no other close button, so always offer a way
  out. Handlers go through `cx.listener`.
- `initial_focus` names what has the focus at first. With a form it is the first
  field (`PathField::focus_handle`, `InputState::focus_handle`). Without one, name
  the primary button (`Button::track_focus`), or Cancel if it destroys something.
- `confirm` runs when Enter is pressed outside a button, e.g. in a field. Do the
  primary action unless it is not possible yet or destroys something.
- `width` in design pixels; 480 by default, more for a preview.

Several steps are one dialog with `ui::Steps` on top, not several dialogs. A
dialog that shows a job until it ends holds a `flows::run::JobRun`; its
`leave_label` names the button that closes the dialog.

## Go somewhere

```rust
nav::open_dialog(Dialog::Preview(source), window, cx);              // replaces any open dialog
nav::go(Page::Item { id, tab: ItemTab::Versions }, window, cx);     // closes any open dialog
window.close_dialog(cx);                                            // component::WindowExt
ui::confirm(ConfirmSpec { title, message, action, destructive }, window, cx, |window, cx| { .. });
```

Change a tab with `nav::go` too; the open page switches without a new entry to go
back to. `ui::confirm` replaces the dialog it is called from: inside a dialog,
ask in a step of that dialog instead.

A new `Dialog` needs a variant in `nav.rs`, an arm in `dialogs::open` and a name
in `shell/start.rs`.

## Call the backend

Never on the UI thread. Pick by what you need:

| Need | Use |
| --- | --- |
| Library, shared items, interrupted updates, jobs, settings | `app::store(cx).read(cx)`, and `cx.subscribe` to `StoreEvent` |
| Other data that a page shows | `store::Loaded::new(cx, load, depends_on)`, then `cx.observe` it |
| An answer for this view, e.g. checking a path while typing | `store::run` / `store::run_in`; keep the task in a field: a newer one replaces it and drops the late answer |
| A button that does something | `store::perform(window, cx, Some("Renamed"), work)` |
| A button that starts something and goes on with the result | `store::perform_then(window, cx, work, \|value, window, cx\| ..)` |
| Settings | `store.update(cx, \|store, cx\| store.change_settings(\|s\| s.theme = .., cx))` |

```rust
let friends = Loaded::new(cx, |backend| backend.friends(), |event| matches!(event, StoreEvent::Sharing));
let _observe = cx.observe(&friends, |_, _, cx| cx.notify());
```

`perform` and `perform_then` show failures themselves. Work that the engine
reports as a job needs no confirmation text: the shell says when it has finished.

**Jobs.** Calls that return a `JobId` go on in the background.

- A flow that waits for the result keeps a `store::JobWatch`. It tells progress
  and new states, never the same state twice, and always the last one, also if
  the job was already over. While it lives, the shell shows no toast for that job.

  ```rust
  store::perform_then(window, cx, move |b| b.preview_update(source), move |job, window, cx| ..);
  // in the view:
  self.watch = Some(JobWatch::new(job, window, cx, |this, job, window, cx| match &job.state {
      JobState::Completed(JobOutcome::Preview(preview)) => this.show(preview, cx),
      JobState::Failed(failure) => this.fail(failure.clone(), cx),
      _ => cx.notify(),
  }));
  ```

- What cancelling means differs: say it with `ui::cancelled_words`.
- Show a job with `ui::JobRow`, an entity. Make it once and keep it. It follows
  its job by itself, so do not notify your page for `StoreEvent::Job`: a tick then
  draws the card and what is around it, but asks nothing new of your page.
- A bar shows `LiveProgress::overall`, which never goes back, and the phase in
  words. `Progress` itself is per phase: show its amounts only with
  `ui::phase_amounts`.
- The store follows `JobsRemoved`, so nothing needs a reload after
  `dismiss_job`, `retry_job` or `clear_finished_jobs`.

## Show errors

- Next to their cause, with a way on: `ui::ErrorNotice::new(id, failure).on_retry(..)`.
- In a form: `ui::FormField::error(..)`.
- After an action: `store::perform` does it; otherwise `ui::toast_failure`.

A `Failure` comes in plain words from the helpers above (`udm_api::explain`). Do
not write your own wording for engine errors. Something worth knowing that is not
a failure is a `ui::Notice`.

## Conventions

- Moments are shown in local time: `ui::local_day`, `ui::day_label`,
  `ui::time_at(at, ui::local_offset_seconds)`. Calendar dates of versions are
  dates already and are not shifted.
- Lengths with `theme::dp(pixels)`, so that they follow the text size; text with
  the `theme::TextRole` methods; colours from `theme::tokens(cx)`. A row under the
  pointer has `tokens.row_hover()`.
- The room there is: `theme::window_size(window)`, in the same design pixels.
- One `ui::main_button` per page or dialog, 36 px. Other buttons have the default
  32 px. Icon-only ones have an `accessibility_label` and a `tooltip`. Where a
  label repeats in a list, add the subject to its `accessibility_label`.
- Fields: `ui::text_input(&state, "Name", cx)`, `ui::PathField`, in a
  `ui::FormField`. Menus: `ui::menu_item`. Settings: `ui::SettingRow`.
- Lists are one surface with lines between rows (`ui::rows`), not many cards.
- What is on the disk: `ui::DataBar`. `Segment::Kept` is for earlier versions and
  has its own token, `bar_kept`.
- A folder's tile is `IconTile::item` or `IconTile::of`: a single file gets a file
  glyph. People and groups in a sentence: `pages::friends::audience_names`; what
  somebody offers: `offer_line`.
- News with somewhere to go: `ui::toast_news`, which has a *View* button.
- Versions with `VersionTitle` and `VersionArrow`; never compare dates or sizes
  to call something newer: only `Relationship` says so.
- `ElementId`s come from domain ids.
- Icons: `gpui_kit::assets::IconName`, the whole Lucide set.
- In tests do not `use super::*` from a module that imports `gpui_kit::*`: its
  `test` macro shadows Rust's.

## Look at it

```sh
export CARGO_TARGET_DIR=$PWD/target/debug-ui CARGO_BUILD_JOBS=4
cargo build -p udm-app --features driver
powershell -NoProfile -File tools/screenshot.ps1 -Exe "$PWD/target/debug-ui/debug/udm.exe" \
  -Out "$PWD/target/shots/x.png" -ArgLine "--demo --page item --item 0 --tab versions --theme dark" \
  -Do "click label:Versions; wait 200; key tab; find role:button"
```

`-Do` operates the app before the picture is taken: `click`, `key`, `type`,
`scroll 600 500 0 -400`, `move`, `drag`, `wait`, `resize`, and `find`, which lists
roles, names, sizes and the focus. It needs the `driver` feature; without `-Do`
an ordinary build will do. The window opens without taking the focus. Choose the
theme with `--theme`: the driver's own `appearance` command loads the component
library's colours instead of ours.

| Flag | Values |
| --- | --- |
| `--page` | `library`, `item`, `friends`, `transfers`, `settings`, `gallery` |
| `--item` | 0 Project Meridian (versions, add-ons), 1 changed here, 2 very large, 3 single file, 4 long name, 5 missing, 6 interrupted, 7 preparing, 8 ready, 9 being updated |
| `--tab` | item tab or settings section; with an item dialog, part of a version's name |
| `--dialog` | see `--help` |
| `--theme`, `--text-scale`, `--size` | `light`/`dark`, `large`/`larger`, `860x560` |
| `--demo-state` | `empty`, `loading`, `error` (reading and every action fail), `unopened` (the data cannot be opened the first time) |

What the sample world offers:

- Versions of Project Meridian: `V1.4.2` clean, but switches an add-on off;
  `December Update` conflicts; `Experimental` data not available; `V1.3.9` a
  disputed date and too little space; `V1.4.0` going back; `V1.4.1` nothing to do.
- Add-ons there: two that overlap, `Old HUD` no longer fits, `Unlocker` touches
  protected files. Profiles: `HD textures` (active), `Photo mode`.
- Invitations: `udm-invite:friend`, `udm-invite:group`, `udm-invite:expired`;
  anything else is not an invitation.
- `.udmpatch` files of any name lead to `V1.4.2`. On a folder that is not in the
  library they work too.
- After some 40 seconds of work a followed friend offers something new.
- `--item 3` (the single file): damaged although not marked as changed, and its
  first preview is blocked by another program.
- A version that was not kept is offered again only by who has it; otherwise its
  preview says that data is missing.
- Sharing Brand Design Kit fails halfway, once. An invitation starting
  `udm-invite:lost` fails after a few seconds.
- Paths: a name containing `missing` or `nowhere` is not there; `new` or `empty`
  is an empty folder. A patch with `unsigned` in its name has no publisher, one
  with `stranger` a publisher without a name.
- Importing: a folder whose name contains `unchanged` has no difference; an
  add-on file must end in `.udmaddon`.
- `V1.3.9` fits on the drive only if previous files are not kept.

## Test it

Tests drive the real shell over `DemoBackend::manual`, where time passes only
through `advance(seconds)`. `src/testing.rs` has the one `App` all of them use:
`go`, `dialog`, `press`, `input`, `click` by accessible name, `shows`,
`is_disabled`. An element is found if it is a component or calls
`.test_support()`. Toasts slide in by the test's own clock, so advance that too.
`cargo test -p udm-app -- --ignored frame_times --nocapture` prints how long a
frame takes with 5,000 folders; add `--release` for real numbers.
