# Working on UDM

Differential distribution and version management for large folders. Rust + GPUI, Windows first.
Read `PROJECT_SPEC_UDM.md` for *what*, `docs/ARCHITECTURE.md` for *how* and `docs/design/MASTER.md` before touching the UI.

## Rules

- **Data safety first.** User files change only through `udm-transactions`. Everything read from a patch, peer or manifest is untrusted: decode with the bounded decoders in `udm-core`, validate, then use. Open files below a user folder only through `udm_platform::SafeRoot`.
- **Content is identity, everything else is a claim.** Never derive "newer" from hashes, sizes, counts, folder names or file times. Unknown versions are shown as "Unknown version". A date is always shown with what it is (Released, Shared, First seen, Installed, Last scanned).
- **No panics on external input.** `unwrap`/`expect` only in tests or where an invariant is stated in the message. Use `udm_core::Error` with the right `ErrorKind`; the UI derives its wording from the kind.
- **Bound everything**: memory, queues, counts, decompression. Stream files. Check `ctx.check()?` at least once per chunk.
- **Local first in the UI.** Patches and versions on this PC are the app; friends and groups stay in the background. A screen that feels full is wrong (`docs/design/MASTER.md`, "The rules against clutter").
- **Plain language in the UI.** "Update", "Check files", "Friend", "Free up space". Never manifest, hash, chunk, delta or BuildId outside *Advanced* and diagnostics.
- **Never execute received content.** Never touch DRM, licensing or anti-cheat components.
- Small modules, clear names, comments that explain *why*. No speculative abstraction, no dead code, no TODOs left behind.

## Commands

```sh
cargo test -p <crate>                 # test one crate
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run -p udm-app -- --demo        # the app with sample data, touching nothing
```

The toolchain is pinned in `rust-toolchain.toml`. Tests use `udm_core::testkit` for fixtures and never write outside temporary folders.

## Git

Gitflow: `main` holds releases, work happens on `feature/*` branches from `develop` and is merged back with a merge commit. Conventional commit subjects (`feat(manifest): …`).
