//! Proposes what a folder's content is called and when it was made.
//!
//! Only information that is actually present becomes a claim; nothing is
//! derived from sizes, counts or folder names. Dates that are guesses are
//! marked [`Confidence::Estimate`].

use std::cmp::Reverse;
use std::fs;
use std::io::Read;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::UNIX_EPOCH;

use udm_core::limits::MAX_PATH_DEPTH;
use udm_core::scope::ScopeMatcher;
use udm_core::version::{MetadataSource, VersionFact};
use udm_core::{BuildId, CalendarDate, Confidence, OpContext, Phase, Progress, RelPath, Result, VersionClaim};
use udm_platform::{SafeRoot, is_link, seek_penalty};

use crate::steam::{self, InstallState, SteamApp};
use crate::winapi::{ExeVersion, exe_version};

/// Folders with more entries than this get no date from their file times.
const MAX_ENTRIES: usize = 1_000_000;
/// Executables deeper than this are helpers, not the program itself.
const MAX_EXE_DEPTH: usize = 4;
/// Folders are listed by several threads once a level has this many.
const PARALLEL_FROM: usize = 32;
const MAX_LISTING_THREADS: usize = 16;
const MAX_VERSION_FILE_BYTES: u64 = 64 * 1024;
const MAX_VERSION_TEXT: usize = 40;
/// 1995-01-01. Older file times and link timestamps are defaults, not dates.
const EARLIEST_TIME: i64 = 788_918_400;
/// Allowed disagreement between clocks.
const CLOCK_SLACK: i64 = 2 * 86_400;

const VERSION_FILES: [&str; 10] = [
    "version.txt",
    "version",
    "version.json",
    "version.ini",
    "build.txt",
    "build.json",
    "buildinfo.txt",
    "buildinfo.json",
    "build-info.json",
    "build_info.json",
];
/// Names of values in version files, in order of preference, compared without
/// case and punctuation.
const VERSION_KEYS: [&str; 4] = ["version", "productversion", "gameversion", "appversion"];
const BUILD_KEYS: [&str; 3] = ["buildnumber", "build", "buildid"];
const DATE_KEYS: [&str; 3] = ["releasedate", "builddate", "date"];

/// Folders whose programs are never the main one. Anti-cheat programs are not
/// even opened.
const SKIPPED_EXE_FOLDERS: [&str; 7] =
    ["easyanticheat", "battleye", "_commonredist", "redist", "redistributables", "engine", "directx"];
const HELPER_NAMES: [&str; 10] =
    ["unins", "setup", "install", "redist", "vcredist", "dxsetup", "crash", "report", "helper", "updater"];
/// Product names of ready-made programs that run somebody else's content.
const RUNTIMES: [&str; 5] = ["godot engine", "electron", "nwjs", "nw.js", "bootstrappackagedgame"];
/// How Unreal Engine marks a program that carries the engine's own version.
const ENGINE_VERSION_MARKS: [&str; 3] = ["++", "UE4", "UE5"];
/// Folder names that say nothing about their content.
const GENERIC_NAMES: [&str; 8] = ["bin", "binaries", "win64", "win32", "x64", "game", "build", "windows"];

/// What to look at.
pub struct DetectRequest<'a> {
    /// A folder, or a single registered file.
    pub path: &'a Path,
    /// The build the claims are about.
    pub build: BuildId,
    /// Files outside the tracked scope are ignored.
    pub scope: Option<&'a ScopeMatcher>,
    /// The application in this folder, when it is known from
    /// [`steam::discover`]. Otherwise the surrounding Steam library is
    /// searched, which takes a while in a large one.
    pub steam: Option<&'a SteamApp>,
    /// Current time, used as the claims' `recorded_unix`.
    pub now_unix: i64,
}

/// What was found. Empty claims mean the version is unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detection {
    pub claims: Vec<VersionClaim>,
    pub suggested_name: String,
}

/// Looks for version information. Unreadable or damaged sources are skipped;
/// the only errors are cancellation and a path that cannot be opened.
pub fn detect(request: &DetectRequest, ctx: &OpContext) -> Result<Detection> {
    let single = request.path.is_file();
    let folder = if single { request.path.parent().unwrap_or(request.path) } else { request.path };
    let root = SafeRoot::open(folder)?;
    let file = match request.path.file_name() {
        Some(name) if single => RelPath::from_native(Path::new(name)).ok(),
        _ => None,
    };
    let only = if single { Some(file.as_slice()) } else { request.scope.and_then(ScopeMatcher::only) };
    let believable = EARLIEST_TIME..=request.now_unix.saturating_add(CLOCK_SLACK);

    let mut survey = Survey::new(&root, request.scope, believable.clone());
    match only {
        Some(files) => survey.look_at(files, ctx)?,
        None => survey.descend(MAX_EXE_DEPTH, ctx)?,
    }
    survey.found.version_files.sort();

    let looked_up = if request.steam.is_none() && !single { steam::app_for_folder(folder) } else { None };
    let app = request.steam.or(looked_up.as_ref());
    let suggested_name = match (app, only) {
        (Some(app), _) => app.name.clone(),
        (None, Some([file])) => suggest_name(&root.native(file)),
        (None, _) => suggest_name(request.path),
    };

    let mut claims = Claims { request, believable, list: Vec::new() };
    let launcher = || MetadataSource::Launcher("Steam".into());
    // While Steam changes the files they belong to no particular build.
    let build_id = app.filter(|app| app.state() == InstallState::Installed).and_then(|app| app.build_id);
    if let Some(id) = build_id {
        claims.add(VersionFact::Name(format!("Build {id}")), launcher(), Confidence::Detected);
    }
    for file in &survey.found.version_files {
        ctx.check()?;
        read_version_file(&root, file, &mut claims);
    }
    let main = main_executable(&survey.found.executables, &suggested_name).and_then(|p| Program::open(&root, p));
    if let Some(program) = &main
        && let Some(number) = program.version()
    {
        claims.add_number(number, program.source());
    }
    // At most one guessed date: the most telling source that has one.
    if !claims.has_date() {
        let steam_updated = || app.and_then(|app| app.last_updated_unix).map(|time| (time, launcher()));
        let linked = main.as_ref().and_then(|program| Some((program.link_time()?, program.source())));
        let estimate = match linked.or_else(steam_updated).filter(|(time, _)| claims.believable.contains(time)) {
            Some(estimate) => Some(estimate),
            None => {
                // Only now is it worth looking at every file.
                if only.is_none() {
                    survey.descend(MAX_PATH_DEPTH, ctx)?;
                }
                survey.newest().map(|time| (time, MetadataSource::FileTimes))
            }
        };
        if let Some((time, source)) = estimate {
            claims.add_date(CalendarDate::from_unix(time), source, Confidence::Estimate);
        }
    }
    Ok(Detection { claims: claims.list, suggested_name })
}

/// A readable name for a folder or file, taken from the path alone.
pub fn suggest_name(path: &Path) -> String {
    let stem = |p: &Path| {
        let name = if p.is_file() { p.file_stem() } else { p.file_name() };
        name.map(|n| n.to_string_lossy().into_owned())
    };
    let mut at = path;
    let mut name = stem(at);
    while name.as_deref().is_some_and(|n| GENERIC_NAMES.contains(&n.to_ascii_lowercase().as_str())) {
        let Some(parent) = at.parent().filter(|p| p.file_name().is_some()) else { break };
        at = parent;
        name = stem(at);
    }
    let mut name = name.unwrap_or_else(|| path.to_string_lossy().into_owned());
    if !name.contains(' ') {
        name = name.replace('_', " ");
    }
    let name: String = name.chars().filter(|c| !c.is_control()).take(udm_core::version::MAX_NAME_CHARS).collect();
    match name.trim() {
        "" => "Folder".into(),
        trimmed => trimmed.into(),
    }
}

struct Claims<'a> {
    request: &'a DetectRequest<'a>,
    /// Times outside this range are not dates of anything.
    believable: RangeInclusive<i64>,
    list: Vec<VersionClaim>,
}

impl Claims<'_> {
    fn add(&mut self, fact: VersionFact, source: MetadataSource, confidence: Confidence) {
        if fact.validate().is_ok() {
            self.list.push(VersionClaim {
                build: self.request.build,
                fact,
                source,
                confidence,
                contributor: None,
                recorded_unix: self.request.now_unix,
            });
        }
    }

    /// Numbers that differ only in trailing zeros mean the same version. They
    /// are recorded in one spelling, or they would look like a disagreement.
    fn add_number(&mut self, number: String, source: MetadataSource) {
        let known = self.list.iter().find_map(|claim| match &claim.fact {
            VersionFact::Number(n) if n.trim_end_matches(".0") == number.trim_end_matches(".0") => Some(n.clone()),
            _ => None,
        });
        self.add(VersionFact::Number(known.unwrap_or(number)), source, Confidence::Detected);
    }

    fn add_date(&mut self, date: Option<CalendarDate>, source: MetadataSource, confidence: Confidence) {
        if let Some(date) = date.filter(|date| self.believable.contains(&date.to_unix())) {
            self.add(VersionFact::ReleaseDate(date), source, confidence);
        }
    }

    fn has_date(&self) -> bool {
        self.list.iter().any(|c| matches!(c.fact, VersionFact::ReleaseDate(_)))
    }
}

/// What listing some folders brought to light.
#[derive(Default)]
struct Found {
    /// Folders to list next, relative and ending in `/`.
    dirs: Vec<String>,
    executables: Vec<(RelPath, u64)>,
    version_files: Vec<RelPath>,
    newest_unix: Option<i64>,
}

impl Found {
    fn merge(&mut self, other: Self) {
        self.dirs.extend(other.dirs);
        self.executables.extend(other.executables);
        self.version_files.extend(other.version_files);
        self.newest_unix = self.newest_unix.max(other.newest_unix);
    }
}

/// Lists a folder level by level, as deep as somebody needs it. Listings carry
/// sizes and times, so no file is opened.
struct Survey<'a> {
    root: &'a SafeRoot,
    scope: Option<&'a ScopeMatcher>,
    believable: RangeInclusive<i64>,
    /// Levels listed so far.
    depth: usize,
    entries: AtomicUsize,
    found: Found,
}

impl<'a> Survey<'a> {
    fn new(root: &'a SafeRoot, scope: Option<&'a ScopeMatcher>, believable: RangeInclusive<i64>) -> Self {
        let found = Found { dirs: vec![String::new()], ..Found::default() };
        Self { root, scope, believable, depth: 0, entries: AtomicUsize::new(0), found }
    }

    /// Looks at these files and nothing else.
    fn look_at(&mut self, files: &[RelPath], ctx: &OpContext) -> Result<()> {
        for file in files {
            ctx.check()?;
            let Ok(Some(metadata)) = self.root.metadata(file) else { continue };
            if is_link(&metadata) || !metadata.is_file() {
                continue;
            }
            let (folder, name) = file.as_str().rsplit_once('/').unwrap_or(("", file.as_str()));
            let depth = file.components().count();
            let tracked = || (!self.scope.is_some_and(|s| s.is_excluded(file))).then(|| file.clone());
            note_file(folder, name, depth, &metadata, &self.believable, tracked, &mut self.found);
        }
        Ok(())
    }

    /// Lists everything that lies at most `depth` levels deep.
    fn descend(&mut self, depth: usize, ctx: &OpContext) -> Result<()> {
        while self.depth < depth && !self.found.dirs.is_empty() && self.within_limit() {
            let dirs = std::mem::take(&mut self.found.dirs);
            self.depth += 1;
            let next = AtomicUsize::new(0);
            let parts: Vec<Result<Found>> = match self.threads(dirs.len()) {
                1 => vec![self.list(&dirs, &next, ctx)],
                threads => thread::scope(|scope| {
                    let workers: Vec<_> = (0..threads).map(|_| scope.spawn(|| self.list(&dirs, &next, ctx))).collect();
                    let join = |worker: thread::ScopedJoinHandle<_>| {
                        worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    };
                    workers.into_iter().map(join).collect()
                }),
            };
            for part in parts {
                self.found.merge(part?);
            }
            let mut progress = Progress::new(Phase::Discovering);
            progress.done_items = self.entries.load(Ordering::Relaxed) as u64;
            ctx.report(progress);
        }
        Ok(())
    }

    /// The newest believable file time, unless some files were not looked at.
    fn newest(&self) -> Option<i64> {
        self.found.newest_unix.filter(|_| self.within_limit())
    }

    fn within_limit(&self) -> bool {
        self.entries.load(Ordering::Relaxed) <= MAX_ENTRIES
    }

    fn threads(&self, dirs: usize) -> usize {
        if dirs < PARALLEL_FROM || seek_penalty(self.root.path()) == Some(true) {
            return 1;
        }
        thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_LISTING_THREADS)
    }

    /// Lists the folders that no other thread has taken yet.
    fn list(&self, dirs: &[String], next: &AtomicUsize, ctx: &OpContext) -> Result<Found> {
        // Starting from what is known avoids checking files that do not matter.
        let mut found = Found { newest_unix: self.found.newest_unix, ..Found::default() };
        while let Some(dir) = dirs.get(next.fetch_add(1, Ordering::Relaxed)) {
            ctx.check()?;
            let Ok(entries) = fs::read_dir(self.root.path().join(dir)) else { continue };
            for entry in entries.filter_map(|e| e.ok()) {
                if self.entries.fetch_add(1, Ordering::Relaxed) >= MAX_ENTRIES {
                    return Ok(found);
                }
                let Ok(metadata) = entry.metadata() else { continue };
                let name = entry.file_name();
                let Some(name) = name.to_str().filter(|_| !is_link(&metadata)) else { continue };
                let tracked = || {
                    let path = RelPath::parse(&format!("{dir}{name}")).ok()?;
                    (!self.scope.is_some_and(|s| s.is_excluded(&path))).then_some(path)
                };
                if metadata.is_dir() {
                    found.dirs.extend(tracked().map(|path| format!("{path}/")));
                } else {
                    let folder = dir.trim_end_matches('/');
                    note_file(folder, name, self.depth, &metadata, &self.believable, tracked, &mut found);
                }
            }
        }
        Ok(found)
    }
}

/// Records what is interesting about one file. Its path is only built and
/// compared with the scope, by `tracked`, when there is anything to record.
fn note_file(
    folder: &str,
    name: &str,
    depth: usize,
    metadata: &fs::Metadata,
    believable: &RangeInclusive<i64>,
    tracked: impl FnOnce() -> Option<RelPath>,
    found: &mut Found,
) {
    let time = unix_seconds(metadata).filter(|time| believable.contains(time));
    let newer = time > found.newest_unix;
    let version_file = depth == 1 && VERSION_FILES.iter().any(|known| name.eq_ignore_ascii_case(known));
    let program = depth <= MAX_EXE_DEPTH && is_exe(name) && !is_skipped(folder);
    if !(newer || version_file || program) {
        return;
    }
    let Some(path) = tracked() else { return };
    if newer {
        found.newest_unix = time;
    }
    if version_file {
        found.version_files.push(path);
    } else if program {
        found.executables.push((path, metadata.len()));
    }
}

fn unix_seconds(metadata: &fs::Metadata) -> Option<i64> {
    i64::try_from(metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}

fn is_exe(name: &str) -> bool {
    name.len() > 4 && name.get(name.len() - 4..).is_some_and(|ext| ext.eq_ignore_ascii_case(".exe"))
}

fn is_skipped(folder: &str) -> bool {
    folder.split('/').any(|part| SKIPPED_EXE_FOLDERS.iter().any(|skipped| part.eq_ignore_ascii_case(skipped)))
}

/// For comparing names regardless of case, spaces and punctuation.
fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Prefers a program named like the folder or its initials, then one near the
/// top, then the largest. Installers and crash reporters are not considered,
/// unless that is what the folder itself is called.
fn main_executable<'a>(executables: &'a [(RelPath, u64)], name: &str) -> Option<&'a RelPath> {
    let wanted = letters(name);
    let words = name.split(|c: char| !c.is_alphanumeric());
    let initials: String = words.filter_map(|word| word.chars().next()).flat_map(char::to_lowercase).collect();
    executables
        .iter()
        .filter_map(|(path, size)| {
            let file = path.file_name();
            let stem = letters(&file[..file.len() - 4]);
            if HELPER_NAMES.iter().any(|helper| stem.contains(helper) && !wanted.contains(helper)) {
                return None;
            }
            // Very short names occur inside almost any other.
            let related = stem == wanted
                || (stem.len() >= 2 && stem == initials)
                || (stem.len() >= 3 && wanted.contains(&stem))
                || (wanted.len() >= 3 && stem.contains(&wanted));
            let depth = path.components().count();
            Some(((related, Reverse(depth), *size, Reverse(path)), path))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, path)| path)
}

/// The main executable, opened for reading.
struct Program<'a> {
    path: &'a RelPath,
    file: fs::File,
    resource: Option<ExeVersion>,
    /// Made by somebody else than the content it runs, so that its version and
    /// link time say nothing about that content.
    runtime: bool,
}

impl<'a> Program<'a> {
    fn open(root: &SafeRoot, path: &'a RelPath) -> Option<Self> {
        // Refuses links. The version functions need a path rather than this
        // handle; if somebody swaps the file, they only read a wrong version.
        let file = root.open_file(path).ok()?;
        let native = root.native(path);
        let resource = exe_version(&native);
        let product = resource.as_ref().and_then(|r| r.product_name.as_deref()).unwrap_or_default();
        // Unity games all start through the same small program.
        let unity = native.with_file_name("UnityPlayer.dll").exists()
            || native.file_stem().is_some_and(|stem| {
                native.with_file_name(format!("{}_Data", stem.to_string_lossy())).join("globalgamemanagers").exists()
            });
        let runtime = unity || RUNTIMES.iter().any(|name| product.trim().eq_ignore_ascii_case(name));
        Some(Self { path, file, resource, runtime })
    }

    fn source(&self) -> MetadataSource {
        MetadataSource::Executable(self.path.clone())
    }

    fn version(&self) -> Option<String> {
        let resource = self.resource.as_ref().filter(|_| !self.runtime)?;
        program_version(resource)
    }

    fn link_time(&self) -> Option<i64> {
        if self.runtime {
            return None;
        }
        let stamp = i64::from(crate::pe::link_timestamp(&mut &self.file)?);
        // A file cannot have been linked after it was last written.
        let written = self.file.metadata().ok().as_ref().and_then(unix_seconds)?;
        (EARLIEST_TIME..=written.saturating_add(CLOCK_SLACK)).contains(&stamp).then_some(stamp)
    }
}

/// The version a program states for itself.
fn program_version(resource: &ExeVersion) -> Option<String> {
    let text = resource.product_text.as_deref().unwrap_or_default();
    if ENGINE_VERSION_MARKS.iter().any(|mark| text.starts_with(mark)) {
        return None;
    }
    let dotted = |parts: [u16; 4]| version_number(&parts.map(|p| p.to_string()).join("."));
    let number = version_number(text).or_else(|| dotted(resource.product)).or_else(|| dotted(resource.file))?;
    // Every tool starts out with 1.0, in one spelling or another.
    (!matches!(number.trim_end_matches(".0"), "0" | "1")).then_some(number)
}

/// Text that looks like a version number: digits and dots, optionally followed
/// by a short suffix. Resource placeholders are not versions.
fn version_number(text: &str) -> Option<String> {
    let text = text.trim().replace(", ", ".");
    let bare = text.strip_prefix(['v', 'V']).unwrap_or(&text);
    let (first, rest) = bare.split_once('.')?;
    let valid = bare.len() <= MAX_VERSION_TEXT
        && !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_digit())
        && rest.starts_with(|c: char| c.is_ascii_digit())
        && bare.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'));
    let placeholder = matches!(bare, "1.0.0.0" | "0.0.0.0" | "0.0.0" | "0.0");
    (valid && !placeholder).then(|| bare.to_owned())
}

/// Bare digits, as used for build numbers.
fn build_number(text: &str) -> Option<&str> {
    ((1..=12).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

fn read_version_file(root: &SafeRoot, path: &RelPath, claims: &mut Claims) {
    let Ok(file) = root.open_file(path) else { return };
    let mut bytes = Vec::new();
    if file.take(MAX_VERSION_FILE_BYTES + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > MAX_VERSION_FILE_BYTES
    {
        return;
    }
    let Ok(text) = std::str::from_utf8(&bytes) else { return };
    let text = text.trim_start_matches('\u{feff}');
    let source = MetadataSource::VersionFile(path.clone());
    let name = path.as_str().to_ascii_lowercase();
    if name.ends_with(".json") {
        read_json(text, &source, claims);
    } else {
        read_text(text, name.starts_with("build"), &source, claims);
    }
}

/// `1.2.3`, `Version 1.2.3`, or lines such as `version=1.2.3` and `Build: 88`.
/// `about_builds` allows a build number to stand alone.
fn read_text(text: &str, about_builds: bool, source: &MetadataSource, claims: &mut Claims) {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with([';', '#', '[']));
    let (mut number, mut build) = (None, None);
    for (index, line) in lines.enumerate() {
        let (key, value) = match line.split_once(['=', ':']) {
            Some((key, value)) => (letters(key), value.trim().trim_matches('"')),
            // Only the first line can speak for itself; the rest is prose.
            None if index == 0 => (String::new(), line.trim_matches('"')),
            None => continue,
        };
        if key.is_empty() || VERSION_KEYS.contains(&key.as_str()) {
            let bare = value.strip_prefix("Version ").or_else(|| value.strip_prefix("version ")).unwrap_or(value);
            number = number.or_else(|| version_number(bare));
        }
        if (key.is_empty() && about_builds) || BUILD_KEYS.contains(&key.as_str()) {
            build = build.or_else(|| build_number(value));
        }
    }
    if let Some(number) = number {
        claims.add_number(number, source.clone());
    }
    if let Some(build) = build {
        claims.add(VersionFact::Name(format!("Build {build}")), source.clone(), Confidence::Detected);
    }
}

fn read_json(text: &str, source: &MetadataSource, claims: &mut Claims) {
    let Ok(serde_json::Value::Object(object)) = serde_json::from_str(text) else { return };
    let field =
        |keys: &[&str]| keys.iter().find_map(|key| object.iter().find(|(k, _)| letters(k) == *key)).map(|f| f.1);
    let string = |keys: &[&str]| field(keys).and_then(|v| v.as_str()).map(str::trim);
    if let Some(number) = string(&VERSION_KEYS).and_then(version_number) {
        claims.add_number(number, source.clone());
    }
    let build = field(&BUILD_KEYS).and_then(|value| match value {
        serde_json::Value::Number(number) => number.as_u64().map(|n| n.to_string()),
        value => value.as_str().map(str::trim).and_then(build_number).map(str::to_owned),
    });
    let name = string(&["versionname"]).map(str::to_owned).or_else(|| build.map(|build| format!("Build {build}")));
    if let Some(name) = name {
        claims.add(VersionFact::Name(name), source.clone(), Confidence::Detected);
    }
    let date = string(&DATE_KEYS).and_then(|date| date.get(..10)).and_then(CalendarDate::parse_iso);
    claims.add_date(date, source.clone(), Confidence::Detected);
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    use udm_core::scope::TrackedScope;

    use super::*;
    use crate::pe::tests::fake_exe;

    const NOW: i64 = 1_800_000_000;

    fn run(path: &Path, scope: Option<&ScopeMatcher>) -> Detection {
        let request = DetectRequest { path, build: BuildId([7; 32]), scope, steam: None, now_unix: NOW };
        detect(&request, &OpContext::detached()).unwrap()
    }

    fn write(root: &Path, path: &str, bytes: &[u8], unix: u64) {
        let native = root.join(path);
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, bytes).unwrap();
        let file = File::options().write(true).open(&native).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(unix)).unwrap();
    }

    fn facts(detection: &Detection) -> Vec<(VersionFact, Confidence)> {
        detection.claims.iter().map(|c| (c.fact.clone(), c.confidence)).collect()
    }

    fn date(unix: i64) -> VersionFact {
        VersionFact::ReleaseDate(CalendarDate::from_unix(unix).unwrap())
    }

    #[test]
    fn nothing_found_means_no_claims_beyond_an_estimated_date() {
        let dir = tempfile::tempdir().unwrap();
        assert!(run(dir.path(), None).claims.is_empty());
        write(dir.path(), "data/a.bin", b"x", 1_600_000_000);
        write(dir.path(), "noise.log", b"x", 1_700_000_000);
        let scope = TrackedScope { only: None, exclude: vec!["*.log".into()] }.compile().unwrap();
        let found = run(dir.path(), Some(&scope));
        assert_eq!(facts(&found), [(date(1_600_000_000), Confidence::Estimate)]);
        assert_eq!(found.claims[0].source, MetadataSource::FileTimes);
    }

    #[test]
    fn version_files_are_read_conservatively() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "VERSION", b"v2.3.1-beta\n", 100);
        write(dir.path(), "build.json", br#"{"Version": 2.5, "build": 88, "buildDate": "2026-03-04T10:00:00Z"}"#, 100);
        write(dir.path(), "version.txt", b"see the website", 100);
        write(dir.path(), "buildinfo.json", b"{ damaged", 100);
        write(dir.path(), "sub/version.txt", b"9.9", 100);
        write(dir.path(), "build.txt", &vec![b'1'; 70_000], 100);
        let found = run(dir.path(), None);
        let mut got = facts(&found);
        got.sort();
        let day = VersionFact::ReleaseDate(CalendarDate::new(2026, 3, 4).unwrap());
        let expected = [VersionFact::Number("2.3.1-beta".into()), VersionFact::Name("Build 88".into()), day]
            .map(|f| (f, Confidence::Detected));
        assert_eq!(got, expected);
    }

    #[test]
    fn text_files_with_sections_and_keys_are_understood() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "version.ini",
            b"; made by the build\n[Version]\nEngineVersion=4.27\nGame Version = v1.8.0\n",
            100,
        );
        write(dir.path(), "buildinfo.txt", b"Branch: main\nBuild: 4711\nsee 9.9.9\n", 100);
        // The same version in another spelling is not a second version.
        write(dir.path(), "build.json", br#"{"version": "1.8.0.0", "build": "4711", "date": "2199-01-01"}"#, 100);
        let found = facts(&run(dir.path(), None));
        let number = (VersionFact::Number("1.8.0.0".into()), Confidence::Detected);
        assert_eq!(found.iter().filter(|fact| **fact == number).count(), 2, "{found:?}");
        assert_eq!(found.iter().filter(|(f, _)| *f == VersionFact::Name("Build 4711".into())).count(), 2);
        assert!(!found.iter().any(|(f, _)| matches!(f, VersionFact::ReleaseDate(_))), "{found:?}");
    }

    #[test]
    fn a_restricted_scope_keeps_everything_else_out() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "tools/my_disk.iso", b"x", 1_600_000_000);
        write(dir.path(), "version.txt", b"9.9.9", 1_700_000_000);
        write(dir.path(), "other.exe", &fake_exe(1_650_000_000, 2), 1_700_000_000);
        let only = Some(vec![RelPath::parse("tools/my_disk.iso").unwrap()]);
        let scope = TrackedScope { only, exclude: Vec::new() }.compile().unwrap();
        let found = run(dir.path(), Some(&scope));
        assert_eq!(facts(&found), [(date(1_600_000_000), Confidence::Estimate)]);
        assert_eq!(found.suggested_name, "my disk");
    }

    #[test]
    fn file_times_come_from_any_depth_but_never_from_an_incomplete_listing() {
        let dir = tempfile::tempdir().unwrap();
        for folder in 0..PARALLEL_FROM * 2 {
            write(dir.path(), &format!("{folder}/a/b/c/d/old"), b"x", 1_500_000_000);
        }
        write(dir.path(), "7/a/b/c/d/e/newest", b"x", 1_600_000_000);
        // Zip defaults and clocks that were wrong are not dates.
        write(dir.path(), "epoch", b"x", 315_532_800);
        write(dir.path(), "future", b"x", 1_900_000_000);
        assert_eq!(facts(&run(dir.path(), None)), [(date(1_600_000_000), Confidence::Estimate)]);

        let root = SafeRoot::open(dir.path()).unwrap();
        let mut survey = Survey::new(&root, None, EARLIEST_TIME..=NOW);
        survey.descend(1, &OpContext::detached()).unwrap();
        assert_eq!((survey.depth, survey.newest()), (1, None));
        survey.entries.store(MAX_ENTRIES - 300, Ordering::Relaxed);
        // Reached among the files on the sixth level.
        survey.descend(MAX_PATH_DEPTH, &OpContext::detached()).unwrap();
        assert!(survey.found.newest_unix.is_some());
        assert_eq!(survey.newest(), None);
    }

    #[test]
    fn a_shared_runtime_says_nothing_about_the_content() {
        let system = std::env::var("SystemRoot").unwrap();
        for marker in ["UnityPlayer.dll", "My_Data/globalgamemanagers"] {
            let dir = tempfile::tempdir().unwrap();
            fs::copy(Path::new(&system).join("System32/kernel32.dll"), dir.path().join("My.exe")).unwrap();
            assert!(facts(&run(dir.path(), None)).iter().any(|(f, _)| matches!(f, VersionFact::Number(_))));
            write(dir.path(), marker, b"x", 1_600_000_000);
            let found = run(dir.path(), None);
            assert!(found.claims.iter().all(|c| c.source == MetadataSource::FileTimes), "{marker}: {found:?}");
        }
    }

    #[test]
    fn versions_of_engines_and_defaults_are_not_versions_of_the_content() {
        let resource = |text: &str, product| ExeVersion {
            product_text: Some(text.into()),
            product,
            file: product,
            ..ExeVersion::default()
        };
        // As found in Unreal Engine 4 and 5 games.
        assert_eq!(program_version(&resource("++UE4+Release-4.27-CL-0", [4, 27, 2, 0])), None);
        assert_eq!(program_version(&resource("UE5-CL-0", [5, 8, 4, 0])), None);
        for default in ["1.0", "1.0.0", "1, 0, 0, 0", ""] {
            assert_eq!(program_version(&resource(default, [1, 0, 0, 0])), None, "{default}");
        }
        // .NET appends a revision that is too long to show.
        let revision = format!("2.3.1+{}", "a".repeat(40));
        assert_eq!(program_version(&resource(&revision, [2, 3, 1, 0])).as_deref(), Some("2.3.1.0"));
        assert_eq!(program_version(&resource("2.0-beta", [2, 0, 0, 0])).as_deref(), Some("2.0-beta"));
    }

    #[test]
    fn a_build_id_is_not_claimed_while_steam_is_updating() {
        let library = tempfile::tempdir().unwrap();
        let folder = crate::steam::tests::add_app(library.path(), 5, "My Game", "MyGame", 1026);
        assert!(!facts(&run(&folder, None)).iter().any(|(f, _)| matches!(f, VersionFact::Name(_))));
    }

    #[test]
    fn steam_and_link_time_are_attributed() {
        let library = tempfile::tempdir().unwrap();
        let folder = crate::steam::tests::add_app(library.path(), 5, "My Game", "MyGame", 4);
        let found = run(&folder, None);
        assert_eq!(found.suggested_name, "My Game");
        assert_eq!(
            facts(&found),
            [
                (VersionFact::Name("Build 1234567".into()), Confidence::Detected),
                (date(1_700_000_000), Confidence::Estimate),
            ]
        );
        write(&folder, "MyGame.exe", &fake_exe(1_650_000_000, 2), 1_690_000_000);
        write(&folder, "unins000.exe", &[0; 9000], 1_690_000_000);
        let found = run(&folder, None);
        assert_eq!(found.claims[1].fact, date(1_650_000_000));
        assert_eq!(found.claims[1].source, MetadataSource::Executable(RelPath::parse("MyGame.exe").unwrap()));
    }

    #[test]
    fn implausible_link_times_are_ignored() {
        for stamp in [100, 1_795_000_000, u32::MAX] {
            let dir = tempfile::tempdir().unwrap();
            write(dir.path(), "tool.exe", &fake_exe(stamp, 2), 1_690_000_000);
            let found = run(dir.path(), None);
            assert_eq!(found.claims[0].source, MetadataSource::FileTimes, "{stamp}");
        }
    }

    #[test]
    fn reads_the_version_resource_of_the_main_program() {
        let system = std::env::var("SystemRoot").unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::copy(Path::new(&system).join("System32/kernel32.dll"), dir.path().join("app.exe")).unwrap();
        let found = run(dir.path(), None);
        let number = found.claims.iter().find_map(|c| match &c.fact {
            VersionFact::Number(n) => Some(n.clone()),
            _ => None,
        });
        assert!(number.as_deref().is_some_and(|n| n.starts_with("10.")), "{found:?}");
        let single = run(&dir.path().join("app.exe"), None);
        assert!(single.claims.iter().any(|c| matches!(c.fact, VersionFact::Number(_))));
    }

    #[test]
    fn picks_the_program_and_a_name_sensibly() {
        let exe = |p: &str, size| (RelPath::parse(p).unwrap(), size);
        let all = [exe("CrashReporter.exe", 900), exe("big.exe", 800), exe("bin/Star_Game.exe", 10)];
        assert_eq!(main_executable(&all, "Star Game").unwrap().as_str(), "bin/Star_Game.exe");
        assert_eq!(main_executable(&all, "Other").unwrap().as_str(), "big.exe");
        let all = [exe("CrashBandicoot.exe", 9), exe("CrashReportClient.exe", 90), exe("t.exe", 99)];
        assert_eq!(main_executable(&all, "Crash Bandicoot").unwrap().as_str(), "CrashBandicoot.exe");
        assert_eq!(main_executable(&all[1..2], "Other"), None);
        assert_eq!(suggest_name(Path::new(r"D:\Games\Star_Game\Binaries\Win64")), "Star Game");
        assert_eq!(suggest_name(Path::new(r"D:\")), r"D:\");
        let all = [exe("hlds.exe", 90), exe("hl.exe", 10)];
        assert_eq!(main_executable(&all, "Half-Life").unwrap().as_str(), "hl.exe");
        for bad in ["1.0.0.0", "0.0.0.0", "1", "release 2", "a.1", ""] {
            assert_eq!(version_number(bad), None, "{bad}");
        }
        assert_eq!(version_number("1, 4, 2, 0").as_deref(), Some("1.4.2.0"));
    }
}
