//! What an invitation leaves behind on the disk, in the log and in the bundle
//! for a bug report. By itself, because the log is one for the whole program.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use udm_api::{Backend, OfferRequest, Role};
use udm_core::Hasher;
use udm_core::testkit::Tree;
use udm_engine::testing::TestEngine;

/// Everything that would let somebody else use it: any part of the text that
/// holds the secret, and the secret in the forms in which it could be written.
fn needles(text: &str, id: &[u8; 32]) -> Vec<Vec<u8>> {
    let letters = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut bytes, mut pending, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.strip_prefix("udm1").unwrap().bytes() {
        pending = (pending << 5 | letters.iter().position(|letter| *letter == c).unwrap() as u32) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((pending >> bits) as u8);
        }
    }
    let is_secret = |part: &&[u8]| Hasher::with_domain("udm invitation secret v1").update(part).finish().0 == *id;
    let at = bytes.windows(32).position(|part| is_secret(&part)).expect("the secret is in the text");
    let secret = &bytes[at..at + 32];
    let hex: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
    // The letters that lie wholly within the secret, half of them at a time.
    let (from, to) = ((at * 8).div_ceil(5) + 4, (at + 32) * 8 / 5 + 4);
    let half = (to - from) / 2;
    let mut needles = vec![text.as_bytes()[from..from + half].to_vec(), text.as_bytes()[from + half..to].to_vec()];
    needles.extend(needles.clone().iter().map(|part| part.to_ascii_uppercase()));
    needles.extend([
        secret[..16].to_vec(),
        secret[16..].to_vec(),
        hex[..24].into(),
        format!("{:?}", &secret[..8]).into(),
    ]);
    // Without the bracket at the end, since the list would go on.
    needles.last_mut().unwrap().pop();
    needles
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    entries.flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
}

#[track_caller]
fn is_nowhere(folder: &Path, needles: &[Vec<u8>]) {
    let files = files(folder);
    assert!(files.iter().any(|file| file.ends_with("invitations.dat")) && files.len() > 3, "{files:?}");
    for file in files {
        let bytes = fs::read(&file).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        for (number, needle) in needles.iter().enumerate() {
            let found = bytes.windows(needle.len()).any(|part| part == needle);
            assert!(!found, "part {number} of the secret is in {}", file.display());
        }
    }
}

#[test]
fn the_text_of_an_invitation_is_readable_nowhere_and_is_dropped_once_it_is_over() {
    let (mut alex, sam) = (TestEngine::with(|_| ()), TestEngine::with(|_| ()));
    let logs = alex.config.cache_dir.join("logs");
    fs::create_dir_all(&logs).unwrap();
    // Far more than is ever recorded.
    let log = Mutex::new(File::create(logs.join("udm.log")).unwrap());
    let levels = "trace,rusqlite=off";
    tracing_subscriber::fmt().with_env_filter(levels).with_ansi(false).with_writer(log).init();

    let item = alex.add(&alex.folder("Game", &Tree::new().file("game.exe", "content")));
    let build = alex.engine.item(item).unwrap().versions[0].build;
    let group = alex.engine.create_group("Crew").unwrap();
    let [used, open] = [(); 2].map(|()| alex.engine.create_invitation(None, Role::Member).unwrap());
    let into_group = alex.engine.create_invitation(Some(group), Role::Member).unwrap();
    let request = OfferRequest {
        item,
        build,
        audience: Vec::new(),
        invitation: Some(used.id),
        follows: Vec::new(),
        text: None,
        allow_uploads: true,
    };
    alex.engine.offer(request).unwrap();
    assert!(!format!("{used:?} {:?}", alex.engine.invitations().unwrap()).contains("udm1"));
    for text in [&used.text, &open.text] {
        assert!(alex.engine.accept_invitation(&format!("mine: {text}")).is_err());
        assert!(alex.engine.inspect_invitation(&text[..200]).is_err());
    }
    let length = |engine: &TestEngine| fs::metadata(engine.config.data_dir.join("invitations.dat")).unwrap().len();
    let all = length(&alex);
    sam.done(sam.engine.accept_invitation(&format!("Hello!\n{}\nBye", used.text)).unwrap());
    sam.finish(sam.engine.accept_invitation(&into_group.text).unwrap());
    let one = length(&alex);
    assert!(one < all - 2 * 300, "two of the texts are gone: {all}, {one}");
    let secrets = [&used, &open, &into_group].map(|made| needles(&made.text, &made.id.0)).concat();

    let report = alex.path("report.txt");
    fs::create_dir_all(report.parent().unwrap()).unwrap();
    alex.engine.export_diagnostics(&report).unwrap();
    let bundle = fs::read_to_string(&report).unwrap();
    assert!(bundle.contains("== Log ==") && bundle.lines().count() > 100, "{bundle}");
    assert!(!bundle.contains("udm1"));

    alex.engine.close();
    sam.engine.close();
    is_nowhere(alex.temp.path(), &secrets);
    alex.reopen();
    assert_eq!(alex.engine.invitation(open.id).unwrap().text, open.text);
    alex.engine.withdraw_invitation(open.id).unwrap();
    assert!(length(&alex) < one - 300, "{one}, {}", length(&alex));
    alex.engine.close();
    is_nowhere(alex.temp.path(), &secrets);
    for file in files(sam.temp.path()) {
        let bytes = fs::read(&file).unwrap();
        assert!(!secrets.iter().any(|part| bytes.windows(part.len()).any(|found| found == part)), "{}", file.display());
    }
}
