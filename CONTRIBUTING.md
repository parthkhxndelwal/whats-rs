# Contributing to whats-rs

whats-rs is an unofficial client for personal use; read the [disclaimer](README.md#disclaimer). Features for bulk or automated messaging, scraping or watching people will not be accepted, nor will ways around view-once or other privacy settings.

Start with an [open issue](https://github.com/parthkhxndelwal/whats-rs/issues) or a [good first issue](https://github.com/parthkhxndelwal/whats-rs/labels/good%20first%20issue). For a larger change, comment with the workflow you want to support and how you’ll verify it. The issue’s acceptance criteria describe the expected behavior; mark any remaining gaps in your PR.

## Local setup

Use Windows x64 with Rust’s MSVC toolchain, Node.js 26 and PowerShell 7. See the [README](README.md#build-from-source) for setup and packaging. Start the development executable with a temporary profile:

```powershell
$env:DAK_DATA = Join-Path $env:TEMP ("whats-rs-dev-" + [guid]::NewGuid())
cd bridge
npm ci
npm run build
cd ../desktop
cargo run --locked
```

Use synthetic data for tests. Use a spare account only when a test needs pairing. Never upload profile directories, pairing codes, private chat contents or screenshots with real contacts.

## What to test

| Change | Entry points | Checks |
| --- | --- | --- |
| WhatsApp behavior | `bridge/src/wa.ts`, `bridge/src/convert.ts` | `npm run check`, `npm run build`, `npm test` from `bridge/` |
| Bridge contract | `bridge/src/protocol.ts`, `desktop/src/backend/baileys/` | Keep both sides in sync. Check older payloads and reconnects. |
| Storage or backend | `desktop/src/archive.rs`, `desktop/src/backend/` | `cargo test --locked --lib` from `desktop/` |
| UI and input | `desktop/src/ui/` | `cargo test --locked --lib` from `desktop/` and [synthetic screenshots](docs/screenshots/README.md) for visual changes |
| Packaging | `packaging/`, `desktop/packaging/` | `.\packaging\package-desktop-test.ps1`, `.\packaging\soak-desktop-preview.ps1 -FixtureOnly` |

Use the pinned Baileys version and its [official docs](https://baileys.wiki/) when changing protocol behavior. See [bridge compatibility](docs/BAILEYS.md) and the [device checklist](docs/DESKTOP-V1.md).

## Pull requests

Follow the [naming rules](docs/naming.md): no other app is named in branches, titles, commits or code.

Keep each PR focused on one outcome. Explain what changed for users, link its issue and list what you verified. For media or presence behavior, distinguish a synthetic test from a paired-device check. Link the [security policy](SECURITY.md) instead of filing a public issue for a vulnerability.
