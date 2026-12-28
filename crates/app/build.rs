//! GPUI builds each frame as nested calls on the main thread. Without
//! optimisation the busier pages come close to the 1 MB of stack that Windows
//! gives it by default, so it gets the 8 MB that other systems give.
//!
//! It also draws the brand mark into the program's icon, which GPUI shows on the
//! window and the taskbar: a resource file with resource 1, written by hand so
//! that no resource compiler or image library is needed. The shape is that of
//! `src/ui/brand.rs`.

use std::path::Path;

/// The side of one square, the radius of its corners and the accent, all as in
/// the app; an icon cannot follow the accent colour of Windows.
const SIDE: f32 = 0.66;
const CORNER: f32 = 0.16;
const COLOR: [u8; 3] = [0x00, 0x78, 0xD4];
/// How solid the squares are where they do not overlap.
const WASH: f32 = 0.6;
const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo::rustc-link-arg-bins=/STACK:8388608");
    let out = std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR for build scripts");
    let path = Path::new(&out).join("udm.res");
    std::fs::write(&path, resources()).expect("the build folder can be written");
    println!("cargo::rustc-link-arg-bins={}", path.display());
}

/// Whether a point, in parts of the mark, lies in a rounded square at `at`.
fn inside(x: f32, y: f32, at: f32) -> bool {
    let (x, y) = (x - at, y - at);
    if !(0.0..=SIDE).contains(&x) || !(0.0..=SIDE).contains(&y) {
        return false;
    }
    let dx = (CORNER - x).max(x - (SIDE - CORNER)).max(0.0);
    let dy = (CORNER - y).max(y - (SIDE - CORNER)).max(0.0);
    dx * dx + dy * dy <= CORNER * CORNER
}

/// One image of an icon: a bitmap header, the pixels from the bottom up, and the
/// mask that the alpha channel makes redundant.
fn image(size: u32) -> Vec<u8> {
    const SAMPLES: u32 = 4;
    let mut data = Vec::new();
    data.extend(40u32.to_le_bytes());
    data.extend(size.to_le_bytes());
    // Twice the height: the mask follows the pixels.
    data.extend((size * 2).to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(32u16.to_le_bytes());
    data.extend([0; 24]);
    for row in (0..size).rev() {
        for column in 0..size {
            let mut alpha = 0.0;
            for sample in 0..SAMPLES * SAMPLES {
                let at = |pixel: u32, step: u32| (pixel as f32 + (step as f32 + 0.5) / SAMPLES as f32) / size as f32;
                let (x, y) = (at(column, sample % SAMPLES), at(row, sample / SAMPLES));
                alpha += match (inside(x, y, 0.0), inside(x, y, 1.0 - SIDE)) {
                    (true, true) => 1.0,
                    (false, false) => 0.0,
                    _ => WASH,
                };
            }
            let alpha = (alpha / (SAMPLES * SAMPLES) as f32 * 255.0).round() as u8;
            data.extend([COLOR[2], COLOR[1], COLOR[0], alpha]);
        }
    }
    let mask_row = size.div_ceil(32) * 4;
    data.resize(data.len() + (mask_row * size) as usize, 0);
    data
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

fn resources() -> Vec<u8> {
    // Every resource file starts with an empty entry.
    let mut file = Vec::new();
    file.extend(0u32.to_le_bytes());
    file.extend(32u32.to_le_bytes());
    for number in [0xFFFFu16, 0, 0xFFFF, 0] {
        file.extend(number.to_le_bytes());
    }
    file.extend([0; 16]);

    let mut group = Vec::new();
    for number in [0u16, 1, SIZES.len() as u16] {
        group.extend(number.to_le_bytes());
    }
    for (at, size) in SIZES.into_iter().enumerate() {
        let data = image(size);
        let id = at as u16 + 1;
        entry(&mut file, RT_ICON, id, &data);
        // 0 stands for 256.
        group.extend([size as u8, size as u8, 0, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((data.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    // GPUI loads resource 1 for the window.
    entry(&mut file, RT_GROUP_ICON, 1, &group);
    file
}
