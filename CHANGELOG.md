# Changelog

## [1.0.0] - 2026-12-29

whats-rs 1.0.0 is the first stable release of the rebuilt desktop app. It installs per user without administrator rights, keeps its own whats-rs-preview profile apart from legacy Dak data, and updates itself from inside the app. No paired-device or live WhatsApp verification is recorded for this build yet.

### New

- **A rebuilt desktop app:** A native Rust and egui client connected to WhatsApp through the bundled Baileys bridge, with chats, groups, communities, Status, calls, media, polls, stickers and search in one window.
- **Updates inside the app:** whats-rs checks for new stable releases, downloads the signed package automatically, and shows what changed before a single click restarts and installs it. No trip to GitHub required.
- **Windows installer and portable package:** The per-user installer places shortcuts and keeps your profile across updates and uninstalls. A portable ZIP is available for a self-contained folder you can carry with you.

### Improvements

- **Message notifications:** You can choose to play message sounds without desktop banners, and group mentions still use their own alert sound.
- **Linux packaging:** Linux archive and AppImage packaging scripts are included for local desktop smoke builds.

### Fixes

- **Media downloads and profile photos:** A forbidden media URL retries once through a refreshed upload, profile photos work across WhatsApp media subdomains, and null quotes are treated as no quote.
- **History sync status:** History sync progress is reported consistently across the bridge, protocol and desktop app.

### Misc

- Release packaging bundles the pinned candidate Baileys bridge; its candidate-only features are not live-verified.
- The package includes the complete notice, license and corresponding-source bundle; its disclosures are not legal clearance. The installer and executable are not Authenticode-signed yet, so Windows SmartScreen may warn.
- The legacy iced client remains available as its own historical release line; this release line covers the rebuilt desktop app.
