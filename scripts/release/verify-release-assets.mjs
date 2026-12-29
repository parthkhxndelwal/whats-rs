#!/usr/bin/env node
// Verify that a staged GitHub release carries every desktop release asset
// exactly once, with a positive size, before the draft is published.
//
//   node scripts/release/verify-release-assets.mjs <release.json> <version>
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const expectedAssets = (version) => {
  const windows = `whats-rs-v${version}-x86_64-pc-windows-msvc`;
  return [
    ...[
      `${windows}.zip`,
      `${windows}-setup.exe`,
      `whats-rs-v${version}-x86_64-unknown-linux-gnu.tar.gz`,
      `whats-rs-${version}-x86_64.AppImage`,
      `whats-rs-v${version}-macos-arm64.dmg`,
    ].flatMap((name) => [name, `${name}.sha256`]),
    'checksums.txt',
    'checksums.txt.sig',
  ];
};

export function verifyReleaseAssets(release, version) {
  if (!release || typeof release !== 'object') throw new Error('release metadata is missing');
  if (release.draft !== undefined && release.draft !== true) throw new Error('release is not a draft');
  if (!Array.isArray(release.assets)) throw new Error('release assets are missing');
  const names = expectedAssets(version);
  for (const name of names) {
    const matches = release.assets.filter((asset) => asset?.name === name);
    if (matches.length !== 1) throw new Error(`Expected exactly one ${name}, found ${matches.length}`);
    if (!Number.isSafeInteger(matches[0].size) || matches[0].size <= 0) {
      throw new Error(`${name} has invalid size ${matches[0].size}`);
    }
  }
  const unexpected = release.assets
    .map((asset) => asset?.name)
    .filter((name) => typeof name !== 'string' || !names.includes(name));
  if (unexpected.length > 0) {
    throw new Error(`Unexpected release assets: ${unexpected.map(String).join(', ')}`);
  }
  return names;
}

const isDirectRun = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectRun) {
  const [releaseJsonPath, version] = process.argv.slice(2);
  if (!releaseJsonPath || !version) {
    console.error('usage: verify-release-assets.mjs <release.json> <version>');
    process.exit(2);
  }
  try {
    const release = JSON.parse(fs.readFileSync(releaseJsonPath, 'utf8'));
    const names = verifyReleaseAssets(release, version);
    console.log(`Verified ${names.length} draft release assets for ${version}.`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
