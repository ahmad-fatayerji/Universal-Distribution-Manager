//! The one place that decides which engine the app talks to.

use std::sync::Arc;

use udm_api::Backend;

use crate::cli::{Cli, DemoState};
use crate::demo::DemoBackend;

/// The real engine is not wired up yet, so both `--demo` and a normal start use
/// sample data. Adding it is a change to the second arm only.
pub fn create(cli: &Cli) -> Arc<dyn Backend> {
    match cli.demo {
        true => Arc::new(DemoBackend::live(cli.demo_state)),
        false => Arc::new(DemoBackend::live(cli.demo_state)),
    }
}

/// Where `--item`, `--tab` and `--dialog` look things up when the app's own
/// backend cannot answer, because it was asked to show loading or errors. The
/// sample world has the same ids every time.
pub fn directory(cli: &Cli) -> Option<Arc<dyn Backend>> {
    matches!(cli.demo_state, DemoState::Loading | DemoState::Error)
        .then(|| Arc::new(DemoBackend::manual(DemoState::Full)) as Arc<dyn Backend>)
}
