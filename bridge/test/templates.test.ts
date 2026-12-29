import { test } from 'node:test';
import type { TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { proto } from 'baileys';
import type { WAMessage, WAMessageContent } from 'baileys';
import { body, label, message } from '../src/convert.ts';
import { recover } from '../tools/recover.ts';

const PN = '919800000001@s.whatsapp.net';
const OTHER = '919800000002@s.whatsapp.net';
const TOOL = fileURLToPath(new URL('../tools/recover.ts', import.meta.url));

test('business messages expose readable content, not action payloads', () => {
  assert.equal(body({ templateMessage: { hydratedTemplate: { hydratedContentText: 'Order ready', hydratedFooterText: 'Store' } } })?.text, 'Order ready\nStore');
  assert.equal(body({ interactiveMessage: { body: { text: 'Hello' } } })?.text, 'Hello');
  assert.equal(body({ listMessage: { title: 'Menu', description: 'Pick one' } })?.text, 'Menu\nPick one');
  assert.equal(body({ templateMessage: {} })?.kind, 'unsupported');
});

test('typed templates keep actual text apart from identifiers and button labels', () => {
  assert.deepEqual(body({
    templateMessage: {
      contextInfo: { stanzaId: 'Q0' },
      hydratedTemplate: {
        hydratedTitleText: 'Order',
        hydratedContentText: 'Ready',
        hydratedFooterText: 'Store',
        hydratedButtons: [{ quickReplyButton: { displayText: 'Hidden button label', id: 'hidden-id' } }],
      },
      templateId: 'hidden-template-id',
    },
  }), { kind: 'text', text: 'Order\nReady\nStore', context: { stanzaId: 'Q0' } });

  assert.equal(body({ templateMessage: { hydratedFourRowTemplate: { hydratedContentText: 'Four row' } } })?.text, 'Four row');
  assert.equal(body({
    templateMessage: {
      fourRowTemplate: {
        content: { fallbackLg: 'en', hydratedHsm: { hydratedTemplate: { hydratedContentText: 'Structured' } } },
        footer: { hydratedHsm: { hydratedTemplate: { hydratedFooterText: 'Footer' } } },
        buttons: [{ quickReplyButton: { displayText: { hydratedHsm: { hydratedTemplate: { hydratedContentText: 'Hidden label' } } }, id: 'hidden' } }],
      },
    },
  })?.text, 'Structured\nFooter');
  assert.equal(body({
    templateMessage: {
      interactiveMessageTemplate: {
        body: { text: 'Pick one' },
        footer: { text: 'Tap' },
        nativeFlowMessage: { buttons: [{ name: 'quick_reply', buttonParamsJson: '{"display_text":"Secret button","id":"secret-id"}' }] },
      },
    },
  })?.text, 'Pick one\nTap');

  assert.deepEqual(body({
    templateMessage: { hydratedTemplate: { hydratedButtons: [{ quickReplyButton: { displayText: 'Only a label', id: 'x' } }] } },
  }), { kind: 'unsupported', text: '' });
  assert.deepEqual(body({
    templateMessage: { hydratedTemplate: { imageMessage: { mimetype: 'image/jpeg', fileLength: 12 } } },
  }), { kind: 'image', text: '', media: { mime: 'image/jpeg', size: 12 } });
});

test('typed interactive messages combine visible text and exclude action payloads', () => {
  assert.deepEqual(body({
    interactiveMessage: {
      header: { title: 'Head', subtitle: 'Sub' },
      body: { text: 'Hello' },
      footer: { text: 'Foot' },
      contextInfo: { stanzaId: 'I0' },
      nativeFlowMessage: {
        buttons: [{ name: 'quick_reply', buttonParamsJson: '{"display_text":"Hidden button","id":"secret-button"}' }],
        messageParamsJson: '{"limited_time_offer":{"text":"Hidden offer","copy_code":"secret-code"}}',
      },
    },
  }), { kind: 'text', text: 'Head\nSub\nHello\nFoot', context: { stanzaId: 'I0' } });

  assert.equal(body({
    interactiveMessage: {
      body: { text: 'Choose' },
      carouselMessage: {
        cards: [
          { header: { title: 'Card A' }, body: { text: 'A body' }, footer: { text: 'A footer' } },
          { body: { text: 'B body' } },
        ],
      },
    },
  })?.text, 'Choose\nCard A\nA body\nA footer\nB body');

  assert.deepEqual(body({
    interactiveMessage: { nativeFlowMessage: { buttons: [{ name: 'quick_reply', buttonParamsJson: '{"display_text":"Only label","id":"x"}' }] } },
  }), { kind: 'unsupported', text: '' });
  assert.deepEqual(body({
    interactiveMessage: { header: { imageMessage: { mimetype: 'image/png' } } },
  }), { kind: 'image', text: '', media: { mime: 'image/png' } });
});

test('comments unwrap nested content and encrypted comments stay hidden', () => {
  assert.deepEqual(body({
    commentMessage: { targetMessageKey: { id: 'post' }, message: { conversation: 'Nice post' } },
  }), { kind: 'text', text: 'Nice post' });
  assert.deepEqual(body({
    commentMessage: { message: { imageMessage: { caption: 'Pic', mimetype: 'image/jpeg' } } },
  }), { kind: 'image', text: 'Pic', media: { mime: 'image/jpeg' } });
  assert.deepEqual(body({
    commentMessage: { message: { extendedTextMessage: { text: 'Nested', contextInfo: { stanzaId: 'c1' } } } },
  }), { kind: 'text', text: 'Nested', context: { stanzaId: 'c1' } });
  assert.deepEqual(body({ commentMessage: {} }), { kind: 'unsupported', text: '' });
  assert.equal(body({ encCommentMessage: { encPayload: new Uint8Array([1, 2]) } }), undefined);
});

test('responses use display text only, never ids or params payloads', () => {
  assert.deepEqual(body({
    buttonsResponseMessage: { selectedButtonId: 'secret-id', selectedDisplayText: 'Yes please', contextInfo: { stanzaId: 'b1' } },
  }), { kind: 'text', text: 'Yes please', context: { stanzaId: 'b1' } });
  assert.deepEqual(body({
    templateButtonReplyMessage: { selectedId: 'secret-template-id', selectedDisplayText: 'Track order', contextInfo: { stanzaId: 't1' } },
  }), { kind: 'text', text: 'Track order', context: { stanzaId: 't1' } });
  assert.deepEqual(body({
    listResponseMessage: {
      title: 'Size M', description: 'Blue', singleSelectReply: { selectedRowId: 'secret-row' }, contextInfo: { stanzaId: 'l1' },
    },
  }), { kind: 'text', text: 'Size M\nBlue', context: { stanzaId: 'l1' } });
  assert.deepEqual(body({
    interactiveResponseMessage: {
      body: { text: 'Confirm' },
      nativeFlowResponseMessage: { name: 'quick_reply', paramsJson: '{"id":"secret","display_text":"payload"}' },
      contextInfo: { stanzaId: 'i1' },
    },
  }), { kind: 'text', text: 'Confirm', context: { stanzaId: 'i1' } });

  assert.deepEqual(body({ buttonsResponseMessage: { selectedButtonId: 'secret-button-id' } }), { kind: 'text', text: '' });
  assert.deepEqual(body({ listResponseMessage: { singleSelectReply: { selectedRowId: 'secret-row-id' } } }), { kind: 'text', text: '' });
  assert.deepEqual(body({ interactiveResponseMessage: { nativeFlowResponseMessage: { paramsJson: '{"title":"secret"}' } } }), { kind: 'text', text: '' });
});

test('all poll variants and snapshots keep the poll name as actual text', () => {
  for (const key of ['pollCreationMessage', 'pollCreationMessageV2', 'pollCreationMessageV3', 'pollCreationMessageV5', 'pollCreationMessageV6']) {
    assert.deepEqual(body({
      [key]: { name: 'Lunch?', options: [{ optionName: 'A' }], contextInfo: { stanzaId: 'p' } },
    } as WAMessageContent), { kind: 'poll', text: 'Lunch?', context: { stanzaId: 'p' } });
  }
  assert.deepEqual(body({
    pollCreationMessageV4: { message: { pollCreationMessage: { name: 'Wrapped poll' } } },
  }), { kind: 'poll', text: 'Wrapped poll' });
  assert.deepEqual(body({
    pollResultSnapshotMessage: { name: 'Results', pollVotes: [{ optionName: 'A', optionVoteCount: 2 }] },
  }), { kind: 'poll', text: 'Results' });
  assert.deepEqual(body({ pollResultSnapshotMessageV3: { name: 'Results 3' } }), { kind: 'poll', text: 'Results 3' });
  assert.deepEqual(body({ pollCreationMessage: { name: '', options: [{ optionName: 'A' }] } }), { kind: 'poll', text: '' });
  assert.equal(body({ pollUpdateMessage: { pollCreationMessageKey: { id: 'p' } } }), undefined);
  assert.equal(body({ pollAddOptionMessage: { addOption: { optionName: 'B' } } }), undefined);
});

test('quotes prefer actual text and fall back to kind labels', () => {
  const withQuote = (quotedMessage: WAMessageContent) => ({
    key: { remoteJid: PN, id: 'M', fromMe: false },
    message: { extendedTextMessage: { text: 'Reply', contextInfo: { stanzaId: 'Q', quotedMessage } } },
    messageTimestamp: 1,
  }) as unknown as WAMessage;
  const id = (jid: string) => jid;
  assert.equal(message(withQuote({ conversation: 'Original' }), PN, id, undefined)?.quote?.text, 'Original');
  assert.equal(message(withQuote({ imageMessage: {} }), PN, id, undefined)?.quote?.text, 'Photo');
  assert.equal(message(withQuote({ pollCreationMessage: { name: '' } }), PN, id, undefined)?.quote?.text, 'Poll');
  assert.equal(label('voice'), 'Voice message');
  assert.equal(label('unsupported'), 'Open WhatsApp on your phone to see this message');

  const templated = message({
    key: { remoteJid: PN, id: 'T', fromMe: false },
    message: {
      templateMessage: {
        contextInfo: { stanzaId: 'Q0', quotedMessage: { conversation: 'Earlier' } },
        hydratedTemplate: { hydratedContentText: 'Order ready' },
      },
    },
    messageTimestamp: 1,
  } as unknown as WAMessage, PN, id, undefined);
  assert.deepEqual([templated?.kind, templated?.text, templated?.quote], ['text', 'Order ready', { id: 'Q0', text: 'Earlier' }]);
});

const DAK_SCHEMA = `
CREATE TABLE chats (
  id TEXT PRIMARY KEY, name TEXT, ts INTEGER NOT NULL DEFAULT 0, unread INTEGER NOT NULL DEFAULT 0,
  pinned INTEGER NOT NULL DEFAULT 0, muted_until INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0,
  draft TEXT NOT NULL DEFAULT ''
) WITHOUT ROWID;
CREATE TABLE contacts (id TEXT PRIMARY KEY, name TEXT, notify TEXT) WITHOUT ROWID;
CREATE TABLE messages (
  n INTEGER PRIMARY KEY, chat TEXT NOT NULL, id TEXT NOT NULL, sender TEXT, from_me INTEGER NOT NULL, ts INTEGER NOT NULL,
  kind TEXT NOT NULL, text TEXT NOT NULL, status INTEGER NOT NULL, quote_id TEXT, quote_sender TEXT, quote_text TEXT,
  mime TEXT, file_name TEXT, size INTEGER, width INTEGER, height INTEGER, seconds INTEGER,
  path TEXT, edited INTEGER NOT NULL DEFAULT 0, UNIQUE (chat, id)
);
CREATE INDEX messages_time ON messages (chat, ts, n);
CREATE TABLE reactions (chat TEXT NOT NULL, id TEXT NOT NULL, sender TEXT NOT NULL, emoji TEXT NOT NULL, PRIMARY KEY (chat, id, sender)) WITHOUT ROWID;
CREATE TABLE receipts (chat TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (chat, id)) WITHOUT ROWID;
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
PRAGMA user_version = 1;
`;

const BRIDGE_SCHEMA = `
CREATE TABLE raw (chat TEXT NOT NULL, id TEXT NOT NULL, ts INTEGER NOT NULL, body BLOB NOT NULL, PRIMARY KEY (chat, id)) WITHOUT ROWID;
CREATE INDEX raw_id ON raw (id);
CREATE INDEX raw_ts ON raw (chat, ts);
`;

interface Profile {
  dir: string;
  dakPath: string;
  bridgePath: string;
  addMessage(chat: string, id: string, extra?: { kind?: string; text?: string; edited?: number; status?: number }): void;
  addRaw(chat: string, id: string, content: WAMessageContent): void;
  addRawBytes(chat: string, id: string, bytes: Uint8Array): void;
  addChat(id: string, unread: number): void;
  addReceipt(chat: string, id: string): void;
  close(): void;
}

function makeProfile(t: TestContext): Profile {
  const dir = mkdtempSync(join(tmpdir(), 'dak-recover-test-'));
  const dakPath = join(dir, 'dak.db');
  const bridgePath = join(dir, 'bridge.db');
  const dak = new DatabaseSync(dakPath);
  dak.exec(DAK_SCHEMA);
  const bridge = new DatabaseSync(bridgePath);
  bridge.exec(BRIDGE_SCHEMA);
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    dak.close();
    bridge.close();
  };
  t.after(() => {
    close();
    rmSync(dir, { recursive: true, force: true });
  });
  return {
    dir, dakPath, bridgePath, close,
    addMessage(chat, id, extra = {}) {
      dak.prepare(
        'INSERT INTO messages (chat, id, sender, from_me, ts, kind, text, status, edited) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)',
      ).run(chat, id, null, 0, 1700000000, extra.kind ?? 'unsupported', extra.text ?? '', extra.status ?? 3, extra.edited ?? 0);
    },
    addRaw(chat, id, content) {
      const encoded = proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject({
        key: { remoteJid: chat, id, fromMe: false },
        message: content,
        messageTimestamp: 1700000000,
      })).finish();
      this.addRawBytes(chat, id, encoded);
    },
    addRawBytes(chat, id, bytes) {
      bridge.prepare('INSERT INTO raw (chat, id, ts, body) VALUES (?, ?, ?, ?)').run(chat, id, 1700000000, bytes);
    },
    addChat(id, unread) {
      dak.prepare('INSERT INTO chats (id, name, ts, unread, draft) VALUES (?, ?, ?, ?, ?)').run(id, 'Synthetic', 1700000000, unread, 'draft');
    },
    addReceipt(chat, id) {
      dak.prepare('INSERT INTO receipts (chat, id) VALUES (?, ?)').run(chat, id);
    },
  };
}

function query<T>(path: string, sql: string, ...params: Array<string | number | null>): T[] {
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    const rows = db.prepare(sql).all(...params) as Array<Record<string, unknown>>;
    return rows.map(row => ({ ...row })) as T[];
  } finally {
    db.close();
  }
}

function sha(path: string): string {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}

function runCli(args: string[]) {
  return spawnSync(process.execPath, ['--experimental-strip-types', TOOL, ...args], {
    encoding: 'utf8',
    timeout: 30000,
  });
}

interface Row {
  chat: string;
  id: string;
  kind: string;
  text: string;
  edited: number;
  status: number;
}

function getRow(path: string, chat: string, id: string): Row {
  return query<Row>(
    path,
    'SELECT chat, id, kind, text, edited, status FROM messages WHERE chat = ? AND id = ?',
    chat, id,
  )[0]!;
}

test('recovery dry-run default is read-only and leaks no personal data', (t) => {
  const p = makeProfile(t);
  p.addChat(PN, 4);
  p.addReceipt(PN, 'SECRET-TEMPLATE-ID');
  p.addMessage(PN, 'SECRET-TEMPLATE-ID');
  p.addMessage(PN, 'DELETED-ID', { kind: 'deleted' });
  p.addRaw(PN, 'SECRET-TEMPLATE-ID', {
    templateMessage: { hydratedTemplate: { hydratedContentText: 'SECRET-BODY-TEXT', hydratedFooterText: 'SECRET-FOOTER' } },
  });
  p.addRaw(PN, 'DELETED-ID', { conversation: 'SHOULD-NOT-RESURRECT' });
  p.close();

  const dakBefore = sha(p.dakPath);
  const bridgeBefore = sha(p.bridgePath);
  const filesBefore = readdirSync(p.dir).sort();
  const run = runCli([p.dir]);
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /dry run/);
  assert.doesNotMatch(run.stdout + run.stderr, /919800000001|SECRET-TEMPLATE-ID|SECRET-BODY-TEXT|SECRET-FOOTER|DELETED-ID|SHOULD-NOT-RESURRECT/);
  assert.deepEqual(readdirSync(p.dir).sort(), filesBefore);
  assert.equal(sha(p.dakPath), dakBefore);
  assert.equal(sha(p.bridgePath), bridgeBefore);
  assert.deepEqual(getRow(p.dakPath, PN, 'SECRET-TEMPLATE-ID'), {
    chat: PN, id: 'SECRET-TEMPLATE-ID', kind: 'unsupported', text: '', edited: 0, status: 3,
  });
  assert.equal(query<{ unread: number }>(p.dakPath, 'SELECT unread FROM chats WHERE id = ?', PN)[0]!.unread, 4);
  assert.equal(query<{ n: number }>(p.dakPath, 'SELECT count(*) AS n FROM receipts')[0]!.n, 1);
});

test('recovery apply uses a verified backup and updates only eligible matching rows', async (t) => {
  const p = makeProfile(t);
  p.addChat(PN, 4);
  p.addChat(OTHER, 2);
  p.addReceipt(PN, 'TPL-1');

  p.addMessage(PN, 'TPL-1');
  p.addRaw(PN, 'TPL-1', {
    templateMessage: { hydratedTemplate: { hydratedContentText: 'ORDER-SECRET-42', hydratedFooterText: 'Shop' } },
  });
  p.addMessage(PN, 'POLL-1');
  p.addRaw(PN, 'POLL-1', { pollCreationMessageV5: { name: 'POLL-SECRET-7', options: [{ optionName: 'A' }] } });
  p.addMessage(PN, 'IMG-1');
  p.addRaw(PN, 'IMG-1', { imageMessage: { mimetype: 'image/jpeg', fileLength: 10 } });
  p.addMessage(PN, 'CMT-1');
  p.addRaw(PN, 'CMT-1', { commentMessage: { message: { conversation: 'COMMENT-SECRET-9' } } });
  p.addMessage(PN, 'RSP-1');
  p.addRaw(PN, 'RSP-1', {
    interactiveResponseMessage: {
      body: { text: 'RESPONSE-SECRET-3' },
      nativeFlowResponseMessage: { name: 'quick_reply', paramsJson: '{"id":"HIDDEN-PARAM"}' },
    },
  });
  p.addMessage(PN, 'UNSUP-1');
  p.addRaw(PN, 'UNSUP-1', { orderMessage: { orderId: 'ORDER-ID' } });
  p.addMessage(PN, 'MISSING-1');
  p.addMessage(OTHER, 'SHARED-1');
  p.addRaw(PN, 'SHARED-1', { conversation: 'WRONG-CHAT-SECRET' });
  p.addMessage(PN, 'NOBODY-1');
  p.addRawBytes(PN, 'NOBODY-1', proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject({
    key: { remoteJid: PN, id: 'NOBODY-1', fromMe: false },
  })).finish());
  p.addMessage(PN, 'KEEP-1', { kind: 'unsupported', text: 'KEEP-SECRET' });
  p.addRaw(PN, 'KEEP-1', { conversation: 'SHOULD-NOT-REPLACE' });
  p.addMessage(PN, 'EDITED-1', { edited: 1 });
  p.addRaw(PN, 'EDITED-1', { conversation: 'SHOULD-NOT-EDIT' });
  p.addMessage(PN, 'TEXT-1', { kind: 'text', text: '' });
  p.addRaw(PN, 'TEXT-1', { conversation: 'SHOULD-NOT-FILL' });
  p.addMessage(PN, 'DEL-1', { kind: 'deleted', text: '' });
  p.addRaw(PN, 'DEL-1', { conversation: 'SHOULD-NOT-RESURRECT' });
  p.addMessage(PN, 'REACT-1');
  p.addRaw(PN, 'REACT-1', { reactionMessage: { text: 'x' } });

  p.close();
  const bridgeBefore = sha(p.bridgePath);
  const chatsBefore = query<Row>(p.dakPath, 'SELECT * FROM chats ORDER BY id');
  const receiptsBefore = query<Row>(p.dakPath, 'SELECT * FROM receipts ORDER BY chat, id');
  const deletedBefore = query<Row>(p.dakPath, 'SELECT * FROM messages WHERE kind = ? ORDER BY chat, id', 'deleted');
  const logs: string[] = [];
  const report = await recover({ profile: p.dir, apply: true, log: line => logs.push(line) });

  assert.deepEqual(report, {
    candidates: 10,
    matched: 8,
    recoverable: 5,
    updated: 5,
    missingRaw: 2,
    unreadableRaw: 1,
    unchanged: 2,
    backupVerified: true,
    backupPath: report.backupPath,
  });
  assert.ok(report.backupPath && existsSync(report.backupPath));
  assert.equal(sha(p.bridgePath), bridgeBefore);
  assert.equal(getRow(report.backupPath!, PN, 'TPL-1').kind, 'unsupported');
  assert.equal(getRow(report.backupPath!, PN, 'TPL-1').text, '');
  assert.deepEqual(query(report.backupPath!, 'PRAGMA integrity_check'), [{ integrity_check: 'ok' }]);

  assert.deepEqual(getRow(p.dakPath, PN, 'TPL-1'), { chat: PN, id: 'TPL-1', kind: 'text', text: 'ORDER-SECRET-42\nShop', edited: 0, status: 3 });
  assert.deepEqual(getRow(p.dakPath, PN, 'POLL-1'), { chat: PN, id: 'POLL-1', kind: 'poll', text: 'POLL-SECRET-7', edited: 0, status: 3 });
  assert.deepEqual(getRow(p.dakPath, PN, 'IMG-1'), { chat: PN, id: 'IMG-1', kind: 'image', text: '', edited: 0, status: 3 });
  assert.deepEqual(getRow(p.dakPath, PN, 'CMT-1'), { chat: PN, id: 'CMT-1', kind: 'text', text: 'COMMENT-SECRET-9', edited: 0, status: 3 });
  assert.deepEqual(getRow(p.dakPath, PN, 'RSP-1'), { chat: PN, id: 'RSP-1', kind: 'text', text: 'RESPONSE-SECRET-3', edited: 0, status: 3 });

  for (const [chat, id, kind, text, edited] of [
    [PN, 'UNSUP-1', 'unsupported', '', 0],
    [PN, 'MISSING-1', 'unsupported', '', 0],
    [OTHER, 'SHARED-1', 'unsupported', '', 0],
    [PN, 'NOBODY-1', 'unsupported', '', 0],
    [PN, 'KEEP-1', 'unsupported', 'KEEP-SECRET', 0],
    [PN, 'EDITED-1', 'unsupported', '', 1],
    [PN, 'TEXT-1', 'text', '', 0],
    [PN, 'DEL-1', 'deleted', '', 0],
    [PN, 'REACT-1', 'unsupported', '', 0],
  ] as const) {
    const row = getRow(p.dakPath, chat, id);
    assert.deepEqual([row.kind, row.text, row.edited], [kind, text, edited], id);
  }
  assert.deepEqual(query(p.dakPath, 'SELECT * FROM chats ORDER BY id'), chatsBefore);
  assert.deepEqual(query(p.dakPath, 'SELECT * FROM receipts ORDER BY chat, id'), receiptsBefore);
  assert.deepEqual(query(p.dakPath, 'SELECT * FROM messages WHERE kind = ? ORDER BY chat, id', 'deleted'), deletedBefore);

  const output = logs.join('\n');
  assert.match(output, /applied: 5 recovered; verified backup created/);
  assert.doesNotMatch(output, /919800000001|919800000002|TPL-1|POLL-1|IMG-1|CMT-1|RSP-1|ORDER-SECRET|POLL-SECRET|COMMENT-SECRET|RESPONSE-SECRET|HIDDEN-PARAM|WRONG-CHAT|KEEP-SECRET|dak\.db\.backup/);
});

test('recovery apply refuses an unverified existing backup without touching dak.db', async (t) => {
  const p = makeProfile(t);
  p.addChat(PN, 3);
  p.addMessage(PN, 'A');
  p.addRaw(PN, 'A', { templateMessage: { hydratedTemplate: { hydratedContentText: 'SECRET-A' } } });
  p.close();

  const badBackup = join(p.dir, 'bad-backup.db');
  writeFileSync(badBackup, 'this is not a sqlite database');
  const dakBefore = sha(p.dakPath);
  const logs: string[] = [];
  await assert.rejects(
    recover({ profile: p.dir, apply: true, backup: badBackup, log: line => logs.push(line) }),
    /backup verification failed/,
  );
  assert.equal(sha(p.dakPath), dakBefore);
  assert.equal(getRow(p.dakPath, PN, 'A').kind, 'unsupported');
  assert.equal(query<{ unread: number }>(p.dakPath, 'SELECT unread FROM chats WHERE id = ?', PN)[0]!.unread, 3);
  assert.deepEqual(logs, []);
});

test('recovery apply rolls back the whole transaction if one update fails', async (t) => {
  const p = makeProfile(t);
  p.addChat(PN, 2);
  p.addReceipt(PN, 'A');
  p.addMessage(PN, 'A');
  p.addRaw(PN, 'A', { templateMessage: { hydratedTemplate: { hydratedContentText: 'SECRET-A' } } });
  p.addMessage(PN, 'B');
  p.addRaw(PN, 'B', { templateMessage: { hydratedTemplate: { hydratedContentText: 'SECRET-B' } } });
  p.close();

  const db = new DatabaseSync(p.dakPath);
  db.exec("CREATE TRIGGER block_b BEFORE UPDATE ON messages WHEN OLD.id = 'B' BEGIN SELECT RAISE(ABORT, 'blocked'); END;");
  db.close();

  const backup = join(p.dir, 'rollback-backup.db');
  const logs: string[] = [];
  await assert.rejects(
    recover({ profile: p.dir, apply: true, backup, log: line => logs.push(line) }),
    /could not update dak\.db/,
  );
  assert.ok(existsSync(backup));
  assert.deepEqual(getRow(p.dakPath, PN, 'A'), { chat: PN, id: 'A', kind: 'unsupported', text: '', edited: 0, status: 3 });
  assert.deepEqual(getRow(p.dakPath, PN, 'B'), { chat: PN, id: 'B', kind: 'unsupported', text: '', edited: 0, status: 3 });
  assert.deepEqual(getRow(backup, PN, 'A'), { chat: PN, id: 'A', kind: 'unsupported', text: '', edited: 0, status: 3 });
  assert.equal(query<{ unread: number }>(p.dakPath, 'SELECT unread FROM chats WHERE id = ?', PN)[0]!.unread, 2);
  assert.equal(query<{ n: number }>(p.dakPath, 'SELECT count(*) AS n FROM receipts')[0]!.n, 1);
  assert.deepEqual(logs, []);
});

test('recovery CLI applies with an explicit backup and accepts an existing verified copy', (t) => {
  const p = makeProfile(t);
  p.addMessage(PN, 'CLI-1');
  p.addRaw(PN, 'CLI-1', { commentMessage: { message: { conversation: 'CLI-SECRET-BODY' } } });
  p.close();

  const backup = join(p.dir, 'explicit-backup.db');
  const run = runCli([p.dir, '--apply', '--backup', backup]);
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /applied: 1 recovered; verified backup created/);
  assert.doesNotMatch(run.stdout + run.stderr, /919800000001|CLI-1|CLI-SECRET-BODY|explicit-backup|dak\.db/);
  assert.ok(existsSync(backup));
  assert.deepEqual(getRow(p.dakPath, PN, 'CLI-1'), { chat: PN, id: 'CLI-1', kind: 'text', text: 'CLI-SECRET-BODY', edited: 0, status: 3 });
  assert.equal(getRow(backup, PN, 'CLI-1').kind, 'unsupported');
  const backupBefore = sha(backup);

  // A fresh row can use the existing verified copy without replacing it.
  const p2 = makeProfile(t);
  p2.addMessage(PN, 'CLI-2');
  p2.addRaw(PN, 'CLI-2', { conversation: 'CLI-SECOND-BODY' });
  p2.close();
  const copy = join(p2.dir, 'existing-copy.db');
  copyFileSync(p2.dakPath, copy);
  const copyBefore = sha(copy);
  const run2 = runCli([`--profile=${p2.dir}`, '--apply', `--backup=${copy}`]);
  assert.equal(run2.status, 0, run2.stderr);
  assert.match(run2.stdout, /applied: 1 recovered/);
  assert.equal(sha(copy), copyBefore);
  assert.equal(getRow(p2.dakPath, PN, 'CLI-2').text, 'CLI-SECOND-BODY');
  assert.equal(sha(backup), backupBefore);
});

test('recovery CLI requires an explicit profile path', (t) => {
  const missing = runCli([]);
  assert.notEqual(missing.status, 0);
  assert.match(missing.stderr, /profile path is required/);
  const nonexistent = runCli([join(tmpdir(), 'dak-definitely-does-not-exist-profile')]);
  assert.notEqual(nonexistent.status, 0);
  assert.match(nonexistent.stderr, /profile directory does not exist/);
  const help = runCli(['--help']);
  assert.equal(help.status, 0);
  assert.match(help.stdout, /Usage:/);
});

test('a quote names the people its text mentions, even without the quoted message\'s own list', () => {
  const id = (jid: string) => jid === '271790000000001@lid' ? '15550000001@s.whatsapp.net' : jid;
  const quoting = (quotedMessage: object) => message({
    key: { remoteJid: '1@g.us', id: 'REPLY', participant: '15550000002@s.whatsapp.net' }, messageTimestamp: 1,
    message: { extendedTextMessage: { text: 'Done', contextInfo: { stanzaId: 'ASK', participant: '15550000003@s.whatsapp.net', quotedMessage } } },
  } as never, '1@g.us', id, undefined)?.quote;
  const text = '@271790000000001 and @271790000000009 can you share it?';
  const named = [{ id: '15550000001@s.whatsapp.net', user: '271790000000001' }];
  assert.deepEqual(quoting({ conversation: text })?.mentions, named);
  assert.deepEqual(quoting({ extendedTextMessage: { text, contextInfo: { mentionedJid: ['271790000000001@lid'] } } })?.mentions, named);
  assert.equal(quoting({ conversation: 'nobody' })?.mentions, undefined);
});
