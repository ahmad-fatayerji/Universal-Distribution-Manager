use std::path::PathBuf;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

/// A text field on the colour of its surroundings. `name` is what assistive
/// technology calls it; usually the label of its [`FormField`].
pub fn text_input(state: &Entity<InputState>, name: impl Into<SharedString>, cx: &App) -> Input {
    Input::new(state).aria_label(name).bg(tokens(cx).surface)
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
            .gap(dp(4.0))
            .child(div().text_body().font_weight(FontWeight::MEDIUM).child(self.label))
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
                (None, Some(help)) => field.child(div().text_support().text_color(t.secondary).child(help)),
                (None, None) => field,
            })
    }
}

/// What the browse button of a [`PathField`] asks for.
#[derive(Debug, Clone)]
pub enum PathKind {
    Folder,
    /// Filter name and extensions, e.g. `("Patch", &["udmpatch"])`.
    OpenFile(&'static str, &'static [&'static str]),
    SaveFile(&'static str, &'static [&'static str], String),
}

/// The text in the field changed, by typing or by browsing.
pub struct PathChanged;

/// A path that can be typed, dropped, or picked with the system's file dialog.
pub struct PathField {
    input: Entity<InputState>,
    kind: PathKind,
    name: SharedString,
    _subscription: Subscription,
    _picking: Option<Task<()>>,
}

impl EventEmitter<PathChanged> for PathField {}

impl PathField {
    /// `name` is what assistive technology calls the field.
    pub fn new(kind: PathKind, name: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = match kind {
            PathKind::Folder => "Choose a folder",
            PathKind::OpenFile(..) => "Choose a file",
            PathKind::SaveFile(..) => "Choose where to save",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let _subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(PathChanged);
                cx.notify();
            }
        });
        Self { input, kind, name: name.into(), _subscription, _picking: None }
    }

    /// `None` while the field is empty.
    pub fn path(&self, cx: &App) -> Option<PathBuf> {
        let value = self.input.read(cx).value();
        let value = value.trim().trim_matches('"');
        (!value.is_empty()).then(|| PathBuf::from(value))
    }

    pub fn set_path(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = path.display().to_string();
        self.input.update(cx, |input, cx| input.set_value(text, window, cx));
        cx.emit(PathChanged);
        cx.notify();
    }

    /// The file name offered when browsing for a place to save.
    pub fn suggest_name(&mut self, name: String) {
        if let PathKind::SaveFile(_, _, suggested) = &mut self.kind {
            *suggested = name;
        }
    }

    /// For [`crate::dialogs::DialogView::initial_focus`].
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }

    fn drop_paths(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(path) = paths.paths().first() {
            self.set_path(path, window, cx);
        }
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.kind.clone();
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(window);
        // Starts where the current path points; the system ignores a folder that is gone.
        if let Some(folder) = self.path(cx).as_deref().and_then(std::path::Path::parent) {
            dialog = dialog.set_directory(folder);
        }
        self._picking = Some(cx.spawn_in(window, async move |field, cx| {
            let picked = match kind {
                PathKind::Folder => dialog.pick_folder().await,
                PathKind::OpenFile(name, extensions) => dialog.add_filter(name, extensions).pick_file().await,
                PathKind::SaveFile(name, extensions, suggested) => {
                    dialog.add_filter(name, extensions).set_file_name(suggested).save_file().await
                }
            };
            if let Some(picked) = picked {
                let _ = field.update_in(cx, |field, window, cx| field.set_path(picked.path(), window, cx));
            }
        }));
    }
}

impl Render for PathField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = tokens(cx).link;
        div()
            .id("path-field")
            .flex()
            .gap(dp(8.0))
            .rounded(dp(6.0))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(accent.opacity(0.2)))
            .on_drop(cx.listener(|field, paths: &ExternalPaths, window, cx| field.drop_paths(paths, window, cx)))
            .child(div().flex_1().min_w_0().child(text_input(&self.input, self.name.clone(), cx)))
            .child(
                Button::new("browse")
                    .label("Browse…")
                    .on_click(cx.listener(|field, _, window, cx| field.browse(window, cx))),
            )
    }
}
