# Names and branding

The product is **whats-rs**. Everything we write uses that name and nobody else's.

- **Do not name other apps or their authors** in branches, commits, pull requests, issues, release notes, code, comments or docs. Describe the change itself: "Add release pipeline and update dialog", not "Add *Someone*-style release pipeline". The same goes for the tools used to write a change.
- **Licences are the exception.** Copyright lines and origins of imported code must stay, in [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md), [`desktop/THIRD-PARTY-NOTICES.md`](../desktop/THIRD-PARTY-NOTICES.md), the `LICENSE` files, asset source lists and `docs/desktop-licenses/`. Never remove a credit from them.
- **Names we need are fine:** dependencies and their addresses in Cargo and npm files, Baileys, which the bridge is built on, and WhatsApp and Meta where the app's purpose or the [disclaimer](../README.md#disclaimer) requires them.

## Icon

The whats-rs mark is two speech bubbles on a pine square: [`desktop/assets/brand/icon.svg`](../desktop/assets/brand/icon.svg). Every other copy is drawn from it:

| Where | File |
| --- | --- |
| Window, taskbar, tray, empty chat | `desktop/assets/brand/icon.svg` |
| Notifications, macOS Dock | `desktop/assets/brand/icon.png` |
| Windows executable and installer | `desktop/assets/brand/icon.ico`, `desktop/packaging/windows/whats-rs.ico` |
| macOS app | `desktop/packaging/macos/icon-1024.png` |

Change them together, and do not use another app's icon, even as a placeholder.
