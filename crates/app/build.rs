//! GPUI builds each frame as nested calls on the main thread. Without
//! optimisation the busier pages come close to the 1 MB of stack that Windows
//! gives it by default, so it gets the 8 MB that other systems give.
//!
//! It also puts the logo into the program as its icon, which GPUI shows on the
//! window and the taskbar, and the name and version that Windows shows above a
//! notification, in the Task Manager and in the list of startup apps, where it
//! would otherwise be "udm.exe": a resource file with resource 1 of each, written
//! by hand so that no resource compiler is needed.

use std::path::Path;

/// The sizes up to 32 are drawings of their own, with fewer and bolder stitches.
const ICON: &str = "assets/udm.ico";

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo::rustc-link-arg-bins=/STACK:8388608");
    // The setup file is started among other downloads, where a library with the
    // name of one of Windows' own would be loaded instead of it.
    println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    let out = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR for build scripts");
    let path = Path::new(&out).join("udm.res");
    let icon = std::fs::read(ICON).expect("the icon is part of the sources");
    std::fs::write(&path, resources(&icon)).expect("the build folder can be written");
    println!("cargo::rustc-link-arg-bins={}", path.display());
}

/// One entry of a `.res` file, with numbered type and name.
fn entry(file: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(32u32.to_le_bytes());
    for number in [0xFFFF, kind, 0xFFFF, id] {
        file.extend(number.to_le_bytes());
    }
    file.extend(0u32.to_le_bytes());
    // Movable and pure; US English.
    file.extend(0x0030u16.to_le_bytes());
    file.extend(0x0409u16.to_le_bytes());
    file.extend([0; 8]);
    file.extend_from_slice(data);
    file.resize(file.len().next_multiple_of(4), 0);
}

/// The images of an icon file as resources. The list of images is the same in
/// both, except that a file says where an image starts and a program its number.
fn resources(icon: &[u8]) -> Vec<u8> {
    const HEAD: usize = 6;
    const IN_FILE: usize = 16;
    let number = |at: usize| u32::from_le_bytes(icon[at..at + 4].try_into().expect("four bytes")) as usize;

    // Every resource file starts with an empty entry.
    let mut file = Vec::new();
    file.extend(0u32.to_le_bytes());
    file.extend(32u32.to_le_bytes());
    for number in [0xFFFFu16, 0, 0xFFFF, 0] {
        file.extend(number.to_le_bytes());
    }
    file.extend([0; 16]);

    let mut group = icon[..HEAD].to_vec();
    for id in 1..=u16::from_le_bytes([icon[4], icon[5]]) {
        let at = HEAD + usize::from(id - 1) * IN_FILE;
        let (length, start) = (number(at + 8), number(at + 12));
        entry(&mut file, RT_ICON, id, &icon[start..start + length]);
        group.extend(&icon[at..at + 12]);
        group.extend(id.to_le_bytes());
    }
    // GPUI loads resource 1 for the window.
    entry(&mut file, RT_GROUP_ICON, 1, &group);
    entry(&mut file, RT_VERSION, 1, &version());
    file
}

/// Name and version as Windows keeps them (`VS_VERSIONINFO`).
fn version() -> Vec<u8> {
    let version = std::env::var("CARGO_PKG_VERSION").expect("cargo sets the version for build scripts");
    let mut numbers = version.split(['.', '-', '+']).map(|part| part.parse::<u32>().unwrap_or(0));
    let (major, minor, patch) = (numbers.next(), numbers.next(), numbers.next());
    let number = [major.unwrap_or(0) << 16 | minor.unwrap_or(0), patch.unwrap_or(0) << 16];
    // Its mark and own version; those of the file and of the product; which flags
    // count, and none; for Windows; a program; then nothing more.
    let fixed = [0xFEEF_04BD, 0x1_0000, number[0], number[1], number[0], number[1], 0x3F, 0, 0x4_0004, 1, 0, 0, 0];
    let fixed: Vec<u8> = fixed.iter().flat_map(|part: &u32| part.to_le_bytes()).collect();

    let texts = [("FileDescription", "UDM"), ("ProductName", "UDM"), ("FileVersion", &version)];
    let texts = texts.into_iter().chain([("ProductVersion", version.as_str())]).map(|(name, text)| {
        let text = wide(text);
        node(name, true, (text.len() / 2) as u16, &text, [])
    });
    // US English in UTF-16.
    let table = node("040904b0", true, 0, &[], texts);
    let language = node("Translation", false, 4, &[0x09, 0x04, 0xB0, 0x04], []);
    let parts = [node("StringFileInfo", true, 0, &[], [table]), node("VarFileInfo", true, 0, &[], [language])];
    node("VS_VERSION_INFO", false, fixed.len() as u16, &fixed, parts)
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// One part of the version: its length, that of its value, whether that is text,
/// its name, the value and the parts below it, each of which starts at a multiple
/// of four bytes.
fn node(name: &str, is_text: bool, length: u16, value: &[u8], parts: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut node = [[0; 2], length.to_le_bytes(), u16::from(is_text).to_le_bytes()].concat();
    node.extend(wide(name));
    for part in std::iter::once(value.to_vec()).chain(parts) {
        node.resize(node.len().next_multiple_of(4), 0);
        node.extend(part);
    }
    let all = (node.len() as u16).to_le_bytes();
    node[..2].copy_from_slice(&all);
    node
}
