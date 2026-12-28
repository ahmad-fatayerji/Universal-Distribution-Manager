-- Identifiers are stored as their raw bytes: 16 for UUIDs, 32 for hashes and
-- device keys. Times are seconds since the Unix epoch.

-- Marks the file as ours ("UDM1").
PRAGMA application_id = 1430539569;

CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE collections (
    id         BLOB PRIMARY KEY,
    name       TEXT NOT NULL,
    retention  TEXT NOT NULL,
    following  TEXT,
    created    INTEGER NOT NULL
);

CREATE TABLE installations (
    id             BLOB PRIMARY KEY,
    collection     BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    root           TEXT NOT NULL,
    root_key       TEXT NOT NULL UNIQUE,    -- the same for every spelling of a folder
    scope          TEXT NOT NULL,
    chunking       TEXT NOT NULL,
    origin         TEXT,
    base_build     BLOB,
    active_profile BLOB REFERENCES profiles(id),
    applied_build  BLOB,
    last_scan      INTEGER,
    last_check     INTEGER
);
CREATE INDEX installations_collection ON installations(collection);
CREATE INDEX installations_profile ON installations(active_profile);

-- A build may be known without any file list; a file list is stored once per
-- way of splitting files.
CREATE TABLE builds (
    build      BLOB PRIMARY KEY,
    total_size INTEGER NOT NULL,
    file_count INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE manifests (
    build     BLOB NOT NULL REFERENCES builds(build),
    chunk_avg INTEGER NOT NULL,
    raw_len   INTEGER NOT NULL,
    data      BLOB NOT NULL,
    PRIMARY KEY (build, chunk_avg)
);

CREATE TABLE versions (
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    build      BLOB NOT NULL,
    first_seen INTEGER NOT NULL,
    shared     INTEGER,
    installed  INTEGER,
    scanned    INTEGER,
    PRIMARY KEY (collection, build)
) WITHOUT ROWID;
CREATE INDEX versions_build ON versions(build);

CREATE TABLE claims (
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    build      BLOB NOT NULL,
    claim      TEXT NOT NULL
);
CREATE INDEX claims_build ON claims(collection, build);

CREATE TABLE relations (
    collection  BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    subject     BLOB NOT NULL,
    object      BLOB NOT NULL,
    basis       INTEGER NOT NULL,
    contributor BLOB NOT NULL,          -- empty for this device
    relation    TEXT NOT NULL,
    PRIMARY KEY (collection, subject, object, basis, contributor)
) WITHOUT ROWID;

CREATE TABLE releases (
    id         BLOB PRIMARY KEY,
    collection BLOB NOT NULL,
    publisher  BLOB NOT NULL,
    sequence   INTEGER NOT NULL,
    build      BLOB NOT NULL,
    payload    BLOB NOT NULL,
    signer     BLOB NOT NULL,
    signature  BLOB NOT NULL,
    UNIQUE (collection, publisher, sequence)
);

CREATE TABLE devices (
    id        BLOB PRIMARY KEY,
    name      TEXT NOT NULL,
    friend    INTEGER NOT NULL,
    blocked   INTEGER NOT NULL,
    last_seen INTEGER
);

CREATE TABLE group_log (
    group_id  BLOB NOT NULL,
    position  INTEGER NOT NULL,
    payload   BLOB NOT NULL,
    signer    BLOB NOT NULL,
    signature BLOB NOT NULL,
    PRIMARY KEY (group_id, position)
) WITHOUT ROWID;

CREATE TABLE offers (
    collection BLOB NOT NULL,
    build      BLOB NOT NULL,
    device     BLOB NOT NULL,
    confirmed  INTEGER NOT NULL,
    PRIMARY KEY (collection, build, device)
) WITHOUT ROWID;
CREATE INDEX offers_device ON offers(device, collection);

CREATE TABLE audiences (
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    kind       INTEGER NOT NULL,
    target     BLOB NOT NULL,
    PRIMARY KEY (collection, kind, target)
) WITHOUT ROWID;
CREATE INDEX audiences_target ON audiences(kind, target);

CREATE TABLE packages (
    id         BLOB PRIMARY KEY,
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    created    INTEGER NOT NULL,
    protected  INTEGER NOT NULL,        -- touches protected components: never enabled
    raw_len    INTEGER NOT NULL,
    data       BLOB NOT NULL
);
CREATE INDEX packages_collection ON packages(collection);

CREATE TABLE profiles (
    id         BLOB PRIMARY KEY,
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    name       TEXT NOT NULL
);
CREATE INDEX profiles_collection ON profiles(collection);

CREATE TABLE profile_packages (
    profile      BLOB NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    position     INTEGER NOT NULL,
    package      BLOB NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    enabled      INTEGER NOT NULL,
    switched_off INTEGER NOT NULL,
    PRIMARY KEY (profile, package)
) WITHOUT ROWID;
CREATE INDEX profile_packages_package ON profile_packages(package);

CREATE TABLE kept (
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    build      BLOB NOT NULL,
    pinned     INTEGER NOT NULL,
    PRIMARY KEY (collection, build)
) WITHOUT ROWID;

CREATE TABLE jobs (
    id         BLOB PRIMARY KEY,
    kind       TEXT NOT NULL,
    subject    TEXT NOT NULL,
    collection BLOB,
    outcome    TEXT NOT NULL,
    started    INTEGER NOT NULL,
    finished   INTEGER NOT NULL
);
CREATE INDEX jobs_finished ON jobs(finished);

CREATE TABLE settings (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL,
    json    TEXT NOT NULL
);

CREATE TABLE checkpoints (
    id         BLOB PRIMARY KEY,
    collection BLOB NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    target     BLOB NOT NULL,
    state      BLOB NOT NULL,
    updated    INTEGER NOT NULL
);

-- Chunk store. One tree, in the order of the hashes, because every access to a
-- single chunk is by hash. `id` is a small number that stands for the chunk in
-- `refs`; it is never used again. `bad` marks content that failed verification;
-- a later put replaces it.
CREATE TABLE blobs (
    hash   BLOB PRIMARY KEY,
    id     INTEGER NOT NULL,
    pack   INTEGER NOT NULL,
    start  INTEGER NOT NULL,
    stored INTEGER NOT NULL,
    len    INTEGER NOT NULL,
    codec  INTEGER NOT NULL,
    bad    INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE owners (
    id         INTEGER PRIMARY KEY,
    kind       INTEGER NOT NULL,
    key        BLOB NOT NULL,
    collection BLOB,
    UNIQUE (kind, key)
);
CREATE INDEX owners_collection ON owners(collection);

-- Which chunks an owner needs, many to a row: sorted ids with the sizes of the
-- chunks, packed by `store/refs.rs`. Row ids only grow, so that whoever looks at
-- all references can later look at just the new ones.
CREATE TABLE refs (
    id    INTEGER PRIMARY KEY AUTOINCREMENT,
    owner INTEGER NOT NULL REFERENCES owners(id) ON DELETE CASCADE,
    blobs BLOB NOT NULL
);
CREATE INDEX refs_owner ON refs(owner);

-- Folders a move of the store may have left packs in.
CREATE TABLE store_leftovers (folder TEXT PRIMARY KEY) WITHOUT ROWID;
