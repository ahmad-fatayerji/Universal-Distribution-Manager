//! The bundle for a bug report, from an engine that has done things.

use std::fs;

use udm_api::{Backend, Settings};
use udm_core::testkit::Tree;
use udm_engine::testing::TestEngine;

#[test]
fn a_bundle_tells_what_happened_without_telling_who_or_where() {
    let t = TestEngine::new();
    let folder = t.folder("Very Secret Project", &Tree::new().file("Letters to Eve/private name.dat", "x"));
    let id = t.add(&folder);
    let settings = Settings {
        history_folder: Some(t.path("My History Place")),
        custom_relay: Some("https://relay.my-home.example".into()),
        ..t.engine.settings().unwrap()
    };
    t.engine.save_settings(settings).unwrap();
    // A failed task, whose message names the folder.
    fs::remove_dir_all(&folder).unwrap();
    t.finish(t.engine.check_files(id).unwrap());
    let logs = t.config.cache_dir.join("logs");
    fs::create_dir_all(&logs).unwrap();
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "nobody".into());
    let computer = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "nothing".into());
    let line = format!(
        "WARN {user} on {computer}: could not read {} at 192.168.7.13 (Very Secret Project)\n\
         WARN Letters to Eve/private name.dat changed since it was scanned\n",
        folder.join("Letters to Eve").join("private name.dat").display()
    );
    fs::write(logs.join("udm.log"), line).unwrap();

    let output = t.path("report.txt");
    t.engine.export_diagnostics(&output).unwrap();
    let report = fs::read_to_string(&output).unwrap();
    for expected in [
        "UDM 0.",
        "== Settings ==",
        "1: 1 files",
        "check ",
        "WARN <user> on <computer>: could not read",
        "WARN <file> changed",
    ] {
        assert!(report.contains(expected), "{expected:?} is missing:\n{report}");
    }
    let temp = t.temp.path().display().to_string();
    let lower = report.to_lowercase();
    for secret in [
        temp.as_str(),
        "very secret",
        "private name",
        "letters",
        "eve/",
        "my history",
        "my-home",
        "192.168",
        &user,
        &computer,
    ] {
        assert!(!lower.contains(&secret.to_lowercase()), "{secret:?} is in:\n{report}");
    }
    assert!(!t.path("report.txt.part").exists());
    assert!(t.engine.export_diagnostics(&t.path("no such folder").join("r.txt")).is_err());
}
