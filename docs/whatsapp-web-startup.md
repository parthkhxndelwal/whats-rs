# WhatsApp Web startup API behavior and whats-rs parity

Observed on 2026-12-29 from the public, unpaired `https://web.whatsapp.com/` bundle (revision `1061047659`, 19 scripts, no login or personal profile data). The minified modules were downloaded and inspected statically; no WhatsApp account was paired and no authenticated network capture was made. This is a behavioral comparison, not a claim of WhatsApp Web parity.

## What WhatsApp Web does at startup

The page starts by restoring local state before opening a chat socket: storage/models/crypto, cached AB props and event sampling, notifications/contacts, and the blocklist. It warms all LID/PN mappings from local storage, restores the opt-out list, and only then starts the backend.

### Login and `<success>`

- `WAWebGetClientPayloadForLogin` defaults to `{passive: false, pull: true}`. `passive` becomes `true` only when passive tasks are registered (pending receipts/pre-acks, missing prekeys, or a required AB-props sync). `WAWebClientPayload` adds `connectType WIFI_UNKNOWN`, `connectReason USER_ACTIVATED`, the WEB user agent, app/platform/version, `pushName`, `lc` (login counter), `connectAttemptCount`, `getDeviceInfo` fields (MCC/MNC, OS/version, manufacturer, device, locale, country, device type), and `webInfo.webSubPlatform`. `WAWebChatdLoginIdentity` prefers LID login according to the `prefer_lid_for_chatd_login` prop/gate and falls back to PN on a rejected LID login.
- `WAWebHandleSuccess` parses `t`, `companion_enc_static`, `lid`, `display_name`, `abprops` and `group_abprops` from `<success>`. It updates clock skew, the own LID and display name, executes registered passive tasks, sends the passive `active` IQ when passive mode was used, restores groups/contacts, and asks for a fresh AB-props sync when the `abprops` refresh id changed. It also force-refreshes media hosts (`mms4`) with a 1-second timeout.
- `WAWebOpenChatSocket` sends the login payload on either the resume or the full Noise handshake.

### Backend and sync bootstrap

`WAWebLaunchSocket` and `WAWebStartBackend` start the backend before the main socket stream is usable:

1. Load cached media hosts and restore important local metadata, then warm every LID/PN mapping again before starting the comms stream.
2. Register passive startup tasks. `WAWebRegisterPassiveTasks` uploads normal/PQ prekeys when the server lacks them and syncs AB props when local storage is after the first sync (or the external-beta dirty bit is set).
3. `WAWebSyncBootstrap.syncCriticalData` runs the account's critical startup sync:
   - sync own device list (`WAWebSyncDeviceAdvDeviceListJob`),
   - update privacy settings (`WAWebQueryPrivacySettingsJob`; MEX or the legacy `xmlns=privacy` IQ depending on `mex_get_privacy_settings_mode`, then disallowed lists), phone-number-sharing settings and the default disappearing mode (`WAWebQueryDisappearingModeJob`, a direct `xmlns=disappearing_mode` get IQ),
   - mark `critical_block` and `critical_unblock_low` app-state collections for sync, then read the default timer.
4. After critical data, it starts non-critical work: all group metadata (`w:g2 participating`), non-address-book contacts/device-list sync, own profile picture, blocklist/username refresh, regular/regular-low/regular-high app-state collections, and contact sync. `WAWebFetchAndUpdateBlocklistJob` uses the `w:blocklist` MEX protocol with `item-dhash` and understands match/mismatch/LID-migrated replies; the legacy `WAWebGetBlocklistJob` is the XML fallback. The blocklist fetch also learns LID/PN mappings and usernames from blocked contacts.
5. Progressive history-sync processing, status/contact/bootstrap restores and periodic tasks (`SYNC_AB_PROPS`, `SYNC_CONTACTS`, `SYNCD_SYNC_ALL_COLLECTIONS`, media host queries) run in the background. `WAWebAccountSyncJob` caches the privacy result for 3 seconds (`maxAge = 3000`).

## What whats-rs now does

The bridge keeps all WhatsApp-specific logic in `bridge/`. On socket open it runs `#startup` in `bridge/src/wa.ts`, with pure response parsing in `bridge/src/startup.ts`:

| Startup intent | Official Web call | whats-rs implementation |
| --- | --- | --- |
| AB props | `abt` hash refresh on connect, refresh-id sync after `<success>`; MEX delta support | One `xmlns=abt` `props` get with `protocol=1` and the saved `lastPropHash`; updates `lastPropHash`, emits `creds.update`, and applies the tctoken server props (`10518`, `9666`, `14303`). |
| Privacy settings | Privacy query during critical account sync; 3-second in-memory cache | One `fetchPrivacySettings(false)` per connection, normalized to string values; shared by the startup wave and the desktop `account` RPC for 3 seconds, then refreshed with `fetchPrivacySettings(true)`. `setPrivacy` updates the cache. `viewStatus`/played receipts still force a live privacy read for fail-closed receipt handling. |
| Default disappearing timer | Direct `xmlns=disappearing_mode` get during critical sync | One direct `xmlns=disappearing_mode` get per connection, cached for 3 seconds and shared with `account`; `setTimer` updates the cache. |
| Authoritative blocklist | Startup/critical blocklist fetch | One `sock.fetchBlocklist()` per connection in the startup wave; `fetchBlocklist` RPC, Status audience and startup share the in-flight read and publish one durable `blocklist` snapshot. |
| Own username | `FetchOwnUsernameOnPairing` after pairing | One `getUsername()` per linked session (persisted `username-v1` done mark, shared in-flight promise) instead of one per reconnect. |
| Own display name | `WAWebHandleSuccess` `display_name` | Raw `CB:success` listener applies `display_name` to `creds.me.name` before the open event. |
| Prekeys / passive active / key digest / media hosts | Passive key upload + `passive active` + media host force refresh | Baileys 7.3.1 performs prekey check/upload, sends `passive active`, digests the key bundle, and refreshes `media_conn` on `<success>`. |
| Presence | Availability sent when the Web client is visible/focused | Baileys marks offline on open (`markOnlineOnConnect: false`); the desktop sends the focus-based online/unavailable state. |

`makeWASocket` now sets `fireInitQueries: false`. Baileys' automatic `executeInitQueries` (`fetchProps`, `fetchBlocklist`, `fetchPrivacySettings`) was the source of duplicate blocklist and privacy requests alongside the bridge's own open handling. All startup reads catch their own errors and log only safe diagnostics, so one failed read cannot block the rest of the startup wave.

## Remaining differences and follow-ups

- **Login payload is inside Baileys.** The pinned 7.3.1 `generateLoginNode` hardcodes `passive: true`, uses a simplified desktop user agent, and always logs in with the PN username. It does not expose official device-info fields, `lc`, `connectAttemptCount`, LID-preferred login, or the official conditional passive flag. Fixing this needs an upstream Baileys change or a maintained patch; the bridge cannot alter it through the public socket configuration.
- **AB props protocol.** Baileys 7.3.1 only speaks the legacy `abt` hash query. Official Web now uses the MEX `GetExperimentConfig` protocol with `propsRefreshId`, delta updates, emergency `group_abprops` refresh ids and sampling configs. The bridge mirrors the legacy hash intent, not the MEX delta flow.
- **Blocklist and privacy protocols.** The pinned client uses legacy full-list/XML IQ shapes rather than MEX `dhash`/migration replies or `mex_get_privacy_settings_mode`; disallowed lists and phone-number-sharing settings are not fetched.
- **Account/device sync.** Own profile-picture resync, own device-list sync (`syncMyDeviceList`), contacts refresh/dirty sync, TOS update, newsletter/org bootstrap and periodic tasks are left to Baileys' event-driven handling (server dirty notifications, history notifications, blocked-collection retry) rather than scheduled by the bridge.
- **App-state bootstrap.** Baileys syncs all collections when the initial history notification arrives and retries blocked collections when an app-state key arrives. The bridge still forces a one-time `critical_unblock_low` full snapshot per account to recover legacy contact names (`#refreshNames`), which official Web does not do on every link. There is no explicit startup `critical_block` sync or periodic all-collections sync in the bridge.
- **Group/community queries.** `#loadGroups` calls `groupFetchAllParticipating` on every open, and the desktop also asks for `communities` on open, which sends another `w:g2 participating` query plus per-community `sub_groups` reads. Official Web refreshes group metadata once after critical sync. Consolidating these into one raw `w:g2` response and parsing both metadata and communities is the next worthwhile startup optimization.
- **Media-host timing.** Baileys awaits `refreshMediaConn()` inside `<success>` before emitting `connection.update open`; official Web starts it with a 1-second timeout and does not block the UI. A slow media-host reply can delay the bridge's open event.
- **Presence ordering.** Baileys sends `unavailable` on open before the desktop's focus state sends `available`. A focused startup can briefly emit both; official Web sends the current visibility state directly.
- **LID/PN warmup and contacts.** The bridge learns mappings from history/messages/contacts/groups into its local alias table, while official Web explicitly warms all LID/PN mappings before starting comms. No startup USync mapping warmup is issued by the bridge.

## Verification

Synthetic bridge checks only (`bridge/`):

- `npm run check` — passed.
- `npm run build` — passed; bundle startup handshake printed `baileys: 7.3.1`.
- `npm test` — passed; 280 tests (275 prior + 5 startup tests covering AB-prop/disappearing parsing, one startup wave shared with `account`, 3-second privacy refresh, single username lookup/error isolation, and the `<success>` display name).

No paired-device or live WhatsApp verification was performed for this change.
