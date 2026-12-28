//! Receiving a folder that a friend offers: which version, and where it goes.
//! Nothing is downloaded here; the preview follows and asks.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Backend, BuildId, CollectionId, Failure, FollowMode, Following, LinkTarget, PeerRef, SharedItem, UpdateSource,
    VersionInfo, format, peer_names,
};

use super::{DialogView, close_button};
use crate::nav::{self, Dialog};
use crate::store::{StoreEvent, run_in};
use crate::theme::dp;
use crate::ui::{
    ErrorNotice, FormField, PathChanged, PathField, PathKind, VersionTitle, answer_footer, card, dialog_footer,
    dialog_part, hint,
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    /// The folder that was found, once the person says that it is the right one.
    Suggested,
    Existing,
    NewFolder,
}

pub struct LinkItemDialog {
    collection: CollectionId,
    /// Kept once found, because linking takes it off the offered list.
    offer: Option<SharedItem>,
    version: Option<BuildId>,
    /// `None` while there is a suggestion that nobody confirmed or turned down.
    place: Option<Place>,
    existing: Entity<PathField>,
    new_folder: Entity<PathField>,
    follow: bool,
    linking: Option<Task<()>>,
    failure: Option<Failure>,
    primary: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl LinkItemDialog {
    pub fn new(collection: CollectionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let existing = cx.new(|cx| PathField::new(PathKind::Folder, "Folder you already have", window, cx));
        let new_folder = cx.new(|cx| PathField::new(PathKind::Folder, "New folder", window, cx));
        let store = crate::app::store(cx);
        let mut _subscriptions = vec![cx.subscribe(&store, |dialog: &mut Self, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Library) {
                dialog.find(cx);
            }
        })];
        for field in [&existing, &new_folder] {
            _subscriptions.push(cx.subscribe(field, |dialog: &mut Self, _, _: &PathChanged, cx| {
                dialog.failure = None;
                cx.notify();
            }));
        }
        let mut dialog = Self {
            collection,
            offer: None,
            version: None,
            place: None,
            existing,
            new_folder,
            follow: false,
            linking: None,
            failure: None,
            primary: cx.focus_handle(),
            _subscriptions,
        };
        dialog.find(cx);
        dialog
    }

    /// Takes what is offered now. People come online while the dialog is open.
    fn find(&mut self, cx: &mut Context<Self>) {
        let shared = crate::app::store(cx).read(cx).shared_items();
        let Some(offer) = shared.iter().find(|offer| offer.collection == self.collection) else { return };
        if self.offer.is_none() {
            // With several, which one is the right one is not for the app to say.
            if let [only] = offer.versions.as_slice() {
                self.version = Some(only.build);
            }
            if offer.suggested_match.is_none() {
                self.place = Some(Place::NewFolder);
            }
        }
        self.offer = Some(offer.clone());
        cx.notify();
    }

    /// `None` also when nobody offers the chosen version any more; which other one
    /// to take is not decided here.
    fn chosen(&self) -> Option<&VersionInfo> {
        self.offer.as_ref()?.versions.iter().find(|version| Some(version.build) == self.version)
    }

    fn target(&self, cx: &App) -> Result<LinkTarget, &'static str> {
        let typed = |field: &Entity<PathField>, empty| match field.read(cx).path(cx) {
            None => Err(empty),
            Some(path) if !path.is_absolute() => Err("Enter the full path, for example D:\\Games\\Name"),
            Some(path) => Ok(path),
        };
        match self.place {
            None => Err("Choose where it goes"),
            Some(Place::Suggested) => {
                let folder = self.offer.as_ref().and_then(|offer| offer.suggested_match.clone());
                folder.map(LinkTarget::ExistingFolder).ok_or("Choose where it goes")
            }
            Some(Place::Existing) => {
                typed(&self.existing, "Choose the folder you already have").map(LinkTarget::ExistingFolder)
            }
            Some(Place::NewFolder) => typed(&self.new_folder, "Choose a new folder").map(LinkTarget::NewFolder),
        }
    }

    fn missing(&self, cx: &App) -> Option<&'static str> {
        if self.chosen().is_some() {
            return self.target(cx).err();
        }
        let none_left = self.offer.as_ref().is_none_or(|offer| offer.versions.is_empty());
        Some(if none_left { "Nobody offers a version right now" } else { "Choose which version" })
    }

    /// Who offers the chosen version and can be followed.
    fn publisher(&self) -> Option<&PeerRef> {
        self.chosen()?.peers.first()
    }

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.linking.is_some() {
            return;
        }
        let Some(build) = self.chosen().map(|version| version.build) else { return };
        let Ok(target) = self.target(cx) else { return };
        let follow = self.publisher().filter(|_| self.follow).map(|peer| peer.id);
        let item = self.collection;
        let work = move |b: &dyn Backend| {
            b.link_shared_item(item, target)?;
            // The folder is there now, so going on does not depend on this.
            let followed = follow.map(|publisher| b.follow(item, Following { publisher, mode: FollowMode::Notify }));
            Ok(followed.and_then(Result::err).map(|error| udm_api::explain::failure(&error)))
        };
        self.failure = None;
        self.linking = Some(run_in(window, cx, work, move |dialog, result, window, cx| {
            dialog.linking = None;
            match result {
                Ok(not_followed) => {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Version { item, build }), window, cx);
                    if let Some(failure) = not_followed {
                        crate::ui::toast_failure(window, cx, &failure);
                    }
                }
                Err(failure) => dialog.failure = Some(failure),
            }
            cx.notify();
        }));
        cx.notify();
    }

    fn versions(&self, offer: &SharedItem, cx: &mut Context<Self>) -> Stateful<Div> {
        let about = |version: &VersionInfo| match version.peers.as_slice() {
            [] => format::bytes(version.full_size),
            peers => format!("{} · {} can send it", format::bytes(version.full_size), peer_names(peers)),
        };
        if let [only] = offer.versions.as_slice() {
            return dialog_part("What you receive", "What you receive").child(
                card(cx).p(dp(12.0)).child(VersionTitle::new(only.label()).wrap()).child(hint(about(only), cx)),
            );
        }
        let builds: Vec<BuildId> = offer.versions.iter().map(|version| version.build).collect();
        let list = RadioGroup::vertical("versions")
            .gap(dp(4.0))
            .selected_index(builds.iter().position(|build| Some(*build) == self.version))
            .on_change(cx.listener(move |dialog, at: &usize, _, cx| {
                dialog.version = builds.get(*at).copied();
                cx.notify();
            }))
            .children(offer.versions.iter().map(|version| {
                Radio::new(SharedString::from(format!("version-{}", version.build)))
                    .label(version.title().to_string())
                    .py(dp(6.0))
                    .child(hint(format!("{} · {}", version.dates.headline(), about(version)), cx))
            }));
        dialog_part("Which version?", "Which version?").child(list)
    }

    fn places(&self, offer: &SharedItem, cx: &mut Context<Self>) -> Stateful<Div> {
        let suggested = offer.suggested_match.as_ref();
        let mut places = Vec::new();
        let mut radios = Vec::new();
        if let Some(path) = suggested {
            places.push(Place::Suggested);
            radios.push(Radio::new("suggested").label(path.display().to_string()).py(dp(6.0)).child(hint(
                "Only a suggestion: it looks like the same thing. Check that it is the right folder.",
                cx,
            )));
        }
        let other = if suggested.is_some() { "Another folder I already have" } else { "A folder I already have" };
        places.extend([Place::Existing, Place::NewFolder]);
        radios.push(Radio::new("existing").label(other).py(dp(8.0)));
        radios.push(Radio::new("new").label("A new folder").py(dp(8.0)));
        let selected = places.iter().position(|place| Some(*place) == self.place);
        let choice = RadioGroup::vertical("place")
            .gap(dp(0.0))
            .selected_index(selected)
            .on_change(cx.listener(move |dialog, at: &usize, window, cx| {
                dialog.place = places.get(*at).copied();
                dialog.failure = None;
                // With the pointer the next step is typing; the keyboard goes on with Tab.
                if let Some(field) = dialog.field().filter(|_| !window.last_input_was_keyboard()) {
                    field.read(cx).focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            }))
            .children(radios);
        let differs = "Only what differs is downloaded, and nothing changes before you agree.";
        let next = self.place.map(|place| match place {
            Place::Suggested => hint(differs, cx).into_any_element(),
            // The label says which of the choices above the field belongs to.
            Place::Existing => {
                FormField::new("Folder you already have").help(differs).child(self.existing.clone()).into_any_element()
            }
            Place::NewFolder => FormField::new("New folder")
                .help("Choose an empty folder. Everything is downloaded into it.")
                .child(self.new_folder.clone())
                .into_any_element(),
        });
        dialog_part("Where does it go?", "Where does it go?").child(choice).children(next)
    }

    /// Where the folder is entered, if it has to be.
    fn field(&self) -> Option<&Entity<PathField>> {
        match self.place? {
            Place::Suggested => None,
            Place::Existing => Some(&self.existing),
            Place::NewFolder => Some(&self.new_folder),
        }
    }
}

impl DialogView for LinkItemDialog {
    fn title(&self, _cx: &App) -> SharedString {
        match &self.offer {
            Some(offer) => format!("Get {}", offer.name).into(),
            None => "Get a shared folder".into(),
        }
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.offer.is_none() {
            return dialog_footer(None, [close_button("Close").track_focus(&self.primary)]);
        }
        let missing = self.missing(cx);
        let go = Button::new("continue")
            .primary()
            .label("Compare and continue")
            .loading(self.linking.is_some())
            .disabled(missing.is_some())
            .track_focus(&self.primary)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.go_on(window, cx)));
        answer_footer(
            self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure)),
            missing,
            [close_button("Cancel"), go],
            cx,
        )
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_on(window, cx);
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.field().map_or_else(|| self.primary.clone(), |field| field.read(cx).focus_handle(cx)))
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for LinkItemDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(offer) = self.offer.clone() else {
            return div().pb(dp(8.0)).child("This folder is not offered any more.");
        };
        let publisher = self.publisher().map(|peer| peer.name.clone());
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .pb(dp(8.0))
            .child(self.versions(&offer, cx))
            .child(self.places(&offer, cx))
            .when_some(publisher, |body, name| {
                body.child(
                    Checkbox::new("follow")
                        .label(format!("Tell me when {name} shares a new version"))
                        .checked(self.follow)
                        .py(dp(8.0))
                        .on_change(cx.listener(|dialog, on: &bool, _, cx| {
                            dialog.follow = *on;
                            cx.notify();
                        })),
                )
            })
    }
}
