//! Say how two versions relate: newer, earlier, an alternative, or a separate
//! line. Order is never guessed, so this is how it becomes known.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::*;
use udm_api::{BuildId, CollectionId, ErrorKind, Failure, RelationChoice, Relationship, VersionInfo};
use udm_core::version::RelationBasis;

use super::{DialogView, close_button};
use crate::pages::item::date_line;
use crate::store;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::menu::{MenuRow, menu};
use crate::ui::{
    ButtonExt as _, ErrorNotice, FormField, Notice, SkeletonRows, answer_footer, answer_option, dialog_body,
    dialog_part, dropdown,
};

const CHOICES: [(RelationChoice, &str); 5] = [
    (RelationChoice::Newer, "Newer"),
    (RelationChoice::Older, "Older"),
    (RelationChoice::Alternative, "An alternative"),
    (RelationChoice::Divergent, "On a separate line"),
    (RelationChoice::Clear, "Not known"),
];

pub struct RelateDialog {
    item: CollectionId,
    subject: BuildId,
    versions: Vec<VersionInfo>,
    /// The version the statement compares with.
    other: Option<BuildId>,
    choice: Option<RelationChoice>,
    failure: Option<Failure>,
    loading: Option<Task<()>>,
    saving: Option<Task<()>>,
    /// Holds the focus until there is something to choose, so that Enter never
    /// presses *Cancel*.
    body: FocusHandle,
}

/// How `subject` compares with `other`, as far as that is known here: what is
/// known about a version is always about the installed one.
fn known(subject: &VersionInfo, other: &VersionInfo) -> Option<Relationship> {
    if other.is_current {
        Some(subject.relationship)
    } else if subject.is_current {
        Some(match other.relationship {
            Relationship::Newer(basis) => Relationship::Older(basis),
            Relationship::Older(basis) => Relationship::Newer(basis),
            same => same,
        })
    } else {
        None
    }
}

/// "The release history says V1.4.2 is newer than V1.4.1."
fn known_sentence(subject: &VersionInfo, other: &VersionInfo) -> Option<String> {
    let (a, b) = (subject.title(), other.title());
    let who = |basis| match basis {
        RelationBasis::ReleaseHistory => "The release history says",
        RelationBasis::Person => "You or a friend said",
    };
    Some(match known(subject, other)? {
        Relationship::Newer(basis) => format!("{} {a} is newer than {b}.", who(basis)),
        Relationship::Older(basis) => format!("{} {a} is earlier than {b}.", who(basis)),
        Relationship::Alternative => format!("{a} is an alternative to {b}."),
        Relationship::Divergent => format!("{a} is on a separate line from {b}."),
        Relationship::Unknown => "How they relate is not known yet.".into(),
        Relationship::Same => return None,
    })
}

/// "V1.4.1, installed, released November 30, 2026"
fn line(version: &VersionInfo, all: &[VersionInfo]) -> String {
    let installed = if version.is_current { ", installed" } else { "" };
    let date = date_line(version, all);
    let mut letters = date.chars();
    let date: String = letters.next().into_iter().flat_map(char::to_lowercase).chain(letters).collect();
    format!("{}{installed}, {date}", version.title())
}

/// The release history is signed: a person cannot turn its order around.
fn contradicts(subject: &VersionInfo, other: &VersionInfo, choice: RelationChoice) -> bool {
    matches!(
        (known(subject, other), choice),
        (Some(Relationship::Newer(RelationBasis::ReleaseHistory)), RelationChoice::Older)
            | (Some(Relationship::Older(RelationBasis::ReleaseHistory)), RelationChoice::Newer)
    )
}

impl RelateDialog {
    pub fn new(item: CollectionId, build: BuildId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            item,
            subject: build,
            versions: Vec::new(),
            other: None,
            choice: None,
            failure: None,
            loading: Some(Self::load(item, window, cx)),
            saving: None,
            body: cx.focus_handle(),
        }
    }

    fn load(item: CollectionId, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        store::run_in(
            window,
            cx,
            move |b| b.versions(item),
            |dialog: &mut Self, result, _, cx| {
                match result {
                    Ok(versions) => {
                        // The installed version is what most questions are about.
                        let others = || versions.iter().filter(|v| v.build != dialog.subject);
                        dialog.other = others().find(|v| v.is_current).or_else(|| others().next()).map(|v| v.build);
                        dialog.versions = versions;
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                dialog.loading = None;
                cx.notify();
            },
        )
    }

    fn version(&self, build: BuildId) -> Option<&VersionInfo> {
        self.versions.iter().find(|v| v.build == build)
    }

    fn pair(&self) -> Option<(&VersionInfo, &VersionInfo)> {
        Some((self.version(self.subject)?, self.version(self.other?)?))
    }

    fn ready(&self) -> Option<RelationChoice> {
        let (subject, other) = self.pair()?;
        self.choice.filter(|choice| self.saving.is_none() && !contradicts(subject, other, *choice))
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(choice), Some(object)) = (self.ready(), self.other) else { return };
        let (item, subject) = (self.item, self.subject);
        self.failure = None;
        self.saving = Some(store::run_in(
            window,
            cx,
            move |b| b.relate_versions(item, subject, choice, object),
            |dialog, result, window, cx| match result {
                Ok(()) => {
                    window.close_dialog(cx);
                    crate::nav::report("Saved", window, cx);
                }
                Err(failure) => {
                    dialog.saving = None;
                    dialog.failure = Some(failure);
                    cx.notify();
                }
            },
        ));
        cx.notify();
    }

    /// The version to compare with; a plain line when there is only one.
    fn compared_with(&self, other: &VersionInfo, window: &mut Window, cx: &mut Context<Self>) -> FormField {
        let field = FormField::new("Compared with");
        let others: Vec<(BuildId, String)> = self
            .versions
            .iter()
            .filter(|v| v.build != self.subject)
            .map(|v| (v.build, line(v, &self.versions)))
            .collect();
        let chosen = line(other, &self.versions);
        if others.len() < 2 {
            return field.child(div().text_body().child(chosen));
        }
        let trigger = dropdown("compared-with", chosen, format!("Compared with: {}", other.title()), cx).w_full();
        let (dialog, current) = (cx.weak_entity(), other.build);
        let rows = move |_: &mut App| {
            others
                .iter()
                .map(|(build, name)| {
                    let (dialog, build) = (dialog.clone(), *build);
                    let choose = move |_: &mut Window, cx: &mut App| {
                        let _ = dialog.update(cx, |dialog, cx| {
                            dialog.other = Some(build);
                            dialog.failure = None;
                            cx.notify();
                        });
                    };
                    MenuRow::new(name.clone(), choose).chosen(build == current).into()
                })
                .collect()
        };
        field.child(menu("compared-with-menu", trigger, rows, window, cx))
    }

    /// Why the choice is not possible, or why it was not saved.
    fn problem(&self, subject: &VersionInfo, other: &VersionInfo) -> Option<AnyElement> {
        let title = "This contradicts what is known";
        if self.choice.is_some_and(|choice| contradicts(subject, other, choice)) {
            let known = known_sentence(subject, other).unwrap_or_default();
            let text = format!("{known} It comes with the versions and cannot be changed here.");
            return Some(Notice::warning("relation-warning", title).text(text).into_any_element());
        }
        let failure = self.failure.clone()?;
        // The engine's own words for a conflict are about files.
        if failure.kind == ErrorKind::Conflict {
            let text = "Together with what was said about other versions, one would be both newer and earlier. \
                        Nothing was saved.";
            return Some(Notice::warning("relation-warning", title).text(text).into_any_element());
        }
        Some(ErrorNotice::new("relate-error", failure).into_any_element())
    }
}

impl DialogView for RelateDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Newer or older".into()
    }

    fn holds_work(&self, _cx: &App) -> bool {
        self.saving.is_some() || self.choice.is_some()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let save = Button::new("save-relation")
            .primary()
            .caption("Save")
            .loading(self.saving.is_some())
            .main_off(self.ready().is_none(), &tokens(cx))
            .on_click(cx.listener(|dialog, _, window, cx| dialog.save(window, cx)));
        let nothing = self.choice.is_none() && self.pair().is_some();
        answer_footer(None, nothing.then_some("Choose one"), [close_button("Cancel"), save], cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.body.clone())
    }
}

impl Render for RelateDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = dialog_body().track_focus(&self.body);
        if self.loading.is_some() {
            return body.child(SkeletonRows::new(3));
        }
        let Some((subject, other)) = self.pair().map(|(subject, other)| (subject.clone(), other.clone())) else {
            return match self.failure.clone() {
                Some(failure) => {
                    let dialog = cx.weak_entity();
                    body.child(ErrorNotice::new("relate-error", failure).on_retry(move |window, cx| {
                        let _ = dialog.update(cx, |dialog, cx| {
                            dialog.failure = None;
                            dialog.loading = Some(Self::load(dialog.item, window, cx));
                            cx.notify();
                        });
                    }))
                }
                None => body.child(div().text_body().child("There is no other version to compare with yet.")),
            };
        };
        let (subject, other) = (&subject, &other);
        let group = RadioGroup::new("relation")
            .gap(dp(0.0))
            .selected_index(self.choice.and_then(|choice| CHOICES.iter().position(|(c, _)| *c == choice)))
            .on_change(cx.listener(|dialog, at: &usize, _, cx| {
                dialog.choice = CHOICES.get(*at).map(|(choice, _)| *choice);
                dialog.failure = None;
                cx.notify();
            }))
            .children(CHOICES.iter().enumerate().map(|(at, (_, label))| answer_option(("relation", at), *label)));
        let known = known_sentence(subject, other).filter(|_| known(subject, other) != Some(Relationship::Unknown));
        let compared = self.compared_with(other, window, cx);
        body.child(match known {
            Some(known) => compared.help(known),
            None => compared,
        })
        .child(dialog_part("relation-part", format!("{} is", subject.title())).child(group))
        .children(self.problem(subject, other))
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{Availability, BuildId, RelationChoice, Relationship, VersionDates, VersionInfo};
    use udm_core::version::RelationBasis;

    use super::{contradicts, known_sentence};

    fn version(title: &str, current: bool, relationship: Relationship) -> VersionInfo {
        VersionInfo {
            build: BuildId([u8::from(current); 32]),
            title: Some(title.into()),
            number: None,
            custom_name: None,
            notes: None,
            dates: VersionDates { released: None, shared: None, first_seen: 0, installed: None, scanned: None },
            conflicts: Vec::new(),
            is_current: current,
            relationship,
            order_from: None,
            channel: None,
            peers: Vec::new(),
            availability: Availability::Offline,
            pinned: false,
            full_size: 0,
            file_count: 0,
            kept_bytes: 0,
            download_bytes: None,
        }
    }

    #[test]
    fn a_statement_against_the_release_history_is_caught_both_ways_round() {
        let newer = version("B", false, Relationship::Newer(RelationBasis::ReleaseHistory));
        let installed = version("A", true, Relationship::Same);
        assert!(contradicts(&newer, &installed, RelationChoice::Older));
        assert!(contradicts(&installed, &newer, RelationChoice::Newer));
        assert!(!contradicts(&newer, &installed, RelationChoice::Newer));
        assert!(!contradicts(&installed, &newer, RelationChoice::Older));
        let by_hand = version("C", false, Relationship::Newer(RelationBasis::Person));
        assert!(!contradicts(&by_hand, &installed, RelationChoice::Older));
        // Nothing is known here about two versions that are not installed.
        assert!(!contradicts(&newer, &by_hand, RelationChoice::Older));
        assert_eq!(known_sentence(&newer, &by_hand), None);
    }

    #[test]
    fn what_is_known_is_said_from_the_side_of_the_question() {
        let newer = version("B", false, Relationship::Newer(RelationBasis::ReleaseHistory));
        let installed = version("A", true, Relationship::Same);
        assert_eq!(known_sentence(&newer, &installed).as_deref(), Some("The release history says B is newer than A."));
        assert_eq!(
            known_sentence(&installed, &newer).as_deref(),
            Some("The release history says A is earlier than B.")
        );
    }
}
