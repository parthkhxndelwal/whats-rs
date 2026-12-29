# Third-party notices

whats-rs is released under the MIT License (see [`LICENSE`](LICENSE)).

## Shipped in the current standalone executable

The current standalone Windows executable redistributes the following
third-party components:

| Component | Version | License | License text |
|---|---|---|---|
| Node.js (bundled runtime) | 26.3.1 | MIT and third-party licenses | [`licenses/Node.js-LICENSE.txt`](licenses/Node.js-LICENSE.txt) |
| FFmpeg (bundled programs and shared libraries) | 8.1.3 | LGPL-3.0-or-later | [`licenses/FFmpeg-LICENSE.txt`](licenses/FFmpeg-LICENSE.txt) |
| emojibase-data (emoji keywords) | 18.0.0 | MIT | [`licenses/emojibase-data-LICENSE.txt`](licenses/emojibase-data-LICENSE.txt) |
| Baileys | 7.3.1 | MIT | [`licenses/Baileys-LICENSE.txt`](licenses/Baileys-LICENSE.txt) |
| baileys-voip | 0.1.3 | MIT | [`licenses/baileys-voip-LICENSE.txt`](licenses/baileys-voip-LICENSE.txt) |
| node-datachannel | 0.33.7 | MPL-2.0 | [`licenses/node-datachannel-LICENSE.txt`](licenses/node-datachannel-LICENSE.txt) |

FFmpeg is unmodified and runs as separate programs. It is the `lgpl-shared`
Windows build pinned in `packaging/fetch-ffmpeg.ps1`, made by
[BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds), whose scripts and
the [FFmpeg source](https://github.com/FFmpeg/FFmpeg/tree/945159fc5b) it was
built from are public. The files are unpacked to `bundles\<id>\media` in the
profile, where they can be replaced; `FFMPEG_PATH` and `FFPLAY_PATH` select
others. The LGPL refers to the [GPL](licenses/GPL-3.0.txt), which is included too.

`bridge/dist/bridge.mjs` also contains code bundled from the npm dependencies
listed in `bridge/package-lock.json`, and Node.js itself contains the libraries
listed in `licenses/Node.js-LICENSE.txt`. Their license files are available in
the respective packages under `bridge/node_modules/`.

Rust dependencies are statically linked into the executable; their licenses are
recorded in `desktop/Cargo.lock` and can be listed with `cargo metadata` or
`cargo deny`. Fonts (Roboto) are licensed under the SIL Open Font License 1.1; see
`desktop/assets/fonts/Roboto-OFL.txt`.

If you redistribute a modified build, keep these notices and license texts with
it.

## `desktop/` preview package — not in the current standalone executable

`desktop/` is a partial import of [ZapFast](https://github.com/crmne/zapfast), built and packaged only by the opt-in preview scripts (`packaging/package-desktop.ps1`; see the [desktop preview notes](docs/releases/desktop-preview.md) and [`UPSTREAM.md`](UPSTREAM.md)). It is not part of the current standalone executable. **None of the sources, sounds, fonts, icons, emoji data, or demo media listed below are part of the current standalone executable.** Keep this attribution, and the applicable license text, with any build or redistribution that includes them.

| Component | Where in this repository | License | License text |
|---|---|---|---|
| ZapFast sources (partial import, commit `3e8b8629f231a0fcf161ad3fec517b315b9c02c4`) | `desktop/` | MIT, Copyright (c) 2026 Carmine Paolino | [`desktop/LICENSE`](desktop/LICENSE) |
| Notification sounds (`receive.wav`, `alert.wav`) and generator (`generate.py`) | `desktop/assets/sounds/` | MIT, Copyright (c) 2026 Parth Khandelwal — original whats-rs effects, not upstream ZapFast or Pidgin | [`LICENSE`](LICENSE) (root MIT) and [`desktop/assets/sounds/README.md`](desktop/assets/sounds/README.md) |
| Unicode CLDR 49 emoji keywords (`keywords-en.tsv`) | `desktop/assets/emoji/` | Unicode License, version 3 | [`desktop/THIRD-PARTY-NOTICES.md`](desktop/THIRD-PARTY-NOTICES.md) (full text) |
| Material Symbols, Copyright Google LLC | `desktop/assets/icons/` (which symbol each file is: [`README.md`](desktop/assets/icons/README.md)) | Apache License 2.0 | [`desktop/assets/icons/APACHE-2.0.txt`](desktop/assets/icons/APACHE-2.0.txt) |
| Lucide icons and Feather-derived icons, in the chat wallpaper (`wallpaper.svg`) | `desktop/assets/` | ISC (Lucide) and MIT (Feather-derived icons) | [`desktop/assets/icons/LICENSE.txt`](desktop/assets/icons/LICENSE.txt) |
| Roboto (Regular, Medium and Bold) | `desktop/assets/fonts/`, compiled into the app | SIL Open Font License 1.1 | [`desktop/assets/fonts/Roboto-OFL.txt`](desktop/assets/fonts/Roboto-OFL.txt) |
| Inter license notice | `desktop/assets/fonts/Inter-LICENSE.txt` | SIL Open Font License 1.1 | [`desktop/assets/fonts/Inter-LICENSE.txt`](desktop/assets/fonts/Inter-LICENSE.txt) |
| Noto Color Emoji (`NotoColorEmoji.ttf`) | `desktop/assets/fonts/` | SIL Open Font License 1.1 | [`desktop/assets/fonts/NotoColorEmoji-LICENSE.txt`](desktop/assets/fonts/NotoColorEmoji-LICENSE.txt) |
| Demo media and fixtures | `desktop/assets/demo/` | CC0 1.0 / public domain; Spotifast logo MIT | [`desktop/assets/demo/SOURCES.md`](desktop/assets/demo/SOURCES.md) (per-file sources and changes) |

Historical attribution: upstream ZapFast snapshot `3e8b8629f231a0fcf161ad3fec517b315b9c02c4` previously shipped Pidgin 2.14.14 `receive.wav` and `alert.wav` under GPLv2. Those files have been replaced by the original whats-rs effects above. The historical notice and full GPLv2 text are kept in [`desktop/THIRD-PARTY-NOTICES.md`](desktop/THIRD-PARTY-NOTICES.md#pidgin-notification-sounds-historical) and at the [pinned upstream commit](https://github.com/crmne/zapfast/blob/3e8b8629f231a0fcf161ad3fec517b315b9c02c4/THIRD-PARTY-NOTICES.md#pidgin-notification-sounds). No Pidgin/GPLv2 sounds remain in the tree; do not reuse the old Pidgin WAVs in a whats-rs build. The CLDR keywords and other desktop asset notices keep their own terms as described in [`desktop/assets/emoji/README.md`](desktop/assets/emoji/README.md) and the license files above. Per `desktop/assets/demo/SOURCES.md`, demo media is compiled only with ZapFast's `demo` feature; it is still present in this source tree. Desktop Rust crate dependencies are recorded in `desktop/Cargo.lock` and individually inventoried in the opt-in preview package: `packaging/package-desktop.ps1` places generated `desktop-crates/CRATE-NOTICES.md`, `desktop-crates/DISCLOSURES.md`, `desktop-crates/SOURCE-AVAILABILITY.md`, `desktop-crates/manifest.json`, `desktop-crates/licenses/` and `desktop-crates/MPL-SOURCES/` inside the staged preview ZIP. The locked graph has 0 explicit notice/source gaps; the 15 shipped patent/attribution/provenance disclosures are not legal clearance. The packaged root `README.md` carries the unofficial-client/WhatsApp trademark disclaimer (see [`README.md`](README.md#disclaimer)).
