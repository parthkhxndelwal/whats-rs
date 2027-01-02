import type { AnyMessageContent, WAMessageContent, WASocket } from 'baileys';
import { jidNormalizedUser } from 'baileys';
import type { SaveContact } from './protocol.ts';

const pn = /^\d{7,15}@s\.whatsapp\.net$/;
const person = /^(?:\d{7,15}@s\.whatsapp\.net|\d+@lid)$/;

export async function checkNumber(sock: Pick<WASocket, 'onWhatsApp'>, phone: string): Promise<string | null> {
  if (typeof phone !== 'string' || !/^[1-9]\d{6,14}$/.test(phone)) throw new Error('invalid international phone number');
  const results = await sock.onWhatsApp(`${phone}@s.whatsapp.net`);
  if (!results) throw new Error('number lookup did not return a result');
  const match = results.find(row => row.exists);
  if (!match) return null;
  const jid = jidNormalizedUser(match.jid);
  if (!pn.test(jid)) throw new Error('number lookup did not return a phone JID');
  return jid;
}

export async function savePerson(sock: Pick<WASocket, 'addOrEditContact'>, id: string, input: SaveContact) {
  const name = typeof input.name === 'string' ? input.name.trim() : '';
  const firstName = typeof input.firstName === 'string' ? input.firstName.trim() : '';
  if (typeof id !== 'string' || !person.test(id) || !name || typeof input.toPhone !== 'boolean' ||
    (input.firstName !== undefined && typeof input.firstName !== 'string')) throw new Error('invalid contact');
  await sock.addOrEditContact(id, {
    fullName: name, firstName,
    ...(pn.test(id) ? { pnJid: id } : { lidJid: id }),
    saveOnPrimaryAddressbook: input.toPhone,
  });
  return { name, firstName: firstName || null };
}

/** The cards a message shares, one after another; `content` is normalized.
 * In a list, a nameless card takes the name sent beside it, and broken cards
 * and those past 1 MB in total are left out. */
export function sharedCards(content: WAMessageContent | undefined): string | undefined {
  if (content?.contactMessage) return content.contactMessage.vcard || undefined;
  let cards = '';
  for (const contact of content?.contactsArrayMessage?.contacts ?? []) {
    let card = contact.vcard?.trim() ?? '';
    const name = contact.displayName?.trim().replace(/\s+/g, ' ').replace(/[\\,;]/g, '\\$&');
    if (name && !/^(?:[^\s.:;]+\.)?FN(?:;.*)?:.*\S/im.test(card)) card = card.replace(/END:VCARD$/i, end => `FN:${name}\n${end}`);
    if (!/^BEGIN:VCARD\r?\n[^]*\nEND:VCARD$/i.test(card) || cards.length + card.length > 1_000_000) continue;
    cards += (cards && '\n') + card;
  }
  return cards || undefined;
}

export function contactContent(name: string, vcard: string): AnyMessageContent {
  if (typeof name !== 'string' || !name.trim() || typeof vcard !== 'string' ||
      !vcard.startsWith('BEGIN:VCARD\n') || !vcard.endsWith('\nEND:VCARD')) {
    throw new Error('invalid contact card');
  }
  // Baileys converts a single card from contacts[0], without the outer name.
  return { contacts: { displayName: name, contacts: [{ displayName: name, vcard }] } };
}
