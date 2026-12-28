//! Finding reusable data and choosing how to rebuild each file.
//!
//! - [`plan`] matches a target manifest against a base manifest without reading
//!   any file.
//! - [`refine`] replaces expensive parts of such a plan with per-file deltas,
//!   where the bytes to make them are available.
//! - [`decode`] turns a delta and its verified base file back into the target.
//! - [`compress`] is the bounded Zstandard wrapper shared with the containers,
//!   and [`Ordered`] the way work is spread over threads.

mod attempt;
pub mod compress;
mod decode;
mod instructions;
mod layout;
mod matching;
mod ordered;
mod plan;
mod refine;
mod signature;

pub use compress::Effort;
pub use decode::{PREFIX_LIMIT, decode};
pub use ordered::Ordered;
pub use plan::{plan, stats};
pub use refine::{OldData, refine};
pub use signature::{BlockSignature, FileSignature, SignatureSet};

/// An engine error that a caller's reader or writer wrapped is passed on.
fn unwrapped(error: std::io::Error, action: &'static str, what: &str) -> udm_core::Error {
    error.downcast::<udm_core::Error>().unwrap_or_else(|error| udm_core::Error::io(action, what)(error))
}

fn write_failed(error: std::io::Error) -> udm_core::Error {
    unwrapped(error, "could not write", "a rebuilt file")
}

fn read_failed(error: std::io::Error) -> udm_core::Error {
    unwrapped(error, "could not read", "a source file")
}
