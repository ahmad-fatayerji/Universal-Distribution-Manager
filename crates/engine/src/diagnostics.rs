//! The log, and the bundle for a bug report, without paths, names or keys.
//!
//! The bundle is one plain text file that the user can read before sending it.

mod redact;

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;
use udm_core::{Error, ErrorKind, Result};

use self::redact::Redactor;
use crate::items;
use crate::{EngineConfig, Inner, now_unix, sharing};

const LOG_NAME: &str = "udm.log";
/// A log file is set aside at this size.
const LOG_BYTES: u64 = 1 << 20;
/// Older files that are kept beside the current one.
const OLD_LOGS: u32 = 2;
/// Of the newest part of the logs that goes into a bundle.
const BUNDLE_LOG_BYTES: u64 = 512 * 1024;

fn log_file(folder: &Path, age: u32) -> PathBuf {
    match age {
        0 => folder.join(LOG_NAME),
        age => folder.join(format!("udm.{age}.log")),
    }
}

/// Appends to the log and keeps it small.
struct RotatingLog {
    folder: PathBuf,
    limit: u64,
    open: Option<(File, u64)>,
}

impl RotatingLog {
    fn open(folder: &Path, limit: u64) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let mut log = Self { folder: folder.to_owned(), limit, open: None };
        log.file()?;
        Ok(log)
    }

    fn file(&mut self) -> io::Result<&mut (File, u64)> {
        let open = match self.open.take() {
            Some(open) => open,
            None => {
                let file = File::options().append(true).create(true).open(log_file(&self.folder, 0))?;
                let length = file.metadata()?.len();
                (file, length)
            }
        };
        Ok(self.open.insert(open))
    }

    fn rotate(&mut self) {
        self.open = None;
        // A file that cannot be renamed now is tried again at the next line.
        for age in (0..OLD_LOGS).rev() {
            let _ = fs::rename(log_file(&self.folder, age), log_file(&self.folder, age + 1));
        }
    }
}

impl Write for RotatingLog {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let limit = self.limit;
        if self.file()?.1.saturating_add(buffer.len() as u64) > limit {
            self.rotate();
        }
        let (file, length) = self.file()?;
        // One line is never larger than a whole log.
        let part = &buffer[..buffer.len().min(usize::try_from(limit).unwrap_or(usize::MAX))];
        file.write_all(part)?;
        *length += part.len() as u64;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.open.as_mut().map_or(Ok(()), |(file, _)| file.flush())
    }
}

/// Writes what the app reports about its work to a small rotating log in
/// `config.log_dir()`. For the main function of the app and the command line,
/// before the engine is opened; the app works without it. The environment
/// variable `UDM_LOG` changes what is recorded.
pub fn start_logging(config: &EngineConfig) -> Result<()> {
    let folder = config.log_dir();
    let log = RotatingLog::open(&folder, LOG_BYTES).map_err(Error::io("could not open the log in", &folder))?;
    let filter = EnvFilter::try_from_env("UDM_LOG").unwrap_or_else(|_| {
        EnvFilter::new(
            "warn,udm_engine=info,udm_app=info,udm_cli=info,udm_network=info,udm_transactions=info,udm_updater=info",
        )
    });
    let subscriber = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(Mutex::new(log));
    // Already set up, which is as good.
    let _ = subscriber.try_init();
    Ok(())
}

/// Everything that names a person, a computer or something of theirs.
fn redactor(engine: &Inner) -> Result<Redactor> {
    let mut redactor = Redactor::default();
    for (variable, label) in
        [("USERNAME", "<user>"), ("COMPUTERNAME", "<computer>"), ("USERDOMAIN", "<computer>"), ("USER", "<user>")]
    {
        if let Ok(value) = std::env::var(variable) {
            redactor.name(&value, label);
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE")
        && let Some(name) = Path::new(&profile).file_name()
    {
        redactor.name(&name.to_string_lossy(), "<user>");
    }
    for item in items::records(engine)? {
        redactor.name(&item.collection.name, "<item>");
        // Folder names are often the names of programs and people.
        for part in item.path().components() {
            if let std::path::Component::Normal(part) = part {
                redactor.name(&part.to_string_lossy(), "<folder>");
            }
        }
        for profile in engine.db.profiles(item.id())? {
            redactor.name(&profile.name, "<profile>");
        }
        for package in engine.db.package_ids(item.id())? {
            if let Some(package) = engine.db.package(package)? {
                redactor.name(&package.name, "<add-on>");
            }
        }
        // Messages name a file without the folder it is in. A list that cannot
        // be read is a reason to report a fault, not to be unable to.
        if let Ok(Some(files)) = items::applied(engine, &item) {
            files.files.iter().for_each(|file| redactor.file(file.path.as_str()));
        }
    }
    let mut offset = 0;
    loop {
        let devices = engine.db.devices(offset, 500)?;
        offset += 500;
        for device in &devices {
            redactor.name(&device.name, "<device>");
        }
        if devices.len() < 500 {
            break;
        }
    }
    // Sharing may never have been set up, which leaves nothing to remove.
    if let Ok(me) = sharing::my_device(engine) {
        redactor.name(&me.display_name, "<device>");
    }
    for group in sharing::groups(engine).unwrap_or_default() {
        redactor.name(&group.name, "<group>");
        group.members.iter().for_each(|member| redactor.name(&member.name, "<device>"));
    }
    Ok(redactor)
}

fn facts(engine: &Inner, out: &mut String) {
    let processors = std::thread::available_parallelism().map_or(0, |n| n.get());
    let free =
        udm_platform::free_space(&engine.config.data_dir).map_or_else(|_| "unknown".to_owned(), udm_api::format::bytes);
    let _ = writeln!(out, "UDM {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "Created (Unix time): {}", now_unix());
    let _ = writeln!(out, "System: {} {}, {processors} processors", std::env::consts::OS, std::env::consts::ARCH);
    let _ = writeln!(out, "Free space for app data: {free}");
}

/// Settings without those that can name a place.
fn settings(engine: &Inner, out: &mut String) -> Result<()> {
    let mut settings = engine.settings()?;
    let history = settings.history_folder.take().is_some();
    let patches = settings.patch_folder.take().is_some();
    let relay = settings.custom_relay.take().is_some();
    let text = serde_json::to_string_pretty(&settings).map_err(|e| Error::internal(e.to_string()))?;
    let _ = writeln!(out, "\n== Settings ==\n{text}");
    let _ =
        writeln!(out, "Own folder for kept versions: {history}\nOwn folder for patches: {patches}\nOwn relay: {relay}");
    Ok(())
}

/// Sizes and rules of the library, without names.
fn library(engine: &Inner, out: &mut String) -> Result<()> {
    let records = items::records(engine)?;
    let _ = writeln!(out, "\n== Library ({} items) ==", records.len());
    for (number, item) in records.iter().enumerate() {
        let installation = &item.installation;
        let totals = match installation.applied_build {
            Some(build) => engine.db.build_totals(build)?.unwrap_or_default(),
            None => (0, 0),
        };
        let _ = writeln!(
            out,
            "{}: {} files, {}, keeps {:?}, blocks {} KiB, add-ons {}, present {}",
            number + 1,
            totals.1,
            udm_api::format::bytes(totals.0),
            item.collection.retention,
            installation.chunking.avg / 1024,
            installation.active_profile.is_some(),
            item.is_present(),
        );
    }
    Ok(())
}

fn history(engine: &Inner, redactor: &Redactor, out: &mut String) -> Result<()> {
    let _ = writeln!(out, "\n== Finished tasks, newest first ==");
    for job in engine.db.job_history()? {
        let line = format!("{} {} {}", job.finished, job.kind, job.outcome);
        let _ = writeln!(out, "{}", redactor.clean(&line));
    }
    Ok(())
}

/// The end of a file, from the first whole line.
fn tail(path: &Path, limit: u64) -> io::Result<String> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let skipped = length.saturating_sub(limit);
    file.seek(SeekFrom::Start(skipped))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if skipped > 0 {
        // Half a line could be half a path, which would not be recognised.
        text.drain(..text.find('\n').map_or(text.len(), |end| end + 1));
    }
    Ok(text)
}

fn logs(engine: &Inner, redactor: &Redactor, out: &mut String) {
    let folder = engine.config.log_dir();
    let mut parts = Vec::new();
    let mut left = BUNDLE_LOG_BYTES;
    // Newest first until the room is used up, then in the order of time.
    for age in 0..=OLD_LOGS {
        let Ok(text) = tail(&log_file(&folder, age), left) else { continue };
        left = left.saturating_sub(text.len() as u64);
        parts.push(text);
        if left == 0 {
            break;
        }
    }
    let _ = writeln!(out, "\n== Log ==");
    for text in parts.iter().rev() {
        out.push_str(&redactor.clean(text));
    }
}

/// Writes the bundle for a bug report to `output`.
pub(crate) fn export(engine: &Inner, output: &Path) -> Result<()> {
    let redactor = redactor(engine)?;
    let mut out = String::new();
    facts(engine, &mut out);
    settings(engine, &mut out)?;
    library(engine, &mut out)?;
    history(engine, &redactor, &mut out)?;
    logs(engine, &redactor, &mut out);
    let name = output.file_name().ok_or_else(|| Error::new(ErrorKind::NotPossible, "choose a file name"))?;
    let mut partial = name.to_owned();
    partial.push(".part");
    let partial = output.with_file_name(partial);
    let written = fs::write(&partial, out).and_then(|()| fs::rename(&partial, output));
    written.map_err(|error| {
        let _ = fs::remove_file(&partial);
        Error::io("could not write", output)(error)
    })
}

#[cfg(test)]
mod tests {
    use udm_api::{Backend as _, Settings};

    use super::*;

    #[test]
    fn places_among_the_settings_are_left_out() {
        let t = crate::testing::TestEngine::new();
        let place = t.path("Patches of somebody");
        let relay = "https://relay.somebody.example".to_owned();
        let settings = Settings { patch_folder: Some(place), custom_relay: Some(relay), ..Settings::default() };
        t.engine.save_settings(settings).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("diagnostics.txt");
        t.engine.export_diagnostics(&file).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("Own folder for patches: true"), "{text}");
        assert!(!text.to_lowercase().contains("somebody"), "{text}");
    }

    #[test]
    fn the_log_stays_small() {
        let temp = tempfile::tempdir().unwrap();
        let mut log = RotatingLog::open(temp.path(), 100).unwrap();
        for number in 0..30 {
            log.write_all(format!("line {number:02} {}\n", "x".repeat(30)).as_bytes()).unwrap();
        }
        log.write_all(&[b'y'; 1000]).unwrap();
        let mut sizes: Vec<u64> =
            fs::read_dir(temp.path()).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).collect();
        sizes.sort_unstable();
        assert_eq!(sizes.len(), 3, "{sizes:?}");
        assert!(sizes.iter().all(|size| *size <= 100), "{sizes:?}");
        assert!(tail(&log_file(temp.path(), 1), 100).unwrap().contains("line 29"));
        assert_eq!(tail(&log_file(temp.path(), 1), 45).unwrap().lines().count(), 1, "only whole lines");
    }
}
