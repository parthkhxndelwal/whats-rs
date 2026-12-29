#!/usr/bin/env node
// Bump the desktop product version and keep its lockfile entry in step.
//
//   node scripts/release/bump-version.mjs 1.0.0
//
// Legacy `crates/dak` keeps its historical 1.0.0-rc.* version; the new
// desktop app in `desktop/` is the release product.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const VERSION_PATTERN = /^\d+\.\d+\.\d+$/;

export const validateVersion = (version) => {
  if (!VERSION_PATTERN.test(version)) {
    throw new Error(`version ${JSON.stringify(version)} must be x.y.z (for example 1.0.0)`);
  }
};

export const replaceCargoTomlVersion = (text, version) => {
  validateVersion(version);
  const newline = text.includes('\r\n') ? '\r\n' : '\n';
  const lines = text.split(/\r?\n/);
  let inPackage = false;
  let foundSection = false;
  let replaced = false;
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (/^\[.*\]\s*$/.test(line)) {
      inPackage = line.trim() === '[package]';
      if (inPackage) foundSection = true;
      continue;
    }
    if (inPackage && !replaced && /^version\s*=\s*"[^"]+"\s*$/.test(line)) {
      lines[index] = `version = "${version}"`;
      replaced = true;
    }
  }
  if (!foundSection) throw new Error('desktop/Cargo.toml has no [package] section');
  if (!replaced) throw new Error('desktop/Cargo.toml has no [package] version');
  // Preserve a final newline exactly as read.
  return lines.join(newline);
};

export const replaceCargoLockVersion = (text, packageName, version) => {
  validateVersion(version);
  const newline = text.includes('\r\n') ? '\r\n' : '\n';
  const lines = text.split(/\r?\n/);
  let foundPackage = false;
  let replaced = false;
  for (let index = 0; index < lines.length; index += 1) {
    if (lines[index] === `name = "${packageName}"`) {
      foundPackage = true;
      if (index + 1 < lines.length && /^version\s*=\s*"[^"]+"\s*$/.test(lines[index + 1])) {
        lines[index + 1] = `version = "${version}"`;
        replaced = true;
        break;
      }
    }
  }
  if (!foundPackage) throw new Error(`Cargo.lock has no ${packageName} package entry`);
  if (!replaced) throw new Error(`Cargo.lock has no version beside ${packageName}`);
  return lines.join(newline);
};

const isDirectRun = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectRun) {
  const version = process.argv[2];
  try {
    if (!version) {
      console.error('Usage: node scripts/release/bump-version.mjs <version>');
      console.error('Example: node scripts/release/bump-version.mjs 1.0.0');
      process.exit(1);
    }
    validateVersion(version);
    const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
    const tomlPath = path.join(root, 'desktop', 'Cargo.toml');
    const lockPath = path.join(root, 'desktop', 'Cargo.lock');
    const toml = fs.readFileSync(tomlPath, 'utf8');
    const lock = fs.readFileSync(lockPath, 'utf8');
    fs.writeFileSync(tomlPath, replaceCargoTomlVersion(toml, version));
    fs.writeFileSync(lockPath, replaceCargoLockVersion(lock, 'whats-rs', version));
    console.log(`Bumped desktop/Cargo.toml and desktop/Cargo.lock to ${version}`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
