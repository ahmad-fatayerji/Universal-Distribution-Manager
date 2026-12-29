//! *Keep previous versions* in the menu of a folder.

use std::mem::discriminant;

use gpui_kit::{App, Window};
use udm_api::{CollectionId, ItemDetail, RetentionPolicy};

use super::files_here;
use crate::pages::retention::{RETENTION, may_keep_fewer, retention_words};
use crate::store::perform;
use crate::ui::menu::{MenuItem, MenuRow};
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

pub(super) fn choices(id: CollectionId, kept: Kept) -> Vec<MenuItem> {
    let choice = |(policy, name, meaning): &(RetentionPolicy, &'static str, &'static str)| {
        let policy = *policy;
        // The one in use, whatever its number.
        let in_use = discriminant(&policy) == discriminant(&kept.policy);
        let name = if in_use { retention_words(kept.policy).0 } else { name.to_string() };
        let choose = {
            let name = name.clone();
            move |window: &mut Window, cx: &mut App| {
                if !in_use {
                    keep(id, kept, policy, &name, window, cx);
                }
            }
        };
        MenuRow::new(name, choose).second(*meaning).chosen(in_use).into()
    };
    RETENTION.iter().map(choice).collect()
}

fn keep(id: CollectionId, kept: Kept, policy: RetentionPolicy, name: &str, window: &mut Window, cx: &mut App) {
    let save = move |window: &mut Window, cx: &mut App| {
        perform(window, cx, Some("Saved"), move |b| b.set_retention(id, policy));
    };
    if !kept.at_stake || !may_keep_fewer(kept.policy, policy) {
        return save(window, cx);
    }
    // What is no longer kept may be gone for good.
    let spec = ConfirmSpec {
        title: "Keep fewer versions?".into(),
        message: format!(
            "You chose \u{201c}{name}\u{201d}. Nothing is removed now. What it no longer keeps goes with the next \
             update of this folder, or when you free up space, and you may not be able to get it back."
        )
        .into(),
        action: "Keep fewer".into(),
        destructive: true,
    };
    confirm(spec, window, cx, save);
}
