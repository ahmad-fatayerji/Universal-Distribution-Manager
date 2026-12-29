# Architecture

## Layers

```text
udm-app (GPUI)      udm-cli
      \              /
       udm-api            Backend trait, view data, events, wording
          |
       udm-engine         use cases: jobs, previews, wiring; the only crate that knows all others
          |
 manifest  patch  transactions  storage  sharing  network  integrations  updater
          \    |    /              |         |       |
             delta                 |         |       |
                \                  |         |       |
                 udm-platform  (Windows filesystem behaviour)
                      |
                 udm-core      (types, formats, limits, progress, version claims)
```

Crates on one level do not depend on each other, except that `patch` and `transactions` use `delta`. `network` asks an implementation of its own `Host` trait, provided by the engine, for every decision and all data. Interfaces between them are the traits and types in `udm-core`, so any missing data can come from a patch, a peer, the history store or another folder without the consumer knowing.

`udm-api` is separate from `udm-engine` so that the UI builds, runs (`--demo`) and is tested without the engine.

## Concepts

| Type | Meaning |
| --- | --- |
| `Manifest` | A coherent snapshot of the tracked files: path, size, hash, chunks |
| `BuildId` | Identity of the content: BLAKE3 over paths, sizes and file hashes. Not affected by chunk sizes, attributes, timestamps, empty folders, names or dates |
| `VersionClaim` | An attributed statement about a build: number, name, release date, notes |
| `VersionGraph` | Known order between builds, always acyclic. Signed predecessor links outrank statements by people |
| `Package` | An add-on: added, replaced and removed files, stored on its own with the hashes of the originals it was made for |
| `package::compose` | Base version + enabled packages of a profile = an ordinary target `Manifest` |
| `UpdatePlan` | How each differing file is rebuilt from local ranges and blobs |
| `BlobRef`, `BlobSource`, `BlobSink` | Hash-addressed bytes and who can provide or store them |

One operation covers updates, downgrades, kept versions, profiles and restores: *make this folder match that manifest*. They differ only in where the target manifest and the blobs come from.

```text
scan -> managed_base ----------+
                               +-> delta::plan -> UpdatePlan -> transactions::apply -> verified folder
known target manifest ---------+                      ^
                                                      | BlobSource: patch | peers | history | other folder
```

### Profiles

A profile is an ordered list of packages, each on or off. There is no separate patching engine:

1. **Enable, disable, switch**: `target = compose(base version, enabled packages)`, then the normal plan, preview and transaction. Originals that a package replaces or removes are captured in the chunk store under the owner *profile originals* before the commit, so returning to the original files works offline even with *Latest version only*.
2. **Update of the base**: the recorded base version and the active profile are two separate facts. `compatible(new base, enabled packages)` decides which packages stay; the target is `compose(new base, those)`. The others are switched off, kept in storage, and named in the preview.
3. **Matching with others** always uses the base version. A folder with an active profile still counts as having its base version, and only base files are offered to others.
4. Packages that touch protected components can be stored and inspected but `compose` refuses them.

## Crate interfaces

These signatures are the contract between crates. Additional public items are fine; changing one of these means changing every user of it.

### udm-manifest

```rust
pub struct ScanOptions<'a> { pub scope: &'a ScopeMatcher, pub chunking: ChunkingParams, pub cache: Option<&'a dyn ScanCache> }
pub struct ScanResult { pub manifest: Manifest, pub excluded_files: u64, pub excluded_examples: Vec<RelPath>,
                        pub unsupported: Vec<(String, String)>, pub stats: ScanStats }
/// Stable snapshot or `ErrorKind::SourceChanged`; retries files that change while being read.
pub fn scan(root: &Path, options: &ScanOptions, ctx: &OpContext) -> Result<ScanResult>;

pub trait ScanCache: Send + Sync { /* bulk recall and store by path + size + times + file id + chunking */ }
pub struct SqliteScanCache; // open(path), one database for all folders

/// Reads every byte. Ignores the cache.
pub fn check(root: &Path, manifest: &Manifest, scope: &ScopeMatcher, ctx: &OpContext) -> Result<CheckResult>;
/// Metadata only: is a rescan worthwhile?
pub fn looks_unchanged(root: &Path, manifest: &Manifest, cache: &dyn ScanCache) -> Result<bool>;
/// Metadata only: what a scan would track and what the rules leave out.
pub fn survey(root: &Path, scope: &ScopeMatcher, ctx: &OpContext) -> Result<Survey>;

pub struct TreeDiff { pub added: Vec<RelPath>, pub modified: Vec<RelPath>, pub removed: Vec<RelPath>, pub moved: Vec<(RelPath, RelPath)>, pub unchanged: u64 }
pub fn diff(old: &Manifest, new: &Manifest) -> TreeDiff;

/// Serves the chunks of an installed folder. Verifies every read.
pub struct FolderBlobs; // new(root: &Path, manifest: Arc<Manifest>) -> Result<Self>; impl BlobSource

/// The `.udmlist` file: a manifest, optionally with rolling signatures, compressed.
pub mod file_list { pub fn write(..); pub fn read(path) -> Result<FileList>; pub fn summary_json(&Manifest) -> String; }

/// Similarity of two trees for suggesting matches, 0.0..=1.0. Never a permission.
pub fn similarity(a: &Manifest, b: &Manifest) -> f32;
```

The cache does not trust a file that changed within two seconds before it was read, because file times could hide a second change. `transactions` waits for the clock instead (`FileStamp::let_clock_pass`), so what an update has written and read back goes into the cache at once.

### udm-delta

```rust
/// Deterministic, reads no files: matches whole files, then chunks, across the entire base tree.
pub fn plan(base: &Manifest, target: &Manifest) -> Result<UpdatePlan>;

pub mod compress { pub fn compress(bytes: &[u8], effort: Effort) -> Result<Option<Vec<u8>>>;   // None: not worth it
                   pub fn decompress(bytes: &[u8], exact_len: usize) -> Result<Vec<u8>>; }      // never allocates more than exact_len
pub enum Effort { Fast, Balanced, Maximum }

/// Rolling-checksum signatures of a file, so that a publisher without the old bytes can make small deltas.
pub struct FileSignature; pub struct SignatureSet; // serde, bounded, validated

/// Tries to replace expensive `Assemble` entries by smaller `Delta` entries. Delta blobs go to `out`.
pub fn refine(plan: UpdatePlan, base: &Manifest, target: &Manifest, target_files: &dyn FileTree, old: OldData,
              effort: Effort, out: &dyn BlobSink, ctx: &OpContext) -> Result<UpdatePlan>;
pub enum OldData<'a> { None, Signatures(&'a SignatureSet), Files(&'a dyn FileTree) }

pub fn decode(codec: DeltaCodec, source: &mut (impl Read + Seek), delta: &[u8], expected_len: u64, out: &mut impl Write) -> Result<()>;
```

`udm_core::FileTree` is where the files of a version are read from, at any position: a folder (`SafeRoot`), or a version put together by the engine from a folder and stored blocks. Whoever reads checks what it gets against the manifest.

### udm-patch

```rust
pub struct PatchInputs<'a> { pub base: &'a Manifest, pub target: &'a Manifest, pub target_files: &'a dyn FileTree, pub old: OldData<'a>,
                             pub effort: Effort, pub claims: Vec<VersionClaim>, pub release: Option<SignedBytes>, pub collection: Option<CollectionId> }
pub fn create(inputs: PatchInputs, output: &Path, ctx: &OpContext) -> Result<PatchReport>;   // writes a temporary file, then renames; never replaces a file

pub struct PatchFile; // impl BlobSource
impl PatchFile {
    pub fn open(path: &Path) -> Result<Self>;          // validates everything except payload bytes
    pub fn header(&self) -> &PatchHeader;              // base build, target build, claims, release, collection
    pub fn target(&self) -> &Manifest;
    /// The embedded plan if `local` is the expected base; otherwise a new plan if the patch and local data suffice;
    /// otherwise `ErrorKind::IncompatibleBase`.
    pub fn plan_for(&self, local: &Manifest) -> Result<UpdatePlan>;
    /// The same, but what is missing stays in the plan, for a caller who may have it from elsewhere.
    pub fn plan_with_others(&self, local: &Manifest) -> Result<UpdatePlan>;
    pub fn base_plan(&self) -> &UpdatePlan;            // as made for the base, to tell what the patch replaces and removes
    pub fn verify(&self, ctx: &OpContext) -> Result<()>;
}
```

### udm-transactions

```rust
/// The part of a folder scan that an update is responsible for: paths that belong to the installed version or to the
/// target. Everything else (a user's own mods, saves, notes) is unknown to both, so it is neither removed nor changed.
/// Every plan that will be applied MUST be made from this, never from the raw scan.
pub fn managed_base(scan: &Manifest, installed: Option<&Manifest>, target: &Manifest) -> Result<Manifest>;

/// `base` is what is on disk now (see `managed_base`), `installed` the version recorded at the last update, if any.
/// A file is in conflict when it differs from `installed` and the update would change or remove it, or when the target
/// adds a path where something untracked already exists.
pub fn preflight(root: &Path, installed: Option<&Manifest>, base: &Manifest, target: &Manifest, plan: &UpdatePlan) -> Result<Preflight>;
pub struct Preflight { pub conflicts: Vec<Conflict>, pub blocked_by: Vec<String>, pub staging_bytes: u64, pub final_change: i64, pub available: u64 }
pub struct Conflict { pub path: RelPath, pub reason: ConflictReason }
pub enum ConflictReason { ModifiedLocally, UntrackedInTheWay }
pub enum ConflictPolicy { Stop, KeepCopies, Overwrite }

pub struct Apply<'a> { pub id: TransactionId, pub root: &'a Path, pub installed: Option<&'a Manifest>, pub base: &'a Manifest, pub target: &'a Manifest,
                       pub plan: &'a UpdatePlan, pub blobs: &'a dyn BlobSource, pub history: Option<&'a dyn BlobSink>, pub conflicts: ConflictPolicy }
/// The report also names every file written with the stamp at which its content was found correct.
pub fn apply(request: Apply, ctx: &OpContext) -> Result<ApplyReport>;
/// What `apply` insists on being free. A preview has to count the same way.
pub fn space_needed(bytes: u64, jobs: usize) -> u64;

pub fn interrupted(root: &Path) -> Result<Option<Interrupted>>;
pub fn resume(root: &Path, blobs: &dyn BlobSource, history: Option<&dyn BlobSink>, ctx: &OpContext) -> Result<ApplyReport>;
pub fn restore(root: &Path, ctx: &OpContext) -> Result<()>;
```

All changed files are rebuilt and verified in staging before the first original is touched, so local source ranges stay valid and cancelling before *Installing* changes nothing. During *Installing* each replaced or removed original is first renamed into the transaction folder; it is deleted only after the committed state is verified.

Work happens in `<root>/.udm/`, on the same volume, so that commits are renames. The scanner never reports that folder and `RelPath` never accepts it. A folder outside the library, which a patch was applied to, keeps none of it: `tidy` removes the transactions while it holds the lock, the lock file only if nobody else has opened it by then, and folders only when empty; whoever takes the lock at that moment makes them again.

### udm-storage

```rust
pub struct Database;     // open(path): WAL, versioned migrations with a backup before each
pub struct ChunkStore;   // open(folder, &Database): BlobSource + BlobSink, pack files, reference-counted owners
pub mod retention;       // pure: which versions a policy keeps
pub mod packages;        // stored packages and profiles; content is owned by the package in the ChunkStore
```

Blocks are asked for in bulk: `missing(blobs)` tells which are not stored, `add_stored_blobs(owner, blobs)` claims the others, and `collectable_bytes(owners)` tells what releasing these owners would free. Asking for one at a time makes previews slow. `ChunkStore::remembered_folder(&Database)` is where the store really is if a crash left another folder in the settings. An owner is a kept version, a package, the originals behind a profile, or a transaction; a block without one goes with the next `collect_garbage`.

`Database::change_collection_id` moves a local item to the id of a shared one, in one step. `Database::withdraw_statements_by` removes what a device said before it sent a newer, complete account, `withdraw_order_by` only what it said about the order; what its signed releases establish stays.

Repositories on `Database` cover collections, installations, builds and manifests, version claims and relations, kept versions, profiles, release records, peers and which builds they have, jobs, and settings.

### udm-engine

`Engine` implements `udm_api::Backend`. It holds no logic that a lower crate could hold; it decides, combines and records. `lib.rs` only delegates to one module per use case.

| Module | Responsibility |
| --- | --- |
| `config` | `EngineConfig { data_dir, cache_dir, keys, network, .. }`. Defaults: `%APPDATA%\UDM` (database), `%LOCALAPPDATA%\UDM` (scan cache, history, logs, app updates). Tests pass temporary folders and an in-memory key store. A lock file in `data_dir` allows one engine at a time (`ErrorKind::Busy`) |
| `jobs` | Runs work on threads, one exclusive job per folder (others are `Queued`), pause, cancel, retry and dismiss, smoothed speed and progress of the whole job, at most ten events a second per job, history |
| `items` | Library, adding, scanning, checking, watching folders, status |
| `versions` | `VersionInfo` and labels from claims, relations, dates, offers and what is stored |
| `target` | Turns an `UpdateSource` into installed version, target version and data sources |
| `update` | Preview, install, recovery, following a publisher |
| `packages` | Add-ons and profiles |
| `patches` | Creating patches between any two local versions, inspecting them, version information files |
| `keeping` | Retention, ownership of stored chunks, safety copies, clean-up, storage overview |
| `sharing` | Identity, friends, groups, invitations, sharing, offers of one version and their answers, the `Host` for peers, exchange of metadata |
| `settings`, `app_update`, `diagnostics` | As named |
| `files` | Replacing and reading the few small files that are not in the database |

Conventions, lock order and the steps of each use case are in `crates/engine/README.md`.

**Where things are.** The database holds everything that is recorded about items, versions, people and jobs. Beside it, in `data_dir`: `folders/` (what has to be known about a folder that no longer holds what was installed), `outside/` (running updates of folders that are not in the library), `sharing.dat` (addresses, invitations, trust, and who still has to be told something), `offers.dat` (offers made and received, their answers, and what friends have installed), `invitations.dat` (which invitations into groups were made here, and the sealed texts of open ones), `awaited.dat` (releases to tell of or install once somebody has them), `app-update.json` and `speeds.json` (measured write and download speed, for estimates; may be lost). They belong together and are moved or backed up together. In `cache_dir` only the kept versions are not replaceable.

**Tracked files.** The rules of an item say what a scan leaves out. The files of the installed version and of its add-ons are tracked even if a rule matches them (`ScopeMatcher::including`): a version from before the rule, or from somebody without it, would otherwise look damaged as soon as it is installed.

**Leaving out what a program writes.** `leave_out` takes files out of the installed version itself instead of recording a new one: the shorter file list gets the name, the dates, the order and the pin of the longer one and stands for it from then on. The longer one is in the notes of the folder as *replaced*: it is neither listed nor counted as a version, and what is stored for it stays only while leaving out can still be taken back, which ends when anything else is recorded. A list that was a version of its own before keeps what is known about it.

**State of a folder.** Three facts are recorded separately: the *base build* (the version, without add-ons), the *active profile*, and the *applied build* (what the files should be: base plus enabled add-ons). They change together, in one database batch, after a transaction has finished. Where a program had written over a file of an add-on when the folder was recorded, the applied build has that file, and a fourth fact, the *given build*, still says what the add-ons gave: the difference is what a switch asks about.

**Installing.** Previews are held in memory with the manifests and the plan. An update that finished on disk but was not written down is settled first. A version counts as installed when it is the recorded one: if a folder happens to have the files of another version already, installing that version only records it. `install` checks that the folder still is what was previewed, then:

1. `base = managed_base(scan, applied, target)`; `plan = delta::plan(base, target)` (or the plan of the patch file).
2. Collect what must be stored in addition to the plan's blobs: with a profile, every chunk of the new base version that neither the target folder nor the store has, so that the original files can be restored offline.
3. Write an *intent* (checkpoint: transaction id, new base, profile, applied and given build, version to keep, and some of the files that change with their content before and after) as *Fetching* before the download. It becomes *Applying* right before the transaction starts, when the folder may change.
4. Data comes from, in this order: the patch file, the chunk store, peers. Peers deliver into the chunk store under the owner `Transaction(id)`, which makes downloads resumable.
5. `transactions::apply` with a history sink that keeps a disappearing chunk if it belongs to a version that is to be kept, to **any other** version that is already kept, or to the originals of the profile. Leaving out the second case would silently make older kept versions unrestorable.
6. In one batch: record the new state, the dates and the add-ons that were switched off.
7. Hand the chunks of the transaction to the versions and originals that need them, new owners before old ones, and apply retention. Only then remove the intent. This is not part of the batch, because the store has to write its files outside of a database transaction. Steps 6 and 7 can be repeated without harm.

A failed or cancelled update leaves the folder as it was. Its intent goes back to *Fetching* and keeps what was downloaded for the next attempt, for 30 days; one that had nothing to download is dropped, at the latest at the next start.

On start, and before any job that relies on what is recorded, an *Applying* intent without an interrupted transaction is settled by comparing the folder with those files of the intent: either the state is recorded after all or the update never took place. An interrupted transaction waits for the user's decision (`NeedsRecovery`): continue, or put the originals back. If the intent of a transaction that is over cannot be read, the user can have the folder recorded as it is. If the journal in the folder cannot be read, the app can do neither, and says so.

**Trying again.** Whoever starts a job says how to start it again; that recipe calls the same function, so the request is checked afresh. It is kept in memory only, so tasks of an earlier run cannot be retried. An install is previewed again and goes on only if the version, the folder's part, the conflicts and the add-ons it switches off are what was shown the first time, and if it would not download more. A first install that is undone removes the folders it created, as far as they are empty.

**Progress of the whole job.** A job announces its steps with weights; each step names the phases it goes through. The weights are expected times where sizes and measured speeds are known and fixed proportions otherwise. The value never goes back.

**Creating a patch.** Each side is a folder, or a version of a library item. A version's files are read from the folder where it has them and otherwise block by block from the folder and the chunk store; nothing is written for that. The new side must be complete, or the job fails: every block is checked against the version's list, so the patch cannot hold anything else. A folder of the library stands for the version it holds, without add-ons and without the user's own files, which must not reach others by accident. An update of either side that finished on disk but was not written down is settled first; one that stopped halfway has to be finished by the user. The patch is written under another name and renamed without replacing anything. Both folders are held while it is made.

**Available offline** means that every block is in files of the installed version or in the chunk store, held there for this very item: by a kept version, an add-on or the original files behind one. The user's own files in the folder do not count, since they can go without anyone being asked. Neither do stored blocks that nobody holds (the next collection removes them, which follows an update in the background), that only an unfinished download holds (given up after 30 days) or that another item holds, which knows nothing of this one. A version is not called available before that has been looked at. For kept versions a list waits, in huge folders for a moment; while it is not known what a changed folder holds, those that are stored in full are named and the others are not.

**Safety copy.** A kept version protects against updates by this app, which saves what it replaces. It cannot protect against a launcher that changes the folder. With the safety copy of an item (off by default) the installed version is stored in full as soon as it is recorded, as a kept version of its own. At any time one version is held like that: when the next copy is finished, the one before gives up what the two share.

An ordinary job makes it, at low priority and in turns of a second. In each it takes the folder and the disk, unless somebody else wants them, reads the blocks that the store does not have, and saves them. In between the item can be used like any other. It waits while a launcher is updating, and leaves a file that a running game has locked for later. Each block is taken by its content, so a file that changed on the way gives only less, never something wrong. Until the copy is complete its blocks belong to a transaction, which the database remembers, and nothing is listed; a restart, a cancelled job or a version that came in the middle goes on from them. That they pass to the version, that it is listed and that the copy is finished is one step in the database.

The older versions rely on the folder, and so on the copy of what was in it. Before a change by another program is recorded, and before a copy is given up, they take over what they need of it. A copy that does not fit, or that the files changed under, leaves what was complete before. While the option is on, the version that the installed one replaced stays whatever the retention policy says. A state that nobody records between two updates is not copied. With the store's drive away nothing fails: it goes on when the drive is back.

**Freeing space** needs a preview of the same scope and removes no version and no download that it did not list. A stricter setting alone removes nothing until the next update of that item.

**Recording a folder that changed outside the app.** Without a profile the scan is the new base version. With one, a file that an add-on brought or replaced is never a change of the base, whatever it holds by now: there the original of the previous base is kept, everywhere else the scan counts.

**Switching add-ons in a changed folder.** A switch touches only the files that the add-ons give differently before and after. All others stay as the folder has them, whatever is recorded about them, because a game writes into its own folder and what it wrote is nowhere else. Such a folder still counts as changed afterwards. Files are compared without regard to the case of their names, as Windows does.

**What others get.** Offers contain only versions of collections that were shared with that person, only complete ones, and always base versions. They are worked out again when the content of the folder or of the chunk store has changed. The blob source given to `network` answers only for chunks of offered versions: an add-on, another collection or a local change is reported as missing. The release record carries the collection's scope; whoever links a folder uses it, because with other exclusions equal folders would have different build ids. Release history overrules statements by people, so the version graph is loaded again with `VersionGraph::from_relations` whenever a signed release arrives. What releases establish is always derived from all stored ones, never from the one that just came, so that a crash or another order of arrival leads to the same result.

**Exchange between devices.** A device asks another for what is new in their common groups and for a card of every item shared with it: name, rules, releases and version information, a page at a time. It asks when the two connect and when the other announces a change; an item is announced only if what is told about it differs from the last time. Members pass releases on, so one can arrive while its publisher is away and nobody has the version: whoever follows that publisher is told, or gets it installed, only once it is on offer (`awaited`). An item that was offered and never linked has no folder and exists only as long as somebody offers it. Linking keeps the user's name, retention and following, and takes over rules and block size unless versions are already kept.

**Add-ons and block size.** `package::compose` needs equal chunking. Before composing, packages that were cut differently go through `Package::rechunked`.

**Offers of a version.** An offer adds no second kind of sharing. It names one complete version and an audience; while it is open, `facts` lets the people in that audience download the item, and only the version offered to them (`Facts::only` narrows the card, the offers, the file lists and the blocks). Of two open offers of an item only the newer counts for somebody whom both are for. Nothing is written to the sharing audiences of the item, so taking the offer back takes the access with it, also in the middle of a download. A group only takes content from a member for an item that is in its history, so offering to a group adds the item there. Taking the offer back takes the item out again, unless this device or another member gives it to the group otherwise; an offer that ends by itself leaves it, because members have it by then, and the history only grows. An offer ends when it is taken back, two weeks after everyone has answered, when a newer offer of the item covers the same people, or with the friendship, the membership, the item, or the item's place in the group. If the version is not complete here any more the offer stays and is said to be not available; the others are told so and do not list it until it can be had again.

**The order goes along with an offer.** `OfferRequest::follows` names the versions that the user confirmed this one to be newer than. `offer` notes and signs them with the same steps as `share` (`publish::confirm_order`, `sign_order`): a release by whoever may publish the item, with predecessors, whose contradictions and circles are refused in the same place. An order that was set by hand reaches whoever has only an offer as `MetadataBundle::sign_order`, a signed statement about the order alone: how the offered version compares with those before it, as far as others know them. It carries no name and no hint of anything newer, and it takes back nothing but earlier statements about the order, so what the receiver has got before keeps its name.

An offer may also wait for an invitation for a friend that nobody has used. It is for nobody then; once the invitation is used it is for that friend, like any other, and it ends with an invitation that expires or is withdrawn (`issued::settle`, which only reads what became of the invitation, so that it can be repeated after a crash).

**Invitations.** The secret is stored only as a hash, in the sharing records or the group history, which also say what became of it. So that it can be copied again, the text of an open invitation is kept in `invitations.dat`, encrypted with a key derived from the device key, and dropped when the invitation is used, withdrawn or expired. `Invitation::find` takes it out of a pasted message with bounded length and effort; its end is where its checksum fits, since words may stick to it where a line break was lost. An invitation makes one device a friend. The device that used it may present it again, because the answer may have been lost or this app may have died before the friend was saved; removing a friend forgets the invitations they used, so that this is no way back in. An invitation that was made here, comes from a friend or somebody blocked, or leads into a group this device is in, is said to be so when it is read and is refused before anything is made or switched on.

**Offers, answers and installed versions** travel as one message, `Social`, over the connection that the exchange uses. Each message holds everything the sender has to say to that one device and replaces the one before, so nothing is queued for somebody who is away, and a lost, repeated or late message changes nothing (it carries a random number for the run of the app and a count, and older ones on the same connection are ignored; no clock is involved). What it says of the offers made here comes from one state of `facts` and never also from `offers.dat`, which a change reaches first: in between, an offer that is made again would be in neither. The number is drawn before anything is looked up, so that of two messages prepared at once the one that counts was not begun before a change that the other one knows of. A moment after every message it is compared once more with what would be said now, because preparing it can take longer than a change and the change back. The answering device replies with its own. What a device says is only ever about itself: answers are kept for offers that were made to it, and are never passed on, so members of a group do not learn each other's. The versions installed are told only for items the two share (`Facts::in_common`: this device gives it to the other one, or the user took it from there), not at all with sharing off or with the setting `tell_installed_version` off. That the other one claims to offer something is not enough, or it could find out what is here; for the same reason `has it` is told about a version that was not fetched on the offer only where the installed version would be told. The user's own list always shows what is true. Messages, texts and lists are bounded, a device that sends too many is told to wait, group members who are no friends have a limited share of the records, offering the same version again keeps the answer it got, also if it was missing from the messages for a few minutes (it is not shown meanwhile, because it may have been taken back; after ten minutes, or when another version was offered in its place, it is a new offer). Whoever is turned away by a device, because it was removed or blocked there, is told nothing more and takes its offers for ones that cannot be had. One device can cause only a few notes in ten minutes. `offers.dat` is not needed for sharing: if it cannot be read, it is put aside and starts anew. An app from before this answers that it could not read the message while it still reads the others; it is then shown as too old to answer, and sharing with it works as before. A state on the sender's side (`has it`) is only shown, never used to decide anything.

**Estimating a patch** (`patches::estimate`) uses the plan by which patches are made, on two file lists that are here, and adds what the list of the new version takes in a patch. It reads no file, does not know about compression or the finer matching of the patch format, and says `None` for a folder that has not been scanned as it is now. Since versions never change, what friends would download is worked out once for each pair.

### udm-sharing, udm-network, udm-integrations, udm-updater

Used only by `udm-engine`. Their public interface is documented in each crate's `lib.rs`.

- **sharing**: device identity in the OS credential store; signed release records; groups as hash-linked signed logs with roles and revocation; invitations; `may_download(device, collection)` and similar decisions.
- **network**: iroh endpoints, mDNS on the local network (`iroh-mdns-address-lookup`, only while sharing and the setting are on), one versioned protocol, a `Host` trait that authorises every request, and is told who asks, so that one device can be given less than another, multi-source download with resume into any `LandingStore`. `Settings::port` asks for the port of the last run, so that friends find the device again without a relay; if it is taken, any other is used. `Node::has_relay` tells whether a relay is connected.
- **integrations**: Steam discovery, version detection (launcher, executable resource, version files), folder watching with a settle period.
- **updater**: signed application releases, verified before a separate small executable swaps the files. The app calls `confirm_started` at every start, once its data is open, and ends or pauses all jobs before it hands over.

### udm-app: the window, the tray and ending

One process per data folder, which may go on without a window. `desktop/behaviour.rs` alone decides whether closing, minimising and starting hide it. It is hidden only while there is an icon to come back through.

| Event | What happens |
| --- | --- |
| Close button | To the tray, or quit (setting). Without a tray: quit |
| Minimise | To the taskbar, or to the tray (setting) |
| *Quit UDM* | If work would be lost the window comes up and asks. Then the engine brings every task to a safe point, and the process ends |
| Second start, a file opened from Windows | The running app shows its window and the file. With `--background` and no file it is left alone. One that is on its way out does not answer, and the new start takes over |
| The taskbar starts anew | The icon is put up again, for a minute if need be; then a hidden window comes up |
| Another program asks one of UDM's hidden windows to close (the icon's or gpui's) | As *Quit UDM* |
| `--background` | No window, only the icon; with a file or without a tray the window is shown |
| Windows shuts down | The engine is closed at once. Windows waits longer than about five seconds only for a window that is on screen; what is cut off is put back or finished from the journal at the next start |
| Update of the app | Installed when the app quits, not when Windows shuts down. *Quit and install* offers it. One that was quit from the tray is started again there (`UDM_BACKGROUND`) |

Anything that needs UDM to be closed, such as the setup, needs it to have *quit*: a closed window is not enough. The tray and the *Start with Windows* entry (`HKCU\...\Run`, value `UDM`, touched only if it starts this program or one that is gone) are behind traits in `desktop/` with stand-ins for tests and sample data.

### udm-setup

Installing, updating and uninstalling for one user. It stands beside the layers above: only the app uses it, and only before the engine exists (`crates/app/src/setup`). `main` asks first whether this run is a setup file or an uninstall; if so, the setup window or the silent run is all that happens, with no engine, data folder or single-instance contact.

- **The setup file** is `udm.exe`, a header (`UDMSETUP`, format, length, BLAKE3 over program and packed part) and `udm-cli.exe` and `udm-updater.exe` as zstd data. It is read and verified from end to end before anything is written; the installed `udm.exe` is the file without the packed part. The checksum and signature entry of the program are left out of the hash, so the setup file can be signed.
- **`Places`** names every folder and the registry root. A build with `test-places` takes them from `UDM_SETUP_PLACES` and cannot reach this computer's; `installer/build.ps1` refuses such a build.
- **Installing** writes the files beside their places, swaps them in and then writes the shortcuts and registry values, remembering each change; a failure or a cancel takes them back in reverse. An old program keeps a second name while the new one replaces it in one step, the app after its helpers, so after a power cut UDM still starts and the next setup finishes. The version is listed last: what is listed with a version is complete.
- **One at a time.** Setup and uninstall hold the updater's lock and end an unfinished self-update by removing its journal. An open UDM, an update and another setup are waited for, never ended; afterwards setup looks again at what is installed, and a newer version stays. A program counts as open when Windows refuses to open its file for writing.
- **Uninstalling** removes by name, only what points to this installation, and UDM's own data only when asked: the two data folders as a whole, but only the names in `DATA` where such a folder is a link and may hold other things. The app and its entry in Windows go last, so whatever stops it, it can be done again. `udm.exe --uninstall` continues from a copy in the temporary folder.
- **Libraries** are loaded from Windows only, because a setup file lies among other downloads, and release builds carry the C runtime.

## Formats

All framed records are `magic | version | postcard | BLAKE3` through `udm_core::codec`. Readers reject unknown versions, trailing bytes and anything outside `udm_core::limits` before allocating. `.udmpatch` is described in `docs/PATCH_FORMAT.md`.

## Trust

| Boundary | Rule |
| --- | --- |
| Patch files | May come from anyone. Only data and plans; validated against both manifests; every blob and final file is hashed |
| Peers | Authenticated by device key; each request is authorised against the collection. A hash is not a permission |
| Version claims | Always attributed. A received claim can never be "official"; only a release signed by someone who may publish is. It outranks what the user enters, except for a release of this device: what its user says later corrects it |
| App updates | Signed by a separate release key. Never obtained from peers, groups or patches |
