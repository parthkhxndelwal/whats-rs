import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';

import {
  GROUPS,
  loadReleases,
  parseRelease,
  promoteUnreleased,
  renderAppChangelog,
  renderIndex,
  renderOutputs,
  renderReleaseNotes,
} from './lib.mjs';

const release = `---
version: 1.2.3
date: 2026-01-31
title: Comments everywhere
---

A short intro.

## App

### Fixes
- Chat: huge patches open and scroll again.

### New
- **Comments:** select text and comment on it.
`;

test('parses front matter, intro and groups in canonical order', () => {
  const parsed = parseRelease(release, 'changelog/1.2.3.md');
  assert.equal(parsed.version, '1.2.3');
  assert.equal(parsed.date, '2026-01-31');
  assert.equal(parsed.title, 'Comments everywhere');
  assert.deepEqual(parsed.intro, ['A short intro.']);
  assert.deepEqual(parsed.app, {
    Fixes: ['Chat: huge patches open and scroll again.'],
    New: ['**Comments:** select text and comment on it.'],
  });
  assert.deepEqual(GROUPS, ['New', 'Improvements', 'Fixes', 'Misc']);
  assert.equal(
    renderReleaseNotes(parsed),
    `A short intro.

### New

- **Comments:** select text and comment on it.

### Fixes

- Chat: huge patches open and scroll again.
`,
  );
});

test('rejects shapes the generator cannot render', () => {
  assert.throws(() => parseRelease('## App\n### Nope\n- x\n', 'f.md'), /unknown group "Nope"/);
  assert.throws(() => parseRelease('## Desktop\n', 'f.md'), /unknown section "Desktop"/);
  assert.throws(() => parseRelease('- orphan\n', 'f.md'), /must sit under a ### group/);
  assert.throws(() => parseRelease('## App\n### New\nstray text\n', 'f.md'), /unexpected text inside a section/);
  assert.throws(() => parseRelease('---\nversion: 1.2\ndate: 2026-01-31\ntitle: Bad version here\n---\n', 'f.md'), /is not x\.y\.z/);
});

test('renders released versions only and keeps index.json aligned with the schema', () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'whats-rs-changelog-'));
  try {
    fs.writeFileSync(path.join(directory, '1.2.3.md'), release);
    fs.writeFileSync(path.join(directory, '1.2.4.md'), '---\nversion: 1.2.4\ndate: 2026-02-01\ntitle: Faster startup here\n---\n\n## App\n\n### Improvements\n- **Faster startup:** Ready sooner.\n- Startup work runs in parallel.\n');
    fs.writeFileSync(path.join(directory, 'unreleased.md'), '---\ntitle:\n---\n\n## App\n\n### Fixes\n- Pending fix.\n');
    const loaded = loadReleases(directory);
    assert.deepEqual(loaded.releases.map((entry) => entry.version), ['1.2.4', '1.2.3']);
    const index = JSON.parse(renderIndex(loaded));
    assert.deepEqual(index[0], {
      version: '1.2.4',
      date: '2026-02-01',
      title: 'Faster startup here',
      intro: null,
      app: {
        new: [],
        improvements: ['**Faster startup:** Ready sooner.', 'Startup work runs in parallel.'],
        fixes: [],
        misc: [],
      },
    });
    assert.match(renderAppChangelog(loaded), /^# Changelog\n\n## \[1\.2\.4\] - 2026-02-01/);
    assert.equal(renderAppChangelog(loaded).includes('Unreleased'), false);
    assert.deepEqual(Object.keys(renderOutputs(loaded)), ['CHANGELOG.md', 'changelog/index.json']);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test('loadReleases refuses a mismatched filename or a release without a title', () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'whats-rs-changelog-'));
  try {
    fs.writeFileSync(path.join(directory, '9.9.9.md'), release);
    assert.throws(() => loadReleases(directory), /does not match the file name 9\.9\.9/);
    fs.unlinkSync(path.join(directory, '9.9.9.md'));
    fs.writeFileSync(path.join(directory, '1.0.0.md'), '---\nversion: 1.0.0\ndate: 2026-02-01\n---\n\n## App\n\n### Fixes\n- x.\n');
    assert.throws(() => loadReleases(directory), /needs a title/);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test('promoteUnreleased dates and titles the release and resets the template', () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'whats-rs-changelog-'));
  try {
    fs.writeFileSync(path.join(directory, 'unreleased.md'), '---\ntitle: Something useful shipped\n---\n\n## App\n\n### New\n- Something useful shipped.\n');
    const created = promoteUnreleased(directory, '2.0.0', '2026-03-01');
    assert.equal(path.basename(created), '2.0.0.md');
    assert.match(fs.readFileSync(created, 'utf8'), /^---\nversion: 2\.0\.0\ndate: 2026-03-01\ntitle: Something useful shipped\n---\n\n## App/);
    assert.equal(fs.readFileSync(path.join(directory, 'unreleased.md'), 'utf8'), '---\ntitle:\n---\n\n## App\n');
    assert.throws(() => promoteUnreleased(directory, '2.0.1', '2026-03-02'), /has no bullets/);
    fs.writeFileSync(path.join(directory, 'unreleased.md'), '---\ntitle: Short\n---\n\n## App\n\n### Fixes\n- x.\n');
    assert.throws(() => promoteUnreleased(directory, '2.0.1', '2026-03-02'), /title must be 2-8 words/);
    fs.writeFileSync(path.join(directory, 'unreleased.md'), '## App\n\n### New\n- Untitled.\n');
    assert.throws(() => promoteUnreleased(directory, '2.0.1', '2026-03-02'), /has no title/);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
