# Release notes source

One file per stable release, plus `unreleased.md` for changes that have not shipped yet. At release time `node scripts/release/prepare.mjs <version>` turns `unreleased.md` into `<version>.md` with today's date and renders `CHANGELOG.md` and `changelog/index.json` (the app update dialog) from the released files. Edit the source files here; the generated outputs are overwritten and hold released versions only, so editing `unreleased.md` never leaves them stale.

```markdown
---
version: 1.0.0
date: 2026-12-29
title: Two to eight words naming the headline
---

Optional intro paragraph shown above the groups.

## App

### New
- Something the user could not do before.

### Improvements
- Something they could do works better now.

### Fixes
- Something was broken; name the symptom.

### Misc
- Bundled tool versions, packaging, platform support.
```

Groups may appear in any order in a source file; the generator emits them as New, Improvements, Fixes, Misc and drops empty ones. Every release needs a `title`; `unreleased.md` carries only the `title` line in its front matter and gets `version` and `date` at release time. For the update dialog, start the strongest one to three bullets with a bold lead (`**Label:** ...`); those become the highlighted list, the rest stay in their collapsible groups.

`node scripts/changelog/build.mjs --check` validates every source file and fails when a generated file is behind the released sources; CI runs it. It writes nothing.

The update dialog renders `**bold**` inline; keep bullets otherwise as plain text (no links, code spans or nested markup). Keep the notes about the user's experience, not internals: exact filenames and checksums belong in the release process and generated artifacts. Never claim live WhatsApp or paired-device verification from synthetic tests.
