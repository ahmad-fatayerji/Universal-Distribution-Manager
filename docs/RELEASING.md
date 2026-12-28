# Releasing UDM

## Two kinds of release

| | Early version | Finished version |
|---|---|---|
| Version and tag | `0.1.0-beta.1`, `v0.1.0-beta.1` | `0.1.0`, `v0.1.0` |
| Tag on a commit of | `develop`, `release/**` or `main` | `main` |
| What the tag does | publishes a GitHub pre-release | makes a draft that you publish |
| Who is offered it | who follows early versions | everybody |

Write `-beta.N` with the dot: `beta.10` comes after `beta.9`. The finished `0.1.0` is newer than all of its early versions, so testers move on to it by themselves.

An installed early version follows early versions and a finished one does not, until the person chooses. So a tester who never chose stops following them with the first finished version, and has to switch *Get early versions* on for the next early one.

## Before the first release

- Repository **variable** `UDM_RELEASE_PUBLIC_KEY` and **secret** `UDM_RELEASE_PRIVATE_KEY` are set (see *Keys*). Keep an offline copy of the private key.
- Leave *Immutable releases* off in the repository's settings: the file in the release `early` is replaced with each early version.
- Run a trial and read its installation test.

## A trial

Push a `release/...` branch, for the first one just from `develop`:

```sh
git push origin develop:refs/heads/release/0.1.0
```

(*Run workflow* on GitHub does the same for any branch once `release.yml` is on `main`.) Everything is built as for a release, installed, installed over and removed on the runner. The secret is compared with the variable, signing is tried with a key that is made and dropped in that run, and the summary of the run shows the page that the release would have. Nothing is released. The built files stay as the artifact `built` of the run for five days; they are not signed, so no installation accepts them as an update.

## A release

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo update --workspace` for `Cargo.lock`, and commit. For an early version this can happen on `develop`; for a finished one, on `release/x.y.z`.
2. Finished version only: merge into `main` and back into `develop` with merge commits.
3. Push the branch, then the tag on its last commit:

   ```sh
   git push origin develop
   git tag v0.1.0-beta.1
   git push origin v0.1.0-beta.1
   ```

4. *Release* waits for CI on exactly that commit, builds, installs and removes the result, signs it and makes the release. An early version is then live, also for installations that follow early versions. A finished version is a **draft**.
5. Finished version: check the draft, then publish it with *Set as the latest release* ticked. Publishing is what offers the update.

Early versions are for the people who try them: send them the link to the pre-release's page. It says what to download and what Windows will say.

## What to look at before publishing a finished version

- The run is green, and its installation job has no warning that surprises you.
- The draft holds the setup program, the portable zip, the `.udmapp` file, `udm-stable.release` and `SHA256SUMS`.
- On a real PC: setup, first start, and an update from the version before. The run cannot tell whether the windows look right, and it has administrator rights, which a person need not have.
- The notes read well. They are made from the commit subjects.

Anybody can check where a downloaded file was built:

```sh
gh attestation verify udm-0.1.0-setup.exe --repo ahmad-fatayerji/Universal-Distribution-Manager
```

## When something fails half way

*Re-run failed jobs* is always safe, for five days after the build. *Re-run all jobs* builds again, and is refused once the version is published.

| What failed | What to do |
|---|---|
| *May this be released?* | Read its last line. CI failed by bad luck: re-run CI, then this. A wrong tag or commit: delete the tag (`git push origin :refs/tags/vX` and `git tag -d vX`), correct, tag again. |
| *Build* or *Install and uninstall for real* | Nothing was released. A real fault: delete the tag, fix, tag again. |
| *Sign and release* | Nothing was published, or all of it. A draft left behind is made again. If the key does not fit, correct the secret or the variable and re-run **all** jobs: the public key is inside the programs. |
| *Offer it to who follows early versions* | The pre-release is published, but installations do not know it yet. Re-run, or do it from a PC: `./installer/publish-early.ps1 -Version 0.1.0-beta.1 -Repository ahmad-fatayerji/Universal-Distribution-Manager` |

A published release is not changed or replaced: release the next number. To withdraw an early version, delete its pre-release, which nobody can then download or update to, and publish a later one.

Push one tag at a time: GitHub starts nothing for more than three at once, and drops the middle one of three that wait for the same step. Two early versions at the same moment cannot mix: each has its files in its own release, and an older one never replaces a newer one in `early`.

## The release `early`

GitHub never counts a pre-release as the latest release, so installations cannot find one as they find a finished version. The workflow keeps a pre-release with the tag `early` that holds one small file, `udm-beta.release`: the signed description of the newest early version. The program itself is downloaded from the release of that version. Who follows early versions is offered the newer of that and the latest finished version. If the release `early` is ever damaged, delete it and run `publish-early.ps1` as above.

## Keys

Release signing is separate from device identities and sharing. To make a key, on a trusted computer:

```sh
cargo run --release -p udm-updater --bin udm-release-sign -- keygen D:/safe/udm-release.key
```

It writes the private key to the file and prints the public key. The variable takes the public key, the secret the file's content. Never commit it. The real key signs releases only, never a trial.

To rotate, set the variable to `old,new` and release with the old key in the secret; put the new key into the secret for later releases. Installations that skipped that one release do not trust the new key and need the setup program, so leave it as the newest for a while. A lost key cannot be recovered: users would have to run a new setup program.

A release's description (`udm-stable.release` or `udm-beta.release`) is one file: the signature and what it signs, so that the two can never be of different releases. `udm-release-sign sign ... --notes notes.txt` puts notes into the app's changelog and `--minimum a.b.c` makes older installations ask for the setup program; the workflow uses neither.

## Testing the updater

`cargo test -p udm-updater` covers signatures, both kinds of release, downloads and interrupted swaps. A complete update by the real program needs a build that trusts the test key; CI runs it too:

```sh
UDM_RELEASE_PUBLIC_KEY=8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c cargo test -p udm-updater --test real_updater -- --ignored
```

## Building locally

```powershell
./installer/build.ps1
```

Results are in `installer/out`. The script links the C runtime into the programs and refuses ones that need it installed, and builds for tests; to try the setup program with test builds, see `-BinDir` and `-ForTests`. The setup program is the built `udm.exe` with `udm-cli.exe` and `udm-updater.exe` compressed behind it and a BLAKE3 over all of it (`crates/setup`). Sign the finished setup program, not the programs going into it: packing refuses a signed `udm.exe`, and the installed `udm.exe` is written without the setup's signature.

Without a window, `setup.exe /S` installs and `udm.exe --uninstall /S` removes; `--delete-data` removes UDM's data as well. A silent uninstall goes on in a copy of the program, so its exit code only says that it started.

`installer/test-install.ps1` is the workflow's installation test. It changes the account it runs in: use it only on a computer that is thrown away.

## How an update is applied

Files are staged in `<program folder>.update`. A copy of the installed updater verifies the signature, size and both hashes again, keeps each old file, swaps in the new one and starts the app. It restores the old files if the app ends without confirming its start, or has not confirmed it after five minutes. `confirm_started` then tells the old version once (`RolledBack`), and `AvailableUpdate::failed_before` marks the failed one, so that the app does not install it again unasked. `updater.log` in that folder records the outcome.

If the computer loses power while files are swapped, the app learns of it at its next start (`Interrupted`) and runs the updater to restore the old version. If that happens in the moments between the swap and the confirmed start, *and* the new version cannot start at all, run the setup program, or by hand:

```powershell
& "$env:LOCALAPPDATA\Programs\UDM.update\udm-updater.exe" recover --install "$env:LOCALAPPDATA\Programs\UDM"
```

Updates never remove files that a newer release no longer ships. The updated app corrects the version in Windows' list of installed apps at its next start, so that a setup program knows what it replaces.
