//! The short forms of the Profiles tab: a new, renamed or copied profile. They open in place, stay open until the engine has agreed, and
//! say there what went wrong.

use std::collections::HashSet;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Backend, Failure, PackageFit, PackageId, ProfileId};

use super::ProfilesTab;
use super::reveal::Reveal;
use crate::store;
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::{ErrorNotice, FormField, card, text_input, toast};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FormKind {
    NewProfile,
    Rename(ProfileId),
    Duplicate(ProfileId),
}

impl FormKind {
    fn title(self) -> &'static str {
        match self {
            Self::NewProfile => "New profile",
            Self::Rename(_) => "Rename profile",
            Self::Duplicate(_) => "Duplicate profile",
        }
    }

    fn help(self) -> Option<&'static str> {
        match self {
            Self::NewProfile => Some("A profile is a named set of add-ons. Your original files are always kept."),
            Self::Rename(_) | Self::Duplicate(_) => None,
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::NewProfile => "Create profile",
            Self::Rename(_) => "Save name",
            Self::Duplicate(_) => "Duplicate",
        }
    }
}

pub(super) struct Form {
    pub kind: FormKind,
    name: Entity<InputState>,
    /// Add-ons of a new profile.
    picks: HashSet<PackageId>,
    /// While it is running the form cannot be sent again.
    saving: Option<Task<()>>,
    failure: Option<Failure>,
    _subscriptions: Vec<Subscription>,
}

impl ProfilesTab {
    pub(super) fn open_form(&mut self, kind: FormKind, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let subscriptions =
            vec![cx.subscribe_in(&input, window, |tab, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => tab.submit_form(window, cx),
                _ => {}
            })];
        // Deferred: a closing menu gives the focus back to its button first.
        let field = input.clone();
        window.defer(cx, move |window, cx| {
            field.focus_handle(cx).focus(window, cx);
            // A given name is there to be replaced or changed.
            field.update(cx, |field, cx| field.select_all(window, cx));
        });
        self.reveal = Some(Reveal::Form);
        self.form = Some(Form {
            kind,
            name: input,
            picks: HashSet::new(),
            saving: None,
            failure: None,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.take().is_none() {
            return;
        }
        // Back to where the form came from, unless the user is elsewhere already.
        self.new_profile.focus(window, cx);
        cx.notify();
    }

    /// Runs `work` for the open form: closes it when that worked, or says in the
    /// form why not. Closing the form drops the late answer.
    fn send_form<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&dyn Backend) -> udm_api::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let task = store::run_in(window, cx, work, move |tab: &mut Self, result, window, cx| match result {
            Ok(value) => {
                tab.close_form(window, cx);
                done(tab, value, window, cx);
            }
            Err(failure) => {
                if let Some(form) = &mut tab.form {
                    form.saving = None;
                    form.failure = Some(failure);
                }
                cx.notify();
            }
        });
        if let Some(form) = &mut self.form {
            form.failure = None;
            form.saving = Some(task);
        }
        cx.notify();
    }

    /// Why the name cannot be used, if it cannot.
    fn name_problem(&self, form: &Form, cx: &App) -> Option<&'static str> {
        let name = form.name.read(cx).value().trim().to_lowercase();
        let detail = self.detail.read(cx).ready()?;
        let taken =
            detail.profiles.iter().any(|p| p.name.to_lowercase() == name && form.kind != FormKind::Rename(p.id));
        taken.then_some("Another profile already has this name.")
    }

    fn form_ready(&self, form: &Form, cx: &App) -> bool {
        form.saving.is_none() && !form.name.read(cx).value().trim().is_empty() && self.name_problem(form, cx).is_none()
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if !self.form_ready(form, cx) {
            return;
        }
        let name = form.name.read(cx).value().trim().to_string();
        let id = self.item;
        match form.kind {
            FormKind::NewProfile => {
                // In the order in which they are listed.
                let picks: Vec<PackageId> = self
                    .packages
                    .read(cx)
                    .ready()
                    .map(|all| all.iter().map(|p| p.id).filter(|p| form.picks.contains(p)).collect())
                    .unwrap_or_default();
                self.send_form(
                    window,
                    cx,
                    move |b| b.create_profile(id, &name, &picks),
                    |tab, created, _, cx| tab.select(super::Selection::Profile(created), cx),
                );
            }
            FormKind::Rename(profile) => {
                self.send_form(
                    window,
                    cx,
                    move |b| b.rename_profile(profile, &name),
                    |_, (), window, cx| toast(window, cx, "Renamed"),
                );
            }
            FormKind::Duplicate(profile) => {
                self.send_form(
                    window,
                    cx,
                    move |b| b.duplicate_profile(profile, &name),
                    |tab, created, _, cx| tab.select(super::Selection::Profile(created), cx),
                );
            }
        }
    }

    pub(super) fn form_card(&self, form: &Form, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let kind = form.kind;
        let ready = self.form_ready(form, cx);
        let name_label = "Name of the profile";
        let picks = (kind == FormKind::NewProfile).then(|| {
            let fitting: Vec<(PackageId, String)> = self
                .packages
                .read(cx)
                .ready()
                .map(|all| all.iter().filter(|p| p.fit == PackageFit::Fits).map(|p| (p.id, p.name.clone())).collect())
                .unwrap_or_default();
            let none = fitting.is_empty();
            FormField::new("Add-ons")
                .help(if none {
                    "No stored add-on fits the installed version yet. You can add some afterwards."
                } else {
                    "Only add-ons that fit the installed version can be chosen."
                })
                .children(fitting.into_iter().map(|(package, name)| {
                    Checkbox::new(("pick", package.0.as_u128() as u64))
                        .label(name)
                        .checked(form.picks.contains(&package))
                        .min_h(dp(32.0))
                        .items_center()
                        .on_change(cx.listener(move |tab, checked: &bool, _, cx| {
                            if let Some(form) = &mut tab.form {
                                if *checked {
                                    form.picks.insert(package);
                                } else {
                                    form.picks.remove(&package);
                                }
                                cx.notify();
                            }
                        }))
                }))
        });
        // As wide as a dialog: a long line is hard to read and to aim at.
        let wide = window_size(window).0 >= 900.0;
        card(cx)
            .relative()
            .children(self.reveal_here(Reveal::Form, cx))
            .when(wide, |card| card.w(dp(560.0)))
            .p(dp(16.0))
            .gap(dp(16.0))
            .on_action(cx.listener(|tab, _: &Escape, window, cx| tab.close_form(window, cx)))
            .child(div().child(div().text_item_name().child(kind.title())).when_some(kind.help(), |head, help| {
                head.child(div().text_support().text_color(t.secondary).child(help))
            }))
            .child(
                FormField::new(name_label)
                    .error(self.name_problem(form, cx))
                    .child(text_input(&form.name, name_label, cx)),
            )
            .children(picks)
            .children(form.failure.clone().map(|failure| ErrorNotice::new("form-error", failure)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(dp(8.0))
                    .child(
                        Button::new("form-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|tab, _, window, cx| tab.close_form(window, cx))),
                    )
                    .child(
                        Button::new("form-submit")
                            .primary()
                            .label(kind.action())
                            .loading(form.saving.is_some())
                            .disabled(!ready)
                            .on_click(cx.listener(|tab, _, window, cx| tab.submit_form(window, cx))),
                    ),
            )
    }
}
