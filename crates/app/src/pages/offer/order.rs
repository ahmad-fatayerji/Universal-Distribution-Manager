//! Whether the version on the page is newer than the one before it. Nobody else can
//! know that, so whoever offers it says it with one tick.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::*;
use udm_api::{Backend, BuildId, CollectionId, RelationChoice, Result, VersionLabel};

use super::{OfferPage, Predecessor};
use crate::ui::date_words;

/// What is said about the version before the one that is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Order {
    before: BuildId,
    /// It was said already, here or by a release.
    known: bool,
    said: bool,
}

impl Order {
    /// Blocks. Returns what the offered version follows. What was known until now
    /// and is not said any more is taken back first, or it would go along.
    pub(super) fn tell(
        order: Option<Self>,
        backend: &dyn Backend,
        item: CollectionId,
        build: BuildId,
    ) -> Result<Vec<BuildId>> {
        match order {
            Some(Self { before, said: true, .. }) => Ok(vec![before]),
            Some(Self { before, known: true, said: false }) => {
                backend.relate_versions(item, build, RelationChoice::Clear, before)?;
                Ok(Vec::new())
            }
            _ => Ok(Vec::new()),
        }
    }
}

/// "Newer than V1.4.1"
fn words(before: &VersionLabel) -> String {
    match &before.title {
        Some(title) => format!("Newer than {title}"),
        None => {
            let date = date_words(&before.date);
            let (first, rest) = date.split_at(date.chars().next().map_or(0, char::len_utf8));
            format!("Newer than the version {}{rest}", first.to_lowercase())
        }
    }
}

impl OfferPage {
    /// The likely version before this one, once it was looked for.
    fn before(&self, build: BuildId, cx: &App) -> Option<Predecessor> {
        let access = self.access.read(cx).ready().filter(|access| access.version.build == build)?;
        access.suggested_predecessor.clone()
    }

    /// Only what is known already is said without being asked for.
    pub(super) fn order(&self, build: BuildId, cx: &App) -> Option<Order> {
        let Predecessor { version, known } = self.before(build, cx)?;
        let (before, known) = (version.build, known.is_some());
        let said = self.newer.filter(|(of, _)| *of == (build, before)).map_or(known, |(_, said)| said);
        Some(Order { before, known, said })
    }

    pub(super) fn newer_tick(&self, build: BuildId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (Order { before, said, .. }, version) = (self.order(build, cx)?, self.before(build, cx)?.version);
        let say = cx.listener(move |page, said: &bool, _, cx| {
            page.newer = Some(((build, before), *said));
            cx.notify();
        });
        Some(Checkbox::new("newer").label(words(&version)).checked(said).on_change(say).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{BuildId, CalendarDate, DateKind, DateLabel, VersionLabel};

    use super::words;

    #[test]
    fn a_version_without_a_name_is_told_by_its_date() {
        let date = CalendarDate::new(2026, 12, 28).expect("a date");
        let date = DateLabel { kind: DateKind::FirstSeen, date, confidence: None };
        let mut before = VersionLabel { build: BuildId([1; 32]), title: Some("V1.4.1".into()), date };
        assert_eq!(words(&before), "Newer than V1.4.1");
        before.title = None;
        assert_eq!(words(&before), "Newer than the version first seen December 28, 2026");
    }
}
