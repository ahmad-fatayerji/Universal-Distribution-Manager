//! GPUI builds each frame as nested calls on the main thread. Without
//! optimisation the busier pages come close to the 1 MB of stack that Windows
//! gives it by default, so it gets the 8 MB that other systems give.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rustc-link-arg-bins=/STACK:8388608");
    }
}
