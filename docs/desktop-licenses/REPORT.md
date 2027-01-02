# Desktop Windows dependency license inventory

**Status:** Inventory generated from the locked Cargo metadata for `x86_64-pc-windows-msvc`. **This is not legal clearance and does not establish release compliance.** The engineering notice/source bundle for the locked graph is complete with **0 explicit notice/source gaps** (`-FailOnGaps` passes). Default packaging is gated on objective notice/source completeness (`-FailOnGaps`), not on external-counsel sign-off; the 15 residual patent/attribution/provenance disclosures are shipped in `desktop-crates/DISCLOSURES.md` and `manifest.json` and are not legal clearance.

No build, link, test, or packaging command was run for this inventory. It was produced offline from `desktop/Cargo.lock`, `desktop/Cargo.toml`, locked Cargo metadata, the local Cargo source cache, and read-only inspection of cached package files.

**Implementation update:** [`packaging/desktop-crate-notices.ps1`](../../packaging/desktop-crate-notices.ps1) assembles cached crate notices, the verified pinned upstream texts in [`upstream-sources.json`](upstream-sources.json), exact MPL-2.0 `.crate` archives plus extracted sources and a source availability notice, `DISCLOSURES.md`, and a manifest with explicit gaps and shipped disclosures (`schemaVersion` 2; keys renamed from `legalReviewItems` to `disclosures`). [`packaging/package-desktop.ps1`](../../packaging/package-desktop.ps1) runs it into `desktop-crates/` inside the staged preview and **fails closed by default** when explicit notice/source gaps remain (`-FailOnGaps`); with the current corpus gaps are 0, so default packaging succeeds and ships the 15 disclosures without blocking on them. [`packaging/desktop-notices.ps1`](../../packaging/desktop-notices.ps1) includes root `README.md` with the unofficial-client/WhatsApp trademark disclaimer in the packaged notice bundle. `-LocalSmokeOnly` remains for candidate bridges (`BAILEYS-PREVIEW.txt`) and synthetic smoke-only artifacts, producing a distinctly named, non-distributable smoke ZIP with `LOCAL-SMOKE-ONLY.txt` and the manifest records included. [`UPSTREAM-NOTICES.md`](UPSTREAM-NOTICES.md) records the closure of all 37 pinned-source baseline cache gaps, including exact locked-archive provenance for `crc32c 0.6.8`, `oncemutex 0.1.1` and `openh264 0.9.10`: `crc32c` now includes the maintainer's later same-version license texts and pinned zlib notices; `oncemutex` and the `openh264` wrapper now include verbatim metadata/README attribution records and pinned SPDX license texts (MIT/BSD-2-Clause templates retain their copyright placeholders because no upstream copyright notice was published; no copyright claims were invented). Enabling the `wgpu` renderer feature activates the wgpu crate family: the nine crates that ship `LICENSE.APACHE`/`LICENSE.MIT` files are copied directly from their cached payloads (the cached license-file scan accepts `.apache` and `.mit` text extensions), and `spirv` (which ships no license file) gets a supplemental standard Apache-2.0 text, closing the 38th cache gap. The explicit notice/source gap list for the locked graph is now empty, the 15 patent/attribution/provenance disclosures below are shipped with the bundle, and this is still not legal clearance.

## Scope and reproduction

This completes the missing Rust/Cargo dependency portion for the staged Windows desktop crate under `desktop/`. Node.js, Baileys, FFmpeg, and existing desktop asset notices are outside this Cargo inventory and are covered separately by root [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md), [`licenses/`](../../licenses/), and [`desktop/THIRD-PARTY-NOTICES.md`](../../desktop/THIRD-PARTY-NOTICES.md). A release notice bundle must cover all of them together.

Generated against:

- `desktop/rust-toolchain.toml` channel: `1.100.1`
- `desktop/Cargo.toml` SHA-256: `800625d6ef4f5596849f7895520e2539b5fa9bac7992da209516d51c59be71b4`
- `desktop/Cargo.lock` SHA-256: `2334ac929165b4f7348b66006f596fec322e264cc5ba1ec550a3a188257215f9`
- `desktop/Cargo.lock` package entries: 899 (all platforms/targets)
- Cargo: `cargo 1.100.1 (3acc79c0c 2026-11-05)`

Exact commands, run from `desktop/` with network disabled by `--offline` and lockfile enforced by `--locked`:

```powershell
$cargo = Join-Path $HOME '.cargo/bin/cargo.exe'
& $cargo --version
& $cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
& $cargo tree --locked --offline --target x86_64-pc-windows-msvc --edges normal,build --prefix none --format "{p}"
```

Regenerate the inventory files from the repository root with PowerShell 7 (the Cargo cache must already contain the locked Windows packages; no network or build is used):

```powershell
pwsh -NoProfile -File docs/desktop-licenses/generate-inventory.ps1
```

### Graph counts and scope meanings

| Set | Packages | Notes |
| --- | ---: | --- |
| Cargo.lock entries | 899 | All platforms/targets in the lockfile |
| `cargo metadata --filter-platform x86_64-pc-windows-msvc` | 628 | Includes 22 packages in metadata resolve that are not selected by the current feature/target graph |
| Active `cargo tree --target x86_64-pc-windows-msvc --edges normal,build` | 606 | Feature-resolved active graph used for release notice scope this inventory |
| Active normal-edge closure (`runtime` + `runtime+build`) | 577 | 521 `runtime` only + 56 also reachable through build dependencies |
| Active build-only | 29 | Reachable only through build-dependency edges; **not automatically excluded from the binary** (see below) |
| Metadata-only (locked but inactive for this feature/target graph) | 22 | Listed in `metadata-only.csv`; do not count as shipped for the current build |

Active sources: 557 registry packages, 48 git packages across 7 pinned repositories, and the local `whats-rs` package itself. Root dev-dependencies `env_logger` and `png` are already present in the active normal/build graph; no dev-only package is counted.

`scope` in [`inventory.csv`](inventory.csv) is an edge-role classification, not proof of linker inclusion:

- `runtime`: reachable through normal dependency edges only (may include proc-macro crates used at compile time; see `crate_kinds`).
- `runtime+build`: reachable through both normal and build-dependency paths.
- `build-only`: reachable only through build-dependency paths. `sqlcipher-src` and `openssl-src` are build dependencies whose C sources are compiled and linked into the executable; `winresource` embeds Windows resources. Other build-only entries are tooling.
- `metadata-only`: present in locked metadata but absent from the active `cargo tree` graph; excluded from current release notice scope until features or target change.

## Notice/source completeness and shipped disclosures

### 1. Rust dependency license/notice bundle assembled (closed)

Historically, the desktop notice file covered only historical Pidgin sound attribution and CLDR emoji keywords, with separate license files for desktop assets, and [`packaging/desktop-notices.ps1`](../../packaging/desktop-notices.ps1) copied those notices, asset license files, and `desktop/Cargo.lock` without Cargo crate license texts, copyright notices, or NOTICE files. The notice bundle now includes those files plus `desktop-crates/` with crate notices, a manifest, `DISCLOSURES.md`, and root `README.md` (unofficial-client/WhatsApp trademark disclaimer).

The active graph declares MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, MPL-2.0, Unicode-3.0, OFL-1.1, Ubuntu-font-1.0, BSL-1.0, CDLA-Permissive-2.0, Zlib, Unlicense, MIT-0, 0BSD, WTFPL, SQLite `blessing`, and an Apache-2.0/GPL-2.0-only alternative. Most of these require at least license text and/or copyright/notice reproduction when redistributing the compiled application. Embedded fonts, icons, and statically compiled C libraries add notices not named in Cargo metadata (see below).

**Status:** complete for the locked graph (0 explicit notice/source gaps; `-FailOnGaps` passes); `desktop-crates/CRATE-NOTICES.md`, `manifest.json` and `licenses/` record the assembled texts. The 15 residual patent/attribution/provenance questions are shipped as disclosures (below and `desktop-crates/DISCLOSURES.md`); this report and bundle are not legal clearance.

### 2. MPL-2.0 source-availability and notice obligations assembled (closed)

Twelve active runtime packages are MPL-2.0:

- `option-ext 0.2.0`
- `symphonia 0.5.5`, `symphonia-bundle-mp3 0.5.5`, `symphonia-codec-aac 0.5.5`, `symphonia-codec-pcm 0.5.5`, `symphonia-codec-vorbis 0.5.5`, `symphonia-core 0.5.5`, `symphonia-format-isomp4 0.5.5`, `symphonia-format-ogg 0.5.5`, `symphonia-format-riff 0.5.5`, `symphonia-metadata 0.5.5`, `symphonia-utils-xiph 0.5.5`

MPL-2.0 is file-level copyleft. Distributing the executable requires including the MPL-2.0 text and giving recipients a way to obtain the source of the MPL-covered files (for example, accompanying source or a compliant offer) and informing them how to obtain it; modified covered files also trigger modification notices. Originally the release packaging contained neither MPL-2.0 text nor a source bundle/offer/notice.

`option-ext` bundles the full MPL-2.0 text in `LICENSE.txt`, while all eleven `symphonia` crates omit any license file from their crates.io payload. The crates appear unmodified (pinned registry versions); the bundle copies their exact `.crate` archives and extracted source trees unchanged.

**Status:** complete for the 12 locked packages. `packaging/desktop-crate-notices.ps1` copies exact `.crate` archives and extracted sources under `MPL-SOURCES/`, includes `MPL-SOURCES/LICENSE-MPL-2.0.txt` and writes `SOURCE-AVAILABILITY.md`; no MPL source gaps remain.

### 3. Thirty-eight active packages lacked license text in the offline cache (resolved in notice bundle)

[`license-text-gaps.csv`](license-text-gaps.csv) lists 38 active packages whose package payload and git checkout ancestors contain no cached license/copyright text: 34 `runtime`, 2 `runtime+build` (`nom-language`, `tr`), and 2 `build-only` (`gl_generator`, `khronos_api`). Families include:

- All eleven `symphonia` MPL-2.0 crates
- Five `rtc-* 0.21.1` crates (`rtc-crypto`, `rtc-datachannel`, `rtc-dtls`, `rtc-sctp`, `rtc-shared`)
- Four `accesskit*` crates (`accesskit`, `accesskit_consumer`, `accesskit_windows`, `accesskit_winit`)
- `nokhwa-core`, `nokhwa-bindings-windows`, `openh264`, `sonora-aec3`
- `asn1-rs-impl`, `audio-core`, `clipboard-win`, `crc32c`, `dasp_sample`, `diesel_attribute_parser`, `egui_table`, `gl_generator`, `khronos_api`, `nom-language`, `oncemutex`, `profiling`, `spirv`, `tr`

`spirv 0.4.0+sdk-1.4.341.0` joined the active graph when the Windows wgpu renderer feature was enabled; it declares Apache-2.0 but its crate payload ships no license file. The other nine newly active wgpu-family crates publish `LICENSE.APACHE` and `LICENSE.MIT` files, which the cached license-file scan now recognizes (`.apache` and `.mit` text extensions).

Some equivalent text exists in sibling cached crates (`openh264-sys2/upstream/LICENSE`, `sonora/LICENSE`, `option-ext/LICENSE.txt`), but copyright notices and exact upstream attribution still needed confirmation. A complete notice bundle cannot be produced solely from the offline cache.

**Resolution update:** this baseline cache-only gap list remains an inventory snapshot, but notice/source assembly closes all 38 packages: 37 through the pinned corpus in [`upstream-sources.json`](upstream-sources.json) and `spirv` through a supplemental standard Apache-2.0 text stored in the verified corpus. The three last packages (`crc32c 0.6.8`, `oncemutex 0.1.1`, `openh264 0.9.10`) are no longer marked `gap`; their exact provenance, derived metadata notices and shipped disclosures are detailed in [`UPSTREAM-NOTICES.md`](UPSTREAM-NOTICES.md). The assembler counts only license/notice roles toward license-text coverage (metadata `attribution` and `evidence` files do not satisfy it on their own), rejects unknown resolution statuses, and records shipped disclosures separately from explicit gaps in `manifest.json`, `CRATE-NOTICES.md` and `DISCLOSURES.md`.

### 4. Ambiguous or under-declared bundled license terms (shipped disclosures)

These are concrete findings from cached payload inspection; they are **not legal conclusions** and their texts/attribution notices are assembled in the bundle; the residual questions are shipped as disclosures, not legal clearance:

- **SQLCipher / libtomcrypt / SQLite (`sqlcipher-src`, build dependency compiled into the binary):** metadata declares `MIT AND BSD-3-Clause AND blessing AND WTFPL`. `blessing` is not an SPDX identifier. The package root has only the crate MIT license; nested `sqlcipher/LICENSE-sqlcipher` is BSD-3-Clause (Zetetic LLC), `sqlcipher/LICENSE-libtomcrypt` offers public domain or WTFPL, and the SQLite public-domain blessing is a comment in `sqlite3.h`/`sqlcipher.c`. Binary redistribution under SQLCipher's BSD-3-Clause terms requires reproducing the copyright notice, conditions, and disclaimer in documentation/materials. All nested texts must be included and the non-SPDX metadata interpretation reviewed.
- **OpenSSL (`openssl-src`, build dependency compiled into the binary):** crate metadata is `MIT/Apache-2.0`, but the crate builds bundled OpenSSL 3.6.3 (`openssl/VERSION.dat`), whose `openssl/LICENSE.txt` is Apache-2.0. Include both crate notices and OpenSSL's license/attribution, and review OpenSSL notice/trademark requirements.
- **OpenH264 / H.264 (`openh264`, `openh264-sys2`):** the active graph enables the `source` feature and compiles bundled OpenH264 C++ code. `openh264-sys2/upstream/LICENSE` is BSD-2-Clause; both packages' binary-distribution notice requirements must be met. Cached `tests/reference/BINARY_LICENSE.txt` describes separate Cisco-provided-binary AVC/H.264 patent portfolio terms and says source users may need their own MPEG LA patent license. The source build does not obviously receive the Cisco binary patent grant; patent/licensing clearance is an open release question.
- **AAC/codecs (`symphonia-codec-aac`):** MPL-2.0 obligations apply; AAC patent/licensing exposure is a separate legal question that this inventory does not resolve.
- **Fonts (`epaint_default_fonts`, runtime):** embeds `Hack-Regular.ttf` (MIT plus Bitstream Vera license with Reserved Font Names "Bitstream"/"Vera"), `NotoEmoji-Regular.ttf` (OFL-1.1), `Ubuntu-Light.ttf` (Ubuntu Font Licence 1.0), `emoji-icon-font.ttf` and derived `egui-icons.ttf` (MIT, John Slegers). Cargo metadata omits the Hack/Bitstream Vera and emoji-icon-font licenses, and the package's `OFL.txt`/`UFL.txt` lack copyright-holder statements; `Hack-Regular.txt`, `OFL.txt`, `UFL.txt`, `emoji-icon-font-mit-license.txt`, and `egui-icons.txt` are cached and must be handled with complete copyright notices and Reserved Font Name/modification review.
- **Fonts (`fastframe-fonts`, runtime):** embeds `InterVariable.ttf` (Inter 4.001) under OFL-1.1; `fonts/Inter-LICENSE.txt` contains the Inter copyright/license. The test-fixture font OFL files are not runtime assets.
- **Icons/UI (`fastframe-icons`, `fastframe-ui`, runtime):** `fastframe-icons` combines the MIT crate with ISC Lucide and MIT Feather-derived icons (`icons/lucide/LICENSE.txt`). `fastframe-ui` declares `MIT AND Apache-2.0 AND ISC`; its `NOTICE` attributes gpui-kit (Apache-2.0, Longbridge), shadcn/ui (MIT), and Lucide/Feather, but the full Apache-2.0 text is not present in the package or checkout and must be supplied. Preserve NOTICE and Apache change notices if source is distributed.
- **WhatsApp Rust crates:** `waproto` declares `MIT AND Apache-2.0`; preserve `waproto/NOTICE`, `waproto/licenses/BUFFA-APACHE-2.0`, and repo-root MIT LICENSE. `wacore-libsignal` declares `MIT AND BSD-3-Clause`; preserve `src/curve/LICENSE` and repo-root MIT LICENSE. `ring` bundles BoringSSL-derived Apache-2.0 code, fiat-crypto Apache-2.0, once_cell MIT/Apache-2.0, and ISC text; include all cached license files.
- **Undeclared embedded licenses:** `regex-syntax` 0.6.29 and 0.8.11 declare MIT OR Apache-2.0 but ship Unicode data tables under `src/unicode_tables/LICENSE-UNICODE` (Unicode Inc. 1991–2018 agreement); include that notice. `enum-map`/`enum-map-derive` declare MIT OR Apache-2.0 but also include `LICENSES/CC0-1.0.txt` with no apparent reference in metadata or README; clarify applicability and include text if applicable.
- **License elections/edge cases:** `self_cell 1.3.0` is `Apache-2.0 OR GPL-2.0-only`; if Apache-2.0 is elected, record that election, include Apache-2.0 text, and confirm the election is valid (no GPL obligation if Apache-2.0 is validly elected, but do not assume). `clipboard-win` is BSL-1.0 with no cached license file; BSL-1.0 has a machine-executable object-code exception, but include text/copyright and review. `webpki-roots` is CDLA-Permissive-2.0 and has its license cached; include it in the bundle. `sqlcipher-src`'s `blessing`/WTFPL and `fastframe-ui`'s Apache text gap also belong here.

**Disclosure action:** exact notices/texts are assembled and shipped under `desktop-crates/licenses/`; these residual questions are shipped disclosures in `desktop-crates/DISCLOSURES.md`, not legal clearance.

### 5. Codec patent/licensing questions (shipped disclosures)

Cached OpenH264 material explicitly ties Cisco's AVC/H.264 patent portfolio license to Cisco-provided binaries and notes that source-based users may need their own MPEG LA or separate patent license. The app also includes AAC decoding (`symphonia-codec-aac`) and Opus audio (whose license lists royalty-free patent license URLs). None of this is resolved by the permissive crate licenses, and this inventory makes no patent clearance finding. No H.264/AVC or AAC patent license is granted or implied by this project.

**Disclosure action:** the H.264/AVC source-build and Symphonia AAC patent questions are shipped in `desktop-crates/DISCLOSURES.md`, `CRATE-NOTICES.md` and packaged `README.md`; no patent clearance is claimed and they remain distributor/operator considerations.

## Source and notice requirements by license

License expressions below are as declared in Cargo metadata (with deprecated slash forms normalized to `OR` in the CSV). Where an expression uses `OR`, confirm which alternative is relied on; where it uses `AND`, all listed licenses apply. Both common options should normally be included when cheap, but that is not a legal election.

| License / term | Trigger and typical obligation | Where in active graph |
| --- | --- | --- |
| MIT | Include copyright notice and permission notice in copies/substantial portions | 496 package IDs include MIT (many dual `MIT OR Apache-2.0`) |
| Apache-2.0 | Include Apache-2.0 text; preserve NOTICE/attribution; mark modified files when source is distributed | 382 package IDs include Apache-2.0; includes OpenSSL, git forks |
| BSD-2-Clause / BSD-3-Clause | Reproduce copyright notice, conditions, disclaimer in documentation/materials for binary redistribution; no endorsement | 22 package IDs include BSD-3-Clause, 5 BSD-2-Clause; includes OpenH264, Opus, libwebp, Sonora, tiny-skia |
| ISC | Include copyright and permission notice | ring, rustls/rustls-webpki, libloading, untrusted, Lucide icons |
| MPL-2.0 | Include license text; make source for covered files available and tell recipients how to obtain it; mark modifications | 12 runtime packages (`option-ext`, 11 `symphonia`) |
| Unicode-3.0 / Unicode data agreement | Include Unicode copyright and permission notice | 18 ICU crates plus `emojis`, `unicode-ident`, `unicode-properties`; `regex-syntax` 0.6.29/0.8.11 carry a nested older Unicode agreement |
| OFL-1.1 / Ubuntu-font-1.0 / Bitstream Vera | Include font copyright notice and license text; observe Reserved Font Name/naming restrictions if modified | `epaint_default_fonts`, `fastframe-fonts`; also existing desktop font assets |
| BSL-1.0 | Boost license text/copyright; binary object-code exception must be reviewed | `clipboard-win`, `error-code` (error-code has cached `LICENSE`; clipboard-win does not) |
| CDLA-Permissive-2.0 | Include the data license/notice | `webpki-roots` |
| Zlib | Include notice; mark altered source if source distributed | 15 package IDs include Zlib options (e.g. miniz_oxide, flate2 dependencies) |
| Unlicense / MIT-0 / 0BSD | No attribution condition generally; retain notices where present | 15 `Unlicense OR MIT`, 1 `MIT-0`, 1 `0BSD OR MIT OR Apache-2.0` |
| WTFPL / SQLite blessing | Preserve notice and confirm public-domain/WTFPL treatment | `sqlcipher-src` (build dependency linked into binary) |
| Apache-2.0 OR GPL-2.0-only | Choose applicable alternative; record election and include chosen text | `self_cell` only |

`32` active packages use deprecated slash-separated license strings (`MIT/Apache-2.0`, `Apache-2.0/MIT`, `Unlicense/MIT`, `Apache-2.0 / MIT`), normalized to `OR` in `inventory.csv`; the raw metadata is retained. Metadata itself is not proof of the complete bundled license set: cached inspection found additional embedded terms listed above.

## Embedded third-party components and notices to include

These are compiled into the application or embedded as assets, even where a crate is classified `build-only` or its Cargo metadata omits the bundled license:

| Package(s) | Bundled component / cached evidence | Required handling |
| --- | --- | --- |
| `sqlcipher-src` (build-only, linked) | SQLCipher 4.20.0, SQLite 3.54.1, libtomcrypt 1.18.2; nested `LICENSE-sqlcipher`, `LICENSE-libtomcrypt`, SQLite blessing in headers | Include all texts/notices, retain BSD-3-Clause binary notice, review non-SPDX metadata |
| `openssl-src` (build-only, linked) | OpenSSL 3.6.3; `openssl/LICENSE.txt` Apache-2.0 | Include OpenSSL license/attribution plus crate MIT/Apache |
| `openh264` / `openh264-sys2` | OpenH264 source built with `source` feature; `upstream/LICENSE` BSD-2-Clause; prebuilt-binary patent text in `tests/reference/BINARY_LICENSE.txt` | Include BSD-2-Clause notice; separately review H.264 patent terms |
| `libwebp-sys2 0.1.11` and `0.2.0` | `c_src/COPYING` BSD-3-Clause Google, `c_src/PATENTS` WebM patent grant, `c_src/AUTHORS`, binding `LICENSE` | Include both packages' BSD-3-Clause notices and PATENTS; control whether MSVC build uses vcpkg/system libwebp or bundled `c_src` |
| `opusic-sys` | libopus 1.6.1 bundled via CMake; `LICENSE`/`opus/COPYING` BSD-3-Clause plus royalty-free patent URLs; `opus/AUTHORS` | Include Opus notice and AUTHORS |
| `ring` | BoringSSL-derived code (`LICENSE-BoringSSL`), fiat-crypto (`third_party/fiat/LICENSE`), once_cell polyfill MIT/Apache | Include all root and nested notices |
| `sonora` / `sonora-aec3` | WebRTC AEC3/NS/AGC2 port; `sonora/LICENSE` BSD-3-Clause (WebRTC Project Authors, Arun Raghavan, dignifiedquire) | Include BSD-3-Clause notice; `sonora-aec3` lacks its own cached license file |
| `epaint_default_fonts` | Hack-Regular.ttf (MIT + Bitstream Vera), NotoEmoji-Regular.ttf (OFL-1.1), Ubuntu-Light.ttf (UFL-1.0), emoji-icon-font/egui-icons (MIT) | Include `fonts/Hack-Regular.txt`, `OFL.txt`, `UFL.txt`, `emoji-icon-font-mit-license.txt`, `egui-icons.txt`, copyright/trademark notices; review RFN/modification terms |
| `fastframe-fonts` | InterVariable.ttf (Inter 4.001) under OFL-1.1; `fonts/Inter-LICENSE.txt` | Include Inter copyright/OFL text and repo-root MIT LICENSE |
| `fastframe-icons` / `fastframe-ui` | Lucide ISC + Feather MIT (`icons/lucide/LICENSE.txt`, `src/icon/lucide/LICENSE.txt`); `fastframe-ui/NOTICE` attributes gpui-kit Apache-2.0, shadcn/ui MIT, Lucide | Include NOTICE, Lucide/Feather license, full Apache-2.0 text, MIT license; preserve attribution/change notices |
| `waproto` / `wacore-libsignal` | `waproto/NOTICE` and `licenses/BUFFA-APACHE-2.0`; `wacore-libsignal/src/curve/LICENSE` BSD-3-Clause | Include those files plus repo-root MIT LICENSE |
| `regex-syntax` 0.6.29 / 0.8.11 | Unicode data tables with nested `src/unicode_tables/LICENSE-UNICODE` | Include Unicode notice/license in addition to MIT/Apache |
| `emojis`, `unicode-ident`, `unicode-properties`, 18 ICU crates | Unicode-3.0 data/software; cached `LICENSE`/`LICENSE-UNICODE` files | Include Unicode-3.0 copyright/permission notice and any MIT/Apache texts claimed |
| `enum-map` / `enum-map-derive` | `LICENSES/MIT.txt`, `Apache-2.0.txt`, and unexplained `CC0-1.0.txt` | Clarify CC0 file's applicability; include applicable texts |
| `fastframe-emoji` | `tests/fixtures` Noto subsets and `OFL.txt` are under `#[cfg(test)]` and **not compiled into the release library** | No release-binary notice obligation for those fixtures; do not copy them into release assets accidentally |

Existing `desktop/assets/fonts` (Inter, NotoColorEmoji), `desktop/assets/icons/LICENSE.txt`, emoji CLDR notice, and historical Pidgin notice remain separate desktop asset notices. They do not replace the crate-level notices above (for example, Inter appears both as a desktop asset and inside `fastframe-fonts`).

## Metadata-only locked packages

The 22 packages in [`metadata-only.csv`](metadata-only.csv) are present in `cargo metadata --filter-platform x86_64-pc-windows-msvc` but not selected by the active `cargo tree` graph. They include `nokhwa-bindings-macos`, `tiff`/`fax`, `defmt*`, `asn1-rs*`/`oid-registry`/`x509-parser`/`der-parser`, `jiff-static`, `phf_generator`/`phf_macros`, `rand 0.8.8`, `embedded-io`, and others. `egui-wgpu`, `wgpu` and `naga` are now active with the Windows wgpu renderer feature. Their declared licenses are permissive (predominantly MIT OR Apache-2.0, MIT, Apache-2.0 OR MIT, Unlicense OR MIT, Apache-2.0). They are not part of the current release notice scope; re-enabling a feature, target, or dependency that activates any of them requires rerunning this inventory and re-reviewing the notice bundle.

## Dependency substitution/removal assessment

No dependency versions or manifests were changed; this is a read-only practicality assessment:

- **`crc32c 0.6.8`:** only `rtc-sctp 0.21.1` depends on it (reached through `rtc-datachannel 0.21.1` and `whatsapp-rust 0.8.0`). `rtc-sctp` uses `crc32c`/`crc32c_append` for SCTP CRC-32C checksums; `crc32fast` uses a different polynomial and is not a drop-in substitute. Removal or substitution would require patching/forking `rtc-sctp` or replacing the checksum implementation, so it is not practical as a notice-only change.
- **`oncemutex 0.1.1`:** only `regex-cache 0.2.1` depends on it, and `regex-cache` is reached only through `phonenumber 0.3.10+9.0.33` (direct desktop dependency used in `desktop/src/util.rs` and `app.rs`). `regex-cache` uses `OnceMutex` for lazy regex initialization. Removal/substitution would require patching/replacing `regex-cache` or `phonenumber` (for example with standard-library synchronization) and changing the dependency graph, so it is not practical as a notice-only change.
- **`openh264 0.9.10` / `openh264-sys2 0.9.10`:** direct desktop dependencies used for H.264 decode and encode in `desktop/src/video.rs`, `animation.rs`, `calls.rs` and `camera.rs`. Removing them would remove H.264 functionality or require a larger codec replacement; substitution is not practical here and would not resolve the separate H.264 patent question.

## Inventory files

| File | Contents |
| --- | --- |
| [`generate-inventory.ps1`](generate-inventory.ps1) | Reproducible PowerShell 7 generator; invokes `$HOME/.cargo/bin/cargo.exe metadata` and `tree` offline/locked from `desktop/`, scans cached package license files read-only, emits CSV/JSON |
| [`inventory.csv`](inventory.csv) | All 628 metadata packages, 22 columns: scope, activity, source/git/checksum, raw/normalized license, IDs, flags, cached license files (package/embedded/repo), requirements, review notes |
| [`license-text-gaps.csv`](license-text-gaps.csv) | 38 active packages with no cached license text |
| [`metadata-only.csv`](metadata-only.csv) | 22 locked metadata packages not selected by the active target/feature graph |
| [`summary.json`](summary.json) | Machine-readable counts, hashes, tool version, commands, and active metadata-only license expression totals |
| [`upstream-sources.json`](upstream-sources.json) | Pinned upstream source provenance, SHA-256 hashes, package resolutions, supplemental notices, and shipped disclosures consumed offline by `packaging/desktop-crate-notices.ps1` |
| [`upstream/`](upstream/) | Verified pinned upstream license/notice texts, SPDX standard license texts, metadata attribution records, and supplemental Apache-2.0 and SQLite blessing files referenced by `upstream-sources.json` |
| [`UPSTREAM-NOTICES.md`](UPSTREAM-NOTICES.md) | Upstream resolution record, provenance method, closed gap details, shipped disclosures, dependency substitution assessment, assembler usage, and outstanding issues |

## Checks actually run and limits

- `$HOME/.cargo/bin/cargo.exe --version`: `cargo 1.100.1 (3acc79c0c 2026-11-05)`.
- `cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc` succeeded (628 packages, 628 resolve nodes); all 628 manifest paths existed in the local Cargo cache.
- `cargo tree --locked --offline --target x86_64-pc-windows-msvc --edges normal,build --prefix none --format "{p}"` succeeded; it selected 606 unique packages, all found in metadata.
- Generator wrote all inventory files; hashes in `summary.json` match the current `desktop/Cargo.toml` and `desktop/Cargo.lock`.
- Cache inspection was read-only (file names/content of cached package payloads and git checkouts). Selected bundled/native/font/icon packages were visually inspected; metadata and license files were not independently verified for every source file header, and no license compatibility opinion is given.
- **No build, link, tests, packaging, or runtime verification was performed**, and no binary composition/link map was checked. `cargo metadata` over-approximates the graph relative to the feature-resolved `cargo tree` graph; the inventory records both and marks the difference.
- Git dependencies are pinned in `desktop/Cargo.lock` (48 active packages across `crmne/cpal`, `crmne/winit`, `crmne/egui`, `crmne/fastframe`, `crmne/mp4-rust`, `crmne/rodio`, and `oxidezap/whatsapp-rust`); `[patch.crates-io]` overrides for egui/winit mean fork sources are what the build uses.
- This report is an engineering inventory, **not legal advice or legal clearance**. The notice/source bundle is complete with 0 explicit notice/source gaps, and the 15 residual patent/attribution/provenance questions are shipped as disclosures; distributors and operators remain responsible for their own review, and no legal or patent clearance is claimed.
