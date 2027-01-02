/**
 * The only stateful code that touches Baileys. Everything it learns leaves as
 * contract events; everything the app wants arrives as contract methods.
 */
import { createHash, randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, rmSync } from 'node:fs';
import { basename, extname, join } from 'node:path';
import { createWriteStream } from 'node:fs';
import { mkdir, readFile, readdir, rename, rm, stat, writeFile } from 'node:fs/promises';
import { Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import makeWASocket, {
  CALL_AUDIO_PREFIX, CALL_VIDEO_PREFIX,
  Browsers, DisconnectReason, areJidsSameUser, defaultReconnectPolicy, downloadMediaMessage, isJidBroadcast, isJidGroup, isJidNewsletter,
  isLidUser, isPnUser, jidNormalizedUser, normalizeMessageContent, proto, S_WHATSAPP_NET, useSqliteAuthState,
  getBinaryNodeChild, getMessageSecret, makeCacheableSignalKeyStore, USyncQuery, USyncUser, type BinaryNode,
  generateWAMessage, chatModificationToAppPatch,
} from 'baileys';
import type { AnyMessageContent, Chat as WAChat, Contact as WAContact, GroupMetadata, ReconnectContext, WAMessage, WAMessageKey, WASocket, WAUrlInfo } from 'baileys';
import { CallCenter, voipManager } from './calls.ts';
import { readPinnedChats } from './chat-pins.ts';
import { callHistoryMessage, callHistoryRecord, inlineCallHistory } from './call-history.ts';
import { checkNumber, contactContent, savePerson, sharedCards } from './contacts.ts';
import { browseCommunities, editGroup, groupAccess, groupCall, GroupFailure, groupId, groupLink, groupSnapshot, inspectCommunitySubgroup, inviteCode, invitePreview, memberIds, originalGroupInvite, privateGroupInvite, privateInviteAddress, supportsCommunityJoin } from './groups.ts';
import { gifToMp4, listCallDevices, waveform } from './media.ts';
import { actionableContent, interactiveButtons } from './interactive.ts';
import { album, albumIndex, body, forwarded, hasEveryoneToken, mentions, message, messageEphemeral, muteSeconds, num, pinMillis, preview, scheduledPlaceholder, status, stickerSound, textPoll, viewOnce } from './convert.ts';
import { hdChild } from './hd.ts';
import { isMotionPhoto, motionChild } from './motion.ts';
import { lidAliasesFromKeys, readLidAliasesFromSqlite, type LidAliasPair, type LidMappingKeys } from './lid-aliases.ts';
import { log, waLogger } from './log.ts';
import { previewProxyAgent } from './preview-proxy.ts';
import type { Receipt, Chat, Contact, DurableEvent, LiveEvent, Link, Message, Methods, Poll, PollResults, Story } from './protocol.ts';
import type { PinDuration } from './protocol.ts';
import { EVERYONE_MENTION_ID, EVERYONE_MENTION_UNAVAILABLE, MAX_RAW_BATCH_BYTES, MAX_RAW_BATCH_ROWS, MAX_RAW_BODY_BYTES } from './protocol.ts';
import { reactionAuthor, reactionPairs, reactionText } from './reactions.ts';
import type { ReactionKey } from './reactions.ts';
import { STATUS_CHAT, statusAudience, statusHistory, statusSender, statusStory, storyExpiry } from './statuses.ts';
import { stickerPackContent, stickerPackFiles } from './sticker-packs.ts';
import { stickerFavoritePatch, stickerFavoriteSync, stickerRecentRemovedSync } from './sticker-favorites.ts';
import { parseAbProps, parseDisappearingMode } from './startup.ts';
import { createScheduledMessageCache } from './scheduled-cache.ts';
import { Store, type SendAttempt } from './store.ts';

type Auth = Awaited<ReturnType<typeof useSqliteAuthState>>;
type P<M extends keyof Methods> = Methods[M]['params'];
type R<M extends keyof Methods> = Promise<Methods[M]['result']>;
type ClientSend = {
  sock: WASocket; account: string; clientId: string; fingerprint: string;
  chat: string; id: string; secret?: string;
};
type PollDraft = { name: string; values: string[]; selectableCount: number; sentSelectableCount: number };
type ClientSendParams<M extends 'send' | 'sendFile'> = P<M> & { clientId?: string };
type ChatClearRange = Extract<DurableEvent, { event: 'chatClearRange' }>;
type RemoteClear = { id: string; keepStarred: boolean; messageRange?: proto.SyncActionValue.ISyncActionMessageRange };
type ClearEcho = { sock: WASocket; range: ChatClearRange; starred: Set<string>; applied: boolean };

type ClearChange = {
  clear: true;
  lastMessages: { key: { remoteJid: string; id: string; fromMe: boolean }; messageTimestamp: number }[];
  keepStarred: boolean;
};
type ClearPatch = {
  index: string[];
  syncAction?: {
    clearChatAction?: {
      messageRange?: {
        lastMessageTimestamp?: number | { toNumber(): number } | null;
        messages?: { key?: { id?: string; remoteJid?: string } }[];
      };
    };
  } | null;
};

// Probe the loaded encoder, not its version or TypeScript declarations.
export function supportsClearKeepStarredWith(encode: (change: ClearChange, chat: string) => ClearPatch): boolean {
  const chat = '10000000@s.whatsapp.net';
  const lastMessages = [{ key: { remoteJid: chat, id: 'fixture', fromMe: true }, messageTimestamp: 1 }];
  try {
    return [true, false].every(keepStarred => {
      const change: ClearChange = { clear: true, lastMessages, keepStarred };
      const { index, syncAction } = encode(change, chat);
      const range = syncAction?.clearChatAction?.messageRange;
      return index[0] === 'clearChat' && index[1] === chat
        && index[2] === (keepStarred ? '0' : '1') && index[3] === '0'
        && num(range?.lastMessageTimestamp) === 1 && range?.messages?.length === 1
        && range.messages[0]?.key?.id === 'fixture' && range.messages[0]?.key?.remoteJid === chat;
    });
  } catch {
    return false;
  }
}

export function supportsClearKeepStarred(): boolean {
  return supportsClearKeepStarredWith(chatModificationToAppPatch as unknown as (change: ClearChange, chat: string) => ClearPatch);
}

// The pinned npm socket does not yet declare these two upstream APIs.
type FavoritesSocket = {
  setFavorites?: (ids: readonly string[]) => Promise<void>;
  ev: { on(name: 'favorites.update', handle: (value: unknown) => void): void };
};
const favoriteJid = (id: unknown): id is string =>
  typeof id === 'string' && /^\d+(?::\d+)?@(?:s\.whatsapp\.net|lid)$|^\d+(?:-\d+)?@g\.us$/.test(id);
const MAX_CHAT_FAVORITES = 100;
const DIRECT_PHONE_JID = /^\d+@s\.whatsapp\.net$/;
const STANDARD_BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;
const MAX_RAW_BODY_BASE64 = Math.ceil(MAX_RAW_BODY_BYTES / 3) * 4;
function seedBody(value: unknown): Uint8Array | undefined {
  if (typeof value !== 'string' || !value.length || value.length > MAX_RAW_BODY_BASE64 ||
      value.length % 4 !== 0 || !STANDARD_BASE64.test(value)) return undefined;
  const bytes = Buffer.from(value, 'base64');
  if (bytes.length < 1 || bytes.length > MAX_RAW_BODY_BYTES || bytes.toString('base64') !== value) return undefined;
  return bytes;
}

const UNCERTAIN_SEND = 'WhatsApp delivery is uncertain; this message was not retried';
const sendRefused = (code: string) => new Error(`WhatsApp refused the message (${code})`);
const attemptKey = (account: string, chat: string, id: string) => JSON.stringify([account, chat, id]);
const validClientId = (value: unknown): value is string =>
  typeof value === 'string' && !!value.trim() && value.length <= 128;
function requireClientId(value: unknown): asserts value is string {
  if (!validClientId(value)) throw new Error('Invalid client message ID');
}
// A Status post has no caller-supplied wire ID. Keep it stable for the same
// client ID even if the first process dies before writing the journal row.
const derivedStatusId = (storeId: string, clientId: string) =>
  '3EB0' + createHash('sha256').update(JSON.stringify(['status-message', storeId, clientId])).digest('hex').toUpperCase().slice(0, 18);

const DEFAULT_PIN_DURATION: PinDuration = 2592000;
const isPinDuration = (duration: unknown): duration is PinDuration =>
  duration === 86400 || duration === 604800 || duration === 2592000;
// Match the desktop: only admins may mention everyone above this size.
const EVERYONE_OPEN_LIMIT = 32;

const MIME: Record<string, string> = {
  '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg', '.png': 'image/png', '.webp': 'image/webp', '.mp4': 'video/mp4', '.pdf': 'application/pdf',
  '.txt': 'text/plain', '.csv': 'text/csv', '.zip': 'application/zip', '.mp3': 'audio/mpeg', '.ogg': 'audio/ogg',
  '.docx': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  '.xlsx': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  '.pptx': 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
};
const EXT: Record<string, string> = Object.fromEntries(Object.entries(MIME).map(([e, m]) => [m, e]));
/** A poll vote made by this account, even when disconnected or after a restart. */
const SELF_VOTER = 'self';
/** A non-blank name without surrounding whitespace, or undefined. */
const cleanName = (value?: string | null): string | undefined => {
  const name = typeof value === 'string' ? value.trim() : '';
  // WhatsApp sends "+91∙∙∙∙∙∙∙∙18" where a name is unknown. It must never replace a real one.
  return name && !/^\+?[\d\s()-]*[\u2219\u2022\u00b7\u22c5]{3,}/.test(name) ? name : undefined;
};

function outgoingLinkPreview(text: string, draft: P<'send'>['preview']): WAUrlInfo | null {
  if (!draft || typeof draft.matchedText !== 'string' || !draft.matchedText ||
      !text.includes(draft.matchedText) || typeof draft.url !== 'string' ||
      typeof draft.title !== 'string' || !draft.title.trim()) return null;
  let url: URL;
  try {
    url = new URL(draft.matchedText);
    if (new URL(draft.url).href !== url.href) return null;
  } catch {
    return null;
  }
  if ((url.protocol !== 'http:' && url.protocol !== 'https:') || url.username || url.password) return null;
  const jpeg = typeof draft.jpeg === 'string' && draft.jpeg.length <= 80_000
    ? Buffer.from(draft.jpeg, 'base64') : undefined;
  return {
    'canonical-url': url.href,
    'matched-text': draft.matchedText,
    title: draft.title,
    ...(typeof draft.description === 'string' ? { description: draft.description } : {}),
    ...(jpeg?.[0] === 0xff && jpeg[1] === 0xd8 && jpeg.length < 60_000 ? { jpegThumbnail: jpeg } : {}),
  };
}
/** Transient closes worth retrying even before the account is paired. */
const RETRYABLE = new Set<number | undefined>([
  DisconnectReason.connectionClosed, DisconnectReason.connectionLost, DisconnectReason.timedOut,
  DisconnectReason.badSession, DisconnectReason.unavailableService,
]);

/**
 * With `autoConnect: false`, Baileys' 7.3.0 default policy stops every close while
 * unpaired so QR attempts cannot loop forever. Keep its rules for linked sockets
 * (515 immediately, fatal/local stop, transient codes back off), and allow a
 * bounded backoff for transient drops while pairing. Never retry 401/403/411/440.
 */
export function reconnectDelay(c: ReconnectContext): number | false {
  if (!c.isLoggedIn && c.attempt < 20 && RETRYABLE.has(c.statusCode)) {
    // `defaultReconnectPolicy` still returns false for local closes and 0 for 515.
    return defaultReconnectPolicy({ ...c, isLoggedIn: true });
  }
  return defaultReconnectPolicy(c);
}

export class WhatsApp {
  #dir: string;
  #store: Store;
  #emit: (e: LiveEvent) => void;
  #flush: () => void;
  #auth?: Auth;
  #sock?: WASocket;
  #clearEchoes = new Map<string, ClearEcho>();
  #opening?: Promise<void>;
  #forgetting?: Promise<void>;
  #closing = false;
  #closeTask?: Promise<void>;
  #me?: string;
  #linkPreviewsDisabled?: boolean;
  #groups = new Map<string, GroupMetadata>();
  #privateInviteJoins = new WeakMap<WASocket, Set<string>>();
  #communitySubgroupJoins = new WeakMap<WASocket, Set<string>>();
  /** Last reaction state emitted per chat/message/sender, so buffered copies and own-send echoes do not repeat events. */
  #reactions = new Map<string, string>();
  /** Hidden scheduled placeholders (and unscheduled ids), so their later delete leaves no visible frame. */
  #hiddenScheduled = new Map<string, number>();
  #photoCache?: { entries: Record<string, PhotoCacheEntry> };
  #photoGen = 0;
  #photoInflight = new Map<string, Promise<{ path: string | null }>>();
  #photoActive = 0;
  #photoWaiters: ((granted: boolean) => void)[] = [];
  #photoNextAt = 0;
  #photoRateLimitedUntil = 0;
  #business = new Map<string, string>();
  /** Unresolved LIDs with an in-flight lookup through Baileys' mapping store. */
  #lidLookups = new Set<string>();
  /** When each chat's presence was last requested, so periodic refreshes re-subscribe. */
  #watchedAt = new Map<string, number>();
  /**
   * Raw presence per chat, keeping real presence (<presence type=available/unavailable>)
   * apart from chatstate (<composing/paused/recording>). Baileys' presence.update
   * collapses paused into "available", which made a delayed pause flip an offline
   * contact back to online.
   */
  #presence = new Map<string, { people: Map<string, { online: boolean; lastSeen?: number; at: number }>; typing: Map<string, { recording: boolean; at: number }> }>();
  #activityTimer = setInterval(() => this.#agePresence(), 1000).unref();
  #presenceSent = new Map<string, string>();
  #calls?: CallCenter;
  #proxyAgent?: ReturnType<typeof previewProxyAgent>;
  #proxyBlocked = false;
  #photoAborts = new Set<AbortController>();
  #photoLock: Promise<void> = Promise.resolve();

  #expiryTimer: NodeJS.Timeout;
  #blocklistFetch?: { sock: WASocket; result: Promise<string[]> };
  /** Privacy snapshot and in-flight read for the current connection. */
  #privacy?: { sock: WASocket; values: Record<string, string>; at: number };
  #privacyFetch?: { sock: WASocket; result: Promise<Record<string, string>> };
  /** Default disappearing timer loaded by startup or set locally. */
  #timerSock?: WASocket;
  #timerAt = 0;
  #disappearingFetch?: { sock: WASocket; result: Promise<number | undefined> };
  /** Own username read once per link, shared by startup and the account RPC. */
  #usernameFetch?: { sock: WASocket; result: Promise<string | null> };
  #statusPrivacy?: proto.SyncActionValue.IStatusPrivacyAction;
  #statusContacts = new Set<string>();
  #statusConnection = 0;
  /** Chats whose pin changed on this socket. The one-time pin read must not undo that. */
  #livePins = new Set<string>();
  #readingPins?: WASocket;
  #observedChatLocks = new Set<string>();
  #chatLockAccount?: string;
  #provedAccount?: string[] | null;
  #rejectedSocket?: WASocket;
  #favoriteOwner?: string;
  #provedStore?: string;
  #favoriteWrite?: string;
  #favoriteClosing?: { sock: WASocket; account: string };
  #clearSupport: () => boolean;
  constructor(dir: string, store: Store, emit: (e: LiveEvent) => void, flush: () => void, canMaintain = () => true, clearSupport = supportsClearKeepStarred) {
    this.#dir = dir;
    this.#store = store;
    this.#emit = emit;
    this.#flush = flush;
    this.#clearSupport = clearSupport;
    if (canMaintain()) this.#expire();
    this.#expiryTimer = setInterval(() => { if (canMaintain()) this.#expire(); }, 5000).unref();
  }

  #expire() {
    try {
      if (this.#store.expire(Math.floor(Date.now()/1000), this.id)) this.#flush();
    } catch (e) { log('warn', 'expiring messages', e); }
  }

  // --- identity -------------------------------------------------------------

  /** One id per person: the phone-number id when known, else WhatsApp's private one. */
  id = (jid: string): string => {
    const n = jidNormalizedUser(jid);
    return isLidUser(n) ? (this.#store.alias(n) ?? n) : n;
  };

  #learn(lid?: string | null, pn?: string | null) {
    if (!lid || !pn) return;
    let [l, p] = [jidNormalizedUser(lid), jidNormalizedUser(pn)];
    if (isLidUser(p)) [l, p] = [p, l];
    if (!isLidUser(l) || !isPnUser(p) || !p) return;
    if (this.#store.putAlias(l, p)) {
      if (this.#store.hasChatLock(l) || this.#store.hasChatLock(p)) {
        this.#rememberChatLock(l);
        this.#rememberChatLock(p);
      }
      if (this.#observedChatLocks.delete(l)) this.#observedChatLocks.add(p);
      this.#store.push({ event: 'merge', from: l, to: p });
      this.#rekeyReactions(l, p);
      this.#rekeyHiddenScheduled(l, p);
    }
  }

  #rekeyReactions(from: string, to: string) {
    if (!this.#reactions.size) return;
    const next = new Map<string, string>();
    for (const [key, emoji] of this.#reactions) {
      const [chat, id, sender] = key.split('\0');
      next.set(`${chat === from ? to : chat}\0${id}\0${sender === from ? to : sender}`, emoji);
    }
    this.#reactions = next;
  }

  #rekeyHiddenScheduled(from: string, to: string) {
    if (!this.#hiddenScheduled.size) return;
    const next = new Map<string, number>();
    for (const [key, at] of this.#hiddenScheduled) {
      const [chat, id] = JSON.parse(key) as [string, string];
      const moved = JSON.stringify([chat === from ? to : chat, id]);
      const previous = next.get(moved);
      if (previous === undefined || at > previous) next.set(moved, at);
    }
    this.#hiddenScheduled = next;
  }

  /** Feed validated pairs from the SQLite auth state into the durable alias table. */
  #applyStoredAliases(pairs: readonly LidAliasPair[]) {
    if (!pairs.length || this.#closing) return;
    this.#commit(() => {
      for (const { lid, pn } of pairs) this.#learn(lid, pn);
    });
  }

  /** Read mappings written by Baileys without a `lid-mapping.update` event (async auth path). */
  async #loadStoredAliases(keys: LidMappingKeys | undefined) {
    const pairs = await lidAliasesFromKeys(keys);
    if (this.#sock || this.#closing) return;
    this.#applyStoredAliases(pairs);
  }

  /**
   * Ask Baileys for a mapping when a LID appears without an alternate JID.
   * A null answer leaves the stable LID chat untouched; a mapping is merged
   * through the normal alias path and never invents a phone number.
   */
  #resolveLid(sock: WASocket | undefined, jid?: string | null) {
    if (!sock || !jid || !isLidUser(jid)) return;
    const lid = jidNormalizedUser(jid);
    if (this.#store.alias(lid) || this.#lidLookups.has(lid)) return;
    const lookup = (sock as unknown as {
      signalRepository?: { lidMapping?: { getPNsForLIDs?: (lids: string[]) => Promise<{ lid: string; pn: string }[] | null> } };
    }).signalRepository?.lidMapping;
    if (typeof lookup?.getPNsForLIDs !== 'function') return;
    this.#lidLookups.add(lid);
    void lookup.getPNsForLIDs([lid]).then(pairs => {
      if (this.#sock !== sock || this.#rejectedSocket === sock || this.#closing || !Array.isArray(pairs)) return;
      const resolved = pairs.filter(pair => pair && typeof pair.lid === 'string' && typeof pair.pn === 'string');
      if (!resolved.length) return;
      this.#commit(() => {
        for (const pair of resolved) this.#learn(pair.lid, pair.pn);
      });
    }).catch(e => log('warn', 'resolving LID alias', e)).finally(() => {
      this.#lidLookups.delete(lid);
    });
  }

  /** Canonical id of the logged-in account, for own messages, echoes and local reaction receipts. */
  #ownId(sock: WASocket | undefined = this.#sock): string | undefined {
    const user = sock?.user;
    const auth = (sock as { authState?: { creds?: { me?: { id?: string; lid?: string } } } } | undefined)?.authState?.creds?.me;
    const id = user?.id ?? this.#me ?? auth?.id;
    const lid = user?.lid ?? auth?.lid;
    if (id && lid) this.#learn(lid, id);
    return id ? this.id(id) : undefined;
  }

  #rememberReaction(chat: string, id: string, sender: string, emoji: string) {
    const key = `${chat}\0${id}\0${sender}`;
    if (this.#reactions.get(key) === emoji) return;
    if (!this.#reactions.has(key) && this.#reactions.size >= 20_000) {
      const oldest = this.#reactions.keys().next();
      if (!oldest.done) this.#reactions.delete(oldest.value);
    }
    this.#reactions.set(key, emoji);
    this.#store.push({ event: 'reaction', chat, id, sender, emoji });
  }

  #isMe(jid: string | null | undefined, sock: WASocket): boolean {
    if (!jid) return false;
    const user = sock.user;
    const auth = (sock as { authState?: { creds?: { me?: { id?: string; lid?: string } } } } | undefined)?.authState?.creds?.me;
    const ids = [user?.id, user?.lid, this.#me, auth?.id, auth?.lid];
    return ids.some(me => !!me && areJidsSameUser(jid, me));
  }

  /**
   * History messages did not go through Baileys' cleanMessage, so a reaction
   * message's target key is still from the sender's perspective.
   */
  #historyTarget(inner: ReactionKey | null | undefined, outer: WAMessageKey, sock: WASocket): ReactionKey {
    const target: ReactionKey = { ...(inner ?? {}) };
    if (!outer.fromMe) {
      const who = target.participant || target.remoteJid;
      target.fromMe = target.fromMe ? false : this.#isMe(who, sock);
      target.remoteJid = outer.remoteJid;
      target.participant = target.participant || outer.participant;
    }
    return target;
  }

  #recordReaction(target: ReactionKey | null | undefined, senderKey: ReactionKey | null | undefined, text: string | null | undefined, sock: WASocket) {
    const jid = target?.remoteJid;
    if (!target?.id || !jid || isJidBroadcast(jid) || isJidNewsletter(jid)) return;
    // Learn aliases carried by either key before resolving chat or sender, so a
    // reaction never lands under a LID that its own event is about to merge.
    for (const [a, b] of reactionPairs(target, senderKey)) this.#learn(a, b);
    this.#resolveLid(sock, target?.remoteJid);
    this.#resolveLid(sock, senderKey?.participant ?? senderKey?.remoteJid);
    const chat = this.#chatOf(target as WAMessageKey);
    if (!chat) return;
    const author = senderKey?.fromMe ? this.#ownId(sock) ?? reactionAuthor(senderKey) : reactionAuthor(senderKey);
    const sender = author ? this.id(author) : undefined;
    if (!sender) return;
    this.#rememberReaction(chat, target.id, sender, reactionText(text));
  }

  /** Reactions attached to messages (event-buffer absorption, history sync, group history imports). */
  #embeddedReactions(messages: WAMessage[], sock: WASocket, includeReactionMessages: boolean) {
    for (const m of messages) {
      if (!m.key || scheduledPlaceholder(m.message)) continue;
      for (const reaction of m.reactions ?? []) {
        this.#recordReaction(m.key, reaction.key, reaction.text, sock);
      }
      if (!includeReactionMessages) continue;
      const reactionMessage = normalizeMessageContent(m.message)?.reactionMessage;
      if (reactionMessage) {
        const target = this.#historyTarget(reactionMessage.key, m.key, sock);
        this.#recordReaction(target, m.key, reactionMessage.text, sock);
      }
    }
  }

  #chatOf(key: WAMessageKey): string | undefined {
    const jid = key.remoteJid;
    if (!jid || isJidBroadcast(jid) || isJidNewsletter(jid)) return undefined;
    if (!isJidGroup(jid)) {
      this.#learn(jid, key.remoteJidAlt);
      this.#resolveLid(this.#sock, jid);
    }
    this.#learn(key.participant, key.participantAlt);
    this.#resolveLid(this.#sock, key.participant);
    return this.id(jid);
  }

  // --- storing --------------------------------------------------------------

  /** Runs `work` and commits every event it pushes as one unit, then sends them. */
  #commit(work: () => void) {
    this.#store.transaction(work);
    this.#flush();
  }

  #rememberHiddenScheduled(chat: string, id: string) {
    const key = JSON.stringify([chat, id]);
    if (this.#hiddenScheduled.size >= 4096) {
      const now = Date.now();
      for (const [known, at] of this.#hiddenScheduled) {
        if (now - at > 32 * 24 * 60 * 60_000 || this.#hiddenScheduled.size >= 4096) {
          this.#hiddenScheduled.delete(known);
        }
      }
    }
    this.#hiddenScheduled.delete(key);
    this.#hiddenScheduled.set(key, Date.now());
  }

  #consumeHiddenScheduled(chat: string, id: string): boolean {
    const key = JSON.stringify([chat, id]);
    const at = this.#hiddenScheduled.get(key);
    if (at === undefined) return false;
    this.#hiddenScheduled.delete(key);
    return Date.now() - at <= 32 * 24 * 60 * 60_000;
  }

  #take(messages: WAMessage[], origin: 'live' | 'offline' | 'history' = 'live'): Message[] {
    const out: Message[] = [];
    const posts: NonNullable<ReturnType<typeof statusStory>>[] = [];
    const calls: NonNullable<ReturnType<typeof callHistoryMessage>>[] = [];
    const own = new Set(this.#sock ? this.#groupOwnIds(this.#sock).map(this.id) : []);
    for (let m of messages) {
      if (scheduledPlaceholder(m.message)) {
        const chat = this.#chatOf(m.key);
        const old = chat && m.key.id ? this.#raw(chat, m.key.id) : undefined;
        if (chat && m.key.id && (!old || scheduledPlaceholder(old.message))) this.#rememberHiddenScheduled(chat, m.key.id);
        continue;
      }
      const protocol = normalizeMessageContent(m.message)?.protocolMessage;
      if (protocol?.type === proto.Message.ProtocolMessage.Type.MESSAGE_UNSCHEDULE) {
        const chat = this.#chatOf(m.key);
        if (chat && protocol.key?.id) this.#rememberHiddenScheduled(chat, protocol.key.id);
        continue;
      }
      if (m.key.remoteJid === STATUS_CHAT) {
        const revoke = normalizeMessageContent(m.message)?.protocolMessage;
        if (revoke?.type === proto.Message.ProtocolMessage.Type.REVOKE && revoke.key?.id) {
          this.#revokeStatus(revoke.key.id, m.key);
        } else {
          const attempt = m.key.fromMe && m.key.id ? this.#statusAttempt(this.#sock, m.key.id) : undefined;
          const delivered = !!m.message && ((m.status ?? 0) >= 2
            || (origin === 'history' && !Object.hasOwn(m, 'status')));
          if (attempt && delivered) this.#confirmClient(attempt, undefined, num(m.messageTimestamp) || undefined);
          const pending = m.key.fromMe && m.key.id && (this.#unconfirmed.has(m.key.id)
            || (attempt !== undefined && attempt.state !== 'confirmed' && !delivered));
          if (!pending) {
            const post = this.#recordStatus(m);
            if (post) posts.push(post);
          }
        }
        continue;
      }
      const chat = this.#chatOf(m.key);
      if (chat && m.key.id && this.#store.isCleared(chat, m.key.id)) continue;
      if (chat && m.key.id) {
        const content = normalizeMessageContent(m.message);
        const stub = m.messageStubType;
        const callRelated = !!content?.callLogMesssage || !!content?.call
          || stub === proto.WebMessageInfo.StubType.CALL_MISSED_VOICE
          || stub === proto.WebMessageInfo.StubType.CALL_MISSED_VIDEO
          || stub === proto.WebMessageInfo.StubType.CALL_MISSED_GROUP_VOICE
          || stub === proto.WebMessageInfo.StubType.CALL_MISSED_GROUP_VIDEO;
        if (callRelated) {
          const now = Math.floor(Date.now() / 1000);
          const ephemeral = messageEphemeral(m, this.#store.expiry(chat));
          const expires = ephemeral?.kind === 'disappearing' ? ephemeral.expiresAt : undefined;
          if (this.#store.isExpired(chat, m.key.id, now) || (expires !== undefined && expires <= now)) continue;
        }
      }
      if (chat) {
        const entry = callHistoryMessage(m, chat, this.id, id => own.has(this.id(id)), origin === 'history');
        if (entry !== undefined) {
          if (entry) calls.push(entry);
          continue;
        }
      }
      const motion = motionChild(m.message);
      if (motion) {
        if (chat && m.key.id) this.#rememberMotionChild(chat, m, motion);
        continue;
      }
      if (hdChild(m.message)) continue;
      const attempt = chat && m.key.fromMe && m.key.id && this.#clientAttempt(this.#sock, chat, m.key.id);
      const seen = chat && attempt ? this.#receipts(chat, m) : undefined;
      // A local append can carry the content before delivery. A matching
      // message in linked-device history can be evidence even without a tick.
      const delivered = !!seen?.length || !!m.message && ((m.status ?? 0) >= 2
        || (origin === 'history' && !Object.hasOwn(m, 'status')));
      if (attempt && delivered) {
        this.#confirmClient(attempt, undefined, num(m.messageTimestamp) || undefined);
      }
      if (chat && m.key.id) {
        const old = this.#raw(chat, m.key.id);
        if (old?.keepInChat) {
          const stamp = (keep: WAMessage['keepInChat']) =>
            num(keep?.serverTimestampMs) || num(keep?.serverTimestamp) * 1000 || num(keep?.clientTimestampMs);
          const previousAt = stamp(old.keepInChat);
          const nextAt = stamp(m.keepInChat);
          // An omitted snapshot is not an undo. An unordered keep cannot
          // replace an explicit undo already stored for this message.
          if (!m.keepInChat || previousAt > nextAt
            || (previousAt === nextAt && m.keepInChat.keepType === proto.KeepType.KEEP_FOR_ALL)) {
            m = { ...m, keepInChat: old.keepInChat };
          }
        }
      }
      const dto = chat && message(m, chat, this.id, this.#sock?.user?.id);
      const normalized = normalizeMessageContent(m.message);
      const pin = normalized?.pinInChatMessage;
      if (chat && pin?.key?.id) {
        const pinned = pin.type === proto.Message.PinInChatMessage.Type.PIN_FOR_ALL;
        const pinnedAt = Math.floor(num(pin.senderTimestampMs) / 1000) || num(m.messageTimestamp as never);
        const duration = normalized?.messageContextInfo?.messageAddOnDurationInSecs ?? m.message?.messageContextInfo?.messageAddOnDurationInSecs;
        this.#store.push({ event: 'mark', chat, id: pin.key.id, pinned,
          ...(pinnedAt > 0 ? { pinnedAt } : {}), ...(pinned && isPinDuration(duration) ? { pinDuration: duration } : {}) });
      }
      const business = chat && !m.key.fromMe && !isJidGroup(chat) ? cleanName(m.verifiedBizName) : undefined;
      if (chat && business && this.#business.get(chat) !== business) {
        this.#business.set(chat, business);
        this.#store.push({ event: 'chats', chats: [{ id: chat, name: business }] });
      }
      if (!chat || !dto) continue;
      this.#hiddenScheduled.delete(JSON.stringify([chat, dto.id]));
      const now = Math.floor(Date.now() / 1000);
      if (!this.#scheduleMessage(chat, dto.id, dto.ephemeral, now)) continue;
      const expiresAt = this.#store.deadline(chat, dto.id);
      if (expiresAt !== undefined) dto.ephemeral = { kind: 'disappearing', expiresAt };
      if (dto.quote && this.#store.isExpired(chat, dto.quote.id, now)) dto.quote.text = 'Message';
      if (m.key.isViewOnce || m.messageStubType === proto.WebMessageInfo.StubType.REVOKE) this.#store.blockQuote(chat, dto.id);
      if (dto.interactive && this.#store.isQuoteBlocked(chat, dto.id)) delete dto.interactive;
      if (dto.groupInvite) {
        // The wire-key aliases inspected by the conversion need not survive
        // serialization of the raw protobuf. Remember a refused source.
        if (!dto.groupInvite.canJoin) this.#store.blockQuote(chat, dto.id);
        else if (this.#store.isQuoteBlocked(chat, dto.id)) dto.groupInvite.canJoin = false;
      }
      const vcard = sharedCards(normalized);
      if (dto.kind === 'contact' && vcard) dto.vcard = vcard;
      // "Waiting" is only for what the app queued; it would send anything else again.
      if (attempt) {
        if (attempt.state === 'confirmed' || delivered) {
          if (dto.status < 2) dto.status = 2;
        } else dto.status = attempt.state === 'refused' ? 0 : 1;
      } else if (dto.fromMe && dto.status === 1 && !this.#queued.has(dto.id)) dto.status = 2;
      if (m.message) {
        if (m.starred === true && this.#store.rawStar(chat, dto.id) === undefined) {
          this.#store.setRawStar(chat, dto.id, true);
        }
        this.#store.putRaw(chat, dto.id, dto.ts, proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject(m)).finish());
      }
      out.push(dto);
      const receipts = seen ?? this.#receipts(chat, m);
      if (receipts.length) this.#store.push({ event: 'receipts', updates: receipts });
    }
    if (posts.length) this.#store.push({ event: 'statusPosts', posts });
    for (let i = 0; i < calls.length; i += 200) {
      this.#store.push({ event: 'callHistory', entries: calls.slice(i, i + 200), backfill: origin !== 'live' });
    }
    return out;
  }

  #motionSender(chat: string, m: WAMessage): string | undefined {
    const sender = m.key.fromMe ? this.#sock?.user?.id
      : m.key.participant || m.participant || (isJidGroup(chat) ? undefined : chat);
    if (!sender || !(isPnUser(sender) || isLidUser(sender))) return;
    const canonical = this.id(sender);
    if (!m.key.fromMe && !isJidGroup(chat) && canonical !== chat) return;
    return canonical;
  }

  #motionDeadline(chat: string, m: WAMessage): number | undefined | false {
    const id = m.key.id;
    const now = Math.floor(Date.now() / 1000);
    if (!id || m.key.isViewOnce || viewOnce(m.message)
      || m.messageStubType === proto.WebMessageInfo.StubType.REVOKE
      || this.#store.isMotionRemoved(chat, id) || this.#store.isQuoteBlocked(chat, id)
      || this.#store.isExpired(chat, id, now)) return false;
    const state = messageEphemeral(m);
    const known = this.#store.deadline(chat, id);
    const expiresAt = state?.kind === 'disappearing' ? state.expiresAt : undefined;
    const deadline = known === undefined ? expiresAt : Math.min(known, expiresAt ?? Infinity);
    return (deadline ?? Infinity) <= now || (state?.kind === 'disappearing' && deadline === undefined) ? false : deadline;
  }

  #rememberMotionChild(chat: string, m: WAMessage, motion: NonNullable<ReturnType<typeof motionChild>>) {
    const child = m.key.id!;
    const sender = this.#motionSender(chat, m);
    const deadline = this.#motionDeadline(chat, m);
    if (deadline === false) {
      this.#store.dropMotion(chat, child);
      return;
    }
    if (!motion.parent || !sender || child === motion.parent || child.length > 256 || motion.parent.length > 256
      || !m.key.remoteJid || this.id(m.key.remoteJid) !== chat || num(m.messageTimestamp) <= 0
      || !(isPnUser(chat) || isLidUser(chat) || isJidGroup(chat))
      || this.#store.isExpired(chat, motion.parent, Math.floor(Date.now() / 1000))
      || this.#store.isQuoteBlocked(chat, motion.parent)
      || !this.#motionLinksMatch(chat, sender, m, motion)) return;
    const parent = this.#scopedRaw(chat, motion.parent);
    if (parent && (!isMotionPhoto(parent.message) || this.#motionSender(chat, parent) !== sender
      || !!parent.key.fromMe !== !!m.key.fromMe || this.#motionDeadline(chat, parent) === false)) return;
    const bytes = proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject(m)).finish();
    if (bytes.length > 64 * 1024) return;
    if (deadline !== undefined) this.#store.scheduleExpiry(chat, child, deadline);
    if (this.#store.putMotionChild(chat, motion.parent, child, bytes)) {
      this.#store.push({ event: 'motionChanged', chat, id: motion.parent });
    }
  }

  #motionLinksMatch(chat: string, sender: string, m: WAMessage, motion: NonNullable<ReturnType<typeof motionChild>>) {
    return motion.parents?.every(key => key
      && (!key.remoteJid || this.id(key.remoteJid) === chat)
      && (!key.participant || this.id(key.participant) === sender)
      && (key.fromMe == null || key.fromMe === !!m.key.fromMe)) ?? false;
  }

  #motionClip(chat: string, parent: WAMessage, sender: string) {
    if (!isMotionPhoto(parent.message)) return;
    const rows = this.#store.motionChildren(chat, parent.key.id!);
    if (rows.length > 16) return;
    let result: { m: WAMessage; video: proto.Message.IVideoMessage; deadline: number | undefined } | undefined;
    for (const row of rows) {
      const m = proto.WebMessageInfo.decode(row.body) as WAMessage;
      const clip = motionChild(m.message);
      if (!clip?.video || clip.parent !== parent.key.id || m.key.id !== row.child || !m.key.remoteJid
        || this.id(m.key.remoteJid) !== chat || this.#motionSender(chat, m) !== sender
        || this.#store.hasChatLock(m.key.remoteJid)
        || !!m.key.fromMe !== !!parent.key.fromMe || !this.#motionLinksMatch(chat, sender, m, clip)) continue;
      const deadline = this.#motionDeadline(chat, m);
      if (deadline === false) continue;
      if (result) return; // More than one verified child is ambiguous.
      result = { m, video: clip.video, deadline };
    }
    return result;
  }

  #scheduleMessage(chat: string, id: string, state: Message['ephemeral'], now: number): boolean {
    // Once expired, a history replay, a missing timer, or a stale keep cannot
    // restore the message. A timer update for the chat doesn't enter here.
    if (this.#store.isExpired(chat, id, now)) {
      this.#store.expireMessage(chat, id);
      return false;
    }
    if (state?.kind === 'kept') this.#store.cancelExpiry(chat, id);
    if (state?.kind === 'disappearing' && state.expiresAt !== undefined) {
      if (state.expiresAt <= now) {
        this.#store.expireMessage(chat, id);
        return false;
      }
      this.#store.scheduleExpiry(chat, id, state.expiresAt);
    }
    return true;
  }

  #recordStatus(m: WAMessage) {
    this.#learn(m.key.participant, m.key.participantAlt);
    const post = statusStory(m, this.id, this.#ownId());
    const expires = post && storyExpiry(post.ts);
    if (!post || !expires || this.#store.isQuoteBlocked(STATUS_CHAT, post.id)
        || this.#store.isExpired(STATUS_CHAT, post.id, Math.floor(Date.now() / 1000))) return;
    const old = this.#statusRaw(post.id);
    const oldSender = old && statusStory(old, this.id, this.#ownId())?.sender;
    if (oldSender && oldSender !== post.sender) return;
    this.#store.putRaw(STATUS_CHAT, post.id, post.ts, proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject(m)).finish());
    this.#store.scheduleExpiry(STATUS_CHAT, post.id, expires);
    return post;
  }

  #revokeStatus(id: string, key: WAMessageKey) {
    const old = this.#statusRaw(id);
    const author = key.fromMe ? this.#ownId() : key.participant && this.id(key.participant);
    const post = old && statusStory(old, this.id, this.#ownId());
    // A sender must not be able to revoke a different sender's post.
    if (!author || (post && post.sender !== author)) return;
    this.#dropStatus(id);
  }

  #dropStatus(id: string) {
    // Keep the removal after deleting the media keys, including across a replay.
    this.#store.blockQuote(STATUS_CHAT, id);
    this.#store.dropMessage(STATUS_CHAT, id);
    this.#store.push({ event: 'statusRevoked', id });
  }

  /** Who got and read one of our messages, as WhatsApp's history tells it. */
  #receipts(chat: string, m: { key?: proto.IMessageKey | null; userReceipt?: proto.IUserReceipt[] | null }): Receipt[] {
    const id = m.key?.id;
    if (!m.key?.fromMe || !id || !m.userReceipt?.length) return [];
    return m.userReceipt.flatMap(r => this.#receipt(chat, id, r) ?? []);
  }

  #receipt(chat: string, id: string, r: Partial<proto.IUserReceipt>): Receipt | undefined {
    const person = r.userJid && this.id(jidNormalizedUser(r.userJid));
    const [delivered, read, played] = [r.receiptTimestamp, r.readTimestamp, r.playedTimestamp].map(t => num(t as never));
    if (!person || person === this.#ownId() || !(delivered || read || played)) return undefined;
    return { chat, id, person, ...(delivered ? { delivered } : {}), ...(read ? { read } : {}), ...(played ? { played } : {}) };
  }

  #raw(chat: string, id: string): WAMessage | undefined {
    if (chat === STATUS_CHAT) return undefined;
    const now = Math.floor(Date.now() / 1000);
    if (this.#store.isExpired(chat, id, now)) return undefined;
    const bytes = this.#store.getRaw(chat, id);
    if (!bytes) return undefined;
    const raw = proto.WebMessageInfo.decode(bytes) as WAMessage;
    const state = messageEphemeral(raw);
    return state?.kind === 'disappearing' && (state.expiresAt ?? Infinity) <= now ? undefined : raw;
  }

  #statusRaw(id: string): WAMessage | undefined {
    const bytes = this.#store.getRaw(STATUS_CHAT, id);
    return bytes && (proto.WebMessageInfo.decode(bytes) as WAMessage);
  }

  /** Resolve only a stored key in the supplied chat or a verified PN/LID alias. */
  #scopedRaw(jid?: string | null, id?: string | null): WAMessage | undefined {
    if (typeof jid !== 'string' || typeof id !== 'string' || !id || isJidBroadcast(jid) || isJidNewsletter(jid)) return undefined;
    const chat = this.id(jid);
    if (!chat) return undefined;
    const stored = this.#raw(chat, id);
    const key = stored?.key;
    return key?.id === id && key.remoteJid && this.id(key.remoteJid) === chat ? stored : undefined;
  }

  /** A current incoming message in an ordinary chat, with its original wire key intact. */
  #actionSource(chat: string, id: string) {
    if (!(isJidGroup(chat) || isPnUser(chat) || isLidUser(chat))) return undefined;
    const raw = this.#scopedRaw(chat, id);
    if (!raw?.message || raw.key.fromMe || raw.key.isViewOnce
      || raw.messageStubType === proto.WebMessageInfo.StubType.REVOKE
      || this.#store.isQuoteBlocked(this.id(chat), id)) return undefined;
    const participant = raw.key.participant ?? undefined;
    if (isJidGroup(chat) && !(isPnUser(participant) || isLidUser(participant))) return undefined;
    return raw;
  }

  #tally(chat: string, id: string, poll: Poll): PollResults {
    const counts = poll.options.map(() => 0);
    const seen = new Set<string>();
    let selected: number[] = [];
    for (const row of this.#store.pollVotes(chat, id)) {
      const sender = row.sender === SELF_VOTER ? SELF_VOTER : this.id(row.sender);
      if (seen.has(sender)) continue;
      seen.add(sender);
      const choices = row.selected.filter(index => index >= 0 && index < counts.length);
      for (const index of choices) counts[index]!++;
      if (sender === SELF_VOTER) selected = choices;
    }
    return { poll, counts, selected };
  }

  #pollUpdates(chat: string, id: string, poll: Poll, votes: proto.IPollUpdate[]) {
    const hashes = new Map(poll.options.map((name, i) => [createHash('sha256').update(name).digest('base64'), i]));
    let changed = false;
    for (const { pollUpdateMessageKey: key, vote, senderTimestampMs } of votes) {
      if (!key?.id || !key.remoteJid || !vote || this.id(key.remoteJid) !== chat) continue;
      this.#learn(key.participant, (key as WAMessageKey).participantAlt);
      const jid = key.participant || (!isJidGroup(chat) ? key.remoteJid : undefined);
      const sender = key.fromMe ? SELF_VOTER : jid && this.id(jid);
      if (!sender) continue;
      if (!key.fromMe && !isJidGroup(chat) && sender !== chat) continue;
      const options = vote.selectedOptions ?? [];
      const selected = [...new Set(options.flatMap(hash => hashes.get(Buffer.from(hash).toString('base64')) ?? []))].sort((a, b) => a - b);
      if (options.length && !selected.length) continue;
      const ts = num(senderTimestampMs as never);
      if (!Number.isSafeInteger(ts) || ts < 0) continue;
      changed = this.#store.putPollVote(chat, id, { sender, ts, voteId: key.id, selected }) || changed;
    }
    return changed;
  }

  #publishPolls(messages: WAMessage[]) {
    for (const { key, message, pollUpdates } of messages) {
      const chat = key?.remoteJid && this.id(key.remoteJid);
      const poll = textPoll(message);
      if (!poll || !chat || !key.id || !this.#scopedRaw(chat, key.id)) continue;
      if (pollUpdates?.length) this.#pollUpdates(chat, key.id, poll, pollUpdates);
      this.#publishPoll(this.id(chat), key.id, poll);
    }
  }

  #publishPoll(chat: string, id: string, poll: Poll) {
    this.#store.push({ event: 'pollResults', chat, id, ...this.#tally(chat, id, poll) });
  }

  #markDeleted(chat: string, id: string) {
    this.#store.blockQuote(chat, id);
    this.#store.dropMotion(chat, id);
    if (textPoll(this.#scopedRaw(chat, id)?.message)) this.#store.dropMessage(chat, id);
  }

  #chats(chats: Partial<WAChat>[], full: boolean) {
    const out: Chat[] = [];
    for (const c of chats) {
      if (!c.id || isJidBroadcast(c.id) || isJidNewsletter(c.id)) continue;
      // Baileys emits the placeholder's chat update so its later reveal has a
      // chat row; do not create or move the visible chat before that reveal.
      const attached = (c as { messages?: { message?: proto.IMessage | null }[] }).messages;
      if (attached?.length && attached.every(item => scheduledPlaceholder(item?.message))) continue;
      if (!isJidGroup(c.id)) {
        const isLid = isLidUser(c.id);
        this.#learn(isLid ? c.id : c.lidJid ?? c.id, c.pnJid ?? (isLid ? undefined : c.id));
      }
      const chat: Chat = { id: this.id(c.id) };
      if (c.locked === true) this.#observeChatLock(c.id, true);
      const name = cleanName(c.name) ?? cleanName(c.displayName);
      if (name) chat.name = name;
      const ts = num(c.conversationTimestamp as never);
      if (ts) chat.ts = ts;
      // Later updates carry increments, which the app counts itself. Only "read" and full lists are absolute.
      if (c.unreadCount === -1) chat.unread = -1;
      else if (full && c.unreadCount != null) chat.unread = Math.max(0, c.unreadCount);
      else if (c.unreadCount === 0) chat.unread = 0;
      // A history row inherits null for whatever it does not mention. Only an own null turns a setting off.
      const has = (key: 'pinned' | 'muteEndTime' | 'ephemeralExpiration') => Object.hasOwn(c, key) && c[key] !== undefined;
      if (has('pinned')) {
        chat.pinned = !!c.pinned;
        if (c.pinned) chat.pinnedAt = pinMillis(c.pinned);
        if (!full) this.#livePins.add(chat.id);
      }
      if (has('muteEndTime')) chat.mutedUntil = muteSeconds(c.muteEndTime as never);
      if (c.archived != null) chat.archived = c.archived;
      if (has('ephemeralExpiration') && this.#store.setExpiry(chat.id, c.ephemeralExpiration ?? 0)) chat.disappearing = c.ephemeralExpiration ?? 0;
      if (full || Object.keys(chat).length > 1) out.push(chat);
    }
    if (out.length) this.#store.push({ event: 'chats', chats: out });
  }

  #rememberChatLock(jid: string) {
    const chat = jidNormalizedUser(jid);
    if (!chat || !(isLidUser(chat) || isPnUser(chat) || isJidGroup(chat))) return;
    for (const id of new Set([chat, this.id(chat)])) {
      if (this.#store.rememberChatLock(id)) this.#store.push({ event: 'chatLock', chat: id });
    }
  }

  #observeChatLock(jid: string, locked: boolean) {
    const chat = this.id(jid);
    if (locked) {
      this.#rememberChatLock(jid);
      if (this.#chatLockAccount) this.#observedChatLocks.add(chat);
    } else {
      // This is no longer current positive evidence. The desktop protection stays.
      this.#observedChatLocks.delete(chat);
    }
  }

  chatLockState({ account, chat }: Methods['chatLockState']['params']): Methods['chatLockState']['result'] {
    const sock = this.#sock;
    if (sock?.getStatus() !== 'open' || !sock.user?.id ||
        typeof account !== 'string' || typeof chat !== 'string' ||
        this.#chatLockAccount !== this.id(sock.user.id) ||
        this.id(sock.user.id) !== this.id(account)) return 'unknown';
    const id = this.id(chat);
    if (!(isLidUser(id) || isPnUser(id) || isJidGroup(id))) return 'unknown';
    return this.#observedChatLocks.has(id) ? 'locked' : 'unknown';
  }

  #contacts(contacts: Partial<WAContact>[]) {
    const out: Contact[] = [];
    const available: Chat[] = [];
    for (const c of contacts) {
      if (!c.id || isJidGroup(c.id)) continue;
      const isLid = isLidUser(c.id);
      this.#learn(isLid ? c.id : c.lid ?? c.id, c.phoneNumber ?? (isLid ? undefined : c.id));
      const id = this.id(c.id);
      // Contact.name is the saved name and notify is the peer's push name.
      // verifiedName belongs to a business profile, so it is never a saved name.
      const name = cleanName(c.name);
      const notify = cleanName(c.notify);
      const verified = cleanName(c.verifiedName);
      if (name || notify) out.push({ id, ...(name ? { name } : {}), ...(notify ? { notify } : {}) });
      // Only fill the chat's available/business name when no saved name exists.
      if (verified && !name && !isJidBroadcast(c.id) && !isJidNewsletter(c.id)) {
        available.push({ id, name: verified });
      }
    }
    if (out.length) this.#store.push({ event: 'contacts', contacts: out });
    if (available.length) this.#store.push({ event: 'chats', chats: available });
  }

  #groupNames(groups: Partial<GroupMetadata>[]) {
    const chats = groups.flatMap((g): Chat[] => {
      const name = g.id ? cleanName(g.subject) : undefined;
      const changed = !!g.id && 'ephemeralDuration' in g && this.#store.setExpiry(g.id, g.ephemeralDuration ?? 0);
      return name || changed ? [{ id: g.id!, ...(name ? { name } : {}), ...(changed ? { disappearing: g.ephemeralDuration ?? 0 } : {}) }] : [];
    });
    if (chats.length) this.#store.push({ event: 'chats', chats });
  }

  #members(g: GroupMetadata) {
    if (!g.participants?.length) return;
    const people = [...new Set(g.participants.map(p => this.id(p.phoneNumber || p.id)))].sort();
    if (this.#store.setMembers(g.id, createHash('sha1').update(people.join()).digest('base64'))) this.#store.push({ event: 'members', chat: g.id, people });
  }

  // --- connection -----------------------------------------------------------

  configurePreviewProxy(endpoint: unknown) {
    if (this.#proxyAgent || this.#proxyBlocked || this.#sock || this.#opening || this.#closing) {
      throw new Error('Start a new bridge to configure a preview proxy.');
    }
    try {
      this.#proxyAgent = previewProxyAgent(endpoint);
    } catch (error) {
      // A failed configuration must never degrade into a direct connection.
      this.#proxyBlocked = true;
      throw error;
    }
  }

  async accountProof(): Promise<string[] | null> {
    const auth = this.#auth ??= await useSqliteAuthState({ dbPath: join(this.#dir, 'session.db'), driver: 'node:sqlite' })
      .catch(() => { throw new Error('Could not verify the local WhatsApp session.'); });
    const { registered, me } = auth.state.creds;
    if (!registered && !me) return this.#provedAccount = null;
    const ids = this.#accountIds(me);
    if (!ids.length) throw new Error('Could not verify the local WhatsApp session.');
    return this.#provedAccount = ids;
  }

  #accountIds(user?: { id?: string | null; lid?: string | null }): string[] {
    return [...new Set([user?.id, user?.lid].flatMap(jid => {
      const id = jid && jidNormalizedUser(jid);
      return id && /^\d+@(s\.whatsapp\.net|lid)$/.test(id) ? [id] : [];
    }))];
  }

  /** Keep the same snapshot key as the desktop's archive, even if Baileys advertises two own IDs. */
  setFavoriteOwner(owner: string, store?: string) {
    if (!this.#provedAccount?.includes(owner) || (store !== undefined && store !== this.#store.id)) {
      throw new Error('Could not verify the favorites account.');
    }
    this.#favoriteOwner = owner;
    if (store !== undefined) this.#provedStore = store;
  }

  /** Seed verified imported text for quote/edit/react/forward/history operations. */
  async seedRaw({ account, store, rows }: P<'seedRaw'>): R<'seedRaw'> {
    if (typeof account !== 'string' || typeof store !== 'string' || store !== this.#store.id ||
        store !== this.#provedStore || account !== this.#favoriteOwner ||
        !this.#provedAccount?.includes(account)) {
      throw new Error('Could not verify the import account.');
    }
    const sock = this.#live();
    if (this.#sock !== sock || this.#rejectedSocket === sock) throw new Error('offline');
    const ids = this.#accountIds(sock.user);
    if (!ids.includes(account) || !ids.some(id => this.#provedAccount?.includes(id))) {
      throw new Error('Could not verify the import account.');
    }
    if (!Array.isArray(rows) || rows.length > MAX_RAW_BATCH_ROWS) throw new Error('Invalid raw seed batch.');
    let total = 0;
    const decoded: { chat: string; id: string; ts: number; body: Uint8Array }[] = [];
    for (const row of rows) {
      if (typeof row !== 'object' || row === null) throw new Error('Invalid raw seed row.');
      const { chat, id, ts, body } = row as { chat?: unknown; id?: unknown; ts?: unknown; body?: unknown };
      if (typeof chat !== 'string' || chat.length > 128 || !DIRECT_PHONE_JID.test(chat) ||
          typeof id !== 'string' || !id.length || id.length > 512 ||
          typeof ts !== 'number' || !Number.isSafeInteger(ts) || ts <= 0) {
        throw new Error('Invalid raw seed row.');
      }
      const bytes = seedBody(body);
      if (!bytes) throw new Error('Invalid raw seed row.');
      total += bytes.length;
      if (total > MAX_RAW_BATCH_BYTES) throw new Error('Raw seed batch is too large.');
      decoded.push({ chat, id, ts, body: bytes });
    }
    return this.#store.seedRaw(decoded);
  }

  #favoritesAccount(sock: WASocket): string | undefined {
    if (this.#sock !== sock || this.#rejectedSocket === sock) return undefined;
    const ids = this.#accountIds(sock.user ?? sock.authState?.creds?.me);
    if (this.#provedAccount && !ids.some(id => this.#provedAccount?.includes(id))) return undefined;
    return this.#favoriteOwner ?? ids[0];
  }

  #favoriteAvailability(sock: WASocket) {
    const account = this.#favoritesAccount(sock);
    if (!account || sock.getStatus() !== 'open' ||
        typeof (sock as unknown as FavoritesSocket).setFavorites !== 'function') return;
    const available = !this.#favoriteWrite && this.#store.chatFavorites(account) !== undefined;
    this.#emit({ event: 'favoriteChatsAvailable', account, available });
  }

  #stickerSyncAccount(sock: WASocket): string | undefined {
    if (this.#closing || this.#provedAccount === null) return undefined;
    return this.#favoritesAccount(sock);
  }

  async setChatFavorite({ account, chat, favorite }: P<'setChatFavorite'>): R<'setChatFavorite'> {
    if (!favoriteJid(chat) || typeof favorite !== 'boolean') throw new Error('Invalid favorite chat.');
    const sock = this.#live();
    const api = sock as unknown as FavoritesSocket;
    if (typeof api.setFavorites !== 'function') throw new Error('Favorite chat sync is unavailable.');
    if (!account || this.#favoritesAccount(sock) !== account) throw new Error('Could not verify the favorites account.');
    if (this.#closing || this.#favoriteWrite) throw new Error('Favorite chat changes are temporarily unavailable.');
    // Baileys can commit app-state before releasing its event buffer. A list
    // held back there would not trip setFavorites' remote-change guard.
    if (sock.ev.isBuffering?.()) throw new Error('Wait for WhatsApp to finish syncing before changing favorites.');
    const current = this.#store.chatFavorites(account);
    if (current === undefined) throw new Error('Change the favorite chats on your phone once to refresh the list.');
    const key = this.id(chat);
    const others = current.filter(id => this.id(id) !== key);
    if ((others.length !== current.length) === favorite) return null;
    const next = favorite ? [...current, key] : others;
    if (next.length > MAX_CHAT_FAVORITES) throw new Error('At most 100 chats can be favorited.');

    // Leave the old list readable on desktop, but never write from it again unless
    // Baileys supplies another authoritative list, including after interruption.
    this.#store.invalidateChatFavorites(account);
    this.#favoriteWrite = account;
    this.#favoriteAvailability(sock);
    const connection = this.#statusConnection;
    try {
      await api.setFavorites(next);
      this.#checkStatusSocket(sock, connection);
      if (this.#favoritesAccount(sock) !== account) throw new Error('Could not verify the favorites account.');
      // Upstream returns before its own favorites.update may be released.
      // The unavailable state and unchanged desktop list last until that event.
      return null;
    } catch (error) {
      if ((error as { output?: { statusCode?: number } } | null)?.output?.statusCode === 409) {
        throw new Error('Favorite chats changed on your phone. Try again with the updated list.');
      }
      this.#store.invalidateChatFavorites(account);
      throw error;
    } finally {
      this.#favoriteWrite = undefined;
      if (this.#sock) this.#favoriteAvailability(this.#sock);
    }
  }

  async connect(): R<'connect'> {
    if (this.#closing) throw new Error('offline');
    if (!this.#sock) await this.#open();
    if (this.#closing) throw new Error('offline');
    const sock = this.#sock;
    if (!sock) return null;
    const s = sock.getStatus();
    if (s === 'idle' || s === 'closed') this.#start();
    return null;
  }

  #start() {
    // Failures also arrive as connection.update, where they are reported.
    this.#sock?.connect().catch(e => log('info', 'connect attempt ended', e));
  }

  async #open() {
    if (this.#opening) return this.#opening;
    const opening = this.#doOpen().finally(() => { if (this.#opening === opening) this.#opening = undefined; });
    this.#opening = opening;
    return opening;
  }

  async #doOpen() {
    // A connect can follow an unlink while the previous session is still being deleted.
    await this.#forgetting;
    if (this.#sock) return;
    if (this.#proxyBlocked) throw new Error('Preview proxy configuration failed.');
    mkdirSync(this.#dir, { recursive: true });
    this.#auth ??= await useSqliteAuthState({ dbPath: join(this.#dir, 'session.db'), driver: 'node:sqlite' });
    if (this.#sock || this.#closing) return;
    const auth = this.#auth;
    // Existing mappings must be learned before history/live events from this socket.
    await this.#loadStoredAliases(auth.state.keys as unknown as LidMappingKeys);
    if (this.#sock || this.#closing) return;
    const proxy = this.#proxyAgent;
    const sock = makeWASocket({
      auth: { creds: auth.state.creds, keys: makeCacheableSignalKeyStore(auth.state.keys, waLogger) },
      autoConnect: false,
      reconnect: reconnectDelay,
      logger: waLogger,
      browser: Browsers.appropriate('Desktop'),
      markOnlineOnConnect: false,
      emitOwnEvents: true,
      syncFullHistory: false,
      // Startup queries are coordinated by this bridge in #startup; letting
      // Baileys run them too duplicated the blocklist and privacy reads.
      fireInitQueries: false,
      recentMessageCache: undefined,
      scheduledMessageCache: createScheduledMessageCache(this.#store),
      cachedGroupMetadata: async jid => this.#groups.get(jid),
      getMessage: async key => this.#scopedRaw(key.remoteJid, key.id)?.message ?? undefined,
      ...(proxy ? { agent: proxy, fetchAgent: proxy, options: { agent: proxy } } : {}),
    });
    this.attach(sock, auth.saveCreds);
  }

  /** Separate from `#open` so tests can drive a socket that never connects. */
  attach(sock: WASocket, saveCreds: () => Promise<void>) {
    if (this.#proxyBlocked) throw new Error('Preview proxy configuration failed.');
    const oldCalls = this.#calls;
    this.#calls = undefined;
    if (oldCalls) void oldCalls.destroy().catch(e => log('warn', 'closing old calls', e));
    this.#unconfirmable();
    this.#clientRuns.clear();
    this.#clientWaiters.clear();
    this.#sock = sock;
    this.#lidLookups.clear();
    // Direct attach callers (and tests) may not go through #open's async auth
    // read, so load persisted pairs synchronously before any socket event.
    this.#applyStoredAliases(readLidAliasesFromSqlite(this.#dir));
    this.#clearLinkPreviews();
    this.#observedChatLocks.clear();
    this.#livePins.clear();
    this.#chatLockAccount = undefined;
    this.#statusPrivacy = undefined;
    this.#statusContacts.clear();
    this.#statusConnection++;
    this.#privacy = undefined;
    this.#privacyFetch = undefined;
    this.#timerSock = undefined;
    this.#timerAt = 0;
    this.#disappearingFetch = undefined;
    this.#usernameFetch = undefined;
    if (sock.user?.id) this.#me = sock.user.id;
    // A real Baileys socket can carry calls. Minimal stand-ins in tests may not.
    const capable = sock as unknown as { setCallStanzaHandler?: unknown; signalRepository?: { lidMapping?: unknown }; ws?: unknown };
    if (!this.#proxyAgent && typeof capable.setCallStanzaHandler === 'function' && capable.signalRepository?.lidMapping && capable.ws) {
      try {
        this.#calls = new CallCenter(voipManager(sock), {
          emit: this.#emit, id: this.id,
          owns: jid => this.#groupOwnIds(sock).some(own => this.id(own) === this.id(jid)),
        });
      } catch (e) {
        log('warn', 'preparing calls', e);
      }
    }
    const rejectIdentity = () => {
      this.#rejectedSocket = sock;
      this.#emit({ event: 'connection', state: 'open' });
    };
    const matchesProof = (ids: string[]) =>
      !this.#provedAccount || ids.some(id => this.#provedAccount?.includes(id));
    const on: WASocket['ev']['on'] = (name, handler) =>
      sock.ev.on(name, arg => {
        if (this.#sock !== sock || this.#rejectedSocket === sock) return;
        try { handler(arg) } catch (e) { log('error', `handling ${String(name)}`, e) }
      });

    const favorites = sock as unknown as FavoritesSocket;
    if (typeof favorites.setFavorites === 'function') {
      favorites.ev.on('favorites.update', value => {
        const account = this.#favoriteClosing?.sock === sock
          ? this.#favoriteClosing.account : this.#favoritesAccount(sock);
        if (!account) return;
        try {
          const ids = (value as { ids?: unknown } | null)?.ids;
          if (!Array.isArray(ids) || ids.length > MAX_CHAT_FAVORITES ||
              !Array.from(ids).every(favoriteJid) || new Set(ids).size !== ids.length) {
            this.#store.invalidateChatFavorites(account);
          } else {
            this.#store.saveChatFavorites(account, ids);
            if (!this.#closing) this.#flush();
          }
        } catch (e) {
          this.#store.invalidateChatFavorites(account);
          log('error', 'saving favorite chats', e);
        }
        this.#favoriteAvailability(sock);
      });
    } else {
      const account = this.#favoritesAccount(sock);
      if (account) this.#store.invalidateChatFavorites(account);
    }

    // Candidate upstream Baileys app-state events; pinned 7.3.1 emits neither.
    // The wrapper above scopes them to this live, non-rejected socket.
    const stickerEvents = on as (name: 'stickers.favorite' | 'stickers.remove-recent', handler: (value: unknown) => void) => void;
    stickerEvents('stickers.favorite', value => {
      const account = this.#stickerSyncAccount(sock);
      const event = stickerFavoriteSync(value);
      if (!account || !event) return;
      this.#emit({ event: 'stickerFavorite', account, hash: event.hash, favorite: event.favorite });
    });
    stickerEvents('stickers.remove-recent', value => {
      const account = this.#stickerSyncAccount(sock);
      const event = stickerRecentRemovedSync(value);
      if (!account || !event) return;
      this.#emit({ event: 'stickerRecentRemoved', account, hash: event.hash,
        ...(event.lastStickerSentTs !== undefined ? { lastStickerSentTs: event.lastStickerSentTs } : {}) });
    });

    on('creds.update', update => {
      const ids = this.#accountIds(sock.authState?.creds?.me);
      if (ids.length && !matchesProof(ids)) return rejectIdentity();
      saveCreds().catch(e => log('error', 'saving session', e));
      // Counted once the first sync after linking is over.
      if (update.accountSyncCounter) this.#backfillPins(sock).catch(e => log('warn', 'reading pinned chats', e));
    });

    on('connection.update', u => {
      if (u.qr) this.#emit({ event: 'connection', state: 'pairing', qr: u.qr });
      else if (u.connection === 'connecting') {
        this.#clearLinkPreviews();
        this.#chatLockAccount = undefined;
        this.#observedChatLocks.clear();
        this.#emit({ event: 'connection', state: 'connecting' });
      }
      else if (u.connection === 'open') {
        if (this.#provedAccount !== undefined) {
          const ids = this.#accountIds(sock.user);
          if (!ids.length || !matchesProof(ids)) return rejectIdentity();
          this.#provedAccount ??= ids;
        }
        this.#observedChatLocks.clear();
        this.#chatLockAccount = undefined;
        if (sock.user) {
          this.#learn(sock.user.lid, sock.user.id);
          this.#me = sock.user.id;
          this.#chatLockAccount = this.id(sock.user.id);
        }
        // Presence subscriptions do not survive a reconnect; the app asks again on open.
        this.#watchedAt.clear();
        this.#presence.clear();
        this.#presenceSent.clear();
        this.#announce(sock);
        const favoritesAccount = this.#favoritesAccount(sock);
        if (favoritesAccount && typeof favorites.setFavorites !== 'function') {
          this.#store.invalidateChatFavorites(favoritesAccount);
        }
        this.#favoriteAvailability(sock);
        const previewsDisabled = this.#proxyAgent ? true : this.#linkPreviewsDisabled;
        if (previewsDisabled !== undefined) {
          this.#emit({ event: 'linkPreviewsDisabled', disabled: previewsDisabled });
        }
        this.#privacy = undefined;
        this.#privacyFetch = undefined;
        this.#timerSock = undefined;
        this.#timerAt = 0;
        this.#disappearingFetch = undefined;
        this.#usernameFetch = undefined;
        this.#refreshNames(sock).catch(e => log('warn', 'refreshing names', e));
        this.#loadGroups(sock).catch(e => log('warn', 'loading groups', e));
        this.#startup(sock).catch(e => log('warn', 'loading startup settings', e));
        this.#backfill().catch(e => log('warn', 'reading stored messages', e));
        this.#backfillExpiry(sock).catch(e => log('warn', 'recovering message expiry', e));
        this.#backfillPins(sock).catch(e => log('warn', 'reading pinned chats', e));
        this.#backfillMotion(sock).catch(e => log('warn', 'recovering motion photos', e));
        this.#backfillHd(sock).catch(e => log('warn', 'removing duplicate HD copies', e));
        this.#backfillScheduled(sock).catch(e => log('warn', 'removing hidden scheduled placeholders', e));
      } else if (u.connection === 'close') {
        this.#clearLinkPreviews();
        this.#observedChatLocks.clear();
        this.#chatLockAccount = undefined;
        this.#unconfirmable();
        this.#statusPrivacy = undefined;
        this.#statusContacts.clear();
        this.#statusConnection++;
        this.#presence.clear();
        this.#presenceSent.clear();
        this.#watchedAt.clear();
        this.#privacy = undefined;
        this.#privacyFetch = undefined;
        this.#timerSock = undefined;
        this.#timerAt = 0;
        this.#disappearingFetch = undefined;
        this.#usernameFetch = undefined;
        const err = u.lastDisconnect?.error as (Error & { output?: { statusCode?: number } }) | undefined;
        const code = err?.output?.statusCode;
        if (code === DisconnectReason.restartRequired) return;
        if (code === DisconnectReason.loggedOut) void this.#forget().catch(e => log('error', 'forgetting session', e));
        else this.#emit({
          event: 'connection', state: code === DisconnectReason.connectionReplaced ? 'replaced' : 'offline',
          detail: this.#proxyAgent ? 'Preview proxy connection ended.' : err?.message ?? '',
        });
      }
    });

    on('messaging-history.set', h => {
      const onDemand = h.syncType === proto.HistorySync.HistorySyncType.ON_DEMAND;
      // Only the bootstrap, recent and full chunks carry the initial chat
      // history. Status, push-name and non-blocking chunks arrive on ordinary
      // reconnects without progress and must not restart the sync banner.
      const chatHistory = h.syncType === proto.HistorySync.HistorySyncType.INITIAL_BOOTSTRAP
        || h.syncType === proto.HistorySync.HistorySyncType.RECENT
        || h.syncType === proto.HistorySync.HistorySyncType.FULL;
      if (!onDemand) {
        if (h.progress != null) this.#emit({ event: 'history', progress: h.progress });
        else if (chatHistory) this.#emit({ event: 'history', progress: null });
      }
      this.#commit(() => {
        for (const m of h.lidPnMappings ?? []) this.#learn(m.lid, m.pn);
        // File lock evidence before chat/contact rows that can make a chat visible.
        if (!onDemand) {
          for (const chat of h.chats) {
            if (chat.id && chat.locked === true) this.#observeChatLock(chat.id, true);
          }
        }
        this.#contacts(h.contacts);
        // An older page must not replace the current inbox timestamp or unread state.
        if (!onDemand) this.#chats(h.chats, true);
        for (let i = 0; i < h.messages.length; i += 200) {
          const messages = this.#take(h.messages.slice(i, i + 200), 'history');
          if (messages.length) this.#store.push({ event: 'messages', messages, origin: 'history' });
        }
        this.#embeddedReactions(h.messages, sock, true);
        this.#publishPolls(h.messages);
      });
      if (onDemand && h.peerDataRequestSessionId) {
        this.#emit({ event: 'historyPage', requestId: h.peerDataRequestSessionId });
      }
    });

    on('lid-mapping.update', m => this.#commit(() => this.#learn(m.lid, m.pn)));
    on('settings.update', setting => {
      if (setting.setting === 'statusPrivacy') this.#statusPrivacy = setting.value;
      if (setting.setting === 'disableLinkPreviews' && !this.#proxyAgent) {
        // Silence and an omitted protobuf field do not grant permission.
        const disabled = setting.value?.isPreviewsDisabled;
        this.#linkPreviewsDisabled = typeof disabled === 'boolean' ? disabled : undefined;
        if (sock.getStatus() === 'open') {
          this.#emit({ event: 'linkPreviewsDisabled', disabled: this.#linkPreviewsDisabled !== false });
        }
      }
    });
    on('chats.upsert', c => this.#commit(() => this.#chats(c, true)));
    on('chats.update', c => this.#commit(() => this.#chats(c as Partial<WAChat>[], false)));
    on('chats.lock', ({ id, locked }) => {
      // 7.3.1 coerces an omitted lock value to false and emits no mutation timestamp.
      if (id) this.#commit(() => this.#observeChatLock(id, locked === true));
    });
    on('chats.delete', ids => this.#commit(() => ids.forEach(c => this.#store.push({ event: 'chatGone', chat: this.id(c) }))));
    // The npm declarations predate this event. The same socket guard applies.
    (on as (name: 'chats.clear', handler: (value: RemoteClear) => void) => void)(
      'chats.clear', value => this.#remoteClear(sock, value),
    );
    on('blocklist.update', b => this.#commit(() => this.#store.push({ event: 'chats', chats: b.blocklist.map(c => ({ id: this.id(c), blocked: b.type === 'add' })) })));
    on('contacts.upsert', contacts => this.#commit(() => {
      this.#contacts(contacts);
      // The app-state contact action is distinct from history's conversation
      // names, which also include people outside the address book.
      for (const c of contacts) {
        if (c.id && cleanName(c.name) && c.name !== c.username) this.#statusContacts.add(jidNormalizedUser(c.id));
      }
    }));
    on('contacts.update', contacts => {
      this.#commit(() => this.#contacts(contacts));
      for (const c of contacts) {
        if (c.id && Object.hasOwn(c, 'name') && !cleanName(c.name)) {
          for (const known of this.#statusContacts) {
            if (this.id(known) === this.id(c.id)) this.#statusContacts.delete(known);
          }
        }
        if (c.id && c.imgUrl !== undefined) this.#pictureChanged(this.id(c.id), c.imgUrl === 'removed' || c.imgUrl === null);
      }
    });
    on('groups.upsert', g => this.#commit(() => { g.forEach(x => this.#groups.set(x.id, x)); this.#groupNames(g) }));
    on('groups.update', g => {
      this.#commit(() => { g.forEach(x => x.id && this.#groups.delete(x.id)); this.#groupNames(g); });
      for (const x of g) if (groupId(x.id)) this.#emit({ event: 'groupChanged', chat: x.id });
    });
    on('group-participants.update', g => {
      this.#groups.delete(g.id);
      if (!groupId(g.id)) return;
      const own = this.#groupOwnIds(sock).map(this.id);
      const self = (g.participants ?? []).some(p => memberIds(p).some(id => own.includes(this.id(id))));
      this.#emit({ event: 'groupChanged', chat: g.id,
        ...(self && g.action === 'remove' ? { left: true } : {}),
        ...(self && g.action === 'add' ? { rejoined: true } : {}),
      });
    });

    on('messages.upsert', u => this.#commit(() => {
      const statusConnection = this.#statusConnection;
      for (const m of u.messages) {
        if (m.key.fromMe && normalizeMessageContent(m.message)?.protocolMessage?.historySyncNotification) {
          void statusHistory(m, () => sock.getMediaHost()).then(posts => {
            if (posts.length && this.#currentStatusSocket(sock, statusConnection)) {
              this.#commit(() => { this.#take(posts) });
            }
          }).catch(e => log('warn', 'reading status history', e));
          void inlineCallHistory(m).then(records => {
            if (!records.length || this.#sock !== sock || sock.getStatus() !== 'open') return;
            this.#commit(() => {
              const own = new Set(this.#groupOwnIds(sock).map(this.id));
              const entries = records.flatMap(record => {
                const call = callHistoryRecord(record, this.id, id => own.has(this.id(id)));
                return call ? [call] : [];
              });
              for (let i = 0; i < entries.length; i += 200) {
                this.#store.push({ event: 'callHistory', entries: entries.slice(i, i + 200), backfill: true });
              }
            });
          }).catch(e => log('warn', 'reading inline call history', e));
        }
      }
      const messages = this.#take(u.messages, u.type === 'notify' ? 'live' : 'offline');
      for (const m of messages) {
        if (!m.fromMe && this.#presence.get(m.chat)?.typing.delete(m.sender || m.chat)) {
          this.#publishPresence(m.chat, true);
        }
      }
      if (messages.length) this.#store.push({ event: 'messages', messages, origin: u.type === 'notify' ? 'live' : 'offline' });
      this.#embeddedReactions(u.messages, sock, true);
      this.#publishPolls(u.messages);
    }));

    on('messages.update', list => this.#commit(() => {
      const updates: { chat: string; id: string; status: 0 | 1 | 2 | 3 | 4 }[] = [];
      for (const { key, update } of list) {
        if (key.remoteJid === STATUS_CHAT) {
          const ts = num(update.messageTimestamp) || undefined;
          if (key.fromMe && key.id && (update.status ?? 0) >= 2) {
            const attempt = this.#statusAttempt(sock, key.id);
            if (attempt) {
              if (update.message) this.#confirmClient(attempt, undefined, ts);
              else this.#confirmStatusAttempt(attempt, undefined, ts);
            }
          }
          if (key.id && update.message === null && update.messageStubType === proto.WebMessageInfo.StubType.REVOKE) {
            this.#revokeStatus(key.id, key);
          } else if (update.message && !(key.fromMe && key.id && this.#unconfirmed.has(key.id))) {
            const attempt = key.fromMe && key.id ? this.#statusAttempt(sock, key.id) : undefined;
            if (!attempt || attempt.state === 'confirmed' || (update.status ?? 0) >= 2) {
              const post = this.#recordStatus({ ...update, key } as WAMessage);
              if (post) this.#store.push({ event: 'statusPosts', posts: [post] });
              else if (key.fromMe && key.id) {
                const saved = this.#statusAttempt(sock, key.id);
                if (saved?.state === 'confirmed') this.#recoverStatus(saved);
              }
            }
          }
          continue;
        }
        const chat = this.#chatOf(key);
        if (!chat || !key.id) continue;
        // A receipt proves the server has it, even if its confirmation got lost.
        const attempt = key.fromMe && this.#clientAttempt(sock, chat, key.id);
        if (key.fromMe && (update.status ?? 0) >= 2) {
          if (attempt) this.#confirmClient(attempt, undefined, num(update.messageTimestamp) || undefined);
          else this.#settle(key.id);
        }
        const now = Math.floor(Date.now() / 1000);
        if (this.#store.isExpired(chat, key.id, now)) {
          this.#store.expireMessage(chat, key.id);
          continue;
        }
        if (update.status != null && (!attempt || update.status >= 2 || (attempt.state === 'refused' && update.status === 0))) {
          updates.push({ chat, id: key.id, status: status(update.status) });
        }
        if (this.#store.isCleared(chat, key.id)) continue;
        if (update.starred != null) this.#recordStar(chat, key.id, update.starred);
        const edited = normalizeMessageContent(update.message)?.editedMessage?.message ?? update.message?.editedMessage?.message;
        if (edited) {
          this.#store.dropMotion(chat, key.id);
          const original = this.#scopedRaw(chat, key.id);
          if (!original || originalGroupInvite(original) || interactiveButtons(original.message).length) {
            this.#store.blockQuote(chat, key.id);
          }
          const b = body(edited);
          this.#store.push({ event: 'edit', chat, id: key.id, text: b?.text ?? '', mentions: mentions(b?.context, this.id, chat, b?.text) ?? [] });
        }
        else if (update.message) {
          // A message that could not be read at first and has now arrived.
          const old = this.#raw(chat, key.id);
          const messages = this.#take([{ ...old, ...update, key } as WAMessage]);
          if (messages.length) this.#store.push({ event: 'messages', messages, origin: 'offline' });
          this.#publishPolls([{ ...old, ...update, key } as WAMessage]);
        } else if (update.message === null) {
          if (this.#consumeHiddenScheduled(chat, key.id)) {
            // The placeholder was never shown; drop any legacy cached copy quietly.
            const raw = this.#raw(chat, key.id);
            if (raw && scheduledPlaceholder(raw.message)) this.#store.dropMessage(chat, key.id);
          } else {
            this.#markDeleted(chat, key.id);
            const revoked = update.messageStubType === proto.WebMessageInfo.StubType.REVOKE;
            this.#store.push({ event: 'delete', chat, id: key.id, ...(revoked ? { reason: 'revoke' as const } : {}) });
          }
        } else if (update.keepInChat) {
          const old = this.#raw(chat, key.id);
          if (old) {
            const messages = this.#take([{ ...old, keepInChat: update.keepInChat }]);
            if (messages.length) this.#store.push({ event: 'messages', messages, origin: 'history' });
          }
        }
        if (update.pollUpdates?.length) {
          const poll = textPoll(this.#scopedRaw(chat, key.id)?.message);
          if (poll && this.#pollUpdates(chat, key.id, poll, update.pollUpdates)) this.#publishPoll(this.id(chat), key.id, poll);
        }
      }
      if (updates.length) this.#store.push({ event: 'status', updates });
    }));

    on('message-receipt.update', list => this.#commit(() => {
      const receipts: Receipt[] = [];
      const updates = list.flatMap(({ key, receipt }) => {
        if (key.remoteJid === STATUS_CHAT) {
          if (!key.id || !key.fromMe) return [];
          const attempt = this.#statusAttempt(sock, key.id);
          if (!attempt) return [];
          const seen = this.#receipt(STATUS_CHAT, key.id, receipt);
          if (!seen) return [];
          this.#confirmStatusAttempt(attempt, undefined, seen.delivered ?? seen.read ?? seen.played);
          return [];
        }
        const chat = this.#chatOf(key);
        if (!chat || !key.id || !key.fromMe) return [];
        const attempt = this.#clientAttempt(sock, chat, key.id);
        const seen = this.#receipt(chat, key.id, receipt);
        if (attempt) {
          if (!seen) return [];
          this.#confirmClient(attempt);
        } else this.#settle(key.id);
        if (seen) receipts.push(seen);
        // A group's ticks wait for everyone, which the app counts from the receipts.
        if (isJidGroup(chat)) return [];
        return [{ chat, id: key.id, status: (num(receipt.readTimestamp as never) || num(receipt.playedTimestamp as never) ? 4 : 3) as 3 | 4 }];
      });
      if (receipts.length) this.#store.push({ event: 'receipts', updates: receipts });
      if (updates.length) this.#store.push({ event: 'status', updates });
    }));

    on('messages.delete', d => {
      if ('all' in d) return;
      this.#commit(() => d.keys.forEach(k => {
        if (k.remoteJid === STATUS_CHAT && k.id) {
          // A delete-for-me sync may omit the original participant.
          this.#dropStatus(k.id);
          return;
        }
        const chat = this.#chatOf(k);
        if (chat && k.id) {
          this.#markDeleted(chat, k.id);
          this.#store.push({ event: 'delete', chat, id: k.id });
        }
      }));
    });

    on('messages.reaction', list => this.#commit(() => {
      for (const { key, reaction } of list) this.#recordReaction(key, reaction.key, reaction.text, sock);
    }));

    // Presence and chatstate stanzas separately, like WhatsApp Web: a paused
    // chatstate only ends typing and never changes online/last-seen by itself.
    const rawWs = (sock as unknown as { ws?: { on?: (event: string, fn: (node: BinaryNode) => void) => void } }).ws;
    if (rawWs && typeof rawWs.on === 'function') {
      rawWs.on('CB:receipt', node => {
        const a = node.attrs;
        if (this.#sock !== sock || a.type !== 'read-self') return;
        const reader = a.recipient === STATUS_CHAT ? a.from : a.from === STATUS_CHAT ? a.participant : undefined;
        if (!reader || this.id(reader) !== this.#ownId(sock)) return;
        const list = getBinaryNodeChild(node, 'list');
        const ids = [a.id, ...(Array.isArray(list?.content) ? list.content.filter(n => n.tag === 'item').map(n => n.attrs.id) : [])];
        this.#commit(() => {
          for (const id of new Set(ids)) {
            if (id) this.#store.push({ event: 'statusViewed', id });
          }
        });
      });
      rawWs.on('CB:success', node => {
        if (this.#sock !== sock) return;
        // WAWebHandleSuccess applies the account's display name before open.
        const name = typeof node.attrs?.display_name === 'string' ? node.attrs.display_name.trim() : '';
        const me = sock.authState?.creds?.me;
        if (name && me && me.name !== name) me.name = name;
      });
      rawWs.on('CB:ack,class:message', ({ attrs }) => {
        if (this.#sock !== sock) return;
        const failure = attrs?.error ? sendRefused(attrs.error) : undefined;
        this.#settle(attrs?.id, failure);
        if (!attrs?.id || attrs.edit || this.#rejectedSocket === sock) return;
        try {
          const code = failure ? (/^\d{1,6}$/.test(attrs.error!) ? attrs.error : 'unknown') : undefined;
          if (!attrs.from || attrs.from === STATUS_CHAT) {
            const attempt = this.#statusAttempt(sock, attrs.id);
            if (attempt) {
              this.#commit(() => { this.#confirmStatusAttempt(attempt, code); });
            }
            if (!attrs.from || attrs.from === STATUS_CHAT) return;
          }
          const chat = this.id(attrs.from);
          const attempt = this.#clientAttempt(sock, chat, attrs.id);
          if (!attempt) return;
          this.#commit(() => {
            if (this.#confirmClient(attempt, code) && !this.#store.isExpired(chat, attrs.id!, Math.floor(Date.now() / 1000))) {
              this.#store.push({ event: 'status', updates: [{ chat, id: attrs.id!, status: failure ? 0 : 2 }] });
            }
          });
        } catch (e) { log('error', 'recording message confirmation', e); }
      });
      for (const [event, chatstate] of [['CB:presence', false], ['CB:chatstate', true]] as const) {
        rawWs.on(event, node => {
          if (this.#sock !== sock) return;
          try {
            this.#presenceNode(chatstate, node, sock);
          } catch (e) {
            log('error', `handling ${event}`, e);
          }
        });
      }
    }
  }

  #presenceNode(chatstate: boolean, node: BinaryNode, sock: WASocket) {
    const jid = node.attrs?.from;
    if (!jid || isJidBroadcast(jid) || isJidNewsletter(jid)) return;
    const participant = node.attrs?.participant || jid;
    // Our own presence is never a status of the other person (notably in groups).
    if (this.#isMe(participant, sock)) return;
    const chat = this.id(jid);
    // In a direct chat there is one person, so key them by the chat id: before
    // a LID/phone alias is known, the participant form could otherwise leave a
    // second, stale entry under the other id next to the real one.
    const who = isJidGroup(jid) ? this.id(participant) : chat;
    let state = this.#presence.get(chat);
    if (!state) {
      state = { people: new Map(), typing: new Map() };
      this.#presence.set(chat, state);
    }
    if (chatstate) {
      const child = Array.isArray(node.content) ? node.content[0] : undefined;
      const type = child?.tag;
      if (type === 'composing' || type === 'recording') {
        state.typing.delete(who);
        state.typing.set(who, { recording: type === 'recording' || child?.attrs?.media === 'audio', at: Date.now() });
      }
      else if (type === 'paused') state.typing.delete(who);
      else return;
    } else {
      const type = node.attrs?.type ?? 'available';
      if (type !== 'available' && type !== 'unavailable') return;
      const online = type === 'available';
      const last = Number(node.attrs?.last);
      const lastSeen = !online && Number.isSafeInteger(last) && last > 0 && last <= Date.now()/1000 + 300 ? last : undefined;
      state.people.set(who, { online, lastSeen, at: Date.now() });
      // Going offline ends that participant's typing state too.
      if (!online) state.typing.delete(who);
    }
    this.#publishPresence(chat, chatstate && state.typing.has(who), node.attrs?.last === 'deny');
  }

  #agePresence() {
    const now = Date.now();
    for (const [chat, state] of this.#presence) {
      let changed = false;
      for (const [who, value] of state.typing) if (now - value.at >= 12000) {
        state.typing.delete(who);
        changed = true;
      }
      for (const [who, value] of state.people) if (now - value.at >= (value.online ? 90000 : 300000)) {
        state.people.delete(who);
        changed = true;
      }
      if (changed) this.#publishPresence(chat, true, !state.people.size);
      if (!state.people.size && !state.typing.size) {
        this.#presence.delete(chat);
        this.#presenceSent.delete(chat);
      }
    }
    for (const [chat, at] of this.#watchedAt) if (now - at > 300000) this.#watchedAt.delete(chat);
  }

  #publishPresence(chat: string, force = false, hidden = false) {
    const state = this.#presence.get(chat)!;
    const people = [...state.people.values()];
    const online = people.some(p => p.online);
    const typing = state.typing.size > 0;
    const lastSeen = online ? 0 : Math.max(0, ...people.map(p => p.lastSeen ?? 0));
    const active = [...state.typing.entries()].at(-1);
    const participant = isJidGroup(chat) ? active?.[0] : undefined;
    const recording = active?.[1].recording;
    const signature = `${online}:${typing}:${lastSeen}:${participant}:${recording}`;
    if (!force && !hidden && this.#presenceSent.get(chat) === signature) return;
    this.#presenceSent.set(chat, signature);
    this.#emit({ event: 'presence', chat, online, typing, ...(lastSeen || hidden ? { lastSeen } : {}),
      ...(recording ? { recording: true } : {}), ...(participant ? { participant } : {}) });
  }

  #announce(sock: WASocket) {
    const me = sock.user;
    const id = this.#provedAccount === undefined
      ? me?.id && this.id(me.id)
      : this.#provedAccount?.[0];
    const user = id ? { id, ...(me?.name ? { name: me.name } : {}), ...(me?.username ? { username: me.username } : {}) } : undefined;
    this.#emit({ event: 'connection', state: 'open', ...(user ? { user } : {}) });
  }

  #clearLinkPreviews() {
    const wasAllowed = this.#linkPreviewsDisabled === false;
    this.#linkPreviewsDisabled = undefined;
    if (wasAllowed) this.#emit({ event: 'linkPreviewsDisabled', disabled: true });
  }

  /**
   * The user-visible part of WhatsApp Web's startup sync: ask once for app
   * properties, privacy, default disappearing timer and the authoritative
   * blocklist. Each helper shares an in-flight read with the account RPC.
   */
  async #startup(sock: WASocket) {
    const warn = (what: string) => (e: unknown) => log('warn', what, e);
    await Promise.all([
      this.#syncAbProps(sock).catch(warn('reading app properties')),
      this.#loadPrivacy(sock, 0).catch(warn('loading privacy settings')),
      this.#loadDisappearingMode(sock, 0).catch(warn('loading disappearing timer')),
      this.#fetchBlocklist(sock).catch(warn('loading blocked contacts')),
    ]);
  }

  /** AB props (`abt`) sync, mirroring Baileys' fetchProps and WhatsApp Web. */
  async #syncAbProps(sock: WASocket): Promise<void> {
    const hash = sock.authState?.creds?.lastPropHash;
    const result = await sock.query({
      tag: 'iq',
      attrs: { to: S_WHATSAPP_NET, xmlns: 'abt', type: 'get' },
      content: [{ tag: 'props', attrs: { protocol: '1', ...(hash ? { hash } : {}) } }],
    });
    if (this.#sock !== sock || sock.getStatus() !== 'open') return;
    const snapshot = parseAbProps(result);
    if (!snapshot) return;
    if (sock.serverProps) Object.assign(sock.serverProps, snapshot.serverProps);
    if (snapshot.hash && sock.authState?.creds) {
      sock.authState.creds.lastPropHash = snapshot.hash;
      sock.ev.emit('creds.update', sock.authState.creds);
    }
  }

  /**
   * Privacy settings are cached for three seconds like WhatsApp Web's account
   * sync. The first read uses the socket cache; an expired cache refreshes
   * from the server instead of trusting Baileys' per-connection snapshot.
   */
  async #loadPrivacy(sock: WASocket, maxAgeMs: number): Promise<Record<string, string>> {
    if (maxAgeMs > 0 && this.#privacy?.sock === sock && Date.now() - this.#privacy.at < maxAgeMs) {
      return this.#privacy.values;
    }
    if (this.#privacyFetch?.sock === sock) return this.#privacyFetch.result;
    const refresh = this.#privacy?.sock === sock;
    const requestedAt = Date.now();
    let pending!: Promise<Record<string, string>>;
    const request = sock.fetchPrivacySettings(refresh).then(raw => Object.fromEntries(
      Object.entries(raw ?? {}).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
    ));
    const result = request.then(values => {
      if (this.#sock === sock && sock.getStatus() === 'open' && this.#privacyFetch?.result === pending) {
        this.#privacy = { sock, values, at: requestedAt };
      }
      return values;
    }).finally(() => {
      if (this.#privacyFetch?.result === pending) this.#privacyFetch = undefined;
    });
    pending = result;
    this.#privacyFetch = { sock, result };
    return result;
  }

  /** WhatsApp Web's direct `disappearing_mode` query for the account default. */
  async #loadDisappearingMode(sock: WASocket, maxAgeMs: number): Promise<number | undefined> {
    if (maxAgeMs > 0 && this.#timerSock === sock && Date.now() - this.#timerAt < maxAgeMs) {
      return this.#timer;
    }
    if (this.#disappearingFetch?.sock === sock) return this.#disappearingFetch.result;
    const requestedAt = Date.now();
    let pending!: Promise<number | undefined>;
    const request = Promise.resolve().then(async () => {
      if (typeof sock.query !== 'function') throw new Error('disappearing mode query unavailable');
      return sock.query({
        tag: 'iq',
        attrs: { to: S_WHATSAPP_NET, xmlns: 'disappearing_mode', type: 'get' },
      });
    }).then(result => {
      const duration = parseDisappearingMode(result);
      if (duration !== undefined && this.#sock === sock && sock.getStatus() === 'open'
          && this.#disappearingFetch?.result === pending) {
        this.#timer = duration;
        this.#timerSock = sock;
        this.#timerAt = requestedAt;
      }
      return duration;
    });
    const result = request.finally(() => {
      if (this.#disappearingFetch?.result === pending) this.#disappearingFetch = undefined;
    });
    pending = result;
    this.#disappearingFetch = { sock, result };
    return result;
  }

  /** Own username is fetched once per link; later updates arrive through sync. */
  async #loadUsername(sock: WASocket): Promise<string | null> {
    if (sock.user?.username !== undefined) return sock.user.username || null;
    if (this.#usernameFetch?.sock === sock) return this.#usernameFetch.result;
    if (this.#store.isDone('username-v1')) return null;
    let pending!: Promise<string | null>;
    const request = sock.getUsername().then(({ username }) => {
      if (this.#sock === sock) this.#store.setDone('username-v1');
      return typeof username === 'string' && username ? username : null;
    });
    const result = request.finally(() => {
      if (this.#usernameFetch?.result === pending) this.#usernameFetch = undefined;
    });
    pending = result;
    this.#usernameFetch = { sock, result };
    return result;
  }

  /**
   * Once per account: reads the saved address book again. Older versions let
   * the masked numbers in WhatsApp's history (+91······18) replace it.
   */
  async #refreshNames(sock: WASocket) {
    const current = () => this.#sock === sock && sock.getStatus() === 'open';
    if (!sock.user?.username) {
      try {
        const username = await this.#loadUsername(sock);
        if (username && current()) this.#announce(sock);
      } catch (e) {
        log('warn', 'reading own username', e);
      }
    }
    if (!current() || this.#store.isDone('names')) return;
    const names = new Map<string, string>();
    for (const { chat, body } of this.#store.directRaw()) {
      const m = proto.WebMessageInfo.decode(body);
      const name = m.key?.fromMe ? undefined : cleanName(m.verifiedBizName);
      if (name) names.set(chat, name);
    }
    if (names.size) this.#commit(() => this.#store.push({ event: 'chats', chats: [...names].map(([id, name]) => ({ id, name })) }));
    // Forgetting the version makes WhatsApp send the whole list, not only changes.
    await sock.authState.keys.set({ 'app-state-sync-version': { critical_unblock_low: null } });
    await sock.resyncAppState(['critical_unblock_low'], false);
    const { critical_unblock_low: got } = await sock.authState.keys.get('app-state-sync-version', ['critical_unblock_low']);
    if (got) this.#store.setDone('names');
  }

  /**
   * Once per account: applies the pins already set in WhatsApp. During the first
   * sync Baileys holds them until history brings the chat under the same id, so
   * they are lost when history was delivered first, or used the chat's other id.
   */
  async #backfillPins(sock: WASocket) {
    const task = 'chat-pins-v1';
    // Before the first sync ends the keys that decrypt the pins may not be here.
    if (this.#readingPins === sock || this.#store.isDone(task) || !sock.authState?.creds?.accountSyncCounter) return;
    this.#readingPins = sock;
    try {
      const pinned = await readPinnedChats(sock, this.#mediaDownloadOptions() as RequestInit);
      const numbers = await sock.signalRepository.lidMapping.getPNsForLIDs([...pinned.keys()].filter(id => isLidUser(id)));
      if (this.#sock !== sock || this.#rejectedSocket === sock || this.#closing) return;
      this.#commit(() => {
        for (const { lid, pn } of numbers ?? []) this.#learn(lid, pn);
        // A LID that matches no number and no messages would only add a nameless second chat.
        const chats = [...pinned].map(([jid, at]) => ({ id: this.id(jid), pinned: at }))
          .filter(({ id }) => !this.#livePins.has(id) && (!isLidUser(id) || this.#store.lastRaw(id).length));
        this.#chats(chats, false);
        this.#store.setDone(task);
      });
    } finally {
      if (this.#readingPins === sock) this.#readingPins = undefined;
    }
  }

  /** Recover older deadlines directly from the original per-message envelopes. */
  async #backfillExpiry(sock: WASocket) {
    const task = 'message-expiry-v1';
    if (this.#store.isDone(task)) return;
    for (let cursor = { chat: '', id: '' }; this.#sock === sock && !this.#closing;) {
      const page = this.#store.rawAfter(cursor.chat, cursor.id, 300);
      if (!page.length) {
        this.#store.setDone(task);
        return;
      }
      const now = Math.floor(Date.now() / 1000);
      this.#commit(() => {
        for (const { chat, id, body: bytes } of page) {
          if (chat === STATUS_CHAT) continue;
          const state = messageEphemeral(proto.WebMessageInfo.decode(bytes) as WAMessage);
          this.#scheduleMessage(this.id(chat), id, state, now);
        }
      });
      cursor = page[page.length - 1]!;
      await new Promise(resolve => setImmediate(resolve));
    }
  }

  /** Upgrade prior outboxes that exposed an associated child as a video.
   * Page through the local store only; each page is safe to replay. */
  async #backfillMotion(sock: WASocket) {
    const task = 'motion-photos-v1';
    if (this.#store.isDone(task)) return;
    for (let cursor = { chat: '', id: '' }; this.#sock === sock && !this.#closing;) {
      const page = this.#store.rawAfter(cursor.chat, cursor.id, 100);
      if (!page.length) {
        this.#store.setDone(task);
        return;
      }
      this.#commit(() => {
        const parents: Message[] = [];
        for (const { chat, id, body: bytes } of page) {
          if (!(isPnUser(chat) || isLidUser(chat) || isJidGroup(chat))) continue;
          const m = proto.WebMessageInfo.decode(bytes) as WAMessage;
          if (m.key.id !== id || !m.key.remoteJid || this.id(m.key.remoteJid) !== this.id(chat)) continue;
          const canonical = this.id(chat);
          const motion = motionChild(m.message);
          if (motion) {
            this.#rememberMotionChild(canonical, m, motion);
            this.#store.hideMotionRaw(chat, id);
            this.#store.push({ event: 'delete', chat: canonical, id });
          } else if (isMotionPhoto(m.message) && this.#motionDeadline(canonical, m) !== false) {
            const dto = message(m, canonical, this.id, sock.user?.id);
            if (dto) parents.push(dto);
          }
        }
        if (parents.length) this.#store.push({ event: 'messages', messages: parents, origin: 'history' });
      });
      cursor = page.at(-1)!;
      await new Promise(resolve => setImmediate(resolve));
    }
  }

  /** Remove stored scheduled-message placeholders that earlier versions showed as unsupported. */
  async #backfillScheduled(sock: WASocket) {
    const task = 'scheduled-messages-v1';
    if (this.#store.isDone(task)) return;
    for (let cursor = { chat: '', id: '' }; this.#sock === sock && !this.#closing;) {
      const page = this.#store.rawAfter(cursor.chat, cursor.id, 100);
      if (!page.length) {
        this.#store.setDone(task);
        return;
      }
      this.#commit(() => {
        for (const { chat, id, body: bytes } of page) {
          if (!(isPnUser(chat) || isLidUser(chat) || isJidGroup(chat))) continue;
          const m = proto.WebMessageInfo.decode(bytes) as WAMessage;
          if (m.key.id !== id || !m.key.remoteJid || this.id(m.key.remoteJid) !== this.id(chat)) continue;
          if (!scheduledPlaceholder(m.message)) continue;
          const canonical = this.id(chat);
          this.#store.dropMessage(chat, id);
          this.#store.push({ event: 'delete', chat: canonical, id, reason: 'placeholder' });
        }
      });
      cursor = page.at(-1)!;
      await new Promise(resolve => setImmediate(resolve));
    }
  }

  /** Remove HD-copy children that earlier versions exposed as separate messages. */
  async #backfillHd(sock: WASocket) {
    const task = 'hd-photos-v1';
    if (this.#store.isDone(task)) return;
    for (let cursor = { chat: '', id: '' }; this.#sock === sock && !this.#closing;) {
      const page = this.#store.rawAfter(cursor.chat, cursor.id, 100);
      if (!page.length) {
        this.#store.setDone(task);
        return;
      }
      this.#commit(() => {
        for (const { chat, id, body: bytes } of page) {
          if (!(isPnUser(chat) || isLidUser(chat) || isJidGroup(chat))) continue;
          const m = proto.WebMessageInfo.decode(bytes) as WAMessage;
          if (m.key.id !== id || !m.key.remoteJid || this.id(m.key.remoteJid) !== this.id(chat)) continue;
          if (!hdChild(m.message)) continue;
          const canonical = this.id(chat);
          this.#store.dropMessage(chat, id);
          this.#store.push({ event: 'delete', chat: canonical, id });
        }
      });
      cursor = page.at(-1)!;
      await new Promise(resolve => setImmediate(resolve));
    }
  }

  /** Once per account: what older versions left out of messages they stored. */
  async #backfill() {
    if (this.#store.isDone('context7')) return;
    const newest = new Map<string, { ts: number; seconds: number }>();
    for (let at = { chat: '', id: '' }; ;) {
      const page = this.#store.rawAfter(at.chat, at.id, 300);
      if (this.#closing) return;
      if (!page.length) break;
      const messages: { chat: string; id: string; count: number }[] = [];
      const hidden: { chat: string; id: string }[] = [];
      const albums: { chat: string; id: string; album?: string; albumIndex?: number }[] = [];
      const previews: { chat: string; id: string; thumb?: string; link?: Link }[] = [];
      const mentioned: { chat: string; id: string; mentions: NonNullable<Message['mentions']> }[] = [];
      const waveforms: { chat: string; id: string; waveform: string }[] = [];
      const receipts: Receipt[] = [];
      for (const { chat, id, ts, body: bytes } of page) {
        if (chat === STATUS_CHAT) continue;
        const stored = proto.WebMessageInfo.decode(bytes);
        const content = stored.message;
        if (hdChild(content)) continue;
        receipts.push(...this.#receipts(chat, stored));
        const b = body(content);
        if (!b) continue;
        if (b.media?.waveform) waveforms.push({ chat, id, waveform: b.media.waveform });
        if (b.kind === 'viewOnce') hidden.push({ chat, id });
        const seen = preview(content);
        if (seen.thumb || seen.link) previews.push({ chat, id, ...seen });
        const parent = album(content);
        if (parent) albums.push({ chat, id, album: parent, albumIndex: albumIndex(content) });
        else if (b.kind === 'album') albums.push({ chat, id });
        const count = forwarded(b.context);
        if (count) messages.push({ chat, id, count });
        const people = mentions(b.context, this.id);
        if (people) mentioned.push({ chat, id, mentions: people });
        if (ts >= (newest.get(chat)?.ts ?? 0)) newest.set(chat, { ts, seconds: b.context?.expiration ?? 0 });
      }
      if (receipts.length) this.#commit(() => this.#store.push({ event: 'receipts', updates: receipts }));
      if (messages.length || hidden.length || albums.length || previews.length || mentioned.length || waveforms.length) {
        this.#commit(() => this.#store.push({ event: 'forwarded', messages, viewOnce: hidden, albums, previews, mentions: mentioned, waveforms }));
      }
      at = page[page.length - 1]!;
      await new Promise(r => setImmediate(r));
    }
    this.#commit(() => {
      // Groups say so themselves, see #groupNames.
      const chats = [...newest].filter(([id, { seconds }]) => !isJidGroup(id) && this.#store.setExpiry(id, seconds)).map(([id, { seconds }]) => ({ id, disappearing: seconds }));
      if (chats.length) this.#store.push({ event: 'chats', chats });
      this.#store.setDone('context7');
    });
  }

  async #loadGroups(sock: WASocket) {
    const groups = Object.values(await sock.groupFetchAllParticipating());
    if (this.#sock !== sock || sock.getStatus() !== 'open') return;
    this.#commit(() => {
      this.#groups.clear();
      for (const g of groups) this.#groups.set(g.id, g);
      this.#groupNames(groups);
      groups.forEach(g => this.#members(g));
    });
  }

  /** The phone unlinked this device (or the user logged out): the session is useless, so start clean and offer a new code. */
  #forget(): Promise<void> {
    if (this.#forgetting) return this.#forgetting;
    const [sock, auth, calls] = [this.#sock, this.#auth, this.#calls];
    this.#unconfirmable();
    this.#clientRuns.clear();
    this.#clientWaiters.clear();
    this.#sock = undefined;
    this.#clearLinkPreviews();
    this.#statusPrivacy = undefined;
    this.#statusContacts.clear();
    this.#presence.clear();
    this.#presenceSent.clear();
    this.#watchedAt.clear();
    this.#auth = undefined;
    this.#calls = undefined;
    this.#me = undefined;
    this.#favoriteOwner = undefined;
    this.#provedStore = undefined;
    this.#groups.clear();
    this.#reactions.clear();
    this.#hiddenScheduled.clear();
    this.#business.clear();
    this.#invalidating.clear();
    this.#timer = 0;
    this.#privacy = undefined;
    this.#privacyFetch = undefined;
    this.#timerSock = undefined;
    this.#timerAt = 0;
    this.#disappearingFetch = undefined;
    this.#usernameFetch = undefined;
    const photos = this.#resetProfilePhotos();
    const done = (async () => {
      await calls?.destroy().catch(e => log('warn', 'closing calls', e));
      await sock?.destroy().catch(e => log('warn', 'destroying session socket', e));
      try { auth?.close(); } catch (e) { log('warn', 'closing session store', e); }
      try { this.#store.wipe(); } catch (e) { log('error', 'wiping store', e); }
      await photos;
      for (const suffix of ['', '-wal', '-shm']) {
        try { rmSync(join(this.#dir, `session.db${suffix}`), { force: true }); }
        catch (e) { log('warn', `removing session.db${suffix}`, e); }
      }
      this.#emit({ event: 'connection', state: 'unlinked' });
      if (this.#provedAccount !== undefined) this.#provedAccount = null;
    })();
    const pending = done.finally(() => { if (this.#forgetting === pending) this.#forgetting = undefined; });
    this.#forgetting = pending;
    return pending;
  }

  #live(): WASocket {
    const s = this.#sock;
    if (!s || s.getStatus() !== 'open') throw new Error('offline');
    return s;
  }

  #currentStatusSocket(sock: WASocket, connection: number): boolean {
    return this.#sock === sock && this.#rejectedSocket !== sock
      && this.#statusConnection === connection && sock.getStatus() === 'open'
      && (this.#provedAccount === undefined
        || this.#accountIds(sock.user).some(id => this.#provedAccount?.includes(id)));
  }

  #checkStatusSocket(sock: WASocket, connection: number) {
    if (!this.#currentStatusSocket(sock, connection)) throw new Error('offline');
  }

  async #statusPrep(params: P<'postStatus'>, sock: WASocket, connection: number) {
    this.#checkStatusSocket(sock, connection);
    const self = this.#ownId(sock);
    if (!self) throw new Error('offline');
    const own = () => new Set([this.id(self), this.id(sock.user?.id ?? self), this.id(sock.user?.lid ?? self)]);
    // Refuse before uploading if we already know the audience is unavailable.
    statusAudience(this.#statusPrivacy, this.#statusContacts, own(), this.id);
    let content: AnyMessageContent;
    let backgroundColor: number | undefined;
    if ('path' in params) {
      if (typeof params.path !== 'string' || (params.caption != null && typeof params.caption !== 'string')) throw new Error('invalid picture');
      const info = await stat(params.path);
      if (!info.isFile() || info.size < 1 || info.size > 64 * 1024 * 1024) throw new Error('invalid picture');
      const image = await readFile(params.path);
      if (image.length > 64 * 1024 * 1024 || image[0] !== 0xff || image[1] !== 0xd8) throw new Error('invalid picture');
      content = { image, caption: params.caption, mimetype: 'image/jpeg' };
    } else {
      if (typeof params.text !== 'string' || !params.text.trim() || !Number.isInteger(params.background) ||
          params.background < 0 || params.background > 0xffffffff) throw new Error('invalid text status');
      content = { text: params.text };
      backgroundColor = params.background;
    }
    this.#checkStatusSocket(sock, connection);
    return { self, content, backgroundColor };
  }

  async #statusAudienceList(sock: WASocket, connection: number) {
    const self = this.#ownId(sock);
    if (!self) throw new Error('offline');
    const own = () => new Set([this.id(self), this.id(sock.user?.id ?? self), this.id(sock.user?.lid ?? self)]);
    // Use the latest settings after preparing media. The privacy IQ's `status`
    // field governs About; only the synced statusPrivacy action names this audience.
    const blocked = await this.#fetchBlocklist(sock);
    this.#checkStatusSocket(sock, connection);
    if (!Array.isArray(blocked)) throw new Error('offline');
    const exclusions = new Set(blocked.map(jid => typeof jid === 'string' ? this.id(jid) : ''));
    if ([...exclusions].some(jid => !isPnUser(jid))) throw new Error('Your status audience names someone this device does not know yet');
    const statusJidList = statusAudience(this.#statusPrivacy, this.#statusContacts, own(), this.id)
      .filter(jid => !exclusions.has(jid) && (!exclusions.size || isPnUser(jid)));
    if (!statusJidList.length) throw new Error('No contacts to share the status with');
    return statusJidList;
  }

  async postStatus(params: P<'postStatus'>): R<'postStatus'> {
    if (params.clientId === undefined) return this.#postStatusLegacy(params);
    requireClientId(params.clientId);
    const id = params.id === undefined ? derivedStatusId(this.#store.id, params.clientId) : params.id;
    if (typeof id !== 'string' || !id) throw new Error('message id is required');
    const payload = 'path' in params
      ? ['status', 'image', params.path, params.caption ?? null]
      : ['status', 'text', params.text, params.background];
    return this.#clientSend({ chat: STATUS_CHAT, id, clientId: params.clientId }, payload,
      attempt => this.#postStatusClient(params, attempt),
      { status: true, replay: attempt => this.#statusResult(attempt) });
  }

  async #postStatusLegacy(params: P<'postStatus'>): R<'postStatus'> {
    const sock = this.#live();
    const connection = this.#statusConnection;
    const { self, content, backgroundColor } = await this.#statusPrep(params, sock, connection);
    const proxy = this.#proxyAgent;
    const msg = await generateWAMessage(STATUS_CHAT, content, {
      userJid: self, upload: sock.waUploadToServer, backgroundColor, logger: waLogger,
      ...(proxy ? { options: { agent: proxy } } : {}),
    });
    this.#checkStatusSocket(sock, connection);
    if (!msg.message || !msg.key.id) throw new Error('not sent');
    const statusJidList = await this.#statusAudienceList(sock, connection);
    const id = msg.key.id;
    const confirmed = new Promise<Error | undefined>(resolve => this.#unconfirmed.set(id, resolve));
    let timer: NodeJS.Timeout | undefined;
    try {
      await sock.relayMessage(STATUS_CHAT, msg.message, { messageId: id, statusJidList });
      timer = setTimeout(() => this.#settle(id, new Error('timed out waiting for WhatsApp to confirm')), this.confirmWithin);
      const failure = await confirmed;
      if (failure) throw failure;
      this.#checkStatusSocket(sock, connection);
      let post: ReturnType<typeof statusStory>;
      this.#commit(() => {
        post = this.#recordStatus(msg);
        if (post) this.#store.push({ event: 'statusPosts', posts: [post] });
      });
      if (!post) throw new Error('status expired');
      return post;
    } finally {
      clearTimeout(timer);
      this.#unconfirmed.delete(id);
    }
  }

  async #postStatusClient(params: P<'postStatus'>, client: ClientSend): Promise<Story> {
    const sock = client.sock;
    const account = this.#clientAccount(sock);
    if (sock !== this.#sock || this.#closing || !account || account !== this.id(client.account)) throw new Error('offline');
    const connection = this.#statusConnection;
    const { self, content, backgroundColor } = await this.#statusPrep(params, sock, connection);
    const proxy = this.#proxyAgent;
    const msg = await generateWAMessage(STATUS_CHAT, content, {
      userJid: self, upload: sock.waUploadToServer, backgroundColor, logger: waLogger,
      messageId: client.id,
      ...(proxy ? { options: { agent: proxy } } : {}),
    });
    this.#checkStatusSocket(sock, connection);
    if (!msg.message || msg.key.id !== client.id) throw new Error('not sent');
    const statusJidList = await this.#statusAudienceList(sock, connection);
    const snapshot = statusStory(msg, this.id, this.#ownId(sock));
    if (!snapshot) throw new Error('status expired');
    const { attempt, started } = this.#store.beginSend(account, STATUS_CHAT, client.clientId, client.id,
      client.fingerprint, Math.floor(Date.now() / 1000), { result: JSON.stringify(snapshot) });
    if (!started) return this.#statusResult(attempt);
    const key = attemptKey(attempt.account, attempt.chat, attempt.id);
    let wake!: () => void;
    const confirmed = new Promise<void>(resolve => { wake = resolve; this.#clientWaiters.set(key, resolve); });
    let timer: NodeJS.Timeout | undefined;
    try {
      try {
        await sock.relayMessage(STATUS_CHAT, msg.message, { messageId: client.id, statusJidList });
        const ts = num(msg.messageTimestamp);
        if (ts > 0 && this.#sock === sock) this.#store.setSendTimestamp(attempt, ts);
        timer = setTimeout(() => this.#clientWaiters.get(key)?.(), this.confirmWithin);
        await confirmed;
      } catch {
        // Once relay begins, only durable evidence decides; never retry.
      }
      const saved = this.#store.sendAttempt(attempt.account, attempt.chat, client.id, 'wire_id');
      if (!saved) throw new Error(UNCERTAIN_SEND);
      if (saved.state === 'confirmed' && this.#sock === sock && !this.#closing) {
        this.#commit(() => this.#recoverStatus(saved, msg));
      }
      return this.#statusResult(saved);
    } finally {
      clearTimeout(timer);
      if (this.#clientWaiters.get(key) === wake) this.#clientWaiters.delete(key);
    }
  }

  #availableStatus(id: string, sender: string) {
    const m = this.#statusRaw(id);
    const post = m && statusStory(m, this.id, this.#ownId());
    if (!m || !post || this.id(sender) !== post.sender
        || this.#store.isExpired(STATUS_CHAT, id, Math.floor(Date.now() / 1000))) throw new Error('status unavailable');
    return { m, post };
  }

  async viewStatus({ id, sender }: P<'viewStatus'>): R<'viewStatus'> {
    const sock = this.#live();
    const connection = this.#statusConnection;
    this.#checkStatusSocket(sock, connection);
    // Only an explicit view may request a receipt, and a fresh account-level
    // setting must also permit it.
    const privacy = await sock.fetchPrivacySettings(true);
    this.#checkStatusSocket(sock, connection);
    if (privacy.readreceipts !== 'all') return null;
    const { m, post } = this.#availableStatus(id, sender);
    const participant = statusSender(m);
    if (!post.fromMe && participant) await sock.readMessages([{ remoteJid: STATUS_CHAT, id, fromMe: false, participant }]);
    return null;
  }

  async statusMedia({ id, sender, dir, automatic }: P<'statusMedia'>): R<'statusMedia'> {
    const sock = this.#live();
    const connection = this.#statusConnection;
    this.#checkStatusSocket(sock, connection);
    const { m, post } = this.#availableStatus(id, sender);
    if (post.kind === 'text' || !post.media || (automatic && post.kind !== 'image')) throw new Error('status file not found');
    const limit = automatic ? 64 * 1024 * 1024 : Number.MAX_SAFE_INTEGER;
    if ((post.media.size ?? 0) > limit) throw new Error('status picture too large');
    const ext = EXT[(post.media.mime ?? '').split(';')[0]!.trim()] ?? (post.kind === 'image' ? '.jpg' : '.mp4');
    const path = join(dir, `status${ext}`);
    const part = `${path}.part`;
    const stream = await this.#downloadStream(sock, m, downloadMediaMessage, true);
    let received = 0;
    let renamed = false;
    try {
      await pipeline(stream, new Transform({
        transform(chunk: Buffer, _encoding, done) {
          received += chunk.length;
          if (received > limit) done(new Error('status picture too large'));
          else done(null, chunk);
        },
      }), createWriteStream(part, { flags: 'wx' }));
      this.#checkStatusSocket(sock, connection);
      this.#availableStatus(id, sender);
      await rename(part, path);
      renamed = true;
      try {
        this.#checkStatusSocket(sock, connection);
        this.#availableStatus(id, sender);
      } catch (err) {
        await rm(path, { force: true });
        throw err;
      }
      return { path };
    } finally {
      if (!renamed) await rm(part, { force: true });
    }
  }

  // --- actions --------------------------------------------------------------

  async pair({ phone }: P<'pair'>): R<'pair'> {
    if (!this.#sock) throw new Error('offline');
    return { code: await this.#sock.requestPairingCode(phone.replace(/\D/g, '')) };
  }

  /** How long messages last in chats we start. */
  #timer = 0;

  #lasting(chat: string, fresh = false): { ephemeralExpiration?: number } {
    if (fresh && this.#timer && !isJidGroup(chat) && this.#store.setExpiry(chat, this.#timer)) {
      this.#store.push({ event: 'chats', chats: [{ id: chat, disappearing: this.#timer }] });
    }
    const seconds = this.#store.expiry(chat);
    return seconds ? { ephemeralExpiration: seconds } : {};
  }

  /** Messages the app queued. It marks them sent itself, once `send` answers. */
  #queued = new Set<string>();
  /** On their way, but not yet confirmed by WhatsApp's server. */
  #unconfirmed = new Map<string, (failure?: Error) => void>();
  #clientWaiters = new Map<string, () => void>();
  #clientRuns = new Map<string, { fingerprint: string; result: Promise<unknown> }>();
  /** How long the server may take to confirm after writing. */
  confirmWithin = 30_000;

  #clientAccount(sock?: WASocket): string | undefined {
    if (!sock || sock === this.#rejectedSocket) return undefined;
    const ids = this.#accountIds(sock.user ?? sock.authState?.creds?.me);
    if (this.#provedAccount && !ids.some(id => this.#provedAccount?.includes(id))) return undefined;
    return ids[0] ? this.id(ids[0]) : undefined;
  }

  #clientAttempt(sock: WASocket | undefined, chat: string, id: string): SendAttempt | undefined {
    const account = this.#clientAccount(sock);
    return account ? this.#store.sendAttempt(account, chat, id, 'wire_id') : undefined;
  }

  #statusAttempt(sock: WASocket | undefined, id: string | null | undefined): SendAttempt | undefined {
    const account = this.#clientAccount(sock);
    return account && typeof id === 'string' && id ? this.#store.sendAttempt(account, STATUS_CHAT, id, 'wire_id') : undefined;
  }

  #confirmClient(attempt: SendAttempt, error?: string, ts?: number): boolean {
    const changed = this.#store.decideSend(attempt, error, ts);
    if (changed) this.#clientWaiters.get(attemptKey(attempt.account, attempt.chat, attempt.id))?.();
    return changed;
  }

  #clientResult(attempt: SendAttempt): { ts: number } {
    if (attempt.state === 'confirmed') return { ts: attempt.ts };
    throw attempt.state === 'refused' ? sendRefused(attempt.error ?? 'unknown') : new Error(UNCERTAIN_SEND);
  }

  #attemptStory(attempt: SendAttempt): Story | undefined {
    if (!attempt.result) return undefined;
    try {
      const value = JSON.parse(attempt.result) as Partial<Story> | null;
      if (!value || typeof value !== 'object' || value.id !== attempt.id
        || typeof value.sender !== 'string' || typeof value.ts !== 'number'
        || typeof value.fromMe !== 'boolean' || (value.kind !== 'text' && value.kind !== 'image' && value.kind !== 'video' && value.kind !== 'gif')
        || typeof value.text !== 'string') return undefined;
      return value as Story;
    } catch {
      return undefined;
    }
  }

  #statusResult(attempt: SendAttempt): Story {
    if (attempt.state === 'confirmed') {
      const raw = this.#statusRaw(attempt.id);
      const story = this.#attemptStory(attempt) ?? (raw && statusStory(raw, this.id, this.#ownId()));
      if (story) return story;
      throw new Error('status unavailable');
    }
    throw attempt.state === 'refused' ? sendRefused(attempt.error ?? 'unknown') : new Error(UNCERTAIN_SEND);
  }

  /** Record a confirmed Status post once, after out-of-band evidence (ack/status/receipt). */
  #recoverStatus(attempt: SendAttempt, message?: WAMessage) {
    if (attempt.state !== 'confirmed' || this.#store.isQuoteBlocked(STATUS_CHAT, attempt.id)) return;
    if (this.#statusRaw(attempt.id)) return;
    const post = (message && this.#recordStatus(message)) ?? this.#attemptStory(attempt);
    if (!post || !storyExpiry(post.ts)) return;
    this.#store.push({ event: 'statusPosts', posts: [post] });
  }

  #confirmStatusAttempt(attempt: SendAttempt, error?: string, ts?: number): boolean {
    const active = this.#clientWaiters.has(attemptKey(attempt.account, attempt.chat, attempt.id));
    const changed = this.#confirmClient(attempt, error, ts);
    if (changed && error === undefined && !active) {
      const saved = this.#store.sendAttempt(attempt.account, attempt.chat, attempt.id, 'wire_id');
      if (saved) this.#recoverStatus(saved);
    }
    return changed;
  }

  async #clientSend<T = { ts: number }>(
    { chat, id, clientId }: { chat: string; id: string; clientId?: string },
    payload: unknown[],
    prepare: (attempt: ClientSend) => Promise<T>,
    options: { replay?: (attempt: SendAttempt) => T; status?: boolean } = {},
  ): Promise<T> {
    requireClientId(clientId);
    if (typeof id !== 'string' || !id || typeof chat !== 'string' || !chat) throw new Error('Message ID and chat are required');
    const sock = this.#sock;
    const account = this.#clientAccount(sock);
    if (!sock || !account) throw new Error('offline');
    const canonical = options.status && chat === STATUS_CHAT ? STATUS_CHAT : this.id(chat);
    if (!canonical || (isJidBroadcast(canonical) && !(options.status && canonical === STATUS_CHAT))) {
      throw new Error('Invalid client message destination');
    }
    const fingerprint = createHash('sha256').update(JSON.stringify([this.#store.id, id, ...payload])).digest('hex');
    const old = this.#store.sendAttempt(account, canonical, clientId);
    const key = attemptKey(old?.account ?? account, old?.chat ?? canonical, clientId);
    const active = this.#clientRuns.get(key);
    if ((old && old.fingerprint !== fingerprint) || (active && active.fingerprint !== fingerprint)) {
      throw new Error('Client message ID already used with different content');
    }
    if (active) return active.result as Promise<T>;
    if (old) return options.replay ? options.replay(old) : this.#clientResult(old) as T;
    if (this.#live() !== sock) throw new Error('offline');
    const result = Promise.resolve().then(() => prepare({ sock, account, clientId, fingerprint, chat: canonical, id }));
    this.#clientRuns.set(key, { fingerprint, result });
    try { return await result; }
    finally { if (this.#clientRuns.get(key)?.result === result) this.#clientRuns.delete(key); }
  }

  /** Answers once the server has the message, not merely when it left this computer. */
  async checkContact({ phone, save }: P<'checkContact'>): R<'checkContact'> {
    const sock = this.#live();
    const jid = await checkNumber(sock, phone);
    if (this.#sock !== sock || this.#closing) throw new Error('contact connection changed');
    if (!jid || !save) return { jid };
    try {
      await this.saveContact({ ...save, id: jid });
      return { jid, saved: true };
    } catch {
      return { jid, saved: false };
    }
  }

  async saveContact({ id, ...contact }: P<'saveContact'>): R<'saveContact'> {
    const sock = this.#live();
    if (typeof id !== 'string') throw new Error('invalid contact');
    const target = this.id(id);
    const names = await savePerson(sock, target, contact);
    if (this.#sock !== sock || this.#closing) throw new Error('contact connection changed');
    const canonical = this.id(target);
    // Pinned Baileys' contacts.upsert drops firstName; journal the confirmed patch too.
    this.#commit(() => this.#store.push({ event: 'contacts', contacts: [{ id: canonical, ...names }] }));
    return { id: canonical };
  }

  async sendContact(params: P<'sendContact'>): R<'sendContact'> {
    if (params.clientId === undefined) return this.#sendContact(params);
    return this.#clientSend(params, ['contact', params.name, params.vcard, params.fresh ?? false],
      attempt => this.#sendContact(params, attempt));
  }

  async #sendContact({ chat, id, name, vcard, fresh }: P<'sendContact'>, client?: ClientSend): R<'sendContact'> {
    return this.#deliver(chat, id, contactContent(name, vcard), {}, fresh, client);
  }

  async #deliver(chat: string, id: string, content: AnyMessageContent, options: object = {}, fresh = false, client?: ClientSend) {
    const sock = this.#live();
    if (typeof id !== 'string' || !id) throw new Error('message id is required');
    if (client) return this.#deliverClient(sock, chat, id, content, options, fresh, client);
    if (this.#clientAttempt(sock, this.id(chat), id)) throw new Error('Message ID belongs to a client send');
    if (this.#unconfirmed.has(id)) throw new Error('message is already being sent');
    this.#queued.add(id);
    // Listening starts first: the confirmation can arrive before the write returns.
    const confirmed = new Promise<Error | undefined>(resolve => this.#unconfirmed.set(id, resolve));
    let timer: NodeJS.Timeout | undefined;
    try {
      const written = await this.#write(sock, chat, id, content, options, fresh);
      timer = setTimeout(() => this.#settle(id, new Error('timed out waiting for WhatsApp to confirm')), this.confirmWithin);
      const failure = await confirmed;
      if (failure) {
        log('warn', 'a message was not confirmed', failure);
        throw failure;
      }
      return written;
    } finally {
      clearTimeout(timer);
      this.#unconfirmed.delete(id);
    }
  }

  #settle(id: string | null | undefined, failure?: Error) {
    if (id) this.#unconfirmed.get(id)?.(failure);
  }

  #unconfirmable() {
    for (const id of [...this.#unconfirmed.keys()]) this.#settle(id, new Error('Connection closed before WhatsApp confirmed'));
    for (const resolve of this.#clientWaiters.values()) resolve();
  }

  async #deliverClient(sock: WASocket, chat: string, id: string, content: AnyMessageContent, options: object, fresh: boolean, client: ClientSend) {
    const account = this.#clientAccount(sock);
    if (sock !== client.sock || this.#sock !== sock || !account || account !== this.id(client.account)
      || this.#closing || sock.getStatus() !== 'open') throw new Error('offline');
    const canonical = this.id(chat);
    const { attempt, started } = this.#store.beginSend(account, canonical, client.clientId, id, client.fingerprint,
      Math.floor(Date.now() / 1000), { secret: client.secret });
    if (!started) return this.#clientResult(attempt);
    const key = attemptKey(account, canonical, id);
    let wake!: () => void;
    const confirmed = new Promise<void>(resolve => { wake = resolve; this.#clientWaiters.set(key, resolve); });
    let timer: NodeJS.Timeout | undefined;
    try {
      try {
        const { ts } = await this.#write(sock, chat, id, content, options, fresh);
        if (ts > 0 && this.#sock === sock) this.#store.setSendTimestamp(attempt, ts);
        timer = setTimeout(() => this.#clientWaiters.get(key)?.(), this.confirmWithin);
        await confirmed;
      } catch {
        // Once handed to the transport, even a rejected promise may follow a write.
        // Consult durable evidence rather than retrying or rolling back the reservation.
      }
      const saved = this.#store.sendAttempt(attempt.account, attempt.chat, id, 'wire_id');
      if (!saved) throw new Error(UNCERTAIN_SEND);
      return this.#clientResult(saved);
    } finally {
      clearTimeout(timer);
      if (this.#clientWaiters.get(key) === wake) this.#clientWaiters.delete(key);
    }
  }

  async #write(sock: WASocket, chat: string, id: string, content: AnyMessageContent, options: object, fresh: boolean) {
    const lasting = this.#lasting(chat, fresh);
    const sent = await sock.sendMessage(chat, content, { messageId: id, ...lasting, ...options });
    if (!sent) throw new Error('not sent');
    if (this.#sock !== sock || this.#closing) throw new Error('Connection closed before WhatsApp confirmed');
    const ts = num(sent.messageTimestamp);
    const canonical = this.id(chat);
    this.#commit(() => {
      const now = Math.floor(Date.now() / 1000);
      const state = messageEphemeral({ ...sent, messageTimestamp: ts || now }, lasting.ephemeralExpiration);
      if (this.#scheduleMessage(canonical, id, state, now) && sent.message && sent.key?.id === id) {
        this.#store.putRaw(canonical, id, ts, proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject(sent)).finish());
      }
    });
    return { ts };
  }

  async #targets(chat: string, text: string, ids?: string[]) {
    if (!ids?.length) return {};
    if (!Array.isArray(ids) || ids.some(id => typeof id !== 'string')) throw new Error('invalid group mention');
    const everyone = ids.includes(EVERYONE_MENTION_ID);
    let group: GroupMetadata;
    if (everyone) {
      if (!groupId(chat) || !hasEveryoneToken(text)) throw new Error(EVERYONE_MENTION_UNAVAILABLE);
      const current = await this.#groupContext(this.#live(), chat).catch(() => undefined);
      if (!current) throw new Error(EVERYONE_MENTION_UNAVAILABLE);
      const { meta, access } = current;
      const size = Math.max(meta.size ?? 0, meta.participants.length);
      if (meta.suspended || meta.isCommunity || meta.isCommunityAnnounce
        || (!access.admin && (meta.announce || size > EVERYONE_OPEN_LIMIT))) {
        throw new Error(EVERYONE_MENTION_UNAVAILABLE);
      }
      group = meta;
    } else {
      if (!isJidGroup(chat)) throw new Error('mentions require a group');
      group = this.#groups.get(chat) ?? await this.#live().groupMetadata(chat);
    }
    this.#members(group);
    const members = new Set(group.participants.flatMap(p => [this.id(p.id), this.id(p.phoneNumber || p.id)]));
    const selected = [...new Set(ids)].filter(id => id !== EVERYONE_MENTION_ID);
    for (const id of selected) {
      const user = id.split('@')[0];
      if (!members.has(id) || !/^\d+$/.test(user) || !new RegExp(`@${user}(?!\\d)`).test(text)) {
        throw new Error('invalid group mention');
      }
    }
    return { ...(selected.length ? { mentions: selected } : {}), ...(everyone ? { mentionAll: true } : {}) };
  }

  async edit({ chat, id, text, mentions: ids }: P<'edit'>): R<'edit'> {
    if (Array.isArray(ids) && ids.includes(EVERYONE_MENTION_ID)) throw new Error(EVERYONE_MENTION_UNAVAILABLE);
    const original = this.#known(chat, id);
    if (!original.key.fromMe || body(original.message)?.kind !== 'text' || !text.trim()) throw new Error('cannot edit this message');
    const targets = await this.#targets(chat, text, ids);
    const sent = await this.#live().sendMessage(chat, { text, linkPreview: null, edit: original.key, ...targets });
    if (!sent) throw new Error('edit rejected');
    this.#commit(() => this.#store.push({ event: 'edit', chat, id, text,
      mentions: (targets.mentions ?? []).map(id => ({ id, user: id.split('@')[0]! })) }));
    return null;
  }

  async send(params: ClientSendParams<'send'>): R<'send'> {
    const { chat, id, text, quote, at, fresh, mentions: ids, preview: draft } = params;
    if (params.clientId === undefined) return this.#sendText(params);
    if (typeof text !== 'string') throw new Error('Missing message text');
    const sock = this.#sock;
    const result = await this.#clientSend(params, ['text', text, quote, at || null, fresh ?? false, ids ?? [],
      draft ? [draft.matchedText, draft.url, draft.title, draft.description, draft.jpeg] : null],
      attempt => this.#sendText(params, attempt));
    // The journal retains no preview after the ordinary message cache drops it.
    return this.#sock === sock && !this.#proxyAgent && this.#linkPreviewsDisabled === false && outgoingLinkPreview(text, draft)
      ? { ...result, ...preview(this.#scopedRaw(chat, id)?.message) } : result;
  }

  async #sendText({ chat, id, text, quote, at, fresh, mentions: ids, preview: draft }: P<'send'>, client?: ClientSend): R<'send'> {
    if (at && Array.isArray(ids) && ids.includes(EVERYONE_MENTION_ID)) throw new Error(EVERYONE_MENTION_UNAVAILABLE);
    const targets = ids?.length ? await this.#targets(chat, text, ids) : {};
    let quoted: WAMessage | undefined;
    // The desktop serializes an absent reply as JSON null.
    if (quote !== undefined && quote !== null) {
      quoted = this.#scopedRaw(chat, quote);
      if (!quoted?.message || quoted.key.isViewOnce || viewOnce(quoted.message)
        || quoted.messageStubType === proto.WebMessageInfo.StubType.REVOKE
        || this.#store.isQuoteBlocked(this.id(chat), quote)) throw new Error('quote not found');
      // A verified PN/LID alias denotes this same chat on the outgoing reply.
      if (quoted.key.remoteJid !== chat) quoted = { ...quoted, key: { ...quoted.key, remoteJidAlt: chat } };
    }
    // `undefined` would let Baileys fetch a URL implicitly. Only composer
    // metadata that the phone currently allows can replace explicit null.
    const linkPreview = !this.#proxyAgent && this.#linkPreviewsDisabled === false ? outgoingLinkPreview(text, draft) : null;
    const result = await this.#deliver(chat, id, { text, linkPreview, ...targets },
      { ...(quoted ? { quoted } : {}), ...(at ? { scheduledTimestamp: at } : {}) }, fresh, client);
    return linkPreview && !client ? { ...result, ...preview(this.#scopedRaw(chat, id)?.message) } : result;
  }

  async fetchHistory({ chat, id, count = 50 }: P<'fetchHistory'>): R<'fetchHistory'> {
    if (!Number.isInteger(count) || count < 1 || count > 50) throw new Error('history count must be between 1 and 50');
    const original = this.#scopedRaw(chat, id);
    const timestamp = num(original?.messageTimestamp as never);
    if (!original?.messageTimestamp || !Number.isSafeInteger(timestamp) || timestamp <= 0) throw new Error('history anchor not found');
    const sock = this.#live();
    const requestId = await sock.fetchMessageHistory(count, original.key, original.messageTimestamp)
      .catch(() => { throw new Error('could not request older history'); });
    return { requestId };
  }

  #pollDraft({ question, options, selectableCount }: P<'sendPoll'>): PollDraft {
    const name = typeof question === 'string' ? question.trim() : '';
    if (!name || !Array.isArray(options) || options.length < 2 || options.length > 12
      || options.some(option => typeof option !== 'string' || !option.trim())) throw new Error('a poll needs a question and 2 to 12 options');
    const values = options.map(option => option.trim());
    if (new Set(values).size !== values.length) throw new Error('poll options must be distinct');
    if (!Number.isInteger(selectableCount) || selectableCount < 0 || selectableCount > values.length) {
      throw new Error('invalid poll selection limit');
    }
    return { name, values, selectableCount: selectableCount || values.length, sentSelectableCount: selectableCount };
  }

  async sendPoll(params: P<'sendPoll'>): R<'sendPoll'> {
    if (params.clientId !== undefined) requireClientId(params.clientId);
    const draft = this.#pollDraft(params);
    if (params.clientId === undefined) return this.#sendPoll(params, draft);
    return this.#clientSend(params, ['poll', draft.name, draft.values, draft.selectableCount, params.fresh ?? false],
      attempt => this.#sendPoll(params, draft, attempt));
  }

  async #sendPoll({ chat, id, fresh }: P<'sendPoll'>, draft: PollDraft, client?: ClientSend): R<'sendPoll'> {
    const original = this.#scopedRaw(chat, id);
    // Desktop retries reuse the id. Reusing its original secret preserves votes
    // when WhatsApp already accepted the first send but its confirmation was lost.
    const previous = textPoll(original?.message);
    if (original && (!original.key.fromMe || !previous || previous.question !== draft.name
      || previous.selectableCount !== draft.selectableCount
      || previous.options.length !== draft.values.length || previous.options.some((option, i) => option !== draft.values[i]))) {
      throw new Error('message id already used');
    }
    let messageSecret = getMessageSecret(original?.message);
    let secret: string | undefined;
    if (client) {
      // Derive once from stable local state so retries share the poll key even
      // if the original message snapshot is gone. Persist it in the attempt too.
      messageSecret ??= createHash('sha256')
        .update(JSON.stringify(['poll-message-secret', this.#store.id, client.account, client.chat, client.clientId, id]))
        .digest();
      secret = Buffer.from(messageSecret).toString('base64');
    }
    return this.#deliver(chat, id, {
      poll: {
        name: draft.name, values: draft.values, selectableCount: draft.sentSelectableCount, messageSecret,
      },
    }, {}, fresh, client ? { ...client, secret } : undefined);
  }

  async votePoll({ chat, id, selected }: P<'votePoll'>): R<'votePoll'> {
    const original = this.#scopedRaw(chat, id);
    const poll = textPoll(original?.message);
    if (!original || !poll || !original.key.remoteJid) throw new Error('poll not found');
    if (!Array.isArray(selected) || selected.length > poll.selectableCount
      || new Set(selected).size !== selected.length
      || selected.some(index => !Number.isInteger(index) || index < 0 || index >= poll.options.length)) {
      throw new Error('invalid poll selection');
    }
    const sock = this.#live();
    const selectedOptions = selected.map(index => poll.options[index]!);
    const sent = await sock.sendMessage(original.key.remoteJid, { pollVote: { key: original.key, selectedOptions } })
      .catch(() => { throw new Error('could not send poll vote'); });
    if (!sent?.key.id || this.#sock !== sock || this.#closing) throw new Error('poll vote not sent');
    const update = normalizeMessageContent(sent.message)?.pollUpdateMessage;
    this.#commit(() => {
      const chat = this.id(original.key.remoteJid!);
      if (!this.#scopedRaw(chat, id)) return;
      const ts = num(update?.senderTimestampMs as never) || Date.now();
      if (this.#store.putPollVote(chat, id, { sender: SELF_VOTER, ts, voteId: sent.key.id!, selected: [...selected].sort((a, b) => a - b) })) {
        this.#publishPoll(chat, id, poll);
      }
    });
    return null;
  }

  async pollResults({ chat, id }: P<'pollResults'>): R<'pollResults'> {
    const original = this.#scopedRaw(chat, id);
    const poll = textPoll(original?.message);
    if (!original || !poll) throw new Error('poll not found');
    if (original.pollUpdates?.length) {
      this.#commit(() => { this.#pollUpdates(this.id(chat), id, poll, original.pollUpdates!) });
    }
    return this.#tally(this.id(chat), id, poll);
  }

  async sendLocation(params: P<'sendLocation'>): R<'sendLocation'> {
    if (params.clientId === undefined) return this.#sendLocation(params);
    return this.#clientSend(params, ['location', params.latitude, params.longitude,
      params.name ?? null, params.address ?? null, params.fresh ?? false],
      attempt => this.#sendLocation(params, attempt));
  }

  async #sendLocation({ chat, id, latitude, longitude, name, address, fresh }: P<'sendLocation'>, client?: ClientSend): R<'sendLocation'> {
    if (!Number.isFinite(latitude) || Math.abs(latitude) > 90
      || !Number.isFinite(longitude) || Math.abs(longitude) > 180) throw new Error('invalid location coordinates');
    if ((name !== undefined && typeof name !== 'string') || (address !== undefined && typeof address !== 'string')) {
      throw new Error('invalid location label');
    }
    return this.#deliver(chat, id, {
      location: { degreesLatitude: latitude, degreesLongitude: longitude, name: name?.trim(), address: address?.trim() },
    }, {}, fresh, client);
  }

  async stickerFavorite({ chat, id, hash, favorite }: P<'stickerFavorite'>): R<'stickerFavorite'> {
    const raw = this.#scopedRaw(chat, id);
    const canonical = typeof chat === 'string' ? this.id(chat) : '';
    const sticker = raw?.message?.stickerMessage;
    // Only an ordinary original sticker can become persistent account
    // state. Wrapper formats, ephemeral messages and locked chats stay local.
    if (!raw || !sticker || raw.key.isViewOnce || raw.messageStubType === proto.WebMessageInfo.StubType.REVOKE
      || this.#store.isQuoteBlocked(canonical, id) || this.#store.hasChatLock(canonical)
      || messageEphemeral(raw, this.#store.expiry(canonical))?.kind === 'disappearing') {
      throw new Error('unsupported sticker favorite source');
    }
    const patch = stickerFavoritePatch(sticker, hash, favorite);
    const sock = this.#live();
    if (typeof sock.appPatch !== 'function') throw new Error('sticker favorite sync is unavailable');
    try {
      await sock.appPatch(patch);
    } catch {
      throw new Error('WhatsApp did not confirm the sticker favorite change');
    }
    if (sock !== this.#live()) throw new Error('sticker favorite connection changed');
    return null;
  }

  async sendFile(params: ClientSendParams<'sendFile'>): R<'sendFile'> {
    if (params.clientId === undefined) return this.#sendMedia(params);
    const { path, caption, fresh, voice, media, stickerPack } = params;
    return this.#clientSend(params, ['file', path, caption, fresh ?? false, voice ?? false,
      media ? [media.path, media.quote, media.mentions ?? [], media.viewOnce ?? false, media.gifPlayback ?? false] : media,
      stickerPack ? [stickerPack.dir, stickerPack.name, stickerPack.emojis] : stickerPack],
      attempt => this.#sendMedia(params, attempt));
  }

  async #sendMedia(params: P<'sendFile'>, client?: ClientSend): R<'sendFile'> {
    const { chat, id, caption, fresh, voice, media } = params;
    if (params.stickerPack !== undefined) {
      if (media !== undefined || params.path !== undefined || voice || caption || isJidNewsletter(chat) || isJidBroadcast(chat)) {
        throw new Error('invalid sticker pack destination or options');
      }
      const sock = this.#live();
      const content = await stickerPackContent(params.stickerPack, sock.user?.name?.slice(0, 128) || 'whats-rs');
      if (sock !== this.#live()) throw new Error('media connection changed');
      return this.#deliver(chat, id, content, {}, fresh, client);
    }
    if (media !== undefined && (media === null || typeof media !== 'object' || params.path !== undefined)) {
      throw new Error('invalid media options');
    }
    const mediaPath = media?.path;
    const document = mediaPath !== null && typeof mediaPath === 'object';
    const path = document ? mediaPath.document : (media ? mediaPath : params.path);
    if (typeof path !== 'string' || !path) throw new Error('missing media path');
    if (this.#proxyAgent && /^https?:\/\//i.test(path)) {
      throw new Error('Media URLs are disabled while using a preview proxy.');
    }
    const ext = extname(path).toLowerCase();
    const mimetype = MIME[ext] ?? (document && ext === '.gif' ? 'image/gif'
      : document && ext === '.bmp' ? 'image/bmp'
      : document && (ext === '.tif' || ext === '.tiff') ? 'image/tiff' : 'application/octet-stream');
    const image = !document && !voice && /^image\/(jpeg|png)$/.test(mimetype);
    const gif = !document && !voice && ext === '.gif';
    const video = !document && !voice && mimetype === 'video/mp4';
    const sendOnce = media?.viewOnce;
    const gifPlayback = media?.gifPlayback;
    const everyone = Array.isArray(media?.mentions) && media.mentions.includes(EVERYONE_MENTION_ID);
    if (everyone && (sendOnce || !caption || !(image || gif || video))) throw new Error(EVERYONE_MENTION_UNAVAILABLE);
    if (sendOnce !== undefined && typeof sendOnce !== 'boolean') throw new Error('invalid view-once option');
    if (document && (voice || sendOnce || gifPlayback)) throw new Error('invalid document options');
    if ((client || document) && !(await stat(path).catch(() => undefined))?.isFile()) throw new Error('media file not found');
    if (gifPlayback !== undefined && (typeof gifPlayback !== 'boolean' || (gifPlayback && !video))) {
      throw new Error('GIF playback requires an MP4');
    }
    if (sendOnce && (!image || isJidNewsletter(chat) || isJidBroadcast(chat) || media?.quote !== undefined || media?.mentions?.length)) {
      // The current Baileys generator adds quote/mention context outside the
      // view-once wrapper, where it is lost on encoding.
      throw new Error('view-once requires an image without quote or mentions');
    }
    const sock = this.#live();
    let quoted: WAMessage | undefined;
    if (media?.quote !== undefined) {
      quoted = this.#scopedRaw(chat, media.quote);
      const original = quoted && body(quoted.message);
      if (!quoted || !original || original.kind === 'deleted' || original.kind === 'viewOnce' || quoted.key.isViewOnce
        || this.#store.isQuoteBlocked(this.id(chat), media.quote)
        || (isJidGroup(chat) && !quoted.key.fromMe && !quoted.key.participant && !quoted.participant)) {
        throw new Error('media quote not found');
      }
      // A checked PN/LID alias is the same chat. Preserve the sender's original
      // key and ensure the generator does not mark this as a cross-chat reply.
      if (quoted.key.remoteJid !== chat) quoted = { ...quoted, key: { ...quoted.key, remoteJidAlt: chat } };
    }
    if (media?.mentions !== undefined && (!Array.isArray(media.mentions)
      || (media.mentions.length && (!caption || !(image || gif || video))))) {
      throw new Error('media mentions require an image or video caption');
    }
    const targets = everyone ? {} : await this.#targets(chat, caption ?? '', media?.mentions);
    const deliver = async (content: AnyMessageContent) => {
      if (sock !== this.#live()) throw new Error('media connection changed');
      // A local GIF conversion can take time; check the sender role afterwards.
      const audience = everyone ? await this.#targets(chat, caption ?? '', media?.mentions) : targets;
      if (sock !== this.#live()) throw new Error('media connection changed');
      return this.#deliver(chat, id, { ...content, ...audience }, quoted ? { quoted } : {}, fresh, client);
    };
    const file = { url: path };
    if (voice) {
      const wave = await waveform(path).catch(() => undefined);
      const note = { audio: file, mimetype: 'audio/ogg; codecs=opus', ptt: true, ...(wave ? { waveform: wave } : {}) };
      return deliver(note);
    }
    if (!document && ext === '.webp') {
      return deliver({ sticker: file });
    }
    if (gif) {
      const { mkdtemp } = await import('node:fs/promises');
      const { tmpdir } = await import('node:os');
      const dir = await mkdtemp(join(tmpdir(), 'whats-rs-gif-'));
      const output = join(dir, 'animation.mp4');
      try {
        await gifToMp4(path, output);
        return await deliver({ video: { url: output }, gifPlayback: true, mimetype: 'video/mp4', caption });
      } finally {
        await rm(dir, { recursive: true, force: true }).catch(() => {});
      }
    }
    const extra = caption ? { caption } : {};
    const content: AnyMessageContent = image ? { image: file, mimetype, ...extra, ...(sendOnce ? { viewOnce: true } : {}) }
      : video ? { video: file, mimetype, ...extra, ...(gifPlayback ? { gifPlayback: true } : {}) }
      : { document: file, mimetype, fileName: basename(path), ...extra };
    return deliver(content);
  }

  async react({ chat, id, emoji }: P<'react'>): R<'react'> {
    const m = this.#raw(chat, id);
    if (!m) throw new Error('message not found');
    const sock = this.#live();
    const sent = await sock.sendMessage(chat, { react: { text: emoji, key: m.key } });
    if (!sent) throw new Error('not sent');
    // Baileys' own-event echo is asynchronous and optional; commit our receipt
    // before returning so the app sees the reaction even if no echo arrives.
    this.#commit(() => {
      const sender = this.#ownId(sock);
      if (!sender) {
        log('warn', 'reaction sent without a signed-in user; no local receipt');
        return;
      }
      this.#rememberReaction(this.id(chat), id, sender, reactionText(emoji));
    });
    return null;
  }

  #known(chat: string, id: string): WAMessage {
    const m = this.#raw(chat, id);
    if (!m) throw new Error('message not found');
    return m;
  }

  async forward(params: P<'forward'>): R<'forward'> {
    const sock = this.#live();
    const { chat, to } = params;
    const ids = 'ids' in params ? params.ids : [params.id];
    const members = ids.map(id => this.#known(chat, id));
    const parent = album(members[0]?.message);
    let grouped = !!parent && ids.length > 1 && new Set(ids).size === ids.length;
    // Prefer the sender's album positions over arrival order or message IDs.
    // Older clients omit them. In that case keep the whole transcript order.
    const positions = members.map(m => albumIndex(m.message));
    if (grouped && positions.every(i => i !== undefined) && new Set(positions).size === members.length) {
      members.sort((a, b) => albumIndex(a.message)! - albumIndex(b.message)!);
    }
    let images = 0, videos = 0;
    for (const member of members) {
      const content = normalizeMessageContent(member.message);
      if (viewOnce(member.message) || viewOnce(content)) throw new Error('cannot forward view once');
      const image = content?.imageMessage, video = content?.videoMessage;
      if (album(member.message) !== parent || (!image && (!video || video.gifPlayback))) grouped = false;
      // Keep the uploaded media and caption. Drop the source association and
      // message secret even for a lone tile forwarded from the viewer.
      if (image) {
        member.message = { imageMessage: image };
        images++;
      } else if (video) {
        member.message = { videoMessage: video };
        videos++;
      }
    }
    // The archived page may be incomplete even when every known tile was
    // selected. Respect the original parent's counts when it is available.
    if (grouped && parent) {
      const original = normalizeMessageContent(this.#raw(chat, parent)?.message)?.albumMessage;
      if (!original || (original.expectedImageCount ?? 0) !== images || (original.expectedVideoCount ?? 0) !== videos) grouped = false;
    }

    const lasting = this.#lasting(to);
    let key: WAMessageKey | undefined;
    if (grouped) {
      const sent = await sock.sendMessage(to, { album: { expectedImageCount: images, expectedVideoCount: videos } }, lasting);
      if (!sent?.key.id) throw new Error('album not sent');
      key = sent.key;
    }
    for (const [messageIndex, forward] of members.entries()) {
      if (this.#live() !== sock) throw new Error('offline');
      if (!key) {
        if (!await sock.sendMessage(to, { forward }, lasting)) throw new Error('not sent');
        continue;
      }
      // sendMessage's association helper drops messageIndex. Attach it to
      // the generated protobuf before encryption and echo the same envelope.
      const child = await generateWAMessage(to, { forward }, {
        ...lasting, userJid: sock.user!.id, upload: sock.waUploadToServer,
      });
      if (!child.message || !child.key.id) throw new Error('not sent');
      child.message.messageContextInfo = {
        ...child.message.messageContextInfo,
        messageAssociation: {
          associationType: proto.MessageAssociation.AssociationType.MEDIA_ALBUM,
          parentMessageKey: key, messageIndex,
        },
      };
      if (this.#live() !== sock) throw new Error('offline');
      await sock.relayMessage(to, child.message, { messageId: child.key.id });
      await sock.upsertMessage(child, 'append');
    }
    return null;
  }

  async star({ chat, id, starred }: P<'star'>): R<'star'> {
    const { key } = this.#known(chat, id);
    await this.#live().chatModify({ star: { messages: [{ id, fromMe: !!key.fromMe }], star: starred } }, chat);
    this.#commit(() => this.#recordStar(this.id(chat), id, starred));
    return null;
  }

  #recordStar(chat: string, id: string, starred: boolean) {
    if (this.#store.isCleared(chat, id)) return;
    this.#store.setRawStar(chat, id, starred);
    this.#store.push({ event: 'mark', chat, id, starred });
  }

  async pin({ chat, id, pinned, duration }: P<'pin'>): R<'pin'> {
    if (duration !== undefined && !isPinDuration(duration)) throw new Error('invalid pin duration');
    const { key } = this.#known(chat, id);
    const type = pinned ? proto.PinInChat.Type.PIN_FOR_ALL : proto.PinInChat.Type.UNPIN_FOR_ALL;
    const time = duration ?? DEFAULT_PIN_DURATION;
    const sent = await this.#live().sendMessage(chat, { pin: key, type, ...(pinned ? { time } : {}) });
    if (!sent) throw new Error('not sent');
    const pin = sent.message?.pinInChatMessage;
    const pinnedAt = Math.floor(num(pin?.senderTimestampMs) / 1000) || num(sent.messageTimestamp as never) || Math.floor(Date.now() / 1000);
    this.#commit(() => this.#store.push({ event: 'mark', chat, id, pinned, pinnedAt, ...(pinned ? { pinDuration: time } : {}) }));
    return null;
  }

  async remove({ chat, id, everyone }: P<'remove'>): R<'remove'> {
    const { key, messageTimestamp } = this.#known(chat, id);
    if (everyone) {
      if (!await this.#live().sendMessage(chat, { delete: key })) throw new Error('not sent');
      this.#commit(() => { this.#markDeleted(this.id(chat), id); this.#store.push({ event: 'delete', chat, id, reason: 'revoke' }) });
    } else {
      await this.#live().chatModify({ deleteForMe: { deleteMedia: false, key, timestamp: num(messageTimestamp as never) } }, chat);
      this.#commit(() => { this.#markDeleted(this.id(chat), id); this.#store.push({ event: 'mark', chat, id, gone: true }) });
    }
    return null;
  }

  async read({ chat, ids }: P<'read'>): R<'read'> {
    const keys = ids.flatMap(id => this.#raw(chat, id)?.key ?? []);
    if (keys.length) await this.#live().readMessages(keys);
    return null;
  }

  async replyInteractive(params: P<'replyInteractive'>): R<'replyInteractive'> {
    if (params.clientId === undefined) return this.#replyInteractive(params);
    return this.#clientSend(params, ['interactive', params.message, params.button, params.choice ?? null],
      attempt => this.#replyInteractive(params, attempt));
  }

  async #replyInteractive({ chat, message: source, id, button, choice }: P<'replyInteractive'>, client?: ClientSend): R<'replyInteractive'> {
    const raw = this.#actionSource(chat, source);
    const selected = raw && Number.isSafeInteger(button) && button >= 0
      ? interactiveButtons(raw.message)[button] : undefined;
    const index = selected?.display.action === 'reply' && choice === undefined ? 0
      : selected?.display.action === 'select' && typeof choice === 'number' && Number.isSafeInteger(choice) && choice >= 0
        ? choice : -1;
    const reply = selected?.replies[index];
    if (!raw || !reply || id === source) throw new Error('interactive option unavailable');
    const destination = this.id(chat);
    const quoted = raw.key.remoteJid === destination ? raw : { ...raw, key: { ...raw.key, remoteJidAlt: destination } };
    return this.#deliver(destination, id, reply, { quoted }, false, client);
  }

  async markPlayed({ chat, id, receipts }: P<'markPlayed'>): R<'markPlayed'> {
    if (receipts !== true) return null;
    const voice = () => {
      const raw = this.#actionSource(chat, id);
      return actionableContent(raw?.message)?.audioMessage?.ptt === true ? raw : undefined;
    };
    if (!voice()) return null;
    const sock = this.#live();
    // sendReceipt is unfiltered. Fail closed if the phone's setting can't be confirmed.
    const privacy = await sock.fetchPrivacySettings(true).catch(() => undefined);
    if (privacy?.readreceipts !== 'all' || this.#sock !== sock || this.#closing || sock.getStatus() !== 'open') return null;
    // Privacy retrieval can yield to a delete, expiry or reconnect; resolve the key again.
    const key = voice()?.key;
    if (key?.remoteJid && key.id) {
      await sock.sendReceipt(key.remoteJid, isJidGroup(key.remoteJid) ? key.participant ?? undefined : undefined, [key.id], 'played');
    }
    return null;
  }

  async typing({ chat, active }: P<'typing'>): R<'typing'> {
    await this.#live().sendPresenceUpdate(active ? 'composing' : 'paused', chat);
    return null;
  }

  async presence({ online }: P<'presence'>): R<'presence'> {
    await this.#live().sendPresenceUpdate(online ? 'available' : 'unavailable');
    return null;
  }

  async watch({ chats }: P<'watch'>): R<'watch'> {
    const s = this.#live();
    const now = Date.now();
    const fresh: string[] = [];
    for (const chat of chats) {
      if (!chat || typeof chat !== 'string' || this.#isMe(chat, s) || fresh.includes(chat)) continue;
      // Explicit requests are refreshes, not only first subscriptions: a phone
      // that goes offline without a usable update is corrected by re-subscribing.
      // A short guard drops the duplicate ask when opening a chat right after connecting.
      if (now - (this.#watchedAt.get(chat) ?? 0) < 1_500) continue;
      this.#watchedAt.set(chat, now);
      // Let the fresh snapshot through even when the state is unchanged, so a
      // re-subscribe after reconnect or chat open restores the header.
      this.#presenceSent.delete(chat);
      fresh.push(chat);
      if (fresh.length >= 80) break;
    }
    await Promise.all(fresh.map(async chat => {
      try {
        await s.presenceSubscribe(chat);
      } catch (e) {
        this.#watchedAt.delete(chat);
        log('warn', 'presence subscribe failed', e);
      }
    }));
    return null;
  }

  async modify({ chat, pinned, archived, mutedUntil, markRead }: P<'modify'>): R<'modify'> {
    const s = this.#live();
    if (markRead !== undefined) {
      const lastMessages = this.#newest(chat);
      if (!lastMessages.length) throw new Error('no messages to mark');
      await s.chatModify({ markRead, lastMessages }, chat);
    }
    if (pinned !== undefined) await s.chatModify({ pin: pinned }, chat);
    if (mutedUntil !== undefined) await s.chatModify({ mute: !mutedUntil ? null : mutedUntil >= Number.MAX_SAFE_INTEGER ? -1 : mutedUntil * 1000 }, chat);
    if (archived !== undefined) {
      const lastMessages = this.#newest(chat);
      if (!lastMessages.length) throw new Error('no messages to archive');
      await s.chatModify({ archive: archived, lastMessages }, chat);
    }
    return null;
  }

  /** Tells WhatsApp up to where a change to a whole chat goes. */
  #newest(chat: string): Pick<WAMessage, 'key' | 'messageTimestamp'>[] {
    for (const bytes of this.#store.lastRaw(chat)) {
      const { key, messageTimestamp, participant } = proto.WebMessageInfo.decode(bytes) as WAMessage;
      if (!key?.id || !messageTimestamp || Number(messageTimestamp) <= 0) continue;
      // Synced history names a group message's sender beside the key, where WhatsApp does not look.
      if (isJidGroup(chat) && !key.fromMe && !key.participant) {
        if (!participant) continue;
        key.participant = participant;
      }
      return [{ key, messageTimestamp }];
    }
    return [];
  }

  async disappearing({ chat, seconds }: P<'disappearing'>): R<'disappearing'> {
    await this.#live().sendMessage(chat, { disappearingMessagesInChat: seconds });
    this.#commit(() => {
      this.#store.setExpiry(chat, seconds);
      this.#store.push({ event: 'chats', chats: [{ id: chat, disappearing: seconds }] });
    });
    return null;
  }

  async fetchBlocklist(): R<'fetchBlocklist'> {
    return { chats: await this.#fetchBlocklist(this.#live()) };
  }

  async #fetchBlocklist(sock: WASocket): Promise<string[]> {
    if (this.#blocklistFetch?.sock === sock) return this.#blocklistFetch.result;
    const result = sock.fetchBlocklist().then(blocked => {
      if (this.#sock !== sock || sock.getStatus() !== 'open') {
        throw new Error('connection changed while loading blocked contacts');
      }
      const chats = [...new Set(blocked.filter((jid): jid is string => typeof jid === 'string' && jid.length > 0)
        .map(this.id).filter(jid => isPnUser(jid) || isLidUser(jid)))];
      this.#commit(() => this.#store.push({ event: 'blocklist', chats }));
      return chats;
    }).finally(() => {
      if (this.#blocklistFetch?.result === result) this.#blocklistFetch = undefined;
    });
    this.#blocklistFetch = { sock, result };
    return result;
  }

  async block({ chat, blocked }: P<'block'>): R<'block'> {
    await this.#live().updateBlockStatus(chat, blocked ? 'block' : 'unblock');
    this.#commit(() => this.#store.push({ event: 'chats', chats: [{ id: chat, blocked }] }));
    return null;
  }

  async clear({ chat }: P<'clear'>): R<'clear'> {
    const s = this.#live();
    const lastMessages = this.#newest(chat);
    if (lastMessages.length) await s.chatModify({ clear: true, lastMessages }, chat);
    this.#commit(() => { this.#store.dropRaw(chat); this.#store.push({ event: 'chatCleared', chat }) });
    return null;
  }

  #clearAnchor({ chat, id, ts }: P<'clearKeepStarredAvailable'>) {
    if (typeof chat !== 'string' || !Number.isSafeInteger(ts) || ts < 1 || ts > Date.now() / 1000) return;
    chat = this.id(chat);
    if (!(isPnUser(chat) || isLidUser(chat) || isJidGroup(chat)) || this.#store.hasChatLock(chat)) return;
    const anchor = this.#scopedRaw(chat, id);
    if (!anchor || num(anchor.messageTimestamp) !== ts || !anchor.key.remoteJid
        || this.#store.hasChatLock(anchor.key.remoteJid)) return;
    const key = { ...anchor.key, participant: anchor.key.participant || anchor.participant };
    if (isJidGroup(chat) && !key.fromMe && !key.participant) return;
    return { chat, key, messageTimestamp: anchor.messageTimestamp };
  }

  clearKeepStarredAvailable(boundary: P<'clearKeepStarredAvailable'>): boolean {
    const sock = this.#sock;
    return !!sock && this.#currentStatusSocket(sock, this.#statusConnection)
      && this.#clearSupport() && !!this.#clearAnchor(boundary);
  }

  *#rawThrough(chat: string, through: number) {
    let after = '';
    while (true) {
      const page = this.#store.rawAfter(chat, after, 300);
      for (const row of page) {
        if (row.chat !== chat) return;
        if (row.ts > 0 && row.ts <= through) yield row;
      }
      if (page.length < 300) return;
      after = page[page.length - 1]!.id;
    }
  }

  #applyClear(range: ChatClearRange, reviewedStars: ReadonlySet<string> = new Set()) {
    const { chat, through, keepStarred, scope } = range;
    const targets = scope && new Set(scope.filter(id => !reviewedStars.has(id) && this.#store.rawStar(chat, id) !== true));
    this.#commit(() => {
      for (const { id, body } of this.#rawThrough(chat, through)) {
        if (targets && !targets.has(id)) continue;
        const starred = keepStarred && (this.#store.rawStar(chat, id) ?? proto.WebMessageInfo.decode(body).starred);
        if (starred) targets?.delete(id);
        else if (!targets) this.#store.clearMessage(chat, id);
      }
      if (targets) for (const id of targets) {
        const raw = this.#scopedRaw(chat, id);
        if (raw && num(raw.messageTimestamp) > through) targets.delete(id);
        else this.#store.clearMessage(chat, id);
      }
      // Keep bridge and archive decisions aligned when a raw snapshot supplied
      // newer star evidence than the desktop had at confirmation.
      this.#store.push({ ...range, ...(targets && { scope: [...targets] }) });
    });
  }

  #remoteClear(sock: WASocket, { id, keepStarred, messageRange }: RemoteClear) {
    if (typeof id !== 'string' || typeof keepStarred !== 'boolean') return;
    const chat = this.id(id);
    if (!(isPnUser(chat) || isLidUser(chat) || isJidGroup(chat))) return;
    const through = num(messageRange?.lastMessageTimestamp) || num(messageRange?.lastSystemMessageTimestamp);
    if (!Number.isSafeInteger(through) || through < 1 || through > Date.now() / 1000) return;
    // Own events can be delayed by the app-state event buffer. A matching
    // echo must never expand the exact set the user reviewed.
    const anchor = messageRange?.messages?.length === 1 ? messageRange.messages[0]?.key : undefined;
    const echoKey = JSON.stringify([chat, through, anchor?.id]);
    const echo = keepStarred ? this.#clearEchoes.get(echoKey) : undefined;
    if (echo?.sock === sock && anchor?.remoteJid && this.id(anchor.remoteJid) === chat) {
      // Keep the echo entry for the life of the socket so a duplicate own
      // frame cannot fall through as an unbounded remote clear.
      if (!echo.applied) {
        this.#applyClear(echo.range, echo.starred);
        echo.applied = true;
      }
      return;
    }
    this.#applyClear({ event: 'chatClearRange', chat, through, keepStarred });
  }

  async clearKeepStarred({ boundary, scope, starred }: P<'clearKeepStarred'>): R<'clearKeepStarred'> {
    if (!this.#clearSupport()) throw new Error('this Baileys build cannot clear while keeping stars');
    const sock = this.#live();
    const connection = this.#statusConnection;
    if (!this.#currentStatusSocket(sock, connection)) throw new Error('offline');
    const anchor = boundary && this.#clearAnchor(boundary);
    if (!anchor || !Array.isArray(scope) || !Array.isArray(starred)
        || [...scope, ...starred].some(id => typeof id !== 'string' || !id)) {
      throw new Error('invalid clear boundary');
    }
    const { chat, key, messageTimestamp } = anchor;
    const through = boundary.ts;
    const reviewed = new Set(scope);
    if (!reviewed.has(boundary.id)) throw new Error('clear anchor was not reviewed');
    for (const row of this.#rawThrough(chat, through)) {
      if (!reviewed.has(row.id)) throw new Error('messages changed since the clear was prepared');
    }
    const echoKey = JSON.stringify([chat, through, boundary.id]);
    if (this.#clearEchoes.get(echoKey)?.sock === sock) throw new Error('clear already requested');
    if (this.#clearEchoes.size >= 128) this.#clearEchoes.delete(this.#clearEchoes.keys().next().value!);
    const echo: ClearEcho = {
      sock, range: { event: 'chatClearRange', chat, through, keepStarred: true, scope },
      starred: new Set(starred), applied: false,
    };
    this.#clearEchoes.set(echoKey, echo);
    try {
      const change = { clear: true as const, keepStarred: true, lastMessages: [{ key, messageTimestamp }] };
      await sock.chatModify(change, chat);
      if (!this.#currentStatusSocket(sock, connection)) throw new Error('connection changed during clear');
      if (!echo.applied) {
        this.#applyClear(echo.range, echo.starred);
        echo.applied = true;
      }
      return null;
    } catch (error) {
      this.#clearEchoes.delete(echoKey);
      throw error;
    }
  }

  async deleteChat(params: P<'deleteChat'>): R<'deleteChat'> {
    const s = this.#live();
    if (!('boundary' in params)) {
      const { chat } = params;
      const lastMessages = this.#newest(chat);
      if (lastMessages.length) await s.chatModify({ delete: true, lastMessages }, chat);
      this.#commit(() => { this.#store.dropRaw(chat); this.#store.push({ event: 'chatGone', chat }) });
      return null;
    }

    // No top-level chat in a scoped request: an older bridge must fail it,
    // rather than silently taking the legacy whole-chat path.
    const { chat: target, id, ts: through } = params.boundary ?? {};
    if ('chat' in params || typeof target !== 'string') throw new Error('invalid scoped chat deletion');
    const chat = this.id(target);
    if (!chat || (!isJidGroup(chat) && !chat.endsWith('@s.whatsapp.net') && !chat.endsWith('@lid'))) {
      throw new Error('unsupported chat for deletion');
    }
    const anchor = this.#scopedRaw(chat, id);
    if (!anchor || !Number.isSafeInteger(through) || through <= 0 || Number(anchor.messageTimestamp) !== through) {
      throw new Error('no valid message boundary for chat deletion');
    }
    const { key, messageTimestamp, participant } = anchor;
    if (isJidGroup(chat) && !key.fromMe && !key.participant) {
      if (!participant) throw new Error('no group sender for chat deletion boundary');
      key.participant = participant;
    }

    // Capture IDs before awaiting WhatsApp, including only the confirmed
    // range. A message arriving during the call can share its last second.
    const ids: string[] = [];
    let after = '';
    while (true) {
      const page = this.#store.rawAfter(chat, after, 300);
      for (const row of page) {
        if (row.chat !== chat) break;
        if (row.id === id || (row.ts > 0 && row.ts < through)) ids.push(row.id);
      }
      const last = page.at(-1);
      if (page.length < 300 || last?.chat !== chat) break;
      after = last.id;
    }
    if (!ids.includes(id)) throw new Error('chat deletion boundary is not stored');

    await s.chatModify({ delete: true, lastMessages: [{ key, messageTimestamp }] }, chat);
    if (this.#sock !== s) throw new Error('connection changed during chat deletion');
    this.#commit(() => {
      for (const id of ids) {
        this.#store.dropMessage(chat, id);
        this.#store.push({ event: 'delete', chat, id });
      }
      this.#store.push({ event: 'chatGone', chat });
    });
    return null;
  }

  async leave({ chat }: P<'leave'>): R<'leave'> {
    await this.#live().groupLeave(chat);
    return null;
  }

  async callLink({ video }: P<'callLink'>): R<'callLink'> {
    this.#assertCallsAllowed();
    const token = await this.#live().createCallLink(video ? 'video' : 'audio');
    if (!token) throw new Error('WhatsApp did not return a link');
    return { url: `${video ? CALL_VIDEO_PREFIX : CALL_AUDIO_PREFIX}${token}` };
  }

  #assertCallsAllowed() {
    if (this.#proxyAgent) throw new Error('Calls are disabled while using a preview proxy.');
  }

  #calling(): CallCenter {
    this.#assertCallsAllowed();
    this.#live();
    const calls = this.#calls;
    if (!calls) throw new Error('Calls are not available on this connection.');
    return calls;
  }

  async call(params: P<'call'>): R<'call'> {
    return this.#calling().place(params);
  }

  async joinCall(params: P<'joinCall'>): R<'joinCall'> {
    return this.#calling().joinLink(params);
  }

  async answer(params: P<'answer'>): R<'answer'> {
    return this.#calling().answer(params);
  }

  async decline({ id }: P<'decline'>): R<'decline'> {
    return this.#calling().decline({ id });
  }

  async hangup({ id }: P<'hangup'>): R<'hangup'> {
    return this.#calling().hangup({ id });
  }

  async callMute({ id, muted }: P<'callMute'>): R<'callMute'> {
    return this.#calling().mute({ id, muted });
  }

  async callSpeakerMute(params: P<'callSpeakerMute'>): R<'callSpeakerMute'> {
    return this.#calling().speakerMute(params);
  }

  async callDevices(): R<'callDevices'> {
    this.#assertCallsAllowed();
    return listCallDevices();
  }

  async callDevice(params: P<'callDevice'>): R<'callDevice'> {
    return this.#calling().device(params);
  }

  async callVideo({ id, on }: P<'callVideo'>): R<'callVideo'> {
    return this.#calling().video({ id, on });
  }

  /**
   * Our About. WhatsApp now keeps it as a "text status", which can have an emoji and can
   * run out; accounts that never changed theirs since still have the older kind.
   */
  async #about(s: WASocket, me: string): Promise<string> {
    const ask = async <T>(name: string, parser: (node: BinaryNode) => T): Promise<T | undefined> => {
      const q = new USyncQuery().withUser(new USyncUser().withId(me));
      q.protocols.push({ name, parser, getQueryElement: () => ({ tag: name, attrs: {} }), getUserElement: () => null });
      const answer = await s.executeUSyncQuery(q).catch(e => log('warn', `reading ${name}`, e));
      return (answer?.list[0] as Record<string, T> | undefined)?.[name];
    };
    const now = await ask('text_status', node => {
      const { text = '', ephemeral_duration_sec: lasts, last_update_time: since } = node.attrs;
      const emoji = getBinaryNodeChild(node, 'emoji')?.attrs.content ?? '';
      const over = Number(lasts) > 0 && Number(since) > 0 && (Number(since) + Number(lasts)) * 1000 < Date.now();
      return { shape: Object.keys(node.attrs), text: over ? '' : [emoji, text].filter(Boolean).join(' ') };
    });
    // Some keep theirs empty with a character that cannot be seen.
    const blank = !!now?.text && !/[^\p{C}\p{Z}\u115f\u1160\u2800\u3164\uffa0]/u.test(now.text);
    const old = now?.text ? '' : await ask('status', node => node.content?.toString() ?? '');
    // Only the shape: what it says is private.
    log('info', `about: new kind ${now ? `[${now.shape}] ${now.text.length}${blank ? ' blank' : ''}` : 'none'}, old kind ${old?.length ?? 'none'}`);
    return blank ? '' : now?.text || old || '';
  }

  async account(): R<'account'> {
    const s = this.#live();
    const me = jidNormalizedUser(s.user!.id);
    // Each is worth showing without the others.
    const or = async <T>(what: Promise<T>, instead: T) => what.catch(e => { log('warn', 'reading account', e); return instead; });
    const [privacy, about, timer, handle] = await Promise.all([
      this.#loadPrivacy(s, 3_000),
      or(this.#about(s, me), ''),
      or(this.#loadDisappearingMode(s, 3_000), undefined),
      or(this.#loadUsername(s), null),
    ]);
    if (timer !== undefined) {
      this.#timer = timer;
      this.#timerSock = s;
      this.#timerAt = Date.now();
    }
    return {
      name: s.user?.name ?? '', username: handle ?? null, about, timer: this.#timer,
      privacy,
    };
  }

  async setPrivacy({ name, value }: P<'setPrivacy'>): R<'setPrivacy'> {
    const s = this.#live();
    const set: Record<string, (value: never) => Promise<void>> = {
      last: s.updateLastSeenPrivacy, online: s.updateOnlinePrivacy, profile: s.updateProfilePicturePrivacy, status: s.updateStatusPrivacy,
      readreceipts: s.updateReadReceiptsPrivacy, groupadd: s.updateGroupsAddPrivacy, calladd: s.updateCallPrivacy, messages: s.updateMessagesPrivacy,
    };
    if (!Object.hasOwn(set, name)) throw new Error('unknown privacy setting');
    await set[name]!(value as never);
    if (this.#privacy?.sock === s) {
      this.#privacy.values[name] = value;
      this.#privacy.at = Date.now();
    }
    return null;
  }

  async setTimer({ seconds }: P<'setTimer'>): R<'setTimer'> {
    const s = this.#live();
    await s.updateDefaultDisappearingMode(seconds);
    this.#timer = seconds;
    this.#timerSock = s;
    this.#timerAt = Date.now();
    return null;
  }

  async setProfile({ name, about, username }: P<'setProfile'>): R<'setProfile'> {
    const s = this.#live();
    if (name !== undefined) await s.updateProfileName(name);
    if (about !== undefined) await s.updateProfileStatus(about);
    if (username !== undefined) await (username ? s.setUsername(username) : s.removeUsername());
    return null;
  }

  async setPhoto({ path }: P<'setPhoto'>): R<'setPhoto'> {
    const s = this.#live();
    if (path === null) await s.removeProfilePicture(jidNormalizedUser(s.user!.id));
    // Baileys' own function needs an image library; Dak has already made the picture.
    else await s.query({ tag: 'iq', attrs: { to: S_WHATSAPP_NET, type: 'set', xmlns: 'w:profile:picture' }, content: [{ tag: 'picture', attrs: { type: 'image' }, content: readFileSync(path) }] });
    return null;
  }

  async createGroup({ name, people }: P<'createGroup'>): R<'createGroup'> {
    const g = await this.#live().groupCreate(name, people);
    this.#commit(() => { this.#groups.set(g.id, g); this.#groupNames([g]); this.#members(g); });
    return { chat: g.id };
  }

  #groupOwnIds(sock: WASocket): string[] {
    const me = sock.authState?.creds.me;
    return [sock.user?.id, sock.user?.lid, me?.id, me?.lid, this.#me]
      .filter((id): id is string => typeof id === 'string' && !!id);
  }

  #checkGroupSocket(sock: WASocket) {
    if (this.#sock !== sock || sock.getStatus() !== 'open') throw new GroupFailure('group offline');
  }

  #groupAccount(sock: WASocket): string {
    return jidNormalizedUser(sock.user?.id ?? sock.authState?.creds.me?.id ?? '');
  }

  async #groupContext(sock: WASocket, chat: string, community = false) {
    if (!groupId(chat)) throw new GroupFailure('group invalid');
    const owner = this.#groupAccount(sock);
    const meta = community ? await sock.communityMetadata(chat) : await sock.groupMetadata(chat);
    this.#checkGroupSocket(sock);
    if (!owner || this.#groupAccount(sock) !== owner) throw new GroupFailure('group offline');
    if (meta.id !== chat || (community && meta.isCommunity !== true)) throw new GroupFailure('group invalid');
    const own = this.#groupOwnIds(sock);
    // Check that this is our group before filing identities it names.
    groupAccess(meta, own, this.id);
    this.#commit(() => {
      for (const p of meta.participants) this.#learn(p.lid ?? p.id, p.phoneNumber ?? p.id);
      this.#learn(meta.owner, meta.ownerPn);
    });
    return { meta, access: groupAccess(meta, own, this.id) };
  }

  async groupMetadata({ chat }: P<'groupMetadata'>): R<'groupMetadata'> {
    return groupCall(async () => {
      const { meta, access } = await this.#groupContext(this.#live(), chat);
      return groupSnapshot(meta, access);
    });
  }

  async communities(): R<'communities'> {
    return groupCall(async () => {
      const sock = this.#live();
      const owner = this.#groupAccount(sock);
      if (!owner) throw new GroupFailure('group offline');
      const result = await browseCommunities(sock, () => {
        this.#checkGroupSocket(sock);
        if (this.#groupAccount(sock) !== owner) throw new GroupFailure('group offline');
      });
      return { ...result, ...(supportsCommunityJoin(sock) ? { subgroupJoin: true } : {}) };
    });
  }

  async #communitySubgroup(
    target: P<'communitySubgroupPreview'>,
    approval?: boolean,
  ): R<'communitySubgroupJoin'> {
    const sock = this.#live();
    if (!supportsCommunityJoin(sock)) throw new GroupFailure('community join unavailable');
    const { parent, child } = target;
    if (!groupId(parent) || !groupId(child) || parent === child) throw new GroupFailure('group invalid');
    const owner = this.#groupAccount(sock);
    const checkSession = () => {
      this.#checkGroupSocket(sock);
      if (!owner || this.#groupAccount(sock) !== owner) throw new GroupFailure('group offline');
      if (this.#store.hasChatLock(parent) || this.#store.hasChatLock(child)) throw new GroupFailure('group refused');
    };
    const joined = async () => {
      const { meta, access } = await this.#groupContext(sock, child);
      checkSession();
      if (meta.linkedParent !== parent || meta.isCommunity || meta.suspended) throw new GroupFailure('group invalid');
      this.#groups.delete(child);
      return { outcome: 'joined' as const, group: groupSnapshot(meta, access) };
    };
    const inspect = async () => {
      checkSession();
      // Only current members of the parent may inspect or join its subgroups.
      await this.#groupContext(sock, parent, true);
      checkSession();
      const info = await inspectCommunitySubgroup(sock, target, this.#groupOwnIds(sock), this.id);
      checkSession();
      return info;
    };
    if (approval === undefined) {
      const info = await inspect();
      if (info.member) return joined();
      if (info.pending) return { outcome: 'pending' };
      return { outcome: 'ready', subject: info.subject, approval: info.approval };
    }
    let joining = this.#communitySubgroupJoins.get(sock);
    if (!joining) {
      joining = new Set();
      this.#communitySubgroupJoins.set(sock, joining);
    }
    if (joining.has(child)) throw new GroupFailure('group failed');
    joining.add(child);
    try {
      const info = await inspect();
      if (info.member) return joined();
      if (info.pending) return { outcome: 'pending' };
      if (info.approval !== approval) throw new GroupFailure('community join approval changed');
      const result = await sock.communityJoinGroup(parent, child, info.kind);
      checkSession();
      if (result?.jid !== child) throw new GroupFailure('group invalid');
      if (result.outcome === 'pending') return { outcome: 'pending' };
      if (result.outcome !== 'joined') throw new GroupFailure('group invalid');
      return await joined();
    } finally {
      joining.delete(child);
    }
  }

  async communitySubgroupPreview(target: P<'communitySubgroupPreview'>): R<'communitySubgroupPreview'> {
    return groupCall(() => this.#communitySubgroup(target));
  }

  async communitySubgroupJoin(target: P<'communitySubgroupJoin'>): R<'communitySubgroupJoin'> {
    return groupCall(async () => {
      if (typeof target.approval !== 'boolean') throw new GroupFailure('group invalid');
      return this.#communitySubgroup(target, target.approval);
    });
  }

  async groupEdit({ chat, edit }: P<'groupEdit'>): R<'groupEdit'> {
    return groupCall(async () => {
      const sock = this.#live();
      try {
        const { access } = await this.#groupContext(sock, chat);
        const result = await editGroup(sock, chat, edit, access, this.id);
        this.#checkGroupSocket(sock);
        this.#groups.delete(chat);
        if (edit.kind === 'picture') this.#pictureChanged(chat, edit.jpeg === null);
        return result;
      } finally {
        // After the reply has settled, refresh the watched group. This also
        // reconciles permissions if the server refused a stale UI action.
        if (groupId(chat)) setImmediate(() => {
          if (this.#sock === sock && sock.getStatus() === 'open') this.#emit({ event: 'groupChanged', chat });
        });
      }
    });
  }

  async groupInviteLink({ chat, reset }: P<'groupInviteLink'>): R<'groupInviteLink'> {
    return groupCall(async () => {
      const sock = this.#live();
      const { access } = await this.#groupContext(sock, chat);
      const result = await groupLink(sock, chat, reset, access);
      this.#checkGroupSocket(sock);
      return result;
    });
  }

  #privateInvite(sock: WASocket, chat: string, id: string) {
    if (!this.#groupAccount(sock) || !privateInviteAddress(chat, id)) throw new GroupFailure('group invalid');
    const source = this.#actionSource(chat, id);
    const invite = privateGroupInvite(source, chat, id, this.#groupOwnIds(sock), this.id, Math.floor(Date.now() / 1000));
    if (!invite) throw new GroupFailure('group refused');
    return invite;
  }

  async groupInvitePreview(target: P<'groupInvitePreview'>): R<'groupInvitePreview'> {
    return groupCall(async () => {
      const sock = this.#live();
      if (!('code' in target)) return this.#privateInvite(sock, target.chat, target.id).preview;
      if ('chat' in target || 'id' in target || !inviteCode(target.code)) throw new GroupFailure('group invalid');
      const result = await sock.groupGetInviteInfo(target.code);
      this.#checkGroupSocket(sock);
      return invitePreview(result);
    });
  }

  async #joinPrivateInvite(sock: WASocket, chat: string, id: string): R<'groupInviteJoin'> {
    const source = this.#privateInvite(sock, chat, id);
    const owner = this.#groupAccount(sock);
    let joining = this.#privateInviteJoins.get(sock);
    if (!joining) {
      joining = new Set();
      this.#privateInviteJoins.set(sock, joining);
    }
    const key = `${owner}:${source.chat}`;
    if (joining.has(key)) throw new GroupFailure('group failed');
    joining.add(key);
    try {
      const accepted = source.community
        ? await sock.communityAcceptInviteV4(source.key, source.invite)
        : await sock.groupAcceptInviteV4(source.key, source.invite);
      this.#checkGroupSocket(sock);
      if (this.#groupAccount(sock) !== owner) throw new GroupFailure('group offline');
      if (accepted !== source.chat) throw new GroupFailure('group failed');
      // The pinned socket also publishes an expired card for this original
      // key. Retain a guard against older history making it actionable again.
      this.#store.blockQuote(this.id(chat), id);
      const { meta, access } = await this.#groupContext(sock, source.chat, source.community);
      if ((meta.isCommunity === true) !== source.community) throw new GroupFailure('group invalid');
      return groupSnapshot(meta, access);
    } finally {
      joining.delete(key);
    }
  }

  async groupInviteJoin(target: P<'groupInviteJoin'>): R<'groupInviteJoin'> {
    return groupCall(async () => {
      const sock = this.#live();
      if (!('code' in target)) return this.#joinPrivateInvite(sock, target.chat, target.id);
      const { code } = target;
      if ('chat' in target || 'id' in target || !inviteCode(code)) throw new GroupFailure('group invalid');
      const preview = invitePreview(await sock.groupGetInviteInfo(code));
      this.#checkGroupSocket(sock);
      // The pinned accept API does not expose a join-request acknowledgement.
      // For approval-only groups leave the application flow to the phone.
      if (preview.approval) throw new GroupFailure('group approval required');
      const chat = await sock.groupAcceptInvite(code);
      this.#checkGroupSocket(sock);
      if (chat !== preview.chat) throw new GroupFailure('group failed');
      const { meta, access } = await this.#groupContext(sock, chat);
      return groupSnapshot(meta, access);
    });
  }

  #mediaDownloadOptions() {
    return this.#proxyAgent ? { agent: this.#proxyAgent } : {};
  }

  async #downloadStream(sock: WASocket, message: WAMessage, transfer: typeof downloadMediaMessage, allowReupload: boolean) {
    const options = this.#mediaDownloadOptions();
    const context = allowReupload ? { logger: waLogger, reuploadRequest: sock.updateMediaMessage } : undefined;
    try {
      return await transfer(message, 'stream', options, context);
    } catch (error) {
      // Baileys retries 404/410, but an expired or revoked CDN token returns
      // 403. Ask the phone once for a fresh media URL and retry the transfer.
      if (!allowReupload || mediaStatus(error) !== 403) throw error;
      let refreshed: WAMessage | undefined;
      let timer: NodeJS.Timeout | undefined;
      try {
        refreshed = await Promise.race([
          sock.updateMediaMessage(message),
          new Promise<undefined>(resolve => {
            timer = setTimeout(() => resolve(undefined), 30_000);
            timer.unref?.();
          }),
        ]);
      } catch {
        refreshed = undefined;
      } finally {
        if (timer) clearTimeout(timer);
      }
      if (!refreshed?.message) throw error;
      this.#commit(() => {
        const chat = refreshed!.key.remoteJid && this.id(refreshed!.key.remoteJid);
        const id = refreshed!.key.id;
        const ts = num(refreshed!.messageTimestamp);
        if (chat && id && ts > 0) {
          this.#store.putRaw(chat, id, ts, proto.WebMessageInfo.encode(proto.WebMessageInfo.fromObject(refreshed!)).finish());
        }
      });
      return await transfer(refreshed, 'stream', options, context);
    }
  }

  async download(params: P<'download'>, transfer = downloadMediaMessage): R<'download'> {
    const { chat, id, bounded, motion } = params;
    if (bounded !== undefined && (bounded === null || typeof bounded !== 'object' || params.dir !== undefined)) {
      throw new Error('invalid automatic download options');
    }
    if (motion !== undefined && (!motion || typeof motion !== 'object' || bounded !== undefined || params.dir !== undefined
      || (motion.kind !== 'stickerAudio' && motion.kind !== 'motionPhoto') || typeof motion.sender !== 'string' || !motion.sender
      || typeof motion.fromMe !== 'boolean' || !Number.isSafeInteger(motion.timestamp) || motion.timestamp <= 0)) {
      throw new Error('invalid motion download');
    }
    const capped = motion ?? bounded;
    const dir = capped ? capped.dir : params.dir;
    if (typeof dir !== 'string' || !dir) throw new Error('missing download directory');
    const maxBytes = capped?.maxBytes;
    if (capped && (typeof maxBytes !== 'number' || !Number.isSafeInteger(maxBytes)
      || maxBytes < 1 || maxBytes > 64 * 1024 * 1024)) {
      throw new Error('invalid automatic download limit');
    }
    const byteLimit = motion?.kind === 'stickerAudio' ? Math.min(maxBytes!, 1_000_000) : maxBytes;
    if (chat === STATUS_CHAT) throw new Error('file not found');
    const lookup = () => {
      const m = capped ? this.#scopedRaw(chat, id) : this.#raw(chat, id);
      // isViewOnce is a socket-only key property. The store's protection
      // marker also covers it after protobuf encoding has dropped that flag.
      const info = m && !m.key.isViewOnce && !this.#store.isQuoteBlocked(this.id(chat), id) && body(m.message)?.media;
      if (!m || !info || motionChild(m.message)) throw new Error('file not found');
      if (motion) {
        const canonical = this.id(chat);
        const sender = this.#motionSender(canonical, m);
        const deadline = this.#motionDeadline(canonical, m);
        if (!sender || sender !== motion.sender
          || !!m.key.fromMe !== motion.fromMe || num(m.messageTimestamp) !== motion.timestamp
          || this.#store.hasChatLock(canonical) || this.#store.hasChatLock(m.key.remoteJid!)
          || deadline === false) {
          throw new Error('motion source not available');
        }
        if (motion.kind === 'motionPhoto') {
          const clip = this.#motionClip(canonical, m, sender);
          if (!clip) throw new Error('motion source not available');
          if (num(clip.video.fileLength) > byteLimit!) throw new Error('attachment exceeds automatic download limit');
          return { m: { ...clip.m, message: { videoMessage: clip.video } }, info, stickerPack: undefined, derived: {
            extension: '.mp4', key: clip.m.key.id!,
            bytes: proto.Message.VideoMessage.encode(clip.video).finish(),
            deadline: Math.min(deadline ?? Infinity, clip.deadline ?? Infinity),
          } };
        }
        const sound = body(m.message)?.kind === 'sticker' && stickerSound(m.message);
        if (!sound) throw new Error('motion source not available');
        if (num(sound.audio.fileLength) > byteLimit!) throw new Error('attachment exceeds automatic download limit');
        return { m: { ...m, message: { audioMessage: sound.audio } }, info, stickerPack: undefined, derived: {
          extension: sound.extension, key: id,
          bytes: proto.Message.AudioMessage.encode(sound.audio).finish(), deadline: deadline ?? Infinity,
        } };
      }
      if (maxBytes !== undefined && (info.size ?? 0) > maxBytes) throw new Error('attachment exceeds automatic download limit');
      const pack = info.stickerPack && normalizeMessageContent(m.message)?.stickerPackMessage;
      if (Boolean(pack) !== Boolean(bounded?.stickerPack)) throw new Error('incorrect sticker pack download request');
      return { m, info, derived: undefined, stickerPack: pack ? stickerPackFiles(pack) : undefined };
    };
    const { m, info, derived, stickerPack } = lookup();
    const sock = this.#live();
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    // The sender picks the file name, so keep only its extension, and only a plain one.
    const wanted = extname(info.name ?? '').toLowerCase();
    const ext = derived?.extension ?? (stickerPack ? '.zip'
      : /^\.[a-z0-9]{1,8}$/.test(wanted) ? wanted : (EXT[(info.mime ?? '').split(';')[0]!.trim()] ?? '.bin'));
    const path = join(dir, `${id.replace(/[^A-Za-z0-9]/g, '')}${ext}`);
    const part = `${path}.${randomBytes(8).toString('hex')}.part`;
    // Use only the stored descriptor for a derived attachment; never ask the
    // phone to reupload it.
    const stream = await this.#downloadStream(sock, m, transfer, !derived);
    let received = 0;
    try {
      await pipeline(stream, new Transform({
        transform(chunk: Buffer, _encoding, done) {
          received += chunk.length;
          if (byteLimit !== undefined && received > byteLimit) done(new Error('attachment exceeds automatic download limit'));
          else done(null, chunk);
        },
      }), createWriteStream(part, { flags: 'wx', mode: 0o600 }));
      if (this.#live() !== sock) throw new Error('download connection changed');
      const verifyMotion = (current: ReturnType<typeof lookup>) => {
        if (derived && (!current.derived || current.derived.key !== derived.key
          || !Buffer.from(derived.bytes).equals(current.derived.bytes))) throw new Error('motion source changed');
        return Math.min(derived?.deadline ?? Infinity, current.derived?.deadline ?? Infinity);
      };
      let motionExpiresAt = verifyMotion(lookup());
      if (motionExpiresAt <= Math.floor(Date.now() / 1000)) throw new Error('motion source expired');
      await rename(part, path);
      if (this.#store.isCleared(this.id(chat), id)) {
        await rm(path, { force: true });
        throw new Error('file not found');
      }
      if (derived) {
        try {
          if (this.#live() !== sock) throw new Error('download connection changed');
          motionExpiresAt = Math.min(motionExpiresAt, verifyMotion(lookup()));
          if (motionExpiresAt <= Math.floor(Date.now() / 1000)) throw new Error('motion source expired');
        } catch (error) {
          await rm(path, { force: true });
          throw error;
        }
      }
      return { path, ...(stickerPack ? { stickerPack } : {}),
        ...(Number.isFinite(motionExpiresAt) ? { motionExpiresAt } : {}) };
    } finally {
      await rm(part, { force: true });
    }
  }

  async fullPhoto({ chat }: P<'fullPhoto'>): R<'fullPhoto'> {
    if (this.#proxyAgent) throw new Error('Profile photo downloads are disabled while using a preview proxy.');
    if (typeof chat !== 'string' || !PHOTO_JID.test(chat)) throw new Error('invalid chat');
    const gen = this.#photoGen;
    const sock = this.#live();
    const deadline = Date.now() + PHOTO_TOTAL_MS;
    const scope = new AbortController();
    this.#photoAborts.add(scope);
    try {
      let fetched: { bytes: Buffer; ext: string } | undefined;
      for (let attempt = 0; attempt < PHOTO_LOOKUP_ATTEMPTS; attempt++) {
        if (gen !== this.#photoGen) return { path: null };
        const held = await this.#acquirePhotoSlot(deadline);
        if (!held) throw new Error('profile photo timed out');
        try {
          if (!(await this.#waitPhotoTurn(deadline, gen))) throw new Error('profile photo timed out');
          if (gen !== this.#photoGen) return { path: null };
          const remaining = deadline - Date.now();
          if (remaining <= 0) throw new Error('profile photo timed out');
          const lookupMs = Math.max(1, Math.min(PHOTO_QUERY_MS, remaining));
          let url: string | undefined | null;
          try {
            const lookup = Promise.resolve().then(() => sock.profilePictureUrl(jidNormalizedUser(chat), 'image', lookupMs));
            url = await withTimeout(abortable(lookup, scope.signal), lookupMs + 100);
          } catch (e) {
            if (isPhotoDenied(e)) return { path: null };
            if (gen !== this.#photoGen) return { path: null };
            if (this.#photoSocketLost(sock)) {
              if (e instanceof Error && e.message.includes('profile photo')) throw e;
              throw new Error('profile photo unavailable');
            }
            const now = Date.now();
            this.#notePhotoLookupFailure(e, attempt, now);
            if (attempt + 1 < PHOTO_LOOKUP_ATTEMPTS && deadline - now > 150) continue;
            if (e instanceof Error && e.message.includes('profile photo')) throw e;
            throw new Error('profile photo unavailable');
          }
          if (gen !== this.#photoGen) return { path: null };
          if (!url) return { path: null };
          fetched = await this.#fetchProfilePhoto(photoUrl(url), deadline, gen);
          if (gen !== this.#photoGen) return { path: null };
        } finally {
          this.#releasePhotoSlot();
        }
        break;
      }
      if (!fetched) throw new Error('profile photo timed out');
      // Only the one being looked at is kept.
      const dir = this.#photoDir();
      return await this.#photoLocked(async () => {
        if (gen !== this.#photoGen) return { path: null };
        await mkdir(dir, { recursive: true, mode: 0o700 });
        for (const old of await readdir(dir)) if (old.startsWith('full-')) await rm(join(dir, old), { force: true });
        if (gen !== this.#photoGen) return { path: null };
        const path = join(dir, `full-${randomBytes(8).toString('hex')}${fetched.ext}`);
        await writeFile(path, fetched.bytes, { mode: 0o600 });
        if (gen !== this.#photoGen) {
          await rm(path, { force: true }).catch(() => {});
          return { path: null };
        }
        return { path };
      });
    } finally {
      this.#photoAborts.delete(scope);
    }
  }

  // Serialize invalidation with disk writes. A lookup started before the
  // notification may finish, but cannot overwrite the subsequent refresh.
  #invalidating = new Map<string, Promise<void>>();
  #pictureChanged(chat: string, removed: boolean) {
    if (!PHOTO_JID.test(chat)) return;
    const key = photoKey(chat);
    const gen = this.#photoGen;
    const previous = this.#invalidating.get(key) ?? this.#photoInflight.get(key);
    const task = (async () => {
      await previous?.catch(() => {});
      if (gen !== this.#photoGen) return;
      if (removed) return this.#rememberMissingPhoto(key, gen);
      await this.#photoLocked(async () => {
        const current = await this.#ensurePhotoCacheLocked();
        if (gen !== this.#photoGen) return;
        const old = current.entries[key];
        if (!old) return;
        const entries = { ...current.entries };
        delete entries[key];
        this.#photoCache = { entries };
        await this.#persistPhotoEntriesLocked(entries, gen);
        if (old.file) await this.#removePhotoFiles([old.file], gen);
      });
    })().catch(e => log('warn', 'invalidating contact picture', e));
    this.#invalidating.set(key, task);
    this.#emit({ event: 'photoChanged', chat, removed });
    void task.finally(() => { if (this.#invalidating.get(key) === task) this.#invalidating.delete(key); });
  }

  async profilePhoto({ chat }: P<'profilePhoto'>): R<'profilePhoto'> {
    if (this.#proxyAgent) throw new Error('Profile photo downloads are disabled while using a preview proxy.');
    if (typeof chat !== 'string' || !PHOTO_JID.test(chat)) throw new Error('invalid chat');
    const jid = jidNormalizedUser(chat);
    const key = photoKey(this.id(jid));
    while (this.#invalidating.has(key)) await this.#invalidating.get(key);
    for (let attempt = 0; attempt < 2; attempt++) {
      const gen = this.#photoGen;
      const entries = await this.#photoEntries();
      if (gen !== this.#photoGen) continue;
      const entry = entries[key];
      const now = Date.now();
      if (entry && entry.expires > now) {
        if (entry.missing) return { path: null };
        const path = this.#photoPath(entry.file!);
        const exists = await isPhotoFile(path);
        if (gen !== this.#photoGen) continue;
        if (exists) return { path };
      }
      let stale: string | undefined;
      if (entry && !entry.missing && entry.file) {
        const path = this.#photoPath(entry.file);
        if (await isPhotoFile(path)) stale = path;
        if (gen !== this.#photoGen) continue;
      }
      const sock = this.#sock && this.#sock.getStatus() === 'open' ? this.#sock : undefined;
      if (!sock) {
        if (stale) return { path: stale };
        if (entry?.missing) return { path: null };
        throw new Error('offline');
      }
      const pending = this.#photoInflight.get(key);
      if (this.#invalidating.has(key)) return this.profilePhoto({chat});
      if (pending) return pending;
      const task = this.#refreshProfilePhoto(key, chat, sock, gen, stale);
      this.#photoInflight.set(key, task);
      try { return await task; } finally { if (this.#photoInflight.get(key) === task) this.#photoInflight.delete(key); }
    }
    throw new Error('offline');
  }

  async #refreshProfilePhoto(key: string, chat: string, sock: WASocket, gen: number, stale?: string): Promise<{ path: string | null }> {
    if (this.#proxyAgent) throw new Error('Profile photo downloads are disabled while using a preview proxy.');
    const deadline = Date.now() + PHOTO_TOTAL_MS;
    const scope = new AbortController();
    this.#photoAborts.add(scope);
    try {
      for (let attempt = 0; attempt < PHOTO_LOOKUP_ATTEMPTS; attempt++) {
        if (gen !== this.#photoGen) return { path: null };
        const held = await this.#acquirePhotoSlot(deadline);
        if (!held) throw new Error('profile photo timed out');
        try {
          if (!(await this.#waitPhotoTurn(deadline, gen))) throw new Error('profile photo timed out');
          if (gen !== this.#photoGen) return { path: null };
          const remaining = deadline - Date.now();
          if (remaining <= 0) throw new Error('profile photo timed out');
          const lookupMs = Math.max(1, Math.min(PHOTO_QUERY_MS, remaining));
          let url: string | undefined | null;
          try {
            const lookup = Promise.resolve().then(() => sock.profilePictureUrl(chat, 'preview', lookupMs));
            url = await withTimeout(abortable(lookup, scope.signal), lookupMs + 100);
          } catch (e) {
            if (isPhotoDenied(e)) {
              if (gen === this.#photoGen) await this.#rememberMissingPhoto(key, gen).catch(() => {});
              return { path: null };
            }
            if (gen !== this.#photoGen) return { path: null };
            if (this.#photoSocketLost(sock)) {
              if (stale) return { path: stale };
              if (e instanceof Error && e.message.includes('profile photo')) throw e;
              throw new Error('profile photo unavailable');
            }
            const now = Date.now();
            this.#notePhotoLookupFailure(e, attempt, now);
            if (attempt + 1 < PHOTO_LOOKUP_ATTEMPTS && deadline - now > 150) continue;
            if (e instanceof Error && e.message.includes('profile photo')) throw e;
            throw new Error('profile photo unavailable');
          }
          if (gen !== this.#photoGen) return { path: null };
          if (url == null) {
            await this.#rememberMissingPhoto(key, gen).catch(() => {});
            return { path: null };
          }
          const target = photoUrl(url);
          const fetched = await this.#fetchProfilePhoto(target, deadline, gen);
          if (gen !== this.#photoGen) return { path: null };
          const saved = await this.#savePhoto(key, gen, fetched.bytes, fetched.ext);
          if (!saved) return { path: null };
          return { path: saved };
        } finally {
          this.#releasePhotoSlot();
        }
      }
      throw new Error('profile photo timed out');
    } catch (e) {
      if (gen !== this.#photoGen) return { path: null };
      if (e instanceof Error && e.message.includes('profile photo')) throw e;
      if (this.#photoSocketLost(sock) && stale) return { path: stale };
      throw new Error('profile photo unavailable');
    } finally {
      this.#photoAborts.delete(scope);
    }
  }

  /** Records a failed lookup's shared pause or next-attempt spacing. */
  #notePhotoLookupFailure(error: unknown, attempt: number, now: number) {
    if (isPhotoRateLimited(error)) {
      this.#photoRateLimitedUntil = Math.max(this.#photoRateLimitedUntil, now + PHOTO_RATE_LIMIT_PAUSE_MS);
    } else {
      this.#photoNextAt = Math.max(this.#photoNextAt, now + PHOTO_RETRY_BASE_MS * (attempt + 1));
    }
  }

  /** Spaces new lookups and honours a shared pause after WhatsApp refuses a burst. */
  async #waitPhotoTurn(deadline: number, gen: number): Promise<boolean> {
    for (;;) {
      const now = Date.now();
      const until = Math.max(this.#photoNextAt, this.#photoRateLimitedUntil);
      if (until <= now) {
        if (gen !== this.#photoGen) return false;
        this.#photoNextAt = now + PHOTO_SPACING_MS;
        return true;
      }
      if (until >= deadline) return false;
      await new Promise<void>(resolve => setTimeout(resolve, Math.min(until - now, 500)));
      if (gen !== this.#photoGen) return false;
    }
  }

  async #fetchProfilePhoto(url: string, deadline: number, gen: number): Promise<{ bytes: Buffer; ext: string }> {
    if (this.#proxyAgent) throw new Error('Profile photo downloads are disabled while using a preview proxy.');
    const remaining = deadline - Date.now();
    if (remaining <= 0) throw new Error('profile photo timed out');
    const wait = Math.max(1, Math.min(PHOTO_FETCH_MS, remaining));
    const controller = new AbortController();
    this.#photoAborts.add(controller);
    const work = (async () => {
      const res = await fetch(url, {
        method: 'GET',
        redirect: 'manual',
        signal: controller.signal,
        headers: { accept: 'image/jpeg,image/png,image/webp' },
      });
      if (res.type === 'opaqueredirect' || res.redirected || (res.status >= 300 && res.status < 400)) throw new Error('profile photo redirect rejected');
      if (res.status !== 200) throw new Error('profile photo request failed');
      const mime = (photoHeader(res.headers, 'content-type') ?? '').split(';', 1)[0]!.trim().toLowerCase();
      const ext = PHOTO_TYPES[mime];
      if (!ext) throw new Error('unexpected profile photo content type');
      const length = photoHeader(res.headers, 'content-length');
      if (length != null) {
        const trimmed = length.trim();
        if (!/^\d+$/.test(trimmed)) throw new Error('invalid profile photo size');
        if (Number(trimmed) > PHOTO_MAX_BYTES) throw new Error('profile photo exceeds size limit');
      }
      const bytes = await readPhotoBody(res, PHOTO_MAX_BYTES);
      if (gen !== this.#photoGen) throw new Error('profile photo reset');
      return { bytes, ext };
    })();
    try {
      return await withTimeout(work, wait, () => controller.abort());
    } catch (e) {
      controller.abort();
      work.catch(() => {});
      if (gen !== this.#photoGen) throw new Error('profile photo reset');
      if (e instanceof Error && e.message.includes('profile photo')) throw e;
      if (controller.signal.aborted) throw new Error('profile photo timed out');
      throw new Error('profile photo download failed');
    } finally {
      this.#photoAborts.delete(controller);
    }
  }

  #photoDir(): string { return join(this.#dir, PHOTO_DIR); }

  #photoPath(file: string): string {
    if (!PHOTO_FILE.test(file)) throw new Error('profile photo path rejected');
    return join(this.#photoDir(), file);
  }

  #photoLocked<T>(work: () => Promise<T> | T): Promise<T> {
    const run = this.#photoLock.then(work, work);
    this.#photoLock = run.then(() => {}, () => {});
    return run;
  }

  async #ensurePhotoCacheLocked(): Promise<{ entries: Record<string, PhotoCacheEntry> }> {
    if (!this.#photoCache) {
      const entries = await readPhotoIndex(this.#photoDir());
      if (!this.#photoCache) this.#photoCache = { entries };
    }
    return this.#photoCache;
  }

  async #photoEntries(): Promise<Record<string, PhotoCacheEntry>> {
    if (this.#photoCache) return this.#photoCache.entries;
    return this.#photoLocked(async () => (await this.#ensurePhotoCacheLocked()).entries);
  }

  async #persistPhotoEntriesLocked(entries: Record<string, PhotoCacheEntry>, gen: number): Promise<boolean> {
    if (gen !== this.#photoGen) return false;
    const dir = this.#photoDir();
    const tmp = join(dir, `.index-${randomBytes(8).toString('hex')}.tmp`);
    try {
      await mkdir(dir, { recursive: true, mode: 0o700 });
      await writeFile(tmp, JSON.stringify({ v: 1, entries }), { encoding: 'utf8', flag: 'wx', mode: 0o600 });
      await rename(tmp, join(dir, 'index.json'));
      if (gen !== this.#photoGen) return false;
      this.#photoCache = { entries };
      return true;
    } catch {
      await rm(tmp, { force: true }).catch(() => {});
      log('warn', 'saving profile photo cache');
      return false;
    }
  }

  async #removePhotoFiles(files: Iterable<string>, gen: number): Promise<void> {
    for (const file of new Set(files)) {
      if (!PHOTO_FILE.test(file) || gen !== this.#photoGen) continue;
      await rm(this.#photoPath(file), { force: true }).catch(() => {});
    }
  }

  async #rememberMissingPhoto(key: string, gen: number): Promise<void> {
    await this.#photoLocked(async () => {
      if (gen !== this.#photoGen) return;
      const current = await this.#ensurePhotoCacheLocked();
      if (gen !== this.#photoGen) return;
      const old = current.entries[key];
      const now = Date.now();
      const next = { ...current.entries, [key]: { missing: true as const, expires: now + PHOTO_MISSING_TTL_MS } };
      const pruned = prunePhotoEntries(next, now);
      if (!(await this.#persistPhotoEntriesLocked(pruned.entries, gen))) return;
      const gone: string[] = [];
      if (old && !old.missing && old.file) gone.push(old.file);
      for (const removed of pruned.removed) {
        const entry = current.entries[removed];
        if (entry && !entry.missing && entry.file) gone.push(entry.file);
      }
      await this.#removePhotoFiles(gone, gen);
    });
  }

  async #savePhoto(key: string, gen: number, bytes: Buffer, ext: string): Promise<string | null> {
    return this.#photoLocked(async () => {
      if (gen !== this.#photoGen) return null;
      const current = await this.#ensurePhotoCacheLocked();
      if (gen !== this.#photoGen) return null;
      const dir = this.#photoDir();
      const file = `${randomBytes(16).toString('hex')}${ext}`;
      if (!PHOTO_FILE.test(file)) return null;
      const final = this.#photoPath(file);
      const tmp = join(dir, `.photo-${randomBytes(8).toString('hex')}.tmp`);
      try {
        await mkdir(dir, { recursive: true, mode: 0o700 });
        await writeFile(tmp, bytes, { flag: 'wx', mode: 0o600 });
        if (gen !== this.#photoGen) {
          await rm(tmp, { force: true }).catch(() => {});
          return null;
        }
        await rename(tmp, final);
      } catch {
        await rm(tmp, { force: true }).catch(() => {});
        log('warn', 'saving profile photo');
        return null;
      }
      if (gen !== this.#photoGen) {
        await rm(final, { force: true }).catch(() => {});
        return null;
      }
      const old = current.entries[key];
      const now = Date.now();
      const merged = { ...current.entries, [key]: { missing: false, file, expires: now + PHOTO_TTL_MS } };
      const pruned = prunePhotoEntries(merged, now);
      if (!(await this.#persistPhotoEntriesLocked(pruned.entries, gen))) {
        if (gen === this.#photoGen) await rm(final, { force: true }).catch(() => {});
        return null;
      }
      const gone: string[] = [];
      if (old && !old.missing && old.file && old.file !== file) gone.push(old.file);
      for (const removed of pruned.removed) {
        const entry = current.entries[removed];
        if (entry && !entry.missing && entry.file && entry.file !== file) gone.push(entry.file);
      }
      await this.#removePhotoFiles(gone, gen);
      return gen === this.#photoGen ? final : null;
    });
  }

  async #acquirePhotoSlot(deadline: number): Promise<boolean> {
    if (this.#photoActive < PHOTO_MAX_CONCURRENT) {
      this.#photoActive++;
      return true;
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) return false;
    return new Promise<boolean>(resolve => {
      let settled = false;
      let timer!: ReturnType<typeof setTimeout>;
      const settle = (granted: boolean) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(granted);
      };
      timer = setTimeout(() => {
        const i = this.#photoWaiters.indexOf(settle);
        if (i >= 0) this.#photoWaiters.splice(i, 1);
        settle(false);
      }, remaining);
      this.#photoWaiters.push(settle);
    });
  }

  #releasePhotoSlot() {
    const next = this.#photoWaiters.shift();
    if (next) next(true);
    else this.#photoActive = Math.max(0, this.#photoActive - 1);
  }

  #photoSocketLost(sock: WASocket): boolean {
    return this.#sock !== sock || sock.getStatus() !== 'open';
  }

  #resetProfilePhotos(): Promise<void> {
    this.#photoGen++;
    for (const controller of [...this.#photoAborts]) controller.abort();
    this.#photoAborts.clear();
    this.#photoInflight.clear();
    this.#photoNextAt = 0;
    this.#photoRateLimitedUntil = 0;
    this.#photoCache = { entries: {} };
    const waiters = this.#photoWaiters.splice(0);
    for (const settle of waiters) settle(false);
    return this.#photoLocked(async () => {
      try { await rm(this.#photoDir(), { recursive: true, force: true }); }
      catch { log('warn', 'clearing profile photos'); }
    });
  }

  async logout(requireRemote = false): R<'logout'> {
    if (this.#opening) await this.#opening.catch(e => log('warn', 'opening session', e));
    const sock = this.#sock;
    // Preview callers must retain the session if the unlink request fails.
    // Protocol 1 legacy callers still support explicitly forgetting offline.
    if (requireRemote) {
      if (sock?.getStatus() !== 'open') throw new Error('Reconnect before unlinking');
      await sock.logout();
      if (this.#sock === sock || this.#forgetting) await this.#forget();
      return null;
    }
    if (sock?.getStatus() === 'open') await sock.logout().catch(e => log('warn', 'logout', e));
    if (this.#sock || this.#forgetting) await this.#forget().catch(e => log('error', 'forgetting session', e));
    return null;
  }

  async close() {
    if (this.#closeTask) return this.#closeTask;
    this.#closing = true;
    clearInterval(this.#activityTimer);
    clearInterval(this.#expiryTimer);
    this.#closeTask = (async () => {
      await this.#opening?.catch(e => log('warn', 'opening session', e));
      await this.#forgetting?.catch(e => log('warn', 'forgetting session', e));
      const [sock, auth, calls] = [this.#sock, this.#auth, this.#calls];
      if (this.#favoriteWrite) this.#store.invalidateChatFavorites(this.#favoriteWrite);
      const favoriteAccount = sock && this.#favoritesAccount(sock);
      if (sock && favoriteAccount) {
        this.#favoriteClosing = { sock, account: favoriteAccount };
        if (sock.ev.isBuffering?.()) this.#store.invalidateChatFavorites(favoriteAccount);
      }
      this.#unconfirmable();
      this.#sock = undefined;
      this.#auth = undefined;
      this.#calls = undefined;
      this.#me = undefined;
      this.#groups.clear();
      await calls?.destroy().catch(e => log('warn', 'closing calls', e));
      await sock?.destroy().catch(e => {
        if (favoriteAccount) this.#store.invalidateChatFavorites(favoriteAccount);
        log('warn', 'destroying socket', e);
      });
      this.#favoriteClosing = undefined;
      if (this.#favoriteWrite) this.#store.invalidateChatFavorites(this.#favoriteWrite);
      this.#proxyAgent?.destroy();
      if (sock && sock !== this.#rejectedSocket) await auth?.saveCreds().catch(e => log('error', 'saving session at shutdown', e));
      try { auth?.close(); } catch (e) { log('warn', 'closing session store', e); }
    })();
    return this.#closeTask;
  }
}

type PhotoCacheEntry = { missing: boolean; file?: string; expires: number };

const PHOTO_DIR = 'profile-photos';
// Profile pictures stay cached across restarts for a day; contact picture
// notifications and our own edits evict them sooner. The old five minute TTL
// forced every launch to refetch every visible chat.
const PHOTO_TTL_MS = 24 * 60 * 60 * 1000;
const PHOTO_MISSING_TTL_MS = 5 * 60 * 1000;
const PHOTO_TOTAL_MS = 20_000;
const PHOTO_QUERY_MS = 5_000;
const PHOTO_FETCH_MS = 5_000;
const PHOTO_MAX_BYTES = 2 * 1024 * 1024;
const PHOTO_MAX_CONCURRENT = 2;
const PHOTO_SPACING_MS = 100;
const PHOTO_RETRY_BASE_MS = 250;
const PHOTO_RATE_LIMIT_PAUSE_MS = 1_000;
const PHOTO_LOOKUP_ATTEMPTS = 3;
const PHOTO_MAX_ENTRIES = 2048;
const PHOTO_HOST = 'pps.whatsapp.net';
const PHOTO_TYPES: Record<string, string> = {
  'image/jpeg': '.jpg', 'image/jpg': '.jpg', 'image/png': '.png', 'image/webp': '.webp',
};
const PHOTO_FILE = /^[a-f0-9]{32}\.(?:jpg|png|webp)$/;
const PHOTO_KEY = /^[a-f0-9]{64}$/;
const PHOTO_JID = /^[A-Za-z0-9][A-Za-z0-9._:+-]{0,63}@(?:s\.whatsapp\.net|lid|g\.us)$/;

function photoKey(chat: string): string {
  return createHash('sha256').update(chat).digest('hex');
}

function isPhotoRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function readPhotoEntry(value: unknown): PhotoCacheEntry | undefined {
  if (!isPhotoRecord(value)) return undefined;
  const expires = value.expires;
  if (typeof expires !== 'number' || !Number.isFinite(expires) || expires <= 0) return undefined;
  if (value.missing === true) return { missing: true, expires };
  if (typeof value.file === 'string' && PHOTO_FILE.test(value.file)) return { missing: false, file: value.file, expires };
  return undefined;
}

async function readPhotoIndex(dir: string): Promise<Record<string, PhotoCacheEntry>> {
  let parsed: unknown;
  try { parsed = JSON.parse(await readFile(join(dir, 'index.json'), 'utf8')); }
  catch { return {}; }
  if (!isPhotoRecord(parsed) || parsed.v !== 1 || !isPhotoRecord(parsed.entries)) return {};
  const entries: Record<string, PhotoCacheEntry> = {};
  for (const [key, value] of Object.entries(parsed.entries)) {
    if (!PHOTO_KEY.test(key)) continue;
    const entry = readPhotoEntry(value);
    if (entry) entries[key] = entry;
  }
  return entries;
}

function prunePhotoEntries(entries: Record<string, PhotoCacheEntry>, now: number): { entries: Record<string, PhotoCacheEntry>; removed: string[] } {
  const kept: Record<string, PhotoCacheEntry> = {};
  const removed: string[] = [];
  for (const [key, entry] of Object.entries(entries)) {
    if (entry.expires <= now) removed.push(key);
    else kept[key] = entry;
  }
  const keys = Object.keys(kept);
  if (keys.length >= PHOTO_MAX_ENTRIES) {
    keys.sort((a, b) => kept[a]!.expires - kept[b]!.expires);
    while (keys.length >= PHOTO_MAX_ENTRIES) {
      const key = keys.shift()!;
      removed.push(key);
      delete kept[key];
    }
  }
  return { entries: kept, removed };
}

async function isPhotoFile(path: string): Promise<boolean> {
  try {
    const info = await stat(path);
    return info.isFile() && info.size > 0;
  } catch { return false; }
}

function photoUrl(raw: unknown): string {
  if (typeof raw !== 'string' || raw.length === 0 || raw.length > 8192 || /[\s\\\u0000-\u001f\u007f]/.test(raw)) {
    throw new Error('unexpected profile photo URL');
  }
  let url: URL;
  try { url = new URL(raw); }
  catch { throw new Error('unexpected profile photo URL'); }
  const hostAllowed = url.hostname === PHOTO_HOST || (url.hostname.endsWith('.whatsapp.net') && url.hostname !== 'a.whatsapp.net');
  if (url.protocol !== 'https:' || !hostAllowed || url.port !== '' || url.username !== '' || url.password !== '') {
    log('warn', `profile photo URL rejected (scheme ${url.protocol.replace(':', '')}, host ${url.hostname.slice(0, 80)})`);
    throw new Error('unexpected profile photo URL');
  }
  return url.toString();
}

function mediaStatus(error: unknown): number | undefined {
  if (typeof error !== 'object' || error === null) return undefined;
  const candidate = error as { output?: { statusCode?: unknown }; status?: unknown; statusCode?: unknown };
  const status = candidate.output?.statusCode ?? candidate.status ?? candidate.statusCode;
  return typeof status === 'number' ? status : undefined;
}

function photoStatus(error: unknown): number | undefined {
  if (typeof error !== 'object' || error === null) return undefined;
  const candidate = error as {
    data?: unknown; code?: unknown; status?: unknown; statusCode?: unknown;
    output?: { statusCode?: unknown; payload?: { code?: unknown } };
  };
  for (const value of [candidate.data, candidate.code, candidate.output?.statusCode, candidate.status, candidate.statusCode, candidate.output?.payload?.code]) {
    if (typeof value === 'number' && Number.isInteger(value)) return value;
    if (typeof value === 'string' && /^\d{3}$/.test(value)) return Number(value);
  }
  return undefined;
}

function isPhotoRateLimited(error: unknown): boolean {
  if (photoStatus(error) === 429) return true;
  const message = typeof error === 'string'
    ? error
    : error instanceof Error ? error.message : '';
  return /rate[-_ ]?(?:over)?limit|too many profiles|too many requests|\b429\b/i.test(message);
}

function isPhotoDenied(error: unknown): boolean {
  const looksDenied = (message: string) => /item[-_ ]?not[-_ ]?found|not[-_ ]?found|not[-_ ]?authori[sz]ed|unauthori[sz]ed|forbidden|denied|no profile|profile picture.*(?:missing|unavailable)/.test(message.toLowerCase());
  if (typeof error === 'string') return looksDenied(error);
  if (typeof error !== 'object' || error === null) return false;
  const e = error as {
    message?: unknown; data?: unknown; code?: unknown; statusCode?: unknown;
    output?: { statusCode?: unknown; payload?: { code?: unknown } };
  };
  for (const code of [e.data, e.code, e.statusCode, e.output?.statusCode, e.output?.payload?.code]) {
    if (code === 401 || code === 403 || code === 404 || code === '401' || code === '403' || code === '404') return true;
  }
  return typeof e.message === 'string' && looksDenied(e.message);
}

function withTimeout<T>(promise: Promise<T>, ms: number, onTimeout?: () => void): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const limit = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      try { onTimeout?.(); } catch {}
      reject(new Error('profile photo timed out'));
    }, Math.max(1, ms));
  });
  return Promise.race([promise, limit]).finally(() => { if (timer) clearTimeout(timer); });
}

function abortable<T>(promise: Promise<T>, signal: AbortSignal): Promise<T> {
  if (signal.aborted) return Promise.reject(new Error('profile photo reset'));
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(new Error('profile photo reset'));
    signal.addEventListener('abort', onAbort, { once: true });
    promise.then(
      value => { signal.removeEventListener('abort', onAbort); resolve(value); },
      error => { signal.removeEventListener('abort', onAbort); reject(error); },
    );
  });
}

function photoHeader(headers: unknown, name: string): string | null {
  if (headers && typeof (headers as { get?: unknown }).get === 'function') {
    return (headers as { get: (n: string) => string | null }).get(name);
  }
  if (headers && typeof headers === 'object') {
    const record = headers as Record<string, unknown>;
    const key = Object.keys(record).find(k => k.toLowerCase() === name);
    const value = key ? record[key] : undefined;
    if (typeof value === 'string') return value;
    if (Array.isArray(value) && typeof value[0] === 'string') return value[0];
  }
  return null;
}

async function readPhotoBody(res: Response, max: number): Promise<Buffer> {
  const body = res.body as (ReadableStream<Uint8Array> & AsyncIterable<Uint8Array>) | null | undefined;
  const chunks: Buffer[] = [];
  let total = 0;
  const add = (chunk: Uint8Array) => {
    total += chunk.byteLength;
    if (total > max) throw new Error('profile photo exceeds size limit');
    chunks.push(Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength));
  };
  if (body && typeof body.getReader === 'function') {
    const reader = body.getReader();
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value) add(value);
      }
    } catch (e) {
      try { await reader.cancel(); } catch {}
      if (e instanceof Error && e.message.includes('profile photo')) throw e;
      throw new Error('profile photo download failed');
    }
  } else if (body && typeof body[Symbol.asyncIterator] === 'function') {
    for await (const chunk of body) {
      if (!(chunk instanceof Uint8Array)) throw new Error('profile photo download failed');
      add(chunk);
    }
  } else if (typeof res.arrayBuffer === 'function') {
    const data = await res.arrayBuffer();
    if (data.byteLength > max) throw new Error('profile photo exceeds size limit');
    add(new Uint8Array(data));
  } else {
    throw new Error('profile photo download failed');
  }
  if (!total) throw new Error('profile photo empty');
  return Buffer.concat(chunks, total);
}
