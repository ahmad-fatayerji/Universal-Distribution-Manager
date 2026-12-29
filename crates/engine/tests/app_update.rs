//! App updates through the engine, against a release served on this computer.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use ed25519_dalek::SigningKey;
use semver::Version;
use udm_api::Channel as Follow;
use udm_api::{AppUpdatePolicy, AppUpdateState, Backend, ErrorKind, JobKind, JobState, Settings};
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::{TestEngine, wait_for};
use udm_engine::{AppStart, EngineConfig};
use udm_updater::{Channel, ReleaseManifest, UPDATER_EXE, digest_file, pack, seal_release};

#[derive(Clone, Default)]
struct Server {
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// The names of the files that were asked for.
    requests: Arc<Mutex<Vec<String>>>,
    url: String,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/releases", listener.local_addr().unwrap());
        let server = Self { url, ..Self::default() };
        let shared = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let Some(Ok(request)) = lines.next() else { continue };
                let _ = lines.map_while(Result::ok).take_while(|line| !line.is_empty()).count();
                let name = request.split(' ').nth(1).unwrap().rsplit('/').next().unwrap().to_owned();
                shared.requests.lock().unwrap().push(name.clone());
                let response = match shared.files.lock().unwrap().get(&name) {
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    Some(body) => {
                        let length = body.len();
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
                        [head.as_bytes(), body].concat()
                    }
                };
                // The client may hang up first.
                let _ = stream.write_all(&response);
            }
        });
        server
    }

    fn requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// Publishes version 2.0.0, signed with `key`.
    fn publish(&self, key: &SigningKey) {
        self.publish_version(key, "2.0.0", Channel::Stable);
    }

    fn publish_version(&self, key: &SigningKey, version: &str, channel: Channel) {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("program");
        fs::create_dir_all(&program).unwrap();
        Tree::new().file("udm.exe", random_bytes(1, 20_000)).write_to(&program);
        let name = format!("udm-{version}.udmapp");
        let bundle = temp.path().join(&name);
        pack(&program, &bundle).unwrap();
        let artifact = digest_file(&bundle).unwrap();
        let manifest = ReleaseManifest::new(Version::parse(version).unwrap(), channel, "Faster.".into(), artifact);
        let mut files = self.files.lock().unwrap();
        files.insert(channel.file_name(), seal_release(&manifest, key).unwrap());
        files.insert(name, fs::read(bundle).unwrap());
    }
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn public(key: &SigningKey) -> String {
    key.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An installation beside the app's data, with an updater that can be copied.
fn configure(config: &mut EngineConfig, server: &Server) {
    let install = config.data_dir.with_file_name("Programs").join("UDM");
    fs::create_dir_all(&install).unwrap();
    fs::write(install.join(UPDATER_EXE), "updater").unwrap();
    config.app_update.install_dir = Some(install);
    config.app_update.release_keys = Some(public(&key()));
    config.app_update.source = Some(server.url.clone());
}

fn engine(server: &Server) -> TestEngine {
    TestEngine::with(|config| {
        configure(config, server);
        config.background = false;
    })
}

fn state(t: &TestEngine) -> AppUpdateState {
    t.engine.app_update().unwrap().state
}

fn set_policy(t: &TestEngine, app_updates: AppUpdatePolicy) {
    let settings = Settings { app_updates, ..t.engine.settings().unwrap() };
    t.engine.save_settings(settings).unwrap();
}

#[test]
fn a_build_without_keys_has_no_channel_and_asks_nobody() {
    let server = Server::start();
    server.publish(&key());
    let t = TestEngine::with(|config| {
        configure(config, &server);
        config.app_update.release_keys = Some(String::new());
    });
    set_policy(&t, AppUpdatePolicy::Download);
    let status = t.engine.app_update().unwrap();
    assert_eq!((status.state, status.last_checked), (AppUpdateState::NotConfigured, None));
    for refused in [t.engine.check_for_app_update(), t.engine.install_app_update()] {
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::NotPossible);
    }
    assert!(matches!(t.engine.confirm_started().unwrap(), AppStart::Normal));
    t.engine.close();
    assert!(t.engine.app_handoff().is_none());
    assert_eq!(server.requests(), 0);
}

#[test]
fn a_release_is_announced_downloaded_on_request_and_handed_over() {
    let server = Server::start();
    server.publish(&key());
    let mut t = engine(&server);
    assert!(matches!(t.engine.confirm_started().unwrap(), AppStart::Normal));
    assert_eq!(state(&t), AppUpdateState::UpToDate);
    assert_eq!(t.engine.app_update().unwrap().last_checked, None);
    assert_eq!(server.requests(), 0, "nothing by itself without background work");

    t.done(t.engine.check_for_app_update().unwrap());
    let AppUpdateState::Available { version, notes, bytes } = state(&t) else { panic!("{:?}", state(&t)) };
    assert_eq!((version.as_str(), notes.as_str()), ("2.0.0", "Faster."));
    assert!(bytes > 0);
    assert!(t.engine.app_update().unwrap().last_checked.is_some());
    let asked = server.requests.lock().unwrap().clone();
    assert!(!asked.iter().any(|name| name.ends_with(".udmapp")), "only a description was fetched: {asked:?}");
    assert!(t.engine.app_handoff().is_none());

    t.done(t.engine.install_app_update().unwrap());
    let ready = AppUpdateState::ReadyToInstall { version: "2.0.0".into(), notes: "Faster.".into() };
    assert_eq!(state(&t), ready);
    t.reopen();
    assert_eq!(state(&t), ready, "also after a restart");
    let requests = server.requests();
    t.done(t.engine.install_app_update().unwrap());
    assert_eq!(server.requests(), requests, "it is here already");
    t.engine.close();
    let command = t.engine.app_handoff().expect("an update is waiting");
    let arguments: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(arguments[..2], ["apply", "--install"]);
    assert!(command.get_program().to_string_lossy().ends_with(UPDATER_EXE));
}

#[test]
fn the_settings_decide_what_happens_by_itself() {
    let server = Server::start();
    server.publish(&key());
    let mut t = TestEngine::with(|config| {
        configure(config, &server);
        config.background = false;
    });
    set_policy(&t, AppUpdatePolicy::Download);
    assert_eq!(server.requests(), 0);
    t.config.background = true;
    t.reopen();
    wait_for("the app to fetch the release", || {
        matches!(state(&t), AppUpdateState::ReadyToInstall { .. }).then_some(())
    });
    assert!(t.engine.jobs().unwrap().iter().all(|job| job.kind != JobKind::AppUpdate || job.state.is_active()));
    // No longer wanted: what was only fetched in advance is not installed.
    set_policy(&t, AppUpdatePolicy::Never);
    assert!(matches!(state(&t), AppUpdateState::Available { .. }), "nor is that promised: {:?}", state(&t));
    let asked = server.requests();
    t.reopen();
    assert_eq!(server.requests(), asked, "Never means no checks by itself");
    t.engine.close();
    assert!(t.engine.app_handoff().is_none());
    // Unless the user says so, which needs no second download.
    t.reopen();
    t.done(t.engine.install_app_update().unwrap());
    assert!(matches!(state(&t), AppUpdateState::ReadyToInstall { .. }));
    assert_eq!(server.requests(), asked);
    t.engine.close();
    assert!(t.engine.app_handoff().is_some());
}

#[test]
fn a_release_that_is_not_signed_by_us_is_refused() {
    let server = Server::start();
    server.publish(&SigningKey::from_bytes(&[8; 32]));
    let t = engine(&server);
    let JobState::Failed(failure) = t.finish(t.engine.check_for_app_update().unwrap()) else {
        panic!("it must fail");
    };
    assert_eq!(failure.kind, ErrorKind::Corrupted);
    assert_eq!(state(&t), AppUpdateState::UpToDate);

    server.files.lock().unwrap().clear();
    let JobState::Failed(failure) = t.finish(t.engine.check_for_app_update().unwrap()) else {
        panic!("it must fail");
    };
    assert_eq!(failure.kind, ErrorKind::Network);
}

/// Without a choice it depends on the version of this build, which is an early
/// one from time to time.
#[test]
fn early_versions_are_offered_to_who_has_one_or_asks_for_them() {
    let server = Server::start();
    server.publish(&key());
    server.publish_version(&key(), "2.1.0-beta.1", Channel::Beta);
    let t = engine(&server);
    let offered = |t: &TestEngine| {
        t.done(t.engine.check_for_app_update().unwrap());
        match state(t) {
            AppUpdateState::Available { version, .. } => version,
            other => panic!("{other:?}"),
        }
    };
    let follow = |t: &TestEngine, choice| {
        let settings = Settings { app_channel: choice, ..t.engine.settings().unwrap() };
        t.engine.save_settings(settings).unwrap();
    };
    assert_eq!(t.engine.settings().unwrap().app_channel, None);
    let early = !Version::parse(&t.engine.app_update().unwrap().current).unwrap().pre.is_empty();
    assert_eq!(t.engine.app_update().unwrap().early, early);
    assert_eq!(offered(&t), if early { "2.1.0-beta.1" } else { "2.0.0" });

    follow(&t, Some(Follow::Development));
    assert!(t.engine.app_update().unwrap().early);
    assert_eq!(offered(&t), "2.1.0-beta.1");
    // As stored by an earlier build.
    follow(&t, Some(Follow::Nightly));
    assert_eq!(offered(&t), "2.1.0-beta.1");

    follow(&t, Some(Follow::Stable));
    assert!(!t.engine.app_update().unwrap().early);
    assert_eq!(state(&t), AppUpdateState::UpToDate, "what was found as early is not promised any more");
    assert_eq!(offered(&t), "2.0.0");
}
