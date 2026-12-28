use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

type Dropped = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// Where a folder or file can be dropped, with the buttons that choose one
/// without dragging.
#[derive(IntoElement)]
pub struct DropZone {
    id: ElementId,
    prompt: SharedString,
    height: f32,
    actions: Vec<AnyElement>,
    on_drop: Dropped,
}

impl DropZone {
    pub fn new(
        id: impl Into<ElementId>,
        prompt: impl Into<SharedString>,
        on_drop: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), prompt: prompt.into(), height: 128., actions: Vec::new(), on_drop: Rc::new(on_drop) }
    }

    /// At least that high, in design pixels.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// A button, or a button that opens a menu.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for DropZone {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let on_drop = self.on_drop;
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(self.prompt.clone())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(dp(12.))
            .min_h(dp(self.height))
            .p(dp(16.))
            .rounded(px(8.))
            .border_1()
            .border_dashed()
            .border_color(t.border_strong)
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(t.accent).bg(t.accent_soft))
            .on_drop(move |paths: &ExternalPaths, window, cx| {
                // Not also a drop on the window.
                cx.stop_propagation();
                on_drop(paths.paths().to_vec(), window, cx);
            })
            .child(div().text_support().text_color(t.fg_muted).child(self.prompt))
            .child(div().flex().flex_wrap().justify_center().gap(dp(8.)).children(self.actions))
            .test_support()
    }
}
