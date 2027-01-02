import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { afterEach, beforeEach, test } from 'node:test';
import type { WASocket } from 'baileys';
import { Store } from '../src/store.ts';
import { WhatsApp } from '../src/wa.ts';

const ME = '919800000009@s.whatsapp.net';
const PEER = '919800000001@s.whatsapp.net';
const PEER2 = '919800000002@s.whatsapp.net';
const GROUP = '120363000000000001@g.us';
const PHOTO_URL = 'https://pps.whatsapp.net/v/t61.24694-24/synthetic.jpg';
const BYTES = Buffer.from('synthetic-image-bytes');
const originalFetch = globalThis.fetch;

class FakeSocket extends EventEmitter {
  status = 'open';
  user = { id: ME, name: 'Synthetic' };
  ev = this;
  calls: { chat: string; type: string; timeout?: number }[] = [];
  result?: string;
  error?: unknown;
  handler?: (chat: string, type: string, timeout?: number) => string | undefined | Promise<string | undefined>;
  destroyCalls = 0;

  getStatus() { return this.status; }

  async destroy() {
    this.destroyCalls++;
    this.status = 'destroyed';
  }

  async logout() {}

  profilePictureUrl(chat: string, type: 'preview' | 'image' = 'preview', timeoutMs?: number) {
    this.calls.push({ chat, type, timeout: timeoutMs });
    if (this.handler) return Promise.resolve().then(() => this.handler!(chat, type, timeoutMs));
    if (this.error !== undefined) return Promise.reject(this.error);
    return Promise.resolve(this.result);
  }
}

type FetchCall = { url: string; init: RequestInit };
let dir: string, store: Store, sock: FakeSocket, wa: WhatsApp, live: any[], fetchCalls: FetchCall[];

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'dak-photo-'));
  store = new Store(join(dir, 'bridge.db'));
  sock = new FakeSocket();
  live = [];
  fetchCalls = [];
  wa = new WhatsApp(dir, store, e => live.push(e), () => {});
  wa.attach(sock as unknown as WASocket, async () => {});
});

afterEach(async () => {
  globalThis.fetch = originalFetch;
  await wa.close().catch(() => {});
  store.close();
  rmSync(dir, { recursive: true, force: true });
});

const photoDir = () => join(dir, 'profile-photos');
const photoFiles = () => {
  try { return readdirSync(photoDir()).filter(name => name !== 'index.json'); }
  catch { return []; }
};

function stubFetch(handler: (url: string, init: RequestInit) => Response | Promise<Response>) {
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
    const options = init ?? {};
    fetchCalls.push({ url, init: options });
    return await handler(url, options);
  }) as typeof fetch;
}

function imageResponse(bytes: Uint8Array = BYTES, headers: Record<string, string> = {}) {
  return new Response(Buffer.from(bytes), { status: 200, headers: { 'content-type': 'image/jpeg', ...headers } });
}

const tick = () => new Promise<void>(resolve => setImmediate(resolve));
async function until(condition: () => boolean) {
  // By the clock: file work takes many more turns on a slow disk.
  for (const end = performance.now() + 5_000; performance.now() < end;) {
    if (condition()) return;
    await tick();
  }
  throw new Error('condition not reached');
}

const loggedOut = () => ({
  connection: 'close' as const,
  lastDisconnect: {
    error: Object.assign(new Error('logged out'), { output: { statusCode: 401 } }),
    date: new Date(),
    initiatedBy: 'server' as const,
  },
});

test('picture notifications evict positive and negative cache entries including groups', async () => {
  sock.result = PHOTO_URL;
  stubFetch(() => imageResponse());
  const first = await wa.profilePhoto({chat: PEER});
  sock.emit('contacts.update', [{id:PEER, imgUrl:'removed'}]);
  assert.deepEqual(live.at(-1), {event:'photoChanged',chat:PEER,removed:true});
  assert.equal((await wa.profilePhoto({chat:PEER})).path, null);
  sock.emit('contacts.update', [{id:PEER, imgUrl:'changed'}]);
  const next = await wa.profilePhoto({chat:PEER});
  assert.ok(next.path && next.path !== first.path);
  sock.emit('contacts.update', [{id:GROUP, imgUrl:'removed'}]);
  assert.equal((await wa.profilePhoto({chat:GROUP})).path, null);
});

test('fetches a preview photo into a generated safe path and reuses the cache', async () => {
  sock.result = PHOTO_URL;
  stubFetch(() => imageResponse());
  const result = await wa.profilePhoto({ chat: PEER });
  assert.ok(result.path, 'a photo path is returned');
  const path = result.path!;
  const relative = path.slice(dir.length + 1);
  assert.equal(dirname(path), photoDir());
  assert.match(basename(path), /^[a-f0-9]{32}\.jpg$/);
  assert.ok(!relative.includes(PEER) && !relative.includes('9198') && !relative.includes('whatsapp'));
  assert.equal(statSync(path).size, BYTES.byteLength);
  assert.deepEqual(readFileSync(path), BYTES);

  assert.equal(sock.calls.length, 1);
  assert.equal(sock.calls[0]!.chat, PEER);
  assert.equal(sock.calls[0]!.type, 'preview');
  assert.ok(typeof sock.calls[0]!.timeout === 'number' && sock.calls[0]!.timeout! > 0 && sock.calls[0]!.timeout! <= 10_000);
  assert.equal(fetchCalls.length, 1);
  assert.equal(fetchCalls[0]!.url, PHOTO_URL);
  assert.equal(fetchCalls[0]!.init.redirect, 'manual');
  assert.ok(fetchCalls[0]!.init.signal instanceof AbortSignal);

  const again = await wa.profilePhoto({ chat: PEER });
  assert.deepEqual(again, result);
  assert.equal(sock.calls.length, 1, 'fresh positive cache avoids the network');
  assert.equal(fetchCalls.length, 1);

  const index = readFileSync(join(photoDir(), 'index.json'), 'utf8');
  assert.ok(!index.includes(PEER) && !index.includes('9198') && !index.includes('pps.whatsapp.net'));
  assert.deepEqual(photoFiles().filter(name => name.includes('.tmp') || name.startsWith('.')), []);
});

test('stores png and webp photos with matching safe extensions', async () => {
  sock.result = PHOTO_URL;
  stubFetch((url, init) => {
    void url; void init;
    return imageResponse(BYTES, { 'content-type': 'image/png; charset=binary' });
  });
  const png = await wa.profilePhoto({ chat: PEER });
  assert.ok(png.path?.endsWith('.png'));
  assert.equal(statSync(png.path!).size, BYTES.byteLength);

  sock.result = PHOTO_URL;
  stubFetch(() => imageResponse(BYTES, { 'content-type': 'image/webp' }));
  const webp = await wa.profilePhoto({ chat: PEER2 });
  assert.ok(webp.path?.endsWith('.webp'));
  assert.equal(statSync(webp.path!).size, BYTES.byteLength);
});

test('missing and denied photos return null gracefully and are negatively cached', async () => {
  sock.result = undefined;
  assert.deepEqual(await wa.profilePhoto({ chat: PEER }), { path: null });
  assert.deepEqual(await wa.profilePhoto({ chat: PEER }), { path: null });
  assert.equal(sock.calls.length, 1, 'negative cache avoids a repeat lookup');
  assert.equal(fetchCalls.length, 0);

  sock.error = Object.assign(new Error('item-not-found'), { data: 404 });
  assert.deepEqual(await wa.profilePhoto({ chat: GROUP }), { path: null });
  assert.equal(sock.calls.length, 2);
  sock.error = undefined;
  assert.deepEqual(await wa.profilePhoto({ chat: GROUP }), { path: null });
  assert.equal(sock.calls.length, 2, 'denial is negatively cached too');

  sock.error = Object.assign(new Error('forbidden'), { output: { statusCode: 403 } });
  assert.deepEqual(await wa.profilePhoto({ chat: PEER2 }), { path: null });
  assert.equal(sock.calls.length, 3);
  assert.equal(fetchCalls.length, 0);
  assert.deepEqual(photoFiles(), []);
});

test('unexpected urls and malformed chats are rejected before any fetch', async () => {
  const urls = [
    'http://pps.whatsapp.net/v/a.jpg',
    'https://evil.example/v/a.jpg',
    'https://pps.whatsapp.net.evil.example/v/a.jpg',
    'https://user:pass@pps.whatsapp.net/v/a.jpg',
    'https://pps.whatsapp.net:444/v/a.jpg',
    'https://pps.whatsapp.net\\@evil.example/v/a.jpg',
    'javascript:alert(1)',
    'not a url',
    '',
  ];
  for (const url of urls) {
    sock.result = url;
    await assert.rejects(wa.profilePhoto({ chat: PEER }), /unexpected profile photo URL/, url);
  }
  assert.equal(fetchCalls.length, 0);
  assert.equal(sock.calls.length, urls.length);

  for (const chat of ['', '../../etc/passwd', 'person@evil.example', 'status@broadcast', 'x@s.whatsapp.net/../a', 'a b@s.whatsapp.net', '123@newsletter']) {
    await assert.rejects(wa.profilePhoto({ chat } as any), /invalid chat/, chat);
  }
  assert.equal(sock.calls.length, urls.length, 'malformed chats never reach Baileys');
  assert.equal(existsSync(photoDir()), false);
});

test('rejects redirects, bad statuses, wrong content types, empty and oversized bodies', async () => {
  sock.result = PHOTO_URL;

  stubFetch(() => new Response(null, { status: 302, headers: { location: 'https://pps.whatsapp.net/v/other.jpg' } }));
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /redirect rejected/);
  assert.equal(fetchCalls.at(-1)!.init.redirect, 'manual');

  stubFetch(() => new Response('nope', { status: 403, headers: { 'content-type': 'text/plain' } }));
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /request failed/);

  stubFetch(() => new Response('<html></html>', { status: 200, headers: { 'content-type': 'text/html' } }));
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /unexpected profile photo content type/);

  stubFetch(() => new Response('<svg/>', { status: 200, headers: { 'content-type': 'image/svg+xml' } }));
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /unexpected profile photo content type/);

  stubFetch(() => new Response(Buffer.from('x'), { status: 200, headers: { 'content-type': 'image/jpeg', 'content-length': String(3 * 1024 * 1024) } }));
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /exceeds size limit/);

  stubFetch(() => {
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array(1024 * 1024));
        controller.enqueue(new Uint8Array(1024 * 1024 + 1));
        controller.close();
      },
    });
    return new Response(body, { status: 200, headers: { 'content-type': 'image/jpeg' } });
  });
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /exceeds size limit/);

  stubFetch(() => new Response(new Uint8Array(0), { status: 200, headers: { 'content-type': 'image/jpeg' } }));
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /profile photo empty/);

  assert.deepEqual(photoFiles(), []);
  assert.equal(existsSync(photoDir()), false, 'rejected photos leave no cache directory');
});

test('offline lookups reuse persisted photos and otherwise fail clearly', async () => {
  sock.result = PHOTO_URL;
  stubFetch(() => imageResponse());
  const first = await wa.profilePhoto({ chat: PEER });
  assert.ok(first.path);

  await wa.close();
  store.close();
  store = new Store(join(dir, 'bridge.db'));
  wa = new WhatsApp(dir, store, () => {}, () => {});

  assert.deepEqual(await wa.profilePhoto({ chat: PEER }), first);
  await assert.rejects(wa.profilePhoto({ chat: PEER2 }), /offline/);
  assert.equal(fetchCalls.length, 1);
});

test('concurrent requests are bounded and duplicate requests are coalesced', async () => {
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  sock.handler = async () => {
    await gate;
    return PHOTO_URL;
  };
  stubFetch(() => imageResponse());
  const a = wa.profilePhoto({ chat: PEER });
  const b = wa.profilePhoto({ chat: PEER });
  await until(() => sock.calls.length === 1);
  await tick();
  assert.equal(sock.calls.length, 1, 'same chat shares one in-flight lookup');
  release();
  const [ra, rb] = await Promise.all([a, b]);
  assert.ok(ra.path && ra.path === rb.path);
  assert.equal(fetchCalls.length, 1);

  // Fresh chats for the concurrency bound.
  const chats = Array.from({ length: 10 }, (_, i) => `9198000010${String(i).padStart(2, '0')}@s.whatsapp.net`);
  let active = 0, peak = 0;
  sock.calls = [];
  sock.handler = async () => {
    active++;
    peak = Math.max(peak, active);
    await new Promise(resolve => setTimeout(resolve, 25));
    active--;
    return PHOTO_URL;
  };
  const results = await Promise.all(chats.map(chat => wa.profilePhoto({ chat })));
  assert.equal(results.filter(r => r.path).length, chats.length);
  assert.ok(peak >= 1 && peak <= 2, `peak concurrency was ${peak}`);
  assert.equal(sock.calls.length, chats.length);
});

test('rate-limited lookups pause and retry until the picture arrives', async () => {
  sock.result = PHOTO_URL;
  let calls = 0;
  sock.handler = () => {
    calls++;
    if (calls < 3) throw Object.assign(new Error('rate-overlimit'), { statusCode: 429 });
    return PHOTO_URL;
  };
  stubFetch(() => imageResponse());
  const started = Date.now();
  const result = await wa.profilePhoto({ chat: PEER });
  assert.ok(result.path, 'the retry succeeds');
  assert.equal(sock.calls.length, 3);
  const elapsed = Date.now() - started;
  assert.ok(elapsed >= 800 && elapsed < 6_000, `elapsed ${elapsed}ms`);
  assert.equal(fetchCalls.length, 1);
});

test('lookups are spaced apart and at most two run at once', async () => {
  stubFetch(() => imageResponse());
  const times: number[] = [];
  sock.handler = () => {
    times.push(performance.now());
    return PHOTO_URL;
  };
  await Promise.all([PEER, PEER2, GROUP].map(chat => wa.profilePhoto({ chat })));
  assert.equal(times.length, 3);
  for (let i = 1; i < times.length; i++) {
    const gap = times[i]! - times[i - 1]!;
    assert.ok(gap >= 75, `lookups ${i - 1} and ${i} were only ${gap.toFixed(1)}ms apart`);
  }

  let active = 0, peak = 0, started = 0;
  const finish: (() => void)[] = [];
  sock.handler = () => new Promise<string>(resolve => {
    active++;
    started++;
    peak = Math.max(peak, active);
    finish.push(() => {
      active--;
      resolve(PHOTO_URL);
    });
  });
  const chats = ['919800003001@s.whatsapp.net', '919800003002@s.whatsapp.net', '919800003003@s.whatsapp.net'];
  const jobs = chats.map(chat => wa.profilePhoto({ chat }));
  await until(() => started === 2);
  await new Promise(resolve => setTimeout(resolve, 250));
  assert.equal(started, 2, 'the third lookup waits for a concurrency slot');
  finish.shift()!();
  await until(() => started === 3);
  assert.equal(peak, 2);
  while (finish.length) finish.shift()!();
  const results = await Promise.all(jobs);
  assert.ok(results.every(result => result.path));
});

test('lookup retries stop after three failures and release the slot', async () => {
  stubFetch(() => imageResponse());
  let calls = 0;
  sock.handler = chat => {
    if (chat === PEER) {
      calls++;
      throw new Error('temporary failure');
    }
    return PHOTO_URL;
  };
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /profile photo unavailable/);
  assert.equal(calls, 3);
  const other = await wa.profilePhoto({ chat: PEER2 });
  assert.ok(other.path, 'the slot is released after giving up');
});

test('a lookup on a lost socket is not retried without a stale picture', async () => {
  sock.handler = () => {
    sock.status = 'closed';
    throw new Error('connection closed');
  };
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /profile photo unavailable/);
  assert.equal(sock.calls.length, 1, 'no retry is sent to the dead socket');
});

test('a rate limit on one chat pauses queued slot waiters too', async () => {
  stubFetch(() => imageResponse());
  const calls: { chat: string; at: number }[] = [];
  const started = performance.now();
  sock.handler = chat => {
    calls.push({ chat, at: performance.now() - started });
    if (chat === PEER && calls.filter(call => call.chat === PEER).length === 1) {
      throw Object.assign(new Error('rate-overlimit'), { statusCode: 429 });
    }
    return PHOTO_URL;
  };
  const chats = [PEER, PEER2, GROUP];
  const results = await Promise.all(chats.map(chat => wa.profilePhoto({ chat })));
  assert.ok(results.every(result => result.path));
  assert.equal(calls.length, 4, 'one refused lookup and three successful ones');
  for (const call of calls.slice(1)) {
    assert.ok(call.at >= 800, `${call.chat} asked during the pause after ${call.at.toFixed(1)}ms`);
  }
  for (let i = 2; i < calls.length; i++) {
    const gap = calls[i]!.at - calls[i - 1]!.at;
    assert.ok(gap >= 70, `spaced lookups ${i - 1} and ${i} were only ${gap.toFixed(1)}ms apart`);
  }
});

test('fullPhoto waits for a photo lookup slot', async () => {
  const releases: (() => void)[] = [];
  const types: string[] = [];
  sock.handler = (_chat, type) => new Promise<string>(resolve => {
    types.push(type);
    releases.push(() => resolve(PHOTO_URL));
  });
  stubFetch(() => imageResponse());
  const first = wa.profilePhoto({ chat: PEER });
  const second = wa.profilePhoto({ chat: PEER2 });
  await until(() => types.length === 2);
  const full = wa.fullPhoto({ chat: GROUP });
  await new Promise(resolve => setTimeout(resolve, 250));
  assert.deepEqual(types, ['preview', 'preview'], 'fullPhoto waits for a lookup slot');
  releases.shift()!();
  await until(() => types.includes('image'));
  while (releases.length) releases.shift()!();
  const results = await Promise.all([first, second, full]);
  assert.ok(results.every(result => result.path));
});

test('fullPhoto honours the shared pause and retries a temporary failure', async () => {
  stubFetch(() => imageResponse());
  let imageCalls = 0;
  sock.handler = (_chat, type) => {
    if (type !== 'image') return PHOTO_URL;
    imageCalls++;
    if (imageCalls === 1) throw new Error('temporary failure');
    return PHOTO_URL;
  };
  const started = performance.now();
  const result = await wa.fullPhoto({ chat: PEER });
  assert.ok(result.path);
  assert.equal(imageCalls, 2);
  assert.ok(performance.now() - started >= 180, 'the full lookup backed off before retrying');
});

test('a hanging download is aborted at the time limit and leaves no file', async () => {
  sock.result = PHOTO_URL;
  let aborted = false;
  stubFetch((_url, init) => new Promise<Response>((_resolve, reject) => {
    init.signal?.addEventListener('abort', () => {
      aborted = true;
      reject(new DOMException('aborted', 'AbortError'));
    });
  }));
  const started = Date.now();
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /timed out/);
  const elapsed = Date.now() - started;
  assert.ok(elapsed >= 1000 && elapsed < 9000, `elapsed ${elapsed}ms`);
  assert.equal(aborted, true);
  assert.ok(fetchCalls[0]!.init.signal?.aborted);
  assert.deepEqual(photoFiles(), []);
});

test('401 reset deletes cached photos and aborts a pending lookup', async () => {
  sock.result = PHOTO_URL;
  stubFetch(() => imageResponse());
  const cached = await wa.profilePhoto({ chat: PEER });
  assert.ok(cached.path && existsSync(cached.path));

  let release!: (value: string | undefined) => void;
  sock.handler = () => new Promise(resolve => { release = resolve; });
  const pending = wa.profilePhoto({ chat: PEER2 });
  await until(() => typeof release === 'function');

  sock.emit('connection.update', loggedOut());
  await until(() => live.some(e => e.state === 'unlinked'));
  assert.deepEqual(await pending, { path: null });
  assert.equal(existsSync(photoDir()), false);
  assert.equal(existsSync(cached.path!), false);
  release(PHOTO_URL);
  await tick();
  await tick();
  assert.equal(existsSync(photoDir()), false, 'a late lookup cannot recreate the cache');

  await assert.rejects(wa.profilePhoto({ chat: PEER }), /offline/);
  await assert.rejects(wa.profilePhoto({ chat: PEER2 }), /offline/);
});

test('401 reset during a download aborts it and leaves no cache behind', async () => {
  sock.result = PHOTO_URL;
  stubFetch((_url, init) => new Promise<Response>((_resolve, reject) => {
    init.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
  }));
  const pending = wa.profilePhoto({ chat: PEER });
  await until(() => fetchCalls.length === 1);
  sock.emit('connection.update', loggedOut());
  await until(() => live.some(e => e.state === 'unlinked'));
  assert.deepEqual(await pending, { path: null });
  assert.equal(existsSync(photoDir()), false);
  await assert.rejects(wa.profilePhoto({ chat: PEER }), /offline/);
});

test('forged cache entries with unsafe paths are ignored', async () => {
  const key = createHash('sha256').update(PEER).digest('hex');
  mkdirSync(photoDir(), { recursive: true });
  writeFileSync(join(photoDir(), 'index.json'), JSON.stringify({
    v: 1,
    entries: {
      [key]: { missing: false, file: '../../outside.jpg', expires: Date.now() + 60_000 },
      ['bad-key']: { missing: false, file: 'x.jpg', expires: Date.now() + 60_000 },
    },
  }));
  sock.result = undefined;
  assert.deepEqual(await wa.profilePhoto({ chat: PEER }), { path: null });
  assert.equal(sock.calls.length, 1, 'unsafe entry is not treated as a cached photo');
  const index = JSON.parse(readFileSync(join(photoDir(), 'index.json'), 'utf8'));
  assert.deepEqual(Object.keys(index.entries), [key]);
  assert.equal(index.entries[key].missing, true);
});

test('concurrent fullPhoto calls serialize cleanup and leave one full image', async () => {
  sock.result = PHOTO_URL;
  let fetches = 0;
  let releaseAll!: () => void;
  const gate = new Promise<void>(resolve => { releaseAll = resolve; });
  stubFetch(async () => {
    fetches++;
    if (fetches === 2) releaseAll();
    await gate;
    return imageResponse();
  });
  const [first, second] = await Promise.all([
    wa.fullPhoto({ chat: PEER }),
    wa.fullPhoto({ chat: PEER2 }),
  ]);
  assert.ok(first.path && second.path);
  assert.notEqual(first.path, second.path);
  const existing = [first.path, second.path].filter(path => existsSync(path));
  assert.equal(existing.length, 1, 'serialized writes leave only the last full photo on disk');
  assert.equal(photoFiles().filter(name => name.startsWith('full-')).length, 1);
});

test('401 reset drains queued profile photo waiters promptly', async () => {
  sock.result = PHOTO_URL;
  const resolvers: ((res: Response) => void)[] = [];
  stubFetch(() => new Promise<Response>(resolve => { resolvers.push(resolve); }));
  const chats = Array.from({ length: 2 }, (_, i) => `9198000020${String(i).padStart(2, '0')}@s.whatsapp.net`);
  const active = chats.map(chat => wa.profilePhoto({ chat }));
  await until(() => resolvers.length === 2);
  const waiting = wa.profilePhoto({ chat: '919800002099@s.whatsapp.net' });
  await tick();
  assert.equal(resolvers.length, 2, 'third lookup is queued for a concurrency slot');

  const started = performance.now();
  sock.emit('connection.update', loggedOut());
  await until(() => live.some(e => e.state === 'unlinked'));
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error('queued waiter did not settle')), 1_000);
  });
  try {
    assert.deepEqual(await Promise.race([waiting, timeout]), { path: null });
  } finally {
    clearTimeout(timer);
  }
  assert.ok(performance.now() - started < 1_500, 'waiter settled without waiting for a slot timeout');
  for (const resolve of resolvers) resolve(imageResponse());
  assert.deepEqual(await Promise.all(active), [{ path: null }, { path: null }]);
});
