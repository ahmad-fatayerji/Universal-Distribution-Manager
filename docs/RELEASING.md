# Releasing UDM

## What is not set up yet

- **No release key exists.** Until one is generated and configured (below), builds answer "updates are not configured" and never download anything.
- **No Authenticode certificate.** Windows SmartScreen will warn about the installer and executables. The Ed25519 signature protects self-updates, not the first download.
- **The setup program has not been run on a real account.** Its tests run in folders and registry keys of their own. Before the first release: install, update over an older version, repair, uninstall (both answers to the data question) on a clean account.
- **The release workflow has never run.**
- **Only the stable channel is published.** The app follows `releases/latest/download/`, which GitHub points at the newest release that is not a pre-release.
- **The app does not use the updater yet.** It must call `udm_updater::confirm_started` at each start once its data is open, or every self-update is undone. The same call reports interrupted and undone updates, which the app has to handle.

## Keys

Release signing is separate from device identities and sharing. Generate the key once, on a trusted computer:

```sh
cargo run --release -p udm-updater --bin udm-release-sign -- keygen D:/safe/udm-release.key
```

It writes the private key to the file and prints the public key.

- Repository **variable** `UDM_RELEASE_PUBLIC_KEY`: the public key. Local release builds need the same environment variable.
- Repository **secret** `UDM_RELEASE_PRIVATE_KEY`: the file's content.
- Keep an offline copy. Never commit it.

To rotate, ship a release whose `UDM_RELEASE_PUBLIC_KEY` is `old,new`, signed with the old key; sign later releases with the new one. Installations that skipped that one release do not trust the new key and need the setup program, so leave it as the newest release for a while. A lost key cannot be recovered: users would have to run a new installer.

## Steps

1. On a `release/x.y.z` branch from `develop`, set `workspace.package.version` in `Cargo.toml` and update `Cargo.lock`.
2. Merge into `main` and back into `develop` with merge commits.
3. Tag `main` with `vx.y.z` and push the tag. The tag must equal the version.
4. The *Release* workflow builds, signs (if the secret exists) and creates a **draft** release with the setup program, portable zip, update bundle, `udm-stable.json`, its signature and `SHA256SUMS`.
5. Test the files, including an update from the previous version. Write the notes, then publish. Publishing is what offers the update to users.

To put release notes into the app's changelog, sign again locally with `--notes notes.txt` and replace `udm-stable.json` and `udm-stable.json.sig` in the draft:

```sh
UDM_RELEASE_PRIVATE_KEY_FILE=D:/safe/udm-release.key target/release/udm-release-sign sign udm-x.y.z-windows-x64.udmapp --version x.y.z --notes notes.txt --out .
```

`--minimum a.b.c` makes older installations ask for the full installer, for example after a change the updater cannot carry out.

## Testing the updater

`cargo test -p udm-updater` covers signatures, downloads and interrupted swaps. A complete update by the real program needs a build that trusts the test key; CI runs it too:

```sh
UDM_RELEASE_PUBLIC_KEY=8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c cargo test -p udm-updater --test real_updater -- --ignored
```

## Building locally

```powershell
./installer/build.ps1
```

Results are in `installer/out`. The script links the C runtime into the programs and refuses ones that need it installed, and builds for tests; to try the setup program with test builds, see `-BinDir` and `-ForTests`. The setup program is the built `udm.exe` with `udm-cli.exe` and `udm-updater.exe` compressed behind it and a BLAKE3 over all of it (`crates/setup`). Sign the finished setup program, not the programs going into it: packing refuses a signed `udm.exe`, and the installed `udm.exe` is written without the setup's signature.

## How an update is applied

Files are staged in `<program folder>.update`. A copy of the installed updater verifies the signature, size and both hashes again, keeps each old file, swaps in the new one and starts the app. It restores the old files if the app ends without confirming its start, or has not confirmed it after five minutes. `confirm_started` then tells the old version once (`RolledBack`), and `AvailableUpdate::failed_before` marks the failed one, so that the app does not install it again unasked. `updater.log` in that folder records the outcome.

If the computer loses power while files are swapped, the app learns of it at its next start (`Interrupted`) and runs the updater to restore the old version. If that happens in the moments between the swap and the confirmed start, *and* the new version cannot start at all, run the setup program, or by hand:

```powershell
& "$env:LOCALAPPDATA\Programs\UDM.update\udm-updater.exe" recover --install "$env:LOCALAPPDATA\Programs\UDM"
```

Updates never remove files that a newer release no longer ships. The updated app corrects the version in Windows' list of installed apps at its next start, so that a setup program knows what it replaces.
