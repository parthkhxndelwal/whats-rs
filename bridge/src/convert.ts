/** Pure conversions from Baileys shapes to the contract in protocol.ts. */
import { proto, WAMessageStubType, isJidGroup, jidNormalizedUser, normalizeMessageContent, getContentType, getEphemeralExpiration } from 'baileys';
import type { WAMessage, WAMessageContent } from 'baileys';
import { hdChild } from './hd.ts';
import { isMotionPhoto, motionChild } from './motion.ts';
import type { Kind, Link, Media, Mention, Message, MessageEphemeral, Poll, Quote, Status } from './protocol.ts';
import { EVERYONE_MENTION_ID } from './protocol.ts';
import { interactiveButtons } from './interactive.ts';
import { inviteExpiration, privateGroupInvite } from './groups.ts';

type Num = number | { toNumber(): number } | null | undefined;
export const num = (v: Num): number => (v == null ? 0 : typeof v === 'number' ? v : v.toNumber());

/** Mute times arrive in milliseconds, everything else in seconds. -1 is "always". */
export const muteSeconds = (v: Num): number => {
  const n = num(v);
  return n < 0 ? Number.MAX_SAFE_INTEGER : n > 1e11 ? Math.floor(n / 1000) : n;
};

/** Chat pin times arrive in seconds from history and in milliseconds from live updates. */
export const pinMillis = (v: Num): number => {
  const n = num(v);
  return n > 1e11 ? n : n * 1000;
};

/** Baileys: 0 error, 1 pending, 2 server ack, 3 delivered, 4 read, 5 played. */
export const status = (s: number | null | undefined, fallback: Status = 2): Status =>
  s == null ? fallback : (Math.min(4, Math.max(0, s)) as Status);

interface MediaFields {
  mimetype?: string | null;
  fileLength?: Num;
  fileName?: string | null;
  width?: number | null;
  height?: number | null;
  seconds?: number | null;
  caption?: string | null;
  waveform?: Uint8Array | null;
  contextInfo?: proto.IContextInfo | null;
}

const media = (m: MediaFields): Media => {
  const out: Media = {};
  if (m.mimetype) out.mime = m.mimetype;
  if (m.fileName) out.name = m.fileName;
  if (m.fileLength) out.size = num(m.fileLength);
  if (m.width) out.width = m.width;
  if (m.height) out.height = m.height;
  if (m.seconds) out.seconds = m.seconds;
  if (m.waveform?.length) out.waveform = Buffer.from(m.waveform).toString('base64');
  return out;
};

type Context = proto.IContextInfo | null | undefined;

export interface Body { kind: Kind; text: string; media?: Media; context?: Context; groupInvite?: Message['groupInvite'] }

/** Actual visible text, kept separate from fallback labels and action payloads. */
const textOf = (...parts: Array<string | null | undefined>): string =>
  parts.filter((s): s is string => typeof s === 'string' && s.trim() !== '').join('\n');

const withContext = (b: Body, context: Context): Body => (context ? { ...b, context } : b);

const mediaBody = (kind: Kind, m: MediaFields, fallback?: Context): Body => {
  const context = m.contextInfo ?? fallback;
  const text = kind === 'audio' || kind === 'voice' || kind === 'sticker' ? '' : (m.caption ?? '');
  const b: Body = { kind, text, media: media(m) };
  return withContext(b, context);
};

const locationBody = (
  place: { degreesLatitude?: number | null; degreesLongitude?: number | null; contextInfo?: Context },
  fallback?: Context,
): Body => {
  const b: Body = { kind: 'location', text: `${place.degreesLatitude ?? 0}, ${place.degreesLongitude ?? 0}` };
  return withContext(b, place.contextInfo ?? fallback);
};

/** Labels used when a quote has no actual text to show. */
const LABEL: Partial<Record<Kind, string>> = {
  image: 'Photo', video: 'Video', gif: 'GIF', audio: 'Audio', voice: 'Voice message', document: 'Document',
  sticker: 'Sticker', stickerPack: 'Sticker pack', location: 'Location', contact: 'Contact', poll: 'Poll',
  deleted: 'This message was deleted', viewOnce: 'View once message', album: 'Album', unsupported: 'Open WhatsApp on your phone to see this message',
};

export const label = (kind: Kind): string => LABEL[kind] ?? 'Message';

function interactiveText(msg: proto.Message.IInteractiveMessage, depth: number): string {
  const own = textOf(msg.header?.title, msg.header?.subtitle, msg.body?.text, msg.footer?.text, msg.bloksWidget?.fallback);
  if (depth >= 8) return own;
  const cards: string[] = [];
  for (const card of msg.carouselMessage?.cards ?? []) {
    if (!card) continue;
    const text = interactiveText(card, depth + 1);
    if (text.trim()) cards.push(text);
  }
  return [own, ...cards].filter(s => s.trim() !== '').join('\n');
}

function interactiveMedia(msg: proto.Message.IInteractiveMessage, fallback: Context, depth: number): Body | undefined {
  const h = msg.header;
  const context = msg.contextInfo ?? fallback;
  if (h?.imageMessage) return mediaBody('image', h.imageMessage, context);
  if (h?.videoMessage) return mediaBody('video', h.videoMessage, context);
  if (h?.documentMessage) return mediaBody('document', h.documentMessage, context);
  if (h?.locationMessage) return locationBody(h.locationMessage, context);
  if (depth >= 8) return undefined;
  for (const card of msg.carouselMessage?.cards ?? []) {
    if (!card) continue;
    const b = interactiveMedia(card, context, depth + 1);
    if (b) return b;
  }
  return undefined;
}

function hsmText(hsm: proto.Message.IHighlyStructuredMessage | null | undefined, depth: number): string {
  if (!hsm?.hydratedHsm || depth >= 8) return '';
  return templateText(hsm.hydratedHsm, depth + 1);
}

function templateText(template: proto.Message.ITemplateMessage, depth: number): string {
  if (depth >= 8) return '';
  for (const hydrated of [template.hydratedTemplate, template.hydratedFourRowTemplate]) {
    if (!hydrated) continue;
    const text = textOf(hydrated.hydratedTitleText, hydrated.hydratedContentText, hydrated.hydratedFooterText);
    if (text) return text;
  }
  if (template.interactiveMessageTemplate) {
    const text = interactiveText(template.interactiveMessageTemplate, depth);
    if (text) return text;
  }
  const four = template.fourRowTemplate;
  if (four) {
    const content = hsmText(four.content, depth) || hsmText(four.highlyStructuredMessage, depth);
    const footer = hsmText(four.footer, depth);
    const text = textOf(content, footer);
    if (text) return text;
  }
  return '';
}

function templateMedia(template: proto.Message.ITemplateMessage, depth: number): Body | undefined {
  if (depth >= 8) return undefined;
  const context = template.contextInfo ?? template.interactiveMessageTemplate?.contextInfo;
  for (const hydrated of [template.hydratedTemplate, template.hydratedFourRowTemplate]) {
    if (!hydrated) continue;
    if (hydrated.imageMessage) return mediaBody('image', hydrated.imageMessage, context);
    if (hydrated.videoMessage) return mediaBody('video', hydrated.videoMessage, context);
    if (hydrated.documentMessage) return mediaBody('document', hydrated.documentMessage, context);
    if (hydrated.locationMessage) return locationBody(hydrated.locationMessage, context);
  }
  if (template.interactiveMessageTemplate) {
    const b = interactiveMedia(template.interactiveMessageTemplate, context, depth);
    if (b) return b;
  }
  const four = template.fourRowTemplate;
  if (four) {
    if (four.imageMessage) return mediaBody('image', four.imageMessage, context);
    if (four.videoMessage) return mediaBody('video', four.videoMessage, context);
    if (four.documentMessage) return mediaBody('document', four.documentMessage, context);
    if (four.locationMessage) return locationBody(four.locationMessage, context);
  }
  return undefined;
}

function pollBody(poll: { name?: string | null; contextInfo?: Context }): Body {
  return withContext({ kind: 'poll', text: poll.name ?? '' }, poll.contextInfo);
}

function pollCreation(m: WAMessageContent) {
  return m.pollCreationMessage ?? m.pollCreationMessageV2 ?? m.pollCreationMessageV3
    ?? m.pollCreationMessageV5 ?? m.pollCreationMessageV6;
}

/** Only named, uniquely identifiable text options can be selected by the desktop. */
export function textPoll(content: WAMessageContent | null | undefined): Poll | undefined {
  if (viewOnce(content)) return undefined;
  let m = normalizeMessageContent(content);
  for (let depth = 0; m && depth < 8; depth++) {
    const poll = pollCreation(m);
    if (!poll) {
      m = normalizeMessageContent(m.pollCreationMessageV4?.message);
      continue;
    }
    const options = (poll.options ?? []).map(option => option.optionName ?? '');
    if (!poll.name || options.length < 2 || options.some(option => !option.trim())
      || new Set(options).size !== options.length
      || poll.pollContentType === proto.Message.PollContentType.IMAGE
      || poll.options?.some(option => option.optionHash)) return undefined;
    const count = poll.selectableOptionsCount ?? 0;
    return { question: poll.name, options, selectableCount: count > 0 ? Math.min(count, options.length) : options.length };
  }
  return undefined;
}

function convert(content: WAMessageContent | null | undefined, depth: number): Body | undefined {
  if (depth >= 8) return { kind: 'unsupported', text: '' };
  const m = normalizeMessageContent(content);
  if (!m) return undefined;
  // Scheduled messages arrive encrypted before their reveal key; hide the
  // placeholder rather than showing the app an unsupported/phone-only row.
  if (m.conditionalRevealMessage) return undefined;
  if (typeof m.conversation === 'string') return { kind: 'text', text: m.conversation };
  if (m.extendedTextMessage) {
    return withContext({ kind: 'text', text: m.extendedTextMessage.text ?? '' }, m.extendedTextMessage.contextInfo);
  }
  if (m.imageMessage) return mediaBody('image', m.imageMessage);
  const video = m.videoMessage ?? m.ptvMessage;
  if (video) return mediaBody(video.gifPlayback ? 'gif' : 'video', video);
  if (m.audioMessage) return mediaBody(m.audioMessage.ptt ? 'voice' : 'audio', m.audioMessage);
  if (m.documentMessage) return mediaBody('document', m.documentMessage);
  if (m.stickerMessage) return mediaBody('sticker', m.stickerMessage);
  if (m.stickerPackMessage) {
    const pack = m.stickerPackMessage;
    return withContext({
      kind: 'stickerPack',
      text: pack.caption ?? '',
      media: {
        mime: 'application/zip',
        size: num(pack.fileLength),
        stickerPack: { name: pack.name ?? '', publisher: pack.publisher ?? '', count: pack.stickers?.length ?? 0 },
      },
    }, pack.contextInfo);
  }
  const place = m.locationMessage ?? m.liveLocationMessage;
  if (place) return locationBody(place);
  if (m.contactMessage) {
    return withContext({ kind: 'contact', text: m.contactMessage.displayName ?? '' }, m.contactMessage.contextInfo);
  }
  if (m.contactsArrayMessage) {
    return withContext({ kind: 'contact', text: m.contactsArrayMessage.displayName ?? '' }, m.contactsArrayMessage.contextInfo);
  }
  if (m.groupInviteMessage) {
    const invite = m.groupInviteMessage;
    return withContext({
      kind: 'groupInvite', text: invite.caption ?? '',
      groupInvite: { name: invite.groupName ?? undefined, expiresAt: inviteExpiration(invite), canJoin: false },
    }, invite.contextInfo);
  }

  if (m.templateMessage) {
    const template = m.templateMessage;
    const context = template.contextInfo ?? template.interactiveMessageTemplate?.contextInfo;
    const text = templateText(template, depth);
    if (text) return withContext({ kind: 'text', text }, context);
    const media = templateMedia(template, depth);
    if (media) return media;
    return { kind: 'unsupported', text: '' };
  }

  if (m.interactiveMessage) {
    const interactive = m.interactiveMessage;
    const text = interactiveText(interactive, depth);
    if (text) return withContext({ kind: 'text', text }, interactive.contextInfo);
    const media = interactiveMedia(interactive, interactive.contextInfo, depth);
    if (media) return media;
    return { kind: 'unsupported', text: '' };
  }

  if (m.commentMessage) {
    const inner = m.commentMessage.message;
    if (inner) {
      const b = convert(inner, depth + 1);
      if (b) return b;
    }
    return { kind: 'unsupported', text: '' };
  }

  // Replies to buttons, lists, templates and native flows are actual user text.
  // Selected ids and paramsJson are action payloads, not display text.
  if (m.buttonsResponseMessage) {
    const res = m.buttonsResponseMessage;
    return withContext({ kind: 'text', text: textOf(res.selectedDisplayText) }, res.contextInfo);
  }
  if (m.templateButtonReplyMessage) {
    const res = m.templateButtonReplyMessage;
    return withContext({ kind: 'text', text: textOf(res.selectedDisplayText) }, res.contextInfo);
  }
  if (m.listResponseMessage) {
    const res = m.listResponseMessage;
    return withContext({ kind: 'text', text: textOf(res.title, res.description) }, res.contextInfo);
  }
  if (m.interactiveResponseMessage) {
    const res = m.interactiveResponseMessage;
    return withContext({ kind: 'text', text: textOf(res.body?.text) }, res.contextInfo);
  }

  if (m.listMessage) {
    const list = m.listMessage;
    return withContext({ kind: 'text', text: textOf(list.title, list.description, list.footerText) }, list.contextInfo);
  }

  if (m.buttonsMessage) {
    const buttons = m.buttonsMessage;
    const context = buttons.contextInfo;
    const text = textOf(buttons.text, buttons.contentText, buttons.footerText);
    if (text) return withContext({ kind: 'text', text }, context);
    if (buttons.imageMessage) return mediaBody('image', buttons.imageMessage, context);
    if (buttons.videoMessage) return mediaBody('video', buttons.videoMessage, context);
    if (buttons.documentMessage) return mediaBody('document', buttons.documentMessage, context);
    if (buttons.locationMessage) return locationBody(buttons.locationMessage, context);
    return { kind: 'unsupported', text: '' };
  }

  const snapshot = m.pollResultSnapshotMessage ?? m.pollResultSnapshotMessageV3;
  if (snapshot) return pollBody(snapshot);
  const poll = pollCreation(m);
  if (poll) return pollBody(poll);
  const pollV4 = m.pollCreationMessageV4?.message;
  if (pollV4) {
    if (depth >= 8) return { kind: 'unsupported', text: '' };
    return convert(pollV4, depth + 1) ?? { kind: 'unsupported', text: '' };
  }

  if (m.albumMessage) return { kind: 'album', text: '' };
  if (m.lottieStickerMessage) return { kind: 'text', text: 'Animated sticker · Open WhatsApp on your phone to view' };

  if (m.pinInChatMessage) {
    const unpin = m.pinInChatMessage.type === proto.Message.PinInChatMessage.Type.UNPIN_FOR_ALL;
    return { kind: 'system', text: unpin ? 'unpinned a message.' : 'pinned a message.' };
  }

  if (m.protocolMessage || m.reactionMessage || m.encReactionMessage || m.pollUpdateMessage
    || m.keepInChatMessage || m.encCommentMessage || m.pollAddOptionMessage
    || m.secretEncryptedMessage) return undefined;
  const type = getContentType(m);
  if (!type || type === 'senderKeyDistributionMessage' || type === 'messageContextInfo') return undefined;
  return { kind: 'unsupported', text: '' };
}

/** True for an unrevealed scheduled-message placeholder, including nested wrappers. */
export function scheduledPlaceholder(content: WAMessageContent | null | undefined): boolean {
  for (let m = content, depth = 0; m && depth < 8; depth++) {
    if (m.conditionalRevealMessage) return true;
    m = (m.ephemeralMessage ?? m.viewOnceMessage ?? m.viewOnceMessageV2 ?? m.viewOnceMessageV2Extension
      ?? m.documentWithCaptionMessage ?? m.editedMessage ?? m.associatedChildMessage
      ?? m.groupStatusMessage ?? m.groupStatusMessageV2)?.message;
  }
  return false;
}

/** Undefined for messages that are not shown: reactions, edits, key exchange and the like. */
export function body(content: WAMessageContent | null | undefined): Body | undefined {
  if (scheduledPlaceholder(content)) return undefined;
  return viewOnce(content) ? { kind: 'viewOnce', text: '' } : convert(content, 0);
}

/** Meant to be opened once, on the phone. Linked devices only say that it came. */
export function viewOnce(content: WAMessageContent | null | undefined): boolean {
  for (let m = content, depth = 0; m && depth < 5; depth++) {
    if (m.viewOnceMessage || m.viewOnceMessageV2 || m.viewOnceMessageV2Extension) return true;
    if (m.imageMessage?.viewOnce || m.videoMessage?.viewOnce || m.audioMessage?.viewOnce) return true;
    m = (m.ephemeralMessage ?? m.deviceSentMessage ?? m.documentWithCaptionMessage)?.message;
  }
  return false;
}

/** The sticker's own nested sound. Do not unwrap an associated child or a
 * view-once payload: neither is a sound linked to this sticker. */
export function stickerSound(content: WAMessageContent | null | undefined) {
  for (let m = content, depth = 0; m && depth < 5; depth++) {
    if (viewOnce(m)) return undefined;
    const wrappers = [m.ephemeralMessage, m.deviceSentMessage, m.audioStickerMessage].filter(wrapper => !!wrapper);
    if (wrappers.length > 1 || m.associatedChildMessage || (m.stickerMessage && wrappers.length)) return undefined;
    if (m.stickerMessage) {
      const audio = m.stickerMessage.audioMessage;
      const mime = audio?.mimetype?.split(';')[0]?.trim().toLowerCase();
      const extension = mime === 'audio/ogg' ? '.ogg' : mime === 'audio/mp4' ? '.m4a' : undefined;
      if (audio && extension && !audio.viewOnce && !audio.contextInfo?.expiration
        && audio.mediaKey?.length && (audio.directPath || audio.url)
        && num(audio.seconds) <= 30 && num(audio.fileLength) <= 1_000_000) {
        return { audio, extension };
      }
      return undefined;
    }
    m = wrappers[0]?.message;
  }
  return undefined;
}

/** Inspect the original envelope: normalizing loses the disappearing wrapper. */
export function messageEphemeral(
  m: Pick<WAMessage, 'message' | 'messageTimestamp' | 'ephemeralDuration' | 'ephemeralStartTimestamp' | 'keepInChat'>,
  sentDuration?: number,
): MessageEphemeral | undefined {
  if (m.keepInChat?.keepType === proto.KeepType.KEEP_FOR_ALL) return { kind: 'kept' };
  const context = body(m.message)?.context;
  const explicit = Object.hasOwn(m, 'ephemeralDuration') ? m.ephemeralDuration : undefined;
  const contextDuration = context && Object.hasOwn(context, 'expiration') ? context.expiration : undefined;
  const duration = explicit || getEphemeralExpiration(m.message) || contextDuration || sentDuration;
  const start = num(m.ephemeralStartTimestamp) || num(m.messageTimestamp);
  if (duration && Number.isSafeInteger(duration) && duration > 0) {
    const expiresAt = start + duration;
    return Number.isSafeInteger(start) && start > 0 && Number.isSafeInteger(expiresAt)
      ? { kind: 'disappearing', expiresAt }
      : { kind: 'disappearing' };
  }
  for (let wrapped = m.message, depth = 0; wrapped && depth < 8; depth++) {
    if (wrapped.ephemeralMessage) return { kind: 'disappearing' };
    wrapped = (wrapped.deviceSentMessage ?? wrapped.documentWithCaptionMessage ?? wrapped.viewOnceMessage
      ?? wrapped.viewOnceMessageV2 ?? wrapped.viewOnceMessageV2Extension ?? wrapped.editedMessage
      ?? wrapped.associatedChildMessage ?? wrapped.groupStatusMessage ?? wrapped.groupStatusMessageV2)?.message;
  }
  if (duration || num(m.ephemeralStartTimestamp) || m.keepInChat) return { kind: 'disappearing' };
  // Protobuf scalar defaults are not evidence. A legacy/partial envelope
  // without an explicit timer value never confirms permanence.
  if (explicit === 0 || contextDuration === 0) return { kind: 'permanent' };
  return undefined;
}

/** Position within the source album, when supplied by the sender. */
export function albumIndex(content: WAMessageContent | null | undefined): number | undefined {
  for (const m of [content, normalizeMessageContent(content)]) {
    const link = m?.messageContextInfo?.messageAssociation;
    if (link?.associationType === proto.MessageAssociation.AssociationType.MEDIA_ALBUM
        && link.messageIndex != null && link.messageIndex >= 0) return link.messageIndex;
  }
  return undefined;
}

export function album(content: WAMessageContent | null | undefined): string | undefined {
  for (const m of [content, normalizeMessageContent(content)]) {
    const link = m?.messageContextInfo?.messageAssociation;
    if (link?.associationType === proto.MessageAssociation.AssociationType.MEDIA_ALBUM && link.parentMessageKey?.id) return link.parentMessageKey.id;
  }
  return undefined;
}

/** The small picture and the link card that travel inside a message. */
export function preview(content: WAMessageContent | null | undefined): { thumb?: string; link?: Link } {
  if (scheduledPlaceholder(content) || viewOnce(content)) return {};
  const m = normalizeMessageContent(content);
  const text = m?.extendedTextMessage;
  const bytes = m?.imageMessage?.jpegThumbnail ?? m?.videoMessage?.jpegThumbnail ?? text?.jpegThumbnail;
  const out: { thumb?: string; link?: Link } = {};
  if (bytes?.length && bytes.length < 60_000) out.thumb = Buffer.from(bytes).toString('base64');
  if (text?.matchedText && text.title?.trim()) {
    out.link = { url: text.matchedText, title: text.title.trim(), ...(text.description?.trim() ? { text: text.description.trim() } : {}) };
  }
  return out;
}

/** How often a message was passed on. The flag can come without a count. */
export const forwarded = (c: Context): number => Math.max(c?.forwardingScore ?? 0, c?.isForwarded ? 1 : 0);

export function hasEveryoneToken(text: string): boolean {
  // An address containing @all isn't a visible group mention. The token
  // alone never authorizes sending an everyone flag.
  return typeof text === 'string' && text.split(/\s+/u).some(word =>
    !/[/:=?#]|\.[\p{L}\p{N}]/u.test(word)
    && /(?<![0-9A-Za-z_@.+-])@all(?![\p{L}\p{N}_])/u.test(word));
}

/** Keep WhatsApp's visible @user placeholders alongside their canonical IDs. */
export function mentions(context: Context, id: (jid: string) => string, chat?: string, text = ''): Mention[] | undefined {
  const out: Mention[] = [];
  const seen = new Set<string>();
  for (const raw of context?.mentionedJid ?? []) {
    if (!raw) continue;
    const jid = jidNormalizedUser(raw);
    const user = jid.split('@')[0];
    if (!user || seen.has(user)) continue;
    seen.add(user);
    out.push({ id: id(jid), user });
  }
  if (isJidGroup(chat) && ((context?.nonJidMentions ?? 0) & 1) !== 0 && hasEveryoneToken(text)) {
    out.push({ id: EVERYONE_MENTION_ID, user: 'all' });
  }
  return out.length ? out : undefined;
}

/** People a quote names. WhatsApp often strips the quoted message's own list,
 * so privacy-id placeholders whose person is known are resolved from the text. */
function quotedMentions(context: Context, id: (jid: string) => string, chat: string, text: string): Mention[] | undefined {
  const out = mentions(context, id, chat, text) ?? [];
  for (const [, user] of text.matchAll(/@(\d{5,})/g)) {
    if (out.some(mention => mention.user === user)) continue;
    const lid = `${user}@lid`, known = id(lid);
    if (known !== lid) out.push({ id: known, user: user! });
  }
  return out.length ? out : undefined;
}

export function message(m: WAMessage, chat: string, id: (jid: string) => string, me: string | undefined): Message | undefined {
  if (!m.key.id || scheduledPlaceholder(m.message) || motionChild(m.message) || hdChild(m.message)) return undefined;
  let b = body(m.message);
  if (!b) {
    if (m.key.isViewOnce) b = { kind: 'viewOnce', text: '' };
    else if (m.messageStubType === WAMessageStubType.CIPHERTEXT) b = { kind: 'unsupported', text: '' };
    else if (m.messageStubType === WAMessageStubType.REVOKE) b = { kind: 'deleted', text: '' };
    else return undefined;
  }
  const fromMe = !!m.key.fromMe;
  const out: Message = { id: m.key.id, chat, fromMe, ts: num(m.messageTimestamp as Num), kind: b.kind, text: b.text, status: status(m.status, fromMe ? 2 : 3) };
  const ephemeral = messageEphemeral(m);
  if (ephemeral) out.ephemeral = ephemeral;
  // One-to-one messages can arrive with an empty participant, not only a missing one.
  const who = fromMe ? me : (m.key.participant || m.participant || (isJidGroup(chat) ? undefined : chat));
  if (who) out.sender = id(who);
  if (m.pushName && !fromMe) out.senderName = m.pushName;
  if (b.media) {
    out.media = b.kind === 'sticker' && !m.key.isViewOnce && stickerSound(m.message)
      ? { ...b.media, stickerAudio: true }
      : b.kind === 'image' && !m.key.isViewOnce && isMotionPhoto(m.message)
        ? { ...b.media, motionPhoto: true } : b.media;
  }
  if (b.groupInvite) {
    out.groupInvite = {
      ...b.groupInvite,
      canJoin: !!privateGroupInvite(m, chat, m.key.id, me ? [me] : [], id, Math.floor(Date.now() / 1000)),
    };
  }
  if (!fromMe && !m.key.isViewOnce && m.messageStubType !== WAMessageStubType.REVOKE
    && (b.kind === 'text' || b.kind === 'unsupported')) {
    const buttons = interactiveButtons(m.message);
    if (buttons.length) out.interactive = buttons.map(button => button.display);
  }
  const c = b.context;
  const people = mentions(c, id, chat, b.text);
  if (people) out.mentions = people;
  const count = forwarded(c);
  if (count) out.forwarded = count;
  const parent = b.kind === 'image' || b.kind === 'video' ? album(m.message) : undefined;
  if (parent) {
    out.album = parent;
    out.albumIndex = albumIndex(m.message);
  }
  Object.assign(out, preview(m.message));
  if (c?.stanzaId && c.quotedMessage) {
    const q = body(c.quotedMessage);
    const privateQuote = messageEphemeral({ message: c.quotedMessage })?.kind === 'disappearing';
    const quote: Quote = { id: c.stanzaId, text: q && !privateQuote ? q.text || label(q.kind) : 'Message' };
    if (c.participant) quote.sender = id(jidNormalizedUser(c.participant));
    const named = q && !privateQuote ? quotedMentions(q.context, id, chat, q.text) : undefined;
    if (named) quote.mentions = named;
    out.quote = quote;
  }
  return out;
}
