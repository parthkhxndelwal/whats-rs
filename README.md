<div align="center">
  <img src="desktop/assets/brand/icon.svg" width="88" alt="">
  <h1>whats-rs</h1>
  <p><strong>An unofficial, independent desktop client that works with WhatsApp.</strong><br>
  Built in Rust for Windows, macOS and Linux. Not affiliated with WhatsApp or Meta.<br>
  Native interface. Searchable local history. Light, dark and custom themes.</p>

  [![Desktop checks](https://github.com/parthkhxndelwal/whats-rs/actions/workflows/desktop-preview.yml/badge.svg)](https://github.com/parthkhxndelwal/whats-rs/actions/workflows/desktop-preview.yml)
  [![Latest release](https://img.shields.io/github/v/release/parthkhxndelwal/whats-rs?color=1674d1)](https://github.com/parthkhxndelwal/whats-rs/releases/latest)
  [![License: MIT](https://img.shields.io/badge/license-MIT-21c063)](LICENSE)

  **[Download](https://github.com/parthkhxndelwal/whats-rs/releases/latest) · [Get started](#get-started) · [Build from source](#build-from-source) · [Contribute](#contribute)**
</div>

![The dark theme: a chat list beside a conversation with a photo, a document, voice messages, a quoted reply and a link preview](docs/screenshots/chat-dark.png)

Chat, call, share files and find the address someone sent last month. **whats-rs** is a native desktop app: no browser engine, and synced conversations stay on your computer, where you can search them offline.

> [!WARNING]
> **Unofficial and unsigned.** This is not an official WhatsApp app. WhatsApp's terms restrict unofficial clients, and it may limit or ban accounts that use them. Use a spare account and decide for yourself whether to accept that risk. Read the [disclaimer](#disclaimer) first.

## What this project is for

whats-rs is a free, open source, non-commercial project to learn how far a small native interface can go, and to let people use **their own** account and read **their own** messages on their own PC.

- **You link it yourself.** It connects as a linked device that you approve on your phone and can remove there at any time.
- **It is for personal conversations.** It has no features for bulk or scheduled messages, scraping, or watching other people, and changes that add them will not be accepted.
- **It respects what senders chose.** View-once messages stay on the phone.
- **It goes by its own name.** Please do not present this project, or a fork of it, as an official WhatsApp or Meta product.

## Get started

Download the file for your system from the [latest release](https://github.com/parthkhxndelwal/whats-rs/releases/latest):

| System | File | Notes |
| :--- | :--- | :--- |
| **Windows 10 or 11** (x64) | `…-windows-msvc-setup.exe`, or the portable `.zip` | Installs for you only, without administrator rights. SmartScreen may warn: choose **More info → Run anyway**. |
| **macOS 11 or later** (Apple silicon) | `…-macos-arm64.dmg` | Not notarized. If macOS blocks it, allow it under **System Settings → Privacy & Security**. |
| **Linux** (x64, glibc 2.39 or later) | `….AppImage`, or the `.tar.gz` | Make the AppImage executable, then open it. |

Then, in WhatsApp on your phone, open **Linked devices → Link a device** and scan the QR code, or pair with your phone number.

Calls and some videos use [FFmpeg](https://ffmpeg.org). The Windows downloads include it. On macOS run `brew install ffmpeg`; on Linux install `ffmpeg` with your package manager. On Linux whats-rs also needs a running keyring service (GNOME Keyring or KWallet), which most desktops have. Everything else each download needs is inside it.

The Linux and macOS downloads are new: each one is started automatically before a release, but has not yet been tried with a linked account. `checksums.txt` in each release lists every file's SHA-256.

## Everyday conversations

| | What you can do |
| :--- | :--- |
| **Text** | Write `*bold*`, `_italic_`, `~struck~`, code, lists and quotes, or select words for the format bar. Type `:laugh` to pick an emoji. |
| **Read receipts** | Open **Message info** to see who received, read or played what you sent, and when. |
| **Messages** | Quote a reply, edit your own text, react, forward, or mark a chat unread for later. |
| **Groups** | Mention someone with `@`, pin the meeting point and see who wrote each message. |
| **Media** | Share photos, videos and documents. Record a voice note and preview it before sending. |
| **Updates** | Right-click a contact's status and choose **Mute**. Expand **Muted updates** and right-click to **Unmute**. Opening a muted update marks it viewed locally without sending a read receipt. This setting is separate from chat notifications and saved per account on this computer. Baileys 7.3.1 doesn't expose WhatsApp's muted-status list, so phone changes don't sync yet. |
| **Presence** | See typing, recording, online and last seen when a contact shares them. |
| **Notifications** | See the sender’s picture when available. Group alerts fall back to the group picture. App lock hides message previews and faces. |

| Light theme | Search |
| :---: | :---: |
| ![The same conversation in the light theme](docs/screenshots/chat-light.png) | ![Search results grouped into chats, messages and contacts](docs/screenshots/search.png) |

*Screenshots show the app's offline demo, with made-up chats and [freely licensed pictures](docs/screenshots/README.md).*

### Where your data lives

Messages and the linked-device session stay on your computer, in the `whats-rs-preview` profile folder of your account. Local history covers what has synced to this device; use your phone for older messages and view-once content.

The message archive is encrypted with a key in your system's keyring. The linked-device session beside it is not, so protect your computer account and disk, and keep the profile folder out of shared backups, bug reports and source control.

## Inside whats-rs

The interface is drawn with [egui](https://github.com/emilk/egui) on the GPU. A bundled Node.js process handles WhatsApp through [Baileys](https://github.com/WhiskeySockets/Baileys), so a Baileys update stays inside the bridge. The two exchange newline-delimited JSON over stdio.

```mermaid
flowchart LR
    UI["Rust · egui"] <--> Engine["Rust backend"]
    Engine <--> DB[("Encrypted SQLite")]
    Engine <-->|stdio| Bridge["Node · Baileys"]
    Bridge <--> WA["WhatsApp"]
```

| Start here | For |
| --- | --- |
| [Desktop UI](desktop/src/ui) | Chat list, conversation, settings and themes |
| [Backend](desktop/src/backend) · [Archive](desktop/src/archive.rs) | Sending, reconnects and local history |
| [Bridge](bridge/src/wa.ts) · [Protocol](bridge/src/protocol.ts) | WhatsApp events and the TypeScript ↔ Rust contract |
| [Changelog](CHANGELOG.md) · [Release process](docs/release-process.md) | What changed, and how releases are built and signed |
| [Baileys notes](docs/BAILEYS.md) · [Port matrix](docs/desktop-port-matrix.md) | Compatibility, coverage and remaining gaps |

## Build from source

Install [Rust](https://rustup.rs) (rustup fetches the pinned toolchain) and **Node.js 26**. On Windows you also need the MSVC build tools and **PowerShell 7**. On Linux:

```bash
sudo apt install libpipewire-0.3-dev clang libclang-dev libasound2-dev
```

Then, from the repository root:

```bash
cd bridge
npm ci
npm run build
npm test
cd ../desktop
cargo test --locked --lib
cargo run --locked --release --bin whats-rs
```

`cargo run --locked --features demo --bin whats-rs -- --demo` opens the offline demo without an account.

| Package | Command |
| --- | --- |
| Windows ZIP | `.\packaging\package-desktop.ps1` |
| Linux archive, then AppImage | `packaging/linux/package.sh`, `packaging/linux/appimage.sh` |
| macOS disk image | `desktop/packaging/macos/package.sh` |

| Variable | Purpose |
| --- | --- |
| `DAK_DATA` | Use a separate local profile for testing |
| `DAK_BRIDGE` / `DAK_NODE` | Use a different `bridge.mjs` or Node.js |
| `FFMPEG_PATH` / `FFPLAY_PATH` | Use your own FFmpeg and FFplay |

## Contribute

New here? Pick a [good first issue](https://github.com/parthkhxndelwal/whats-rs/labels/good%20first%20issue) or browse the [feature backlog](https://github.com/parthkhxndelwal/whats-rs/issues?q=is%3Aissue%20is%3Aopen%20label%3A%22whatsapp-web-parity%22). The [contributor guide](CONTRIBUTING.md) maps the code and test commands. For vulnerabilities, use [private security reporting](SECURITY.md).

[Report a bug](https://github.com/parthkhxndelwal/whats-rs/issues) with your system and version, steps to reproduce and a fictional example. Keep personal logs, phone numbers, QR codes and session files private.

For a pull request, run the checks above. Mirror [bridge contract](bridge/src/protocol.ts) changes in the [Rust backend](desktop/src/backend) and add a regression test. For visual changes, include [demo screenshots](docs/screenshots/README.md).

## Disclaimer

> This project is not affiliated, associated, authorized, endorsed by, or in any way officially connected with WhatsApp, Meta Platforms, Inc., or any of their subsidiaries or affiliates. The official WhatsApp website is [whatsapp.com](https://www.whatsapp.com). "WhatsApp" as well as related names, marks, emblems and images are registered trademarks of their respective owners. They are used here only to say what this software works with.
>
> The maintainers of whats-rs do not in any way condone the use of this application in practices that violate the [Terms of Service of WhatsApp](https://www.whatsapp.com/legal/terms-of-service). You are responsible for how you use it, for following those terms and the laws that apply to you, and for anything that happens to your account.
>
> Use at your own discretion. Do not spam people with this. We discourage any stalkerware, bulk or automated messaging usage.

The software is provided "as is", without warranty of any kind, and its authors are not liable for claims or damages arising from it, as set out in the [MIT License](LICENSE).

The connection to WhatsApp is made by [Baileys](https://github.com/WhiskeySockets/Baileys), a separate open source project. This disclaimer is based on theirs. Its maintainers are not responsible for whats-rs.

**Rights holders:** if something here concerns you, please [open an issue](https://github.com/parthkhxndelwal/whats-rs/issues) or use [private reporting](https://github.com/parthkhxndelwal/whats-rs/security/advisories/new) for anything confidential. Reports are taken seriously and will be looked at promptly.

## License and credits

[MIT](LICENSE) © 2026 Parth Khandelwal · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Roboto](desktop/assets/fonts/Roboto-OFL.txt)

The MIT License covers this project's code. It grants no rights to the names, trademarks or artwork of others.

The app in `desktop/` includes third-party MIT-licensed code, credited in the [third-party notices](THIRD_PARTY_NOTICES.md). Every download includes the notices of what it is built from, with sources for the MPL-2.0 parts. Imported assets keep their own licenses (Unicode CLDR emoji keywords, Material Symbols, Lucide/Feather icons, Roboto, Inter and Noto Color Emoji fonts, demo media). The notification sounds under `desktop/assets/sounds` are original whats-rs effects under the root [MIT License](LICENSE), not Pidgin files; historical Pidgin attribution is retained in the notices. See [Third-party notices](THIRD_PARTY_NOTICES.md) and the [desktop preview notes](docs/releases/desktop-preview.md).
