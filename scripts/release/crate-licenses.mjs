#!/usr/bin/env node
// Collects the licence texts of every Rust crate built into a Linux or macOS
// release, and the sources the MPL-2.0 asks for. The Windows package uses
// packaging/desktop-crate-notices.ps1, which is tied to its own locked graph.
//
//   node scripts/release/crate-licenses.mjs <target> <new-directory>
//
// Reads Cargo's own caches, the verified texts in docs/desktop-licenses, and
// nothing else. A crate with no licence text to show stops the release.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const LICENCE_FILE = /^(licen[cs]e|copying|notice|authors|copyright|unlicense|ofl|patents)/i;
const SPDX = path.join(root, 'docs/desktop-licenses/upstream/spdx__license-list-data/c4a7237ec8f4654e867546f9f409749300f1bf4c');

/** The packages the target's graph reaches without going through dev-dependencies. */
export function shipped(metadata) {
  const nodes = new Map(metadata.resolve.nodes.map(node => [node.id, node]));
  const seen = new Set();
  const queue = [metadata.resolve.root];
  while (queue.length) {
    const id = queue.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const dep of nodes.get(id).deps) {
      if (dep.dep_kinds.some(({ kind }) => kind !== 'dev')) queue.push(dep.pkg);
    }
  }
  seen.delete(metadata.resolve.root);
  return metadata.packages.filter(({ id }) => seen.has(id))
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

/** Standard texts that satisfy a declared licence when a crate ships none. */
export function standardTexts(licence) {
  const alternatives = (licence ?? '').replace(/\//g, ' OR ').split(/\s+OR\s+/).map(part => part.replace(/[()]/g, '').trim());
  for (const wanted of ['Apache-2.0', 'MIT', 'BSD-2-Clause']) if (alternatives.includes(wanted)) return [`${wanted}.txt`];
  return [];
}

/** Licence files at the top of a crate, in its licences folder, or above it in a Git checkout. */
function licenceFiles(directory, isGit) {
  const found = [];
  const look = folder => {
    for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
      const file = path.join(folder, entry.name);
      if (entry.isDirectory()) { if (/^licen[cs]es?$/i.test(entry.name)) look(file); }
      else if (LICENCE_FILE.test(entry.name) || path.basename(folder).match(/^licen[cs]es?$/i)) found.push(file);
    }
  };
  look(directory);
  for (let folder = directory; isGit && !found.length && !fs.existsSync(path.join(folder, '.git'));) {
    const up = path.dirname(folder);
    if (up === folder) break;
    folder = up;
    look(folder);
  }
  return found;
}

function main([target, output]) {
  if (!target || !output) throw new Error('Usage: node scripts/release/crate-licenses.mjs <target> <new-directory>');
  if (fs.existsSync(output)) throw new Error(`${output} already exists`);
  const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--format-version', '1', '--filter-platform', target],
    { cwd: path.join(root, 'desktop'), encoding: 'utf8', maxBuffer: 512 * 1024 * 1024 }));
  const upstream = JSON.parse(fs.readFileSync(path.join(root, 'docs/desktop-licenses/upstream-sources.json'), 'utf8'));
  const sources = new Map(upstream.sources.map(source => [source.id, source]));
  const verified = new Map(upstream.packageResolutions.map(entry => [`${entry.name}@${entry.version}`, sources.get(entry.sourceId)]));
  fs.mkdirSync(path.join(output, 'licenses'), { recursive: true });
  const rows = [], missing = [];
  for (const crate of shipped(metadata)) {
    const key = `${crate.name}@${crate.version}`;
    const directory = path.dirname(crate.manifest_path);
    const folder = path.join(output, 'licenses', `${crate.name}-${crate.version}`);
    const add = (file, name) => { fs.mkdirSync(folder, { recursive: true }); fs.copyFileSync(file, path.join(folder, name)); };
    const files = licenceFiles(directory, !!crate.source?.startsWith('git+'));
    files.forEach((file, index) => add(file, files.findIndex(other => path.basename(other) === path.basename(file)) === index
      ? path.basename(file) : `${index}-${path.basename(file)}`));
    if (!files.length) for (const file of verified.get(key)?.files ?? []) {
      add(path.join(root, 'docs/desktop-licenses', file.storedPath), file.noticePath.replaceAll('/', '-'));
    }
    for (const extra of upstream.supplements.filter(extra => extra.name === crate.name)) {
      add(path.join(root, 'docs/desktop-licenses', extra.storedPath), extra.noticePath);
    }
    let note = '';
    if (!fs.existsSync(folder)) {
      const texts = standardTexts(crate.license);
      if (!texts.length) { missing.push(`${key} (${crate.license ?? 'no licence declared'})`); continue; }
      for (const text of texts) add(path.join(SPDX, text), text);
      note = ' Its package has no licence file, so the standard text is included.';
      fs.writeFileSync(path.join(folder, 'AUTHORS.txt'), `${crate.name} ${crate.version}\n${crate.authors.join('\n')}\n${crate.repository ?? ''}\n`);
    }
    if (/MPL-2\.0/.test(crate.license ?? '')) {
      // <registry>/src/<index>/<crate> has its unmodified archive in <registry>/cache/<index>.
      const archive = path.join(directory.replace(/([\\/])src([\\/][^\\/]+[\\/][^\\/]+)$/, '$1cache$2') + '.crate');
      if (!fs.existsSync(archive)) { missing.push(`${key} (MPL-2.0 source archive)`); continue; }
      fs.mkdirSync(path.join(output, 'MPL-SOURCES'), { recursive: true });
      fs.copyFileSync(archive, path.join(output, 'MPL-SOURCES', path.basename(archive)));
      note += ' Its source is in MPL-SOURCES.';
    }
    rows.push(`- **${crate.name} ${crate.version}**: ${crate.license ?? 'see its files'}. ${crate.repository ?? ''}${note}`);
  }
  if (missing.length) throw new Error(`No licence text or source for:\n  ${missing.join('\n  ')}`);
  fs.writeFileSync(path.join(output, 'CRATE-NOTICES.md'), [
    '# Rust crate notices', '',
    `The ${rows.length} crates in the locked \`${target}\` build. Their texts are in \`licenses/\`. Crates under the MPL-2.0 come with their unmodified source archives in \`MPL-SOURCES/\`.`,
    '', ...rows, '',
  ].join('\n'));
  fs.writeFileSync(path.join(output, 'DISCLOSURES.md'), ['# Disclosures', '', ...upstream.disclosures.map(line => `- ${line}`), ''].join('\n'));
  console.log(`Collected licences for ${rows.length} crates in ${output}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(process.argv.slice(2)); } catch (error) { console.error(error.message); process.exit(1); }
}
