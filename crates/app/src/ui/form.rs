use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::Radio;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

/// The line below a field that is being typed in. Drawn as a shadow, so that it
/// follows the corners.
fn typing(field: bool, cx: &App) -> Vec<BoxShadow> {
    let line = BoxShadow {
        color: tokens(cx).accent,
        offset: point(px(0.0), px(-2.0)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: true,
    };
    field.then_some(line).into_iter().collect()
}

/// A text field. `name` is what assistive technology calls it; usually the label
/// of its [`FormField`].
pub fn text_input(state: &Entity<InputState>, name: impl Into<SharedString>) -> TextField {
    TextField { state: state.clone(), name: name.into() }
}

#[derive(IntoElement)]
pub struct TextField {
    state: Entity<InputState>,
    name: SharedString,
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let focused = self.state.focus_handle(cx).is_focused(window);
        Input::new(&self.state)
            .aria_label(self.name)
            .focus_bordered(false)
            // The library's own `h` is only for several lines.
            .min_h(dp(40.0))
            .px(dp(14.0))
            .rounded(px(10.0))
            .text_size(dp(15.0))
            .bg(t.button)
            .border_color(t.border_strong)
            .shadow(typing(focused, cx))
    }
}

/// A field for several lines, as high as its state says.
#[derive(IntoElement)]
pub struct TextArea {
    state: Entity<TextareaState>,
    name: SharedString,
}

pub fn text_area(state: &Entity<TextareaState>, name: impl Into<SharedString>) -> TextArea {
    TextArea { state: state.clone(), name: name.into() }
}

impl RenderOnce for TextArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let focused = self.state.focus_handle(cx).is_focused(window);
        Textarea::new(&self.state)
            .aria_label(self.name)
            // The library's own border would bring its focus ring along.
            .bordered(false)
            .border_1()
            .rounded(px(10.0))
            // With what the library leaves inside, the text stands as in a text field.
            .px(dp(4.0))
            .text_size(dp(15.0))
            .bg(t.button)
            .border_color(t.border_strong)
            .shadow(typing(focused, cx))
    }
}

/// A date, chosen from a calendar, in the shape of the text fields. `clear` lets
/// it be taken away again.
pub fn date_field(state: &Entity<DatePickerState>, name: &'static str, clear: bool, window: &Window, cx: &App) -> Div {
    let t = tokens(cx);
    let focused = state.focus_handle(cx).contains_focused(window, cx);
    div()
        .flex()
        .items_center()
        .h(dp(40.0))
        // With what the library leaves inside, the text stands as in a text field.
        .px(dp(4.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(t.border_strong)
        .bg(t.button)
        .shadow(typing(focused, cx))
        .child(
            DatePicker::new(state)
                .appearance(false)
                .placeholder("Not known")
                .cleanable(clear)
                .accessibility_label(name),
        )
}

/// One of several answers, in a [`gpui_kit::component::radio::RadioGroup`] without
/// a gap of its own.
pub fn answer_option(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Radio {
    let words: SharedString = words.into();
    Radio::new(id).label(words).text_size(dp(15.0)).min_h(dp(34.0)).items_center()
}

/// A labelled control with help below it, or the error that replaces the help.
#[derive(IntoElement)]
pub struct FormField {
    label: SharedString,
    help: Option<SharedString>,
    error: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl FormField {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), help: None, error: None, children: Vec::new() }
    }

    pub fn help(mut self, help: impl Into<SharedString>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
        self
    }
}

impl ParentElement for FormField {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for FormField {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .flex_col()
            .gap(dp(8.0))
            .child(div().text_body().font_weight(FontWeight::SEMIBOLD).child(self.label))
            .children(self.children)
            .map(|field| match (self.error, self.help) {
                (Some(error), _) => field.child(
                    div()
                        .id("field-error")
                        .role(Role::Alert)
                        .aria_label(error.clone())
                        .flex()
                        .items_center()
                        .gap(dp(4.0))
                        .text_support()
                        .text_color(t.danger)
                        .child(Icon::new(Icons::CircleAlert).size(dp(14.0)).text_color(t.danger))
                        .child(error)
                        .test_support(),
                ),
                (None, Some(help)) => field.child(div().text_support().text_color(t.fg_muted).child(help)),
                (None, None) => field,
            })
    }
}
