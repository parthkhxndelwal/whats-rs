/**
 * The contract between the Rust app and the bridge: one JSON object per line
 * over stdio. Nothing here may mention Baileys types. Bump PROTOCOL_VERSION
 * only for a change an older app could not read; adding optional fields is not
 * such a change. The Rust side is desktop/src/backend/baileys/.
 */
export const PROTOCOL_VERSION = 1;
/** Reserved entry in `mentions`: the composer explicitly selected Everyone. Never a JID. */
export const EVERYONE_MENTION_ID = 'mention-all';
/** Safe pre-send refusal; the desktop can keep the draft and its attachments. */
export const EVERYONE_MENTION_UNAVAILABLE = 'mention everyone unavailable';

/** Bounds for seeding verified imported text into the bridge raw cache. */
export const MAX_RAW_BODY_BYTES = 256 * 1024;
export const MAX_RAW_BATCH_ROWS = 64;
export const MAX_RAW_BATCH_BYTES = 1024 * 1024;

/** One verified archived text row. `body` is base64 of the exact WebMessageInfo bytes. */
export interface SeedRawRow {
  chat: string;
  id: string;
  ts: number;
  body: string;
}

export type Kind =
  | 'text' | 'image' | 'video' | 'audio' | 'voice' | 'document' | 'sticker'
  | 'location' | 'contact' | 'poll' | 'deleted' | 'viewOnce' | 'album' | 'unsupported' | 'system' | 'gif' | 'stickerPack' | 'groupInvite';

/** Status: 0 failed, 1 sending, 2 sent, 3 delivered, 4 read. */
export type Status = 0 | 1 | 2 | 3 | 4;

/** A time-limited WhatsApp status post, separate from conversation messages. */
export interface Story {
  id: string; sender: string; senderName?: string; fromMe: boolean; ts: number;
  kind: 'text' | 'image' | 'video' | 'gif'; text: string; media?: Media; background?: number;
}

export interface Media { mime?: string; name?: string; size?: number; width?: number; height?: number; seconds?: number;
  /** The loudness of a voice message over time: 64 steps from 0 to 100, base64. */
  waveform?: string;
  /** The stored sticker embeds a supported sound; no media keys leave the bridge. */
  stickerAudio?: true;
  /** The photo has an explicit motion-parent marker. The clip is verified separately. */
  motionPhoto?: true;
  stickerPack?: { name: string; publisher: string; count: number } }
/** What a link leads to, as its sender saw it. */
export interface Link { url: string; title: string; text?: string }
/** A composer preview already fetched by the desktop. JPEG bytes are base64. */
export interface SendLinkPreview {
  url: string;
  matchedText: string;
  title: string;
  description?: string;
  jpeg?: string;
}
export interface Quote { id: string; sender?: string; text: string; mentions?: Mention[] }
/** Someone mentioned in a message. `user` is the raw @user placeholder; `id` is the person's canonical id. */
export interface Mention { id: string; user: string }

export interface InteractiveOption { title: string; section: string; description: string }
export type InteractiveButton =
  | { label: string; action: 'reply' }
  | { label: string; action: 'select'; options: InteractiveOption[] };
export interface InteractiveReply {
  chat: string; message: string; id: string;
  /** Optional durable idempotency key for this reply attempt. */
  clientId?: string;
  /** Indexes into the displayed actions and rows, never protocol IDs. */
  button: number; choice?: number;
}
export interface PlayedReceipt { chat: string; id: string; receipts: boolean }

export interface Poll { question: string; options: string[]; selectableCount: number }
/** Display-only; neither the token nor its target is sent with the card. */
export interface GroupInviteCard { name?: string; expiresAt?: number; canJoin: boolean }
export interface PollResults {
  poll: Poll;
  /** Known votes per option, in poll order. */
  counts: number[];
  /** This account's current selection, using zero-based option indexes. */
  selected: number[];
}

/** Per-message evidence, independent of the chat's current timer. */
export type MessageEphemeral =
  | { kind: 'permanent' }
  | { kind: 'disappearing'; expiresAt?: number }
  | { kind: 'kept' };

export interface Message {
  id: string;
  chat: string;
  sender?: string;
  senderName?: string;
  fromMe: boolean;
  /** Unix seconds. */
  ts: number;
  /** Absent means unknown. A disappearing deadline is in Unix seconds. */
  ephemeral?: MessageEphemeral;
  kind: Kind;
  text: string;
  status: Status;
  quote?: Quote;
  media?: Media;
  /** How often it was passed on; WhatsApp says "many times" from 5. Absent when never. */
  forwarded?: number;
  /** The `album` message this photo or video belongs to. */
  album?: string;
  albumIndex?: number;
  /** A tiny JPEG, base64, shown until the file is here, or the picture of `link`. */
  thumb?: string;
  link?: Link;
  /** People mentioned in `text`; WhatsApp writes @number placeholders that clients replace with names. */
  mentions?: Mention[];
  /** The vCards of the shared contacts, one after another; older frames only have the display name in text. */
  vcard?: string;
  /** Display-only actions; selection IDs are resolved from the stored message. */
  interactive?: InteractiveButton[];
  groupInvite?: GroupInviteCard;
}

/** Absent means unchanged. */
export interface Chat {
  id: string;
  name?: string;
  ts?: number;
  unread?: number;
  pinned?: boolean;
  /** Milliseconds, so chats pinned within one second keep their order. */
  pinnedAt?: number;
  mutedUntil?: number;
  archived?: boolean;
  /** Seconds until messages vanish, 0 for never. */
  disappearing?: number;
  blocked?: boolean;
}

export interface Receipt { chat: string; id: string; person: string; delivered?: number; read?: number; played?: number }

export interface Contact { id: string; name?: string; notify?: string; firstName?: string | null }

export interface SaveContact {
  name: string;
  firstName?: string;
  /** Also save in the primary phone's address book. The WhatsApp contact always syncs. */
  toPhone: boolean;
}

export interface ContactCheck {
  jid: string | null;
  /** Present only after a registered number was found and saving was requested. */
  saved?: boolean;
}

export type ConnectionState = 'connecting' | 'pairing' | 'open' | 'offline' | 'unlinked' | 'replaced';

/** The current connection can report positive evidence, but 7.3.1 never verifies unlocked. */
export type ChatLockState = 'unknown' | 'locked' | 'unlocked';

export type CallPhase = 'offering' | 'ringing' | 'waiting' | 'connecting' | 'active' | 'ended';

export type CallDeviceKind = 'microphone' | 'speaker' | 'camera';
/** Opaque ids from callDevices. Null selects the runtime default for that kind. */
export type CallDeviceChoices = Partial<Record<CallDeviceKind, string | null>>;
export interface CallDevice { id: string; label: string }
export type CallDeviceList = Record<'microphones' | 'speakers' | 'cameras', CallDevice[]>;
export interface CallDeviceState {
  selected: Record<CallDeviceKind, string | null>;
  unavailable: CallDeviceKind[];
}

export type CallHistoryOutcome = 'answered' | 'answered_elsewhere' | 'missed' | 'declined' | 'failed' | 'no_answer';
export interface CallHistoryEntry {
  id: string;
  /** A call link isn't filed in any WhatsApp chat. */
  chat: string | null;
  sender?: string;
  fromMe: boolean;
  ts: number;
  video: boolean;
  group: boolean;
  participants?: number;
  duration: number;
  outcome: CallHistoryOutcome;
  source: 'missed' | 'message' | 'record';
}

/** A call, as the app shows it. Live only: a bridge restart cannot resume a call. */
export interface CallInfo {
  id: string;
  /** The chat the call belongs to, once known (canonical id). */
  chat?: string;
  direction: 'incoming' | 'outgoing';
  group: boolean;
  /** A video call, whether or not our camera is on. */
  video: boolean;
  /** True while we send video. */
  videoOn: boolean;
  muted: boolean;
  remoteVideo?: boolean;
  caller?: string;
  participants?: { id: string; joined: boolean; video: boolean }[];
  /** Local playback only. */
  speakerMuted?: boolean;
  devices?: CallDeviceState;
  phase: CallPhase;
  /** Caller's push name from the offer, when WhatsApp sent one. */
  name?: string;
  /** Unix seconds when the call became active. */
  since?: number;
  /** The other side asked to switch this call to video. */
  upgrade?: boolean;
  /** Why a call ended: local, declined, remote, remote_declined, missed, no_answer, busy, media, connection, answered_elsewhere, declined_elsewhere, error. */
  reason?: string;
  detail?: string;
}

/** Kept until the app confirms them, so a crash on either side loses nothing. */
/** Seconds: 24 hours, 7 days or 30 days. */
export type PinDuration = 86400 | 604800 | 2592000;

export type DurableEvent =
  | { event: 'callHistory'; entries: CallHistoryEntry[]; backfill: boolean }
  | { event: 'chats'; chats: Chat[] }
  | { event: 'contacts'; contacts: Contact[] }
  /** `origin` history is old news; offline and live messages count as unread, only live ones notify. */
  | { event: 'messages'; messages: Message[]; origin: 'history' | 'offline' | 'live' }
  | { event: 'status'; updates: { chat: string; id: string; status: Status }[] }
  | { event: 'statusPosts'; posts: Story[] }
  | { event: 'statusRevoked'; id: string }
  | { event: 'statusViewed'; id: string }
  /** When someone got, read or played one of our messages, in Unix seconds. Absent means not known to have. */
  | { event: 'receipts'; updates: Receipt[] }
  | { event: 'edit'; chat: string; id: string; text: string; mentions?: Mention[] }
  /** `placeholder` removes a hidden scheduled placeholder without blocking its later reveal. */
  | { event: 'delete'; chat: string; id: string; reason?: 'revoke' | 'placeholder' }
  | { event: 'reaction'; chat: string; id: string; sender: string; emoji: string }
  | ({ event: 'pollResults'; chat: string; id: string } & PollResults)
  | { event: 'chatGone'; chat: string }
  /** Its messages are gone, the chat stays. */
  | { event: 'chatCleared'; chat: string }
  | { event: 'chatClearRange'; chat: string; through: number; keepStarred: boolean; scope?: string[] }
  /** Everyone blocked; anybody else is not. */
  | { event: 'blocklist'; chats: string[] }
  /** Positive lock evidence only. An absent or ambiguous unlock never reveals a chat. */
  | { event: 'chatLock'; chat: string }
  /** The verified account's complete ordered list, including an explicit empty list. */
  | { event: 'favoriteChats'; account: string; ids: string[] }
  | { event: 'motionChanged'; chat: string; id: string }
  /** Counts for messages the app stored before it knew about them. */
  | { event: 'forwarded'; messages: { chat: string; id: string; count: number }[]; viewOnce: { chat: string; id: string }[];
      /** Members name their album; an entry without one is an album itself. */
      albums: { chat: string; id: string; album?: string; albumIndex?: number }[];
      previews: { chat: string; id: string; thumb?: string; link?: Link }[];
      /** Mentions recovered for messages stored before the app understood them. */
      mentions: { chat: string; id: string; mentions: Mention[] }[];
      waveforms?: { chat: string; id: string; waveform: string }[] }
  /** Everyone in a group, replacing who was known. */
  | { event: 'members'; chat: string; people: string[] }
  /** Absent means unchanged. `gone` removes the message from this account only. */
  | { event: 'mark'; chat: string; id: string; starred?: boolean; pinned?: boolean; pinnedAt?: number; pinDuration?: PinDuration; gone?: boolean }
  | { event: 'merge'; from: string; to: string };

export interface GroupSnapshot {
  chat: string;
  subject: string;
  description: string;
  people: string[];
  admins: string[];
  creators: string[];
  admin: boolean;
  locked: boolean;
  announce: boolean;
  membersAdd: boolean;
  approval: boolean;
  timer: number;
  parent?: string;
  community: boolean;
  communityAnnouncement: boolean;
}

export interface CommunitySubgroup {
  id: string;
  name?: string;
  participantCount?: number;
  isDefaultSubgroup?: boolean;
  isGeneralChat?: boolean;
  isHiddenGroup?: boolean;
}

export interface CommunityOverview {
  id: string;
  name?: string;
  description?: string;
  participantCount?: number;
  /** Missing means unavailable; an explicit empty list means none are linked. */
  subgroups?: CommunitySubgroup[];
}

export interface CommunitySubgroupTarget {
  parent: string;
  child: string;
}

export type CommunitySubgroupStatus =
  | { outcome: 'ready'; subject: string; approval: boolean }
  | { outcome: 'pending' }
  | { outcome: 'joined'; group: GroupSnapshot };

export type GroupEdit =
  | { kind: 'subject' | 'description'; text: string }
  | { kind: 'permission'; permission: 'info' | 'messages' | 'add' | 'approval'; members: boolean }
  | { kind: 'participants'; action: 'add' | 'remove' | 'promote' | 'demote'; people: string[] }
  /** An already prepared, square JPEG; null removes the picture. */
  | { kind: 'picture'; jpeg: string | null };

export interface GroupParticipantResult { id: string; status: number }

export interface GroupInvitePreview {
  chat: string;
  subject: string;
  description?: string;
  members?: number;
  approval: boolean;
}

/** Private invitations are addressed only by their existing conversation card. */
export type GroupInviteTarget = { code: string } | { chat: string; id: string };

export type LiveEvent =
  | { event: 'connection'; state: ConnectionState; qr?: string; user?: { id: string; name?: string; username?: string }; detail?: string }
  | { event: 'linkPreviewsDisabled'; disabled: boolean }
  | { event: 'favoriteChatsAvailable'; account: string; available: boolean }
  | { event: 'history'; progress: number | null }
  /** Phone supplied an on-demand batch with this session id (which it may omit). */
  | { event: 'historyPage'; requestId: string }
  /** Someone in the chat is online, typing, or both, plus when they were last seen (Unix seconds). Live only; reset on reconnect. */
  | { event: 'presence'; chat: string; online: boolean; typing: boolean; lastSeen?: number; recording?: boolean; participant?: string }
  | { event: 'photoChanged'; chat: string; removed: boolean }
  /** Metadata of a participating group may have changed. */
  | { event: 'groupChanged'; chat: string; left?: boolean; rejoined?: boolean }
  /** A phone-side favorite change for a known sticker, by lowercase hex content hash. */
  | { event: 'stickerFavorite'; account: string; hash: string; favorite: boolean }
  /** A phone-side Recent removal, by lowercase hex content hash. */
  | { event: 'stickerRecentRemoved'; account: string; hash: string; lastStickerSentTs?: number }
  /** A call appeared, changed phase, or ended. */
  | { event: 'call'; call: CallInfo }
  /** One JPEG picture: the other side's video, or our camera for the self-view. */
  | { event: 'callVideo'; id: string; stream: 'remote' | 'local'; jpeg: string; from?: string };

export type Outgoing =
  | (DurableEvent & { seq: number })
  | LiveEvent
  | { id: number; ok: unknown }
  | { id: number; error: string };

/** `store` changes when event numbering starts over. */
export interface Hello {
  protocol: number; store: string; bridge: string; baileys: string; node: string;
  /** The selected proxy mode, only sent after its configuration was accepted. */
  proxy?: 'http-connect-v1';
  /** Present for account-proof callers: IDs from local registered auth, or null when unpaired. */
  account?: string[] | null;
  /** Locks this bridge has observed, including those waiting in the outbox. Not a full server snapshot. */
  lockedChats?: string[];
}

/** An older bridge requires a top-level path and rejects the advanced form
 * before uploading. Never include both forms in a request. */
export type PostStatus = ({ text: string; background: number } | { path: string; caption?: string }) & {
  /** Optional durable idempotency key for this Status post attempt. */
  clientId?: string;
  /** Optional stable wire message ID; derived from clientId when omitted. */
  id?: string;
};

export type SendFile = {
  clientId?: string;
  chat: string; id: string; voice?: boolean; caption?: string; fresh?: boolean;
} & (
  | { path: string; media?: never; stickerPack?: never }
  // A tagged document path also fails closed on older bridges that already
  // support media.path but would otherwise ignore a document-mode flag.
  | { path?: never; media: { path: string | { document: string }; quote?: string; mentions?: string[]; viewOnce?: boolean; gifPlayback?: boolean }; stickerPack?: never }
  | { path?: never; media?: never; stickerPack: { dir: string; name: string; emojis: string[][] } }
);

/** Bounded requests omit `dir`: older bridges cannot start an unlimited
 * transfer on an automatic request they do not understand. */
export type Download = { chat: string; id: string } & (
  | { dir: string; bounded?: never; motion?: never }
  | { dir?: never; motion?: never; bounded: { dir: string; maxBytes: number; stickerPack?: true } }
  // Omit both older forms so a bridge that lacks motion cannot download the
  // main sticker instead of its audio.
  | { dir?: never; bounded?: never; motion: { dir: string; maxBytes: number;
      kind: 'stickerAudio' | 'motionPhoto'; sender: string; timestamp: number; fromMe: boolean } }
);

export interface DownloadedStickerPack {
  tray?: string;
  stickers: { fileName: string; emojis: string[] }[];
}

export interface Methods {
  hello: { params: { protocol: number; accountProof?: { owner: string | null; store: string | null };
    /** Preview only. Client must wait for the matching Hello.proxy before connecting. */
    proxy?: { mode: 'http-connect-v1'; endpoint: string } }; result: Hello };
  ack: { params: { seq: number }; result: null };
  connect: { params: Record<string, never>; result: null };
  pair: { params: { phone: string }; result: { code: string } };
  checkContact: { params: { phone: string; save?: SaveContact }; result: ContactCheck };
  saveContact: { params: { id: string } & SaveContact; result: { id: string } };
  sendContact: { params: { chat: string; id: string; clientId?: string; name: string; vcard: string; fresh?: boolean }; result: { ts: number } };
  /** `fresh`: nothing was said in this chat before, so our default message timer applies.
   * Text and supported media captions carry explicit Everyone intent through `mentions`. */
  send: { params: { chat: string; id: string; clientId?: string; text: string; mentions?: string[]; quote?: string; at?: number; fresh?: boolean; preview?: SendLinkPreview | null }; result: { ts: number; link?: Link; thumb?: string } };
  edit: { params: { chat: string; id: string; text: string; mentions?: string[] }; result: null };
  sendFile: { params: SendFile; result: { ts: number } };
  /** A local favorite with a verified, already-received sticker source. */
  stickerFavorite: { params: { chat: string; id: string; hash: string; favorite: boolean }; result: null };
  /** Use the oldest loaded message's id. The reply only confirms the request was sent. */
  fetchHistory: { params: { chat: string; id: string; count?: number }; result: { requestId: string } };
  sendPoll: { params: { chat: string; id: string; clientId?: string; fresh?: boolean } & Poll; result: { ts: number } };
  /** An empty selection withdraws a previous vote. */
  votePoll: { params: { chat: string; id: string; selected: number[] }; result: null };
  pollResults: { params: { chat: string; id: string }; result: PollResults };
  sendLocation: { params: { chat: string; id: string; clientId?: string; latitude: number; longitude: number; name?: string; address?: string; fresh?: boolean }; result: { ts: number } };
  react: { params: { chat: string; id: string; emoji: string }; result: null };
  /** One id for a single forward, or the complete protocol album in chat order. */
  forward: { params: { chat: string; to: string } & ({ id: string } | { ids: string[] }); result: null };
  star: { params: { chat: string; id: string; starred: boolean }; result: null };
  /** Pins last 30 days, WhatsApp's longest choice. */
  pin: { params: { chat: string; id: string; pinned: boolean; duration?: PinDuration }; result: null };
  /** `everyone` takes the message back; otherwise it is only removed from this account. */
  remove: { params: { chat: string; id: string; everyone: boolean }; result: null };
  read: { params: { chat: string; ids: string[] }; result: null };
  replyInteractive: { params: InteractiveReply; result: { ts: number } };
  markPlayed: { params: PlayedReceipt; result: null };
  postStatus: { params: PostStatus; result: Story };
  statusMedia: { params: { id: string; sender: string; dir: string; automatic: boolean }; result: { path: string } };
  viewStatus: { params: { id: string; sender: string }; result: null };
  typing: { params: { chat: string; active: boolean }; result: null };
  /** Our own availability: contacts see us online only while the app window is focused. */
  presence: { params: { online: boolean }; result: null };
  /** Starts presence and typing updates for these chats. Repeats are ignored until reconnect. */
  watch: { params: { chats: string[] }; result: null };
  download: { params: Download; result: { path: string; stickerPack?: DownloadedStickerPack; motionExpiresAt?: number } };
  profilePhoto: { params: { chat: string }; result: { path: string | null } };
  /** The large version, for looking at. */
  fullPhoto: { params: { chat: string }; result: { path: string | null } };
  modify: { params: { chat: string; pinned?: boolean; archived?: boolean; mutedUntil?: number; markRead?: boolean }; result: null };
  chatLockState: { params: { account: string; chat: string }; result: ChatLockState };
  /** Seed verified imported text into the current account's raw cache. Never emits events or overwrites existing rows. */
  seedRaw: { params: { account: string; store: string; rows: SeedRawRow[] }; result: { inserted: number; skipped: number } };
  setChatFavorite: { params: { account: string; chat: string; favorite: boolean }; result: null };
  disappearing: { params: { chat: string; seconds: number }; result: null };
  block: { params: { chat: string; blocked: boolean }; result: null };
  fetchBlocklist: { params: Record<string, never>; result: { chats: string[] } };
  clear: { params: { chat: string }; result: null };
  // The scoped form omits the top-level chat so older bridges cannot mistake
  // it for a legacy whole-chat deletion.
  clearKeepStarredAvailable: { params: { chat: string; id: string; ts: number }; result: boolean };
  clearKeepStarred: {
    params: { boundary: { chat: string; id: string; ts: number }; scope: string[]; starred: string[] };
    result: null;
  };
  deleteChat: { params: { chat: string } | { boundary: { chat: string; id: string; ts: number } }; result: null };
  leave: { params: { chat: string }; result: null };
  callLink: { params: { video: boolean }; result: { url: string } };
  /** Starts a voice or video call in a chat (a group chat rings everyone in it). */
  call: { params: { chat: string; video: boolean; devices?: CallDeviceChoices }; result: { id: string } };
  /** Joins a WhatsApp call link (`https://call.whatsapp.com/...`). `video` turns our camera on. */
  joinCall: { params: { link: string; video: boolean; devices?: CallDeviceChoices }; result: { id: string } };
  /** Answers a ringing call. `video` is ignored for voice calls. */
  answer: { params: { id: string; video: boolean; devices?: CallDeviceChoices }; result: null };
  decline: { params: { id: string }; result: null };
  hangup: { params: { id: string }; result: null };
  callMute: { params: { id: string; muted: boolean }; result: null };
  callSpeakerMute: { params: { id: string; muted: boolean }; result: null };
  callDevices: { params: Record<string, never>; result: CallDeviceList };
  callDevice: { params: { id: string; kind: CallDeviceKind; device: string | null }; result: null };
  /** Turns our camera on or off; on also accepts the other side's video upgrade. */
  callVideo: { params: { id: string; on: boolean }; result: null };
  /** Our own profile and privacy choices, as WhatsApp has them now. */
  account: { params: Record<string, never>; result: { name: string; username: string | null; about: string; timer: number; privacy: Record<string, string> } };
  setPrivacy: { params: { name: string; value: string }; result: null };
  /** How long messages in new chats last, in seconds; 0 for ever. */
  setTimer: { params: { seconds: number }; result: null };
  setProfile: { params: { name?: string; about?: string; username?: string }; result: null };
  /** `path` is a square JPEG, or null to remove the photo. */
  setPhoto: { params: { path: string | null }; result: null };
  createGroup: { params: { name: string; people: string[] }; result: { chat: string } };
  groupMetadata: { params: { chat: string }; result: GroupSnapshot };
  communities: { params: Record<string, never>; result: { communities: CommunityOverview[]; subgroupJoin?: boolean } };
  communitySubgroupPreview: { params: CommunitySubgroupTarget; result: CommunitySubgroupStatus };
  communitySubgroupJoin: { params: CommunitySubgroupTarget & { approval: boolean }; result: CommunitySubgroupStatus };
  groupEdit: { params: { chat: string; edit: GroupEdit }; result: null | { people: GroupParticipantResult[] } };
  groupInviteLink: { params: { chat: string; reset: boolean }; result: { code: string } };
  groupInvitePreview: { params: GroupInviteTarget; result: GroupInvitePreview };
  groupInviteJoin: { params: GroupInviteTarget; result: GroupSnapshot };
  logout: { params: Record<string, never>; result: null };
  shutdown: { params: Record<string, never>; result: null };
}
export type Method = keyof Methods;
