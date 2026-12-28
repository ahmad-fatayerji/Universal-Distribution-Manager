//! Publisher tool for application releases.
//!
//! ```text
//! udm-release-sign keygen <private-key-file>
//! udm-release-sign public-key
//! udm-release-sign pack <folder> <bundle>
//! udm-release-sign sign <bundle> --version <semver> --out <folder>
//!                  [--channel stable|beta|nightly] [--notes <file>] [--minimum <semver>]
//! ```
//!
//! The private key is 64 hexadecimal digits, read from the environment variable
//! `UDM_RELEASE_PRIVATE_KEY` or from the file named by
//! `UDM_RELEASE_PRIVATE_KEY_FILE`. It is never printed.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ed25519_dalek::SigningKey;
use semver::Version;
use udm_core::{ContentHash, Error, Result};
use udm_updater::{Channel, ReleaseManifest, digest_file, pack, sign_manifest};

const KEY_VARIABLE: &str = "UDM_RELEASE_PRIVATE_KEY";
const KEY_FILE_VARIABLE: &str = "UDM_RELEASE_PRIVATE_KEY_FILE";

fn private_key() -> Result<SigningKey> {
    let text = match std::env::var(KEY_VARIABLE) {
        Ok(text) if !text.trim().is_empty() => text,
        _ => {
            let path = std::env::var_os(KEY_FILE_VARIABLE)
                .ok_or_else(|| Error::malformed(format!("set {KEY_VARIABLE} or {KEY_FILE_VARIABLE}")))?;
            fs::read_to_string(&path).map_err(Error::io("could not read the key file", &path))?
        }
    };
    // Keys are written like hashes. The message must not repeat any of the input.
    let key = text.trim().parse::<ContentHash>().map_err(|_| Error::malformed("the private key is not valid"))?;
    Ok(SigningKey::from_bytes(key.as_bytes()))
}

fn public_key(key: &SigningKey) -> String {
    ContentHash(key.verifying_key().to_bytes()).to_string()
}

fn keygen(path: &Path) -> Result<()> {
    let key = SigningKey::generate(&mut rand::rng());
    let save = |e| Error::io("could not create the key file (it must not exist)", path)(e);
    let mut file = File::create_new(path).map_err(save)?;
    let text = ContentHash(key.to_bytes()).to_string();
    file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).map_err(save)?;
    println!("{}", public_key(&key));
    Ok(())
}

fn sign(bundle: &Path, options: &[String]) -> Result<()> {
    let (mut version, mut out, mut notes, mut minimum) = (None, None, String::new(), None);
    let mut channel = Channel::Stable;
    let parse = |text: &str| Version::parse(text).map_err(|e| Error::malformed(format!("bad version {text}: {e}")));
    for pair in options.chunks(2) {
        let [name, value] = pair else { return Err(Error::malformed("an option is missing its value")) };
        match name.as_str() {
            "--version" => version = Some(parse(value)?),
            "--minimum" => minimum = Some(parse(value)?),
            "--out" => out = Some(PathBuf::from(value)),
            "--notes" => notes = fs::read_to_string(value).map_err(Error::io("could not read the notes", value))?,
            "--channel" => {
                channel = [Channel::Stable, Channel::Beta, Channel::Nightly]
                    .into_iter()
                    .find(|c| c.name() == value)
                    .ok_or_else(|| Error::malformed("the channel is stable, beta or nightly"))?;
            }
            other => return Err(Error::malformed(format!("unknown option {other}"))),
        }
    }
    let (Some(version), Some(out)) = (version, out) else {
        return Err(Error::malformed("--version and --out are required"));
    };
    let mut manifest = ReleaseManifest::new(version, channel, notes, digest_file(bundle)?);
    manifest.minimum_version = minimum;
    let (bytes, signature) = sign_manifest(&manifest, &private_key()?)?;
    fs::create_dir_all(&out).map_err(Error::io("could not create", &out))?;
    for (name, content) in [(channel.manifest_name(), bytes), (channel.signature_name(), signature.into_bytes())] {
        let path = out.join(name);
        fs::write(&path, content).map_err(Error::io("could not write", &path))?;
    }
    Ok(())
}

fn run(arguments: &[String]) -> Result<()> {
    match arguments.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", path] => keygen(Path::new(path)),
        ["public-key"] => {
            println!("{}", public_key(&private_key()?));
            Ok(())
        }
        ["pack", folder, bundle] => {
            let count = pack(Path::new(folder), Path::new(bundle))?;
            println!("packed {count} files");
            Ok(())
        }
        ["sign", bundle, ..] => sign(Path::new(bundle), &arguments[2..]),
        _ => Err(Error::malformed("usage: udm-release-sign keygen|public-key|pack|sign (see docs/RELEASING.md)")),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
