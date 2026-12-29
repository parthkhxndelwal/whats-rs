#!/usr/bin/env node
// Prepare a stable release from `changelog/unreleased.md`:
//   1. promote unreleased notes to `changelog/<version>.md`,
//   2. bump desktop/Cargo.toml and desktop/Cargo.lock,
//   3. regenerate CHANGELOG.md and changelog/index.json.
//
//   node scripts/release/prepare.mjs 1.0.0 [--date YYYY-MM-DD]
//
// Review and commit the result, merge it to main, then push tag v<version>.
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const version = process.argv[2];
const dateIndex = process.argv.indexOf('--date');
const date = dateIndex >= 0 ? process.argv[dateIndex + 1] : undefined;
if (!version) {
  console.error('Usage: node scripts/release/prepare.mjs <version> [--date YYYY-MM-DD]');
  console.error('Example: node scripts/release/prepare.mjs 1.0.0');
  process.exit(1);
}

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const run = (args) => execFileSync(process.execPath, args, { cwd: root, stdio: 'inherit' });
try {
  const buildArgs = ['scripts/changelog/build.mjs', '--release', version];
  if (date) buildArgs.push('--date', date);
  run(buildArgs);
  run(['scripts/release/bump-version.mjs', version]);
  run(['scripts/changelog/build.mjs']);
  console.log(`\nPrepared ${version}. Review the changes, merge to main, then push tag v${version}.`);
} catch (error) {
  process.exit(typeof error?.status === 'number' ? error.status : 1);
}
