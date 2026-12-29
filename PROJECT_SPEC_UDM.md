# Project Specification — Differential Distribution & Version Management

**Status:** Initial implementation specification  
**Project name:** To be decided  
**Primary platform:** Windows desktop (x64)  
**Technology:** Rust + GPUI  
**Product direction:** Gaming-first use cases; content-independent engine  
**Architecture:** Local-first, offline-capable, decentralized by default

---

## 1. Product vision

Build a native desktop application that makes patching, updating and retaining large folders easy. A user should be able to turn any two versions on their own computer into a small patch, apply such a patch safely, and go back to an earlier version at any time. Whoever wants to can also exchange versions with friends without repeatedly downloading the entire release.

The application is complete for one person on one computer, offline and without an identity. Sharing builds on top of that; it is optional, off by default and never in the foreground.

Games are the primary use case, including Steam games, standalone games and private development builds such as Project Meridian. The core engine must also work unchanged with arbitrary files and directories: software, packaged applications, assets, datasets and other binary content.

The application must optimize three competing resources:

1. **Bandwidth:** transfer only data the recipient cannot reconstruct locally.
2. **Storage:** avoid full duplicate installations and unnecessary permanent patch files.
3. **Time:** minimize the total time spent scanning, generating, transferring and applying updates.

Correctness, recoverability, user control and authorization are non-negotiable. Optimization must not compromise data integrity.

### 1.1 Product principles

- Useful alone: everything except the exchange with others works on one computer without a network.
- Download once; update incrementally thereafter.
- Reuse local data before requesting it over the network.
- Store only the historical data the user chooses to retain.
- Never require both complete versions on the publisher's computer.
- Support direct updates between nonconsecutive versions.
- Keep the engine independent of game engines, launchers and file formats.
- Identify content by the content itself; treat names, numbers, dates and order as attributed claims about it.
- Let the user choose which version to use. Never assume that the newest one is wanted.
- Require no account, mandatory application server or collection category.
- Make the common workflows understandable without technical knowledge.
- Distribute only content the publisher is entitled to share and the recipient is entitled to receive.
- Do not implement DRM, licensing, authentication, anti-cheat or platform-security circumvention.

### 1.2 Indicative scenario

Alice has a 100 GB installation at V1. Bob has the same compatible release on a slower connection. Alice's installation is updated to V2 by its normal distribution mechanism. The application uses the previously recorded V1 manifest and the current V2 files to calculate the necessary update. Bob downloads only the missing data, then the application reconstructs and verifies V2.

Alice does not retain a second 100 GB copy. Bob can optionally retain the data necessary to restore V1 offline. If he prefers minimum storage, the application removes rollback-only data after the update has succeeded.

These savings depend on actual content similarity; a small logical software update is not guaranteed to yield a small binary patch.

---

## 2. Scope and priorities

| Priority | Feature area | Intent |
| --- | --- | --- |
| P0 | Filesystem scanning and manifests | Describe any installation reliably |
| P0 | Manifest-based differential patching | Generate updates without old source files |
| P0 | Content identity and version information | Tell builds apart reliably and describe them honestly |
| P0 | Offline patch installation and integrity | Deliver a usable end-to-end update tool |
| P0 | Native GPUI interface | Make core workflows accessible |
| P1 | Version retention and storage | Optional offline version switching |
| P1 | Package-based profiles | Switch authorized modifications and configurations without duplication |
| P1 | Installer and signed self-updater | Reliable desktop distribution |
| P1 | Direct P2P transfers | Eliminate manual patch exchange when connected |
| P2 | Private groups and multi-peer distribution | Efficient sharing among several trusted people |
| P2 | Automatic publishing and integrations | Track Steam or manually produced releases |
| P2 | CLI and release channels | Support development and CI workflows |
| Continuous | Benchmarking and hardening | Measure and improve real-world performance |

### Out of scope for the initial product

- General-purpose real-time bidirectional synchronization and conflict merging.
- Cloud storage accounts, public file-sharing directories or anonymous public swarms.
- Mandatory game storefront integrations or a centralized game catalog.
- A full game launcher, storefront, backup suite or enterprise administration platform.
- Automatic execution of files received from peers or embedded in patches.
- Bypassing software licensing or protections.

The engine may be extensible to additional use cases, but avoid feature creep.

---

## 3. User experience

### 3.1 Design requirements

The application must feel like a normal consumer desktop utility rather than a developer tool. Users should not need to understand content-defined chunking, signatures, manifests, cryptographic hashes, relays or delta algorithms.

Use everyday terminology:

| Internal concept | User-facing wording |
| --- | --- |
| Collection | Folder / Library item |
| Register collection | Add folder |
| Manifest | Version file |
| BuildId | Not shown outside advanced details |
| Delta synchronization | Update |
| Repository | Folder offered by a friend |
| Peer | Friend |
| Swarm | Sharing network |
| Integrity verification | Check files |
| Retention policy | Keep previous versions |
| Garbage collection | Free up space |
| Overlay | Profile |
| Package | Add-on |

Provide technical controls only in advanced settings and diagnostics. Do not force categories, chunk sizes, algorithm selection, storage configuration or network setup during registration.

### 3.2 Navigation

The window shows one page at a time, with an arrow that leads back to the one before. There are no tabs, no side panels, no status bar and no sidebar with areas. Work goes on when its page is left, and Home and the folder show it.

- **Home:** the folders, each with the name of its version and the one obvious next step, and the actions *Create patch*, *Apply a patch* and *Add folder*. A folder that a friend offers stands among them.
- **Create a patch / Apply a patch:** pages of their own, since they are the main work.
- **A folder's page:** the installed version and the one that could come next, the other versions, add-ons and excluded files; creating a patch and offering a version start here.
- **Offer to a friend:** a page that asks who gets a version, and shows what became of the offer.
- **Activity:** a page with what is running and what has finished.
- **Settings:** a popup over the page one is on: appearance, storage, friends, application updates and advanced options.

Friends have no area of their own. A friend is named where a version comes from them or goes to them; groups, invitations, blocking and removing are reached from there and from the settings. Nothing about friends shows while sharing is off or nobody is known, except the one entry that leads to the first friend and the one that takes an invitation.

Closing the window keeps the application running in the tray unless the user chooses otherwise; quitting asks first if work would be lost.

The visual identity is the application's own: a folder made of an old and a new piece, held together by a seam that is sewn while work goes on. Neutral greys, few and large elements, much space, and one accent colour that the user chooses, without a colour at the start and that of Windows on request. `docs/design/MASTER.md` is binding. Prefer leaving something out over explaining it: a screen answers one question, says only what is not normal, and keeps everything else one click away.

### 3.3 Essential workflows

**Add a folder**

1. Select or drag in an existing file or directory.
2. Accept or edit the suggested name.
3. The application scans it and displays progress.
4. The folder becomes available for updates, sharing and version management.

Registration does not move, copy, rename or duplicate existing content. Name and path are the only required inputs. Optional integrations are detected automatically; no mandatory type field.

**Create a patch**

1. Choose two versions that are on this computer. Each side is a folder, or a version of a registered folder whose files are here, installed or kept. The old side can also be an exported file list when its files are elsewhere.
2. Choose where to save it; everything else has a sensible default. The two sides can be swapped.
3. The application creates one standalone file and says how small it is compared with the whole version. Two identical versions produce no patch and a plain explanation.

Neither side needs to be registered, and nothing is registered, copied or changed by creating a patch.

**Apply a patch**

1. Open a patch and select the folder it is for; a registered folder that fits is suggested.
2. The application verifies compatibility, previews the change and installs it.

Both work without connectivity, identity or a network service.

**Offer a version**

1. Open a registered folder and choose Offer.
2. Select a trusted friend or group, or copy an invitation; the version is then offered to whoever uses it. The page says about how much each of them would get.
3. Review anything that looks private before the first offer of a folder. The version's name, date and what it follows are edited on the version itself; an uncertain date is confirmed there (4.5). The application may name the likely predecessor and ask whether the version is newer, but it never answers that itself; what was confirmed goes along with the offer.
4. Offering is the consent to uploads and turns sharing on. What becomes of the offer stands on the same page, and it can be taken back.

**Get a version**

1. Accept an invitation or open a version that somebody offers.
2. Choose the existing local installation if no confirmed association exists.
3. Compare both sides and the direction of the change (4.7). Show the planned download size, estimated time, additional disk requirement and any sensitive changes or conflicts.
4. Choose whether to keep the previous version.
5. Confirm with Get it (Update when the new version is known to be newer, Go back when it is known to be older); download, reconstruct and verify happen automatically. A step that cannot lose anything needs no question.

Any member who is authorized to publish may offer a version; there is no fixed publisher. When another member has a different build, offering one's own and getting theirs have equal weight, and other available versions are listed. The newest is never chosen without evidence for the order. Upgrades, downgrades, divergent builds, nonconsecutive builds and unknown versions all use the same workflow. Nothing is installed without approval unless the user explicitly enabled automatic updates from a named, trusted publisher (11.1).

### 3.4 Defaults and accessibility

- Keep only the installed version by default; retaining historical data is optional.
- Select patch algorithms and available sources automatically.
- Integrity checks and crash recovery always enabled.
- Preserve personal files by default; show conflicts instead of silently overwriting.
- Never automatically run received software.
- Explicit consent before sharing, background uploads or automatic publication.
- Automatic installation and following a publisher disabled by default.
- Display meaningful progress, throughput, estimated remaining time and actual bandwidth/storage savings.
- Keep the UI responsive during intensive disk/network operations.
- Support keyboard navigation, readable typography, sufficient contrast, dark/light themes and actionable error messages.
- Clearly communicate when a task can be paused, cancelled or safely resumed.

### 3.5 Version history

The version history of an item lists every known build once (4.4). Columns: version name (or *Unknown version*), labeled date, status, who has it, availability, size to keep and size to download.

| Status label | Shown when |
| --- | --- |
| Current version | It is the installed version |
| Same version | Identical tracked content to what it is compared with |
| Newer version available | Reliable evidence shows it is newer |
| Previous version | Reliable evidence shows it is older |
| Different version available | It is on another branch, or it has a name but its order is not known |
| Unknown version | It has no reliable name and its order is not known |
| Alternative build | Marked as an alternative of the same age |

Availability is shown separately: Installed, Available offline, Requires download, or Not available right now.

- Use newer and older wording only with evidence (4.6).
- Sorting uses explicitly named criteria, such as known order, release date, date shared, date first seen, name or size. Only a sort by known order may suggest which version is newer.
- Common actions: get this version or go back to it, offer it to a friend, edit version information, confirm a date, state how two versions relate, keep or stop keeping a version, and create an offline patch.
- Build identifiers and other technical identifiers appear only in advanced details.

---

## 4. Collections, identification and version model

### 4.1 Collection model

A collection is an explicitly registered local file or directory and its version history. It is not intrinsically a game or an application.

Maintain separate identifiers:

- **CollectionId:** stable, randomly generated UUID for a shared logical collection.
- **InstallationId:** stable identifier for a local registered root/device association.
- **BuildId:** identity of the tracked content of a build.
- **ReleaseId:** identifier for a published release record referring to a build, with publisher identity, optional label, channel and release notes.
- **ProfileId:** identifier for an alternative authorized configuration, relative to a compatible base build.
- **PackageId:** identifier for a stored add-on: a set of file changes that profiles can use (section 9).

The BuildId is BLAKE3 over the canonical content of the tracked files (canonical `/`-separated relative paths, sizes and file hashes) under a fixed identity version. It does not depend on location, computer, timestamps, source, collection name, publisher, labels, dates, chunk sizes, file attributes or empty folders. Equal BuildIds therefore always mean identical tracked content and an empty update. Identical tracked content is not the same as an identical physical installation: excluded files, attributes, timestamps and empty folders may differ.

A BuildId says nothing about which build is newer or older. Never infer order from hashes, sizes, counts, folder names or file times. A display label (e.g. V2, Build 48 or a Steam Build ID) is not sufficient proof of exact content identity. Without reliable information the version is shown as **Unknown version**.

Store local absolute paths only locally. Use normalized, relative paths in portable manifests. Optional source metadata such as Steam App IDs is an integration hint, not a foundational identity or authorization mechanism.

### 4.2 Identifying existing installations

Two installations may have different directory names, paths, release versions and legitimate distribution sources.

The identification process must distinguish:

- Whether installations represent the same logical collection.
- Whether the intended target build is compatible with the recipient's platform, edition and authorized distribution variant.
- Which exact data can actually be reused.

Progressive matching:

1. Resolve previously confirmed CollectionId associations.
2. Consult optional launcher metadata and executable metadata.
3. Compare relative filenames, directory structures and sizes.
4. Sample selected file fingerprints when useful.
5. Present a suggested match for confirmation if not already associated.
6. Perform precise file/chunk verification before applying changes.

A similarity score is only a recommendation, not permission to overwrite a directory or a guarantee of build compatibility. A manually selected directory may be associated with an invitation after the user confirms the target and scope. Store that association for subsequent releases.

For arbitrary projects, the sender-created collection identity plus recipient confirmation is sufficient. No global game database is required.

### 4.3 Tracked scope and local files

Each collection defines tracked relative paths and exclusions. Exclusions cover appropriate local configuration, logs, caches, personal data and saves. Never send absolute paths, account credentials or private configuration merely because they are present in an installation.

Many programs write settings, saves and logs into their own folder. When a folder differs from its installed version, say what differs, whether the launcher says that it has updated the program since, and suggest a few patterns to leave out for what the program seems to write for itself. Never suggest leaving out programs or libraries, and never apply a suggestion by itself.

Excluded files never affect the BuildId. Changing the exclusions changes which files are tracked and can therefore change it. Make excluded files visible to the user and distinguish them from tracked files. Preview newly added, changed, removed and conflicting tracked files. Do not infer that differently sourced editions, executables or protected components are interchangeable. Reject incompatible targets or require a compatible authorized release; never attempt to modify licensing or security mechanisms.

### 4.4 Version information

For every known build the application records:

- Detected version number and custom name, when present. A number is never invented.
- Version date (4.5) and notes.
- Source and confidence of each value, and who contributed it.
- Authorized peers that have the build.
- Local installation and retention status.

Peers with identical content are one entry. Naming, dating or annotating a build never affects its identity.

The title of a version is its custom name, otherwise its version number, otherwise a release date that is more than an estimate (*Build from* that date), otherwise **Unknown version**.

Version information is shared as claims about a BuildId, separate from the manifest:

- Each claim is attributed and carries its provenance. A newer claim from the same contributor and the same source corrects the older one.
- A weaker claim never silently replaces a stronger one. Disagreements about a version number or date that are more than guesses are shown for the user to settle; a different name or note is a preference, not a conflict.
- A received claim is never official by itself. Official is concluded locally, from a release record signed by someone allowed to publish in the collection, or from official metadata read on the device.
- Information recorded for a BuildId applies to every installation and peer with that content.
- Received text is untrusted: validate it and limit its length.

### 4.5 Dates

Candidate sources of a release date, in the order in which they are consulted for a suggestion:

1. Official release metadata.
2. Information embedded in the build.
3. Version manifests or version files.
4. Confirmed information recorded for an identical BuildId.
5. File times, only as a low-confidence suggestion.
6. Manual confirmation.

Each date carries a confidence level: officially verified, automatically detected, user-confirmed, unverified estimate, or unknown. When values disagree, confidence decides, not the order of this list: officially verified outranks user-confirmed, which outranks automatically detected, which outranks an unverified estimate. Between equal confidence, this device's own value is used before a received one, then the most recent. When the date is missing or only an estimate, offer a quick confirmation with a date picker; do not force it when a reliable date exists, and allow the date to stay unknown.

Keep these dates separate: release date, first discovery, sharing, installation and last scan. Never substitute one for another silently, and always label which date is shown. Next to a version's name, show the release date if it is more than an estimate, otherwise the sharing date, otherwise the date of first discovery. An uncertain date is marked as an estimate and is not proof of order.

### 4.6 Relationships

Order between builds comes from two sources:

- **Release history:** predecessor links in release records signed by someone allowed to publish (8.4).
- **People:** manual statements that one build is newer than, older than, an alternative of, or divergent from another. They are attributed, can be withdrawn by their author, and are shown as distinct from release history.

Release history outranks statements by people: an earlier statement that it contradicts no longer counts and is reported. A new statement that contradicts what is known, including one that would create a cycle, is refused visibly. Builds that descend from a common predecessor in the release history without being ordered are divergent. Without evidence the relationship is unknown.

### 4.7 Comparing versions

Identical tracked content means zero payload. Different BuildIds do not necessarily mean different official versions: for example, one installation may contain extra or modified tracked files.

Before synchronizing, show:

- Both versions with their names and labeled dates, and the direction of the change.
- The known relationship and where the information comes from.
- The sources that can supply data.
- Affected files.
- Reusable data, download size and savings compared with the full version.
- Temporary space, and the optional retention of the current version.

---

## 5. Manifest and indexing engine (P0)

A manifest describes a snapshot of the tracked data and is portable between devices.

### 5.1 Required information

- Format version, hash algorithm and chunking scheme/parameters.
- Canonical relative paths, types and logical file sizes.
- Strong file hashes.
- Ordered chunk records with hashes, lengths and locations.
- Supported metadata required for faithful reconstruction.
- The BuildId, derived from the content as defined in 4.1. The collection association travels with the patch or release record.
- Optional file signatures suitable for a rolling-checksum delta algorithm.
- No version names, dates or provenance: these are claims and release records kept separately (4.4, 8.4).

Define a canonical serialization. The BuildId calculation is deterministic and versioned; it covers only what 4.1 lists, so the same content gives the same BuildId however it was chunked or wherever it is stored. Do not put machine-specific paths in a portable manifest.

Use a compact, versioned binary representation for large chunk tables; allow a human-readable summary/export. JSON may be useful for summaries and initial debugging but should not be required for millions of chunk entries.

### 5.2 Scanning

- Stream files and compute BLAKE3 hashes and chunk fingerprints.
- Use bounded parallelism and bounded memory queues.
- Cache scan results in SQLite.
- Use metadata hints, file identifiers and change notifications to avoid unnecessary rescans. Cached results are hints: verify bytes before reuse and invalidate stale entries.
- Detect added, modified, deleted, moved and renamed files.
- Recognize identical files and duplicate chunks anywhere within the authorized collection.
- Detect files changing during a scan; retry or mark the scan inconsistent rather than publish an invalid snapshot.
- Do not follow symlinks, junctions or reparse points outside the approved root. Initially reject unsupported special files or represent supported links explicitly without traversing them.
- Detect path collisions, invalid names and unsupported permissions/metadata before applying a release.

A manifest must never claim a coherent release if the publisher is still writing/updating its files.

### 5.3 Manifest-only source workflow

The publisher can retain historical manifests in place of historical installation copies. Alternatively the recipient can send/export their own base manifest.

A base manifest contains metadata, not recoverable old file contents. The sender can reuse known matching chunks or generate signature-based deltas from it, but cannot reconstruct arbitrary missing old bytes from hashes alone.

Every successful update carries or references the target manifest. The recipient saves it and the sender retains the applicable release history. Connected devices exchange only the needed version information automatically; manual manifest-file exchange is an offline fallback.

---

## 6. Differential patching engine (P0)

### 6.1 Two input modes

**Traditional mode:** old and new files/directories both available. Evaluate binary-delta, chunk-reuse and compressed replacement strategies.

**Manifest mode (primary):** only the base manifest/signatures and new files available on the publisher. Use content-defined matching and/or signature-based deltas so no full old installation is required.

Support a single file or a complete directory. Directly generate V1 → V5 without needing intermediate V2/V3/V4 files when the target contents and suitable base metadata are available.

### 6.2 Candidate algorithms

| Technique | Purpose | Old bytes required on publisher? |
| --- | --- | --- |
| File hash equality | Skip or locally reuse identical files | No |
| FastCDC + strong chunk hashes | Find repeated/repositioned data, including across files | No |
| Rsync-style rolling signatures | Reuse blocks despite changed offsets | No, if base signatures exist |
| HDiffPatch or equivalent | Generate compact conventional binary deltas | Yes, for normal old/new generation |
| Zstandard replacement | Compress unique/unmatched bytes or full files | No |

The patch format defines two delta codecs: Zstandard with the old file as its prefix, and copy/insert instructions from rolling signatures. HDiffPatch remains a candidate.

Start with FastCDC matching and Zstandard literals. Integrate and benchmark signature-based and conventional deltas after the baseline works. Candidate dependencies must be evaluated for maintenance, Windows support, license and resource consumption.

Tune chunk sizes empirically. A provisional benchmark matrix should include average sizes of 16 KiB, 64 KiB, 256 KiB and 1 MiB. Smaller chunks increase manifest/index overhead; large chunks can waste bandwidth when small edits occur. Do not promise that any one chunk size or algorithm is always optimal.

### 6.3 Planning and strategy selection

Create a deterministic update plan from a base inventory and a target manifest:

- Keep unchanged files in place without rewriting them.
- Reuse exact files or byte ranges from compatible local data.
- Decode suitable deltas only when the necessary verified base bytes are available.
- Transfer new literal chunks or a compressed complete file when reuse is not beneficial.
- Represent removing a tracked file explicitly, subject to review and safety policy.
- Handle moves/renames without downloading identical content when safe.
- Coalesce contiguous reusable extents and group tiny payloads where useful.
- Choose the most efficient feasible representation according to estimated compressed size, processing time, memory, temporary space and recipient network conditions.
- If an optional delta fails or offers no savings, fall back to a safe supported representation.

Expose optional presets: **Fast**, **Balanced** (default), and **Maximum bandwidth savings**. An advanced policy may estimate total completion time using upload/download rates, disk throughput and measured CPU cost. Avoid spending excessive CPU trying all algorithms when a cheap valid choice is already effective.

### 6.4 Patch container

Design and document an open, versioned patch format. Offline patches use the `.udmpatch` extension, which is provisional while the product name is open.

An offline patch contains:

- Versioned container header and algorithm requirements.
- Base compatibility rules and target manifest.
- Reconstruction instructions and a bounded payload table.
- Compressed literal data and/or binary deltas.
- Length and integrity information for every payload.
- Optional signed release envelope with publisher identity.

Support streaming reading/writing and independent payload verification. Consider optional multi-volume export for transfer limits. Parsing must reject malformed, unsupported or resource-exhausting inputs before destructive operations. Patches contain data and reconstruction instructions only, never executable installation scripts.

A patch for a known base may be reused by several compatible recipients. Recipients with different bases can exchange recipient-specific plans or consume version-independent chunks instead. A generic delta cannot be assumed to apply safely to every variant.

### 6.5 Correctness guarantee

After a successful update, every managed target file must have the expected hash and tracked tree state. Excluded and intentionally preserved local files remain outside that guarantee.

The engine must never equate a manifest match based solely on metadata with verified correctness. If expected source data is missing or corrupted, abort safely or replan/request the required verified data.

---

## 7. Safe installation and recovery (P0)

### 7.1 Transaction model

1. Validate container, manifest, publisher trust where applicable, tracked scope and path safety.
2. Preview changes and detect conflicts, running applications, locked files and source instability.
3. Estimate actual download size, temporary disk requirements and retained storage. Confirm sufficient space and show any required user intervention.
4. Create a durable transaction journal and reserve necessary work space.
5. Download/read payloads and verify their integrity.
6. Reconstruct changed files in staging, reusing verified local data; preserve any source ranges needed by other files.
7. Verify reconstructed target files.
8. Commit replacements and removals using the safest supported filesystem primitives.
9. Verify the committed tracked state and finalize the installed version.
10. Apply retention and cleanup only after success.

A multi-file directory update is not inherently atomic. Implement recoverable transactions with explicit durable states, idempotent restart/recovery and sufficient backups or staged data. On restart identify interrupted operations and offer safe continuation or restoration. Never claim an interrupted transaction is committed.

Minimum permanent storage does not imply zero temporary storage. A large archive may require staging space near the size of the changed archive, or more when recovery and dependencies require it. Favor bounded staging schedules when safe; never overwrite data still required for reconstruction.

### 7.2 Reliability requirements

- Handle cancellation, application crashes, power loss, insufficient space, read/write failures and locked files.
- Keep unaffected files untouched.
- Disallow concurrent incompatible operations on one collection.
- Protect original user data until successful commit.
- Recover from external changes without destroying untracked data.
- Prevent unsafe relative paths, symlink escapes, reserved-name collisions and unintended writes outside the selected root.
- Enforce decompression, memory, file-count and size bounds.
- Never automatically execute any payload.
- Provide actionable diagnostics and exportable logs without exposing private data or keys.

---

## 8. Version retention and storage (P1)

Versions and profiles are separate concepts: versions are releases over time (8.4); profiles are alternate configurations of a compatible release (section 9). Which versions exist in the history and which of them can be restored are separate facts.

### 8.1 Retention policies

Retention is local and optional: each user chooses it independently of what the publisher sends. Default: **Latest only**.

| Policy | Behavior |
| --- | --- |
| Latest only | Release historical data after successful update |
| Keep previous version | Keep enough data for offline return to the last installed release |
| Keep last N | Retain a configurable number of versions |
| Keep all | Preserve all selected historical builds |
| Manual/pinned | Preserve specific chosen versions |
| Storage budget | Prune unpinned versions according to a configured limit |
| Manifest only | Preserve version descriptions but not necessarily old bytes |

Support manual cleanup and clear distinction between locally available versions and versions that require missing data from authorized peers. Retaining a manifest does not guarantee recoverability if the data is unavailable.

### 8.2 Local reverse reconstruction

When V1 → V2 is applied and the user wants V1 retention, capture the verified old content that would otherwise become unavailable before replacing/removing files. Preserve only necessary unique chunks or another validated compact reverse representation.

The publisher need not send a reverse patch or have old bytes. The recipient already possesses the data needed to preserve their old version.

When returning to V1, also preserve required V2-only data if the user intends to switch back later. An offline availability indicator must account for all target chunks/dependencies, not just the presence of a manifest.

UDM can only capture what it replaces itself. A folder that a launcher or another program updates in place has already lost the old files when UDM learns of it, so keeping a previous or pinned version does not cover that case.

#### Safety copy

Per item, off by default: **Keep a copy so that I can go back after another program changes it** (naming the program where it is known, such as Steam). With it, UDM stores all of the installed version once, and after that only what changed whenever another state is recorded. With add-ons, these are the base version's original files.

- Before turning it on, say the most it can take and the free space of the drive that holds it. Refuse, with the numbers, if it does not fit. A later copy that does not fit leaves the older state as it is and says so.
- The copy is made in the background by a task that can be paused and cancelled, runs at low priority, goes on after a restart, takes every block by its content, and waits while the launcher is updating the folder or a running game holds a file.
- Only what can really be restored is called available offline. Files replaced while the copy is made are not promised; what was complete before stays.
- The version that the installed one replaced stays while the option is on; the retention policy decides about the others.
- A state that nobody recorded before the next update is not copied.
- While a drive is not connected the copy says so and goes on by itself later.
- Turning it off removes nothing at once; *Free up space* names the copy and removes it.

Without the option nothing changes.

### 8.3 Content-addressable storage

- Use strong content hashes to identify immutable cached chunks.
- Maintain reference tracking for retained versions, profiles and active transactions.
- Index reusable ranges in live installations rather than copying all their data to a store.
- Store only additional data needed for retained releases/profiles or optional transfer caching.
- Store new unique historical data durably before considering it retained.
- Compress inactive chunks if beneficial.
- Verify stored/reused data and invalidate stale live-file references.
- Allow selecting the storage/cache location and viewing usage by collection.
- Garbage-collect only unreferenced data after accounting for active operations and retention pins.
- Avoid unsafe writable hard links that could corrupt shared data when external software edits a file.

Preserve metadata separately from bulk data. Delete exported/downloaded patch packages after successful installation when the user has not chosen to keep them. Provide projected **peak temporary space**, **final disk use**, and **additional retained history** as distinct concepts.

### 8.4 Version history

A publisher describes a release with a signed release record: version number and name, release date with its confidence, publication date, predecessors, publisher, channel, notes and BuildId. Predecessor links, not dates or publication order, establish order. The publisher confirms them. A record may have no known predecessor or, after a merge, several; histories may diverge and a collection may have several publishers.

Keep version information independently of content: a build stays in the history after its old bytes are removed. A version is called available offline only if every block is in the installed files or held in storage by something that lasts; data that cleanup or an unfinished download may drop does not count. A file list or release record is no promise that the version can be recovered; show availability from the data that is actually on this device or offered by reachable peers.

For each version in the history the user can see its information, correct or annotate it, state how it relates to another, switch to it in either direction, keep or stop keeping it, and use it as the base of an offline patch.

---

## 9. Generic profile management (P1)

Support persistent, package-based profiles for authorized modifications and configurations of one installation without duplicating unrelated data, such as vanilla vs modded, experimental assets, development settings and alternate control configurations. The user is responsible for being authorized to use what they import.

### 9.1 Packages and profiles

- A **package** (shown as *Add-on*) is a set of added, replaced and removed tracked files. It records the hashes of the original files it replaces or removes, and the base builds it was made for.
- A **profile** is a named, ordered list of packages, each on or off. The original files are always available as a choice.
- Packages and profiles are stored independently of the installation and survive updates of the base. Several profiles can use one package.
- Create, name, duplicate, delete and switch profiles. Deleting a profile keeps its packages. The active profile, and a package it uses, cannot be deleted.

### 9.2 Importing packages

Recognized forms, none of which requires keeping a second installation:

- A folder whose files are laid over the original ones (additions and replacements).
- A modified copy, compared with the known base; missing files count as removed.
- The current differences in the item's own folder.
- An exported `.udmaddon` file.

The user reviews which files are included before anything is captured. Only the changed files are stored, so the imported folder or copy can be removed afterwards. Importing never enables a package. Packages received from others are untrusted input; export and import are optional and require explicit review. Profile data is local by default.

### 9.3 Compatibility and conflicts

- A package fits a base when the files it replaces or removes are still the ones it was made for and no different base file is in the way of one it adds. A base that already contains the package's own version of a file, or no longer contains a file the package removes, is not a problem. The list of builds it was made for is information; the file content decides.
- A package that does not fit cannot be enabled. Show which files are affected and why.
- When two enabled packages change the same file differently, the later one in the profile wins. Show the overlap and let the user change the order. Refuse a combination that cannot exist on disk, such as a file where another package needs a folder.
- Packages must not target DRM, authentication, licensing, anti-cheat or platform-security components. One that touches known files of this kind, or a kernel driver, can be stored and inspected but never enabled. The list of known files cannot be complete; a package that is not on it is not thereby authorized.

### 9.4 Activation and restoration

Profile management is composition on top of the versioning, storage, planning and transaction components: **base version + enabled packages = an ordinary target version**. There is no second patching engine.

- Enabling, disabling and switching use the normal plan, preview and recoverable transaction (section 7). Nothing changes on disk before the user applies the change.
- Original files that a package replaces or removes are captured in the chunk store before the commit, even with *Latest only*, so returning to the original files works offline. They are stored whole, also where another file of the folder has the same content, because a program may write over that file later. Cleanup never removes them while the active profile still replaces or removes those files.
- If an original is gone or damaged all the same and nobody offers it, switching still works for every other file. The preview names the files that cannot be put back, which stay as they are, and says how to get them again, such as with the launcher's own check of the files. Damage inside stored data shows when it is read: that attempt changes nothing, and the next preview names the file.
- An interrupted switch can be continued or restored like any other update. Edited files are reported as conflicts, not overwritten silently.
- Reuse all unchanged content; small add-ons switch with minimal disk writes.
- Block switching while the associated application holds affected files open.
- Maintain optional separate settings/save paths when supported and explicitly configured.

### 9.5 Updates of the base

The installed base version and the active profile are recorded separately. When the base changes, check the enabled packages against the new base. Compatible ones stay enabled. The others, whatever the reason they cannot be applied, are switched off, remain stored, and are named in the preview and afterwards; they do not block the update. Never apply an old modification blindly.

If another program, such as a launcher, updates the folder while a profile is active, files that came from packages must not silently become part of the recorded base version.

What an add-on brought never becomes part of the base, also when its program has written over it since, such as its own settings file: when the folder is recorded as a new version, a file that only the add-on brought is left out of the version and a file that it replaced keeps the original there. The folder no longer counts as changed for such files. They stay as they are while the add-on stays on. Switching it off, or anything else that would replace or remove them, names them as changed and offers to keep copies. Making an add-on from the folder's current changes includes them.

Matching and sharing always use the base version: a folder with an active profile still counts as having its base version, and only base files are offered to others.

### 9.6 User experience

The Add-ons view of a folder's page lists *Original files* first, then the user's profiles, as a single choice with the active one marked. A profile shows its add-ons in order, each with a switch. Add-ons that do not fit are off with the reason; protected ones offer only removal. Changes to the active profile are applied with one button through the normal preview.

---

## 10. Networking and distribution

### 10.1 Network design (P1–P2)

- Local cryptographic identity, generated on first use.
- No mandatory email, password, centralized account or operator-run backend.
- Users set an optional display name and manage trusted devices locally.
- Establish authenticated encrypted peer connections.
- Support direct connections, LAN discovery, NAT traversal and relay fallback as available.
- Support offline patch export/import regardless of network state.
- Optional self-hosted coordination/discovery infrastructure to improve reliability.
- No central bulk game/file hosting requirement.

Use iroh for Rust P2P connectivity and discovery; gossip from its ecosystem is optional. Relay and discovery service selections are provisional, subject to a working Windows prototype and dependency review. External discovery and relay services may have availability, privacy and capacity limitations; document fallback options and do not promise infrastructure-free connectivity for all networks.

### 10.2 Private friends and groups

Groups are private, explicitly opted-in sharing spaces. Membership lets a device receive; offering versions requires publish permission.

- Create a group with stable ID and owner identity.
- Invite trusted people with a signed, scoped invitation link/file/token.
- Require explicit acceptance and authentication; do not make a short guessed group name sufficient for access.
- Replicate authenticated group metadata among authorized members: membership, permissions, collection associations, release announcements and revocation state.
- Support owner/admin, publisher and member permissions.
- Use signed, ordered membership/release records and a documented conflict resolution policy. Reject stale or unauthorized changes.
- Require scoped authorization at every data-serving boundary. A chunk hash is an identifier, not an access token.
- Allow revocation and leaving groups. Clearly explain that already received bytes cannot be recalled and offline revocation propagation is not instantaneous.
- Restrict peers to approved shared collection roots and target release scopes; do not expose arbitrary local filesystem reads.
- Store identity keys securely using appropriate OS facilities and support explicit identity recovery/export options.

Invitation onboarding and discovery may require an online existing member or reachable infrastructure. A decentralized group is temporarily unavailable if no reachable member has its current metadata. An optional coordinator may improve offline announcement discovery but is not a mandatory application server.

### 10.3 Direct update delivery

Connected recipients should not manually exchange manifests.

1. A member authorized to publish announces a coherent signed release of the version they have.
2. Recipients discover it via their confirmed collection association and see how it compares with their own version (4.7). The user decides the direction.
3. The recipient scans/indexes local files and computes needed target data.
4. The application fetches only required authorized data or a suitable differential representation.
5. The application verifies, reconstructs and commits the target.

If the chosen build has the same tracked content as the local one, there is nothing to transfer.

Support an offline package fallback and resumable transfer. Prefer on-demand serving of verified chunks from an existing registered release rather than generating a full temporary patch first. Compress suitable payloads before transmission. Avoid repeated downloads of already validated data.

The source must remain consistent with the announced manifest. If Steam or another program changes a source file, stop serving affected stale ranges and advertise only verified available content. Do not promise availability of a published build if no peer retains it.

#### Offering one version

A person can offer one complete version of a folder to friends and groups, with a short note, after the same consent to uploads as for sharing. The offer gives access to that version and nothing more, is shown to the receivers when they can be reached, and stays until it is taken back, answered by everyone, or replaced by a newer offer of the same folder to the same people.

- The sender sees per person: not reached yet, offered, getting it (with progress), has it, not now, or that their app is too old to answer; and whether the version can still be had from this computer.
- The receiver sees who offers what, whether the folder is here, the version and its claims, and what would be downloaded. Receiving it is the ordinary way of 10.3; declining is Not now.
- Only the sender learns the answer and the progress, also in a group.
- A device says which version it has installed only of folders the two share, only to those people, never while sharing is off, and not at all if the user turns this off.
- No paths, names of other folders or reasons are ever sent. What a receiver reports is shown and nothing else is based on it.
- Before a patch is made, its likely size and the number of files changed are estimated from the two file lists, and called an estimate.

### 10.4 Multi-peer distribution (P2)

Recipients may opt in to sharing data they already possess. Build a private, version-independent chunk distribution network:

- Advertise authorized availability of chunks or compact inventories scoped to agreed releases.
- Track which BuildIds each authorized peer has, grouping peers with identical content into one version.
- Keep a separate index of verified chunks; any authorized peer with identical chunks may contribute, whatever compatible version it has.
- Retrieve missing data from multiple suitable trusted devices simultaneously.
- Plan on the recipient; do not require a pre-generated patch for each recipient.
- Serve verified data directly from installed files or an optional bounded cache.
- Continue when peers disconnect; reschedule incomplete transfers.
- Prioritize unavailable/rare chunks, local network sources and reliable upload capacity.
- Limit concurrent requests, memory, disk I/O, upload/download rates and cache space.
- Pause/resume, persist completed payload state and validate resumed transfers.
- Verify each chunk and final file against the authenticated target manifest.
- Display source availability, network transfer totals and upload consent clearly.

Peer-assisted distribution can reduce publisher upload volume; actual savings depend on overlap, peer upload capacities, availability and relay overhead. Do not guarantee ideal one-copy seeding or zero additional storage.

### 10.5 Optional infrastructure

A small optional self-hosted service may assist discovery, relay connectivity, signed metadata availability and coordination. It must not be required for offline operations or configurations with reachable direct peers. Keep bulk data decentralized; enforce the same access controls when a relay or coordinator participates.

Do not attempt to build a fully decentralized account system, public DHT or custom cryptography unnecessarily. Prefer maintained, audited protocol libraries.

---

## 11. Integrations and automation

### 11.1 Manual collections first

Allow the user to register any file/directory, including standalone games and packaged Project Meridian builds. The core engine operates entirely on a registered scope.

- Optional watched directory.
- Explicit Publish button and optional automatic publication after a stable scan.
- Optional version name and number, release date, notes and stable/development/nightly channels.
- File exclusion rules and visible publication scope.
- Optional following of a trusted publisher, off by default: a notification when that publisher shares another version, or automatic installation if the user explicitly enables it.

### 11.2 Game launcher integrations

Start with read-only Steam discovery and metadata integration, then consider other launchers only when useful.

- Discover supported installed game paths and optional build identifiers.
- Detect version information from launcher data, executable resources and version files, recorded with its source (4.4).
- Detect completed updates and wait for files to settle before scanning.
- Preserve previous manifests before the source files change whenever possible.
- Register existing directories automatically only with user consent.
- Offer automatic manifest generation and optional publication after a successful scan.
- Do not interfere with launcher updates, licensing or protected components.
- Keep all integration-specific logic outside the generic engine.

An update detected before an initial manifest exists cannot retroactively recover old bytes. A recipient's own manifest can supply the base inventory instead.

### 11.3 CLI

Expose the same core through a headless Rust CLI, useful for CI/CD and game development. Command names are illustrative:

```text
app scan <path> --output <manifest>
app patch create --base <directory-or-manifest> --target <path> --output <package>
app patch inspect <package>
app patch apply <package> --to <directory>
app verify <directory> --manifest <manifest>
app release publish <collection> --label <version>
app versions list <collection>
app storage analyze
```

All modifying commands require the same validation, transaction and authorization safeguards as the GUI. Destructive cleanup should offer a preview and require explicit confirmation where appropriate.

---

## 12. Installer, updater and release engineering

### 12.1 Windows installer

Ship a branded standalone Setup.exe (decided: the application itself with the other programs packed behind it, showing a window of its own; no NSIS or Inno Setup) with:

- Per-user installation by default, without unnecessary administrator privileges.
- Sensible default installation location and optional customization.
- Optional Start menu/desktop shortcuts and startup option.
- Optional association for the documented patch and invitation extensions.
- Native executable and bundled required runtime resources where possible.
- Uninstall flow with an explicit choice to preserve or remove application data.
- An optional portable build for advanced users.

Never remove registered collections or their original files during uninstall. Keep application binaries and user metadata/storage separate.

### 12.2 Dedicated self-updater

Use a separate, minimal Rust updater executable. The self-updater is independent of collection sharing and accepts application releases only from the authorized release channel.

- Check for releases automatically, on demand, or according to user preference.
- Default to the stable channel; optionally beta and nightly.
- Show a changelog and download progress.
- Download in the background if enabled.
- Validate a signed release manifest and the exact downloaded artifact before installation.
- Wait for active transactions/transfers to finish or for a safe pause before restart.
- Apply the update after the primary executable exits.
- Keep a recoverable working installation until the new version is activated.
- Preserve user identities, settings, collection associations, versions, add-ons and profiles.
- Use safe, compatible database migrations with backup/recovery planning.
- Handle downgrade/rollback and incompatible peer protocol versions explicitly.

Application updates must never trust ordinary group publishers, shared patches or arbitrary peer content as executable application updates.

Implement signed full-package updates first. Add differential self-updates only after the offline engine is mature, with a verified full-package fallback. The updater should remain small and reliable and must not depend solely on an experimental patch algorithm.

### 12.3 Release pipeline

- Git repository and reproducible, versioned release process.
- GitHub Actions (proposed) builds Windows binaries and installer/update artifacts.
- GitHub Releases (proposed) hosts signed releases and metadata; no dedicated update hosting required.
- Separate release signing keys from device identities; do not store private keys in source code.
- Use Ed25519 or an appropriate maintained signature mechanism for release manifests and strong artifact hashes.
- Use Authenticode signing when practical for Windows installer/executables; evaluate certificate cost and signing requirements.
- Publish checksums, release notes, compatibility metadata and full installers.
- Test upgrading from supported previous versions before publication.

---

## 13. Rust architecture

Keep core business logic independent of GPUI and launcher integrations. Start with a manageable set of crates; split further only where boundaries justify it.

```text
workspace/
├── Cargo.toml
├── crates/
│   ├── app/            # GPUI views
│   ├── api/            # Backend trait, view data, events and wording
│   ├── engine/         # Use cases: jobs, previews, wiring of all other crates
│   ├── core/           # Domain types, formats, limits, progress, version claims, packages
│   ├── platform/       # Windows filesystem behavior
│   ├── manifest/       # Scan, hash, chunk, cache and portable manifests
│   ├── delta/          # Update planning, chunk reuse, compression, signatures, delta codecs
│   ├── patch/          # Offline patch creation, reading and verification
│   ├── transactions/   # Staging, commit, rollback and recovery
│   ├── storage/        # Database, chunk store, retention, packages and profiles
│   ├── network/        # Authenticated transport and transfers
│   ├── sharing/        # Identity, groups, releases and access control
│   ├── integrations/   # Optional launcher, version detection and folder watching
│   ├── setup/          # Installing, updating and uninstalling
│   ├── cli/            # Headless interface
│   └── updater/        # Dedicated application updater
├── tools/              # Development scripts
├── docs/
├── installer/          # The script that makes the release files
└── benchmarks/         # Planned
```

`api` is separate from `engine` so that the UI builds, runs with sample data and is tested without the engine. `engine` is the only crate that knows all the others. `platform` keeps operating-system behavior in one place. `docs/ARCHITECTURE.md` describes the interfaces between the crates.

The GUI and CLI call common use-case interfaces. All heavyweight file operations run outside the UI thread, report structured progress and support cancellation at safe points. Keep platform-specific filesystem behavior in `platform`.

### 13.1 Dependencies (candidates, not locked, unless marked decided)

| Area | Candidate |
| --- | --- |
| UI | GPUI through gpui-kit |
| Async | Tokio |
| CPU work | Rayon, bounded worker pools |
| File scanning | walkdir/jwalk, notify |
| Hashing | blake3 |
| Chunking | fastcdc |
| Delta algorithms | librsync/native equivalent; HDiffPatch through audited FFI or a suitable wrapper |
| Compression | zstd |
| Persistence | SQLite, rusqlite |
| Serialization | Serde; postcard in a versioned, checksummed frame (decided) |
| P2P | iroh/QUIC (decided), optional gossip |
| CLI | clap |
| Logs/errors | tracing, thiserror, anyhow |
| Windows integration | windows-rs |
| Testing/benchmarks | cargo test, proptest, Criterion |
| Optional coordinator | Axum |
| Installer | Own setup window in the application (decided) |

Validate GPUI rendering, packaging and Windows integration at the beginning. Confirm actual dependencies, API compatibility, license obligations, FFI safety and performance before locking versions. Prefer safe Rust; isolate unavoidable native code behind narrow, validated interfaces.

### 13.2 Persistence model

Track at least:

- Local identity and trusted devices.
- Collections, local installations and confirmed associations.
- Manifests, builds, release records and source locations.
- Version claims, relationships between builds and follow settings.
- The builds each authorized peer has, and an index of verified chunks.
- File scan cache and reusable chunk range index.
- Cached historical chunks and durable references.
- Packages, profiles and the recorded base version of each installation.
- Active transaction journal, transfer checkpoints and history.
- Group membership, signed announcements and permissions.
- Retention policies, settings and application schema version.

Use transactional database operations for metadata updates and coordinate durability with filesystem changes. Schema migrations must be versioned. Avoid treating the database alone as proof that a file's contents have not changed.

---

## 14. Performance and benchmarking

### 14.1 Target characteristics

These are engineering goals, not measured promises.

- Handle installations of hundreds of gigabytes and test at 1 TB scale.
- Support multi-gigabyte individual files using 64-bit sizes/offsets and streaming.
- Aim for default peak RAM below 512 MiB on representative workloads; measure and document exceptions.
- Approach practical storage throughput for sequential scanning on SSDs; avoid excessive random seeks on HDDs.
- No content rewrite for verified unchanged files.
- No required full duplicate installation on either device.
- No permanent patch file required for online chunk streaming.
- Only explicitly retained historical data remains after successful cleanup.
- Maintain a responsive UI under sustained CPU, disk and network work.

Bound memory and I/O explicitly; do not assume memory mapping is always faster or suitable for concurrently modified files.

### 14.2 Benchmark matrix

Use synthetic datasets and game/build installations the tester is authorized to use, including Project Meridian packaged builds.

Test:

- Identical trees (zero payload).
- Small insertions/deletions and shifts in large files.
- Random scattered edits and changed compressed archives.
- Renames, moves, duplicate files, cross-file reuse and repeated data.
- Many small files and large Unreal-style archives.
- Different base versions, local missing/corrupted data and excluded files.
- SSD vs HDD and limited memory.
- Slow networks, limited publisher upload and multiple trusted recipients.

Compare:

- Full compressed replacement baseline.
- Manifest-based FastCDC reconstruction.
- Signature-based delta when available.
- Conventional binary delta when both sources exist.
- Hybrid selection.

Record scan throughput, manifest size, generation time, compressed payload size, network bytes (including protocol overhead), peak RAM, temporary disk usage, installation time, total time and final retained storage. Verify final hashes for every successful run.

Benchmark before claiming improvements. Encrypted or recompressed archives may share little byte-level content. In the worst case the required download approaches a full replacement; expose that honestly in the UI.

---

## 15. Security and privacy requirements

Treat imported manifests, patches, network messages and local filesystem metadata as untrusted inputs.

- Authenticate private group identities and authorized publishers; keep signing keys protected.
- Verify canonical signed release metadata, supported protocol versions and all payloads.
- Enforce least privilege, scoped sharing, explicit recipient/publisher consent and safe path boundaries.
- Keep local absolute paths, unrelated files, secrets and credentials out of shared metadata.
- Show which collection files will be advertised or transmitted.
- Validate file sizes, offsets, counts, decompression limits, allocation bounds and integer arithmetic.
- Never blindly follow links, junctions or reparse points; defend against files changing during operations.
- Prevent duplicate/conflicting canonical paths and destination collisions.
- No arbitrary command execution from release manifests, profiles, patch packages, add-ons or invitations.
- Treat received version information as attributed claims; it never grants itself official status.
- Never enable an add-on automatically on import, and never one that touches licensing, anti-cheat or platform protection.
- Keep application update trust distinct from peer sharing trust.
- Rate-limit abusive or invalid transfer behavior; allow blocking and revocation.
- Include clear, privacy-preserving logs and opt-in diagnostics only.
- Restrict sharing to authorized content and supported uses; do not facilitate copying protected assets without permission or circumventing software access controls.

Security-sensitive implementation details must be reviewed and tested before production releases.

---

## 16. Implementation milestones and acceptance criteria

### M0 — Foundations

- [ ] Initialize Rust workspace and CI.
- [ ] Verify a minimal GPUI app runs on the target Windows environment.
- [ ] Establish domain model, file format versions and error/progress interfaces.
- [ ] Define manifests, supported path semantics and transaction states.
- [ ] Establish synthetic fixtures and repeatable benchmarks.

### M1 — Core offline MVP

- [ ] Register any existing directory without copying it or choosing a category.
- [ ] Generate deterministic manifests and reusable chunk indexes.
- [ ] Derive BuildIds from content only; show "Unknown version" without reliable information.
- [ ] Record version information with source, confidence and labeled dates, including date confirmation.
- [ ] Export/import manifests.
- [ ] Generate compressed manifest-based patches with only the target installation and base manifest present on sender.
- [ ] Apply to a verified base and reproduce the managed target byte-for-byte.
- [ ] Support additions, removals, renames, identical files and direct nonconsecutive updates.
- [ ] Preview required download and peak disk estimates.
- [ ] Recover safely from cancellation, interruption, corrupted inputs and insufficient space.
- [ ] Expose all core workflows through a minimal GPUI interface and headless tests.
- [ ] Compare against compressed replacement and verify measurable savings on suitable fixtures.

**Gate:** A nontechnical recipient can update an existing directory offline without downloading or retaining a duplicate full installation. A successful result matches the target tracked manifest.

### M2 — Retention and profiles

- [ ] Latest-only cleanup and configurable version retention.
- [ ] Local capture of necessary rollback data before commit.
- [ ] Offline V1 → V2 → V1 → V2 switching for retained versions.
- [ ] Chunk store, reference accounting and safe garbage collection.
- [ ] Optional safety copy of the installed version, to go back after another program updated the folder.
- [ ] Version history with status labels, attributed relationships and contradiction refusal.
- [ ] Persistent add-on packages with added, replaced and removed files, imported from a folder, a modified copy or an exported file without a duplicate installation.
- [ ] Profiles composed into ordinary targets through the existing planner and transactions, with original-state recovery.
- [ ] Package compatibility validation, overlap reporting and refusal of protected components.
- [ ] Profiles survive base updates; incompatible packages are switched off and reported.
- [ ] Simple UI to manage, enable and disable add-ons and profiles.
- [ ] Storage overview with logical, physical and temporary requirements.
- [ ] Installer and signed full-package self-updater.

**Gate:** The user chooses retention per collection, can prove offline availability of kept versions, and can free historical storage without damaging active files.

### M3 — Connected distribution

- [ ] Local identities, trusted friend pairing and authenticated direct transport.
- [ ] Manual sharing and collection association.
- [ ] Automatic manifest exchange and recipient-specific planning.
- [ ] Offering a version and getting one, in either direction, with a comparison before synchronizing.
- [ ] Share version information with provenance; optional publisher following, off by default.
- [ ] Resume after peer disconnect/restart.
- [ ] Direct serving from existing files with no mandatory full patch cache.
- [ ] Explicit upload consent, bandwidth limits and source integrity checks.

**Gate:** Two authorized users can receive an update with a simple invitation and Update action; misconfigured or unavailable networks fail clearly and offer an offline fallback.

### M4 — Private groups and multi-peer distribution

- [ ] Signed group invitations and replicated membership metadata.
- [ ] Membership/publisher permissions and revocation handling.
- [ ] Multi-peer retrieval and version-independent chunk reuse.
- [ ] Group peers by BuildId and index their verified chunks separately.
- [ ] Availability-aware scheduling and reconnect/failover.
- [ ] Group release notifications and transfer statistics.
- [ ] Optional coordination/relay configuration.

**Gate:** Three or more authorized peers acquire and exchange a release, including a recipient starting from a different version. The original publisher can go offline once reachable peers possess the required data.

### M5 — Automation and polish

- [ ] Steam discovery and completed-update monitoring.
- [ ] Watch custom release directories and support explicit auto-publish opt-in.
- [ ] Release labels, channels and notes; CLI publishing.
- [ ] Improved matching and conflict/compatibility reporting.
- [ ] Benchmark and tune hybrid algorithm selection.
- [ ] Validate signed differential self-update with full-package fallback.
- [ ] Accessibility, keyboard navigation, diagnostics and installer polish.

**Gate:** Core flows require no technical setup, and performance claims are backed by repeatable measurements.

### Required test coverage throughout

- Golden round-trip tests with deterministic fixtures.
- Property tests for manifest parsing, patch generation/application and reconstruction.
- Malformed input and size-limit handling.
- Filesystem/path safety and unsupported file behavior.
- Crash/interruption and low-disk recovery at transaction boundaries.
- Version retention and garbage-collection correctness, including optional retention.
- Deterministic fingerprints: identical installations at different paths give equal BuildIds; excluded files and metadata do not affect them.
- Unknown chronology, conflicting labels and dates, and propagation of information between identical builds.
- Divergent histories, and direct upgrades and downgrades.
- Zero-payload synchronization and multi-peer chunk reuse.
- Package composition, incompatibility and overlap detection, protected components, survival of base updates, and restoration of originals, also after an interrupted switch.
- Authentication, group authorization and trust isolation.
- Transfer interruption, invalid payload rejection and multi-peer availability.
- Installer/update migration and rollback across supported release versions.

---

## 17. Open decisions

**Decided**

- P2P library: iroh.
- Framing of manifests, patches and other records: magic, version, postcard body and BLAKE3 checksum.
- Platform: Windows only for now.
- Average chunk size: 64 KiB, provisional until benchmarked.

**Open**

The following decisions should be resolved through prototypes and benchmarks rather than prematurely locking implementation:

1. Product name (still open), branding, file extensions and visual identity.
2. Exact Windows versions and any later Linux/macOS targets.
3. Long-term compatibility policy for the manifest and patch formats.
4. Final chunk sizes, signature formats, compression settings and hybrid scoring.
5. Retention store representation and safe staging strategy for especially large files.
6. Discovery/relay providers and optional self-hosted coordinator design.
7. Group metadata conflict resolution and device identity recovery.
8. Initial installer tooling and release-signing budget.
9. Whether the CLI ships in the initial public installer or remains a development tool initially.

No mandatory accounts, no collection type requirement, latest-only retention by default, Rust + GPUI, and a generic patching engine are established product decisions.

---

## 18. Definition of success

The project succeeds when a user can register a large installation once, share an authorized update with friends, and allow each friend to update using the data already present on their computer. Users can choose whether to retain historical versions or minimize storage, and the application verifies all reconstructed content before committing.

The common workflow must feel simple: **Add folder → Offer → Update.**

Everything else exists to make those three actions faster, smaller, safer and more reliable.
