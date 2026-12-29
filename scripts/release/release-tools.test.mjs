import assert from 'node:assert/strict';
import test from 'node:test';

import { replaceCargoLockVersion, replaceCargoTomlVersion, validateVersion } from './bump-version.mjs';
import { expectedAssets, verifyReleaseAssets } from './verify-release-assets.mjs';

test('bumps only the desktop [package] version and keeps the lockfile entry in step', () => {
  const cargoToml = `[workspace]\nmembers = []\n\n[package]\nname = "whats-rs"\nversion = "0.23.0-beta.1"\nedition = "2024"\n\n[dependencies]\nfoo = "1"\n`;
  const bumped = replaceCargoTomlVersion(cargoToml, '1.0.0');
  assert.match(bumped, /^name = "whats-rs"\nversion = "1\.0\.0"/m);
  assert.equal(bumped.includes('0.23.0-beta.1'), false);
  assert.equal(bumped.includes('foo = "1"'), true);
  assert.equal(replaceCargoTomlVersion(bumped, '1.0.1').includes('version = "1.0.1"'), true);
  assert.throws(() => replaceCargoTomlVersion(cargoToml, '1.0.0-beta.1'), /must be x\.y\.z/);

  const lock = `[[package]]\nname = "other"\nversion = "9.9.9"\n\n[[package]]\nname = "whats-rs"\nversion = "0.23.0-beta.1"\ndependencies = []\n`;
  const nextLock = replaceCargoLockVersion(lock, 'whats-rs', '1.0.0');
  assert.match(nextLock, /name = "whats-rs"\nversion = "1\.0\.0"/);
  assert.match(nextLock, /name = "other"\nversion = "9\.9\.9"/);
  assert.throws(() => validateVersion('v1.0.0'), /must be x\.y\.z/);
});

test('the draft release inventory requires every asset exactly once with a positive size', () => {
  const version = '1.0.0';
  const names = expectedAssets(version);
  assert.equal(names.length, 12);
  const release = { draft: true, assets: names.map((name) => ({ name, size: 10 })) };
  assert.deepEqual(verifyReleaseAssets(release, version), names);
  assert.throws(() => verifyReleaseAssets({ ...release, draft: false }, version), /not a draft/);
  assert.throws(
    () => verifyReleaseAssets({ ...release, assets: release.assets.slice(1) }, version),
    /Expected exactly one/,
  );
  assert.throws(
    () => verifyReleaseAssets({ ...release, assets: release.assets.map((asset) => asset.name === 'checksums.txt' ? { ...asset, size: 0 } : asset) }, version),
    /invalid size/,
  );
  assert.throws(
    () => verifyReleaseAssets({ ...release, assets: [...release.assets, { name: 'stale-extra.exe', size: 10 }] }, version),
    /Unexpected release assets: stale-extra\.exe/,
  );
});
