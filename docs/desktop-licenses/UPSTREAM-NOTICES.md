# Upstream notice resolution and crate-notice packaging support

This directory includes supporting files for the standalone
[`packaging/desktop-crate-notices.ps1`](../../packaging/desktop-crate-notices.ps1)
assembler. The script consumes these files offline; it performs no network
access and executes no package code.

This is an engineering/notice-assembly record, **not legal clearance**.

## What is stored here

- `upstream-sources.json` — pinned provenance for every upstream notice file,
  standard license-text file and supplemental notice: repository, exact
  commit, source URL, original path, SHA-256, byte size, role, version-check
  result, and shipped disclosures (`schemaVersion` 2; `disclosures[]`).
- `upstream/` — byte-for-byte copies of the 44 source files across 20 pinned
  sources covering all 37 previously-license-text-missing active packages
  (including pinned SPDX standard license texts and derived metadata records),
  plus 3 supplemental notices (the `spirv` Apache-2.0 supplement reuses the
  stored standard Apache-2.0 reference text).

The baseline cache-only gap list remains
[`license-text-gaps.csv`](license-text-gaps.csv) (38 active packages: the 37
baseline packages plus `spirv 0.4.0+sdk-1.4.341.0`, which became active with
the Windows wgpu renderer feature). The nine other newly active wgpu-family
crates publish `LICENSE.APACHE`/`LICENSE.MIT` files; both the inventory
generator and notice assembler recognize `.apache`/`.mit` as license text
extensions and copy those cached files directly. The resolution status is:

- **37 of 37** previously missing packages are now resolved for notice/source
  assembly from verified pinned upstream sources, pinned source-file
  metadata/headers, or pinned SPDX standard license texts.
- **`spirv 0.4.0+sdk-1.4.341.0`** is resolved from the verified standard
  Apache-2.0 reference text as a supplemental license (its Cargo metadata
  declares Apache-2.0 but the crate payload ships no license file).
- **0 explicit notice/source gaps** remain for the locked graph. Three
  packages previously listed as gaps are closed with the caveats recorded
  below and in `upstream-sources.json`:
  - `crc32c 0.6.8` includes the maintainer's later same-version
    `LICENSE-APACHE`/`LICENSE-MIT` texts and pinned zlib notices.
  - `oncemutex 0.1.1` includes a verbatim metadata/README attribution record
    plus pinned SPDX MIT (template placeholder retained) and Apache-2.0 texts;
    upstream published no copyright line.
  - `openh264 0.9.10` includes a verbatim metadata/README attribution record
    plus the pinned SPDX BSD-2-Clause template (placeholder retained);
    Cisco's core notice remains cached in `openh264-sys2`.
  No copyright claims were invented for `oncemutex` or `openh264`.
- **3 supplemental notices** from already-verified cached or stored texts for
  known metadata/notice gaps: full Apache-2.0 text for `fastframe-ui 0.20.0`
  (its NOTICE names gpui-kit Apache-2.0 but ships no full text), the SQLite
  public-domain blessing for
  `sqlcipher-src 420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2`,
  and the standard Apache-2.0 text for `spirv 0.4.0+sdk-1.4.341.0` (ships no
  license file).
- **Shipped disclosures** (15 items: patent, attribution and provenance
  caveats) are recorded per package and globally in `upstream-sources.json`
  (`disclosures[]`) and emitted in `DISCLOSURES.md`, `CRATE-NOTICES.md` and
  `manifest.json`; they are not notice/source assembly gaps, not packaging
  blockers, and they are not legal clearance.

## Provenance and verification method

The upstream files were retrieved with public HTTPS GET requests to
`raw.githubusercontent.com`, normally at the commit recorded in the package's
`.cargo_vcs_info.json` (`git.sha1`). The `oncemutex` release commit was matched
from its archive contents; separately pinned supplemental and SPDX sources are
identified below. No credentials, tokens, secrets, cloning, or
downloaded-code execution were used.

- For each package, the pinned commit's `Cargo.toml` was checked against the
  package name/version (37/37 matched; older workspace crates use their
  package subdirectory or workspace version).
- For the three previously blocked packages, the exact crates.io download and
  cached `.crate` matched the sparse registry index checksum and
  `desktop/Cargo.lock`. GitHub commit snapshots were compared byte-for-byte
  with the archive members. For modern crates, compare `Cargo.toml.orig` to
  upstream `Cargo.toml` and exclude the normalized `Cargo.toml`,
  `.cargo_vcs_info.json` and packaged `Cargo.lock`. For `oncemutex`, all
  archive members, including `Cargo.toml`, were compared directly.
  Reproduction inputs and counts are below; the offline assembler checks the
  recorded SHA-256 against both the lockfile and cached archive before using
  each package's notice evidence.
- License/notice files fetched were limited to text files (no HTML/binary,
  <=1 MiB), and each is stored with the exact SHA-256 recorded in
  `upstream-sources.json`. `packaging/desktop-crate-notices.ps1` re-verifies
  every stored SHA-256/byte count before copying anything.
- Two `tr 0.1.11` notices are exact leading `/* ... */` MIT headers extracted
  from pinned `tr/src/lib.rs` (Olivier Goffart) and
  `tr/src/rspolib_translator.rs` (SixtyFPS GmbH); source-file SHA-256 values
  are recorded in each file's `derivation` field. Its pinned README is also
  retained as evidence.
- `audio-core 0.2.1` has `dirty: true` in `.cargo_vcs_info.json`; the license
  files were fetched at its pinned commit, but the local dirty difference was
  not audited. This is recorded in its resolution notes and shipped
  disclosures.
- `AccessKit` repositories include additional root `LICENSE.chromium` (BSD-3
  style) and `AUTHORS`; both are included as additional notices for all four
  AccessKit packages.
- `nokhwa` and `gl-rs` have different pinned commits for different package
  versions; each package resolution points to its own commit.
- The `fastframe-ui` Apache text was copied byte-for-byte from cached
  `openssl-src 300.6.1+3.6.3/LICENSE-APACHE`; the SQLite blessing was extracted
  from the opening C comment of cached `sqlcipher-src`'s `sqlcipher/sqlite3.h`.
  Their exact source hashes are recorded in `upstream-sources.json`.
- Standard license texts for `oncemutex 0.1.1`, `openh264 0.9.10` and
  `crc32c 0.6.8` are pinned from `spdx/license-list-data` commit
  `c4a7237ec8f4654e867546f9f409749300f1bf4c` (`Apache-2.0.txt`, `MIT.txt`,
  `BSD-2-Clause.txt`). The MIT and BSD-2-Clause templates retain their SPDX
  copyright placeholders verbatim because those upstream projects published no
  copyright notice; no holder or year was invented.
- The `oncemutex` and `openh264` `METADATA-NOTICE.txt` files are derived
  records quoting verbatim fields from pinned upstream `Cargo.toml`/workspace
  metadata and `README.md` (source SHA-256 values recorded inline), with
  upstream source links and an explicit statement that they are not copyright
  notices. They have the `attribution` role; only `license`, `notice`,
  `supplemental-license` and `supplemental-notice` roles count toward the
  assembler's license-text requirement.

## Resolved sources by repository

| Pinned source (`owner/repo@commit`) | Packages resolved | Stored notice files |
| --- | --- | --- |
| `pdeljanov/Symphonia@6d533f26...` | 11 `symphonia* 0.5.5` crates | `LICENSE` (MPL-2.0) |
| `AccessKit/accesskit@f3026222...` | `accesskit`, `accesskit_consumer`, `accesskit_windows`, `accesskit_winit` | `LICENSE-APACHE`, `LICENSE-MIT`, `LICENSE.chromium`, `AUTHORS` |
| `webrtc-rs/rtc@2a732df5...` | 5 `rtc-* 0.21.1` crates | `LICENSE-APACHE`, `LICENSE-MIT` |
| `dignifiedquire/sonora@a024d6ef...` | `sonora-aec3 0.2.0` | `LICENSE` |
| `aclysma/profiling@82715511...` | `profiling 1.0.18` | `LICENSE-APACHE`, `LICENSE-MIT` |
| `rusticata/asn1-rs@a20e5f73...` | `asn1-rs-impl 0.2.0` | `LICENSE-APACHE`, `LICENSE-MIT` |
| `udoprog/audio@10489fc4...` | `audio-core 0.2.1` | `LICENSE-APACHE`, `LICENSE-MIT` (dirty flag noted) |
| `DoumanAsh/clipboard-win@ed27008a...` | `clipboard-win 5.4.3` | `LICENSE` (BSL-1.0) |
| `rustaudio/sample@97c3bb9b...` | `dasp_sample 0.11.0` | `LICENSE-APACHE`, `LICENSE-MIT` |
| `diesel-rs/diesel@f01af46c...` | `diesel_attribute_parser 0.1.0` | `LICENSE-APACHE`, `LICENSE-MIT` |
| `rerun-io/egui_crates@5e68f409...` | `egui_table 0.12.0` | `LICENSE-APACHE`, `LICENSE-MIT` |
| `brendanzab/gl-rs@ea503e8d...` | `gl_generator 0.14.0` | `LICENSE` (Apache-2.0) |
| `brendanzab/gl-rs@f150967b...` | `khronos_api 3.1.0` | `LICENSE` (Apache-2.0) |
| `l1npengtul/nokhwa@fa5a1920...` | `nokhwa-bindings-windows 0.4.6` | `LICENSE` (Apache-2.0) |
| `l1npengtul/nokhwa@2ea08831...` | `nokhwa-core 0.1.9` | `LICENSE` (Apache-2.0) |
| `rust-bakery/nom@2cec1b3e...` | `nom-language 0.1.0` | `LICENSE` (MIT) |
| `woboq/tr@0070206f...` | `tr 0.1.11` | extracted MIT headers for Olivier Goffart and SixtyFPS GmbH; `README.md` evidence |
| `zowens/crc32c@254a861f...` | `crc32c 0.6.8` | `README.md` evidence; later-maintainer-commit `LICENSE-APACHE`, `LICENSE-MIT`; zlib v1.2.11 `LICENSE-zlib.txt`, `NOTICE-crc32.c.txt` |
| `reem/rust-once-mutex@5d3d5641...` | `oncemutex 0.1.1` | `METADATA-NOTICE.txt` attribution; SPDX `LICENSE-Apache-2.0-SPDX.txt`, `LICENSE-MIT-SPDX-template.txt`; `README.md` evidence |
| `ralfbiedert/openh264-rs@8c6f1ccd...` | `openh264 0.9.10` | `METADATA-NOTICE.txt` attribution; SPDX `LICENSE-BSD-2-Clause-SPDX-template.txt`; `README.md` evidence |

## Previously blocked packages: closure record and shipped disclosures

| Package | Locked archive SHA-256 | Matching upstream commit | Files matched |
| --- | --- | --- | ---: |
| [`crc32c 0.6.8`](https://static.crates.io/crates/crc32c/crc32c-0.6.8.crate) | `3a47af21622d091a8f0fb295b88bc886ac74efcc613efc19f5d0b21de5c89e47` | [`254a861f7cc71bfe455e86f0e1d86e3c83c33390`](https://github.com/zowens/crc32c/tree/254a861f7cc71bfe455e86f0e1d86e3c83c33390) | 16 |
| [`oncemutex 0.1.1`](https://static.crates.io/crates/oncemutex/oncemutex-0.1.1.crate) | `44d11de466f4a3006fe8a5e7ec84e93b79c70cb992ae0aa0eb631ad2df8abfe2` | [`5d3d564184e752eced5f3a753906d21b80424716`](https://github.com/reem/rust-once-mutex/tree/5d3d564184e752eced5f3a753906d21b80424716) | 5 |
| [`openh264 0.9.10`](https://static.crates.io/crates/openh264/openh264-0.9.10.crate) | `5a30840cd2b2cd6ae39af2544f66adf55357f68e0e4938a096fe0e9f8f412b59` | [`8c6f1ccd38525d00afe9321c0c5cd90576f14cba`](https://github.com/ralfbiedert/openh264-rs/tree/8c6f1ccd38525d00afe9321c0c5cd90576f14cba/openh264) | 29 |

1. **`crc32c 0.6.8`** — the exact archive and its VCS commit have no
   standalone license files. The maintainer's later
   [license-addition commit](https://github.com/zowens/crc32c/commit/66c7c4905a6cf624cb1e1cbc21e7dd3cbce6faa1)
   still declares version `0.6.8` and supplies full `LICENSE-APACHE` and
   `LICENSE-MIT` (copyright Zack Owens); both are bundled byte-for-byte.
   The locked `src/combine.rs` identifies itself as a Rust translation of
   zlib's `crc32.c` and reproduces its Mark Adler attribution. The matching
   `crc32.c` attribution and referenced `zlib.h` license are bundled from
   pinned zlib `v1.2.11` (`cacf7f1d4e3d44d871b605da3b647f07d718623f`), both
   as exact leading C comments plus LF with full-source hashes in
   `upstream-sources.json`. The crate does not pin a zlib revision.
   **Shipped disclosures:** confirm the later commit applies to the locked
   `0.6.8` release and confirm zlib revision/applicability for the translated
   code. Explicit notice/source gap is closed; not legal clearance.
2. **`oncemutex 0.1.1`** — all five archive members match the release commit
   despite the absence of `.cargo_vcs_info.json`. Its
   [relicensing commit](https://github.com/reem/rust-once-mutex/commit/5b8e1f4a8d21c65f62e07bbe29a9b333a13fa821)
   changed only the manifest and README declarations to `MIT/Apache-2.0`.
   The boilerplate proposed in [upstream issue #5](https://github.com/reem/rust-once-mutex/issues/5)
   was not added to the release. The bundle now includes `METADATA-NOTICE.txt`
   (exact author/license fields and README quote, link to relicensing record,
   explicitly not a copyright notice), the pinned SPDX Apache-2.0 text, and
   the pinned SPDX MIT template with its placeholder copyright line retained.
   **Shipped disclosure:** confirm whether this attribution is sufficient
   without an upstream-published copyright line, or seek maintainer
   clarification. Explicit notice/source gap is closed without inventing a
   copyright claim; not legal clearance.
3. **`openh264 0.9.10`** — the release tag and the archive's VCS metadata
   identify the same commit. Its README names Ralf Biedert and links the
   BSD-2-Clause license. A pinned SPDX BSD-2-Clause template is bundled as
   license text (placeholder retained), alongside `METADATA-NOTICE.txt`
   quoting the exact pinned Cargo/workspace metadata and README license
   statement (explicitly not a copyright notice); there is no standalone
   wrapper license file at the release commit. Cisco's core notice remains
   cached as `openh264-sys2/upstream/LICENSE` and is included in the
   `openh264-sys2` package notice directory.
   **Shipped disclosures:** confirm whether the wrapper attribution is
   sufficient or seek upstream clarification, and keep the separate H.264/AVC
   patent/licensing question visible (cached `BINARY_LICENSE.txt` describes
   Cisco-provided-binary terms, not a source-build patent grant). Explicit
   notice/source gap is closed; not legal clearance.

## Dependency substitution/removal assessment

No dependency versions or manifests were changed for this record; this is a
read-only practicality assessment from `desktop/Cargo.lock` and cached package
sources:

- **`crc32c 0.6.8`** — only `rtc-sctp 0.21.1` depends on it (reached through
  `rtc-datachannel 0.21.1` and `whatsapp-rust 0.8.0`). `rtc-sctp` uses
  `crc32c`/`crc32c_append` for SCTP CRC-32C checksums; `crc32fast` is a
  different polynomial and not a drop-in substitute. Removal would require
  patching or forking `rtc-sctp` (or replacing the checksum implementation),
  so it is not practical as a notice-only change.
- **`oncemutex 0.1.1`** — only `regex-cache 0.2.1` depends on it, and
  `regex-cache` is reached only through `phonenumber 0.3.10+9.0.33` (a direct
  desktop dependency used in `desktop/src/util.rs`/`app.rs`). `regex-cache`
  uses `OnceMutex` for lazy regex initialization. Removal/substitution would
  require patching/replacing `regex-cache` or `phonenumber` (for example with
  standard-library synchronization) and changing the dependency graph, so it
  is not practical as a notice-only change.
- **`openh264 0.9.10` / `openh264-sys2 0.9.10`** — direct desktop dependencies
  used by video/animation/call/camera H.264 decoding and encoding
  (`desktop/src/video.rs`, `animation.rs`, `calls.rs`, `camera.rs`). Removing
  them would remove H.264 functionality or require a larger codec replacement;
  substitution is not practical here and would not by itself resolve the
  separate H.264 patent question.

## Assembler usage

```powershell
# Temporary output by default (prints the created path):
pwsh -NoProfile -File packaging/desktop-crate-notices.ps1

# Explicit new/empty output directory:
pwsh -NoProfile -File packaging/desktop-crate-notices.ps1 -OutputDirectory <dir>

# Optional fail-closed gate: writes the manifest and disclosures, then fails
# only if explicit notice/source gaps remain:
pwsh -NoProfile -File packaging/desktop-crate-notices.ps1 -FailOnGaps
```

With the current support corpus, `-FailOnGaps` completes because the explicit
gap count is 0. The 15 shipped disclosures are written to `DISCLOSURES.md`,
`CRATE-NOTICES.md` and `manifest.json` and do not block packaging; this does
**not** mean legal clearance. The script runs
`$HOME/.cargo/bin/cargo.exe metadata --locked --offline --format-version 1
--filter-platform x86_64-pc-windows-msvc` and `cargo tree --locked --offline
--target x86_64-pc-windows-msvc --edges normal,build --prefix none --format
"{p}"` from `desktop/`. It writes:

- `CRATE-NOTICES.md` — package index, explicit gaps and shipped disclosures
- `DISCLOSURES.md` — shipped patent/attribution/provenance disclosures and
  unofficial-client/trademark notes (not legal clearance)
- `SOURCE-AVAILABILITY.md` — MPL-2.0 source availability notice
- `manifest.json` / `manifest.csv` — structured manifest including `gaps[]`,
  per-package `disclosures[]`, top-level `disclosures[]` and
  `counts.disclosureCount` (output manifest `schemaVersion` 2; support manifest
  `schemaVersion` 2)
- `licenses/crates/<name>-<version>/` — copied cached/upstream/supplemental notices
- `MPL-SOURCES/` — exact `.crate` archives and extracted sources for all 12
  active MPL-2.0 packages, with `.sha256` sidecars and `LICENSE-MPL-2.0.txt`

### Packaging integration

[`packaging/package-desktop.ps1`](../../packaging/package-desktop.ps1) calls
`packaging/desktop-crate-notices.ps1` into `desktop-crates/` inside the
staged preview before any artifact publication:

- Default packaging passes `-FailOnGaps`: explicit notice/source gaps reject
  packaging before the ZIP is created or an existing artifact is replaced.
  With the current corpus explicit gaps are 0, so default packaging succeeds
  and ships `desktop-crates/DISCLOSURES.md`, `manifest.json`, notices and MPL
  sources along with packaged root `README.md` (unofficial-client/WhatsApp
  trademark disclaimer). The 15 shipped disclosures are recorded but are not a
  packaging blocker and are not legal clearance. `packaging/desktop-notices.ps1`
  rewrites repository-only relative links in packaged `README.md` to public
  GitHub URLs while keeping notice links relative and validating all remaining
  relative links inside the bundle.
- `-LocalSmokeOnly` permits pending gaps and remains required for a candidate
  bridge (`BAILEYS-PREVIEW.txt`) or synthetic smoke-only artifact. It produces a
  distinctly named
  `whats-rs-desktop-preview-windows-x64-local-smoke-only.zip[.sha256]`, with
  `LOCAL-SMOKE-ONLY.txt` (including gap and disclosure counts and item lists),
  the manifest at `desktop-crates/manifest.json`, notices, disclosures, and MPL
  sources included. It is explicitly non-distributable.
- `packaging/package-desktop-test.ps1` asserts default packaging succeeds with
  zero explicit gaps and non-empty shipped disclosures, candidate-bridge
  refusal without `-LocalSmokeOnly`, shipped per-package and general
  disclosures in the manifest/marker, the crate notice/disclosure files in the
  ZIP, and a synthetic explicit-gap fixture that remains fail-closed under
  `-FailOnGaps`.

The verified upstream corpus is protected from Windows Git CRLF conversion by
the scoped [`docs/desktop-licenses/.gitattributes`](.gitattributes)
(`upstream/** -text` and `upstream-sources.json -text`), so the recorded SHA-256
values continue to match after checkouts.

## Shipped disclosures and follow-ups beyond the closed notice gaps

- All explicit notice/source gaps are closed and default packaging passes
  `-FailOnGaps`, with `desktop-crates/DISCLOSURES.md` and `manifest.json`
  shipping all 15 patent/attribution/provenance disclosures. This is **not
  legal clearance**; no legal or patent clearance is claimed, and the bundle
  and source-availability mechanism remain the distributor/operator's
  responsibility to review.
- Codec patents: the OpenH264/H.264 source-build patent question and Symphonia
  AAC patent question are shipped open disclosures, not resolved.
- `sqlcipher-src`'s non-SPDX `blessing` metadata and SQLCipher/libtomcrypt
  terms (including BSD-3-Clause binary notice obligations) are shipped
  disclosures; their texts are assembled in the bundle.
- Bundled OpenSSL 3.6.3 attribution/NOTICE/trademark requirements are
  disclosed in addition to assembled crate notices.
- Fonts (`epaint_default_fonts`, `fastframe-fonts`) copyright lines, Reserved
  Font Name/modification terms and Bitstream Vera conditions are disclosed
  follow-ups; `enum-map`'s unexplained CC0-1.0 file and `self_cell`'s
  Apache-2.0/GPL-2.0-only election remain shipped disclosures.
- `fastframe-ui` notice/change-notice obligations, undeclared/embedded
  `regex-syntax` Unicode notices, `clipboard-win` BSL-1.0 object-code
  exception, `webpki-roots` CDLA-Permissive-2.0, and
  `waproto`/`wacore-libsignal`/`ring` bundled notices are shipped
  disclosures.
- `libwebp-sys2` can link vcpkg/system libwebp instead of bundled `c_src`;
  record/control release linkage. This remains a disclosed build-provenance
  follow-up.
- `audio-core 0.2.1` dirty VCS flag was not audited (shipped disclosure).
- `crc32c 0.6.8` later-license-commit applicability and zlib revision
  provenance; `oncemutex 0.1.1` and `openh264 0.9.10` wrapper attribution
  sufficiency remain shipped attribution/provenance disclosures.
- 22 metadata-only locked packages are not active in the current Windows
  feature graph; rerun inventory and notice assembly if features change.
