//! End to end: a release served over local HTTP is checked, downloaded,
//! verified and installed.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use semver::Version;
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{CancelToken, ErrorKind, OpContext};
use udm_updater::*;

#[derive(Default)]
struct Served {
    /// By the path below the releases, so that the folder matters.
    files: HashMap<String, Vec<u8>>,
    /// Answer 500 for every path that starts like this.
    broken: Option<&'static str>,
    /// Byte ranges the client asked for.
    ranges: Vec<u64>,
    requests: usize,
    /// Send only this many bytes of the next artifact response, then hang up.
    cut: Option<usize>,
    ignore_range: bool,
}

#[derive(Clone)]
struct Server {
    state: Arc<Mutex<Served>>,
    url: String,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/releases", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(Served::default()));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let Some(Ok(request)) = lines.next() else { continue };
                let mut from = None;
                for line in lines.map_while(Result::ok).take_while(|l| !l.is_empty()) {
                    if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = range.trim_end_matches('-').parse::<u64>().ok();
                    }
                }
                let name = request.split(' ').nth(1).unwrap().strip_prefix("/releases/").unwrap().to_owned();
                let mut served = shared.lock().unwrap();
                served.requests += 1;
                served.ranges.extend(from);
                let from = from.filter(|_| !served.ignore_range);
                let cut = if name.ends_with(".udmapp") { served.cut.take() } else { None };
                let broken = served.broken.is_some_and(|start| name.starts_with(start));
                let response = match served.files.get(&name) {
                    _ if broken => b"HTTP/1.1 500 Down\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    Some(body) => {
                        let start = from.map_or(0, |f| f as usize);
                        let part = &body[start.min(body.len())..];
                        let status = match from {
                            Some(f) => format!("206 Partial Content\r\nContent-Range: bytes {f}-/{}", body.len()),
                            None => "200 OK".into(),
                        };
                        let head =
                            format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", part.len());
                        [head.as_bytes(), &part[..cut.unwrap_or(part.len()).min(part.len())]].concat()
                    }
                };
                drop(served);
                // The client may hang up first.
                let _ = stream.write_all(&response);
            }
        });
        Self { state, url }
    }

    fn put(&self, name: &str, bytes: Vec<u8>) {
        self.state.lock().unwrap().files.insert(name.into(), bytes);
    }

    fn file(&self, name: &str) -> Vec<u8> {
        self.state.lock().unwrap().files[name].clone()
    }
}

/// Laid out like the releases of a GitHub project.
const FINISHED: &str = "latest/download/udm-stable.release";
const EARLY: &str = "download/early/udm-beta.release";
const NAME: &str = "udm-2.0.0.udmapp";
const FILE: &str = "download/v2.0.0/udm-2.0.0.udmapp";

struct Fixture {
    _base: tempfile::TempDir,
    layout: Layout,
    server: Server,
    key: SigningKey,
}

fn old_app() -> Tree {
    Tree::new().file(APP_EXE, "old app").file(UPDATER_EXE, "old updater")
}

fn new_app() -> Tree {
    Tree::new().file(APP_EXE, random_bytes(1, 600_000)).file(UPDATER_EXE, "new updater").file("notes.txt", "n")
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn keys(key: &SigningKey) -> ReleaseKeys {
    let hex: String = key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    ReleaseKeys::parse(&hex).unwrap()
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

impl Fixture {
    fn new() -> Self {
        let base = tempfile::tempdir().unwrap();
        let layout = Layout::new(&base.path().join("UDM")).unwrap();
        old_app().write_to(layout.install());
        let fixture = Self { _base: base, layout, server: Server::start(), key: key(1) };
        fixture.publish("2.0.0", |_| {});
        fixture
    }

    /// Publishes a correctly signed release, after `change` edited it.
    fn publish(&self, number: &str, change: impl FnOnce(&mut ReleaseManifest)) {
        let work = tempfile::tempdir().unwrap();
        let bundle: PathBuf = work.path().join(format!("udm-{number}.udmapp"));
        pack(new_app().materialize().path(), &bundle).unwrap();
        let mut manifest =
            ReleaseManifest::new(version(number), Channel::Stable, "Faster.".into(), digest_file(&bundle).unwrap());
        change(&mut manifest);
        self.server.put(&format!("download/v{number}/udm-{number}.udmapp"), fs::read(&bundle).unwrap());
        let description = match manifest.channel {
            Channel::Stable => FINISHED,
            Channel::Beta => EARLY,
        };
        self.server.put(description, seal_release(&manifest, &self.key).unwrap());
    }

    fn publish_early(&self, number: &str) {
        self.publish(number, |m| m.channel = Channel::Beta);
    }

    /// What an installation of `current` that follows early versions is offered.
    fn offered_early(&self, current: &str) -> udm_core::Result<Option<String>> {
        let outcome = self.updater(keys(&self.key), current).check(Channel::Beta, false, &OpContext::detached())?;
        Ok(match outcome {
            CheckOutcome::Available(update) => Some(update.manifest.version.to_string()),
            _ => None,
        })
    }

    fn updater(&self, keys: ReleaseKeys, current: &str) -> Updater {
        let source = UpdateSource::new(&self.server.url).unwrap();
        Updater::new(keys, source, self.layout.clone(), version(current))
    }

    fn check(&self, current: &str) -> udm_core::Result<CheckOutcome> {
        self.updater(keys(&self.key), current).check(Channel::Stable, false, &OpContext::detached())
    }

    fn available(&self) -> AvailableUpdate {
        match self.check("1.0.0").unwrap() {
            CheckOutcome::Available(update) => *update,
            other => panic!("{other:?}"),
        }
    }

    fn download(&self) -> udm_core::Result<StagedUpdate> {
        self.updater(keys(&self.key), "1.0.0").download(&self.available(), &OpContext::detached())
    }

    fn apply(&self, current: &str, start: Start) -> udm_core::Result<Applied> {
        let current = version(current);
        let request = ApplyRequest {
            layout: &self.layout,
            keys: &keys(&self.key),
            current: &current,
            allow_downgrade: false,
            close_patience: Duration::ZERO,
            start_patience: Duration::from_millis(300),
        };
        let layout = self.layout.clone();
        apply(
            &request,
            move |program| {
                assert_eq!(program, layout.install().join(APP_EXE));
                match start {
                    Start::Fails => Err(std::io::Error::other("bad image")),
                    Start::Quarantined => {
                        fs::remove_file(program)?;
                        Err(std::io::Error::other("blocked"))
                    }
                    Start::Exits => Ok(Box::new(Fake { exited: true }) as Box<dyn Running>),
                    Start::Hangs => Ok(Box::new(Fake { exited: false })),
                    Start::Confirms => {
                        confirm_started(&layout, &version("2.0.0")).unwrap();
                        Ok(Box::new(Fake { exited: false }))
                    }
                }
            },
            &OpContext::detached(),
        )
    }

    fn installed(&self) -> Tree {
        Tree::read_from(self.layout.install())
    }
}

#[derive(Clone, Copy)]
enum Start {
    Confirms,
    Exits,
    Hangs,
    Fails,
    /// The program is deleted instead of started.
    Quarantined,
}

struct Fake {
    exited: bool,
}

impl Running for Fake {
    fn has_exited(&mut self) -> bool {
        self.exited
    }
    fn stop(&mut self) {
        self.exited = true;
    }
}

#[test]
fn a_valid_update_is_installed() {
    let fixture = Fixture::new();
    let update = fixture.available();
    assert_eq!(update.manifest.notes, "Faster.");
    assert!(!update.downgrade);
    let staged = fixture.download().unwrap();
    let command = fixture.updater(keys(&fixture.key), "1.0.0").handoff(&staged).unwrap();
    assert_eq!(command.get_program(), fixture.layout.work().join(UPDATER_EXE));
    assert_eq!(fixture.apply("1.0.0", Start::Confirms).unwrap(), Applied::Updated);
    assert_eq!(fixture.installed(), new_app());
    assert!(!fixture.layout.work().join("backup").exists());
    assert!(!fixture.layout.work().join("journal.json").exists());
    assert_eq!(fixture.check("2.0.0").unwrap(), CheckOutcome::UpToDate);
}

#[test]
fn a_version_that_does_not_confirm_is_replaced_by_the_old_one() {
    let fixture = Fixture::new();
    let old = version("1.0.0");
    for start in [Start::Exits, Start::Hangs, Start::Fails] {
        fixture.download().unwrap();
        assert_eq!(fixture.apply("1.0.0", start).unwrap(), Applied::Restored);
        assert_eq!(fixture.installed(), old_app());
        assert_eq!(confirm_started(&fixture.layout, &old).unwrap(), Startup::RolledBack(version("2.0.0")));
        assert_eq!(confirm_started(&fixture.layout, &old).unwrap(), Startup::Normal);
        // Otherwise automatic updates would try the same thing for ever.
        assert!(fixture.available().failed_before);
    }
    fixture.publish("2.0.1", |_| {});
    assert!(!fixture.available().failed_before);
    fixture.publish("2.0.0", |_| {});
    let allowed = fixture.updater(keys(&fixture.key), "1.0.0").check(Channel::Stable, true, &OpContext::detached());
    let CheckOutcome::Available(update) = allowed.unwrap() else { panic!("a repeated attempt is possible") };
    fixture.updater(keys(&fixture.key), "1.0.0").download(&update, &OpContext::detached()).unwrap();
    assert_eq!(fixture.apply("1.0.0", Start::Confirms).unwrap(), Applied::Updated);
    assert_eq!(confirm_started(&fixture.layout, &version("2.0.0")).unwrap(), Startup::Normal);
}

#[test]
fn a_running_program_is_left_alone() {
    let fixture = Fixture::new();
    fixture.download().unwrap();
    let mut options = fs::OpenOptions::new();
    options.read(true);
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
    let _running = options.open(fixture.layout.install().join(APP_EXE)).unwrap();
    assert_eq!(fixture.apply("1.0.0", Start::Confirms).unwrap_err().kind(), ErrorKind::FileInUse);
    assert_eq!(fixture.installed(), old_app());
}

#[test]
fn nothing_is_requested_without_a_release_key() {
    let fixture = Fixture::new();
    let updater = fixture.updater(ReleaseKeys::default(), "1.0.0");
    let outcome = updater.check(Channel::Stable, false, &OpContext::detached()).unwrap();
    assert_eq!(outcome, CheckOutcome::NotConfigured);
    assert_eq!(fixture.server.state.lock().unwrap().requests, 0);
    let error = updater.download(&fixture.available(), &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unauthorized);
}

#[test]
fn bad_signatures_and_wrong_keys_are_refused() {
    let fixture = Fixture::new();
    let unauthorized = |result: udm_core::Result<CheckOutcome>| {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Unauthorized);
    };
    let other = fixture.updater(keys(&key(2)), "1.0.0");
    unauthorized(other.check(Channel::Stable, false, &OpContext::detached()));

    let mut edited = fixture.server.file(FINISHED);
    let at = edited.windows(5).position(|w| w == b"2.0.0").unwrap();
    edited[at] = b'3';
    fixture.server.put(FINISHED, edited.clone());
    unauthorized(fixture.check("1.0.0"));
    for signature in [&b"00".repeat(64)[..], b"junk", b""] {
        let after = edited.iter().position(|&b| b == b'\n').unwrap();
        fixture.server.put(FINISHED, [signature, &edited[after..]].concat());
        unauthorized(fixture.check("1.0.0"));
    }
    fixture.server.put(FINISHED, b"no line break".to_vec());
    unauthorized(fixture.check("1.0.0"));

    fixture.server.put(FINISHED, vec![b' '; 300_000]);
    assert_eq!(fixture.check("1.0.0").unwrap_err().kind(), ErrorKind::LimitExceeded);
}

#[test]
fn downgrades_replays_and_other_channels_are_refused() {
    let fixture = Fixture::new();
    assert_eq!(fixture.check("3.0.0").unwrap_err().kind(), ErrorKind::Conflict);
    let updater = fixture.updater(keys(&fixture.key), "3.0.0");
    let asked = updater.check(Channel::Stable, true, &OpContext::detached()).unwrap();
    assert!(matches!(asked, CheckOutcome::Available(update) if update.downgrade));

    let older = fixture.server.file(FINISHED);
    fixture.publish("2.5.0", |_| {});
    assert!(matches!(fixture.check("1.0.0").unwrap(), CheckOutcome::Available(_)));
    fixture.server.put(FINISHED, older.clone());
    assert_eq!(fixture.check("1.0.0").unwrap_err().kind(), ErrorKind::Conflict);

    // A validly signed finished release offered as an early one, and the other
    // way round.
    fixture.server.put(EARLY, older);
    let error = fixture.offered_early("1.0.0").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unauthorized);
    fixture.publish_early("3.0.0-beta.1");
    let early = fixture.server.file(EARLY);
    fixture.server.put(FINISHED, early);
    assert_eq!(fixture.check("1.0.0").unwrap_err().kind(), ErrorKind::Unauthorized);

    fixture.publish("9.0.0", |m| m.minimum_version = Some(version("5.0.0")));
    assert_eq!(fixture.check("1.0.0").unwrap_err().kind(), ErrorKind::IncompatibleBase);
}

#[test]
fn who_follows_early_versions_is_offered_the_newer_of_both() {
    let fixture = Fixture::new();
    let offered = |current| fixture.offered_early(current).unwrap();
    // Nothing early exists yet.
    assert_eq!(offered("1.0.0").as_deref(), Some("2.0.0"));

    fixture.publish_early("2.1.0-beta.9");
    assert_eq!(offered("2.0.0").as_deref(), Some("2.1.0-beta.9"));
    assert!(matches!(fixture.check("2.0.0").unwrap(), CheckOutcome::UpToDate), "the finished channel");
    // Ten is after nine.
    fixture.publish_early("2.1.0-beta.10");
    assert_eq!(offered("2.1.0-beta.9").as_deref(), Some("2.1.0-beta.10"));
    assert_eq!(offered("2.1.0-beta.10"), None);
    // The finished version is newer than all of its early ones.
    fixture.publish("2.1.0", |_| {});
    assert_eq!(offered("2.1.0-beta.10").as_deref(), Some("2.1.0"));
    assert_eq!(offered("2.1.0"), None);

    // One that was found can still be downloaded when the next is published.
    fixture.publish_early("2.2.0-beta.1");
    let updater = fixture.updater(keys(&fixture.key), "2.1.0");
    let CheckOutcome::Available(update) = updater.check(Channel::Beta, false, &OpContext::detached()).unwrap() else {
        panic!("2.2.0-beta.1 is newer");
    };
    fixture.publish_early("2.2.0-beta.2");
    assert_eq!(updater.download(&update, &OpContext::detached()).unwrap().version, version("2.2.0-beta.1"));
    assert_eq!(offered("2.2.0-beta.1").as_deref(), Some("2.2.0-beta.2"));
    // Following them no more keeps what is installed until something newer is
    // finished.
    assert_eq!(fixture.check("2.2.0-beta.1").unwrap_err().kind(), ErrorKind::Conflict);
    fixture.publish("2.2.0", |_| {});
    assert!(matches!(fixture.check("2.2.0-beta.1").unwrap(), CheckOutcome::Available(_)));
}

#[test]
fn one_missing_release_is_normal_and_none_is_an_error() {
    let fixture = Fixture::new();
    let take = |name: &str| fixture.server.state.lock().unwrap().files.remove(name);
    // Only an early one, as before the first finished version.
    take(FINISHED);
    assert_eq!(fixture.offered_early("1.0.0").unwrap_err().kind(), ErrorKind::NotFound);
    fixture.publish_early("2.0.0-beta.1");
    assert_eq!(fixture.offered_early("1.0.0").unwrap().as_deref(), Some("2.0.0-beta.1"));
    assert_eq!(fixture.offered_early("2.0.0-beta.1").unwrap(), None);
    // Who has it and does not follow early ones waits for the first finished one.
    assert_eq!(fixture.check("2.0.0-beta.1").unwrap(), CheckOutcome::UpToDate);
    assert_eq!(fixture.check("1.0.0").unwrap_err().kind(), ErrorKind::NotFound);
    // While the early one is exchanged.
    take(EARLY);
    assert_eq!(fixture.offered_early("2.0.0-beta.1").unwrap_err().kind(), ErrorKind::NotFound);

    // A server that fails for one of them: an update found elsewhere still
    // counts, but not that there is none.
    fixture.publish("2.0.0", |_| {});
    fixture.server.state.lock().unwrap().broken = Some("download/early/");
    assert_eq!(fixture.offered_early("1.0.0").unwrap().as_deref(), Some("2.0.0"));
    assert_eq!(fixture.offered_early("2.0.0").unwrap_err().kind(), ErrorKind::Network);
    fixture.server.state.lock().unwrap().broken = Some("");
    assert_eq!(fixture.offered_early("1.0.0").unwrap_err().kind(), ErrorKind::Network);
}

#[test]
fn a_staged_downgrade_is_not_installed_unasked() {
    let fixture = Fixture::new();
    fixture.download().unwrap();
    assert_eq!(fixture.apply("2.0.0", Start::Confirms).unwrap_err().kind(), ErrorKind::Conflict);
    assert_eq!(fixture.installed(), old_app());

    // The minimum version is checked again, too.
    fixture.publish("6.0.0", |m| m.minimum_version = Some(version("5.0.0")));
    let CheckOutcome::Available(update) = fixture.check("5.0.0").unwrap() else { panic!("6.0.0 is newer") };
    fixture.updater(keys(&fixture.key), "5.0.0").download(&update, &OpContext::detached()).unwrap();
    assert_eq!(fixture.apply("4.0.0", Start::Confirms).unwrap_err().kind(), ErrorKind::IncompatibleBase);
    assert_eq!(fixture.installed(), old_app());
}

#[test]
fn a_truncated_download_resumes() {
    let fixture = Fixture::new();
    let size = fixture.server.file(FILE).len();
    fixture.server.state.lock().unwrap().cut = Some(size / 2);
    assert_eq!(fixture.download().unwrap_err().kind(), ErrorKind::Network);
    assert!(!fixture.layout.work().join("release.json").exists());
    let staged = fixture.download().unwrap();
    assert_eq!(fs::read(staged.artifact).unwrap(), fixture.server.file(FILE));
    assert_eq!(fixture.server.state.lock().unwrap().ranges, [size as u64 / 2]);
}

#[test]
fn a_server_without_ranges_or_a_stale_partial_file_starts_over() {
    let size = |f: &Fixture| f.server.file(FILE).len();
    let fixture = Fixture::new();
    fixture.server.state.lock().unwrap().cut = Some(size(&fixture) / 2);
    assert!(fixture.download().is_err());
    fixture.server.state.lock().unwrap().ignore_range = true;
    fixture.download().unwrap();

    let fixture = Fixture::new();
    let part = fixture.layout.work().join("download").join(format!("{NAME}.part"));
    fs::create_dir_all(part.parent().unwrap()).unwrap();
    fs::write(&part, vec![9; size(&fixture) / 3]).unwrap();
    let abandoned = part.with_file_name("udm-1.5.0.udmapp.part");
    fs::write(&abandoned, "old").unwrap();
    let staged = fixture.download().unwrap();
    assert_eq!(fs::read(staged.artifact).unwrap(), fixture.server.file(FILE));
    assert!(!abandoned.exists());
}

#[test]
fn wrong_content_is_never_staged() {
    let fixture = Fixture::new();
    let good = fixture.server.file(FILE);
    let mut flipped = good.clone();
    flipped[good.len() / 2] ^= 1;
    fixture.server.put(FILE, flipped);
    assert_eq!(fixture.download().unwrap_err().kind(), ErrorKind::Corrupted);
    fixture.server.put(FILE, [good.clone(), vec![0]].concat());
    assert_eq!(fixture.download().unwrap_err().kind(), ErrorKind::Corrupted);
    assert!(!fixture.layout.work().join("download").join(NAME).exists());
    assert!(!fixture.layout.work().join("release.json").exists());
    // Each hash is checked on its own.
    for change in [(|m: &mut ReleaseManifest| m.artifact.sha256 = "0".repeat(64)) as fn(&mut ReleaseManifest), |m| {
        m.artifact.blake3 = "0".repeat(64)
    }] {
        fixture.publish("2.0.0", change);
        assert_eq!(fixture.download().unwrap_err().kind(), ErrorKind::Corrupted);
    }
}

#[test]
fn a_staged_file_changed_after_download_is_refused() {
    let fixture = Fixture::new();
    let staged = fixture.download().unwrap();
    let mut bytes = fs::read(&staged.artifact).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&staged.artifact, bytes).unwrap();
    assert_eq!(fixture.apply("1.0.0", Start::Confirms).unwrap_err().kind(), ErrorKind::Corrupted);
    assert_eq!(fixture.installed(), old_app());
}

#[test]
fn cancelling_stops_the_download() {
    let fixture = Fixture::new();
    let update = fixture.available();
    let cancel = CancelToken::new();
    cancel.cancel();
    let ctx = OpContext::new(Arc::new(|_: udm_core::Progress| {}), cancel);
    let result = fixture.updater(keys(&fixture.key), "1.0.0").download(&update, &ctx);
    assert!(result.unwrap_err().is_cancelled());
    assert!(!fixture.layout.work().join("release.json").exists());
}

/// Runs the real updater program. The "application" is a system tool that exits
/// at once.
#[test]
fn the_updater_program_restarts_the_application() {
    let base = tempfile::tempdir().unwrap();
    let install = base.path().join("UDM");
    fs::create_dir(&install).unwrap();
    let system = std::env::var("SystemRoot").unwrap();
    fs::copy(PathBuf::from(system).join("System32/whoami.exe"), install.join(APP_EXE)).unwrap();
    let layout = Layout::new(&install).unwrap();
    fs::create_dir(layout.work()).unwrap();
    let run = |action: &str| {
        let updater = env!("CARGO_BIN_EXE_udm-updater");
        std::process::Command::new(updater).arg(action).arg("--install").arg(&install).status().unwrap()
    };
    let log = || fs::read_to_string(layout.work().join("updater.log")).unwrap();

    assert!(run("recover").success());
    assert!(log().contains("anything to do: false"), "{}", log());
    // Nothing is staged: the reason is recorded and the application comes back.
    assert!(!run("apply").success());
    assert!(log().contains("there is no staged update"), "{}", log());
    assert!(!run("remove").success());
}

#[test]
fn a_new_program_deleted_by_a_virus_scanner_brings_the_old_one_back() {
    let fixture = Fixture::new();
    fixture.download().unwrap();
    assert_eq!(fixture.apply("1.0.0", Start::Quarantined).unwrap(), Applied::Restored);
    assert_eq!(fixture.installed(), old_app());
}
