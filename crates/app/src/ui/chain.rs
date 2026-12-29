//! The chain of versions on Home: a small piece for each, oldest at the left,
//! joined by two stitches. It says nothing that the page does not say.

use gpui_kit::*;
use udm_api::{Availability, BuildId, Relationship, VersionInfo};

use crate::theme::{dp, tokens};

/// Pieces at most.
const LIMIT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// Older and kept on this PC.
    Kept,
    Installed,
    /// Not here: a hollow piece.
    Away,
    /// Here, but newer than the installed one.
    Ahead,
}

/// What the chain of a folder holds. `offered` is the version on offer, if one
/// is. Versions whose order is not known are not in it.
pub fn chain(versions: &[VersionInfo], offered: Option<BuildId>) -> Vec<Version> {
    let here = |v: &VersionInfo| matches!(v.availability, Availability::Offline | Availability::Installed);
    let installed = versions.iter().find(|v| v.is_current);
    let next = versions
        .iter()
        .find(|v| Some(v.build) == offered && !v.is_current && !matches!(v.relationship, Relationship::Older(_)))
        .or_else(|| {
            // The newest one known to be newer and complete, after going back.
            versions.iter().find(|v| matches!(v.relationship, Relationship::Newer(_)) && here(v))
        });
    let room = LIMIT - usize::from(installed.is_some()) - usize::from(next.is_some());
    // The list is newest first.
    let older = versions.iter().filter(|v| matches!(v.relationship, Relationship::Older(_)) && here(v)).count();
    let mut chain: Vec<Version> = std::iter::repeat_n(Version::Kept, older.min(room)).collect();
    chain.extend(installed.map(|_| Version::Installed));
    chain.extend(next.map(|v| if here(v) { Version::Ahead } else { Version::Away }));
    chain
}

/// What a row draws. The folder may know nothing of the version on offer, because it
/// only looks like the one it is offered for. One version alone is no chain: a single
/// piece says nothing and looks like something to tick.
pub fn chain_with(versions: &[VersionInfo], offered: Option<BuildId>) -> Vec<Version> {
    let mut links = chain(versions, offered);
    let unknown = offered.is_some_and(|build| !versions.iter().any(|version| version.build == build));
    // Without any versions they are only not read yet.
    if unknown && !versions.is_empty() && !matches!(links.last(), Some(Version::Away | Version::Ahead)) {
        links.truncate(LIMIT - 1);
        links.push(Version::Away);
    }
    if links.len() < 2 {
        links.clear();
    }
    links
}

#[derive(IntoElement)]
pub struct VersionChain(pub Vec<Version>);

impl RenderOnce for VersionChain {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let bar = move |left: f32, top: f32, width: f32, height: f32, color: Hsla| {
            div().absolute().left(dp(left)).top(dp(top)).w(dp(width)).h(dp(height)).bg(color)
        };
        let parts = self.0.into_iter().enumerate().flat_map(move |(at, version)| {
            let join = (at > 0).then(|| {
                let join = div().relative().flex_none().w(dp(20.0)).h(dp(12.0));
                match version {
                    Version::Away => join.child(bar(0.0, 5.5, 20.0, 1.0, t.fg_faint)),
                    _ => join
                        .child(bar(5.0, 1.0, 2.5, 10.0, t.thread))
                        .child(bar(12.5, 1.0, 2.5, 10.0, t.thread))
                        .child(bar(0.0, 5.0, 20.0, 2.0, t.thread)),
                }
            });
            let piece = div().flex_none().size(dp(12.0)).rounded(dp(3.5));
            let piece = match version {
                Version::Kept | Version::Ahead => piece.bg(t.thread),
                Version::Installed => piece.bg(t.accent),
                Version::Away => piece.border(px(1.5)).border_color(t.fg_faint),
            };
            join.into_iter().chain([piece])
        });
        div().flex().items_center().h(dp(14.0)).children(parts)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use udm_api::Backend as _;

    use super::{LIMIT, Version, chain, chain_with};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn the_chain_is_short_and_has_the_installed_one() {
        let backend = DemoBackend::manual(DemoState::Full);
        for item in backend.library().expect("the sample library") {
            let versions = backend.versions(item.id).expect("versions");
            let links = chain(&versions, None);
            assert!(links.len() <= LIMIT, "{}", item.name);
            let installed = links.iter().filter(|v| **v == Version::Installed).count();
            assert!(installed <= 1);
            assert!(links.iter().take_while(|v| **v != Version::Installed).all(|v| *v == Version::Kept));
        }
    }

    #[test]
    fn one_version_alone_is_no_chain() {
        let backend = DemoBackend::manual(DemoState::Full);
        let library = backend.library().expect("the sample library");
        let installed = library
            .iter()
            .flat_map(|item| backend.versions(item.id).expect("versions"))
            .find(|version| version.is_current)
            .expect("something is installed");
        let versions = [installed];
        assert_eq!(chain(&versions, None), [Version::Installed]);
        assert!(chain_with(&versions, None).is_empty());
        let offered = Some(udm_api::BuildId([7; 32]));
        assert_eq!(chain_with(&versions, offered), [Version::Installed, Version::Away]);
    }
}
