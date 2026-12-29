// Source of truth for release notes: one Markdown file per stable release
// under `changelog/`, plus `changelog/unreleased.md` for what has not shipped
// yet. The same source renders GitHub release notes, the app update dialog
// feed (`changelog/index.json`) and the human-readable `CHANGELOG.md`.
//
// This follows OpenChamber's changelog pipeline: release files are x.y.z only,
// every release carries a title, and only released versions are rendered.

import fs from 'node:fs';
import path from 'node:path';

export const GROUPS = ['New', 'Improvements', 'Fixes', 'Misc'];
export const SURFACES = ['App'];

const VERSION_PATTERN = /^\d+\.\d+\.\d+$/;
const DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;
const TITLE_WORD_RANGE = [2, 8];

const fail = (file, line, message) => {
  throw new Error(`${file}:${line}: ${message}`);
};

/** Minimal front matter: `key: value` lines between `---` fences. */
const parseFrontMatter = (lines, file) => {
  if (lines[0] !== '---') return { meta: {}, bodyStart: 0 };
  const end = lines.indexOf('---', 1);
  if (end < 0) fail(file, 1, 'front matter is not closed');
  const meta = {};
  for (let index = 1; index < end; index += 1) {
    const raw = lines[index];
    if (!raw.trim()) continue;
    const separator = raw.indexOf(':');
    if (separator < 0) fail(file, index + 1, `expected "key: value", got ${JSON.stringify(raw)}`);
    meta[raw.slice(0, separator).trim()] = raw.slice(separator + 1).trim();
  }
  return { meta, bodyStart: end + 1 };
};

/** Parse one `changelog/*.md` or `unreleased.md` file. */
export const parseRelease = (text, file) => {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const { meta, bodyStart } = parseFrontMatter(lines, file);
  const release = {
    version: meta.version ?? null,
    date: meta.date ?? null,
    title: meta.title || null,
    intro: [],
    app: null,
    file,
  };
  if (release.version !== null && !VERSION_PATTERN.test(release.version)) {
    fail(file, 1, `version ${JSON.stringify(release.version)} is not x.y.z`);
  }
  if (release.date !== null && !DATE_PATTERN.test(release.date)) {
    fail(file, 1, `date ${JSON.stringify(release.date)} is not YYYY-MM-DD`);
  }

  let surface = null;
  let group = null;
  for (let index = bodyStart; index < lines.length; index += 1) {
    const line = lines[index];
    const number = index + 1;
    if (line.startsWith('## ')) {
      const name = line.slice(3).trim();
      if (!SURFACES.includes(name)) {
        fail(file, number, `unknown section ${JSON.stringify(name)}; expected one of ${SURFACES.join(', ')}`);
      }
      surface = 'app';
      if (release[surface]) fail(file, number, `section ${name} appears twice`);
      release[surface] = {};
      group = null;
      continue;
    }
    if (line.startsWith('### ')) {
      const name = line.slice(4).trim();
      if (!surface) fail(file, number, `group ${JSON.stringify(name)} appears before any ## App section`);
      if (!GROUPS.includes(name)) {
        fail(file, number, `unknown group ${JSON.stringify(name)}; expected one of ${GROUPS.join(', ')}`);
      }
      if (release[surface][name]) fail(file, number, `group ${name} appears twice`);
      release[surface][name] = [];
      group = name;
      continue;
    }
    if (line.startsWith('- ') || line.startsWith('* ')) {
      if (!surface || !group) fail(file, number, 'a bullet must sit under a ### group inside ## App');
      const bullet = line.slice(2).trim();
      if (!bullet) fail(file, number, 'empty bullet');
      release[surface][group].push(bullet);
      continue;
    }
    if (!line.trim()) continue;
    if (surface === null) {
      release.intro.push(line.trimEnd());
      continue;
    }
    fail(file, number, `unexpected text inside a section; only "- " bullets belong under a group: ${JSON.stringify(line)}`);
  }
  return release;
};

const compareVersionsDesc = (a, b) => {
  const pa = a.split('.').map(Number);
  const pb = b.split('.').map(Number);
  for (let index = 0; index < 3; index += 1) {
    if (pa[index] !== pb[index]) return pb[index] - pa[index];
  }
  return 0;
};

/** Read `changelog/`: every released x.y.z.md plus `unreleased.md`, newest first. */
export const loadReleases = (directory) => {
  const releases = [];
  for (const name of fs.readdirSync(directory)) {
    if (!name.endsWith('.md') || name === 'README.md') continue;
    const file = path.join(directory, name);
    const release = parseRelease(fs.readFileSync(file, 'utf8'), path.relative(process.cwd(), file));
    if (name === 'unreleased.md') {
      if (release.version || release.date) fail(release.file, 1, 'unreleased.md carries no version or date');
      continue;
    }
    const stem = name.slice(0, -3);
    if (!release.version || !release.date) fail(release.file, 1, 'a release file needs version and date in its front matter');
    if (!release.title) fail(release.file, 1, 'a release file needs a title in its front matter');
    if (release.version !== stem) fail(release.file, 1, `version ${release.version} does not match the file name ${stem}`);
    if (!release.app) fail(release.file, 1, 'a release file needs an ## App section');
    releases.push(release);
  }
  releases.sort((a, b) => compareVersionsDesc(a.version, b.version));
  return { releases };
};

const renderGroups = (groups) => {
  const blocks = [];
  for (const name of GROUPS) {
    const bullets = groups?.[name];
    if (!bullets || bullets.length === 0) continue;
    blocks.push(`### ${name}\n\n${bullets.map((bullet) => `- ${bullet}`).join('\n')}\n`);
  }
  return blocks.join('\n');
};

/** GitHub Release body for one release: intro and groups, no version header. */
export const renderReleaseNotes = (release) => {
  const parts = [];
  if (release.intro.length > 0) parts.push(release.intro.join('\n'), '');
  const groups = renderGroups(release.app);
  if (groups) parts.push(groups);
  return `${parts.join('\n').trim()}\n`;
};

/** Root CHANGELOG.md: every released version's app notes, newest first. */
export const renderAppChangelog = ({ releases }) => `# Changelog\n\n${releases.map((release) => {
  const parts = [`## [${release.version}] - ${release.date}\n`];
  if (release.intro.length > 0) parts.push(`${release.intro.join('\n')}\n`);
  const groups = renderGroups(release.app);
  if (groups) parts.push(groups);
  return parts.join('\n');
}).join('\n')}`;

const groupsToJson = (groups) => Object.fromEntries(GROUPS.map((name) => [name.toLowerCase(), groups?.[name] ?? []]));

/** `changelog/index.json`: released versions only, newest first, for the app update dialog. */
export const renderIndex = ({ releases }) => `${JSON.stringify(releases.map((release) => ({
  version: release.version,
  date: release.date,
  title: release.title,
  intro: release.intro.join('\n') || null,
  app: groupsToJson(release.app),
})), null, 2)}\n`;

/** Every generated file, keyed by path relative to the repo root. */
export const renderOutputs = (loaded) => ({
  'CHANGELOG.md': renderAppChangelog(loaded),
  'changelog/index.json': renderIndex(loaded),
});

export const UNRELEASED_TEMPLATE = `---
title:
---

## App
`;

/**
 * Turn `unreleased.md` into `<version>.md` dated `date`, keeping its title,
 * and reset `unreleased.md` to the empty template. Refuses an unreleased
 * file without bullets or without a title.
 */
export const promoteUnreleased = (directory, version, date) => {
  if (!VERSION_PATTERN.test(version)) throw new Error(`version ${JSON.stringify(version)} is not x.y.z`);
  if (!DATE_PATTERN.test(date)) throw new Error(`date ${JSON.stringify(date)} is not YYYY-MM-DD`);
  const source = path.join(directory, 'unreleased.md');
  const target = path.join(directory, `${version}.md`);
  if (fs.existsSync(target)) throw new Error(`${path.relative(process.cwd(), target)} already exists`);
  const text = fs.readFileSync(source, 'utf8');
  const release = parseRelease(text, path.relative(process.cwd(), source));
  const bullets = Object.values(release.app ?? {}).flat();
  if (bullets.length === 0) throw new Error('changelog/unreleased.md has no bullets; write the release notes before releasing');
  if (!release.title) throw new Error('changelog/unreleased.md has no title; add a `title:` line to its front matter before releasing');
  const words = release.title.split(/\s+/).filter(Boolean).length;
  if (words < TITLE_WORD_RANGE[0] || words > TITLE_WORD_RANGE[1]) {
    throw new Error(`changelog/unreleased.md title must be ${TITLE_WORD_RANGE[0]}-${TITLE_WORD_RANGE[1]} words`);
  }
  const body = text.replace(/^---\n[\s\S]*?\n---\n/, '').replace(/^\n+/, '');
  fs.writeFileSync(target, `---\nversion: ${version}\ndate: ${date}\ntitle: ${release.title}\n---\n\n${body}`);
  fs.writeFileSync(source, UNRELEASED_TEMPLATE);
  return target;
};
