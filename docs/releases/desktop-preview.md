# whats-rs desktop preview (experimental, isolated, not published)

**Status:** Experimental Windows x64 preview. Desktop CI runs offline synthetic checks on PR/main. The [desktop release workflow](../../.github/workflows/desktop-release.yml), per-user installer, versioned portable ZIP layout and enabled in-app updater exist in the repository (see [release process](../release-process.md)); no release tag has been pushed or published, so there is no public desktop asset or installer yet. The legacy published executable still uses the iced client in `crates/dak`.

`desktop/` is the whats-rs desktop preview: a [partial upstream import](../../UPSTREAM.md) extended with a Baileys backend and separately built/packaged by `packaging/package-desktop.ps1`. It is excluded from the root Cargo workspace and `.github/workflows/windows.yml`, uses a separate `whats-rs-preview` profile, has no login/session transfer, and has in-app updates enabled with fail-closed Ed25519 verification of signed release manifests (see [release process](../release-process.md)). A restricted Settings > Files **Import Dak history** workflow can copy verified permanent plain text from a Dak archive into already locked direct chats (no sign-in, account or session transfer); imported rows are also seeded into the preview bridge raw cache through bounded, idempotent `seedRaw` batches, with a warning if raw seeding partially fails. Packaging produces a local ZIP with `whats-rs.exe`, `runtime/node.exe` (Node.js 26.3.1 x64), `bridge/`, `media/` and notice files; extract it and keep the sibling directories together.

Coverage and remaining gaps: [desktop Baileys port matrix](../desktop-port-matrix.md).

## What has been verified

All checks are local and synthetic; none contacted WhatsApp.

- **Source checkpoint:** `050cf06` for the synthetic test counts below; the QA package and soak evidence further down were built at earlier checkpoint `4236d05`.
- **Bridge:** `npm test` in `bridge/` passed **275** synthetic tests on the pinned npm Baileys `7.3.1` baseline, after the null-quote, HTTP 403 media retry and profile-photo host fixes. The isolated upstream candidate `cf8c754` is built and tested by `packaging/build-preview-bridge.ps1`; see [the candidate note](../BAILEYS.md#isolated-upstream-experiment).
- **Desktop preview:** `cargo test --locked --lib` in `desktop/` with isolated `DAK_DATA` passed **3,710** tests with **0 failures and 27 ignored**.
- **Legacy client:** `cargo test --locked -p dak` passed **264** tests with **0 failures and 6 ignored**.
- **Updater and signing tests:** `cargo test --locked --test update_flags` passed **3** tests; `node --test packaging/sign-update.test.mjs` passed **5** tests; and `./packaging/package-desktop-test.ps1` packaging tests passed.
- **Release tooling:** `node scripts/changelog/build.mjs --check` passed and `node --test scripts/changelog/lib.test.mjs scripts/release/release-tools.test.mjs` passed **7** tests (including the `changelog/` feed that drives the in-app update dialog); the current desktop tree passes **3,719** lib tests with **27** ignored.
- **Bridge send and media fixes:** a JSON `null` quote is treated as no quote; media downloads retry HTTP 403 once via `updateMediaMessage` and persist the refreshed raw message; profile-photo hosts allow `*.whatsapp.net` media subdomains while rejecting `a.whatsapp.net`, non-HTTPS URLs, credentials, ports and redirects.
- **Production check:** desktop `cargo check` passed.
- **Two-hour offline soak (prior fallback ZIP):** the earlier fallback local-smoke ZIP (SHA-256 `8cfad730…`) passed a two-hour offline soak: 7,201.7 s, 24 reconnects, peak 199.2 MiB, graceful shutdown and clean cleanup.
- **Latest QA package (candidate bridge):** built from the current tree at source checkpoint `4236d05` with candidate bridge directory `target/bridge-cf8c754135a4269d8e6b1438271685dc6ca113b4-db52c6ce-25db-42f5-a58e-708ad0d04eb6`:
  - ZIP: `D:\dak\target\qa-overnight\whats-rs-desktop-preview-windows-x64-local-smoke-only.zip`
  - ZIP SHA-256: `1817d71d96b1341fefdb5228e04d35fb1168cdf8aa8d812bec17410a5d1e5df6`
  - Snapshot executable SHA-256: `2cf8df6dbbf8d48daf19af4041de50daeb73d6c1041c176204bf83d0f44e160e`
  - Offline `hello`/`connect` smoke passed; quick soak passed in 5.7 s with 1 reconnect and peak 199.3 MiB.
  - Contains `LOCAL-SMOKE-ONLY.txt`, `desktop-crates/manifest.json` and `CRATE-NOTICES.md`: **0 explicit notice/source gaps** and **15 shipped disclosures** (that artifact predates the disclosures rename and records them under the legacy `legalReviewItems` key). This is a non-distributable local smoke artifact, not a release.
  - **Two-hour offline soak on this latest package passed:** loop 7,201.0 s (wrapper 7,221.1 s), 24 reconnects, combined working set 192.4 MiB initial / 193.7 MiB peak / 114.3 MiB final, graceful shutdown on Windows 10.0.26300.0, no diagnostics or failure, and cleanup with 0 leftover temp dirs/processes. Log: `C:\Users\parth\AppData\Local\Temp\opencode\soak-overnight-twohours-20261228-011411.log`.
- **Scope and bridge-build coverage:** explicit `@all`, local clear, durable message IDs via the bridge send journal and inbound `chats.lock` work on both bridge builds. Candidate-only features are chat favorites, synced keep-starred clear and remote `chats.clear`, community subgroup join, sticker favorite/recent events and `call-log.sync`. Unavailable in both builds: chat lock/unlock mutation, authoritative unlocked snapshot, motion-photo send helper, call-log clear/full sync and a favorites getter. The opt-in `--mcp` stdio transport has lock/disconnect/revocation checks and an audit log without content, but production reads are intentionally denied because authoritative unlock and archive permanence evidence are unavailable. Desktop proxy support accepts only an explicit `http://` HTTP CONNECT URL without credentials, validates `hello.proxy` before replay/connect, blocks startup for ambient/unsupported proxies and refuses direct previews/GIF/sticker imports/avatars in proxy mode. Durable send recovery covers `send`, `sendFile`, `sendContact`, `sendPoll`, `sendLocation`, `replyInteractive` and `postStatus`; Status posts keep stable client/wire IDs and a prepared JPEG retry. Migration raw seeding uses bounded, idempotent `seedRaw` batches with a warning on partial failure.
- **Not verified live:** no live WhatsApp or paired-device verification is recorded. WhatsApp pairing (QR or phone code), real messages, history sync, media, calls, communities, Status, migration, MCP, favorites, `@all`, subgroup join, clear, sticker sync and proxy operation remain unverified on devices.

## Reproducible PowerShell steps

Prerequisites: Windows x64, PowerShell 7, the `desktop/rust-toolchain.toml` toolchain, and Node.js **26.3.1 x64** on `PATH` (plus Visual Studio C++ tools, Windows SDK, CMake, and Perl for a local build).

```powershell
$env:DAK_DATA = Join-Path $env:TEMP "whats-preview-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $env:DAK_DATA | Out-Null
$env:FASTFRAME_EGUI_BIDI = '1'

# Pinned npm Baileys 7.3.1 baseline bridge and tests
cd bridge; npm ci; npm run build; npm test; cd ..
cd desktop; cargo test --locked --lib; cargo test --locked --test update_flags; cargo check; cargo build --locked --release; cd ..
cargo test --locked -p dak
node --test packaging\sign-update.test.mjs

# Isolated upstream candidate bridge (cf8c754...; used by release packaging via -AllowCandidateBridge and local QA)
# Writes target\bridge-<revision>\BAILEYS-PREVIEW.txt and runs bridge check/tests.
.\packaging\build-preview-bridge.ps1

# Packaging gate tests (candidate refusal/allow, smoke-only, notices, disclosures, fail-closed gap fixture)
.\packaging\package-desktop-test.ps1
# Default baseline ZIP (0 explicit notice/source gaps; includes notices, MPL sources, DISCLOSURES.md and README.md):
.\packaging\package-desktop.ps1 -OutputDirectory target\qa-preview
# Strict distribution ZIP with candidate-only features (candidate opt-in is explicit; default packaging refuses it):
.\packaging\package-desktop.ps1 -BridgeDist .\target\bridge-<revision> -AllowCandidateBridge -OutputDirectory dist\package
# Local smoke-only ZIP (non-distributable; accepts candidate bridges and synthetic smoke-only artifacts):
.\packaging\package-desktop.ps1 -BridgeDist .\target\bridge-<revision> -LocalSmokeOnly -OutputDirectory target\qa-preview
# Versioned portable ZIP + per-user installer + checksums (requires Inno Setup 6.3+; see docs/release-process.md):
.\packaging\assemble-desktop-release.ps1 -PackageZip dist\package\whats-rs-desktop-preview-windows-x64.zip -Version 1.0.0 -OutputDirectory dist\release -RequireCandidateBridge

# Optional packaged smoke and soak in an interactive Windows desktop session
$zip = 'target\qa-preview\whats-rs-desktop-preview-windows-x64-local-smoke-only.zip'
$hash = (Get-Content "$zip.sha256" -Raw).Split()[0]
.\packaging\smoke-desktop.ps1 -ZipPath $zip -ExpectedSha256 $hash
.\packaging\soak-desktop-preview.ps1 -ZipPath $zip -ExpectedSha256 $hash -TwoHours
```

`packaging/smoke-desktop.ps1` stages the ZIP, a synthetic `whats-rs-preview` profile, and an offline fixture bridge implementing `hello`, `connect`, `ack`, and `shutdown`; it requires an interactive desktop and cleans up its temporary profile/credential. `packaging/soak-desktop-preview.ps1` runs the packaged offline reconnect soak; omit `-TwoHours` for the quick soak.

## License/notice gate

Default distribution packaging is gated on objective notice/source completeness, not external-counsel sign-off. The locked desktop crate graph has **0 explicit notice/source gaps** (including the previously open `crc32c`, `oncemutex` and `openh264` notice/source items). `packaging/package-desktop.ps1` runs crate notice assembly with `-FailOnGaps`; explicit gaps reject packaging before a ZIP is published. With 0 gaps, default packaging produces `whats-rs-desktop-preview-windows-x64.zip` containing `README.md` (unofficial-client/WhatsApp trademark disclaimer), `desktop-crates/CRATE-NOTICES.md`, `desktop-crates/licenses/`, `desktop-crates/MPL-SOURCES/`, `desktop-crates/SOURCE-AVAILABILITY.md`, `desktop-crates/DISCLOSURES.md` and `desktop-crates/manifest.json` recording **15 shipped disclosures** (H.264/AVC source-build patent question, AAC/Symphonia patent question, SQLCipher/libtomcrypt/SQLite terms, OpenSSL notices, font/OFL and license-election items, build provenance and attribution/provenance items). The disclosures are documented and shipped; they are not a packaging blocker and are **not legal clearance or patent clearance**. A candidate bridge containing `BAILEYS-PREVIEW.txt` is refused by default unless `-AllowCandidateBridge` (strict distribution packaging used by the desktop release workflow; marker preserved, notice gate still enforced) or `-LocalSmokeOnly` (distinctly named, non-distributable smoke ZIP with `LOCAL-SMOKE-ONLY.txt` listing gaps and shipped disclosures) is passed. See [REPORT.md](../desktop-licenses/REPORT.md), [UPSTREAM-NOTICES.md](../desktop-licenses/UPSTREAM-NOTICES.md) and the [release process](../release-process.md). The legacy client's packaging scripts and workflow are unchanged apart from no longer publishing legacy releases on tags.

## Limitations

- **No public release yet:** no release tag has been pushed or published; desktop preview CI runs on PR/main, and the tagged release workflow, per-user installer, versioned portable ZIP with `whats-rs-portable.txt` marker, checksums and enabled updater exist in the repository, but no public desktop asset exists yet. `desktop/` remains outside the root workspace.
- **No live verification:** only synthetic tests and the offline simulated-bridge smoke/quick-soak/two-hour-soak evidence above; no paired-device or live WhatsApp check is recorded. Feature coverage and gaps are tracked in the [port matrix](../desktop-port-matrix.md).
- **Separate profile, no login transfer:** the preview uses its own `whats-rs-preview` profile namespace, single-instance channel, and archive credential scope; no default-client login, account or session is imported. The restricted Dak import copies only verified permanent text into already locked direct chats, retains an encrypted backup with an OS keyring key, and warns if raw-cache seeding partially fails.
- **Preview scope:** `--mcp` is opt-in via `--mcp` only and production reads are intentionally denied. In-app updates are enabled and require a published release signed by the release workflow (`checksums.txt.sig`, verified against the committed Ed25519 public key); no desktop release has been published yet. Candidate-only features require the isolated `cf8c754` bridge; release packaging includes it via explicit `-AllowCandidateBridge` after synthetic checks, but it has not been live-tested on devices. Unavailable features and remaining gaps are listed in the port matrix.
- **Packaging status:** explicit notice/source gaps are 0 and default packaging is gated on `-FailOnGaps`, shipping notices, MPL-2.0 sources and 15 disclosures (not legal clearance). Candidate bridges (`BAILEYS-PREVIEW.txt`) are refused unless `-AllowCandidateBridge` (strict release packaging) or `-LocalSmokeOnly` (non-distributable smoke ZIP) is passed; synthetic smoke-only artifacts still require `-LocalSmokeOnly`. This remains an experimental preview, not a public release or legal clearance.
- **Proxy limits:** only an explicit `http://` HTTP CONNECT proxy without credentials is accepted; ambient proxy environment variables or unsupported saved values block startup, bridge-side proxy requires exact Node 26.3.1 and Baileys 7.3.1, and calls/profile photos/link previews plus desktop direct preview/GIF/Signal-import/avatar fetches are disabled in proxy mode.
- **Upstream dependencies:** the crate still carries pinned upstream UI/modules/assets and its `desktop/Cargo.lock` graph; refreshing from upstream requires preserving the local Baileys backend, preview paths/branding, sound replacements, and notice changes in [UPSTREAM.md](../../UPSTREAM.md).
