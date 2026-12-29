use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use udm_core::release::SignedBytes;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{BuildRelation, Field, MetadataSource, RelationBasis, RelationKind, VersionFact};
use udm_core::{
    BuildId, ChunkingParams, CollectionId, Confidence, DeviceId, ErrorKind, GroupId, InstallationId, JobId,
    Relationship, ReleaseId, VersionClaim,
};

use crate::retention::RetentionPolicy;
use crate::{
    Checkpoint, Collection, Database, Device, Following, Installation, JOB_HISTORY_LIMIT, JobRecord, SafetyCopy,
    SharedWith, StoredRelease, VersionEvent,
};

fn database() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("udm.db")).unwrap();
    (dir, db)
}

fn collection(db: &Database) -> CollectionId {
    let value = Collection {
        id: CollectionId::new(),
        name: "Game".into(),
        retention: RetentionPolicy::Budget { max_bytes: 5 },
        following: Some(Following { publisher: DeviceId([3; 32]), install: false }),
        created: 7,
    };
    db.save_collection(&value).unwrap();
    assert_eq!(db.collection(value.id).unwrap().unwrap(), value);
    value.id
}

fn build(n: u8) -> BuildId {
    BuildId([n; 32])
}

fn signed(payload: &str) -> SignedBytes {
    SignedBytes { payload: payload.into(), signer: DeviceId([1; 32]), signature: vec![2; 64] }
}

#[test]
fn collections_folders_and_their_state() {
    let (dir, db) = database();
    let id = collection(&db);
    let installation = Installation {
        id: InstallationId::new(),
        collection: id,
        root: dir.path().join("game"),
        scope: udm_core::scope::TrackedScope { only: None, exclude: vec!["*.log".into()] },
        chunking: ChunkingParams::DEFAULT,
        origin: Some("Steam".into()),
        base_build: None,
        active_profile: None,
        applied_build: None,
        given_build: None,
        last_scan: None,
        last_check: None,
    };
    db.save_installation(&installation).unwrap();
    let again = Installation { id: InstallationId::new(), ..installation.clone() };
    assert_eq!(db.save_installation(&again).unwrap_err().kind(), ErrorKind::Conflict);
    db.set_installed_state(installation.id, Some(build(1)), None, Some(build(1)), None).unwrap();
    db.set_last_scan(installation.id, 10).unwrap();
    db.set_last_check(installation.id, 11).unwrap();
    let stored = db.installation_at(&installation.root).unwrap().unwrap();
    assert_eq!((stored.base_build, stored.last_scan, stored.last_check), (Some(build(1)), Some(10), Some(11)));
    assert_eq!(db.installation(installation.id).unwrap().unwrap(), stored);
    assert_eq!(db.current_builds(id).unwrap(), [build(1)]);
    let foreign = db.create_profile(collection(&db), "other", &[]).unwrap();
    let wrong = db.set_installed_state(installation.id, None, Some(foreign), None, None);
    assert_eq!(wrong.unwrap_err().kind(), ErrorKind::NotFound);

    db.share_with(id, SharedWith::Friend(DeviceId([4; 32]))).unwrap();
    let group = SharedWith::Group(GroupId::new());
    db.share_with(id, group).unwrap();
    db.share_with(id, group).unwrap();
    assert_eq!(db.shared_with(id).unwrap().len(), 2);
    db.stop_sharing_with(id, group).unwrap();
    assert_eq!(db.shared_with(id).unwrap(), [SharedWith::Friend(DeviceId([4; 32]))]);

    let checkpoint = Checkpoint { id: JobId::new(), collection: id, target: build(2), state: vec![9; 100], updated: 1 };
    db.save_checkpoint(&checkpoint).unwrap();
    assert_eq!(db.checkpoints(id).unwrap(), std::slice::from_ref(&checkpoint));
    assert_eq!(db.checkpoint(checkpoint.id).unwrap().unwrap(), checkpoint);

    db.remove_collection(id).unwrap();
    assert!(db.installations_of(id).unwrap().is_empty() && db.checkpoints(id).unwrap().is_empty());
    assert_eq!(db.collections(0, 10).unwrap().len(), 1);
    assert!(db.collections(1, 10).unwrap().is_empty());
}

fn folder(db: &Database, collection: CollectionId, root: PathBuf) -> Installation {
    let value = Installation {
        id: InstallationId::new(),
        collection,
        root,
        scope: udm_core::scope::TrackedScope::everything(),
        chunking: ChunkingParams::DEFAULT,
        origin: None,
        base_build: None,
        active_profile: None,
        applied_build: None,
        given_build: None,
        last_scan: None,
        last_check: None,
    };
    db.save_installation(&value).unwrap();
    value
}

#[test]
fn a_folder_is_the_same_however_it_is_spelled() {
    let (_dir, db) = database();
    let id = collection(&db);
    let first = folder(&db, id, r"C:\Games\Överlord".into());
    let spellings =
        [r"c:\games\överLORD\", "C:/Games/Överlord", r"C:\Games\Other\..\Överlord", r"\\?\C:\Games\Överlord"];
    for spelling in spellings {
        assert_eq!(db.installation_at(Path::new(spelling)).unwrap().map(|i| i.id), Some(first.id), "{spelling}");
        let again = Installation { id: InstallationId::new(), root: spelling.into(), ..first.clone() };
        assert_eq!(db.save_installation(&again).unwrap_err().kind(), ErrorKind::Conflict, "{spelling}");
    }
    assert!(db.installation_at(Path::new(r"C:\Games\Överlord 2")).unwrap().is_none());
    folder(&db, id, r"\\server\games\x".into());
    assert!(db.installation_at(Path::new(r"\\?\UNC\SERVER\games\x")).unwrap().is_some());

    // Changing the registration leaves alone what is installed there.
    db.set_installed_state(first.id, Some(build(1)), None, Some(build(2)), None).unwrap();
    db.set_last_scan(first.id, 5).unwrap();
    db.save_installation(&Installation { root: r"D:\Överlord".into(), ..first.clone() }).unwrap();
    let stored = db.installation(first.id).unwrap().unwrap();
    assert_eq!((stored.base_build, stored.applied_build, stored.last_scan), (Some(build(1)), Some(build(2)), Some(5)));
    assert!(db.installation_at(&first.root).unwrap().is_none());
}

#[test]
fn file_lists_go_when_nothing_needs_them() {
    let (_dir, db) = database();
    let (a, b) = (collection(&db), collection(&db));
    let list = |n: u64| Tree::new().file("x", random_bytes(n, 1_000)).manifest(TEST_CHUNKING);
    let builds: Vec<BuildId> = (0..5)
        .map(|n| {
            db.batch(|| {
                let build = db.put_manifest(&list(n))?;
                // The last two come from putting add-ons into the folder.
                if n < 3 {
                    db.record_version(a, build, VersionEvent::Installed, 1)?;
                }
                Ok(build)
            })
            .unwrap()
        })
        .collect();
    let there = || builds.iter().map(|&b| db.manifest(b, None).unwrap().is_some()).collect::<Vec<_>>();
    db.record_version(b, builds[1], VersionEvent::Seen, 1).unwrap();
    db.keep_version(b, builds[2], false).unwrap();
    let root = folder(&db, a, r"C:\Games\X".into()).id;
    db.set_installed_state(root, Some(builds[0]), None, Some(builds[3]), None).unwrap();
    db.set_installed_state(root, Some(builds[0]), None, Some(builds[4]), None).unwrap();
    assert_eq!(there(), [true, true, true, false, true], "what was applied before is not needed any more");
    db.set_installed_state(root, Some(builds[0]), None, Some(builds[0]), None).unwrap();
    db.set_installed_state(root, Some(builds[1]), None, Some(builds[1]), None).unwrap();
    assert_eq!(there(), [true, true, true, false, false], "known versions keep theirs");
    for n in [3, 4] {
        db.put_manifest(&list(n)).unwrap();
    }
    db.set_installed_state(root, Some(builds[1]), None, Some(builds[3]), None).unwrap();
    db.set_installed_state(root, Some(builds[1]), None, Some(builds[4]), Some(builds[3])).unwrap();
    assert_eq!(there(), [true; 5], "applied before, and still what the add-ons gave");
    assert_eq!(db.installation(root).unwrap().unwrap().given_build, Some(builds[3]));
    db.set_installed_state(root, Some(builds[1]), None, Some(builds[4]), Some(builds[4])).unwrap();
    assert_eq!(there(), [true, true, true, false, true]);
    assert_eq!(db.installation(root).unwrap().unwrap().given_build, None, "only where it is something else");
    db.put_manifest(&list(3)).unwrap();
    db.set_installed_state(root, Some(builds[1]), None, Some(builds[4]), Some(builds[3])).unwrap();
    db.remove_collection(a).unwrap();
    assert_eq!(there(), [false, true, true, false, false]);
    assert!(db.build_totals(builds[0]).unwrap().is_none());
    let gone = db.record_version(a, builds[1], VersionEvent::Scanned, 1);
    assert_eq!(gone.unwrap_err().kind(), ErrorKind::NotFound, "nothing is recorded for a removed item");
}

#[test]
fn file_lists_are_stored_once_per_chunking_and_checked_on_load() {
    let (_dir, db) = database();
    let tree = Tree::new().file("a/b.bin", random_bytes(1, 100_000)).dir("empty");
    let small = tree.manifest(TEST_CHUNKING);
    let large = tree.manifest(ChunkingParams::DEFAULT);
    let id = db.put_manifest(&small).unwrap();
    assert_eq!(db.put_manifest(&small).unwrap(), id);
    assert_eq!(db.put_manifest(&large).unwrap(), id);
    assert_eq!(db.manifest(id, Some(TEST_CHUNKING)).unwrap().unwrap(), small);
    assert_eq!(db.manifest(id, Some(ChunkingParams::DEFAULT)).unwrap().unwrap(), large);
    assert_eq!(db.build_totals(id).unwrap(), Some((100_000, 1)));

    db.record_build(build(9), 5, 1).unwrap();
    assert_eq!(db.build_totals(build(9)).unwrap(), Some((5, 1)));
    assert!(db.manifest(build(9), None).unwrap().is_none());

    db.write(|tx| {
        tx.execute("UPDATE manifests SET data = x'00112233'", []).map_err(crate::db::sql)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(db.manifest(id, None).unwrap_err().kind(), ErrorKind::Corrupted);
}

fn claim(fact: VersionFact, contributor: Option<DeviceId>, at: i64) -> VersionClaim {
    VersionClaim {
        build: build(1),
        fact,
        source: MetadataSource::Person,
        confidence: Confidence::UserConfirmed,
        contributor,
        recorded_unix: at,
    }
}

fn newer(subject: u8, object: u8, basis: RelationBasis) -> BuildRelation {
    BuildRelation {
        subject: build(subject),
        kind: RelationKind::NewerThan,
        object: build(object),
        basis,
        contributor: None,
        recorded_unix: 1,
    }
}

#[test]
fn history_claims_relations_and_kept_versions() {
    let (_dir, db) = database();
    let id = collection(&db);
    db.record_version(id, build(1), VersionEvent::Seen, 100).unwrap();
    db.record_version(id, build(1), VersionEvent::Shared, 200).unwrap();
    db.record_version(id, build(1), VersionEvent::Shared, 900).unwrap();
    db.record_version(id, build(1), VersionEvent::Installed, 300).unwrap();
    db.record_version(id, build(1), VersionEvent::Installed, 500).unwrap();
    db.record_version(id, build(1), VersionEvent::Scanned, 400).unwrap();
    db.record_version(id, build(2), VersionEvent::Installed, 50).unwrap();
    let known = db.known_versions(id, 0, 10).unwrap();
    let first = known[0];
    assert_eq!(
        (first.first_seen, first.shared, first.installed, first.scanned),
        (100, Some(200), Some(500), Some(400))
    );
    assert_eq!(db.known_versions(id, 1, 10).unwrap()[0].build, build(2));
    assert_eq!(db.known_version(id, build(1)).unwrap(), Some(first));
    assert_eq!(db.known_version(id, build(3)).unwrap(), None);

    let peer = Some(DeviceId([5; 32]));
    assert!(db.record_claim(id, claim(VersionFact::Number("1.0".into()), None, 1)).unwrap());
    assert!(db.record_claim(id, claim(VersionFact::Number("1.1".into()), None, 2)).unwrap());
    assert!(!db.record_claim(id, claim(VersionFact::Number("1.0".into()), None, 1)).unwrap());
    db.record_claim(id, claim(VersionFact::Number("9".into()), peer, 1)).unwrap();
    db.record_claim(id, claim(VersionFact::Name("Mine".into()), None, 1)).unwrap();
    assert_eq!(db.claims(id, build(1)).unwrap().len(), 3);
    let empty = db.record_claim(id, claim(VersionFact::Name(" ".into()), None, 3));
    assert_eq!(empty.unwrap_err().kind(), ErrorKind::Malformed);
    db.withdraw_own_claims(id, build(1), Field::Number).unwrap();
    let left = db.claims(id, build(1)).unwrap();
    assert!(left.len() == 2 && left.iter().any(|c| c.contributor == peer));

    db.relate(id, newer(2, 1, RelationBasis::Person)).unwrap();
    db.relate(id, newer(3, 2, RelationBasis::Person)).unwrap();
    let cycle = db.relate(id, newer(1, 3, RelationBasis::Person));
    assert_eq!(cycle.unwrap_err().kind(), ErrorKind::Conflict);
    // Signed history outranks what a person said, and is stored.
    db.relate(id, newer(1, 2, RelationBasis::ReleaseHistory)).unwrap();
    let (graph, rejected) = db.version_graph(id).unwrap();
    assert_eq!(graph.relationship(build(1), build(2)), Relationship::Newer(RelationBasis::ReleaseHistory));
    assert_eq!(rejected, [newer(2, 1, RelationBasis::Person)]);
    db.unrelate(id, build(1), build(2), None).unwrap();
    assert!(db.version_graph(id).unwrap().1.is_empty());

    db.keep_version(id, build(2), false).unwrap();
    db.keep_version(id, build(1), false).unwrap();
    db.keep_version(id, build(1), true).unwrap();
    let kept = db.kept_versions(id).unwrap();
    assert_eq!((kept[0].build, kept[0].pinned, kept[0].installed), (build(1), true, Some(500)));
    db.forget_kept_version(id, build(1)).unwrap();
    assert_eq!(db.kept_versions(id).unwrap().len(), 1);
    assert_eq!(db.known_versions(id, 0, 10).unwrap().len(), 2, "history stays");
}

#[test]
fn nobody_can_crowd_out_the_others() {
    let (_dir, db) = database();
    let id = collection(&db);
    let person = |n: u8| Some(DeviceId([n; 32]));
    let from_file = |n: usize, contributor| {
        let source = MetadataSource::Launcher(format!("launcher {n}"));
        VersionClaim { source, ..claim(VersionFact::Number("1".into()), contributor, 1) }
    };
    db.batch(|| {
        for n in 0..50 {
            assert!(db.record_claim(id, from_file(n, person(1)))?);
        }
        let more = db.record_claim(id, from_file(50, person(1)));
        assert_eq!(more.unwrap_err().kind(), ErrorKind::LimitExceeded);
        assert!(db.record_claim(id, from_file(0, person(2)))?, "somebody else still can");
        for helper in 3..12 {
            (0..50).for_each(|n| drop(db.record_claim(id, from_file(n, person(helper)))));
        }
        let others = db.claims(id, build(1))?.len();
        assert_eq!(others, 500, "all others together are limited as well");
        assert!(db.record_claim(id, claim(VersionFact::Name("Mine".into()), None, 1))?, "and this device still can");
        Ok(())
    })
    .unwrap();

    let far = |n: u32| BuildId(udm_core::ContentHash::of(&n.to_le_bytes()).0);
    let said = |n: u32, contributor| BuildRelation {
        subject: far(n + 1),
        object: far(n),
        contributor,
        ..newer(1, 2, RelationBasis::Person)
    };
    let flood: Vec<BuildRelation> = (0..2_001).map(|n| said(n, person(1))).collect();
    assert_eq!(db.relate_all(id, flood.clone()).unwrap_err().kind(), ErrorKind::LimitExceeded);
    assert!(db.relate_all(id, flood[..2_000].to_vec()).unwrap().is_empty());
    assert_eq!(db.relate(id, said(5_000, person(1))).unwrap_err().kind(), ErrorKind::LimitExceeded);
    db.relate(id, said(5_000, None)).unwrap();
    let (graph, rejected) = db.version_graph(id).unwrap();
    assert!(rejected.is_empty());
    assert_eq!(graph.relationship(far(2_000), far(0)), Relationship::Newer(RelationBasis::Person));

    let fill = |table: &str, count: i64| {
        let query = format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2) INSERT INTO {table} FROM n"
        );
        db.write(|tx| tx.execute(&query, rusqlite::params![id.0.as_bytes(), count]).map_err(crate::db::sql)).unwrap();
    };
    fill("versions SELECT ?1, randomblob(32), 1, NULL, NULL, NULL", 20_000);
    let heard = db.record_version(id, build(1), VersionEvent::Seen, 1);
    assert_eq!(heard.unwrap_err().kind(), ErrorKind::LimitExceeded);
    db.record_version(id, build(1), VersionEvent::Installed, 1).unwrap();
    db.record_version(id, build(1), VersionEvent::Seen, 1).unwrap();
    fill("releases SELECT randomblob(16), ?1, zeroblob(32), i, zeroblob(32), x'', zeroblob(32), x''", 10_000);
    let release = StoredRelease {
        id: ReleaseId::new(),
        collection: id,
        publisher: DeviceId([0; 32]),
        sequence: 20_000,
        build: build(1),
        signed: signed("x"),
    };
    assert_eq!(db.put_release(&release).unwrap_err().kind(), ErrorKind::LimitExceeded);
    assert!(db.put_release(&StoredRelease { publisher: DeviceId([1; 32]), ..release }).unwrap());
}

#[test]
fn many_statements_at_once_are_sorted_out() {
    let (_dir, db) = database();
    let id = collection(&db);
    let later = |relation: BuildRelation| BuildRelation { recorded_unix: 9, ..relation };
    let new = vec![
        later(newer(1, 3, RelationBasis::Person)),
        newer(2, 1, RelationBasis::Person),
        newer(3, 2, RelationBasis::Person),
        newer(4, 5, RelationBasis::ReleaseHistory),
        newer(5, 4, RelationBasis::Person),
    ];
    let rejected = db.relate_all(id, new).unwrap();
    assert_eq!(rejected, [newer(5, 4, RelationBasis::Person), later(newer(1, 3, RelationBasis::Person))]);
    let (graph, contradicted) = db.version_graph(id).unwrap();
    assert!(contradicted.is_empty() && graph.relations().len() == 3);
    assert_eq!(graph.relationship(build(3), build(1)), Relationship::Newer(RelationBasis::Person));
}

#[test]
fn releases_and_group_logs_detect_forks() {
    let (_dir, db) = database();
    let id = collection(&db);
    let release = StoredRelease {
        id: ReleaseId::new(),
        collection: id,
        publisher: DeviceId([1; 32]),
        sequence: 4,
        build: build(1),
        signed: signed("first"),
    };
    assert!(db.put_release(&release).unwrap());
    assert!(!db.put_release(&release).unwrap());
    let fork = StoredRelease { id: ReleaseId::new(), signed: signed("second"), ..release.clone() };
    assert_eq!(db.put_release(&fork).unwrap_err().kind(), ErrorKind::Conflict);
    let reused = StoredRelease { sequence: 5, ..release.clone() };
    assert_eq!(db.put_release(&reused).unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(db.release(release.id).unwrap().unwrap(), release);
    assert_eq!(db.releases(id, 0, 10).unwrap(), [release]);
    assert_eq!(db.latest_sequence(id, DeviceId([1; 32])).unwrap(), Some(4));
    assert_eq!(db.latest_sequence(id, DeviceId([2; 32])).unwrap(), None);

    let group = GroupId::new();
    let gap = db.append_group_entry(group, 1, &signed("b"));
    assert_eq!(gap.unwrap_err().kind(), ErrorKind::MissingData);
    db.append_group_entry(group, 0, &signed("a")).unwrap();
    db.append_group_entry(group, 1, &signed("b")).unwrap();
    db.append_group_entry(group, 0, &signed("a")).unwrap();
    let forked = db.append_group_entry(group, 0, &signed("z"));
    assert_eq!(forked.unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(db.group_entries(group, 1, 10).unwrap(), [signed("b")]);
    assert_eq!(db.group_ids().unwrap(), [group]);
    let short = SignedBytes { signature: vec![0; 3], ..signed("c") };
    assert_eq!(db.append_group_entry(group, 2, &short).unwrap_err().kind(), ErrorKind::LimitExceeded);
    db.remove_group(group).unwrap();
    assert!(db.group_entries(group, 0, 10).unwrap().is_empty());
}

#[test]
fn devices_offers_and_job_history() {
    let (_dir, db) = database();
    let id = collection(&db);
    let (a, b) = (DeviceId([1; 32]), DeviceId([2; 32]));
    let device = Device { id: a, name: "Alex".into(), friend: true, blocked: false, last_seen: Some(50) };
    db.save_device(&device).unwrap();
    db.save_device(&Device { blocked: true, last_seen: None, ..device.clone() }).unwrap();
    let stored = db.device(a).unwrap().unwrap();
    assert!(stored.blocked && stored.last_seen == Some(50));
    assert_eq!(db.devices(0, 10).unwrap(), [stored]);

    db.set_offers(id, a, &[build(1), build(2)], 10).unwrap();
    db.set_offers(id, b, &[build(2)], 20).unwrap();
    let offers = db.offers(id).unwrap();
    assert_eq!(offers.len(), 2);
    assert_eq!(offers[1].1.iter().map(|o| o.device).collect::<Vec<_>>(), [b, a]);
    db.set_offers(id, a, &[], 30).unwrap();
    assert_eq!(db.offers(id).unwrap().len(), 1);
    let friend = SharedWith::Friend(b);
    db.share_with(id, friend).unwrap();
    db.share_with(id, SharedWith::Friend(a)).unwrap();
    assert_eq!(db.collections_shared_with(friend).unwrap(), [id]);
    db.remove_device(b).unwrap();
    assert!(db.offers(id).unwrap().is_empty());
    assert!(db.collections_shared_with(friend).unwrap().is_empty(), "adding the friend again gives no access");
    assert_eq!(db.shared_with(id).unwrap(), [SharedWith::Friend(a)]);

    let job = |n| JobRecord {
        id: JobId::new(),
        kind: "scan".into(),
        subject: "Game".into(),
        collection: Some(id),
        outcome: "done".into(),
        started: n,
        finished: n,
    };
    db.batch(|| (0..i64::from(JOB_HISTORY_LIMIT) + 5).try_for_each(|n| db.record_job(&job(n)))).unwrap();
    let history = db.job_history().unwrap();
    assert_eq!(history.len(), JOB_HISTORY_LIMIT as usize);
    assert_eq!(history.last().unwrap().finished, 5);
    db.clear_job_history().unwrap();
    assert!(db.job_history().unwrap().is_empty());
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    theme: Theme,
    text: String,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
enum Theme {
    #[default]
    System,
    Dark,
}

#[test]
fn settings_of_a_newer_app_are_not_lost() {
    let (_dir, db) = database();
    assert_eq!(db.load_settings::<Settings>().unwrap(), Settings::default());
    db.set_setting_raw_for_test(7, r#"{"theme":"Sepia","text":"hello","added_later":[1,2]}"#);
    let mut settings: Settings = db.load_settings().unwrap();
    assert_eq!(settings, Settings { theme: Theme::System, text: "hello".into() });
    settings.text = "changed".into();
    db.save_settings(&settings).unwrap();
    let raw = || {
        db.read(|c| c.query_row("SELECT json FROM settings", [], |r| r.get::<_, String>(0)).map_err(crate::db::sql))
            .unwrap()
    };
    let value: serde_json::Value = serde_json::from_str(&raw()).unwrap();
    assert_eq!(value, serde_json::json!({"theme":"Sepia","text":"changed","added_later":[1,2]}));
    settings.theme = Theme::Dark;
    db.save_settings(&settings).unwrap();
    assert_eq!(db.load_settings::<Settings>().unwrap(), settings);
    assert!(raw().contains("added_later"));
    let version = db.read(|c| crate::repo::optional(c, "SELECT version FROM settings", [], |r| r.get(0))).unwrap();
    assert_eq!(version, Some(7), "still marked as written by the newer app");
}

#[test]
fn a_collection_goes_on_under_the_id_of_a_shared_one_with_everything_it_has() {
    let (dir, db) = database();
    let store = std::sync::Arc::new(crate::ChunkStore::open(&dir.path().join("history"), &db).unwrap());
    let (old, new) = (collection(&db), collection(&db));
    let installation = Installation {
        id: InstallationId::new(),
        collection: old,
        root: dir.path().join("game"),
        scope: udm_core::scope::TrackedScope::default(),
        chunking: ChunkingParams::DEFAULT,
        origin: None,
        base_build: None,
        active_profile: None,
        applied_build: None,
        given_build: None,
        last_scan: None,
        last_check: None,
    };
    db.save_installation(&installation).unwrap();
    db.record_version(old, build(1), VersionEvent::Installed, 20).unwrap();
    db.record_version(new, build(1), VersionEvent::Seen, 10).unwrap();
    db.record_version(new, build(2), VersionEvent::Seen, 30).unwrap();
    let friend = DeviceId([9; 32]);
    let claim = |name: &str, contributor, source| VersionClaim {
        build: build(1),
        fact: VersionFact::Name(name.into()),
        source,
        confidence: Confidence::UserConfirmed,
        contributor,
        recorded_unix: 1,
    };
    db.record_claim(old, claim("mine", None, MetadataSource::Person)).unwrap();
    db.record_claim(new, claim("theirs", Some(friend), MetadataSource::Person)).unwrap();
    db.record_claim(new, claim("released", Some(friend), MetadataSource::Release)).unwrap();
    db.keep_version(old, build(1), true).unwrap();
    db.share_with(old, SharedWith::Friend(friend)).unwrap();
    let profile = db.create_profile(old, "with extras", &[]).unwrap();
    db.set_installed_state(installation.id, Some(build(1)), Some(profile), Some(build(1)), None).unwrap();

    let blob = |bytes: &[u8]| udm_core::BlobRef { hash: udm_core::ContentHash::of(bytes), len: bytes.len() as u32 };
    let chunk = blob(b"kept bytes");
    udm_core::BlobSink::put(&*store, &chunk, b"kept bytes").unwrap();
    store.set_owner_blobs(crate::Owner::Version { collection: old, build: build(1) }, &[chunk]).unwrap();
    store.set_owner_blobs(crate::Owner::ProfileOriginals(old), &[chunk]).unwrap();

    db.set_keep_copy(old, true).unwrap();
    let gathered = udm_core::TransactionId::new();
    store.set_owner_blobs(crate::Owner::Transaction(gathered), &[chunk]).unwrap();
    db.gather_safety_copy(old, build(1), gathered).unwrap();
    assert!(db.finish_safety_copy(old, build(1)).unwrap());
    db.gather_safety_copy(old, build(2), gathered).unwrap();

    db.change_collection_id(old, new).unwrap();
    assert!(db.collection(old).unwrap().is_none());
    let gathering = Some((build(2), gathered));
    let copy = SafetyCopy { keep: true, copied: Some(build(1)), before: None, gathering };
    assert_eq!((db.safety_copy(old).unwrap(), db.safety_copy(new).unwrap()), (SafetyCopy::default(), copy));
    let moved = db.installations_of(new).unwrap();
    assert_eq!((moved[0].id, moved[0].active_profile), (installation.id, Some(profile)));
    let known = db.known_version(new, build(1)).unwrap().unwrap();
    assert_eq!((known.first_seen, known.installed), (10, Some(20)));
    assert!(db.known_version(new, build(2)).unwrap().is_some(), "what was heard of stays");
    assert_eq!(db.claims(new, build(1)).unwrap().len(), 3);
    assert!(db.kept_versions(new).unwrap()[0].pinned);
    assert_eq!(db.shared_with(new).unwrap(), [SharedWith::Friend(friend)]);
    assert_eq!(db.profiles(new).unwrap().len(), 1);
    let report = store.collect_garbage(false, &udm_core::OpContext::detached()).unwrap();
    assert_eq!(report.removed_chunks, 0, "the kept chunk still has its owners");
    let owners = [crate::Owner::Version { collection: new, build: build(1) }, crate::Owner::ProfileOriginals(new)];
    assert!(store.freed_by_releasing(&owners, &[]).unwrap() > 0, "they belong to the new id now");

    db.withdraw_order_by(new, friend).unwrap();
    assert_eq!(db.claims(new, build(1)).unwrap().len(), 3, "what versions are called has nothing to do with it");
    db.withdraw_statements_by(new, friend).unwrap();
    let left = db.claims(new, build(1)).unwrap();
    assert_eq!(left.len(), 2, "own statements and releases stay");
    assert!(left.iter().all(|c| c.fact != VersionFact::Name("theirs".into())));

    let other = collection(&db);
    db.save_installation(&Installation {
        id: InstallationId::new(),
        collection: other,
        root: dir.path().join("b"),
        ..installation
    })
    .unwrap();
    assert_eq!(db.change_collection_id(other, new).unwrap_err().kind(), ErrorKind::Conflict);
}

#[test]
fn a_later_release_corrects_the_earlier_one_of_the_same_build() {
    let (_dir, db) = database();
    let (id, publisher, other) = (collection(&db), DeviceId([7; 32]), DeviceId([8; 32]));
    for n in 1..=4 {
        db.record_version(id, build(n), VersionEvent::Seen, 500).unwrap();
    }
    let claim = |contributor, fact, at| VersionClaim {
        build: build(3),
        fact,
        source: MetadataSource::Release,
        confidence: Confidence::Official,
        contributor: Some(contributor),
        recorded_unix: at,
    };
    let follows = |contributor, subject, object, at| BuildRelation {
        subject: build(subject),
        kind: RelationKind::NewerThan,
        object: build(object),
        basis: RelationBasis::ReleaseHistory,
        contributor: Some(contributor),
        recorded_unix: at,
    };
    let date = VersionFact::ReleaseDate(udm_core::CalendarDate::new(2024, 3, 5).unwrap());
    let number = |text: &str| VersionFact::Number(text.into());
    let apply = |by, at, claims, relations| db.apply_release(id, build(3), Some(by), at, claims, relations).unwrap();

    let first = || vec![claim(publisher, number("1.0"), 100), claim(publisher, date.clone(), 100)];
    assert!(apply(publisher, 100, first(), vec![follows(publisher, 3, 1, 100)]));
    assert!(!apply(publisher, 100, first(), vec![follows(publisher, 3, 1, 100)]), "the same again is no news");
    assert!(apply(other, 90, vec![claim(other, number("1.0b"), 90)], Vec::new()));
    let known = db.known_version(id, build(3)).unwrap().unwrap();
    assert_eq!((known.first_seen, known.shared), (500, Some(90)), "when it was shared, not when it was seen");

    // The correction has another number, no date, and another predecessor.
    assert!(apply(publisher, 200, vec![claim(publisher, number("1.1"), 200)], vec![follows(publisher, 3, 2, 200)]));
    let said: Vec<_> = db.claims(id, build(3)).unwrap().into_iter().map(|c| (c.contributor, c.fact)).collect();
    assert_eq!(said, [(Some(other), number("1.0b")), (Some(publisher), number("1.1"))]);
    let graph = db.version_graph(id).unwrap().0;
    assert!(matches!(graph.relationship(build(3), build(2)), Relationship::Newer(_)));
    assert!(matches!(graph.relationship(build(3), build(1)), Relationship::Unknown));
    assert_eq!(db.known_version(id, build(3)).unwrap().unwrap().shared, Some(90));

    // What contradicts another publisher's history is left out, every time.
    db.relate(id, follows(other, 4, 3, 50)).unwrap();
    let wrong = || vec![follows(publisher, 3, 4, 300)];
    assert!(apply(publisher, 300, vec![claim(publisher, number("1.1"), 200)], wrong()));
    assert!(!apply(publisher, 300, vec![claim(publisher, number("1.1"), 200)], wrong()));
    let graph = db.version_graph(id).unwrap().0;
    assert!(matches!(graph.relationship(build(4), build(3)), Relationship::Newer(_)));
}
