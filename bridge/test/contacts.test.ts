import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import type { WASocket } from 'baileys';
import { checkNumber, contactContent, savePerson } from '../src/contacts.ts';
import { Store } from '../src/store.ts';
import { WhatsApp } from '../src/wa.ts';

const entered = '15550100200';
const canonical = '15550100300@s.whatsapp.net';

test('number lookup uses the canonical reply, distinguishes no match and refuses malformed input', async () => {
  const socket = {
    async onWhatsApp(jid: string) {
      assert.equal(jid, `${entered}@s.whatsapp.net`);
      return [{ jid: canonical, exists: true }];
    },
  };
  assert.equal(await checkNumber(socket, entered), canonical);
  assert.equal(await checkNumber({ onWhatsApp: async () => [] }, entered), null);
  await assert.rejects(checkNumber({ onWhatsApp: async () => undefined }, entered), /did not return a result/);
  await assert.rejects(checkNumber(socket, `${entered}@lid`), /invalid international phone/);
  await assert.rejects(checkNumber({
    onWhatsApp: async () => [{ jid: '1234567@lid', exists: true }],
  }, entered), /did not return a phone JID/);
});

test('both phone and WhatsApp-only saves sync the name; only the primary phone flag differs', async () => {
  for (const toPhone of [true, false]) {
    await savePerson({
      async addOrEditContact(id, contact) {
        assert.equal(id, canonical);
        assert.deepEqual(contact, {
          fullName: 'Alex Example',
          firstName: 'Alex',
          pnJid: canonical,
          saveOnPrimaryAddressbook: toPhone,
        });
      },
    }, canonical, { name: 'Alex Example', firstName: 'Alex', toPhone });
  }
  const lid = '1234567@lid';
  assert.deepEqual(await savePerson({
    async addOrEditContact(id, contact) {
      assert.equal(id, lid);
      assert.deepEqual(contact, {
        fullName: 'Alex Example', firstName: '', lidJid: lid, saveOnPrimaryAddressbook: false,
      });
    },
  }, lid, { name: 'Alex Example', toPhone: false }), { name: 'Alex Example', firstName: null });
});

test('the single-card payload names the nested contact as Baileys expects', () => {
  const vcard = 'BEGIN:VCARD\nVERSION:3.0\nFN:Alex\nTEL;type=CELL;waid=15550100200:+15550100200\nEND:VCARD';
  assert.deepEqual(contactContent('Alex', vcard), {
    contacts: { displayName: 'Alex', contacts: [{ displayName: 'Alex', vcard }] },
  });
  assert.throws(() => contactContent('Alex', 'not a vCard'), /invalid contact card/);
});

test('every card of a shared list reaches the app, live and from history, and survives a restart', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'dak-contacts-'));
  const db = join(dir, 'fixture.db');
  let store = new Store(db);
  const wa = new WhatsApp(dir, store, () => {}, () => {});
  t.after(async () => { store.close(); rmSync(dir, { recursive: true, force: true }); });
  const ev = new EventEmitter();
  wa.attach({
    user: { id: '15550100999@s.whatsapp.net' }, ev, ws: new EventEmitter(), getStatus: () => 'open', destroy: async () => {},
  } as unknown as WASocket, async () => {});
  const card = (name: string, extra = '') => `BEGIN:VCARD\nVERSION:3.0\nFN:${name}\nTEL;waid=15550100200:+15550100200${extra}\nEND:VCARD`;
  const row = (id: string, message: object) => ({ key: { id, remoteJid: canonical, fromMe: false }, messageTimestamp: 1000, message });
  const list = (...vcards: unknown[]) => ({ contactsArrayMessage: {
    displayName: `${vcards.length} contacts`, contacts: vcards.map(vcard => ({ displayName: 'Doe, Zoe\nEND:VCARD', vcard })),
  } });
  const [alice, bob, carol] = [card('Alice'), card('Bob'), card('Carol')];
  ev.emit('messages.upsert', { type: 'notify', messages: [
    row('ONE', { contactMessage: { displayName: 'Alice', vcard: alice } }),
    row('LIVE', list(alice, bob, carol)),
    row('EPHEMERAL', { ephemeralMessage: { message: list(alice, bob) } }),
    row('BROKEN', list(alice, '', null, 'not a card', `${bob}\r\n`)),
    row('NAMELESS', list('BEGIN:VCARD\nFN:\nEND:VCARD', 'BEGIN:VCARD\nitem1.FN;CHARSET=UTF-8:Bob\nEND:VCARD')),
    row('EMPTY', list()),
    row('HUGE', list(alice, card('Big', `\nPHOTO:${'A'.repeat(1_000_000)}`), bob)),
  ] });
  ev.emit('messaging-history.set', { chats: [], contacts: [], messages: [row('OLD', list(alice, bob))], isLatest: true });
  await wa.close();
  store.close();
  store = new Store(db);
  const seen = new Map(store.pending(0).flatMap(event => event.event === 'messages' ? event.messages : [])
    .map(message => [message.id, [message.kind, message.text, message.vcard]]));
  assert.deepEqual(Object.fromEntries(seen), {
    ONE: ['contact', 'Alice', alice],
    LIVE: ['contact', '3 contacts', [alice, bob, carol].join('\n')],
    EPHEMERAL: ['contact', '2 contacts', [alice, bob].join('\n')],
    BROKEN: ['contact', '5 contacts', [alice, bob].join('\n')],
    NAMELESS: ['contact', '2 contacts',
      'BEGIN:VCARD\nFN:\nFN:Doe\\, Zoe END:VCARD\nEND:VCARD\nBEGIN:VCARD\nitem1.FN;CHARSET=UTF-8:Bob\nEND:VCARD'],
    EMPTY: ['contact', '0 contacts', undefined],
    HUGE: ['contact', '3 contacts', [alice, bob].join('\n')],
    OLD: ['contact', '2 contacts', [alice, bob].join('\n')],
  });
});
