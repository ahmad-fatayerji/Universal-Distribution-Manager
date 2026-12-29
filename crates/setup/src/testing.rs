//! A computer for one test: a folder, and a registry key of its own that is
//! removed with it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use windows_registry::CURRENT_USER;

use crate::package::{self, Package};
use crate::places::TEST_REGISTRY;
use crate::registry;
use crate::{APP, HELPERS, Places, entries};

pub struct World {
    _folder: tempfile::TempDir,
    root: PathBuf,
    pub places: Places,
}

impl World {
    #[allow(clippy::new_without_default)] // Making one touches the disk.
    pub fn new() -> Self {
        let folder = tempfile::tempdir().expect("a temporary folder");
        // GitHub's computers name the temporary folder by its short name.
        let root = entries::long(folder.path());
        let places = Places::below(&root);
        for dir in [&places.start_menu, &places.desktop, &places.temp] {
            fs::create_dir_all(dir).expect("folders of the test");
        }
        Self { _folder: folder, root, places }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The setup file whose programs `tag` tells apart from those of others.
    pub fn setup_file(&self, tag: &str) -> PathBuf {
        let source = self.root().join(format!("source-{tag}"));
        let setup = source.join("setup.exe");
        if setup.is_file() {
            return setup;
        }
        fs::create_dir_all(&source).expect("a folder for the sources");
        let program = source.join(APP);
        fs::write(&program, fake_program(format!("app {tag}").as_bytes())).expect("written");
        let helpers = HELPERS.map(|name| {
            let path = source.join(name);
            fs::write(&path, format!("{name} {tag} ").repeat(2000)).expect("written");
            path
        });
        package::pack(&program, &helpers, &setup).expect("packed");
        setup
    }

    pub fn package(&self, tag: &str) -> Package {
        package::inspect(&self.setup_file(tag)).expect("a good file").expect("a setup file")
    }

    /// Everything of this test's computer: files with their content, folders,
    /// and the registry. The setup files themselves are left out.
    pub fn snapshot(&self) -> BTreeMap<String, String> {
        let mut all = BTreeMap::new();
        walk(self.root(), self.root(), &mut all);
        dump(&self.places.registry, &mut all);
        all
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = registry::remove_tree(&self.places.registry);
        let _ = registry::remove_if_empty(TEST_REGISTRY);
    }
}

fn walk(root: &Path, folder: &Path, all: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(folder).expect("readable").map(|entry| entry.expect("readable")) {
        let path = entry.path();
        let name = path.strip_prefix(root).expect("inside").to_string_lossy().into_owned();
        if name.starts_with("source-") {
            continue;
        }
        if path.is_dir() {
            all.insert(format!("{name}\\"), String::new());
            walk(root, &path, all);
        } else {
            // Some tests hold a file.
            let content =
                fs::read(&path).map_or_else(|_| "in use".into(), |content| blake3::hash(&content).to_string());
            all.insert(name, content);
        }
    }
}

fn dump(key: &str, all: &mut BTreeMap<String, String>) {
    let Ok(opened) = CURRENT_USER.open(key) else { return };
    all.insert(format!("registry {key}"), String::new());
    for (name, value) in opened.values().expect("values") {
        let text = String::try_from(value.clone()).unwrap_or_else(|_| format!("{:?}", &value[..]));
        all.insert(format!("registry {key} [{name}]"), text);
    }
    for child in opened.keys().expect("keys") {
        dump(&format!(r"{key}\{child}"), all);
    }
}

/// The smallest file that reads as a Windows program with one section, which
/// holds `content`.
pub fn fake_program(content: &[u8]) -> Vec<u8> {
    const HEADERS: usize = 0x200;
    const PE: usize = 0x80;
    const OPTIONAL: u16 = 0xF0;
    let raw = content.len().next_multiple_of(0x200);
    let mut file = vec![0; HEADERS + raw];
    let mut put = |at: usize, bytes: &[u8]| file[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"MZ");
    put(0x3C, &(PE as u32).to_le_bytes());
    put(PE, b"PE\0\0");
    put(PE + 6, &1u16.to_le_bytes());
    put(PE + 20, &OPTIONAL.to_le_bytes());
    let optional = PE + 24;
    put(optional, &0x20Bu16.to_le_bytes());
    put(optional + 60, &(HEADERS as u32).to_le_bytes());
    put(optional + 108, &16u32.to_le_bytes());
    let section = optional + usize::from(OPTIONAL);
    put(section + 16, &(raw as u32).to_le_bytes());
    put(section + 20, &(HEADERS as u32).to_le_bytes());
    put(HEADERS, content);
    file
}
