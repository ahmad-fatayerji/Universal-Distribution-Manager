//! What is about to be shared and with whom, filled in from the engine's
//! suggestion, and the request made of it.

use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePickerEvent, DatePickerState};
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use udm_api::{Audience, CalendarDate, Channel, Confidence, SharePreview, ShareRequest, VersionEdit};
use udm_core::version::Resolved;

pub struct Form {
    pub preview: SharePreview,
    /// Whom to add to those who have access. One per `preview.audiences`;
    /// those who have it already are never ticked, and never taken away.
    pub chosen: Vec<bool>,
    pub consent: bool,
    pub follows: bool,
    /// The release date that goes out with the version, as the picker shows it.
    /// `None` while nobody says when it was released.
    pub released: Option<CalendarDate>,
    pub picker: Entity<DatePickerState>,
    pub channel: Channel,
    /// Whether what is rarely needed is shown.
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
    released: Option<CalendarDate>,
    channel: Channel,
    details: bool,
    name: String,
    number: String,
    notes: String,
}

/// The date to fill in. An estimate is only a guess until somebody confirms it,
/// so it is offered beside the field and not in it.
fn certain(date: Option<&Resolved<CalendarDate>>) -> Option<CalendarDate> {
    date.filter(|date| date.confidence >= Confidence::Detected).map(|date| date.value)
}

fn shown_in_picker(date: Option<CalendarDate>) -> Date {
    Date::Single(date.and_then(|date| date.iso().parse().ok()))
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
        let mut field = |value: &Option<Resolved<String>>, placeholder: SharedString, cx: &mut Context<V>| {
            let value = text_of(value).to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        // Without a name of its own it goes by this.
        let otherwise = preview.version.label().title().to_string().into();
        let name = field(&preview.version.custom_name, otherwise, cx);
        let number = field(&preview.version.number, "Optional".into(), cx);
        let notes = text_of(&preview.version.notes).to_string();
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(2, 4).placeholder("What changed? Optional").default_value(notes)
        });
        let released = certain(preview.suggested_date.as_ref());
        let picker = cx.new(|cx| DatePickerState::new(window, cx).date_format("%B %-d, %Y"));
        picker.update(cx, |picker, cx| picker.set_date(shown_in_picker(released), window, cx));
        let _subscriptions = vec![cx.subscribe_in(&picker, window, move |view, picker, event, window, cx| {
            let DatePickerEvent::Change(value) = event;
            let Some(form) = find(view) else { return };
            form.released = value.format("%Y-%m-%d").and_then(|text| CalendarDate::parse_iso(&text));
            // Sharing cannot take back a date that is recorded, so the field does
            // not look as if it did; the Delete key empties it.
            if form.released.is_none() && form.recorded().is_some() {
                form.released = form.recorded();
                let shown = shown_in_picker(form.released);
                picker.update(cx, |picker, cx| picker.set_date(shown, window, cx));
            }
            cx.notify();
        })];
        Self {
            chosen: vec![false; preview.audiences.len()],
            consent: preview.uploads_allowed,
            follows: false,
            released,
            picker,
            channel: preview.version.channel.unwrap_or(Channel::Stable),
            details: false,
            name,
            number,
            notes,
            _subscriptions,
            preview,
        }
    }

    /// Ticks those named, as chosen on the page that opened the dialog.
    pub fn choose(&mut self, with: &[Audience]) {
        for (audience, chosen) in self.preview.audiences.iter().zip(&mut self.chosen) {
            *chosen |= with.contains(audience);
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
            released: self.released,
            channel: self.channel,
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
        self.channel = draft.channel;
        self.details = draft.details;
        self.release(draft.released, window, cx);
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
        } else {
            None
        }
    }

    pub fn release(&mut self, date: Option<CalendarDate>, window: &mut Window, cx: &mut App) {
        self.released = date;
        self.picker.update(cx, |picker, cx| picker.set_date(shown_in_picker(date), window, cx));
    }

    /// The date that this PC has on record.
    pub fn recorded(&self) -> Option<CalendarDate> {
        certain(self.preview.version.dates.released.as_ref())
    }

    /// The day the files suggest, as long as nobody has said when it was.
    pub fn guess(&self) -> Option<CalendarDate> {
        let guess = self.preview.suggested_date.as_ref().filter(|date| date.confidence < Confidence::Detected)?;
        self.released.is_none().then_some(guess.value)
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
                release_date: self.released.filter(|date| Some(*date) != self.recorded()),
                notes: changed(self.notes.read(cx).value(), &version.notes),
            },
            follows: predecessor.map(|before| before.build).into_iter().collect(),
            channel: self.channel,
            allow_uploads: self.consent,
        }
    }
}
