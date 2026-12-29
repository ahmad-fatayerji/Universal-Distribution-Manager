# udm-engine

Implements `udm_api::Backend`. `lib.rs` only delegates, one module per use case
(see `docs/ARCHITECTURE.md`). Each owns its `State`, a field of `Inner`.

## Conventions

* Use cases are functions on `&Inner`, or `&Arc<Inner>` when they start jobs.
  Jobs and threads hold `Inner`, never `Engine`, so that they do not keep it
  open.
* No lock is held during file, network or hashing work. Order: job table, a
  job's progress, event hub; in `sharing`: rebuilding the facts, group histories,
  sharing records. Everything else is a leaf. The few exceptions, all for small
  files or for opening something once, are listed in `lib.rs`. A
  `Database::batch` closure takes no engine lock and does not use the chunk
  store.
* Whatever is refused because it makes no sense is `ErrorKind::NotPossible` with
  a message for people. `Malformed` is for files and messages from outside.
* `engine.store()` opens the chunk store on demand; `engine.settings()` reads
  the saved settings.
* What others must hear about, say it with one of these, which also tell the UI:

  | Happened | Call |
  | --- | --- |
  | An item's content, folder or available versions changed | `items::content_changed` |
  | Only its name or what is said about its versions | `items::description_changed` |
  | The chunk store changed | `engine.emit(Event::StorageChanged)` |
  | A missing file list was stored | `engine.versions.forget_item(id)` |
  | Chunks lost their owner | `engine.jobs.background.submit(Task::FreeSpace)` |

  Whoever changes which versions are complete here does so in this order: change,
  `StorageChanged`, `content_changed`. What others are offered is worked out anew
  after each of them, and an announcement before the change would tell them the
  old state.
* What is remembered (measured versions, offers, sizes) can be forgotten at any
  moment by another thread. Code that needs a result returns it, and does not
  look it up again.
* Small files that are not in the database go through `files`: the folder notes
  (`data_dir/folders`), the updates of folders outside the library
  (`data_dir/outside`), `sharing.dat`, `offers.dat`, `invitations.dat`, `awaited.dat`, `app-update.json` and `speeds.json`.

* `Engine::open` starts, in this order: jobs, `update`, `keeping`, watching,
  `sharing`, `app_update` (their `on_open`). A failure there is logged; only a
  database that cannot be used keeps the engine from opening. `close` stops
  watching, then jobs, then `sharing`.

## Jobs

`jobs::start(engine, JobSpec::new(kind, name).about(id).folder(root), work)`.
Name every folder that the work reads or changes: jobs for the same or nested
folders run one after the other. `about` with a folder makes the item show as
busy. `transient()` is for activity that comes and goes, such as uploads.

Inside `work`:

* pass `job.ctx` to long operations; in own loops call `job.checkpoint()`, which
  waits while paused and fails once cancelled;
* hold `job.disk()?` around heavy disk work, one at a time, and not while waiting
  for the network;
* look everything up again (`items::find`): the item may have changed while the
  job was waiting;
* for downloads: `job.set_pausable`, `job.pause.bind(token)`, `job.count_peers`.

Also say how a job that failed or was cancelled is started again,
`JobSpec::retry`: call the function that started it, so that the request is
checked as it was then. Without one the job cannot be retried. `no_retry` takes
it away once another try could not help. Announce what the job consists of with
`job.plan` and move on with `job.step`; without a plan the progress of the whole
stays unknown.

`jobs::take_over` takes a folder for something short that the user asked for.
`jobs::hold` is for quiet work, which must use the hold's `context()` and stop
when that is cancelled.

## Items

* `items::find`, `lookup`, `at` (by path) and `records` give an `ItemRecord`: the
  collection and its folder. `items::applied`, `base` and `manifest` give shared
  file lists. The block size of an item stays, unless it is linked to a shared
  collection before it has kept versions (`scan::adopt_rules`).
* A folder's content: `items::scan::read_folder` for an item, `scan::read` for any
  folder, `scan::record` to make what is there the item's version.
* The files of an item are those its rules track, and in addition those of the
  installed version (`items::scope`): rules can change, and a version from before
  can contain what is left out by now. Without this, such a version would look
  changed as soon as it is installed. The watcher goes by the rules alone; a
  change it misses is found by the next scan.
* `items::check_usable` refuses while an interrupted update waits for the user.
* A job that has the folder and relies on what is recorded about it first calls
  `update::settle_pending`: the last update may be complete on disk and not yet
  written down.
* New items: `items::add::register`, with the user's rules or those of a shared
  collection, then `items::scan::start` if there is something in the folder.
* A folder counts as changed when it differs from the applied build and that is
  not explained by the user's own files, which `items::notes` remembers.

## Installing

`update/install.rs`, in this order:

1. `settle_pending`, then read the folder again. It must be what was previewed.
2. Save the intent as `Fetching`, a checkpoint with the id
   `update::intent_id(transaction)`.
3. Download what neither the patch, the folder nor the store has, under
   `Owner::Transaction`. With add-ons that includes the original files. A
   cancelled download keeps its intent for 30 days, one that brought nothing is
   discarded.
4. `keeping::history_sink`, mark the intent `Applying`, then
   `udm_transactions::apply`. Nobody else may keep files of the folder open
   (`sharing::pause_serving`).
5. `scan::remember_written`: what was written and read back need not be read again
   by the next scan. The cache itself cannot do this, because it distrusts files
   that changed within the last two seconds.
6. `items::record::record_state` with `Cause::Installed` and
   `items::notes::beside`.
7. `keeping::settle`, then remove the intent. The intent must live until then.
   It is what a crash is recovered from, and settling cannot be in the database
   batch of step 6 because it uses the chunk store. Steps 6 and 7 may be
   repeated.

A first install that fails or is undone removes the folders it created, as far
as they are empty (`intent::remove_made`). Retrying an install previews it again
and goes on only if it would do what was shown and download no more than that.

Records that cannot be read are listed by `interrupted_updates` too:

* The journal in the folder: nothing can be done about it here. Removing the item
  from the library works and leaves the folder as it is.
* The intent, with a journal: the originals can be put back.
* The intent alone: the transaction is over, so the folder is whole. Continuing
  records what it holds (`recovery::adopt`).

Until then nothing is given up: what the store holds for it stays.

A preview says "same version" when the recorded version is the wanted one, not
when the files happen to be the same: then installing writes nothing and records
the version.

## Making patches

`patches/create.rs` takes a `Side` for each version: a folder outside the library,
the folder of an item, a version of an item, or (for the old one) a file list.
Which version an item's folder holds is decided inside the job, after
`settle_pending`: the installed one if it is unchanged or has add-ons, otherwise
what a scan finds (`Here::current`). The user's own files are never part of it.

`patches/version_files.rs` reads a version from the folder first and the chunk
store second, without writing anything. All blocks are looked up at once when the
version is opened. Everything is verified against the version's list by
`udm-delta` and `udm-patch`, so a patch holds exactly what its builds name or is
not made. `udm_patch::create` writes a temporary file beside the output and moves
it there without replacing anything.

## Kept versions and storage

* `remove_kept_version` is the user naming one version; nothing else is removed
  with it.
* Nothing goes without the user having seen it: `clean_up(scope)` needs a
  `preview_cleanup` of the same scope and removes at most what that listed. A
  stricter policy and unpinning only change what the next update and the next
  preview remove.
* A version is shown as available offline when every block is in files that
  belong to the installed version or is held in the store for this item, by a
  kept version, an add-on or the originals behind one (`ChunkStore::lasting`).
  The user's own files do not count, and neither do blocks that nobody, only an
  unfinished download or only another item holds: they can go at any time without
  anyone being asked. Until that has been looked at nothing is promised; kept
  versions are looked at before the list is answered, in huge folders as far as
  two seconds allow.
* A kept version owns the blocks that the folder does not have. Whatever makes
  blocks disappear from a folder asks `keeping` first (`history_sink`,
  `before_recording`).
* `save_settings` with another `history_folder` starts a job and returns. The
  saved setting changes when the job has succeeded; `ChunkStore` knows the true
  folder, and `keeping::on_open` corrects a setting that a crash left behind.
  A folder that was deleted is replaced by an empty one, a drive that is only
  not connected is an error.
* Preparing an update costs one read of the file list per kept version. They come
  from the shared memory of `items::manifest`; blocks are looked up with
  `ChunkStore::missing`, never one at a time.

## Safety copies

`keeping/copy`. The copy of the installed version is a kept version like any
other (`Owner::Version` and a row in `kept`), only that it owns all of its
blocks. `Database::safety_copy` says which version was copied last, which one
that replaced, and what has been gathered for the next. Two rules hold at every
moment, also after a crash:

1. A kept version that is not installed owns at least what the recorded folder
   does not have.
2. The version that is noted as `copied` is kept and owns all of its blocks.
   Whatever takes some of them away first ends that (`retire_safety_copy`,
   `forget_kept_version`).

From them follows who has to do what:

* Until every block is stored they belong to `Owner::Transaction` of a random id
  in `collections.gathered_by`, which `transactions_in_use` counts.
  `finish_safety_copy` turns that owner into the version's, lists the version and
  notes it as copied, all at once. A new version claims what it needs before the
  gathered blocks of the one before are released.
* Whatever records a state calls `copy::before_recording` first, by which the
  older versions take over what they had only in the folder, and then
  `copy::recorded`; `items::record::record_state` does, and `settle` again. It may
  be called without an `Arc`: the background thread starts the job.
* Whoever takes blocks from a version that is held in full lets the others take
  over what they need: `share` and `slim`.
* The job names no folder, so the item does not show as busy. `making` takes the
  disk, then the folder with `jobs::hold`, reads for at most a second and saves
  once. It opens only files of which the store lacks blocks, and reads only
  those. It steps back when the hold is cancelled, when paused, while the
  launcher is updating and while the only files left are locked.
* A run has a serial number. One that was replaced or turned off meanwhile finds
  that out with its next step and changes nothing. Whether something was recorded
  since is asked in the same breath in which a run ends.
* While the option is on, `candidates` protects the version that the installed one
  replaced. Retention is applied when a copy of another version is finished, and
  never by turning the option on.
* Turned off, what is left is listed by the clean-up preview (`removed_copies`),
  finished or not. A pin on the installed version stays, for when this app
  replaces it.
* Off, it costs a look at one row of the database when something is recorded or
  shown.
* The command line ends the engine with the command, so it waits for the copy of
  what the command recorded (`commands::finish_copies`) and for no other.

## Sharing

* The database holds who and what: devices, groups, audiences, claims, releases,
  offers. `book` (`sharing.dat`) holds what only this device needs to know: how to
  reach others, issued invitations, who is trusted as a publisher, who still has
  to be told that something ended. It has to be moved or backed up with the
  database.
* `facts` is one immutable value from which `udm_sharing::Access` decides. After a
  change of friends, groups or audiences call `refresh`, never patch it.
* Outgoing: `cards` says what an item is, `serve` keeps the offers and answers for
  blocks, `publish` signs a release, `worker` tells others when `serve::is_news`.
  Only that function may decide what is news, or somebody is not told.
* Incoming: `exchange` holds the conversation, `intake` checks and stores,
  `releases::settle` derives everything that releases establish from all that are
  stored, so it can be repeated. A record of a `Device` is changed only through
  `friends::change_device`.
* An item without a folder here exists while somebody offers it. Code that lists
  items and then reads each must expect `NotFound`.

* Offers: `offers` makes, ends and shows them, `social` says and hears, `ledger`
  is what `offers.dat` holds. `facts.by_offer` is derived from the open offers,
  so whatever ends one calls `offers::retain` or `refresh`. What became of an
  offer is read from the jobs and the folder (`social::Here`), never set by
  the code that installs. After a change that others should hear of, call
  `social::changed`; the tick of the worker compares what each connected device
  would be told with what it was told. What decides about an offer while it holds
  the ledger goes by `newest`, not by facts that it looked up before.
* Invitations made here: `issued`. What became of one is read from `sharing.dat`
  or the group history, never noted a second time; `issued::settle` drops texts
  and moves waiting offers to the friend, and runs with every `refresh`. An
  invitation is noted as used before the friend is saved; if the app dies in
  between, the same device can present it again. `remove_friend` therefore
  forgets what the friend had used, and both run one after the other
  (`State::befriending`).

## App updates and diagnostics

* It looks at the start and then about once a day: the background thread of
  `jobs` asks `app_update::look_if_due` every hour, because one long wait would
  not notice that the computer slept.
* Without release keys `app_update` never touches the network. The app calls
  `confirm_started` before anything else and `app_handoff` after `close`.
* The diagnostics export is one text file. Every new kind of private text (a name,
  a path, an address) must be made known to `diagnostics::redact::Redactor`, and
  its tests are where to add an example. Log messages may name paths and items;
  both are removed on export.

## Versions

`versions::version_label` for any version shown; `label_with` for one that is not
stored, such as that of a patch file. `versions::list` also works for shared
collections without a folder. `versions::measure` knows what is missing for a
version; `complete_here` lists what can be offered to others.

## Tests

`udm_engine::testing` (feature `testing`, on for this crate's own tests):
`TestEngine` with temporary folders, in-memory keys, loopback networking and 4 KiB
blocks, plus `wait_for` and `assert_folder`. `TestEngine::new()` does nothing in
the background, `watching()` does. `crash_in(phase)` lets the next job die in that
phase; `reopen()` then shows what a crash leaves. Tests inside the crate also have
`inner()`.

* `tests/requirements.rs` has one test for each promise of the specification, seen
  from outside. Start there to learn what the engine does.
* `tests/model` plays random histories (edits, scans, installs, add-ons, retention,
  clean-ups, crashes) and compares folder, library and store with a small model
  after every step. A failure prints its seed:

  ```sh
  UDM_MODEL_SEED=1063 cargo test -p udm-engine --test model -- --ignored --nocapture
  UDM_MODEL_MINUTES=12 cargo test -p udm-engine --release --test model -- --ignored --nocapture
  ```
* `tests/killed.rs` ends a process of its own in the middle of updates.

Measurements, each with `cargo test -p udm-engine --release --test <name> --
--ignored --nocapture --test-threads 1`: `whole_operations` (a 4.4 GB folder
through everything a user does; results in `docs/BENCHMARKS.md`), `measurements`,
`keeping_measurements`, `updates_measurements`.
