# Changelog

## [1.0.0] - 2026-12-29

whats-rs 1.0.0 is the first stable release of the rebuilt desktop app. It comes for Windows, Linux and Apple silicon Macs, and keeps its own whats-rs-preview profile apart from legacy Dak data. The Linux and macOS builds are new and have not been tried with a linked account yet.

### New

- **A rebuilt desktop app:** A native Rust and egui client connected to WhatsApp through the bundled Baileys bridge, with chats, groups, communities, Status, calls, media, polls, stickers and search in one window.
- **The whats-rs look:** A new default theme brings back the original colours, Roboto, Google icons, wallpaper, bubbles and slim title bar. Other themes still work, and you can make your own.
- **Updates inside the app:** The Windows installer and the Linux AppImage check for new stable releases, download the signed package and show what changed before one click restarts and installs it. Other copies tell you when a release is out.
- **Downloads for three systems:** A per-user Windows installer and portable ZIP, a Linux AppImage and archive, and a macOS disk image for Apple silicon.

### Improvements

- **Message notifications:** You can choose to play message sounds without desktop banners, and group mentions still use their own alert sound.
- **Quicker, quieter start:** The bridge asks WhatsApp for the same things WhatsApp Web does when it starts, and only once each.
- **Touchpad scrolling:** Scrolling with a Windows touchpad moves at a calmer speed.
- **Settings layout:** Titles, headings and rows line up on one edge.

### Fixes

- **Names instead of numbers:** Chat previews and quoted replies name the people a message mentions instead of showing a long number.
- **Media downloads and profile photos:** A forbidden media URL retries once through a refreshed upload, profile photos work across WhatsApp media subdomains, and null quotes are treated as no quote.
- **History sync status:** History sync progress is reported consistently across the bridge, protocol and desktop app.

### Misc

- Release packaging bundles the pinned candidate Baileys bridge; its candidate-only features are not live-verified.
- The package includes the complete notice, license and corresponding-source bundle; its disclosures are not legal clearance. The Windows files are not Authenticode-signed and the macOS app is not notarized, so both systems may warn before the first launch.
- On Linux and macOS, calls and some videos need FFmpeg installed on the system.
- On Linux, whats-rs needs a keyring service such as GNOME Keyring or KWallet to store the key to its message archive.
- The legacy iced client remains available as its own historical release line; this release line covers the rebuilt desktop app.
