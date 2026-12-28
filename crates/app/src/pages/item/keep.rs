//! *Keep previous versions* in the menu of a folder.

use std::mem::discriminant;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, RetentionPolicy};

use super::files_here;
use crate::pages::retention::{RETENTION, may_keep_fewer, retention_words};
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ConfirmSpec, confirm};

/// What is kept of the earlier versions now.
#[derive(Clone, Copy)]
pub(super) struct Kept {
    policy: RetentionPolicy,
    /// Files of earlier versions are here that keeping fewer could cost.
    at_stake: bool,
}

impl Kept {
    pub fn of(data: &ItemDetail) -> Self {
        let at_stake = data.versions.iter().any(|v| !v.is_current && !v.pinned && files_here(v));
        Self { policy: data.retention, at_stake }
    }
}

pub(super) fn menu(mut menu: PopupMenu, id: CollectionId, kept: Kept) -> PopupMenu {
    for (policy, name, meaning) in RETENTION {
        // The one in use, whatever its number.
        let in_use = discriminant(&policy) == discriminant(&kept.policy);
        let name = if in_use { retention_words(kept.policy).0 } else { name.to_string() };
        let label = name.clone();
        let entry = PopupMenuItem::element({
            let name = name.clone();
            move |_, cx| {
                div()
                    .py(dp(6.0))
                    .child(div().text_body().child(name.clone()))
                    .child(div().text_support().text_color(tokens(cx).fg_muted).child(meaning))
            }
        });
        menu = menu.item(entry.accessibility_label(label).checked(in_use).on_click(move |_, window, cx| {
            if in_use {
                return;
            }
            let save = move |window: &mut Window, cx: &mut App| {
                perform(window, cx, Some("Saved"), move |b| b.set_retention(id, policy));
            };
            // What is no longer kept may be gone for good.
            if kept.at_stake && may_keep_fewer(kept.policy, policy) {
                let spec = ConfirmSpec {
                    title: "Keep fewer versions?".into(),
                    message: format!(
                        "You chose \u{201c}{name}\u{201d}. Nothing is removed now. What it no longer keeps goes with the \
                         next update of this folder, or when you free up space, and you may not be able to get it back."
                    )
                    .into(),
                    action: "Keep fewer".into(),
                    destructive: true,
                };
                confirm(spec, window, cx, save);
            } else {
                save(window, cx);
            }
        }));
    }
    menu
}
