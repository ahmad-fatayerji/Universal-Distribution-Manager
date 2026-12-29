//! Edit what is said about a version: name, number, release date and notes.
//! Disagreements are a choice; how sure each value is, is behind *Details*. No file is changed.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ThemeStyled as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    BuildId, CalendarDate, ClaimOption, CollectionId, Confidence, ErrorKind, Failure, VersionEdit, VersionInfo,
    confidence_label,
};
use udm_core::version::{Field, Resolved, VersionFact};

use super::{DialogView, close_button};
use crate::flows::parts::muted;
use crate::store;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, Disclosure, ErrorNotice, FormField, SkeletonRows, dialog_body, dialog_footer, text_area, text_input,
};

pub struct VersionInfoDialog {
    item: CollectionId,
    build: BuildId,
    /// As loaded; what differs from it is saved.
    version: Option<Arc<VersionInfo>>,
    name: Entity<InputState>,
    number: Entity<InputState>,
    notes: Entity<TextareaState>,
    released: Entity<DatePickerState>,
    /// The option chosen for each disagreement, by its position.
    chosen: Vec<Option<usize>>,
    failure: Option<Failure>,
    _loading: Task<()>,
    saving: Option<Task<()>>,
    /// Holds the focus until the first field is there.
    body: FocusHandle,
    details: bool,
    _subscriptions: [Subscription; 4],
}

fn date_text(date: CalendarDate) -> Date {
    Date::Single(date.iso().parse().ok())
}

fn picked(date: Date) -> Option<CalendarDate> {
    let Date::Single(Some(date)) = date else { return None };
    CalendarDate::new(date.year().try_into().ok()?, date.month().try_into().ok()?, date.day().try_into().ok()?)
}

fn value_words(fact: &VersionFact) -> String {
    match fact {
        VersionFact::Number(text) | VersionFact::Name(text) | VersionFact::Notes(text) => text.clone(),
        VersionFact::ReleaseDate(date) => date.to_string(),
    }
}

/// "September 9, 2026 · from Alex"
fn claim_words(option: &ClaimOption) -> String {
    let who = if option.contributor == "You" { "you" } else { option.contributor.as_str() };
    let how_sure = match option.confidence {
        Confidence::Official => ", officially verified",
        Confidence::Detected => ", automatically detected",
        Confidence::Estimate => ", a guess",
        Confidence::UserConfirmed => "",
    };
    format!("{} · from {who}{how_sure}", value_words(&option.value))
}

/// How the value that is shown came about.
fn known<T>(what: &str, claim: Option<&Resolved<T>>) -> Option<String> {
    let claim = claim?;
    let sure = confidence_label(Some(claim.confidence));
    Some(format!("{what}: {}, {}", sure.to_lowercase(), crate::pages::item::source_words(&claim.source)))
}

impl VersionInfoDialog {
    pub fn new(item: CollectionId, build: BuildId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("For example: December Update"));
        let number = cx.new(|cx| InputState::new(window, cx).placeholder("For example: 1.4.2"));
        let notes = cx.new(|cx| TextareaState::new(window, cx).rows(3).placeholder("What changed in this version"));
        let released = cx.new(|cx| DatePickerState::new(window, cx).date_format("%B %-d, %Y"));
        let changed = |dialog: &mut Self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => dialog.save(window, cx),
            _ => {}
        };
        let _subscriptions = [
            cx.subscribe_in(&name, window, move |d, _, event: &InputEvent, window, cx| changed(d, event, window, cx)),
            cx.subscribe_in(&number, window, move |d, _, event: &InputEvent, window, cx| changed(d, event, window, cx)),
            cx.subscribe(&notes, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&released, |_, _, _: &DatePickerEvent, cx| cx.notify()),
        ];
        Self {
            item,
            build,
            version: None,
            name,
            number,
            notes,
            released,
            chosen: Vec::new(),
            failure: None,
            _loading: Self::load(item, build, window, cx),
            saving: None,
            body: cx.focus_handle(),
            details: false,
            _subscriptions,
        }
    }

    fn load(item: CollectionId, build: BuildId, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        store::run_in(
            window,
            cx,
            move |b| {
                b.versions(item)?
                    .into_iter()
                    .find(|v| v.build == build)
                    .ok_or_else(|| udm_api::Error::new(udm_api::ErrorKind::NotFound, "this version is no longer known"))
            },
            |dialog: &mut Self, result, window, cx| match result {
                Ok(version) => dialog.show(version, window, cx),
                Err(failure) => {
                    dialog.failure = Some(failure);
                    cx.notify();
                }
            },
        )
    }

    fn show(&mut self, version: VersionInfo, window: &mut Window, cx: &mut Context<Self>) {
        let text = |claim: &Option<Resolved<String>>| claim.as_ref().map(|c| c.value.clone()).unwrap_or_default();
        let (name, number, notes) = (text(&version.custom_name), text(&version.number), text(&version.notes));
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.number.update(cx, |input, cx| input.set_value(number, window, cx));
        self.notes.update(cx, |input, cx| input.set_value(notes, window, cx));
        if let Some(released) = &version.dates.released {
            let date = date_text(released.value);
            self.released.update(cx, |picker, cx| picker.set_date(date, window, cx));
        }
        self.chosen = vec![None; version.conflicts.len()];
        self.version = Some(Arc::new(version));
        if self.body.is_focused(window) {
            self.name.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// Only what the user changed or confirmed.
    fn edit(&self, cx: &App) -> Option<VersionEdit> {
        let version = self.version.as_ref()?;
        let changed = |state: &Entity<InputState>, before: &Option<Resolved<String>>| {
            let now = state.read(cx).value().trim().to_string();
            (now != before.as_ref().map_or("", |c| c.value.as_str())).then_some(now)
        };
        let notes = self.notes.read(cx).value().trim().to_string();
        let mut edit = VersionEdit {
            name: changed(&self.name, &version.custom_name),
            number: changed(&self.number, &version.number),
            notes: (notes != version.notes.as_ref().map_or("", |c| c.value.as_str())).then_some(notes),
            release_date: picked(self.released.read(cx).date())
                .filter(|date| version.dates.released.as_ref().is_none_or(|r| r.value != *date)),
        };
        // Choosing the value already shown settles the disagreement too.
        for (conflict, chosen) in version.conflicts.iter().zip(&self.chosen) {
            if chosen.is_none() {
                continue;
            }
            match conflict.field {
                Field::Name => edit.name = Some(self.name.read(cx).value().trim().to_string()),
                Field::Number => edit.number = Some(self.number.read(cx).value().trim().to_string()),
                Field::Notes => edit.notes = Some(self.notes.read(cx).value().trim().to_string()),
                Field::ReleaseDate => edit.release_date = picked(self.released.read(cx).date()),
            }
        }
        (edit != VersionEdit::default()).then_some(edit)
    }

    fn choose(&mut self, conflict: usize, option: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fact) = self
            .version
            .as_ref()
            .and_then(|v| v.conflicts.get(conflict))
            .and_then(|c| c.options.get(option))
            .map(|o| o.value.clone())
        else {
            return;
        };
        if let Some(chosen) = self.chosen.get_mut(conflict) {
            *chosen = Some(option);
        }
        match fact {
            VersionFact::Name(text) => self.name.update(cx, |s, cx| s.set_value(text, window, cx)),
            VersionFact::Number(text) => self.number.update(cx, |s, cx| s.set_value(text, window, cx)),
            VersionFact::Notes(text) => self.notes.update(cx, |s, cx| s.set_value(text, window, cx)),
            VersionFact::ReleaseDate(date) => {
                let date = date_text(date);
                self.released.update(cx, |picker, cx| picker.set_date(date, window, cx));
            }
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        let Some(edit) = self.edit(cx) else { return };
        let (item, build) = (self.item, self.build);
        self.failure = None;
        self.saving = Some(store::run_in(
            window,
            cx,
            move |b| b.edit_version(item, build, edit),
            |dialog, result, window, cx| match result {
                Ok(()) => {
                    window.close_dialog(cx);
                    crate::nav::report("Version information saved", window, cx);
                }
                Err(mut failure) => {
                    // A publisher's value that stays in use, or text that cannot
                    // be kept.
                    if failure.kind == ErrorKind::NotPossible {
                        failure.title = "Not everything was changed".into();
                    }
                    dialog.saving = None;
                    dialog.failure = Some(failure);
                    cx.notify();
                }
            },
        ));
        cx.notify();
    }

    /// The picker on the same surface as the text fields; its own is lighter.
    fn date_field(&self, window: &Window, cx: &App) -> Div {
        let t = tokens(cx);
        let has_focus = self.released.focus_handle(cx).contains_focused(window, cx);
        div()
            .rounded(dp(6.0))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface)
            .when(has_focus, |field| field.border_color(t.accent).focus_ring_style(window, cx))
            .child(
                DatePicker::new(&self.released)
                    .appearance(false)
                    .placeholder("Not known")
                    .accessibility_label("Release date"),
            )
    }

    fn details(&self, version: &VersionInfo, cx: &mut Context<Self>) -> Option<Div> {
        let lines: Vec<String> = [
            known("Name", version.custom_name.as_ref()),
            known("Version number", version.number.as_ref()),
            known("Release date", version.dates.released.as_ref()),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!lines.is_empty()).then(|| {
            let toggle = Disclosure::new("information-details", "Details", self.details).on_toggle(cx.listener(
                |dialog, _, _, cx| {
                    dialog.details = !dialog.details;
                    cx.notify();
                },
            ));
            let open = self.details.then(|| div().pl(dp(20.0)).children(lines.into_iter().map(|line| muted(line, cx))));
            div().flex().flex_col().child(toggle).children(open)
        })
    }

    fn conflicts(&self, version: &VersionInfo, cx: &mut Context<Self>) -> Vec<AnyElement> {
        version
            .conflicts
            .iter()
            .enumerate()
            .map(|(at, conflict)| {
                let what = match conflict.field {
                    Field::Number => "version number",
                    Field::Name => "name",
                    Field::ReleaseDate => "release date",
                    Field::Notes => "notes",
                };
                let group = RadioGroup::new(("conflict", at))
                    .gap(dp(0.0))
                    .selected_index(self.chosen.get(at).copied().flatten())
                    .on_change(cx.listener(move |dialog, option: &usize, window, cx| {
                        dialog.choose(at, *option, window, cx);
                    }))
                    .children(conflict.options.iter().enumerate().map(|(option, claim)| {
                        let words = claim_words(claim);
                        Radio::new(("claim", at * 100 + option)).label(words).min_h(dp(32.0)).items_center()
                    }));
                div()
                    .flex()
                    .flex_col()
                    .gap(dp(4.0))
                    .child(div().text_section_title().child(format!("Which {what} is right?")))
                    .child(group)
                    .into_any_element()
            })
            .collect()
    }
}

impl DialogView for VersionInfoDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Edit version".into()
    }

    fn holds_work(&self, cx: &App) -> bool {
        self.saving.is_some() || self.edit(cx).is_some()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.edit(cx).is_some() && self.saving.is_none();
        let save = Button::new("save-information")
            .primary()
            .caption("Save")
            .loading(self.saving.is_some())
            .main_off(!ready, &tokens(cx))
            .on_click(cx.listener(|dialog, _, window, cx| dialog.save(window, cx)));
        dialog_footer(None, [close_button("Cancel"), save])
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.body.clone())
    }
}

impl Render for VersionInfoDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = dialog_body().track_focus(&self.body);
        let Some(version) = self.version.clone() else {
            // An empty form would look as if nothing were known.
            return match self.failure.clone() {
                Some(failure) => {
                    let dialog = cx.weak_entity();
                    body.child(ErrorNotice::new("information-error", failure).on_retry(move |window, cx| {
                        let _ = dialog.update(cx, |dialog, cx| {
                            dialog.failure = None;
                            dialog._loading = Self::load(dialog.item, dialog.build, window, cx);
                            cx.notify();
                        });
                    }))
                }
                None => body.child(SkeletonRows::new(4)),
            };
        };
        body.children(self.conflicts(&version, cx))
            .child(FormField::new("Name").child(text_input(&self.name, "Name")))
            .child(FormField::new("Version number").child(text_input(&self.number, "Version number")))
            .child(FormField::new("Release date").child(self.date_field(window, cx)))
            .child(FormField::new("Notes").child(text_area(&self.notes, "Notes")))
            .children(self.details(&version, cx))
            .children(self.failure.clone().map(|failure| ErrorNotice::new("information-error", failure)))
    }
}
