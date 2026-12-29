//! The publisher's tool, run the way docs/RELEASING.md describes.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use udm_core::ErrorKind;
use udm_updater::*;

fn tool(folder: &Path, key: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_udm-release-sign"))
        .args(arguments)
        .current_dir(folder)
        .env_remove("UDM_RELEASE_PRIVATE_KEY")
        .env("UDM_RELEASE_PRIVATE_KEY_FILE", key)
        .output()
        .unwrap()
}

#[test]
fn keys_bundles_and_signatures_fit_together() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path();
    let key = folder.join("release.key");
    let run = |arguments: &[&str]| tool(folder, &key, arguments);
    let text = |output: &Output| String::from_utf8(output.stdout.clone()).unwrap().trim().to_owned();

    let generated = run(&["keygen", "release.key"]);
    assert!(generated.status.success(), "{generated:?}");
    let private = fs::read_to_string(&key).unwrap();
    // A key that exists already is never overwritten.
    assert!(!run(&["keygen", "release.key"]).status.success());
    assert_eq!(fs::read_to_string(&key).unwrap(), private);
    let public = text(&run(&["public-key"]));
    assert_eq!(public, text(&generated));

    fs::create_dir(folder.join("app")).unwrap();
    fs::write(folder.join("app").join(APP_EXE), "program").unwrap();
    fs::write(folder.join("notes.txt"), "Faster.\nSafer.").unwrap();
    assert!(run(&["pack", "app", "udm-1.2.3.udmapp"]).status.success());
    let sign = ["sign", "udm-1.2.3.udmapp", "--version", "1.2.3", "--out", "out"];
    let more = ["--channel", "beta", "--notes", "notes.txt", "--minimum", "1.0.0"];
    let signed = run(&[&sign[..], &more[..]].concat());
    assert!(signed.status.success(), "{signed:?}");

    let bytes = fs::read(folder.join("out/udm-beta.release")).unwrap();
    let manifest = open_release(&ReleaseKeys::parse(&public).unwrap(), &bytes).unwrap().manifest;
    assert_eq!((manifest.version.to_string().as_str(), manifest.channel), ("1.2.3", Channel::Beta));
    assert_eq!(manifest.notes, "Faster.\nSafer.");
    assert_eq!(manifest.minimum_version.unwrap().to_string(), "1.0.0");
    assert_eq!(manifest.artifact, digest_file(&folder.join("udm-1.2.3.udmapp")).unwrap());

    let trusting = |keys: &str, arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_udm-release-sign"))
            .args(arguments)
            .current_dir(folder)
            .env_remove("UDM_RELEASE_PRIVATE_KEY")
            .env("UDM_RELEASE_PRIVATE_KEY_FILE", &key)
            .env("UDM_RELEASE_PUBLIC_KEY", keys)
            .output()
            .unwrap()
    };
    let verify = ["verify", "out/udm-beta.release"];
    let other = udm_core::ContentHash(ed25519_dalek::SigningKey::from_bytes(&[3; 32]).verifying_key().to_bytes());
    for keys in [public.clone(), format!("{other},{public}")] {
        assert_eq!(text(&trusting(&keys, &verify)), "beta 1.2.3");
        assert!(trusting(&keys, &["check"]).status.success(), "{keys}");
    }
    // A damaged key beside the right one leaves an installation without any.
    for keys in [other.to_string(), String::new(), format!("{public},key")] {
        assert!(!trusting(&keys, &verify).status.success(), "{keys}");
        assert!(!trusting(&keys, &["check"]).status.success(), "{keys}");
    }

    // The private key appears nowhere, not even when it is refused.
    fs::write(&key, format!("{private}ff")).unwrap();
    let refused = run(&sign);
    assert!(!refused.status.success());
    for output in [&generated, &signed, &refused] {
        for stream in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(&private));
        }
    }
    assert!(!String::from_utf8_lossy(&bytes).contains(&private));
    for wrong in [&["sign", "udm-1.2.3.udmapp"][..], &["sign", "x", "--version"], &["publish"]] {
        assert!(!run(wrong).status.success(), "{wrong:?}");
    }
}

#[test]
fn several_keys_can_be_trusted_and_damaged_ones_are_refused() {
    let key = |seed: u8| ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
    let hex = |seed| udm_core::ContentHash(key(seed).verifying_key().to_bytes()).to_string();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("udm-1.0.0.udmapp");
    fs::write(&file, "x").unwrap();
    let version = semver::Version::new(1, 0, 0);
    let manifest = ReleaseManifest::new(version, Channel::Stable, String::new(), digest_file(&file).unwrap());
    let (bytes, signature) = sign_manifest(&manifest, &key(2)).unwrap();
    let verify = |keys: &str| verify_manifest(&ReleaseKeys::parse(keys).unwrap(), &bytes, signature.as_bytes());
    assert_eq!(verify(&format!("{}, {}\n", hex(1), hex(2))).unwrap(), manifest);
    assert_eq!(verify(&hex(1)).unwrap_err().kind(), ErrorKind::Unauthorized);
    assert_eq!(verify("").unwrap_err().kind(), ErrorKind::Unauthorized);
    for damaged in [&hex(1)[1..], "key", &"zz".repeat(32)] {
        assert_eq!(ReleaseKeys::parse(damaged).unwrap_err().kind(), ErrorKind::Malformed);
    }
}
