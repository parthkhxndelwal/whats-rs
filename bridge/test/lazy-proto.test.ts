import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { after, test } from 'node:test';
import { build } from 'esbuild';
import { lazyProto, lazyTypes } from '../lazy-proto.mjs';

const dirs: string[] = [];
after(() => {
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
});

test('message types are created on first use', async () => {
  const source = [
    'export const made = [];',
    'export const proto = {};',
    '    proto.Outer = (function() {',
    '        made.push("outer");',
    '        function Outer() {}',
    '        Outer.Inner = (function() {',
    '            made.push("inner");',
    '            function Inner() {}',
    '            return Inner;',
    '        })();',
    '        return Outer;',
    '    })();',
  ].join('\n');
  const lazy = lazyTypes(source);
  assert.ok(lazy);
  assert.equal(lazy.count, 2);
  const mod = await import(`data:text/javascript,${encodeURIComponent(lazy.source)}`);
  assert.deepEqual(mod.made, []);
  assert.equal(mod.proto.Outer.name, 'Outer');
  assert.deepEqual(mod.made, ['outer']);
  assert.equal(mod.proto.Outer.Inner.name, 'Inner');
  assert.deepEqual(mod.made, ['outer', 'inner']);
  const inner = mod.proto.Outer.Inner;
  assert.equal(mod.proto.Outer.Inner, inner);
  assert.deepEqual(mod.made, ['outer', 'inner']);
  assert.deepEqual(Object.keys(mod.proto), ['Outer']);
});

test('unexpected layouts are left as published', () => {
  assert.equal(lazyTypes('const x = 1;\n'), undefined);
  assert.equal(lazyTypes('    proto.A = (function() {\n    });\n'), undefined);
  assert.equal(lazyTypes('    proto.A = (function() {\n'), undefined);
});

type MessageType = {
  encode(message: object): { finish(): Uint8Array };
  decode(bytes: Uint8Array): object;
  getTypeUrl(): string;
};

function isMessage(value: unknown): value is MessageType {
  return typeof value === 'function'
    && typeof (value as Partial<MessageType>).encode === 'function'
    && typeof (value as Partial<MessageType>).decode === 'function';
}

function scan(proto: Record<string, unknown>): { messages: Map<string, MessageType>; getters: number } {
  const messages = new Map<string, MessageType>();
  const seen = new Set<object>();
  let getters = 0;
  const visit = (name: string, value: unknown) => {
    if ((typeof value !== 'function' && typeof value !== 'object') || value === null || seen.has(value)) return;
    seen.add(value);
    if (isMessage(value)) messages.set(name, value);
    for (const nested of Object.keys(value)) {
      const descriptor = Object.getOwnPropertyDescriptor(value, nested);
      const child = (value as Record<string, unknown>)[nested];
      if (descriptor?.get && !Object.getOwnPropertyDescriptor(value, nested)?.get) getters++;
      visit(`${name}.${nested}`, child);
    }
  };
  for (const name of Object.keys(proto)) {
    const descriptor = Object.getOwnPropertyDescriptor(proto, name);
    const value = proto[name];
    if (descriptor?.get && !Object.getOwnPropertyDescriptor(proto, name)?.get) getters++;
    visit(name, value);
  }
  return { messages, getters };
}

test('every protococktail message type works after the build transform', async () => {
  const source = readFileSync(join(process.cwd(), 'node_modules/protococktail/index.js'), 'utf8');
  const transformed = lazyTypes(source);
  assert.ok(transformed && transformed.count > 0);
  const result = await build({
    stdin: {
      contents: "export { proto, revision, waVersion } from 'protococktail';",
      resolveDir: process.cwd(),
      sourcefile: 'lazy-proto-entry.js',
    },
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: 'node22',
    write: false,
    logLevel: 'silent',
    plugins: [lazyProto()],
  });
  const dir = mkdtempSync(join(tmpdir(), 'lazy-proto-'));
  dirs.push(dir);
  const file = join(dir, 'proto.mjs');
  writeFileSync(file, result.outputFiles[0].text);
  const lazy = await import(pathToFileURL(file).href);
  const original = await import('protococktail');

  assert.deepEqual(Object.keys(lazy.proto).sort(), Object.keys(original.proto).sort());
  assert.equal(typeof Object.getOwnPropertyDescriptor(lazy.proto, 'Message')?.get, 'function');
  const before = scan(lazy.proto);
  const expected = scan(original.proto);
  assert.equal(before.getters, transformed.count);
  assert.equal(expected.getters, 0);
  assert.ok(expected.messages.size > 600);
  assert.deepEqual([...before.messages.keys()].sort(), [...expected.messages.keys()].sort());

  for (const [name, type] of before.messages) {
    const reference = expected.messages.get(name)!;
    assert.deepEqual(Buffer.from(type.encode({}).finish()), Buffer.from(reference.encode({}).finish()), name);
    const decoded = type.decode(new Uint8Array());
    assert.equal(typeof decoded, 'object', name);
    assert.equal(type.getTypeUrl(), reference.getTypeUrl(), name);
  }

  const message = { conversation: 'hello', imageMessage: { caption: 'picture' } };
  const encoded = before.messages.get('Message')!.encode(message).finish();
  assert.deepEqual(encoded, expected.messages.get('Message')!.encode(message).finish());
  const decoded = before.messages.get('Message')!.decode(encoded) as { conversation?: string; imageMessage?: { caption?: string } };
  assert.equal(decoded.conversation, 'hello');
  assert.equal(decoded.imageMessage?.caption, 'picture');
});
