import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { afterEach, beforeEach, test } from 'node:test';
import { generateWAMessage, generateWAMessageContent, proto } from 'baileys';
import type { downloadMediaMessage, WASocket } from 'baileys';
import { Store } from '../src/store.ts';
import { supportsClearKeepStarred, WhatsApp } from '../src/wa.ts';
import { body, mentions } from '../src/convert.ts';
import { EVERYONE_MENTION_ID } from '../src/protocol.ts';

const ME = '919800000009@s.whatsapp.net';
const PEER = '919800000011@s.whatsapp.net';
const OTHER = '919800000012@s.whatsapp.net';

class FakeSocket extends EventEmitter {
  user: { id: string; name?: string; username?: string } = { id: ME, name: 'Me' };
  keys: Record<string, unknown> = { critical_unblock_low: { version: 7 } };
  authState = {
    creds: { me: { id: ME } },
    keys: {
      get: async () => ({ ...this.keys }),
      set: async (d: any) => { Object.assign(this.keys, d['app-state-sync-version']) },
    },
  };
  ev = this;
  calls: any[] = [];
  getStatus() { return 'open' }
  async destroy() {}
  async groupFetchAllParticipating() { return {} }
  async groupMetadata(id: string) { return { id, participants: [{ id: PEER }] } }
  async getUsername() { this.user = { ...this.user, username: 'meera' }; return { username: 'meera' } }
  async resyncAppState(names: string[]) {
    this.calls.push(['resync', names, this.keys.critical_unblock_low]);
    this.keys.critical_unblock_low = { version: 8 };
    this.emit('contacts.upsert', [{ id: PEER, name: 'Meera Saved' }]);
  }
  ws = new EventEmitter();
  /** What WhatsApp's server says to each message: its confirmation, an error code, or nothing. */
  server: 'ok' | 'silent' | string = 'ok';
  confirm(id: string, error?: string) { this.ws.emit('CB:ack,class:message', { tag: 'ack', attrs: { id, class: 'message', from: PEER, ...(error ? { error } : {}) } }) }
  async sendMessage(...a: any[]) {
    this.calls.push(['send', ...a]);
    const id = a[2]?.messageId;
    if (id && this.server !== 'silent') this.confirm(id, this.server === 'ok' ? undefined : this.server);
    return { key: {}, messageTimestamp: 1 };
  }
  async fetchMessageHistory(...a: any[]) { this.calls.push(['history', ...a]); return 'request-H1' }
  async chatModify(...a: any[]) { this.calls.push(['modify', ...a]) }
  async fetchBlocklist() { this.emit('blocklist.set', { blocklist: [OTHER] }); return [OTHER] }
  async updateBlockStatus(...a: any[]) { this.calls.push(['block', ...a]) }
  async groupLeave(...a: any[]) { this.calls.push(['leave', ...a]) }
  async createCallLink(type: string) { return `T-${type}` }
  readReceipts = 'none';
  privacyFailure = false;
  async fetchPrivacySettings() {
    if (this.privacyFailure) throw new Error('privacy unavailable');
    return { last: 'all', readreceipts: this.readReceipts, odd: undefined };
  }
  async sendReceipt(...args: any[]) { this.calls.push(['receipt', ...args]) }
  /** The answers to a question about ourselves, by its name. */
  asked: Record<string, any> = { status: { tag: 'status', attrs: {}, content: Buffer.from('Busy') } };
  async executeUSyncQuery(q: any) {
    const { name, parser } = q.protocols[0];
    return { list: this.asked[name] ? [{ id: ME, [name]: parser(this.asked[name]) }] : [], sideList: [] };
  }
  async profilePictureUrl(_jid: string, type: string) { this.calls.push(['picture', type]); return undefined }
  async fetchDisappearingDuration() { throw new Error('not now') }
  updateLastSeenPrivacy = async (...a: any[]) => { this.calls.push(['last', ...a]) };
  updateOnlinePrivacy() {} updateProfilePicturePrivacy() {} updateStatusPrivacy() {} updateReadReceiptsPrivacy() {} updateGroupsAddPrivacy() {} updateCallPrivacy() {} updateMessagesPrivacy() {}
  async updateDefaultDisappearingMode(...a: any[]) { this.calls.push(['timer', ...a]) }
  async updateProfileName(...a: any[]) { this.calls.push(['name', ...a]) }
  async updateProfileStatus(...a: any[]) { this.calls.push(['about', ...a]) }
  async removeUsername() { this.calls.push(['noUsername']) }
  async removeProfilePicture(...a: any[]) { this.calls.push(['noPhoto', ...a]) }
  async query(...a: any[]) { this.calls.push(['query', ...a]) }
  async groupCreate(subject: string, people: string[]) { this.calls.push(['group', subject, people]); return { id: '77@g.us', subject, participants: people.map(id => ({ id })) } }
}

let dir: string, store: Store, sock: FakeSocket, wa: WhatsApp, live: any[];
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'dak-actions-'));
  store = new Store(join(dir, 'bridge.db'));
  sock = new FakeSocket();
  live = [];
  wa = new WhatsApp(dir, store, e => live.push(e), () => {});
  wa.attach(sock as unknown as WASocket, async () => {});
});
afterEach(async () => { await wa.close(); store.close(); rmSync(dir, { recursive: true, force: true }) });

const drain = () => {
  const page = store.pending(0);
  if (page.length) store.ack(page[page.length - 1]!.seq);
  return page.map(({ seq, ...e }) => e as any);
};
const receive = (extra: object = {}) => {
  sock.emit('messages.upsert', { messages: [{ key: { remoteJid: PEER, id: 'M1', fromMe: false }, message: { conversation: 'hello' }, messageTimestamp: 5, ...extra }], type: 'notify' });
  return drain();
};

test('synced clear probes the loaded encoder and limits its echo to the reviewed rows', async () => {
  const receiveAt = (id: string, messageTimestamp: number) =>
    receive({ key: { remoteJid: PEER, id, fromMe: false }, messageTimestamp });
  receiveAt('old', 4);
  receiveAt('star', 5);
  receiveAt('anchor', 6);
  sock.emit('messages.update', [{ key: { remoteJid: PEER, id: 'star' }, update: { starred: true } }]);
  drain();
  const boundary = { chat: PEER, id: 'anchor', ts: 6 };
  const request = { boundary, scope: ['old', 'star', 'anchor'], starred: [] };
  assert.equal(wa.clearKeepStarredAvailable(boundary), supportsClearKeepStarred());
  if (!supportsClearKeepStarred()) {
    await assert.rejects(wa.clearKeepStarred(request), /cannot clear while keeping stars/);
    assert.deepEqual(sock.calls, []);
    assert.ok(store.getRaw(PEER, 'old'));
    assert.deepEqual(drain(), []);
    return;
  }
  await assert.rejects(wa.clearKeepStarred({ ...request, scope: ['anchor'] }), /changed/);
  sock.chatModify = async (change, chat) => {
    assert.equal(change.keepStarred, true);
    assert.equal(change.lastMessages[0].key.id, 'anchor');
    receiveAt('same-second', 6);
    receiveAt('newer', 7);
    // Simulate an asynchronous own event after the reply.
    sock.calls.push([chat, change]);
  };
  await wa.clearKeepStarred(request);
  sock.emit('chats.clear', {
    id: PEER, keepStarred: true, messageRange: {
      lastMessageTimestamp: 6, messages: [{ key: sock.calls[0][1].lastMessages[0].key }],
    },
  });
  assert.deepEqual(drain().filter(e => e.event === 'chatClearRange'), [
    { event: 'chatClearRange', chat: PEER, through: 6, keepStarred: true, scope: ['old', 'anchor'] },
  ]);
  assert.equal(store.getRaw(PEER, 'old'), undefined);
  assert.equal(store.getRaw(PEER, 'anchor'), undefined);
  for (const id of ['star', 'same-second', 'newer']) assert.ok(store.getRaw(PEER, id));
  receiveAt('old', 4);
  assert.equal(store.getRaw(PEER, 'old'), undefined);
  assert.deepEqual(drain(), []);
});

test('a remote clear needs a bounded range, preserves stars, and honors explicit delete-starred', () => {
  receive();
  receive({ key: { remoteJid: PEER, id: 'star', fromMe: false }, starred: true });
  receive({ key: { remoteJid: PEER, id: 'newer', fromMe: false }, messageTimestamp: 7 });
  drain();
  sock.emit('chats.clear', { id: PEER, keepStarred: true, messageRange: {} });
  assert.deepEqual(drain(), []);
  assert.ok(store.getRaw(PEER, 'M1'));
  sock.emit('chats.clear', { id: PEER, keepStarred: true, messageRange: { lastSystemMessageTimestamp: 5 } });
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
  assert.ok(store.getRaw(PEER, 'star'));
  assert.ok(store.getRaw(PEER, 'newer'));
  assert.deepEqual(drain(), [{ event: 'chatClearRange', chat: PEER, through: 5, keepStarred: true }]);
  sock.emit('chats.clear', { id: PEER, keepStarred: false, messageRange: { lastMessageTimestamp: 5 } });
  assert.equal(store.getRaw(PEER, 'star'), undefined);
  assert.ok(store.getRaw(PEER, 'newer'));
  assert.deepEqual(drain(), [{ event: 'chatClearRange', chat: PEER, through: 5, keepStarred: false }]);
});

test('a message lookup never crosses unrelated chats on an ID collision', async () => {
  receive();
  assert.ok(store.getRaw(PEER, 'M1'));
  assert.equal(store.getRaw(OTHER, 'M1'), undefined);
  await assert.rejects(wa.forward({chat:OTHER, id:'M1', to:ME}), /not found/);
});

test('interactive replies resolve the displayed option in its original chat without leaking IDs', async () => {
  const key = { remoteJid: PEER, id: 'list', fromMe: false };
  const receiveList = (extra: object = {}) => receive({
    key,
    message: { listMessage: {
      description: 'Pick one', buttonText: 'Menu', listType: proto.Message.ListMessage.ListType.SINGLE_SELECT,
      sections: [{ title: 'Drinks', rows: [{ title: 'Invalid' }, { title: 'Tea', rowId: 'internal-tea' }] }],
    } },
    ...extra,
  });
  const [frame] = receiveList().filter(event => event.event === 'messages');
  assert.deepEqual(frame.messages[0].interactive, [{ label: 'Menu', action: 'select',
    options: [{ title: 'Tea', section: 'Drinks', description: '' }] }]);
  const request = { chat: PEER, message: 'list', id: 'reply', button: 0, choice: 0 };
  await assert.rejects(wa.replyInteractive({ ...request, chat: OTHER }), /option unavailable/);
  await assert.rejects(wa.replyInteractive({ ...request, button: -1 }), /option unavailable/);
  await assert.rejects(wa.replyInteractive({ ...request, choice: 1 }), /option unavailable/);
  await assert.rejects(wa.replyInteractive({ ...request, choice: undefined }), /option unavailable/);
  store.putRaw(OTHER, 'list', 5, store.getRaw(PEER, 'list')!);
  await assert.rejects(wa.replyInteractive({ ...request, chat: OTHER }), /option unavailable/);
  assert.equal(sock.calls.length, 0);
  assert.deepEqual(await wa.replyInteractive(request), { ts: 1 });
  const [, chat, content, { quoted }] = sock.calls[0]!;
  assert.equal(chat, PEER);
  assert.equal(quoted.key.id, 'list');
  assert.deepEqual(content.listReply, { title: 'Tea', description: '',
    listType: proto.Message.ListResponseMessage.ListType.SINGLE_SELECT,
    singleSelectReply: { selectedRowId: 'internal-tea' } });
  sock.emit('messages.delete', { keys: [key] });
  receiveList();
  await assert.rejects(wa.replyInteractive(request), /option unavailable/);
  assert.equal(sock.calls.length, 1);
});

test('interactive quick replies use the pinned template response, with the raw button index', async () => {
  receive({ message: { interactiveMessage: { body: { text: 'Pick one' }, nativeFlowMessage: { buttons: [
    { name: 'cta_url', buttonParamsJson: '{"display_text":"Website","url":"https://example.org"}' },
    { name: 'quick_reply', buttonParamsJson: '{"display_text":"Yes","id":"internal-yes"}' },
  ] } } } });
  await wa.replyInteractive({ chat: PEER, message: 'M1', id: 'yes', button: 0 });
  assert.deepEqual(sock.calls[0]![2], { type: 'template',
    buttonReply: { id: 'internal-yes', displayText: 'Yes', index: 1 } });
});

test('played receipts require consent, live privacy and an incoming scoped voice key', async () => {
  const group = '123456789@g.us';
  const pt = '987654321@lid';
  const audioMessage = { ptt: true };
  const voice = (remoteJid: string, id: string, key: object = {}, message: object = { audioMessage }) =>
    receive({ key: { remoteJid, id, fromMe: false, ...key }, message });
  voice(PEER, 'voice');
  voice(PEER, 'music', {}, { audioMessage: { ptt: false } });
  voice(PEER, 'own', { fromMe: true });
  voice(PEER, 'once', {}, { viewOnceMessageV2: { message: { audioMessage } } });
  voice(group, 'group-voice', { participant: pt });
  voice(group, 'unknown-sender');
  const ask = { chat: PEER, id: 'voice', receipts: true };
  await wa.markPlayed(ask); // Account hides receipts.
  sock.privacyFailure = true;
  await wa.markPlayed(ask);
  sock.privacyFailure = false;
  sock.readReceipts = 'all';
  await wa.markPlayed({ ...ask, receipts: false });
  await wa.markPlayed({ ...ask, chat: OTHER });
  for (const id of ['music', 'own', 'once']) await wa.markPlayed({ ...ask, id });
  await wa.markPlayed({ ...ask, chat: group, id: 'unknown-sender' });
  assert.deepEqual(sock.calls, []);
  await wa.markPlayed(ask);
  await wa.markPlayed({ ...ask, chat: group, id: 'group-voice' });
  assert.deepEqual(sock.calls, [
    ['receipt', PEER, undefined, ['voice'], 'played'],
    ['receipt', group, pt, ['group-voice'], 'played'],
  ]);
  voice(PEER, 'removed-during-check');
  sock.fetchPrivacySettings = async () => {
    sock.emit('messages.delete', { keys: [{ remoteJid: PEER, id: 'removed-during-check', fromMe: false }] });
    return { last: 'all', readreceipts: 'all', odd: undefined };
  };
  await wa.markPlayed({ ...ask, id: 'removed-during-check' });
  assert.equal(sock.calls.length, 2);
});

test('text replies require a stored quote in the same chat, including known aliases', async () => {
  const lid = '90123456789@lid';
  receive({ key: { remoteJid: lid, remoteJidAlt: PEER, id: 'M1', fromMe: false } });
  const reply = { chat: PEER, id: 'R1', text: 'Reply', quote: 'M1' };
  await assert.rejects(wa.send({ ...reply, quote: 'missing' }), { message: 'quote not found' });
  await assert.rejects(wa.send({ ...reply, quote: '' }), { message: 'quote not found' });
  await assert.rejects(wa.send({ ...reply, chat: OTHER }), { message: 'quote not found' });
  assert.equal(sock.calls.length, 0);

  assert.deepEqual(await wa.send(reply), { ts: 1 });
  const [, chat, , { quoted }] = sock.calls.at(-1)!;
  assert.equal(chat, PEER);
  assert.equal(quoted.key.id, 'M1');
  assert.equal(quoted.key.remoteJid, lid);
  assert.equal(quoted.key.remoteJidAlt, PEER);
  assert.equal(quoted.message.conversation, 'hello');
  const plain = JSON.parse(JSON.stringify({ chat: PEER, id: 'R2', text: 'Plain text', quote: null }));
  await wa.send(plain);
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, { text: 'Plain text', linkPreview: null }, { messageId: 'R2' }]);
});

test('text only carries a composer preview with explicit permission on the current socket', async () => {
  const text = 'Read (https://EXAMPLE.com).';
  const matchedText = 'https://EXAMPLE.com';
  const url = 'https://example.com/';
  const jpeg = '/9j/2Q==';
  const draft = { url, matchedText, title: 'Fixture', description: 'Description', jpeg };
  const setting = (disabled?: boolean) => sock.emit('settings.update', {
    setting: 'disableLinkPreviews',
    value: proto.SyncActionValue.PrivacySettingDisableLinkPreviewsAction.decode(
      proto.SyncActionValue.PrivacySettingDisableLinkPreviewsAction.encode(
        disabled === undefined ? {} : { isPreviewsDisabled: disabled },
      ).finish(),
    ),
  });
  let generated: proto.IMessage | undefined;
  let implicitFetches = 0;
  sock.sendMessage = async (remoteJid, content, { messageId }) => {
    sock.calls.push(content);
    generated = await generateWAMessageContent(content, {
      upload: async () => { throw new Error('unexpected upload') },
      getUrlInfo: async () => { implicitFetches++; return undefined },
    });
    sock.confirm(messageId);
    return { key: { id: messageId, remoteJid, fromMe: true }, messageTimestamp: 1, message: generated };
  };
  let next = 0;
  const send = (preview: typeof draft | null | undefined) =>
    wa.send({ chat: PEER, id: `preview-${++next}`, text, preview });

  assert.deepEqual(await send(draft), { ts: 1 });
  assert.equal(sock.calls.at(-1).linkPreview, null);
  setting(false);
  assert.deepEqual(live.at(-1), { event: 'linkPreviewsDisabled', disabled: false });
  assert.deepEqual(await send(draft), {
    ts: 1, link: { url: matchedText, title: 'Fixture', text: 'Description' }, thumb: jpeg,
  });
  assert.equal(generated?.extendedTextMessage?.matchedText, matchedText);
  assert.equal(generated?.extendedTextMessage?.title, 'Fixture');
  assert.deepEqual(generated?.extendedTextMessage?.jpegThumbnail, Buffer.from(jpeg, 'base64'));

  for (const suppressed of [undefined, null, { ...draft, url: 'https://example.org/' }]) {
    assert.deepEqual(await send(suppressed), { ts: 1 });
    assert.equal(sock.calls.at(-1).linkPreview, null);
  }
  for (const disabled of [true, undefined]) {
    setting(disabled);
    assert.deepEqual(live.at(-1), { event: 'linkPreviewsDisabled', disabled: true });
    assert.deepEqual(await send(draft), { ts: 1 });
    assert.equal(sock.calls.at(-1).linkPreview, null);
  }
  setting(false);
  sock.emit('connection.update', { connection: 'connecting' });
  assert.deepEqual(await send(draft), { ts: 1 });
  assert.equal(sock.calls.at(-1).linkPreview, null);
  assert.equal(implicitFetches, 0);
});

test('text replies cannot quote a revoked, removed or view-once message', async () => {
  const key = (id: string) => ({ remoteJid: PEER, id, fromMe: false });
  receive({ key: key('revoked') });
  sock.emit('messages.update', [{ key: key('revoked'), update: { message: null } }]);
  receive({ key: key('revoked') }); // A history replay must not make this quoteable.
  receive({ key: key('phone-deleted') });
  sock.emit('messages.delete', { keys: [key('phone-deleted')] });
  receive({ key: key('removed') });
  await wa.remove({ chat: PEER, id: 'removed', everyone: false });
  receive({ key: key('wrapped'), message: { viewOnceMessageV2: { message: { imageMessage: {} } } } });
  receive({ key: { ...key('flagged'), isViewOnce: true }, message: { imageMessage: {} } });
  receive({ key: key('revoke-stub'), messageStubType: proto.WebMessageInfo.StubType.REVOKE });

  await wa.close();
  store.close();
  store = new Store(join(dir, 'bridge.db'));
  wa = new WhatsApp(dir, store, e => live.push(e), () => {});
  wa.attach(sock as unknown as WASocket, async () => {});
  const sent = sock.calls.length;
  for (const quote of ['revoked', 'phone-deleted', 'removed', 'wrapped', 'flagged', 'revoke-stub']) {
    await assert.rejects(wa.send({ chat: PEER, id: 'R1', text: 'Reply', quote }), { message: 'quote not found' });
  }
  assert.equal(sock.calls.length, sent);
});

test('sendFile keeps existing file requests and opts in to scoped quotes and caption mentions', async () => {
  const group = '12345@g.us';
  receive({ key: { remoteJid: group, participant: PEER, id: 'M1', fromMe: false } });
  const path = join(dir, 'fixture.png');
  await assert.rejects(wa.sendFile({ chat: OTHER, id: 'F1', media: { path, quote: 'M1' } }), /quote not found/);
  await assert.rejects(wa.sendFile({ chat: group, id: 'F1', caption: 'hello', media: { path, mentions: [PEER] } }), /invalid group mention/);
  assert.equal(sock.calls.length, 0);

  const caption = `hello @${PEER.split('@')[0]}`;
  assert.deepEqual(await wa.sendFile({ chat: group, id: 'F1', caption, media: { path, quote: 'M1', mentions: [PEER] } }), { ts: 1 });
  const [, chat, content, options] = sock.calls.at(-1);
  assert.equal(chat, group);
  assert.deepEqual(content, { image: { url: path }, mimetype: 'image/png', caption, mentions: [PEER] });
  assert.equal(options.quoted.key.id, 'M1');
  assert.equal(options.quoted.key.remoteJid, group);
  await wa.sendFile({ chat: PEER, id: 'F2', path });
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, { image: { url: path }, mimetype: 'image/png' }, { messageId: 'F2' }]);
});

test('sendFile refuses combinations that would lose privacy options', async () => {
  const path = join(dir, 'fixture.png');
  const media = { path, viewOnce: true };
  await assert.rejects(wa.sendFile({ chat: PEER, id: 'F1', media: { ...media, path: join(dir, 'fixture.mp4') } }), /view-once requires an image/);
  await assert.rejects(wa.sendFile({ chat: PEER, id: 'F1', media: { ...media, quote: 'M1' } }), /without quote or mentions/);
  await assert.rejects(wa.sendFile({ chat: PEER, id: 'F1', media: { ...media, mentions: [PEER] } }), /without quote or mentions/);
  receive({ message: { viewOnceMessageV2: { message: { imageMessage: { caption: 'secret' } } } } });
  await assert.rejects(wa.sendFile({ chat: PEER, id: 'F1', media: { path, quote: 'M1' } }), /quote not found/);
  assert.equal(sock.calls.length, 0);
  await wa.sendFile({ chat: PEER, id: 'F1', caption: 'private', media });
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, {
    image: { url: path }, mimetype: 'image/png', caption: 'private', viewOnce: true,
  }, { messageId: 'F1' }]);
});

test('sendFile sends picker MP4s with GIF playback without changing legacy videos', async () => {
  const path = join(dir, 'picker.mp4');
  await wa.sendFile({ chat: PEER, id: 'F1', media: { path, gifPlayback: true } });
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, {
    video: { url: path }, mimetype: 'video/mp4', gifPlayback: true,
  }, { messageId: 'F1' }]);
  await wa.sendFile({ chat: PEER, id: 'F2', path });
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, {
    video: { url: path }, mimetype: 'video/mp4',
  }, { messageId: 'F2' }]);
  await assert.rejects(wa.sendFile({ chat: PEER, id: 'F3', media: {
    path: join(dir, 'still.jpg'), gifPlayback: true,
  } }), /requires an MP4/);
  assert.equal(sock.calls.length, 2);
});

test('force-document paths keep inline extensions, original bytes and document names', async () => {
  for (const [name, mimetype] of [
    ['photo.png', 'image/png'],
    ['photo.JPG', 'image/jpeg'],
    ['animation.gif', 'image/gif'],
    ['sticker.webp', 'image/webp'],
    ['video.mp4', 'video/mp4'],
    ['unknown.blob', 'application/octet-stream'],
  ]) {
    const path = join(dir, name);
    // Deliberately make the bytes inconsistent with the extension. A forced
    // document must not sniff, re-encode, convert a GIF, or extract a preview.
    const bytes = Buffer.from([0, 1, 2, 255]);
    writeFileSync(path, bytes);
    await wa.sendFile({ chat: PEER, id: name, caption: 'fixture', media: { path: { document: path } } });
    assert.deepEqual(sock.calls.at(-1), ['send', PEER, {
      document: { url: path }, mimetype, fileName: name, caption: 'fixture',
    }, { messageId: name }]);
    assert.deepEqual(readFileSync(path), bytes);
  }
});

test('force-document paths cannot downgrade view-once, GIF or voice options', async () => {
  const path = join(dir, 'fixture.png');
  writeFileSync(path, 'synthetic');
  const options = { chat: PEER, id: 'F1', media: { path: { document: path } } };
  for (const send of [
    { ...options, media: { ...options.media, viewOnce: true } },
    { ...options, media: { ...options.media, gifPlayback: true } },
    { ...options, voice: true },
  ]) {
    await assert.rejects(wa.sendFile(send), /invalid document options/);
  }
  await assert.rejects(wa.sendFile({ ...options, caption: 'hello', media: { ...options.media, mentions: [PEER] } }),
    /media mentions require an image or video caption/);
  receive({ message: { viewOnceMessageV2: { message: { imageMessage: { caption: 'private' } } } } });
  await assert.rejects(wa.sendFile({ ...options, media: { ...options.media, quote: 'M1' } }), /quote not found/);
  assert.equal(sock.calls.length, 0);
});

test('automatic downloads bound both declared and actual bytes and never leave partial files', async () => {
  const downloadDir = join(dir, 'attachments');
  const request = { chat: PEER, id: 'M1', bounded: { dir: downloadDir, maxBytes: 5 } };
  let reads = 0;
  const transfer = ((async () => {
    reads++;
    return Readable.from([Buffer.from('abc'), Buffer.from('def')]);
  }) as unknown) as typeof downloadMediaMessage;
  const validPath = join(downloadDir, 'M1.png');

  receive({ message: { imageMessage: { mimetype: 'image/png', fileLength: 6 } } });
  await assert.rejects(wa.download(request, transfer), /exceeds automatic download limit/);
  assert.equal(reads, 0);
  receive({ message: { imageMessage: { mimetype: 'image/png', fileLength: 4 } } });
  await assert.rejects(wa.download(request, transfer), /exceeds automatic download limit/);
  assert.equal(reads, 1);
  assert.deepEqual(readdirSync(downloadDir), []);
  assert.deepEqual(await wa.download({
    ...request, bounded: { dir: downloadDir, maxBytes: 6 },
  }, transfer), { path: validPath });
  assert.equal(readFileSync(validPath, 'utf8'), 'abcdef');
  assert.deepEqual(readdirSync(downloadDir), ['M1.png']);
  assert.deepEqual(await wa.download({ chat: PEER, id: 'M1', dir: downloadDir }, transfer), { path: validPath });
});

test('a forbidden media URL requests one reupload and retries the transfer', async () => {
  const retryDir = join(dir, 'reupload');
  const key = { remoteJid: PEER, id: 'M403', fromMe: false };
  receive({ key, message: { imageMessage: { mimetype: 'image/png', fileLength: 3 } } });
  let reads = 0;
  let updates = 0;
  const forbidden = Object.assign(new Error('Failed to fetch stream'), { output: { statusCode: 403 } });
  (sock as any).updateMediaMessage = async (message: any) => {
    updates++;
    message.message.imageMessage.url = 'https://mmg.whatsapp.net/refreshed';
    return message;
  };
  const transfer = (async (message: any) => {
    reads++;
    if (reads === 1) throw forbidden;
    assert.equal(message.message.imageMessage.url, 'https://mmg.whatsapp.net/refreshed');
    return Readable.from([Buffer.from('abc')]);
  }) as unknown as typeof downloadMediaMessage;
  const result = await wa.download({ chat: PEER, id: 'M403', dir: retryDir }, transfer);
  assert.equal(updates, 1);
  assert.equal(reads, 2);
  assert.equal(readFileSync(result.path, 'utf8'), 'abc');
});

test('download refuses view-once from either wrapper or key before opening a transfer', async () => {
  const request = { chat: PEER, id: 'M1', bounded: { dir, maxBytes: 5 } };
  const transfer = ((async () => { assert.fail('view-once download started'); }) as unknown) as typeof downloadMediaMessage;
  const image = { imageMessage: { mimetype: 'image/png', fileLength: 1 } };
  receive({ message: { viewOnceMessageV2: { message: image } } });
  await assert.rejects(wa.download(request, transfer), /file not found/);
  receive({ message: image, key: { remoteJid: PEER, id: 'M1', fromMe: false, isViewOnce: true } });
  await assert.rejects(wa.download(request, transfer), /file not found/);
  await assert.rejects(wa.download({ chat: PEER, id: 'M1', dir }, transfer), /file not found/);
});

test('sticker sound downloads use only the nested audio of the matching parent and sender', async () => {
  const dirForSound = join(dir, 'sound');
  const group = '12345@g.us';
  const sound = {
    mimetype: 'audio/ogg; codecs=opus', url: 'https://example.invalid/sound',
    mediaKey: Buffer.alloc(32, 1), fileLength: 3, seconds: 1,
  };
  const sticker = { audioStickerMessage: { message: { stickerMessage: { audioMessage: sound } } } };
  const key = { remoteJid: group, participant: PEER, id: 'M1', fromMe: false };
  const frames = receive({ key, message: sticker });
  const displayed = frames.flatMap(frame => frame.messages ?? []).find(row => row.id === 'M1');
  assert.equal(displayed.media.stickerAudio, true);
  assert.ok(!JSON.stringify(displayed).includes('example.invalid'));
  const motion = { dir: dirForSound, maxBytes: 3,
    kind: 'stickerAudio' as const, sender: PEER, timestamp: 5, fromMe: false };
  const request = { chat: group, id: 'M1', motion };
  let reads = 0;
  const transfer = (async (m: Parameters<typeof downloadMediaMessage>[0], _type: unknown, _options: unknown, context: unknown) => {
    reads++;
    assert.equal(m.key.remoteJid, group);
    assert.equal(m.key.participant, PEER);
    assert.equal(m.message?.audioMessage?.url, sound.url);
    assert.equal(m.message?.stickerMessage, undefined);
    assert.equal(context, undefined);
    return Readable.from([Buffer.from('abc')]);
  }) as unknown as typeof downloadMediaMessage;
  await assert.rejects(wa.download({ ...request, chat: OTHER }, transfer), /not found/);
  await assert.rejects(wa.download({ ...request, motion: { ...motion, sender: OTHER } }, transfer), /not available/);
  await assert.rejects(wa.download({ ...request, motion: { ...motion, timestamp: 6 } }, transfer), /not available/);
  await assert.rejects(wa.download({ ...request, motion: { ...motion, maxBytes: 2 } }, transfer), /exceeds automatic download limit/);
  assert.equal(reads, 0);
  const path = join(dirForSound, 'M1.ogg');
  assert.deepEqual(await wa.download(request, transfer), { path });
  assert.equal(readFileSync(path, 'utf8'), 'abc');
  store.rememberChatLock(group);
  await assert.rejects(wa.download(request, transfer), /not available/);
  assert.equal(reads, 1);
});

test('sticker sound refuses view-once, expired, and mid-transfer locked sources', async () => {
  const key = { remoteJid: PEER, id: 'M1', fromMe: false };
  const sticker = (viewOnce: boolean) => ({ stickerMessage: { audioMessage: {
    mimetype: 'audio/mp4', url: 'https://example.invalid/sound',
    mediaKey: Buffer.alloc(32, 1), fileLength: 3, viewOnce,
  } } });
  const request = { chat: PEER, id: 'M1', motion: { dir: join(dir, 'sound'), maxBytes: 3,
    kind: 'stickerAudio' as const, sender: PEER, timestamp: 5, fromMe: false } };
  const shouldNotTransfer = (async () => { assert.fail('protected sticker audio was opened'); }) as unknown as typeof downloadMediaMessage;
  receive({ key, message: sticker(true) });
  await assert.rejects(wa.download(request, shouldNotTransfer), /not available/);
  receive({ key, message: sticker(false) });
  store.scheduleExpiry(PEER, 'M1', 1);
  await assert.rejects(wa.download(request, shouldNotTransfer), /not found/);
  store.cancelExpiry(PEER, 'M1');
  const lockInFlight = (async () => {
    store.rememberChatLock(PEER);
    return Readable.from([Buffer.from('abc')]);
  }) as unknown as typeof downloadMediaMessage;
  await assert.rejects(wa.download(request, lockInFlight), /not available/);
  assert.deepEqual(readdirSync(request.motion.dir), []);
});

test('history requests use the original key and timestamp; older pages arrive as history', async () => {
  const lid = '90123456789@lid';
  const key = { remoteJid: lid, remoteJidAlt: PEER, id: 'M1', fromMe: false };
  receive({ key, messageTimestamp: 123 });
  await assert.rejects(wa.fetchHistory({ chat: OTHER, id: 'M1' }), /anchor not found/);
  await assert.rejects(wa.fetchHistory({ chat: PEER, id: 'M1', count: 51 }), /between 1 and 50/);
  assert.deepEqual(await wa.fetchHistory({ chat: PEER, id: 'M1' }), { requestId: 'request-H1' });
  const [, count, original, timestamp] = sock.calls.at(-1);
  assert.equal(count, 50);
  assert.equal(original.remoteJid, lid);
  assert.equal(original.id, 'M1');
  assert.equal(Number(timestamp), 123);

  sock.emit('messaging-history.set', {
    syncType: proto.HistorySync.HistorySyncType.ON_DEMAND,
    peerDataRequestSessionId: 'request-H1',
    chats: [{ id: PEER, unreadCount: 0 }],
    contacts: [],
    messages: [{ key: { remoteJid: PEER, id: 'older', fromMe: false }, message: { conversation: 'older' }, messageTimestamp: 12 }],
  });
  const events = drain();
  assert.equal(events.length, 1);
  assert.equal(events[0].origin, 'history');
  assert.equal(events[0].messages[0].id, 'older');
  assert.deepEqual(live, [{ event: 'historyPage', requestId: 'request-H1' }]);
});

test('poll creation and static location sends use server-confirmed delivery', async () => {
  const poll = { chat: PEER, id: 'P1', question: ' When? ', options: ['Now', ' Later '], selectableCount: 1 };
  await assert.rejects(wa.sendPoll({ ...poll, options: [' Now', 'Now '] }), /distinct/);
  await assert.rejects(wa.sendPoll({ ...poll, selectableCount: 3 }), /selection limit/);
  await assert.rejects(wa.sendLocation({ chat: PEER, id: 'L1', latitude: 91, longitude: 0 }), /coordinates/);
  assert.equal(sock.calls.length, 0);

  assert.deepEqual(await wa.sendPoll(poll), { ts: 1 });
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, {
    poll: { name: 'When?', values: ['Now', 'Later'], selectableCount: 1, messageSecret: undefined },
  }, { messageId: 'P1' }]);
  assert.deepEqual(await wa.sendLocation({ chat: PEER, id: 'L1', latitude: 0, longitude: -180, name: ' Place ' }), { ts: 1 });
  assert.deepEqual(sock.calls.at(-1), ['send', PEER, {
    location: { degreesLatitude: 0, degreesLongitude: -180, name: 'Place', address: undefined },
  }, { messageId: 'L1' }]);
  sock.server = '403';
  await assert.rejects(wa.sendLocation({ chat: PEER, id: 'L2', latitude: 1, longitude: 2 }), /WhatsApp refused/);
});

test('poll votes replace per voter, ignore stale and cross-chat updates, and survive restart', async () => {
  const key = { remoteJid: PEER, id: 'P', fromMe: false };
  const hash = (name: string) => createHash('sha256').update(name).digest();
  const poll = { question: 'When?', options: ['Now', 'Later'], selectableCount: 1 };
  const pollMessage = {
    messageContextInfo: { messageSecret: Buffer.alloc(32, 42) },
    pollCreationMessageV3: { name: poll.question, options: poll.options.map(optionName => ({ optionName })), selectableOptionsCount: 1 },
  };
  const update = (remoteJid: string, id: string, ts: number, choices: string[]) => ({
    pollUpdateMessageKey: { remoteJid, id, fromMe: false },
    vote: { selectedOptions: choices.map(hash) },
    senderTimestampMs: ts,
  });
  const vote = (...pollUpdates: ReturnType<typeof update>[]) => sock.emit('messages.update', [{ key, update: { pollUpdates } }]);
  const events = receive({ key, message: pollMessage, pollUpdates: [update(PEER, 'V1', 1, ['Now'])] });
  assert.deepEqual(events.at(-1), { event: 'pollResults', chat: PEER, id: 'P', poll, counts: [1, 0], selected: [] });
  assert.ok(!JSON.stringify(events).includes('messageSecret'));
  vote(update(OTHER, 'V2', 2, ['Later']));
  assert.deepEqual(drain(), []);
  vote(update(PEER, 'V3', 3, ['Later']));
  assert.deepEqual(drain().at(-1).counts, [0, 1]);
  vote(update(PEER, 'V3', 3, ['Later']), update(PEER, 'V2', 2, ['Now']));
  assert.deepEqual(drain(), []);
  vote(update(PEER, 'V4', 4, []));
  assert.deepEqual(drain().at(-1).counts, [0, 0]);

  await assert.rejects(wa.votePoll({ chat: OTHER, id: 'P', selected: [0] }), /poll not found/);
  await assert.rejects(wa.votePoll({ chat: PEER, id: 'P', selected: [0, 1] }), /invalid poll selection/);
  let ownVotes = 0;
  sock.sendMessage = async (jid, content) => {
    sock.calls.push(['vote', jid, content]);
    ownVotes++;
    return { key: { id: `self-${ownVotes}` }, messageTimestamp: 1 };
  };
  await wa.votePoll({ chat: PEER, id: 'P', selected: [1] });
  const [action, jid, { pollVote: sentVote }] = sock.calls.at(-1);
  assert.equal(action, 'vote');
  assert.equal(jid, PEER);
  assert.deepEqual({ ...sentVote.key }, key);
  assert.deepEqual(sentVote.selectedOptions, ['Later']);
  assert.deepEqual(drain().at(-1), { event: 'pollResults', chat: PEER, id: 'P', poll, counts: [0, 1], selected: [1] });
  await wa.close();
  store.close();
  store = new Store(join(dir, 'bridge.db'));
  wa = new WhatsApp(dir, store, e => live.push(e), () => {});
  assert.deepEqual(await wa.pollResults({ chat: PEER, id: 'P' }), { poll, counts: [0, 1], selected: [1] });
  wa.attach(sock as unknown as WASocket, async () => {});
  await wa.votePoll({ chat: PEER, id: 'P', selected: [] });
  assert.deepEqual(await wa.pollResults({ chat: PEER, id: 'P' }), { poll, counts: [0, 0], selected: [] });
});

test('editing uses the original key and only commits after acceptance', async () => {
  receive();
  await assert.rejects(wa.edit({ chat: PEER, id: 'M1', text: 'other' }), /cannot edit/);
  receive({ key: { remoteJid: PEER, fromMe: true, id: 'mine' } });
  await wa.edit({ chat: PEER, id: 'mine', text: 'corrected' });
  assert.equal(sock.calls.at(-1)[2].edit.id, 'mine');
  assert.deepEqual(drain(), [{ event: 'edit', chat: PEER, id: 'mine', text: 'corrected', mentions: [] }]);
  sock.sendMessage = async () => { throw new Error('rejected') };
  await assert.rejects(wa.edit({ chat: PEER, id: 'mine', text: 'late' }), /rejected/);
  assert.deepEqual(drain(), []);
});

test('a message counts as sent only once the server confirms it', async () => {
  sock.server = 'silent';
  let state = 'waiting';
  const sending = wa.send({ chat: PEER, id: 'A1', text: 'hi' }).then(() => { state = 'sent' });
  await new Promise(r => setTimeout(r, 20));
  sock.confirm('another');
  await new Promise(r => setTimeout(r, 5));
  assert.equal(state, 'waiting', 'written to the socket is not enough');
  sock.confirm('A1');
  await sending;
  assert.equal(state, 'sent');
});

test('a message lost with the connection stays queued, and a refused one fails', async () => {
  sock.server = 'silent';
  // The app keeps a message queued for these words; see `temporary` in engine.rs.
  const lost = assert.rejects(wa.send({ chat: PEER, id: 'A2', text: 'hi' }), /Connection/);
  await new Promise(r => setTimeout(r, 5));
  sock.emit('connection.update', { connection: 'close' });
  await lost;
  wa.confirmWithin = 10;
  await assert.rejects(wa.send({ chat: PEER, id: 'A2', text: 'hi' }), /timed out/);
  wa.confirmWithin = 30_000;
  const proven = wa.send({ chat: PEER, id: 'A2', text: 'hi' });
  await new Promise(r => setTimeout(r, 5));
  sock.emit('message-receipt.update', [{ key: { remoteJid: PEER, id: 'A2', fromMe: true }, receipt: { userJid: PEER, receiptTimestamp: 5 } }]);
  await proven;
  sock.server = '463';
  await assert.rejects(wa.send({ chat: PEER, id: 'A3', text: 'hi' }), e => /refused.*463/.test(String(e)) && !/offline|Connection|[Tt]imed [Oo]ut/.test(String(e)));
});

test('only messages the app queued are reported as waiting', async () => {
  drain();
  await wa.send({ chat: PEER, id: 'Q1', text: 'hi' });
  const own = (id: string) => ({ key: { remoteJid: PEER, id, fromMe: true }, status: 1, messageTimestamp: 5, message: { conversation: 'hi' } });
  sock.emit('messages.upsert', { type: 'append', messages: [own('Q1'), own('forwarded')] });
  assert.deepEqual(drain().find(e => e.event === 'messages').messages.map((m: any) => m.status), [1, 2]);
});

test('only selected current participants receive mention metadata', async () => {
  const message = { chat: '7@g.us', id: 'out', text: '@919800000011 hi' };
  await wa.send(message);
  assert.equal(sock.calls.at(-1)[2].mentions, undefined);
  await wa.send({ ...message, mentions: [PEER, PEER] });
  assert.deepEqual(sock.calls.at(-1)[2].mentions, [PEER]);
  await assert.rejects(wa.send({ ...message, text: '@919800000012', mentions: [OTHER] }), /invalid group/);
});

test('an explicit everyone selection encodes the notification in text and supported captions', async () => {
  const chat = '7@g.us';
  const text = 'Hi @all and @919800000011';
  sock.groupMetadata = async id => ({ id, participants: [{ id: ME }, { id: PEER }] });
  let encoded: proto.IMessage | undefined;
  const cache = new Map([
    ['image', proto.Message.encode({ imageMessage: { mimetype: 'image/jpeg' } }).finish()],
    ['video', proto.Message.encode({ videoMessage: { mimetype: 'video/mp4' } }).finish()],
  ]);
  sock.sendMessage = async (remoteJid, content, { messageId }) => {
    const generated = await generateWAMessageContent(content, {
      upload: async () => { throw new Error('unexpected upload') },
      mediaCache: {
        get: <T>(key: string) => cache.get(key.split(':')[0]!) as T | undefined,
        set: () => {},
        del: () => {},
        flushAll: () => {},
      },
    });
    encoded = proto.Message.decode(proto.Message.encode(generated).finish());
    sock.confirm(messageId);
    return { key: { id: messageId, remoteJid, fromMe: true }, messageTimestamp: 1, message: encoded };
  };

  await wa.send({ chat, id: 'plain', text, mentions: [PEER] });
  assert.notEqual(encoded?.extendedTextMessage?.contextInfo?.nonJidMentions, 1);
  await wa.send({ chat, id: 'ping', text, mentions: [PEER, EVERYONE_MENTION_ID, EVERYONE_MENTION_ID] });
  const context = encoded?.extendedTextMessage?.contextInfo;
  assert.equal(context?.nonJidMentions, 1);
  assert.deepEqual(context?.mentionedJid, [PEER]);
  assert.deepEqual(mentions(context, jid => jid, chat, text), [
    { id: PEER, user: '919800000011' }, { id: EVERYONE_MENTION_ID, user: 'all' },
  ]);

  for (const [file, messageKind] of [
    ['fixture.jpg', 'imageMessage'], ['fixture.mp4', 'videoMessage'],
  ] as const) {
    await wa.sendFile({ chat, id: `plain-${file}`, caption: text, path: file });
    assert.equal(encoded?.[messageKind]?.caption, text);
    assert.notEqual(encoded?.[messageKind]?.contextInfo?.nonJidMentions, 1);
    await wa.sendFile({
      chat, id: `ping-${file}`, caption: text,
      media: { path: file, mentions: [PEER, EVERYONE_MENTION_ID] },
    });
    assert.equal(encoded?.[messageKind]?.caption, text);
    assert.equal(encoded?.[messageKind]?.contextInfo?.nonJidMentions, 1);
    assert.deepEqual(encoded?.[messageKind]?.contextInfo?.mentionedJid, [PEER]);
  }
  await wa.sendFile({
    chat, id: 'ping-gif', caption: text,
    media: { path: 'fixture.mp4', gifPlayback: true, mentions: [EVERYONE_MENTION_ID] },
  });
  assert.equal(encoded?.videoMessage?.gifPlayback, true);
  assert.equal(encoded?.videoMessage?.contextInfo?.nonJidMentions, 1);
});

test('everyone requests fail before delivery unless the current group role and message permit them', async () => {
  const chat = '7@g.us';
  const request = { chat, id: 'ping', text: 'Hi @all', mentions: [EVERYONE_MENTION_ID] };
  const refused = /mention everyone unavailable/;
  let admin = true;
  sock.groupMetadata = async id => ({
    id, size: 33, participants: [{ id: ME, ...(admin ? { admin: 'admin' as const } : {}) }, { id: PEER }],
  });
  await wa.send(request);
  assert.equal(sock.calls.at(-1)[2].mentionAll, true);
  admin = false;
  const delivered = sock.calls.length;
  await assert.rejects(wa.send(request), refused);
  await assert.rejects(wa.sendFile({
    chat, id: 'photo', caption: '@all', media: { path: 'fixture.jpg', mentions: request.mentions },
  }), refused);
  admin = true;
  await assert.rejects(wa.send({ ...request, chat: PEER }), refused);
  await assert.rejects(wa.send({ ...request, text: 'https://example.com/@all' }), refused);
  await assert.rejects(wa.send({ ...request, text: 'Hi @alligator' }), refused);
  await assert.rejects(wa.send({ ...request, at: 42 }), refused);
  await assert.rejects(wa.edit(request), refused);
  await assert.rejects(wa.sendFile({
    chat, id: 'document', caption: '@all',
    media: { path: { document: 'fixture.jpg' }, mentions: request.mentions },
  }), refused);
  await assert.rejects(wa.sendFile({
    chat, id: 'view-once', caption: '@all',
    media: { path: 'fixture.jpg', viewOnce: true, mentions: request.mentions },
  }), refused);
  assert.equal(sock.calls.length, delivered);
});

test('WebP attachments use the sticker transport and GIF messages retain their kind', async () => {
  await wa.sendFile({ chat: PEER, id: 'sticker', path: 'hello.webp' });
  assert.deepEqual(sock.calls.at(-1)[2], { sticker: { url: 'hello.webp' } });
  const videoMessage = { mimetype: 'video/mp4' };
  assert.equal(body({ videoMessage: { ...videoMessage, gifPlayback: true } })?.kind, 'gif');
  assert.equal(body({ videoMessage })?.kind, 'video');
});

test('recordings use PTT, ordinary files remain documents', async () => {
  const file = { chat: PEER, id: 'note', path: 'note.ogg' };
  await wa.sendFile({ ...file, voice: true });
  assert.deepEqual(sock.calls.at(-1)[2], { audio: { url: file.path }, mimetype: 'audio/ogg; codecs=opus', ptt: true });
  await wa.sendFile(file);
  assert.equal(sock.calls.at(-1)[2].document.url, file.path);
});

test('expiry deletes cached content once and queues a durable removal', () => {
  const now = Math.floor(Date.now()/1000);
  const message = { extendedTextMessage: { text: 'temporary', contextInfo: { expiration: 60 } } };
  receive({ message, messageTimestamp: now });
  assert.ok(store.getRaw(PEER, 'M1'));
  assert.equal(store.expire(now + 59, wa.id), false);
  assert.equal(store.expire(now + 60, wa.id), true);
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
  assert.deepEqual(drain(), [{ event: 'delete', chat: PEER, id: 'M1' }]);
  assert.equal(store.expire(now + 61, wa.id), false);
  assert.deepEqual(receive({ message: { conversation: 'replayed without timer' } }), []);
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
});

test('wire expiry uses the envelope start and duration, not the chat timer or edit time', () => {
  const now = Math.floor(Date.now() / 1000);
  const message = { extendedTextMessage: { text: 'temporary', contextInfo: { expiration: 600 } } };
  const [frame] = receive({
    message, messageTimestamp: now, ephemeralStartTimestamp: now - 20, ephemeralDuration: 60,
  });
  assert.deepEqual(frame.messages[0].ephemeral, { kind: 'disappearing', expiresAt: now + 40 });
  const [restated] = receive({ message: { conversation: 'partial replay' }, messageTimestamp: now + 500 });
  assert.deepEqual(restated.messages[0].ephemeral, frame.messages[0].ephemeral);
  assert.equal(store.expire(now + 40, wa.id), true);
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
});

test('past history is removed without exposing text; kept and unknown are not permanent', () => {
  const now = Math.floor(Date.now() / 1000);
  const old = { message: { conversation: 'old private text' }, messageTimestamp: now - 60, ephemeralDuration: 60 };
  assert.deepEqual(receive(old), [{ event: 'delete', chat: PEER, id: 'M1' }]);
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
  const key = { remoteJid: PEER, id: 'kept', fromMe: false };
  const [kept] = receive({ ...old, key, keepInChat: { keepType: proto.KeepType.KEEP_FOR_ALL } });
  assert.deepEqual(kept.messages[0].ephemeral, { kind: 'kept' });
  assert.equal(store.expire(now + 600, wa.id), false);
  const [unknown] = receive({ key: { ...key, id: 'legacy' }, message: old.message });
  assert.equal(unknown.messages[0].ephemeral, undefined);
  const [off] = receive({ key: { ...key, id: 'explicit' }, ephemeralDuration: 0 });
  assert.deepEqual(off.messages[0].ephemeral, { kind: 'permanent' });
});

test('expired rows and their quoted text cannot leave a queued history page', () => {
  const now = Math.floor(Date.now() / 1000);
  store.push({ event: 'messages', origin: 'history', messages: [
    { chat: PEER, id: 'M1', text: 'hidden', fromMe: false, ts: now - 60, kind: 'text', status: 3 },
    { chat: PEER, id: 'reply', text: 'reply', fromMe: false, ts: now, kind: 'text', status: 3,
      quote: { id: 'M1', text: 'hidden' } },
  ] });
  store.scheduleExpiry(PEER, 'M1', now);
  const [frame] = drain();
  assert.deepEqual(frame.messages.map(({ id }: { id: string }) => id), ['reply']);
  assert.equal(frame.messages[0].quote.text, 'Message');
  assert.equal(store.expire(now, wa.id), true);
  assert.deepEqual(drain(), [{ event: 'delete', chat: PEER, id: 'M1' }]);
});

test('a masked number never becomes a name', () => {
  sock.emit('contacts.upsert', [{ id: PEER, name: '+91∙∙∙∙∙∙∙∙18' }, { id: OTHER, name: '+91 98∙∙∙∙∙∙18', notify: 'Bea' }]);
  assert.deepEqual(drain(), [{ event: 'contacts', contacts: [{ id: OTHER, notify: 'Bea' }] }]);
});

test('opening reads the saved names again once, and learns our username', async () => {
  receive({ verifiedBizName: 'Pizza Shop' });
  sock.emit('connection.update', { connection: 'open' });
  await new Promise(r => setTimeout(r, 30));
  assert.deepEqual(sock.calls.filter(call => call[0] === 'resync'), [['resync', ['critical_unblock_low'], null]]);
  const events = drain();
  assert.ok(events.some(e => e.event === 'contacts' && e.contacts[0].name === 'Meera Saved'));
  assert.ok(events.some(e => e.event === 'chats' && e.chats[0].name === 'Pizza Shop'));
  assert.equal(live.at(-1).user.username, 'meera');
  const queries = sock.calls.filter(call => call[0] !== 'resync').length;
  sock.emit('connection.update', { connection: 'open' });
  await new Promise(r => setTimeout(r, 30));
  assert.equal(sock.calls.filter(call => call[0] === 'resync').length, 1);
  assert.ok(sock.calls.filter(call => call[0] !== 'resync').length > queries,
    'a reconnect asks startup queries again');
});

test('forward, star, pin and remove reach WhatsApp and report back', async () => {
  receive();
  await wa.forward({ chat: PEER, id: 'M1', to: OTHER });
  assert.equal(sock.calls[0][1], OTHER);
  assert.equal(sock.calls[0][2].forward.key.id, 'M1');
  await wa.star({ chat: PEER, id: 'M1', starred: true });
  assert.deepEqual(sock.calls[1][1], { star: { messages: [{ id: 'M1', fromMe: false }], star: true } });
  await wa.pin({ chat: PEER, id: 'M1', pinned: true });
  assert.equal(sock.calls[2][2].type, 1);
  assert.equal(sock.calls[2][2].time, 2592000);
  await wa.pin({ chat: PEER, id: 'M1', pinned: false });
  assert.equal(sock.calls[3][2].type, 2);
  await wa.remove({ chat: PEER, id: 'M1', everyone: false });
  assert.equal(sock.calls[4][1].deleteForMe.timestamp, 5);
  await wa.remove({ chat: PEER, id: 'M1', everyone: true });
  assert.equal(sock.calls[5][2].delete.id, 'M1');
  assert.deepEqual(drain(), [
    { event: 'mark', chat: PEER, id: 'M1', starred: true },
    { event: 'mark', chat: PEER, id: 'M1', pinned: true, pinnedAt: 1, pinDuration: 2592000 },
    { event: 'mark', chat: PEER, id: 'M1', pinned: false, pinnedAt: 1 },
    { event: 'mark', chat: PEER, id: 'M1', gone: true },
    { event: 'delete', chat: PEER, id: 'M1', reason: 'revoke' },
  ]);
  await assert.rejects(wa.star({ chat: PEER, id: 'nope', starred: true }), /not found/);
});

test('only explicit revoke confirmations label a durable delete', async () => {
  const key = (id: string) => ({ remoteJid: PEER, id, fromMe: true });
  receive({ key: key('local') });
  sock.sendMessage = async () => { throw new Error('refused') };
  await assert.rejects(wa.remove({ chat: PEER, id: 'local', everyone: true }), /refused/);
  assert.deepEqual(drain(), []);

  sock.emit('messages.update', [
    { key: key('explicit'), update: { message: null, messageStubType: proto.WebMessageInfo.StubType.REVOKE } },
    { key: key('unknown'), update: { message: null } },
  ]);
  sock.emit('messages.delete', { keys: [key('phone-delete')] });
  assert.deepEqual(drain(), [
    { event: 'delete', chat: PEER, id: 'explicit', reason: 'revoke' },
    { event: 'delete', chat: PEER, id: 'unknown' },
    { event: 'delete', chat: PEER, id: 'phone-delete' },
  ]);
});

test('pins preserve the selected duration after acceptance and reject unsupported values', async () => {
  receive();
  for (const duration of [86400, 604800, 2592000] as const) {
    await wa.pin({ chat: PEER, id: 'M1', pinned: true, duration });
    assert.equal(sock.calls.at(-1)[2].time, duration);
    assert.deepEqual(drain(), [
      { event: 'mark', chat: PEER, id: 'M1', pinned: true, pinnedAt: 1, pinDuration: duration },
    ]);
  }
  const sends = sock.calls.length;
  for (const duration of [0, 86401, 604800.5, '86400', null]) {
    const untrusted = { chat: PEER, id: 'M1', pinned: true, duration };
    await assert.rejects(wa.pin(untrusted as Parameters<WhatsApp['pin']>[0]), /invalid pin duration/);
  }
  assert.equal(sock.calls.length, sends);
  assert.deepEqual(drain(), []);

  sock.sendMessage = async () => { throw new Error('rejected') };
  await assert.rejects(wa.pin({ chat: PEER, id: 'M1', pinned: true, duration: 86400 }), /rejected/);
  assert.deepEqual(drain(), []);
});

test('pins and stars made on the phone are followed', () => {
  receive();
  sock.emit('messages.upsert', { messages: [{ key: { remoteJid: PEER, id: 'P1', fromMe: false }, message: {
    pinInChatMessage: { key: { id: 'M1' }, type: 1, senderTimestampMs: 5000 },
    messageContextInfo: { messageAddOnDurationInSecs: 604800 },
  }, messageTimestamp: 6 }], type: 'notify' });
  sock.emit('messages.update', [{ key: { remoteJid: PEER, id: 'M1' }, update: { starred: true } }]);
  assert.deepEqual(drain(), [
    { event: 'mark', chat: PEER, id: 'M1', pinned: true, pinnedAt: 5, pinDuration: 604800 },
    { event: 'messages', origin: 'live', messages: [{ id: 'P1', chat: PEER, sender: PEER, fromMe: false, ts: 6, kind: 'system', text: 'pinned a message.', status: 3 }] },
    { event: 'mark', chat: PEER, id: 'M1', starred: true },
  ]);
  sock.emit('messages.upsert', { messages: [{ key: { remoteJid: PEER, id: 'P2', fromMe: false }, message: { pinInChatMessage: { key: { id: 'M1' }, type: 2 } }, messageTimestamp: 7 }], type: 'notify' });
  assert.deepEqual(drain(), [
    { event: 'mark', chat: PEER, id: 'M1', pinned: false, pinnedAt: 7 },
    { event: 'messages', origin: 'live', messages: [{ id: 'P2', chat: PEER, sender: PEER, fromMe: false, ts: 7, kind: 'system', text: 'unpinned a message.', status: 3 }] },
  ]);
});

test('mentions keep their raw @user placeholder so the app can show names', () => {
  const lid = '339310807870@lid';
  const message = {
    extendedTextMessage: {
      text: '@339310807870 @919800000011 hello',
      contextInfo: { mentionedJid: [lid, PEER, PEER] },
    },
  };
  const [event] = receive({ message });
  assert.deepEqual(event.messages[0].mentions, [
    { id: lid, user: '339310807870' },
    { id: PEER, user: '919800000011' },
  ]);
  assert.equal(event.messages[0].text, '@339310807870 @919800000011 hello');

  // Older stored messages get their mentions backfilled once on open.
  sock.emit('connection.update', { connection: 'open' });
  return new Promise<void>(resolve => setTimeout(() => {
    const events = drain();
    const recovered = events.find(e => e.event === 'forwarded');
    assert.deepEqual(recovered?.mentions, [{ chat: PEER, id: 'M1', mentions: event.messages[0].mentions }]);
    resolve();
  }, 50));
});

test('a one-to-one message with an empty author belongs to that person', () => {
  const [e] = receive({ key: { remoteJid: PEER, id: 'M1', fromMe: false, participant: '' } });
  assert.equal(e.messages[0].sender, PEER);
});

test('forwarded messages say so, also those stored before', async () => {
  const message = { extendedTextMessage: { text: 'pass it on', contextInfo: { isForwarded: true, forwardingScore: 6, expiration: 86400 } } };
  const messageTimestamp = Math.floor(Date.now()/1000);
  assert.equal(receive({ message, messageTimestamp })[0].messages[0].forwarded, 6);
  assert.equal(receive()[0].messages[0].forwarded, undefined);
  receive({ message, messageTimestamp });
  sock.emit('connection.update', { connection: 'open' });
  await new Promise(r => setTimeout(r, 40));
  const events = drain();
  assert.deepEqual(events.find(e => e.event === 'forwarded').messages, [{ chat: PEER, id: 'M1', count: 6 }]);
  assert.ok(events.some(e => e.event === 'chats' && e.chats[0].disappearing === 86400));
  assert.deepEqual(events.find(e => e.event === 'blocklist').chats, [OTHER]);
  sock.calls = [];
  await wa.send({ chat: PEER, id: 'S1', text: 'yo' });
  assert.equal(sock.calls[0][3].ephemeralExpiration, 86400, 'our messages vanish there too');
});

test('a synced group message without a sender in its key does not stop archiving', async () => {
  const group = '5@g.us';
  sock.emit('messages.upsert', { type: 'append', messages: [{ key: { remoteJid: group, id: 'G1', fromMe: false }, participant: PEER, messageTimestamp: 1_700_000_100, message: { conversation: 'hi' } }] });
  await wa.modify({ chat: group, archived: false });
  const [, mod] = sock.calls.pop()!;
  assert.equal(mod.archive, false);
  assert.equal(mod.lastMessages[0].key.participant, PEER);
});

test('phone reminders and clears survive incremental chat updates', () => {
  for (const unreadCount of [-1, 0]) {
    sock.emit('chats.update', [{ id: PEER, unreadCount }]);
    assert.equal(drain().find(e => e.event === 'chats')?.chats[0].unread, unreadCount);
  }
});

test('manual unread uses the group message range and can be cleared', async () => {
  const chat = '987@g.us';
  await assert.rejects(wa.modify({ chat, markRead: false }), /no messages/);
  sock.emit('messages.upsert', { type: 'append', messages: [{ key: { remoteJid: chat, id: 'U1', fromMe: false }, participant: PEER, messageTimestamp: 1700000100, message: { conversation: 'hi' } }] });
  for (const markRead of [false, true]) {
    await wa.modify({ chat, markRead });
    const [, mod] = sock.calls.pop()!;
    assert.equal(mod.markRead, markRead);
    assert.equal(mod.lastMessages[0].key.participant, PEER);
    assert.equal(mod.lastMessages[0].key.id, 'U1');
  }
});

test('our own account', async () => {
  assert.deepEqual(await wa.account(), { name: 'Me', username: (await sock.getUsername()).username, about: 'Busy', timer: 0, privacy: { last: 'all', readreceipts: 'none' } });
  // The newer kind of About comes first, unless it has run out.
  const since = String(Math.floor(Date.now() / 1000) - 60);
  const text = (lasts: string) => ({ tag: 'text_status', attrs: { text: 'At the beach', ephemeral_duration_sec: lasts, last_update_time: since }, content: [{ tag: 'emoji', attrs: { content: '🏖️' } }] });
  sock.asked.text_status = text('86400');
  assert.equal((await wa.account()).about, '🏖️ At the beach');
  sock.asked.text_status = text('-1');
  assert.equal((await wa.account()).about, '🏖️ At the beach');
  sock.asked.text_status = text('30');
  assert.equal((await wa.account()).about, 'Busy');
  sock.asked.text_status = { tag: 'text_status', attrs: { text: '\u2800', ephemeral_duration_sec: '-1', last_update_time: since } };
  assert.equal((await wa.account()).about, '', 'one that cannot be seen');
  assert.deepEqual(await wa.fullPhoto({ chat: PEER }), { path: null });
  assert.deepEqual(sock.calls.pop(), ['picture', 'image']);
  await wa.setPrivacy({ name: 'last', value: 'none' });
  assert.deepEqual(sock.calls.pop(), ['last', 'none']);
  await assert.rejects(wa.setPrivacy({ name: 'constructor', value: 'x' }));
  await wa.setTimer({ seconds: 86400 });
  assert.deepEqual(sock.calls.pop(), ['timer', 86400]);
  // It applies to chats we start, and only to those.
  const lasts = () => (sock.calls.findLast(c => c[0] === 'send') as any)[3].ephemeralExpiration;
  await wa.send({ chat: PEER, id: 'D1', text: 'old friend' });
  assert.equal(lasts(), undefined);
  await wa.send({ chat: '919877777777@s.whatsapp.net', id: 'D2', text: 'hello', fresh: true });
  assert.equal(lasts(), 86400);
  await wa.send({ chat: '919877777777@s.whatsapp.net', id: 'D3', text: 'again' });
  assert.equal(lasts(), 86400);
  await wa.setProfile({ about: '', username: '' });
  assert.deepEqual(sock.calls.splice(-2), [['about', ''], ['noUsername']]);
  await wa.setPhoto({ path: null });
  assert.equal(sock.calls.pop()[0], 'noPhoto');
  await wa.setPhoto({ path: import.meta.filename });
  const [, iq] = sock.calls.pop()!;
  assert.equal(iq.attrs.xmlns, 'w:profile:picture');
  assert.ok(Buffer.isBuffer(iq.content[0].content));
  assert.deepEqual(await wa.createGroup({ name: 'Trip', people: [PEER] }), { chat: '77@g.us' });
  assert.ok(drain().some((e: any) => e.event === 'chats' && e.chats[0].id === '77@g.us' && e.chats[0].name === 'Trip'));
});

test('whole-chat actions', async () => {
  receive();
  await wa.modify({ chat: PEER, mutedUntil: Number.MAX_SAFE_INTEGER });
  assert.deepEqual(sock.calls.pop(), ['modify', { mute: -1 }, PEER]);
  await wa.disappearing({ chat: PEER, seconds: 604800 });
  assert.deepEqual(sock.calls.pop(), ['send', PEER, { disappearingMessagesInChat: 604800 }]);
  assert.deepEqual(drain(), [{ event: 'chats', chats: [{ id: PEER, disappearing: 604800 }] }]);
  await wa.block({ chat: PEER, blocked: true });
  assert.deepEqual(sock.calls.pop(), ['block', PEER, 'block']);
  assert.deepEqual(drain(), [{ event: 'chats', chats: [{ id: PEER, blocked: true }] }]);
  assert.deepEqual(await wa.callLink({ video: true }), { url: 'https://call.whatsapp.com/video/T-video' });
  await wa.leave({ chat: '1@g.us' });
  assert.deepEqual(sock.calls.pop(), ['leave', '1@g.us']);
  await wa.clear({ chat: PEER });
  const [, mod] = sock.calls.pop();
  assert.equal(mod.clear, true);
  assert.equal(mod.lastMessages[0].key.id, 'M1');
  assert.deepEqual(drain(), [{ event: 'chatCleared', chat: PEER }]);
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
  receive();
  await wa.deleteChat({ chat: PEER });
  assert.equal(sock.calls.pop()[1].delete, true);
  assert.deepEqual(drain(), [{ event: 'chatGone', chat: PEER }]);
});

test('view once messages only say that they came', () => {
  const [gone] = receive({ key: { remoteJid: PEER, id: 'V1', fromMe: false, isViewOnce: true }, message: undefined });
  assert.equal(gone.messages[0].kind, 'viewOnce');
  const picture = { imageMessage: { mimetype: 'image/jpeg', caption: 'secret', viewOnce: true } };
  for (const message of [{ viewOnceMessageV2: { message: picture } }, { ephemeralMessage: { message: { viewOnceMessage: { message: picture } } } }, picture]) {
    const m = receive({ message })[0].messages[0];
    assert.deepEqual([m.kind, m.text, m.media], ['viewOnce', '', undefined]);
  }
});

test('legacy clear and delete still clean up chats with no cached messages', async () => {
  await wa.clear({ chat: PEER });
  await wa.deleteChat({ chat: PEER });
  assert.deepEqual(sock.calls, []);
  assert.deepEqual(drain(), [
    { event: 'chatCleared', chat: PEER },
    { event: 'chatGone', chat: PEER },
  ]);
});

test('opening and refreshing publish authoritative blocklists without a socket echo', async () => {
  let blocked = [OTHER, OTHER, 'status@broadcast'];
  sock.fetchBlocklist = async () => blocked;
  sock.emit('connection.update', { connection: 'open' });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(drain().filter(e => e.event === 'blocklist'), [
    { event: 'blocklist', chats: [OTHER] },
  ]);

  blocked = [];
  assert.deepEqual(await wa.fetchBlocklist(), { chats: [] });
  assert.deepEqual(drain().filter(e => e.event === 'blocklist'), [
    { event: 'blocklist', chats: [] },
  ]);

  sock.fetchBlocklist = async () => { throw new Error('fixture refusal') };
  await assert.rejects(wa.fetchBlocklist(), /fixture refusal/);
  assert.deepEqual(drain(), []);
});

test('blocklist refresh joins an in-flight read and will not persist a replaced socket', async () => {
  let finish: (chats: string[]) => void = () => {};
  let requests = 0;
  sock.fetchBlocklist = () => {
    requests++;
    return new Promise(resolve => { finish = resolve });
  };
  const first = wa.fetchBlocklist();
  const second = wa.fetchBlocklist();
  assert.equal(requests, 1);
  wa.attach(new FakeSocket() as unknown as WASocket, async () => {});
  finish([OTHER]);
  for (const result of [first, second]) {
    await assert.rejects(result, /connection changed/);
  }
  assert.deepEqual(drain(), []);
});

const scopedDelete = (chat = PEER, id = 'M1', ts = 5) => ({ boundary: { chat, id, ts } });

test('chat deletion requires a valid, scoped message boundary', async () => {
  await assert.rejects(wa.deleteChat(scopedDelete()), /valid message boundary/);
  receive({ messageTimestamp: 0 });
  await assert.rejects(wa.deleteChat(scopedDelete()), /valid message boundary/);
  await assert.rejects(wa.deleteChat(scopedDelete(OTHER)), /valid message boundary/);
  await assert.rejects(wa.deleteChat(scopedDelete('status@broadcast')), /unsupported chat/);
  await assert.rejects(wa.deleteChat({ chat: PEER, ...scopedDelete() }), /invalid scoped chat deletion/);
  await assert.rejects(wa.deleteChat({} as { chat: string }));
  assert.deepEqual(sock.calls, []);
  assert.deepEqual(drain(), []);
  assert.ok(store.getRaw(PEER, 'M1'));
});

test('chat deletion keeps a new message arriving at the boundary second', async () => {
  receive();
  receive({ key: { remoteJid: PEER, id: 'M3', fromMe: false }, messageTimestamp: 6 });
  sock.chatModify = async (...args) => {
    sock.calls.push(['modify', ...args]);
    receive({ key: { remoteJid: PEER, id: 'M2', fromMe: false } });
  };
  await wa.deleteChat(scopedDelete());
  const [, mod] = sock.calls.at(-1);
  assert.equal(mod.delete, true);
  assert.equal(mod.lastMessages[0].key.id, 'M1');
  assert.deepEqual(drain(), [
    { event: 'delete', chat: PEER, id: 'M1' },
    { event: 'chatGone', chat: PEER },
  ]);
  assert.equal(store.getRaw(PEER, 'M1'), undefined);
  assert.ok(store.getRaw(PEER, 'M2'));
  assert.ok(store.getRaw(PEER, 'M3'));
});

test('refused chat deletion keeps raw history and emits no deletion', async () => {
  receive();
  sock.chatModify = async () => { throw new Error('fixture refusal') };
  await assert.rejects(wa.deleteChat(scopedDelete()), /fixture refusal/);
  assert.deepEqual(drain(), []);
  assert.ok(store.getRaw(PEER, 'M1'));
});

function receiveAlbum() {
  const key = (id: string) => ({ remoteJid: PEER, id, fromMe: false });
  receive({ key: key('A'), message: { albumMessage: { expectedImageCount: 1, expectedVideoCount: 1 } } });
  for (const [id, kind] of [['V', 'videoMessage'], ['I', 'imageMessage']] as const) {
    const messageContextInfo = { messageAssociation: { associationType: 1, parentMessageKey: key('A'), messageIndex: id === 'I' ? 0 : 1 } };
    const media = {
      caption: 'Caption ' + id, directPath: '/existing/' + id, mediaKey: Buffer.alloc(32, 7),
      contextInfo: { forwardingScore: 2, mentionedJid: [PEER], stanzaId: 'quoted', quotedMessage: { conversation: 'old' } },
    };
    const message = id === 'I' ? { [kind]: media, messageContextInfo }
      : { associatedChildMessage: { message: { [kind]: media } }, messageContextInfo };
    receive({ key: key(id), message });
  }
}

test('a forward reuses ordered album media with a fresh key and timer for each destination', async () => {
  receiveAlbum();
  store.setExpiry(OTHER, 86400);
  const sent: any[] = [];
  sock.sendMessage = async (to, content, options) => {
    const message = await generateWAMessage(to, content, {
      ...options, userJid: ME, messageId: 'new-' + sent.length,
      upload: async () => assert.fail('a forward must reuse the existing media'),
    });
    sent.push({ to, content, message: message.message, key: message.key });
    return message as any;
  };
  Object.assign(sock, {
    async relayMessage(to: string, message: any, options: any) {
      sent.push({ to, message: proto.Message.decode(proto.Message.encode(message).finish()), key: { id: options.messageId } });
    },
    async upsertMessage(child: any, type: string) {
      assert.equal(type, 'append');
      assert.equal(child.key.id, sent.at(-1).key.id);
    },
  });
  for (const to of [OTHER, ME]) {
    const start = sent.length;
    await wa.forward({ chat: PEER, ids: ['V', 'I'], to });
    assert.equal(sent.length, start + 3);
    const [parent, photo, video] = sent.slice(start);
    assert.deepEqual(parent.content.album, { expectedImageCount: 1, expectedVideoCount: 1 });
    assert.equal(parent.key.remoteJid, to);
    assert.equal(parent.key.id, 'new-' + start);
    assert.equal(parent.message.albumMessage.contextInfo?.expiration || 0, to === OTHER ? 86400 : 0);
    for (const [item, id, media] of [[photo, 'I', photo.message.imageMessage], [video, 'V', video.message.videoMessage]]) {
      assert.equal(item.to, to);
      const link = item.message.messageContextInfo.messageAssociation;
      assert.equal(link.associationType, 1);
      assert.equal(link.parentMessageKey.id, parent.key.id);
      assert.equal(link.parentMessageKey.remoteJid, to);
      assert.equal(link.messageIndex, id === 'I' ? 0 : 1);
      assert.equal(media.caption, 'Caption ' + id);
      assert.equal(media.directPath, '/existing/' + id);
      assert.deepEqual(Buffer.from(media.mediaKey), Buffer.alloc(32, 7));
      assert.equal(media.contextInfo.forwardingScore, 3);
      assert.equal(media.contextInfo.quotedMessage ?? null, null);
      assert.equal(media.contextInfo.mentionedJid?.length ?? 0, 0);
      assert.equal(media.contextInfo.expiration || 0, to === OTHER ? 86400 : 0);
    }
  }
});

test('single, mixed and incomplete forwards shed their source association', async () => {
  receiveAlbum();
  receive();
  await wa.forward({ chat: PEER, id: 'I', to: OTHER });
  await wa.forward({ chat: PEER, ids: ['I', 'M1'], to: OTHER });
  receive({ key: { remoteJid: PEER, id: 'A', fromMe: false }, message: { albumMessage: { expectedImageCount: 2, expectedVideoCount: 1 } } });
  await wa.forward({ chat: PEER, ids: ['I', 'V'], to: OTHER });
  assert.deepEqual(sock.calls.map(call => call[2].forward.key.id), ['I', 'I', 'M1', 'I', 'V']);
  for (const [, , content] of sock.calls) {
    assert.equal(content.association, undefined);
    assert.ok(!content.forward.message.messageContextInfo?.messageAssociation);
  }
});

test('an album refuses offline and missing media before sending, and stops on a failed parent', async () => {
  receiveAlbum();
  const params = { chat: PEER, ids: ['I', 'V'], to: OTHER };
  sock.getStatus = () => 'closed';
  await assert.rejects(wa.forward(params), /offline/);
  sock.getStatus = () => 'open';
  await assert.rejects(wa.forward({ ...params, ids: ['I', 'missing'] }), /not found/);
  assert.equal(sock.calls.length, 0);
  await assert.rejects(wa.forward(params), /album not sent/);
  assert.equal(sock.calls.length, 1);
});

test('photos sent together name their album', () => {
  const [event] = receive({ key: { remoteJid: PEER, id: 'A1', fromMe: false }, message: { albumMessage: { expectedImageCount: 2 } } });
  assert.deepEqual([event.messages[0].kind, event.messages[0].text], ['album', '']);
  const link = { messageAssociation: { associationType: 1, parentMessageKey: { remoteJid: PEER, id: 'A1' } } };
  const picture = { imageMessage: { mimetype: 'image/jpeg' } };
  for (const message of [{ ...picture, messageContextInfo: link }, { ephemeralMessage: { message: { ...picture, messageContextInfo: link } } }]) {
    assert.equal(receive({ message })[0].messages[0].album, 'A1');
  }
  assert.equal(receive({ message: picture })[0].messages[0].album, undefined);
});

test('pictures bring a small preview and links a card', () => {
  const jpegThumbnail = new Uint8Array([1, 2, 3]);
  const read = (message: object) => receive({ message })[0].messages[0];
  assert.equal(read({ imageMessage: { mimetype: 'image/jpeg', jpegThumbnail } }).thumb, 'AQID');
  assert.equal(read({ viewOnceMessage: { message: { imageMessage: { mimetype: 'image/jpeg', jpegThumbnail } } } }).thumb, undefined);
  const m = read({ extendedTextMessage: { text: 'see https://a.example/b', matchedText: 'https://a.example/b', title: 'A page', description: 'About it', jpegThumbnail } });
  assert.deepEqual([m.link, m.thumb], [{ url: 'https://a.example/b', title: 'A page', text: 'About it' }, 'AQID']);
  assert.equal(read({ extendedTextMessage: { text: 'plain' } }).link, undefined);
});
