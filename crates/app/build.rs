//! GPUI builds each frame as nested calls on the main thread. Without
//! optimisation the busier pages come close to the 1 MB of stack that Windows
//! gives it by default, so it gets the 8 MB that other systems give.
//!
//! It also puts the logo into the program as its icon, which GPUI shows on the
//! window and the taskbar: a resource file with resource 1, written by hand so
//! that no resource compiler is needed.

use std::path::Path;

/// The sizes up to 32 are drawings of their own, with fewer and bolder stitches.
const ICON: &str = "assets/udm.ico";

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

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
    file
}
