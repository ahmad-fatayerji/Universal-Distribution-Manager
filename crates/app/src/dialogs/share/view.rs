//! How the share form looks: with whom, what the version is called and when it
//! was released. Only files that look private and the consent that is asked once
//! come between; the rest waits in *Details*.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::DatePicker;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Audience, Channel, FileScope, SharePreview, format};

use super::ShareDialog;
use super::form::Form;
use crate::nav::{self, Dialog};
use crate::panels::people::sharing_is_off;
use crate::panels::people::{audience_name, words};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, Disclosure, FormField, Notice, date_words, dialog_part, hint, link, text_area, text_input,
};

/// More friends and groups than this scroll in a list of their own.
const PEOPLE_SHOWN: usize = 10;
/// How many private-looking files are named.
const PRIVATE_SHOWN: usize = 3;
const UPLOADS: &str = "Uploading uses your connection while this app is open.";

/// `1,204 files, 48 GB. 63 files are left out, and 1 link or special file cannot be shared.`
fn contents(scope: &FileScope) -> String {
    let mut text =
        format!("{}, {}.", format::plural(scope.tracked_files, "file", "files"), format::bytes(scope.tracked_bytes));
    let left = (scope.excluded_files > 0).then(|| {
        let are = if scope.excluded_files == 1 { "is" } else { "are" };
        format!("{} {are} left out", format::plural(scope.excluded_files, "file", "files"))
    });
    let unsupported = scope.unsupported.len() as u64;
    let special = (unsupported > 0).then(|| {
        format!("{} cannot be shared", format::plural(unsupported, "link or special file", "links or special files"))
    });
    let rest: Vec<String> = left.into_iter().chain(special).collect();
    if !rest.is_empty() {
        text.push_str(&format!(" {}.", rest.join(", and ")));
    }
    text
}

/// ` Since you last shared it: 312 changed files, 1.9 GB.`
fn changes(preview: &SharePreview) -> String {
    let changed = preview.changed_files.zip(preview.changed_bytes).map(|(files, bytes)| {
        let files = format::plural(files, "changed file", "changed files");
        format!(" Since you last shared it: {files}, {}.", format::bytes(bytes))
    });
    changed.unwrap_or_default()
}

impl ShareDialog {
    pub(super) fn editing(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .children(private_files(form, &self.review, cx))
            .child(self.people(form, cx))
            .child(
                div()
                    .flex()
                    .gap(dp(16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(FormField::new("Version name").child(text_input(&form.name, "Version name"))),
                    )
                    .child(div().flex_1().min_w_0().child(self.date(form, cx))),
            )
            .child(self.details(form, cx))
    }

    fn people(&self, form: &Form, cx: &mut Context<Self>) -> Stateful<Div> {
        let has: Vec<&Audience> = form.preview.shared_with.iter().collect();
        if form.preview.audiences.is_empty() {
            return div().id("people").child(
                Notice::info("nobody", "No friends or groups yet")
                    .text("Invite someone first. No account is needed.")
                    .action(
                        Button::new("invite-first")
                            .caption("Invite a friend")
                            .on_click(|_, window, cx| nav::open_dialog(Dialog::Invite { group: None }, window, cx)),
                    ),
            );
        }
        let already = (!has.is_empty()).then(|| {
            let names = words::name_list(has.iter().map(|audience| audience_name(audience)));
            let text = format!("Already shared with {names}");
            hint(text.clone(), cx).id("has-access").role(Role::Label).aria_label(text).test_support()
        });
        let others = form.preview.audiences.iter().zip(&form.chosen).enumerate();
        let others: Vec<_> = others.filter(|(_, (audience, _))| !form.has_access(audience)).collect();
        let count = others.len();
        let boxes = others.into_iter().map(|(at, (audience, chosen))| {
            let (id, label) = match audience {
                Audience::Group { id, name } => (format!("group-{id}"), format!("{name} (group)")),
                Audience::Friend { id, name } => (format!("friend-{id}"), name.clone()),
            };
            div().w(dp(232.0)).child(
                Checkbox::new(SharedString::from(id)).label(label).checked(*chosen).py(dp(6.0)).on_change(
                    cx.listener(move |dialog, on: &bool, _, cx| dialog.edit(cx, |form| form.chosen[at] = *on)),
                ),
            )
        });
        let people = div().flex().flex_wrap().gap_x(dp(16.0)).children(boxes);
        let people = if count > PEOPLE_SHOWN {
            div().h(dp(172.0)).child(div().size_full().overflow_y_scrollbar().child(people))
        } else {
            people
        };
        let title = if has.is_empty() { "Share with" } else { "Also share with" };
        let section = dialog_part("people", title).gap(dp(4.0)).children(already).when(count > 0, |s| s.child(people));
        let off = sharing_is_off(cx).then_some("This turns sharing on.");
        // Asked once; after that the switch is only mentioned when it is off.
        if form.preview.uploads_allowed {
            return section.children(off.map(|off| hint(off, cx)));
        }
        let consent = [off, Some(UPLOADS)].into_iter().flatten().collect::<Vec<_>>().join(" ");
        section.child(
            Checkbox::new("consent")
                .label("Let them download from this PC")
                .checked(form.consent)
                .pt(dp(12.0))
                .on_change(cx.listener(|dialog, on: &bool, _, cx| {
                    dialog.edit(cx, |form| form.consent = *on);
                }))
                .child(hint(consent, cx)),
        )
    }

    /// Unknown is a good answer. A guess is only shared when somebody takes it over.
    fn date(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let picker = DatePicker::new(&form.picker)
            .accessibility_label("Release date")
            .placeholder("Unknown")
            .cleanable(form.recorded().is_none());
        let t = tokens(cx);
        let guess = form.guess().map(|date| {
            let take = link(
                "use-guess",
                "Use this date",
                &t,
                cx.listener(move |dialog, _, window, cx| {
                    if let Some(form) = &mut dialog.form {
                        form.release(Some(date), window, cx);
                        cx.notify();
                    }
                }),
            );
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(dp(8.0))
                .text_support()
                .child(hint(format!("Our guess: {date}."), cx))
                .child(take)
        });
        div().child(FormField::new("Release date").child(picker)).children(guess.map(|guess| guess.pt(dp(4.0))))
    }

    fn follows(&self, form: &Form, cx: &mut Context<Self>) -> Option<Checkbox> {
        let before = form.preview.suggested_predecessor.as_ref()?;
        let name = before.title.as_deref().unwrap_or("the version from before");
        let help = format!(
            "{}. It tells others which one is newer, so tick it only if you are sure.",
            date_words(&before.date)
        );
        Some(
            Checkbox::new("follows")
                .label(format!("This version follows {name}"))
                .checked(form.follows)
                .on_change(cx.listener(|dialog, on: &bool, _, cx| {
                    dialog.edit(cx, |form| form.follows = *on);
                }))
                .child(hint(help, cx)),
        )
    }

    /// Two answers where there are three channels: ready, or not yet.
    fn early(form: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        Checkbox::new("early-version")
            .label("Early version")
            .checked(form.channel != Channel::Stable)
            .on_change(cx.listener(|dialog, early: &bool, _, cx| {
                let channel = if *early { Channel::Development } else { Channel::Stable };
                dialog.edit(cx, |form| form.channel = channel);
            }))
            .child(hint("Not finished yet", cx))
    }

    /// What is rarely said or asked: the number, whether it is finished, notes, which version it follows,
    /// what exactly is in it and how access ends.
    fn details(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let open = form.details;
        let toggle = Disclosure::new("details", "Details", open)
            .on_toggle(cx.listener(|dialog, _, _, cx| dialog.edit(cx, |form| form.details = !form.details)));
        let body = div().flex().flex_col().gap(dp(12.0)).child(toggle);
        if !open {
            return body;
        }
        let access = (!form.preview.shared_with.is_empty())
            .then(|| hint("Everybody keeps their access. To end it, choose Stop sharing in People.", cx));
        let uploads = form.preview.uploads_allowed.then(|| hint(UPLOADS, cx));
        body.child(FormField::new("Version number").child(text_input(&form.number, "Version number")))
            .child(Self::early(form, cx))
            .child(FormField::new("Notes").child(text_area(&form.notes, "Notes")))
            .children(self.follows(form, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(dp(4.0))
                    .child(hint(contents(&form.preview.scope) + &changes(&form.preview), cx))
                    .children(access)
                    .children(uploads),
            )
    }
}

fn private_files(form: &Form, review: &FocusHandle, cx: &mut Context<ShareDialog>) -> Option<Notice> {
    let files = &form.preview.sensitive;
    if files.is_empty() {
        return None;
    }
    let shown = files.iter().take(PRIVATE_SHOWN).map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let more = files.len().saturating_sub(PRIVATE_SHOWN) as u64;
    let more = if more > 0 { format!(" and {}", format::plural(more, "other", "others")) } else { String::new() };
    let title = if files.len() == 1 {
        "1 file looks private".to_string()
    } else {
        format!("{} files look private", format::count(files.len() as u64))
    };
    Some(
        Notice::warning("private", title)
            .text(format!("{shown}{more}. They are shared too, unless you leave them out."))
            .action(
                Button::new("review-files")
                    .caption("Review files")
                    .track_focus(review)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.review_files(window, cx))),
            ),
    )
}

#[cfg(test)]
mod tests {
    use udm_api::FileScope;

    use super::contents;

    #[test]
    fn what_is_left_out_is_said_only_when_there_is_something() {
        let scope = |excluded_files, special: usize| FileScope {
            tracked_files: 1204,
            tracked_bytes: 48 << 30,
            patterns: Vec::new(),
            excluded_examples: Vec::new(),
            excluded_files,
            unsupported: vec![("a.lnk".into(), "Links are not followed".into()); special],
        };
        assert_eq!(contents(&scope(0, 0)), "1,204 files, 48 GB.");
        assert_eq!(contents(&scope(1, 0)), "1,204 files, 48 GB. 1 file is left out.");
        assert_eq!(
            contents(&scope(63, 2)),
            "1,204 files, 48 GB. 63 files are left out, and 2 links or special files cannot be shared."
        );
    }
}
