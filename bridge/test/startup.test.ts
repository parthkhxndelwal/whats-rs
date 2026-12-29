import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import type { BinaryNode, WASocket } from 'baileys';
import { test } from 'node:test';
import { parseAbProps, parseDisappearingMode } from '../src/startup.ts';
import { Store } from '../src/store.ts';
import { WhatsApp } from '../src/wa.ts';

const ME = '15550000000@s.whatsapp.net';
const OTHER = '15550000009@s.whatsapp.net';

function propsReply(hash: string, values: Record<string, string>): BinaryNode {
  return {
    tag: 'iq',
    attrs: { type: 'result' },
    content: [{
      tag: 'props',
      attrs: { hash },
      content: Object.entries(values).map(([name, value]) => ({ tag: 'prop', attrs: { name, value } })),
    }],
  };
}

function disappearingReply(duration: string): BinaryNode {
  return {
    tag: 'iq',
    attrs: { type: 'result' },
    content: [{ tag: 'disappearing_mode', attrs: { duration } }],
  };
}

class StartupSocket extends EventEmitter {
  user: { id: string; name?: string; username?: string } = { id: ME, name: 'Me' };
  ev = this;
  ws = new EventEmitter();
  reads = { props: 0, privacy: 0, blocklist: 0, disappearing: 0, username: 0, groups: 0, resync: 0 };
  queries: BinaryNode[] = [];
  privacy: Record<string, string> = { last: 'all', readreceipts: 'all' };
  privacyForces: boolean[] = [];
  blocked = [OTHER];
  usernameResult: string | null = 'fixture';
  propsValues: Record<string, string> = {
    '10518': 'false',
    '9666': 'false',
    '14303': 'true',
  };
  disappearing = '604800';
  failProps = false;
  serverProps = { privacyTokenOn1to1: true, profilePicPrivacyToken: true, lidTrustedTokenIssueToLid: false };
  authState = {
    creds: { me: { id: ME, name: 'Me' as string | undefined }, lastPropHash: undefined as string | undefined },
    keys: {
      set: async () => {},
      get: async () => ({ critical_unblock_low: { version: 1 } }),
    },
  };

  getStatus() { return 'open' }
  async destroy() {}
  async groupFetchAllParticipating() { this.reads.groups++; return {} }
  async fetchBlocklist() { this.reads.blocklist++; return this.blocked }
  async fetchPrivacySettings(force = false) {
    this.reads.privacy++;
    this.privacyForces.push(force);
    return this.privacy;
  }
  async getUsername() {
    this.reads.username++;
    this.user = { ...this.user, username: this.usernameResult ?? undefined };
    return { username: this.usernameResult };
  }
  async resyncAppState() { this.reads.resync++ }
  async updateDefaultDisappearingMode() {}
  async query(node: BinaryNode) {
    this.queries.push(node);
    const xmlns = node.attrs?.xmlns;
    if (xmlns === 'abt') {
      this.reads.props++;
      if (this.failProps) throw new Error('props unavailable');
      return propsReply('hash-2', this.propsValues);
    }
    if (xmlns === 'disappearing_mode') {
      this.reads.disappearing++;
      return disappearingReply(this.disappearing);
    }
    throw new Error(`unexpected query ${String(xmlns)}`);
  }
}

async function settle() {
  await new Promise(resolve => setImmediate(resolve));
  await new Promise(resolve => setImmediate(resolve));
}

function setup() {
  const store = new Store(':memory:');
  const events: any[] = [];
  const wa = new WhatsApp('.', store, event => events.push(event), () => {});
  const sock = new StartupSocket();
  wa.attach(sock as unknown as WASocket, async () => {});
  return {
    store, events, wa, sock,
    close: async () => { await wa.close(); store.close(); },
  };
}

test('startup parsers read AB props and the disappearing-mode duration', () => {
  const props = parseAbProps({
    tag: 'iq',
    attrs: {},
    content: [{
      tag: 'props',
      attrs: { hash: 'hash-1' },
      content: [
        { tag: 'prop', attrs: { name: '10518', value: 'false' } },
        { tag: 'prop', attrs: { name: 'profile_scraping_privacy_token_in_photo_iq', value: '1' } },
        { tag: 'prop', attrs: { config_code: '14303', config_value: 'true' } },
        { tag: 'prop', attrs: { name: 'unrelated', value: 'ignored' } },
      ],
    }],
  });
  assert.deepEqual(props, {
    hash: 'hash-1',
    serverProps: {
      privacyTokenOn1to1: false,
      profilePicPrivacyToken: true,
      lidTrustedTokenIssueToLid: true,
    },
  });
  assert.equal(parseAbProps({ tag: 'iq', attrs: {}, content: [] }), undefined);
  assert.equal(parseDisappearingMode(disappearingReply('0')), 0);
  assert.equal(parseDisappearingMode(disappearingReply('86400')), 86400);
  assert.equal(parseDisappearingMode(disappearingReply('-1')), undefined);
  assert.equal(parseDisappearingMode(disappearingReply('later')), undefined);
  assert.equal(parseDisappearingMode({ tag: 'iq', attrs: {} }), undefined);
});

test('opening runs one startup sync and the account RPC reuses it', async () => {
  const { store, wa, sock, close } = setup();
  try {
    sock.emit('connection.update', { connection: 'open' });
    const account = await wa.account();
    await settle();
    assert.equal(sock.reads.props, 1);
    assert.equal(sock.reads.privacy, 1);
    assert.deepEqual(sock.privacyForces, [false]);
    assert.equal(sock.reads.disappearing, 1);
    assert.equal(sock.reads.blocklist, 1);
    assert.equal(sock.reads.username, 1);
    assert.equal(sock.reads.groups, 1);
    const abt = sock.queries.find(node => node.attrs.xmlns === 'abt')!;
    assert.deepEqual(abt.content, [{ tag: 'props', attrs: { protocol: '1' } }]);
    assert.equal(sock.authState.creds.lastPropHash, 'hash-2');
    assert.deepEqual(sock.serverProps, {
      privacyTokenOn1to1: false,
      profilePicPrivacyToken: false,
      lidTrustedTokenIssueToLid: true,
    });
    assert.deepEqual(account, {
      name: 'Me',
      username: 'fixture',
      about: '',
      timer: 604800,
      privacy: { last: 'all', readreceipts: 'all' },
    });
    const blocklists = (await Promise.resolve(store.pending(0)))
      .map(event => event.event === 'blocklist' ? event.chats : undefined)
      .filter(Boolean);
    assert.deepEqual(blocklists, [[OTHER]]);

    sock.emit('connection.update', { connection: 'open' });
    const reconnected = await wa.account();
    await settle();
    assert.equal(sock.reads.props, 2);
    assert.equal(sock.reads.privacy, 2);
    assert.equal(sock.reads.disappearing, 2);
    assert.equal(sock.reads.blocklist, 2);
    assert.equal(sock.reads.username, 1, 'username is fetched once per link');
    const nextAbt = sock.queries.filter(node => node.attrs.xmlns === 'abt')[1]!;
    assert.deepEqual(nextAbt.content, [{ tag: 'props', attrs: { protocol: '1', hash: 'hash-2' } }]);
    assert.equal(reconnected.timer, 604800);
  } finally {
    await close();
  }
});

test('the three-second account cache refreshes privacy from the server', async () => {
  const { wa, sock, close } = setup();
  const realNow = Date.now;
  try {
    sock.emit('connection.update', { connection: 'open' });
    const first = await wa.account();
    assert.equal(first.privacy.last, 'all');
    assert.deepEqual(sock.privacyForces, [false]);

    sock.privacy = { last: 'contacts', readreceipts: 'all' };
    const cached = await wa.account();
    assert.equal(cached.privacy.last, 'all');
    assert.equal(sock.reads.privacy, 1);

    Date.now = () => realNow() + 4_000;
    const fresh = await wa.account();
    assert.equal(fresh.privacy.last, 'contacts');
    assert.equal(sock.reads.privacy, 2);
    assert.deepEqual(sock.privacyForces, [false, true]);
  } finally {
    Date.now = realNow;
    await close();
  }
});

test('an account without a username asks only once, and a failed startup read does not block others', async () => {
  const { wa, sock, close } = setup();
  try {
    sock.usernameResult = null;
    sock.failProps = true;
    sock.emit('connection.update', { connection: 'open' });
    const account = await wa.account();
    await settle();
    assert.equal(account.username, null);
    assert.equal(sock.reads.username, 1);
    assert.equal(sock.reads.privacy, 1);
    assert.equal(sock.reads.blocklist, 1);
    assert.equal(account.timer, 604800);

    sock.emit('connection.update', { connection: 'open' });
    await wa.account();
    await settle();
    assert.equal(sock.reads.username, 1);
  } finally {
    await close();
  }
});

test('a success display name reaches credentials before the account opens', async () => {
  const { sock, close } = setup();
  try {
    sock.ws.emit('CB:success', { tag: 'success', attrs: { display_name: '  Synthetic Name  ' } });
    assert.equal(sock.authState.creds.me.name, 'Synthetic Name');
  } finally {
    await close();
  }
});
