# Universal Distribution Manager (UDM)

UDM is a Windows desktop tool, written in Rust, for updating, sharing and keeping versions of large folders such as game installations, private builds and other sets of files. It is designed to transfer only the data the recipient cannot rebuild from files already on their computer, without needing a second full copy of the folder, an account or a central server. The name is provisional.

![A folder in UDM: the installed version on the left, the one a friend offers on the right](docs/media/folder.png)

| | |
| --- | --- |
| ![All folders with their versions](docs/media/home.png) | ![A patch is being made from two versions; a thread sews them together as far as the work has got](docs/media/new-patch.png) |

The pictures show sample data: `cargo run -p udm-app -- --demo` opens it without touching anything on the computer.

## What it does

- **Patches as files.** Choose an old and a new version and get one file with only what differs. Whoever has the old version opens it in UDM and has the new one. No account, no network.
- **Versions.** UDM notices when a folder changes, remembers what it held, and goes back to versions that were kept.
- **Add-ons.** Sets of changed files that are switched on and off, with the original files put back.
- **Friends.** Offer a version to somebody directly, from computer to computer. Off until it is wanted.

## How it works

UDM reads a folder and writes down a list of its files and of the small blocks they are made of. To move that folder to another version, it compares this list with the list for the wanted version, reuses every block that is already on the computer and fetches only the missing ones, from a patch file or from a friend's computer. It builds the changed files next to the originals and checks them before replacing anything. Which version to use is always the user's choice: newer, older or simply different. Going back to a version that was kept, and switching add-ons on or off, work the same way. UDM keeps what it replaces itself; for a folder that another program updates in place, such as a game from Steam, a safety copy can be turned on per folder (off at the start; *Keep a copy before Steam updates…* in the folder's menu, or `udm-cli keep NAME --copy on`).

How much this saves depends on how much the two versions have in common. Encrypted or recompressed files may share very little. Patch files need no network at all; connecting two computers directly may need outside discovery and relay services, depending on their networks.

## Status

UDM is in early development.

## Build and run

Requirements:

- 64-bit Windows.
- [rustup](https://rustup.rs). The toolchain version is pinned in `rust-toolchain.toml` and installed automatically.
- Microsoft C++ Build Tools with a Windows SDK.

From the repository root:

```sh
cargo build --release
cargo run --release -p udm-app    # desktop app
cargo run --release -p udm-cli    # command line
```

## Setup and uninstall

`installer/build.ps1` makes the setup program. It is `udm.exe` with the other programs packed behind it and shows a window of its own: it installs for the current user without administrator rights, updates or repairs what is there, waits for an open UDM, and uninstalls. Uninstalling keeps UDM's own data unless asked otherwise and never touches your folders.

Without a window:

```powershell
udm-x.y.z-setup.exe /S                                     # install or update, keeping earlier choices
& "$env:LOCALAPPDATA\Programs\UDM\udm.exe" --uninstall /S     # uninstall, keeping the data
```

| Exit code | Meaning |
| --- | --- |
| 0 | Done. For an uninstall: it has started and runs on for a moment. |
| 1 | It failed. A setup has put everything back; an uninstall can be started again. |
| 2 | UDM was still open after a minute, or an update or another setup was still at work. |
| 3 | A newer version is installed and was left alone. |
| 4 | The setup file is damaged. |
| 5 | The folder cannot take UDM, or holds no installation to remove. |
| 6 | It failed and not everything could be put back; run it again. |

A silent uninstall continues from a copy of the program in the temporary folder, so its exit code only says that it began. The programs have no console, so to see the code of a silent setup, wait for it: `(Start-Process udm-x.y.z-setup.exe /S -Wait -PassThru).ExitCode`.

A build with the feature `test-places` installs into the folder named by `UDM_SETUP_PLACES` and never into this computer's places; release builds do not have it.

Tests, per crate:

```sh
cargo test -p udm-core
```

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/app` | Desktop user interface (GPUI) |
| `crates/cli` | Command-line interface |
| `crates/api` | Interface between the user interfaces and the engine, view data and wording |
| `crates/engine` | Use cases that connect the other crates |
| `crates/core` | Shared types, formats, limits, version information and packages |
| `crates/platform` | Windows filesystem behaviour |
| `crates/manifest` | Folder scanning and file lists |
| `crates/delta` | Update planning, compression and binary deltas |
| `crates/patch` | Offline patch files |
| `crates/transactions` | Recoverable installation of updates |
| `crates/storage` | Database, kept data, retention, add-ons and profiles |
| `crates/network` | Peer connections and transfers |
| `crates/sharing` | Identity, groups, releases and access control |
| `crates/integrations` | Launcher discovery, version detection and folder watching |
| `crates/updater` | Updates of the application itself |
| `crates/setup` | Installing, updating and uninstalling |
| `installer` | The script that makes the release files |
| `docs` | Architecture and design system |
| `tools` | Development scripts |

## Documentation

- [Project specification](PROJECT_SPEC_UDM.md): what UDM must do.
- [Architecture](docs/ARCHITECTURE.md): how it is put together.
- [Design system](docs/design/MASTER.md): how the interface looks and reads.

## Licence

[MIT](LICENSE)
