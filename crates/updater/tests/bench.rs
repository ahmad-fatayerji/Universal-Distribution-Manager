//! Timings of the steps of an update. Run with:
//!
//! ```text
//! cargo test --release -p udm-updater --test bench -- --ignored --nocapture
//! ```

use std::fs::{self, File};
use std::hint::black_box;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

use ed25519_dalek::SigningKey;
use semver::Version;
use udm_core::OpContext;
use udm_core::testkit::random_bytes;
use udm_updater::*;

/// Fastest of a few runs, as a rate.
fn rate(label: &str, bytes: u64, runs: usize, mut run: impl FnMut()) {
    let fastest = (0..runs)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed()
        })
        .min()
        .unwrap();
    println!("{label:<44} {fastest:>10.3?}  {:>8.0} MB/s", bytes as f64 / 1e6 / fastest.as_secs_f64());
}

/// Serves the files of a release until the test ends.
fn serve(files: Vec<(String, Vec<u8>)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0u8; 4096];
            let read = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            let name = request.split(' ').nth(1).unwrap().trim_start_matches('/');
            let body = &files.iter().find(|(known, _)| known == name).unwrap().1;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
        }
    });
    address
}

#[test]
#[ignore = "benchmark: writes a few hundred megabytes"]
fn steps_of_an_update() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("release");
    fs::create_dir(&folder).unwrap();
    // Half random, half repetitive: programs compress to about half.
    let program: Vec<u8> =
        random_bytes(1, 32 << 20).chunks(4096).flat_map(|chunk| [chunk, &[chunk[0]; 4096][..]].concat()).collect();
    fs::write(folder.join(APP_EXE), &program).unwrap();
    let unpacked = program.len() as u64;
    let bundle = work.path().join("udm-2.0.0.udmapp");
    rate("pack (publisher only, level 19)", unpacked, 1, || assert_eq!(pack(&folder, &bundle).unwrap(), 1));
    let bytes = fs::read(&bundle).unwrap();
    let packed = bytes.len() as u64;
    println!("{unpacked} bytes packed into {packed}");

    let mut buffer = vec![0u8; 256 * 1024];
    rate("limit: reading the bundle from disk", packed, 5, || {
        let mut file = File::open(&bundle).unwrap();
        while file.read(&mut buffer).unwrap() > 0 {}
    });
    rate("limit: BLAKE3 in memory, one thread", packed, 5, || {
        black_box(udm_core::ContentHash::of(&bytes));
    });
    rate("limit: zstd in memory", unpacked, 5, || drop(black_box(zstd::decode_all(&bytes[..]).unwrap())));
    rate("verify: read, BLAKE3 and SHA-256", packed, 5, || drop(digest_file(&bundle).unwrap()));
    let mut attempt = 0;
    rate("unpack, flushed to disk", unpacked, 5, || {
        attempt += 1;
        unpack(File::open(&bundle).unwrap(), &work.path().join(format!("out{attempt}")), || Ok(())).unwrap();
    });

    let key = SigningKey::from_bytes(&[1; 32]);
    let public: String = key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let artifact = digest_file(&bundle).unwrap();
    let manifest = ReleaseManifest::new(Version::new(2, 0, 0), Channel::Stable, String::new(), artifact);
    let (json, signature) = sign_manifest(&manifest, &key).unwrap();
    let address = serve(vec![
        ("udm-stable.json".into(), json),
        ("udm-stable.json.sig".into(), signature.into_bytes()),
        ("udm-2.0.0.udmapp".into(), bytes),
    ]);
    rate("limit: the same server read from a socket", packed, 5, || {
        let mut stream = TcpStream::connect(&address).unwrap();
        stream.write_all(b"GET /udm-2.0.0.udmapp HTTP/1.1\r\n\r\n").unwrap();
        while stream.read(&mut buffer).unwrap() > 0 {}
    });
    let layout = Layout::new(&work.path().join("app")).unwrap();
    let source = UpdateSource::new(&format!("http://{address}/")).unwrap();
    let updater = Updater::new(ReleaseKeys::parse(&public).unwrap(), source, layout.clone(), Version::new(1, 0, 0));
    let ctx = OpContext::detached();
    let CheckOutcome::Available(update) = updater.check(Channel::Stable, false, &ctx).unwrap() else { panic!() };
    rate("download, verified and flushed", packed, 5, || {
        let _ = fs::remove_dir_all(layout.work().join("download"));
        updater.download(&update, &ctx).unwrap();
    });
}
