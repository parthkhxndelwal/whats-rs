import { readFileSync } from 'node:fs';

// WhatsApp's message definitions create every type at startup, which costs the
// bridge several megabytes for types it never uses. Each generated type is one
// `parent.Name = (function() { ... })();` block; this makes it run on first use.
// Anything that does not look like that is left exactly as published.
const OPEN = /^(\s+)([A-Za-z_$][\w$]*)\.([A-Za-z_$][\w$]*) = \(function\(\) \{$/;
const HELPER = `
function $lazy(target, name, make) {
    const set = value => Object.defineProperty(target, name, { value, enumerable: true, configurable: true, writable: true });
    Object.defineProperty(target, name, { get: () => (set(make()), target[name]), set, enumerable: true, configurable: true });
}
`;

/** The source with lazily created types, or undefined when its layout is not the expected one. */
export function lazyTypes(source) {
  const lines = source.split(/\r?\n/);
  const open = [];
  let count = 0;
  for (let i = 0; i < lines.length; i++) {
    const start = OPEN.exec(lines[i]);
    if (start) {
      const [, indent, parent, name] = start;
      lines[i] = `${indent}$lazy(${parent}, "${name}", (function() {`;
      open.push(indent);
      count++;
    } else if (open.length && lines[i] === `${open.at(-1)}})();`) {
      lines[i] = `${open.pop()}}));`;
    }
  }
  if (!count || open.length) return undefined;
  return { source: lines.join('\n') + HELPER, count };
}

/** esbuild plugin that rewrites protococktail's generated message types in the bundle. */
export function lazyProto() {
  return {
    name: 'lazy-proto',
    setup(plugin) {
      plugin.onLoad({ filter: /protococktail[\\/]index\.js$/ }, args => {
        const lazy = lazyTypes(readFileSync(args.path, 'utf8'));
        if (!lazy) {
          console.log('message definitions have a new layout; bundled as published');
          return undefined;
        }
        console.log(`message types created on first use: ${lazy.count}`);
        return { contents: lazy.source, loader: 'js' };
      });
    },
  };
}
