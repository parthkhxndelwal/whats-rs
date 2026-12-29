# whats-rs desktop v1

Target: one linked account on Windows x64. A user should be able to leave the phone aside for routine direct and group conversations, recover from a network drop, and know when an action failed. Keep the single executable and measure app and bridge memory together against [the existing baseline](PERFORMANCE.md).

## Coverage audit

### Windows x64 RC1 verification

`dist/whats-rs.exe` (unsigned), SHA-256 `08B55BBAE57438DF4C18B37924B6A6042F81312C8484640F17D38EAB56F33B6C`. The isolated-folder smoke test passed for desktop startup, embedded bridge, database creation and clean shutdown. Startup working set was 79.4 MiB desktop plus 97.1 MiB bridge. This sample covers an unpaired profile only.

Bridge type check, 113 bridge tests, QR handshake and the UI interaction suite passed. Paired-device checks, clean-machine upgrade, real toast appearance, microphone/call interoperability and the two-hour soak remain open.

### Current tree synthetic checks (2026-12-28)

No paired-device, live WhatsApp, packaged build or soak verification is claimed for this update. Recorded synthetic results: bridge **268** tests passed on both the pinned npm Baileys 7.3.1 baseline and the isolated upstream candidate `cf8c754` built by `packaging/build-preview-bridge.ps1`; legacy `cargo test --locked -p dak` passed **262** tests (0 failed, 6 ignored); desktop preview `cargo test --locked --lib` passed **3,696** tests (0 failed, 27 ignored); desktop `cargo check` passed.

Candidate: `1.0.0-rc.2`, Baileys 7.3.1. See [the compatibility notes](BAILEYS.md). Edits, mentions, voice notes, animated messages, live contact updates and sender photos are implemented. Open device checks below still require paired accounts.

Already wired: QR and phone-code linking, history, search, text, quotes, forwarding, reactions, star/pin, deletion, images, MP4 and documents, receipts, presence, mute/archive/pin chat, profiles, blocking, privacy, disappearing-message controls, native notifications, app lock and calls. Verify these on devices before promising reliability.

| Area | Evidence and gap | Decision |
| --- | --- | --- |
| [Chat management](https://baileys.wiki/messaging/chat-management) | `ui/view.rs` offers Mark read and the local Mark unread reminder; `wa.ts` sends receipts and modifies archive/mute/pin. | V1 |
| [Message actions](https://baileys.wiki/messaging/message-actions) | `wa.ts` emits incoming edits and `main.ts`/`engine.rs` wire editing own text. | V1: own text |
| [Media](https://baileys.wiki/messaging/media-messages) | `convert.ts` distinguishes voice/audio and stickers. Voice note record/preview/send is wired; sticker composition is still missing. | V1: voice; later: stickers |
| [Sending](https://baileys.wiki/messaging/sending-messages) | Structured group mentions are wired; contact card and location composer are missing. Incoming contact names are not full address cards. | V1: mentions; later: sharing |
| [Groups](https://baileys.wiki/features/groups) | Create, list members and leave exist. No desktop participant management, invite management or group settings editor found. | Next release |
| [Interactive messages](https://baileys.wiki/messaging/interactive-messages) | `convert.ts` keeps poll title and skips vote updates. No poll creation, voting or tally UI. | Next release |
| [History](https://baileys.wiki/advanced/history-sync) | Local history and initial sync exist. No explicit older-history request found in `wa.ts`. | V1: explain local boundary; later: backfill |
| View once | `convert.ts` deliberately returns a hidden marker; README and UI keep view-once phone-only. | Preserve protection, keep wording accurate |
| [Calls](https://baileys.wiki/calls/overview) | Existing call manager uses the bundled FFmpeg/FFplay. No echo cancellation or remote group video rendering documented. | V1: test and disclose limits |
| [Stories](https://baileys.wiki/features/broadcasts-stories), [channels](https://baileys.wiki/features/newsletters) | `wa.ts` filters broadcasts and newsletters. No dedicated community management, business catalog, labels or shared theme controls found. | Defer |

This plan was written for the first client, removed after 1.0.0; Rust paths below are relative to its `crates/dak/src`; TypeScript paths to `bridge/src`. For each new action update both protocol definitions, `main.ts`, `wa.ts`, `engine.rs`, storage as needed, and UI. Add bridge contract and Rust interaction tests alongside each change.

## Delivery order

### 1. Trust and recovery — first beta gate

- [ ] Use two spare accounts and a group. Link by QR and code separately, restart, disconnect, receive messages while offline, then reconnect. Compare IDs, order, unread counts and notifications with the phone. Replayed history must never notify as new.
- [ ] Interrupt text and file sends before and after acknowledgement. Reconcile by message ID before retry. Require a visible pending, confirmed or failed state; preserve failed content. Verify one recipient copy after recovery.
- [ ] Check lock-screen notification privacy, disappearing content after restart, logout and relinking to another account. Block release on stale account data, private content exposure or silent message loss.
- [x] Implement Mark unread in the chat menu. The stored value `-1` represents a reminder and never enters receipt counts. Marking the active chat closes it to avoid immediate auto-read. Opening it clears the reminder.
- [ ] Verify on linked devices: mark in both directions, reopen, reject a change while disconnecting and receive a new message. Check that reminders never generate old receipts or undo read ticks.

### 2. Everyday messaging — feature freeze

- [ ] Edit own text in place using the original key. Handle server rejection without losing the original, reconcile the echoed edit, refresh search and chat preview. Verify one row, unchanged unread count and correct text after restart.
- [ ] Add group member completion for `@`, send participant identifiers and render incoming names. Test duplicate names, removed members, pasted plain text and replies. Confirm the intended account receives the mention.
- [ ] Record, preview, cancel and send a voice note; verify playback both directions on phone and desktop. Handle denied microphone access, missing media tools and concurrent calls. Remove temporary recordings on cancel and completion. Keep ordinary file attachment available.
- [ ] Show when local history ends and give a clear phone fallback for unsupported content. Label view-once and poll limitations accurately in README and UI.

### 3. Public release gate

- [x] Opt-in MCP search/read is scoped to one approved chat, denied while locked or disconnected, revocable and audited without message content. Writes are disabled.
- [ ] Run `npm run check` and `npm test` in `bridge`, then `cargo test` at root. Review ignored tests. Run the live QR check separately and repeat the device matrix on the packaged executable.
- [ ] On clean Windows x64, test first launch, upgrade with existing history, restart and logout. Test incoming/outgoing calls with media tools installed and graceful failure without them. Verify chat remains usable in both cases.
- [ ] Run a two-hour mixed chat/media/call soak. Record combined idle and peak memory, recovery after calls, crashes and duplicate events. Investigate sustained growth against `PERFORMANCE.md`. Record build ID, Windows version and pass/fail evidence without account details. Publish known dependencies and signing status.

Ship only after all v1 checks pass or scope changes are explicitly documented. Current synthetic status: bridge 268 tests passed on both the pinned npm Baileys 7.3.1 build and the isolated candidate `cf8c754`; legacy `cargo test --locked -p dak` passed 262 tests (6 ignored); desktop preview `cargo test --locked --lib` passed 3,696 tests (27 ignored); desktop `cargo check` passed. No live account, paired-device verification, packaged build or soak is recorded for this tree.
