# udm-app

The desktop app. It knows the engine only as `udm_api::Backend`. `src/backend.rs`
chooses the implementation: a normal start opens `udm_engine::Engine`; `--demo`
uses the in-memory one in `src/demo/`, touches nothing, and the title bar says
"Sample data".

## Starting

- `backend::create` returns `Result`. It runs in the background; a failure is
  shown by `shell::StartupScreen` with `udm_api::explain`'s words, except where
  those speak of folders or pages that are not there yet, *Try again* and *Save
  details…* (without the user's own folder names). A damaged database, no
  permission and another program that holds the data end there.
- The data is in `%APPDATA%\UDM` with the cache in `%LOCALAPPDATA%\UDM`.
  `--data <folder>` keeps everything in that folder instead, cache included.
- `instance.rs`: one instance per data folder (`backend::data_folder`). A second
  start hands its file to the first, which comes to the front, and ends. It ends
  only when the first has confirmed; otherwise it says after a few seconds that
  UDM is already running. A `--background` start without a file leaves the running
  one alone and ends. `--demo` starts are independent of it. The mutex and pipe are
  for the same user only, and a message is opened only if it names an existing
  folder or one of our files; anything else is answered with what the app can open.
- Files and folders from the command line, a drop or another start all go
  through `Shell::open_paths` and `nav::arrival`, which only ever show them: a
  patch opens *Apply a patch*, an add-on or folder its dialog, a version file
  *Create a patch*, two folders at once a patch between them. While a dialog is open
  that would lose something (`DialogView::holds_work`), a toast asks first.
- The order of the folders is kept in `window.txt` in the data folder
  (`shell/session.rs`), read as untrusted input. The app starts at Home. `--demo`
  and tests keep nothing. Where patches are saved is `Settings::patch_folder`.
- `system.rs` reads the Windows accent colour (used only if *Like Windows* is
  the chosen accent) and animation setting. Changes are
  taken over when Windows tells of a new accent and whenever the window becomes the
  active one. `build.rs` puts `assets/udm.ico` into the program;
  `assets/logo.svg` is the drawing behind it.

## Start and end

- Once the window is there, the updater is told that this version started
  (`app_update::confirm_started`); what it did instead is said, or the previous
  version is restored.
- `desktop/behaviour.rs` decides whether closing goes to the tray or quits, what
  minimising does and whether a start shows a window. `desktop/` has the tray
  icon (`windows_tray.rs`), the *Start with Windows* entry (`autostart.rs`) and
  hiding the window, behind interfaces with stand-ins; `shell/tray.rs` is what
  the window does with them. Tests and `--demo` never write the entry.
- Quitting asks first if work would be lost (`shell/closing.rs` says what happens
  to each kind), then closes the engine off the UI thread and only then the
  window. A staged app update is handed to the updater after the engine has
  closed and the app has ended.
- `--background` starts in the tray; `--no-focus` opens the window without taking
  the focus. A debug build with `--features driver` has a tray that is only
  remembered when `UDM_TRAY=stand-in`, and takes `UDM_ACCENT`, seven colours as
  Windows keeps them, in the place of its accent: for pictures on the desktop
  that is never shown.
- When Windows shuts down or logs off, gpui runs its quit callbacks and ends the
  process; `app.rs` closes the engine there, at once, and meanwhile asks Windows to
  wait (`system::hold_shutdown`), which it does only for a window that is not in
  the tray. A panic is written to the log.

## The window

A title bar without tabs (`shell/title_bar.rs`), one page at a time, one dialog
over a scrim, toasts at the lower edge. There is no sidebar, no side panel and no
status bar.

`shell/pages.rs` keeps the page shown, the way back (32 places) and the views (16
at most), so that a page is found as it was left and its work goes on unseen.
There is one view per folder, one create page per folder and one for folders
outside UDM, one offer page per folder, and one each of apply and activity. Going Home forgets the
way. `Alt+Left`, the arrow, the fourth mouse button and `Escape` go
back; `Escape` only if nothing nearer to the focus takes it, so listen for it
with `on_key_down` and `stop_propagation`, never with a key binding.

The pages stand on the folder (`ui/folder`, `ui/seam.rs`, `ui/page.rs`) as
`docs/design/MASTER.md` draws them. There is no page of friends: whom a folder goes to
is on the offer page, and who one knows in the section *Friends* of the settings.

While files are dragged over the window it says that they can be dropped anywhere.
Pages that have places of their own to drop on (`View::takes_drops`: the two patch
pages) are not covered by that hint. What lands there beside a `DropZone`
still reaches the window and may lead elsewhere, so handle `on_drop`
with `cx.stop_propagation()` on the root of such a page if that is not wanted.

## Where things are

| Path | What |
| --- | --- |
| `pages/home/` | Home: a row for each folder (`model.rs` decides, `rows.rs` and `mod.rs` draw) |
| `pages/new_patch/` | *Create a patch*: `mod.rs` keeps the two sides and follows the work, `view.rs` draws, `picker.rs` chooses a version, `options.rs` speed, name and notes |
| `pages/apply_patch/` | *Apply a patch*: the folder at the left, the patch at the right |
| `pages/offer/` | "Who gets it?": friends, groups and *Someone new* (`people.rs`, `invite.rs`), and a file for whoever is offline (`file.rs`) |
| `pages/friend_lines.rs` | The one line about friends that stands on Home and beside *Offer…*, by what became of an offer |
| `flows/change/` | What a version, add-on, restore or patch change would do, then doing it. Home, the folder page and *Apply a patch* compare with `Asked` and show `Dialog::Decide` only if there is something to decide; `Dialog::Preview` is the same in one dialog |
| `flows/on_page.rs` | The seam, the words and the buttons of a job that a page shows itself |
| `pages/item/` | A folder's page: the tab's commands and its menu (`header.rs`; `keep.rs`: what is kept, and the safety copy with its questions and its words), the folder of *Versions* (`pieces.rs`: which situation speaks; `pieces/work.rs`: getting, going back and switching on the page; `pieces/launcher.rs`: after a launcher says that it has updated the folder), the other versions below it (`versions/`), the quiet line about what a program writes into its folder (`own_files.rs`), and `not_here/` for a folder that somebody offers and that is not on this PC. *Add-ons* (`profiles/`) and *Files* (`files.rs`) give the page a `Part` through `part(room, window, cx)`: what stands in the folder, and its foot |
| `pages/activity/` | Activity: what is going on and what was done, as the rows of one folder |
| `flows/add_folder.rs` | Every way to add a folder, also offered folders, which lead to their page, and *Paste invitation* |
| `dialogs/accept_invitation.rs`, `dialogs/invite.rs`, `dialogs/group.rs` | Invitations, which are pasted and copied and never shown, and groups |
| `dialogs/private_files.rs` | What the offer page asks before the first time that anybody can get a folder with files that look private |
| `dialogs/profile.rs` | The name of a new, renamed or copied profile |
| `dialogs/settings/` | The settings, a popup over any page, one module per section (*Friends* only while sharing is on; `kept.rs` are rows of General); `rows.rs` has its layout |
| `dialogs/`, `flows/` | One module per dialog |
| `pages/actions.rs` | Keeping changed files as a version, and finding a moved folder |
| `ui/room.rs` | The measures of every page, from the window: margins, text line, tiles, rows |
| `ui/folder.rs`, `ui/folder/geometry.rs` | The folder: one drawn shape with its tab, whole or cut in two |
| `ui/folder/travel.rs` | How it gets from one page to the next, and out of a row of Home and back |
| `ui/folder/lines.rs` | What two pieces say, laid out so that both share their lines |
| `ui/seam.rs` | The seam of a cut folder and the small one in a row |
| `ui/person.rs` | The disc of a person or group, several of them, and a line with one |
| `ui/page.rs` | `PageFrame` (tab, folder, what is below) and `Foot` |
| `ui/` | The other shared pieces. Nothing is kept there that no screen uses |
| `nav.rs`, `shell/`, `app.rs`, `instance.rs` | Routing, the window, starting. `shell/news.rs` tells of what friends offer: a toast, or a notification of Windows while the window is away |
| `flows/people.rs`, `flows/people/`, `flows/invitation.rs` | The "…" of a friend or group with its questions, the words for them, which folders they can get, and making an invitation, wherever they are needed |
| `store/` | Library, shared items, interrupted updates, jobs, settings; `people.rs` friends, groups, offers and invitations |
| `theme.rs`, `motion.rs`, `system.rs` | Tokens (the only literal colours), motion, what Windows says |
| `backend.rs`, `demo/` | Opening the engine and ending it; the sample backend |

**New patch** suggests the second side when the first is a version of a library
folder: `complete` in `pages/new_patch/mod.rs`, with `pages::item::version_before`,
which answers only when it is certain which version came before.

**Friends stay out of the way.** What is about them shows only while
`AppStore::is_social()` is true: sharing is on, and there is a friend, a group or an
open invitation. `store.people()` has all of them; `store.people_state()` also tells
whether they are still being read or could not be, for a page that would otherwise say
that there is nobody. How an offer ended is news on Home until its folder was opened:
`store.seen()`, which `window.txt` keeps.

## Fill in a screen

| Place | Constructor |
| --- | --- |
| New patch | `NewPatchPage::new(sides: PatchSides, window, cx)` |
| Apply a patch | `ApplyPatchPage::new(file: Option<PathBuf>, folder: Option<PathBuf>, window, cx)` |
| Offer to a friend | `OfferPage::new(item, build, to: Option<OfferTo>, window, cx)` |
| A folder | `ItemPage::new(id, tab: ItemTab, window, cx)` and `show(tab, window, cx)`; also for one that is only offered |
| Activity | `ActivityPage::new(window, cx)` |

**A page on the folder** is an `ui::page::PageFrame`: it is given the title and a
closure that fills the `FolderSurface` for a `Room`, and optionally a switcher,
commands, a list below and a `Foot`.

- `.making()` is for the create page, `.tall()` for the offer and apply pages. The
  `Room` that the closure gets has the measures of that kind; for what stands
  below the folder ask `Room::of(window)`. Never use numbers of your own.
- A `Piece` has its content, `.tile(glyph)` beside it, and `.button(name, act)` if
  all of it is one. A control that lies on such a piece goes through
  `ui::folder::own_click`.
- `Piece::lines(Lines::new(label, name).date(..).note(..).action([..]))` says what a
  version is. If both pieces have `Lines`, label stands beside label and button beside
  button. `Piece::filling` is for a list that scrolls in its piece, `.hollow(true)`
  for a folder that is not there yet. Words in a piece that are not a button go
  through `ui::folder::lines::said`: GPUI tells a screen reader only of what has a role.
- `FolderSurface::apart(true)` is for a version that is on another PC, `.pose(OFFER)`
  the seam of the offer page. Its pieces are about one person at a time: name them
  with `.about(key)`, so that the seam of the next one begins anew.
- The seam takes a `SeamState`; give it the job's progress and it moves smoothly by
  itself, and costs nothing while nothing changes. The thread only ever means bytes,
  and `Waiting`, which breathes, only that a person is waited for. Work that cannot
  say how much there is to do is `Rest`, or `SmallSeam::new(id, None, name)`.
- A person is `ui::person::Disc::of(&peer, &people)`, never without a name or a
  sentence beside it; `person_label` and `person_line` have both.
- The folder glides from the page before by itself, and its content fades in. Name
  what a page shows one after the other in it with `FolderSurface::part`, and that
  fades in as well. Do not animate the opacity of a cached view: it is not redrawn.
- `Foot::main(label, off, act, cx)` is the main button. Hand the page's own focus
  handle to `PageFrame::focus`, focus it when the page opens, and `Enter` presses
  that button. What `Enter` must not do because files could be lost is a
  `Foot::button`.
- `.below(content, height)` is what stands below the folder and how high it would like
  to be: the folder gives way down to its least height, then the content scrolls.
- If what a page shows can change, tell it with `nav::page_shows`: the key it is
  kept under and the way back follow.

**Another page** fills the region it is given and scrolls itself.
A long list must be virtualised: `uniform_list` as in `pages/home/`,
`gpui_kit::list` as in `pages/item/versions/`, or `v_virtual_list`. With `gpui_kit::list`
call `ui::assume_heights` after every change of its lines or width, or a fast
scroll stops far from the end.

**A list** is one tab stop with a cursor of its own, moved with `SelectNext`,
`SelectPrevious` and `OpenSelected` in the key context `List`, as Home's rows
do; a folder's versions, with an action and details in each row, have their own in
`pages/item/versions/row.rs`. What shows only on hover must also show while the
focus is on it, not only while it is on its row.

**Add a page:** a variant of `nav::Place`, its `Key` and `View` in
`shell/pages.rs`, its title in `Shell::label`, and a `--page` name in `cli.rs` and
`shell/start.rs`.

**Add a dialog:** a variant of `nav::Dialog`, an arm in `dialogs::open`, a name in `shell/start.rs`. The view
implements `dialogs::DialogView`:

- `render` is the body, in a `ui::dialog_body`; titled parts are
  `ui::dialog_part`, supporting text `ui::hint`. The dialog scrolls it.
- `footer` returns the button row, usually
  `ui::dialog_footer(back, [close_button("Cancel"), primary])`;
  `ui::answer_footer(failure, reason, buttons, cx)` also says why the main button
  cannot be pressed yet. A dialog with nothing to answer sets
  `const HAS_FOOTER: bool = false` and gets an X in its title row instead. One that
  has nothing to answer in some of its steps only, says so with `has_footer(&self)`.
- `initial_focus` names what has the focus at first: the first field, else the
  primary button, or Cancel if it destroys something.
- `confirm` runs when Enter is pressed outside a button. It only does so in a
  dialog, not on a page.
- `holds_work` says whether something typed or a running job would be lost with it.
  Then a click beside it does not close it, and a file from outside asks first.
- `width` in design pixels: 460 for questions, which is the default, 560 for forms
  and lists. `const FILLS: bool = true` gives the view the whole dialog up to its
  edges; it then draws its title and `close_cross()` itself.

A dialog that shows a job until it ends holds a `flows::run::JobRun` and puts its
`controls()` beside its own way out (`leave_label()`: *Hide*, *Done* or *Close*). To choose one thing from a
list there is `flows::choose::ChoiceList`, which searches, scrolls and has no frame.
The system's file dialogs are asked with `flows::pick::pick`.

When the last button of a page that had the focus is gone or off, focus the page
itself, or no shortcut works: the pages on the folder keep a handle for that.

## Go somewhere

```rust
nav::new_patch(PatchSides { from, to }, window, cx);          // either side, or neither
nav::apply_patch(Some(file), window, cx);
nav::finish(place, window, cx);                               // from a page that has done what it was for
nav::hand_over(asked, id, window, cx);                        // the page of the folder goes on with a comparison
nav::open_folder(id, window, cx);                             // its page as it was left
nav::switch_folder(id, window, cx);                           // the same page for another folder
nav::go(Place::Folder { id, tab: ItemTab::Versions }, window, cx);
nav::back(window, cx);
nav::open_dialog(Dialog::Preview(source), window, cx);        // replaces any open dialog
nav::go(Place::Offer { item, build, to }, window, cx);         // whom: `OfferTo`, or left to the page
nav::open_settings(SettingsSection::Storage, window, cx);     // over the page, which stays
nav::page_shows(cx.entity_id(), Place::ApplyPatch { file, folder }, window, cx); // your own page, once it shows something else
nav::report("Renamed", window, cx);                           // a toast
nav::report_with("Ada is your friend now", "V1.4.1 is offered to Ada", window, cx); // with a second, muted line
ui::confirm(ConfirmSpec { title, message, action, destructive }, window, cx, |window, cx| { .. });
```

`ui::confirm` replaces the dialog it is called from: inside a dialog, ask in a
step of that dialog instead. The settings are the exception: they come back after
a question, and after a dialog opened from them.

## Call the backend

Never on the UI thread. Pick by what you need:

| Need | Use |
| --- | --- |
| Library, shared items, interrupted updates, jobs, settings | `app::store(cx).read(cx)`, and `cx.subscribe` to `StoreEvent` |
| Friends, groups, offers in both directions, open invitations | `store.people()`, and `StoreEvent::People`, which also tells how far somebody is |
| Other data that a page shows | `store::Loaded::new(cx, load, depends_on)`, then `cx.observe` it |
| An answer for this view, e.g. checking a path while typing | `store::run` / `store::run_in`; keep the task in a field: a newer one replaces it and drops the late answer |
| A button that does something | `store::perform(window, cx, Some("Renamed"), work)`, which says it in a toast |
| A button that starts something and goes on with the result | `store::perform_then(window, cx, work, \|value, window, cx\| ..)` |
| Settings | `store.update(cx, \|store, cx\| store.change_settings(\|s\| s.theme = .., cx))` |

```rust
let friends = Loaded::new(cx, |backend| backend.friends(), |event| matches!(event, StoreEvent::Sharing));
let _observe = cx.observe(&friends, |_, _, cx| cx.notify());
```

`perform` and `perform_then` show failures themselves. Work that the engine
reports as a job needs no confirmation text: a toast says how it ended if no page
on screen shows it.

**Jobs.** Calls that return a `JobId` go on in the background.

- A flow that waits for the result keeps a `store::JobWatch`. It tells progress
  and new states, never the same state twice, and always the last one, also if
  the job was already over. While it lives, the shell shows no toast for that job,
  unless its page is not the one shown (`View::job` in `shell/pages.rs`).

  ```rust
  store::perform_then(window, cx, move |b| b.preview_update(source), move |job, window, cx| ..);
  // in the view:
  self.watch = Some(JobWatch::new(job, window, cx, |this, job, window, cx| match &job.state {
      JobState::Completed(JobOutcome::Preview(preview)) => this.show(preview, cx),
      JobState::Failed(failure) => this.fail(failure.clone(), cx),
      _ => cx.notify(),
  }));
  ```

- What cancelling means differs: say it with `ui::cancelled_words`. The words of a job
  are in `ui/job.rs`, and nowhere else: `job_title`, `step_label`, `done_line`, `time_left`.
- Show a job until it ends with `flows::run::JobRun`, an entity. Make it once and
  keep it: it follows its job by itself. The *Activity* page draws its own lines.
- A bar shows `LiveProgress::overall`, which never goes back, and the phase in
  words. `Progress` itself is per phase: show its amounts only with
  `ui::phase_amounts`.
- The store follows `JobsRemoved`, so nothing needs a reload after
  `dismiss_job`, `retry_job` or `clear_finished_jobs`.

## Show errors

- Next to their cause, with a way on: `ui::ErrorNotice::new(id, failure).on_retry(..)`.
- In a form: `ui::FormField::error(..)`.
- After an action: `store::perform` does it; otherwise `ui::toast_failure`.
- A job that failed is a line at Home's lower edge, which leads to *Activity*.
  The technical text alone, folded away: `ui::FailureDetails`.

A `Failure` comes in plain words from the helpers above (`udm_api::explain`). Do
not write your own wording for engine errors. Where you show one without these
helpers, take the advice from `ui::advice`: for something that UDM refuses, it is
the engine's reason and not only the general sentence. Something worth knowing that is not
a failure is a `ui::Notice`.

## Conventions

- `docs/design/MASTER.md` is binding, above all "The rules against clutter".
  `progress_line` (`ui/job.rs`) has its words for running work.
- Moments are shown in local time: `ui::local_day`, `ui::day_label`,
  `ui::time_at(at, ui::local_offset_seconds)`. Calendar dates of versions are
  not shifted.
- Lengths with `theme::dp(pixels)`, so that they follow the text size; radii with
  `px`; text with the `theme::TextRole` methods; colours from `theme::tokens(cx)`.
  The room there is: `ui::room::Room::of(window)`, in design pixels.
- Buttons: `ui::{neutral_button, main_button, quiet_button, dropdown}`, and `ui::big`
  for the one of a page. Where a `Button` is made by hand its text is `.caption(..)`
  (`ui::ButtonExt`), not `.label(..)`, which has another size. Off is
  `.off(disabled, &tokens(cx))`, for the main button `.main_off(..)`, never
  `.disabled(..)`, which turns it muddy.
  Icon-only: `ui::IconButton`, which needs a name. Where a label repeats in a
  list, add the subject to its name.
- Also: `ui::link`, `Disclosure`, `Notice` (callout), `dot`, `key_hint`,
  `Tile`, `surface`, `ui::menu` (`commands` for a "…", `name_menu` for a
  name that can be changed), `neutral_button`,
  `Toggle`, `DropZone`, `text_input`, `text_area`,
  `FormField` (its fields are 40 high; `date_field`, `answer_option`),
  `seam::SmallSeam` for running work, `DataBar` (`.line(..)` puts one sentence below it instead of an
  amount for each part).
- A menu is `ui::menu` with a `MenuRow` for each choice, never the library's, which
  covers its own button. A row that cannot be chosen now is `.off(true)` and says why in
  its `.value(..)`; for the reader of a screen its name is all of it, joined by commas.
- `Home`, `End` and the `Page` keys in a list: `ui::far_step`.
- `Segmented` is one tab stop, and the arrow keys choose. It takes `.name(..)`
  where several are on one page, and `.track_focus(..)` where a choice moves it to
  another place in the page.
- A state is a word in muted text, with a dot only when it needs attention.
- A control of your own needs a role, a name, `focus_visible` with
  `tokens.focus_ring_inside()`, and `.test_support()`.
- A version's date is written with `ui::date_words` ("Released December 28, 2026"),
  never without its word. Never compare dates
  or sizes to call something newer: only `Relationship` says so.
- In a list of versions the date is `pages::item::date_line`, which adds the time
  where two versions would otherwise read the same.
- Files are *kept* as a version, not recorded, and people *get* versions, they do not
  receive them.
- Motion from `motion.rs`; gpui stops it when motion is reduced.
- In tests do not `use super::*` from a module that imports `gpui_kit::*`: its
  `test` macro shadows Rust's.

## Look at it

```sh
export CARGO_TARGET_DIR=$PWD/target/debug-ui CARGO_BUILD_JOBS=4
cargo build -p udm-app --features driver
powershell -NoProfile -File tools/screenshot.ps1 -Exe "$PWD/target/debug-ui/debug/udm.exe" \
  -Out "$PWD/target/shots/x.png" -ArgLine "--demo --page folder --item 0 --tab versions --theme dark" \
  -Do "click label:Versions; wait 200; key tab; find role:button"
```

`-Do` operates the app before the picture is taken: `click`, `key`, `type`,
`scroll 600 500 0 -400`, `move`, `drag`, `wait`, `resize`, and `find`, which lists
roles, names, sizes and the focus. It needs the `driver` feature; without `-Do`
an ordinary build will do. The window opens without taking the focus. With
`--data <folder>` instead of `--demo` it is the real engine on data of its own. Choose the
theme with `--theme`: the driver's own `appearance` command loads the component
library's colours instead of ours.

| Flag | Values |
| --- | --- |
| `--page` | `home`, `folder`, `new-patch`, `apply-patch`, `activity`, `settings` (over Home) |
| `--item` | 0 Project Meridian (versions, add-ons). Behind the folders of the library come those that are offered and not here. With `--demo-state full` also 1 changed here, 2 very large, 3 single file, 4 long name, 5 missing, 6 interrupted, 7 preparing, 8 ready, 9 being updated |
| `--tab` | `versions`, `add-ons`, `files`, or `general`, `storage`, `friends`, `advanced`, `about`; with a folder dialog, part of a version's name |
| `--dialog` | see `--help`; `progress` and `recovery` need `--demo-state full` |
| `--theme`, `--text-scale`, `--size` | `light`/`dark`, `large`/`larger`, `760x560` |
| `--demo-state` | `private` (sharing off), `alone` (no friends or groups), `calm` (the default: a few folders on an ordinary day), `full` (a folder in every state, tasks of every kind), `empty`, `loading`, `error` (reading and every action fail), `unopened` (the data cannot be opened the first time) |

What the sample world offers, unless said otherwise in every state with folders:

- Versions of Project Meridian: `V1.4.2` clean, but switches an add-on off;
  `December Update` conflicts; `Experimental` data not available; `V1.3.9` a
  disputed date and too little space; `V1.4.0` going back; `V1.4.1` nothing to do.
- Nebula Cinematic Asset Library (`--item 3`, or 2 with `full`) has a hundred versions.
- Add-ons of Project Meridian: two that overlap, `Old HUD` no longer fits, `Unlocker` touches
  protected files. Profiles: `HD textures` (active), `Photo mode`.
- Skyline Racers (`--item 2` in `calm`) is a Steam folder and has saved its own
  files: leave them out first, or a copy waits for them. The copy takes 12 s, and
  25 s after the first the sample's Steam updates the folder, once.
  Whatever is installed or recorded there afterwards is copied in its turn
  (`demo/copies.rs`).
- With `full`, Hollow Reach (`--item 1`) was updated by Steam without a copy, and
  the copies of Nebula, the single file and the long-named folder wait: no room,
  a file open, the drive not connected.
- With `alone` nobody is known, nothing is offered and no invitation is open.
- Invitations: `udm1-friend`, `udm1-group`, `udm1-expired`;
  anything else is not an invitation.
- `.udmpatch` files of any name lead to `V1.4.2`. On a folder that is not in the
  library they work too.
- After some 40 seconds of work a followed friend offers something new.
- `--demo-state full --item 3` (the single file): damaged although not marked as
  changed, and its first preview is blocked by another program.
- A version that was not kept is offered again only by who has it; otherwise its
  preview says that data is missing.
- Sharing Brand Design Kit fails halfway, once. An invitation starting
  `udm1-lost` fails after a few seconds.
- Paths: a name containing `missing` or `nowhere` is not there; `new` or `empty`
  is an empty folder. A patch with `unsigned` in its name has no publisher, one
  with `stranger` a publisher without a name, one with `damaged` cannot be read, and
  one with `other` fits no folder.
- Importing: a folder whose name contains `unchanged` has no difference; an
  add-on file must end in `.udmaddon`.
- `V1.3.9` fits on the drive only if previous files are not kept.

## Test it

Tests drive the real shell over `DemoBackend::manual`, where time passes only through
`advance(seconds)`, mostly with `DemoState::Full`; `edit_versions` gives a folder
another history. `src/testing.rs` has the one `App` all of them use: `go`,
`dialog`, `place`, `press`, `input`, `click` by accessible name, `shows`, `seek`
(scrolls a long list of Activity), `is_disabled`, `tells_failure`. An element is found if it is a
component or calls `.test_support()`. Motion is reduced in tests, except for
toasts: they slide in by the test's own clock, so advance that. `src/ui/tests.rs`
tries the shared pieces in a window of their own, `src/shell/tests.rs` the window.
`src/real_tests.rs` runs the same shell over the real engine in temporary folders
(`udm_engine::testing`) and checks what is on disk afterwards; below it, `ends.rs`
is about starting and closing, `sharing.rs` about two devices, and `space.rs` about
freeing space and moving kept versions.
`cargo test -p udm-app -- --ignored frame_times --nocapture` prints how long a
frame takes with 5,000 folders; add `--release` for real numbers.
