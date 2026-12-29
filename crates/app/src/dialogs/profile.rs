//! The name of a profile: a new one with its add-ons, or one that is renamed or
//! copied. It stays open until the engine has agreed, and says what went wrong.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::{CollectionId, Failure, ItemDetail, PackageFit, PackageId, PackageInfo, ProfileId};

use super::{DialogView, close_button};
use crate::nav::{self, MadeProfile, ProfileForm};
use crate::store::{Loaded, StoreEvent, run_in};
use crate::theme::{dp, tokens};
use crate::ui::{ButtonExt as _, ErrorNotice, FormField, answer_footer, dialog_body, text_input};

const FIELD: &str = "Name of the profile";

pub struct ProfileDialog {
    item: CollectionId,
    form: ProfileForm,
    detail: Entity<Loaded<Arc<ItemDetail>>>,
    packages: Entity<Loaded<Arc<Vec<PackageInfo>>>>,
    name: Entity<InputState>,
    /// The name the field was filled with; `None` until the profile is read.
    given: Option<String>,
    /// Add-ons of a new profile.
    picks: HashSet<PackageId>,
    /// While it is running the form cannot be sent again.
    saving: Option<Task<()>>,
    failure: Option<Failure>,
    _subscriptions: Vec<Subscription>,
}

impl ProfileDialog {
    pub fn new(item: CollectionId, form: ProfileForm, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let changed = move |event: &StoreEvent| matches!(event, StoreEvent::Item(changed) if *changed == item);
        let detail = Loaded::new(cx, move |b| b.item(item).map(Arc::new), changed);
        let packages = Loaded::new(cx, move |b| b.packages(item).map(Arc::new), changed);
        let name = cx.new(|cx| InputState::new(window, cx));
        let _subscriptions = vec![
            cx.observe_in(&detail, window, |dialog, _, window, cx| dialog.fill(window, cx)),
            cx.observe(&packages, |_, _, cx| cx.notify()),
            cx.subscribe_in(&name, window, |dialog, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => dialog.submit(window, cx),
                _ => {}
            }),
        ];
        let picks = HashSet::new();
        Self { item, form, detail, packages, name, given: None, picks, saving: None, failure: None, _subscriptions }
    }

    /// The name that is there to be replaced or changed.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.given.is_some() {
            return;
        }
        let Some(detail) = self.detail.read(cx).ready() else { return };
        let old = |id: ProfileId| detail.profiles.iter().find(|p| p.id == id).map(|p| p.name.clone());
        let given = match self.form {
            ProfileForm::New => Some(String::new()),
            ProfileForm::Rename(id) => old(id),
            ProfileForm::Duplicate(id) => old(id).map(|name| format!("{name} copy")),
        };
        let Some(given) = given else { return };
        self.given = Some(given.clone());
        self.name.update(cx, |name, cx| {
            name.set_value(given, window, cx);
            name.select_all(window, cx);
        });
    }

    /// Why the name cannot be used, if it cannot.
    fn problem(&self, cx: &App) -> Option<&'static str> {
        let name = self.name.read(cx).value().trim().to_lowercase();
        let detail = self.detail.read(cx).ready()?;
        let own = match self.form {
            ProfileForm::Rename(id) => Some(id),
            _ => None,
        };
        let taken = detail.profiles.iter().any(|p| p.name.to_lowercase() == name && own != Some(p.id));
        taken.then_some("Another profile already has this name.")
    }

    fn ready(&self, cx: &App) -> bool {
        self.saving.is_none() && !self.name.read(cx).value().trim().is_empty() && self.problem(cx).is_none()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let name = self.name.read(cx).value().trim().to_string();
        let (item, form) = (self.item, self.form);
        // In the order in which they are listed.
        let picks: Vec<PackageId> = self
            .packages
            .read(cx)
            .ready()
            .map(|all| all.iter().map(|p| p.id).filter(|p| self.picks.contains(p)).collect())
            .unwrap_or_default();
        self.failure = None;
        self.saving = Some(run_in(
            window,
            cx,
            move |b| match form {
                ProfileForm::New => b.create_profile(item, &name, &picks).map(Some),
                ProfileForm::Duplicate(id) => b.duplicate_profile(id, &name).map(Some),
                ProfileForm::Rename(id) => b.rename_profile(id, &name).map(|()| None),
            },
            |dialog, result, window, cx| {
                dialog.saving = None;
                match result {
                    Ok(made) => {
                        window.close_dialog(cx);
                        match made {
                            Some(made) => cx.set_global(MadeProfile(made)),
                            None => nav::report("Renamed", window, cx),
                        }
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

impl DialogView for ProfileDialog {
    fn title(&self, _cx: &App) -> SharedString {
        match self.form {
            ProfileForm::New => "New profile",
            ProfileForm::Rename(_) => "Rename profile",
            ProfileForm::Duplicate(_) => "Duplicate profile",
        }
        .into()
    }

    fn holds_work(&self, cx: &App) -> bool {
        let typed = self.given.as_ref().is_some_and(|given| self.name.read(cx).value() != given.as_str());
        self.saving.is_some() || typed || !self.picks.is_empty()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let action = match self.form {
            ProfileForm::New => "Create profile",
            ProfileForm::Rename(_) => "Save name",
            ProfileForm::Duplicate(_) => "Duplicate",
        };
        let submit = Button::new("form-submit")
            .primary()
            .caption(action)
            .loading(self.saving.is_some())
            .main_off(!self.ready(cx), &tokens(cx))
            .on_click(cx.listener(|dialog, _, window, cx| dialog.submit(window, cx)));
        let failure = self.failure.clone().map(|failure| ErrorNotice::new("form-error", failure));
        let nameless = self.given.is_some() && self.name.read(cx).value().trim().is_empty();
        answer_footer(failure, nameless.then_some("Give it a name"), [close_button("Cancel"), submit], cx)
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.name.focus_handle(cx))
    }
}

impl Render for ProfileDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picks = (self.form == ProfileForm::New).then(|| {
            let fitting: Vec<(PackageId, String)> = self
                .packages
                .read(cx)
                .ready()
                .map(|all| all.iter().filter(|p| p.fit == PackageFit::Fits).map(|p| (p.id, p.name.clone())).collect())
                .unwrap_or_default();
            let help = if fitting.is_empty() {
                "No stored add-on fits the installed version yet. You can add some afterwards."
            } else {
                "Only add-ons that fit the installed version can be chosen."
            };
            FormField::new("Add-ons").help(help).children(fitting.into_iter().map(|(package, name)| {
                Checkbox::new(("pick", package.0.as_u128() as u64))
                    .label(name)
                    .checked(self.picks.contains(&package))
                    .min_h(dp(32.0))
                    .items_center()
                    .on_change(cx.listener(move |dialog, checked: &bool, _, cx| {
                        if *checked {
                            dialog.picks.insert(package);
                        } else {
                            dialog.picks.remove(&package);
                        }
                        cx.notify();
                    }))
            }))
        });
        let field = FormField::new(FIELD).error(self.problem(cx)).child(text_input(&self.name, FIELD));
        dialog_body().child(field).children(picks)
    }
}
