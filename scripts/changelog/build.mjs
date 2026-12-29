#!/usr/bin/env node
// Render the changelog outputs from `changelog/`.
//
//   node scripts/changelog/build.mjs                 write CHANGELOG.md and changelog/index.json
//   node scripts/changelog/build.mjs --check         exit 1 when committed outputs are stale
//   node scripts/changelog/build.mjs --release 1.0.0 [--date YYYY-MM-DD]
//                                                    promote unreleased.md, then write outputs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { loadReleases, promoteUnreleased, renderOutputs } from './lib.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const changelogDirectory = path.join(repoRoot, 'changelog');
const args = process.argv.slice(2);
const readFlag = (name) => {
  const index = args.indexOf(name);
  return index >= 0 ? args[index + 1] ?? null : null;
};
const check = args.includes('--check');
const releaseVersion = readFlag('--release');

try {
  if (releaseVersion) {
    const date = readFlag('--date') ?? new Date().toISOString().slice(0, 10);
    const created = promoteUnreleased(changelogDirectory, releaseVersion, date);
    console.log(`Promoted changelog/unreleased.md to ${path.relative(repoRoot, created)}`);
  }
  const outputs = renderOutputs(loadReleases(changelogDirectory));
  const stale = [];
  for (const [relativePath, content] of Object.entries(outputs)) {
    const target = path.join(repoRoot, relativePath);
    const current = fs.existsSync(target) ? fs.readFileSync(target, 'utf8') : null;
    if (current === content) continue;
    if (check) {
      stale.push(relativePath);
      continue;
    }
    fs.writeFileSync(target, content);
    console.log(`Wrote ${relativePath}`);
  }
  if (check && stale.length > 0) {
    console.error(`Generated changelog files are out of date: ${stale.join(', ')}. Run "node scripts/changelog/build.mjs" and commit the result.`);
    process.exit(1);
  }
  if (check) console.log('Changelog outputs are up to date.');
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
