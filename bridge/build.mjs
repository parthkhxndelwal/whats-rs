import { cpSync, existsSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { mkdtempSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { createRequire } from 'node:module';
import { build } from 'esbuild';
import { lazyProto } from './lazy-proto.mjs';

const json = p => JSON.parse(readFileSync(p, 'utf8'));
const require = createRequire(import.meta.url);
rmSync('dist', { recursive: true, force: true });

// baileys-voip resolves its WASM file from a URL next to its own module. Bundled
// into dist/bridge.mjs, point it at the copy we put beside the bundle instead.
const voipWasm = {
  name: 'voip-wasm-path',
  setup(plugin) {
    plugin.onLoad({ filter: /baileys-voip[\\/]dist[\\/]wasm\.js$/ }, args => {
      const source = readFileSync(args.path, 'utf8');
      return {
        contents: source.replace("new URL('../pkg/baileys_voip_bg.wasm', import.meta.url)", "new URL('./baileys_voip_bg.wasm', import.meta.url)"),
        loader: 'js',
      };
    });
  },
};

const result = await build({
  entryPoints: ['src/main.ts'],
  outfile: 'dist/bridge.mjs',
  bundle: true, minify: true, platform: 'node', format: 'esm', target: 'node22', metafile: true, legalComments: 'none',
  plugins: [voipWasm, lazyProto()],
  // Optional Baileys peers, and the native WebRTC relay that cannot live in a JS bundle.
  external: ['jimp', 'sharp', 'link-preview-js', 'audio-decode', 'better-sqlite3', 'bufferutil', 'utf-8-validate', 'node-datachannel'],
  banner: { js: "import{createRequire as __cr}from'node:module';import{fileURLToPath as __fu}from'node:url';import{dirname as __dn}from'node:path';const require=__cr(import.meta.url),__filename=__fu(import.meta.url),__dirname=__dn(__filename);" },
  define: { BAILEYS_VERSION: JSON.stringify(json('node_modules/baileys/package.json').version), BRIDGE_VERSION: JSON.stringify(json('package.json').version) },
});
const [out] = Object.values(result.metafile.outputs);
console.log(`bridge.mjs ${(out.bytes / 1e6).toFixed(2)} MB`);
// One character outside ASCII makes Node keep the whole bundle at two bytes a
// character. String literals are escaped by esbuild; regex literals are not, so
// fail the build rather than silently doubling the bundle's string memory.
const wide = readFileSync('dist/bridge.mjs', 'utf8').match(/[^\x00-\x7f]/g);
if (wide) {
  throw new Error(`bridge.mjs has ${wide.length} non-ASCII characters (${[...new Set(wide)].slice(0, 8).map(c => c.codePointAt(0).toString(16)).join(' ')}) and takes twice the memory; escape them.`);
}

// The calling engine's WebAssembly module (loaded next to the bundle).
cpSync('node_modules/baileys-voip/pkg/baileys_voip_bg.wasm', 'dist/baileys_voip_bg.wasm');

// Some packages load .wasm files from a folder next to their code. Keep those folders next to the bundle.
const folders = new Set(Object.keys(result.metafile.inputs).map(dirname));
for (const f of folders) for (const sub of existsSync(f) ? readdirSync(f, { withFileTypes: true }) : []) {
  if (sub.isDirectory() && sub.name !== 'node_modules' && existsSync(join(f, sub.name)) && readdirSync(join(f, sub.name)).some(x => x.endsWith('.wasm'))) {
    cpSync(join(f, sub.name), join('dist', sub.name), { recursive: true });
  }
}

// node-datachannel loads a native binary and optional platform package at runtime.
// Keep the package and the installed platform binaries beside the bundle so the
// packaged app can dial WhatsApp's media relay without the source tree.
const copyPkg = name => {
  const from = join('node_modules', name);
  const to = join('dist', 'node_modules', name);
  if (!existsSync(from)) return;
  cpSync(from, to, { recursive: true, dereference: true });
};
copyPkg('node-datachannel');
copyPkg('detect-libc');
for (const entry of existsSync('node_modules/@node-datachannel') ? readdirSync('node_modules/@node-datachannel', { withFileTypes: true }) : []) {
  if (entry.isDirectory()) copyPkg(join('@node-datachannel', entry.name));
}

// A bundle can build and still not start. Prove that it does.
const dir = mkdtempSync(join(tmpdir(), 'dak-build-'));
const run = spawnSync(process.execPath, ['dist/bridge.mjs', dir], { input: '{"id":1,"method":"hello","params":{"protocol":1}}\n', timeout: 20_000, encoding: 'utf8' });
rmSync(dir, { recursive: true, force: true });
if (run.status !== 0 || !run.stdout.includes('"baileys"')) {
  console.error(run.stderr.slice(-2000));
  throw new Error('the built bridge does not start');
}
console.log(run.stdout.trim());
