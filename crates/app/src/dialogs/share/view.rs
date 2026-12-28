//! How the share form looks. What decides whether to share at all comes first:
//! the version, files that look private, and the people. The rest is optional.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::date_picker::DatePicker;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Audience, FileScope, confidence_label, format};

use super::ShareDialog;
use super::form::{DateChoice, Form, is_estimate};
use crate::flows::parts;
use crate::nav::{self, Dialog};
use crate::pages::friends::sharing_is_off;
use crate::pages::friends::{audience_name, words};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{FormField, IconTile, Notice, VersionTitle, card, dialog_part, hint, text_input};

/// More friends and groups than this scroll in a list of their own.
const PEOPLE_SHOWN: usize = 10;
/// How many private-looking files are named.
const PRIVATE_SHOWN: usize = 3;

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

impl ShareDialog {
    pub(super) fn editing(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(what(form, cx))
            .children(private_files(form, cx))
            .child(self.people(form, cx))
            .child(self.date(form, cx))
            .children(self.follows(form, cx))
            .child(self.details(form, cx))
    }

    fn people(&self, form: &Form, cx: &mut Context<Self>) -> Stateful<Div> {
        let has: Vec<&Audience> = form.preview.shared_with.iter().collect();
        let title = if has.is_empty() { "Who can receive it?" } else { "Who can receive it" };
        let section = dialog_part("people", title);
        if form.preview.audiences.is_empty() {
            return section.child(
                Notice::info("nobody", "No friends or groups yet")
                    .text("Invite someone first. No account is needed.")
                    .action(
                        Button::new("invite-first")
                            .label("Invite a friend")
                            .on_click(|_, window, cx| nav::open_dialog(Dialog::Invite { group: None }, window, cx)),
                    ),
            );
        }
        let already = (!has.is_empty()).then(|| {
            let names = words::name_list(has.iter().map(|audience| audience_name(audience)));
            let text = format!("{names} can receive it already.");
            div()
                .flex()
                .flex_col()
                .gap(dp(2.0))
                .child(parts::say("has-access", text).test_support())
                .child(hint("They keep their access. To end it, choose Stop sharing in Friends & groups.", cx))
        });
        let others = form.preview.audiences.iter().zip(&form.chosen).enumerate();
        let others: Vec<_> = others.filter(|(_, (audience, _))| !form.has_access(audience)).collect();
        let count = others.len();
        let boxes = others.into_iter().map(|(at, (audience, chosen))| {
            let (id, label) = match audience {
                Audience::Group { id, name } => (format!("group-{id}"), format!("{name} (group)")),
                Audience::Friend { id, name } => (format!("friend-{id}"), name.clone()),
            };
            div().w(dp(250.0)).child(
                Checkbox::new(SharedString::from(id)).label(label).checked(*chosen).py(dp(8.0)).on_change(
                    cx.listener(move |dialog, on: &bool, _, cx| dialog.edit(cx, |form| form.chosen[at] = *on)),
                ),
            )
        });
        let people = div().flex().flex_wrap().gap_x(dp(12.0)).children(boxes);
        let people = if count > PEOPLE_SHOWN {
            div().h(dp(172.0)).child(div().size_full().overflow_y_scrollbar().child(people))
        } else {
            people
        };
        const USES: &str = "Uploading uses your connection while this app is open.";
        let consent = if sharing_is_off(cx) {
            format!("Sharing is off now and is turned on with this. {USES}")
        } else {
            USES.to_string()
        };
        let also = (!has.is_empty() && count > 0).then(|| div().text_body().child("Also share with"));
        let section = section.children(already).children(also).child(people);
        // Asked once; after that it is only said.
        if form.preview.uploads_allowed {
            return section.child(hint(consent, cx));
        }
        section.child(
            div().mt(dp(4.0)).pt(dp(4.0)).border_t_1().border_color(tokens(cx).border).child(
                Checkbox::new("consent")
                    .label("Let them download from this PC")
                    .checked(form.consent)
                    .py(dp(8.0))
                    .on_change(cx.listener(|dialog, on: &bool, _, cx| {
                        dialog.edit(cx, |form| form.consent = *on);
                    }))
                    .child(hint(consent, cx)),
            ),
        )
    }

    fn date(&self, form: &Form, cx: &mut Context<Self>) -> Stateful<Div> {
        let suggested = form.preview.suggested_date.as_ref();
        let estimate = suggested.filter(|_| is_estimate(&form.preview));
        let mut options: Vec<(DateChoice, String)> = Vec::new();
        match suggested {
            Some(date) if estimate.is_some() => {
                options.push((DateChoice::Unknown, "Leave it unknown".into()));
                options.push((DateChoice::Suggested, format!("Yes, it was released on {}", date.value)));
            }
            Some(date) => {
                let source = confidence_label(Some(date.confidence)).to_lowercase();
                options.push((DateChoice::Suggested, format!("{} ({source})", date.value)));
            }
            None => options.push((DateChoice::Unknown, "Leave it unknown".into())),
        }
        options.push((DateChoice::Other, "Choose another date".into()));
        let choices: Vec<DateChoice> = options.iter().map(|(choice, _)| *choice).collect();
        let selected = choices.iter().position(|choice| *choice == form.date);
        let radios =
            RadioGroup::vertical("release-date")
                .gap(dp(0.0))
                .selected_index(selected)
                .on_change(cx.listener(move |dialog, at: &usize, _, cx| {
                    if let Some(choice) = choices.get(*at).copied() {
                        dialog.edit(cx, |form| form.date = choice);
                    }
                }))
                .children(options.into_iter().map(|(choice, label)| {
                    Radio::new(SharedString::from(format!("{choice:?}"))).label(label).py(dp(8.0))
                }));
        dialog_part("Release date", "Release date")
            .children(
                estimate.map(|date| {
                    hint(format!("Our guess is {}. Others only see it if you confirm it.", date.value), cx)
                }),
            )
            .child(radios)
            .when(form.date == DateChoice::Other, |section| {
                let picker = DatePicker::new(&form.picker).accessibility_label("Release date");
                section.child(div().pl(dp(24.0)).child(div().w(dp(240.0)).child(picker)))
            })
    }

    fn follows(&self, form: &Form, cx: &mut Context<Self>) -> Option<Checkbox> {
        let before = form.preview.suggested_predecessor.as_ref()?;
        let name = before.title.as_deref().unwrap_or("the version from before");
        let help = format!("{}. Tick this if you are sure: it tells others which one is newer.", before.date);
        Some(
            Checkbox::new("follows")
                .label(format!("This version follows {name}"))
                .checked(form.follows)
                .py(dp(8.0))
                .on_change(cx.listener(|dialog, on: &bool, _, cx| {
                    dialog.edit(cx, |form| form.follows = *on);
                }))
                .child(hint(help, cx)),
        )
    }

    fn details(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let open = form.details;
        let label = "Name, number and notes";
        let toggle = Button::new("details")
            .ghost()
            .label(label)
            .icon(if open { Icons::ChevronDown } else { Icons::ChevronRight })
            .accessibility_label(format!("{} {}", if open { "Hide" } else { "Show" }, label.to_lowercase()))
            .on_click(cx.listener(|dialog, _, _, cx| dialog.edit(cx, |form| form.details = !form.details)));
        let half = |label: &'static str, input: Input| {
            div().flex_1().min_w(dp(200.0)).child(FormField::new(label).child(input))
        };
        // The button's own padding lines its icon up with the checkboxes above.
        div().flex().flex_col().gap(dp(12.0)).child(div().flex().ml(dp(-8.0)).child(toggle)).when(open, |body| {
            body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(dp(12.0))
                    .child(half("Version name", text_input(&form.name, "Version name", cx)))
                    .child(half("Version number", text_input(&form.number, "Version number", cx))),
            )
            .child(FormField::new("Notes").child(Textarea::new(&form.notes).aria_label("Notes").bg(tokens(cx).surface)))
        })
    }
}

/// The version, and what is in it.
fn what(form: &Form, cx: &App) -> Div {
    let preview = &form.preview;
    let changed = preview.changed_files.zip(preview.changed_bytes).map(|(files, bytes)| {
        let files = format::plural(files, "changed file", "changed files");
        hint(format!("Since you last shared it: {files}, {}.", format::bytes(bytes)), cx)
    });
    card(cx).p(dp(12.0)).child(
        div().flex().gap(dp(12.0)).child(IconTile::of(preview.item, &preview.name, cx)).child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_badge().text_color(tokens(cx).secondary).truncate().child(preview.name.clone()))
                .child(VersionTitle::new(preview.version.label()).wrap())
                .child(div().pt(dp(4.0)).child(hint(contents(&preview.scope), cx)).children(changed)),
        ),
    )
}

fn private_files(form: &Form, cx: &mut Context<ShareDialog>) -> Option<Notice> {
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
            .text(format!("{shown}{more}. The people you choose receive them too, unless you leave them out."))
            .action(
                Button::new("review-files")
                    .label("Review files")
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
