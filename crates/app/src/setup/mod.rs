//! The program as a setup file and as the uninstaller: `udm.exe` with the other
//! programs packed behind it shows the setup window and nothing else, and
//! `udm.exe --uninstall` removes the installation it lies in. No engine, no data
//! folder, no contact with a running UDM.

mod mark;
#[cfg(test)]
mod tests;
mod view;

use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::component::theme::Theme;
use gpui_kit::{App, AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use semver::Version;
use udm_api::{Settings, ThemeChoice};
use udm_core::{ErrorKind, OpContext};
use udm_setup::package;
use udm_setup::{Exit, Places};

use self::view::{Setup, Start};

const WIDTH: f32 = 520.0;
const HEIGHT: f32 = 640.0;
/// How long a silent run waits for an open UDM.
const PATIENCE: Duration = Duration::from_secs(60);

fn version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("cargo only builds valid versions")
}

/// What the command line of a setup says.
#[derive(Debug, Default, PartialEq)]
struct Arguments {
    uninstall: bool,
    silent: bool,
    /// For a silent uninstall, the answer to the question about the data.
    delete_data: bool,
    /// The installation to remove, given to the copy that does it.
    from: Option<PathBuf>,
}

fn parse(arguments: &[OsString]) -> Arguments {
    let mut parsed =
        Arguments { uninstall: arguments.first().is_some_and(|first| first == "--uninstall"), ..Arguments::default() };
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument.eq_ignore_ascii_case("/s") {
            parsed.silent = true;
        } else if argument == "--delete-data" {
            parsed.delete_data = true;
        } else if argument == "--from" {
            parsed.from = rest.next().map(PathBuf::from);
        }
    }
    parsed
}

/// How the window looks: as Windows says. A build for tests can be told
/// otherwise, for pictures: `--theme light|dark`, `--reduce-motion` and
/// `--scale 1.5` for what a display at 150 % makes of it.
fn look_of(arguments: &[OsString]) -> (Settings, Option<f32>) {
    let mut settings = Settings::default();
    let mut scale = None;
    if cfg!(feature = "test-places") {
        let mut rest = arguments.iter().filter_map(|argument| argument.to_str());
        while let Some(argument) = rest.next() {
            match argument {
                "--reduce-motion" => settings.reduce_motion = true,
                "--theme" => {
                    settings.theme = match rest.next() {
                        Some("light") => ThemeChoice::Light,
                        Some("dark") => ThemeChoice::Dark,
                        _ => ThemeChoice::System,
                    };
                }
                "--scale" => scale = rest.next().and_then(|text| text.parse().ok()),
                _ => {}
            }
        }
    }
    (settings, scale.filter(|scale| (1.0..=3.0).contains(scale)))
}

/// Runs the program as setup or uninstaller when it is one, and says with which
/// code to end. `None` for the app itself.
pub fn intercept() -> Option<i32> {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let program = std::env::current_exe().ok()?;
    let parsed = parse(&arguments);
    if parsed.uninstall {
        udm_setup::only_system_libraries();
        return Some(uninstall(&program, &parsed));
    }
    let damaged = |kind| matches!(kind, ErrorKind::Corrupted | ErrorKind::Unsupported | ErrorKind::LimitExceeded);
    let found = match package::inspect(&program) {
        Ok(None) => {
            note_version(&program, &arguments);
            return None;
        }
        // Not being able to read the own file says nothing about a packed part.
        Err(error) if !damaged(error.kind()) => {
            tracing::warn!(%error, "could not tell whether this is a setup file");
            return None;
        }
        Ok(Some(found)) => Ok(found),
        Err(error) => Err(error),
    };
    udm_setup::only_system_libraries();
    Some(match found {
        Ok(_) if parsed.silent => silently(&program),
        Err(error) if parsed.silent => Exit::of(&error) as i32,
        found => show(Start::setup(Places::current(), found, version())),
    })
}

/// An installation that updated itself keeps its entry in Windows current.
fn note_version(program: &Path, arguments: &[OsString]) {
    if arguments.iter().any(|argument| argument == "--demo") {
        return;
    }
    if let (Ok(places), Some(folder)) = (Places::current(), program.parent()) {
        udm_setup::note_version(&places, folder, &version());
    }
}

fn silently(program: &Path) -> i32 {
    match Places::current() {
        Ok(places) => udm_setup::silent_install(&places, program, &version(), PATIENCE, &OpContext::detached()) as i32,
        Err(error) => {
            eprintln!("{error}");
            Exit::Failed as i32
        }
    }
}

fn uninstall(program: &Path, arguments: &Arguments) -> i32 {
    let places = match Places::current() {
        Ok(places) => places,
        Err(error) if arguments.silent => {
            eprintln!("{error}");
            return Exit::Failed as i32;
        }
        Err(error) => return show(Start::uninstall(Err(error), PathBuf::new(), version())),
    };
    let folder = arguments.from.clone().or_else(|| program.parent().map(Path::to_owned)).unwrap_or_default();
    // Only what Windows lists as installed: never a portable copy.
    if !udm_setup::is_installed_at(&places, &folder) {
        if arguments.silent {
            eprintln!("there is no installation of UDM to remove in {}", folder.display());
            return Exit::BadFolder as i32;
        }
        let missing = udm_core::Error::new(ErrorKind::NotFound, "there is no installation of UDM to remove here");
        return show(Start::uninstall(Err(missing), folder, version()));
    }
    if arguments.from.is_none() {
        // A program that runs cannot delete itself.
        let mut next: Vec<OsString> = vec!["--uninstall".into(), "--from".into(), folder.clone().into()];
        if arguments.silent {
            next.push("/S".into());
            if arguments.delete_data {
                next.push("--delete-data".into());
            }
        }
        match udm_setup::continue_from_temp(&places, program, &next) {
            Ok(()) => return Exit::Done as i32,
            Err(error) if arguments.silent => {
                eprintln!("{error}");
                return Exit::Failed as i32;
            }
            Err(error) => return show(Start::uninstall(Err(error), folder, version())),
        }
    }
    if arguments.silent {
        return udm_setup::silent_uninstall(&places, &folder, arguments.delete_data, PATIENCE, &OpContext::detached())
            as i32;
    }
    show(Start::uninstall(Ok(places), folder, version()))
}

/// The window, until it is closed.
fn show(start: Start) -> i32 {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (settings, scale) = look_of(&arguments);
    let exit = Rc::new(Cell::new(Exit::Done));
    let failed = exit.clone();
    gpui_kit::application().with_assets(crate::ui::Assets).run(move |cx| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        crate::app::init_ui(cx);
        // Before the window, so that it opens in its colours.
        crate::theme::set_system(crate::system::read(), cx);
        let options = window_options(scale.unwrap_or(1.0), cx);
        let title = if start.uninstalls() { "Uninstall UDM" } else { "UDM Setup" };
        let window = gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(title);
            crate::theme::apply(&settings, Some(window), cx);
            if let Some(scale) = scale {
                Theme::update(cx, |theme| theme.font_size *= scale);
            }
            cx.new(|cx| Setup::new(start, settings, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = window.await {
                eprintln!("the window could not be opened: {error}");
                failed.set(Exit::Failed);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    exit.get() as i32
}

fn window_options(scale: f32, cx: &mut App) -> WindowOptions {
    // Low enough for a small screen at 150 %.
    let room = cx.primary_display().map_or(HEIGHT, |display| display.visible_bounds().size.height / px(1.0));
    let measures = size(px(WIDTH * scale), px((HEIGHT * scale).min(room - 16.0)));
    let bounds = Bounds::centered(None, measures, cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        is_resizable: false,
        ..TitleBar::window_options()
    }
}
