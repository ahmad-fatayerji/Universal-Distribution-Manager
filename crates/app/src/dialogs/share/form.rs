//! What is about to be shared and with whom, filled in from the engine's
//! suggestion, and the request made of it.

use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePickerEvent, DatePickerState};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use udm_api::{Audience, CalendarDate, Channel, Confidence, SharePreview, ShareRequest, VersionEdit};
use udm_core::version::Resolved;

/// Which release date goes out with the version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateChoice {
    /// Nobody says when it was released.
    Unknown,
    /// The date that was found. For a mere estimate, the person confirmed it.
    Suggested,
    /// The person picked a day.
    Other,
}

pub struct Form {
    pub preview: SharePreview,
    /// Whom to add to those who have access. One per `preview.audiences`;
    /// those who have it already are never ticked, and never taken away.
    pub chosen: Vec<bool>,
    pub consent: bool,
    pub follows: bool,
    pub date: DateChoice,
    pub picked: Option<CalendarDate>,
    pub picker: Entity<DatePickerState>,
    /// Whether name, number and notes are shown.
    pub details: bool,
    pub name: Entity<InputState>,
    pub number: Entity<InputState>,
    pub notes: Entity<TextareaState>,
    pub _subscriptions: Vec<Subscription>,
}

/// What was typed and chosen, kept while the person looks at the files.
pub struct Draft {
    chosen: Vec<Audience>,
    consent: bool,
    follows: bool,
    date: DateChoice,
    picked: Option<CalendarDate>,
    details: bool,
    name: String,
    number: String,
    notes: String,
}

/// An estimate is only a guess until somebody confirms it.
pub fn is_estimate(preview: &SharePreview) -> bool {
    preview.suggested_date.as_ref().is_some_and(|date| date.confidence < Confidence::Detected)
}

fn text_of(field: &Option<Resolved<String>>) -> &str {
    field.as_ref().map_or("", |resolved| resolved.value.as_str())
}

impl Form {
    /// `find` gives the form back from the view that keeps it.
    pub fn new<V: 'static>(
        preview: SharePreview,
        find: fn(&mut V) -> Option<&mut Form>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let mut field = |value: &Option<Resolved<String>>, cx: &mut Context<V>| {
            let value = text_of(value).to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional").default_value(value))
        };
        let name = field(&preview.version.custom_name, cx);
        let number = field(&preview.version.number, cx);
        let notes = text_of(&preview.version.notes).to_string();
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(2, 4).placeholder("What changed? Optional").default_value(notes)
        });
        let picker = cx.new(|cx| DatePickerState::new(window, cx).date_format("%B %-d, %Y"));
        if let Some(suggested) = &preview.suggested_date {
            let date = Date::Single(suggested.value.iso().parse().ok());
            picker.update(cx, |picker, cx| picker.set_date(date, window, cx));
        }
        let _subscriptions = vec![cx.subscribe(&picker, move |view, _, event: &DatePickerEvent, cx| {
            let DatePickerEvent::Change(value) = event;
            if let Some(form) = find(view) {
                form.picked = value.format("%Y-%m-%d").and_then(|text| CalendarDate::parse_iso(&text));
                cx.notify();
            }
        })];
        let date = match &preview.suggested_date {
            Some(_) if !is_estimate(&preview) => DateChoice::Suggested,
            _ => DateChoice::Unknown,
        };
        Self {
            chosen: vec![false; preview.audiences.len()],
            consent: preview.uploads_allowed,
            follows: false,
            date,
            picked: preview.suggested_date.as_ref().map(|date| date.value),
            picker,
            // A version that nobody named needs a name most.
            details: preview.version.title.is_none(),
            name,
            number,
            notes,
            _subscriptions,
            preview,
        }
    }

    pub fn has_access(&self, audience: &Audience) -> bool {
        self.preview.shared_with.contains(audience)
    }

    /// Everyone this version is shared with: those who have access already and
    /// those who are added. Sharing never takes anyone away.
    pub fn audiences(&self) -> Vec<Audience> {
        let all = self.preview.audiences.iter().zip(&self.chosen);
        let wanted = all.filter(|(audience, chosen)| **chosen || self.has_access(audience));
        wanted.map(|(audience, _)| audience.clone()).collect()
    }

    pub fn draft(&self, cx: &App) -> Draft {
        let chosen = self.preview.audiences.iter().zip(&self.chosen).filter(|(_, chosen)| **chosen);
        Draft {
            chosen: chosen.map(|(audience, _)| audience.clone()).collect(),
            consent: self.consent,
            follows: self.follows,
            date: self.date,
            picked: self.picked,
            details: self.details,
            name: self.name.read(cx).value().to_string(),
            number: self.number.read(cx).value().to_string(),
            notes: self.notes.read(cx).value().to_string(),
        }
    }

    pub fn restore(&mut self, draft: Draft, window: &mut Window, cx: &mut App) {
        self.chosen = self.preview.audiences.iter().map(|audience| draft.chosen.contains(audience)).collect();
        self.consent = draft.consent || self.preview.uploads_allowed;
        self.follows = draft.follows;
        self.date = draft.date;
        self.picked = draft.picked;
        self.details = draft.details;
        if let Some(picked) = draft.picked {
            let date = Date::Single(picked.iso().parse().ok());
            self.picker.update(cx, |picker, cx| picker.set_date(date, window, cx));
        }
        self.name.update(cx, |name, cx| name.set_value(draft.name, window, cx));
        self.number.update(cx, |number, cx| number.set_value(draft.number, window, cx));
        self.notes.update(cx, |notes, cx| notes.set_value(draft.notes, window, cx));
    }

    /// Why *Share version* cannot be pressed yet, if it cannot.
    pub fn missing(&self) -> Option<&'static str> {
        if self.preview.audiences.is_empty() {
            Some("There is nobody to share with yet")
        } else if self.audiences().is_empty() {
            Some("Choose at least one friend or group")
        } else if !self.consent {
            Some("Allow downloads from this PC to share")
        } else if self.date == DateChoice::Other && self.picked.is_none() {
            Some("Choose the release date, or leave it unknown")
        } else {
            None
        }
    }

    /// The date to record, if it is not recorded already.
    fn release_date(&self) -> Option<CalendarDate> {
        let recorded = self.preview.version.dates.released.as_ref();
        let certain = recorded.filter(|date| date.confidence >= Confidence::Detected).map(|date| date.value);
        match self.date {
            DateChoice::Unknown => None,
            DateChoice::Suggested => self.preview.suggested_date.as_ref().map(|date| date.value),
            DateChoice::Other => self.picked,
        }
        .filter(|date| Some(*date) != certain)
    }

    /// Only what was changed, so that nothing is claimed that nobody said.
    pub fn request(&self, cx: &App) -> ShareRequest {
        let changed = |now: SharedString, before: &Option<Resolved<String>>| {
            (now.trim() != text_of(before)).then(|| now.trim().to_string())
        };
        let version = &self.preview.version;
        let predecessor = self.preview.suggested_predecessor.as_ref().filter(|_| self.follows);
        ShareRequest {
            item: self.preview.item,
            audience: self.audiences(),
            version: VersionEdit {
                number: changed(self.number.read(cx).value(), &version.number),
                name: changed(self.name.read(cx).value(), &version.custom_name),
                release_date: self.release_date(),
                notes: changed(self.notes.read(cx).value(), &version.notes),
            },
            follows: predecessor.map(|before| before.build).into_iter().collect(),
            channel: version.channel.unwrap_or(Channel::Stable),
            allow_uploads: self.consent,
        }
    }
}
