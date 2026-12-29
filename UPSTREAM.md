# Imported sources

`desktop/` started as a partial import of another MIT-licensed Rust and egui client and has been developed here since. Whose code it was, the exact commit it came from and every licence are in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) and [`desktop/LICENSE`](desktop/LICENSE); names belong there and nowhere else ([naming rules](docs/naming.md)).

- Imported on 2026-12-27 in commit `2739897`: `src/`, `assets/`, `tests/`, `examples/`, the Cargo files, `build.rs`, `LICENSE` and `THIRD-PARTY-NOTICES.md`. All 336 imported files matched their originals then; every later change is ours.
- Changed here since: the Baileys backend, the whats-rs name, icon and design, separate profiles and updates, the notification sounds, and the packaging for Windows, Linux and macOS.
- Still used from upstream: the pinned UI crates in `desktop/Cargo.toml` and `desktop/Cargo.lock`.

When taking anything more from upstream, pin a full commit, check its licence files, keep our changes, and update the commit and notices in `THIRD_PARTY_NOTICES.md`. Never bring back the old Pidgin sounds (GPLv2).
