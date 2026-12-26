//! The window: state and what each action does. Drawing is in `view`.
mod theme;
#[cfg(test)]
mod bench;
mod bubble;
mod call;
mod emoji;
mod format;
mod frame;
mod panels;
mod view;
mod widgets;
mod compose;
mod access;

use crate::engine::{self, Command, Update};
use crate::platform;
use crate::protocol::Link;
use crate::store::{ChatRow, Flag, Found, MessageRow, Pinned, Store};
use iced::widget::operation::AbsoluteOffset;
use iced::widget::{image, operation, text_editor};
use iced::{Point, Subscription, Task, keyboard, window};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use call::CallAction;
use panels::{Do, Page, Side};
use theme::{DARK, LIGHT, Palette};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub type Element<'a> = iced::Element<'a, Message>;

/// How many decoded photos an open chat keeps. Others load again when seen.
const PICTURES: usize = 48;

pub const SEARCH: &str = "search";
pub const COMPOSER: &str = "composer";
pub const FORWARD: &str = "forward";
pub const FIND: &str = "find";
pub const JOIN: &str = "join-link";
/// Loading more than this to reach an old message would make the chat slow.
const REACH: usize = 1500;
pub const ROW: f32 = 76.0;
const PAGE: usize = 60;
/// Within this many pixels of the newest message the thread follows arrivals.
const NEAR_BOTTOM: f32 = 120.0;
/// Physical distance from the oldest loaded message that asks for an earlier page.
const LOAD_OLDER: f32 = 200.0;
/// Thumbnail edge for avatars: enough for the 48 px list at 2x, and the same
/// decoded image serves the smaller thread header.
const AVATAR_PX: u32 = 96;
/// Decoded avatars kept in memory (oldest unused ones are dropped).
const AVATAR_CACHE: usize = 96;
/// Bridge lookups allowed to wait at once; scrolling never queues more.
const AVATAR_REQUESTS: usize = 4;
/// Photos shown beside a group's messages, for this many recent writers.
const GROUP_FACES: usize = 24;
/// Concurrent blocking decodes; decode is bounded work, not done in `view`.
const AVATAR_DECODES: usize = 2;
/// Read/decode guard rails for a file picked by the bridge.
const AVATAR_BYTES: u64 = 12 * 1024 * 1024;
const AVATAR_SIDE: u32 = 4096;
const AVATAR_ALLOC: u64 = 64 * 1024 * 1024;
/// Height reserved by an item (offline banner / new-number row) in the list.
const ITEM_H: f32 = 36.0;
/// Height reserved by the offline notice above the list.
const NOTICE_H: f32 = 68.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Screen { Chats, Starred, NewGroup, You(Page) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter { All, Unread, Groups, Archived }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice { None, Connecting, Offline }

/// What the title bar and the window's edges do.
#[derive(Debug, Clone, Copy)]
pub enum Chrome { Drag, Resize(window::Direction), Minimize, Maximize, Maximized(bool), Menu, Close }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look { System, Dark, Light }
#[derive(Debug, Clone, PartialEq)]
pub enum Menu { App, Chat { id: String }, Message(String), React(String), Delete(Vec<String>), Forward(Vec<String>), Emoji, LogOut,
    /// The rest is about the open chat: the menu behind its three dots, and what that opens.
    /// Who reacted to a message.
    Reactions(String),
    Thread, Info, Find, Disappearing, CallLink, JoinCall, Sure(Sure),
    /// Our own profile photo: what can be done with it, and whether to remove it.
    OwnPhoto, DropPhoto,
    /// Somebody's photo over the whole window.
    Photo(String) }

/// What to ask about before doing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sure { Block, Clear, Delete, Leave }

#[derive(Debug, Clone)]
pub enum Message {
    MediaClose,
    MediaStep(i32),
    MediaZoom(i32),
    MediaPlay,
    MediaSeek(u32),
    MediaMute,
    InlinePlay(String),
    InlineVisible(String),
    InlineFrame(String, String, image::Handle),
    InlineStop(String, String),
    MediaSave,
    MediaMenu,
    MediaJump,
    MediaAction(Box<Message>),
    MediaSaved(Result<(), String>),
    MediaFrame(u64, image::Handle, f32),
    MediaEnded(u64, Option<String>),
    Engine(Update),
    Go(Screen),
    Panel(Do),
    Open(String),
    Close,
    Search(String),
    Filter(Filter),
    ListScrolled(f32),
    /// The edge between the list and the chat was dragged, or let go.
    ListWidth(f32),
    ListWidthDone,
    ThreadScrolled { from_top: f32, overflow: f32 },
    ThreadScrollInput { from_top: f32, overflow: f32 },
    JumpLatest,
    Edit(text_editor::Action),
    Submit,
    Amend(String),
    CancelAmend,
    Mention(String),
    Voice(compose::Action),
    /// Goes to a part of a voice message, 0 to 1.
    Seek(String, f32),
    /// Plays voice messages at the next speed.
    Speed,
    Format(compose::Style),
    /// Moves among the suggested emoji.
    EmojiStep(i32),
    /// Takes a suggested emoji, by default the chosen one.
    TakeEmoji(Option<usize>),
    /// Who got and read a message of ours. None closes it.
    Info(Option<String>),
    ServiceTick,
    ToggleAccess,
    Attach,
    AttachMedia(bool),
    Attached(Option<PathBuf>),
    Menu(Option<Menu>),
    /// The last menu has faded out.
    Closed,
    /// The last panel has slid away.
    Turned,
    /// A notification has waited long enough for its photo.
    NoteDue(String),
    ChatMenu(usize),
    Reply(String),
    Unreply,
    React(String, &'static str),
    MoreReactions,
    Emoji(&'static str),
    /// The emoji picker: searching, scrolling and its tabs.
    PickSearch(String),
    PickScroll(f32),
    PickTab(usize),
    /// Opens a link from a message.
    Browse(String),
    /// A message came into view without its picture.
    Want(String),
    Thumbs(String, Vec<(String, Option<image::Handle>)>),
    Star(String),
    PinMessage(String),
    Remove { ids: Vec<String>, everyone: bool },
    /// Starts or ends selecting messages, and ticks one.
    Select(bool),
    Tick(String),
    /// Show every photo of an album.
    Unfold(String),
    StarTicked,
    Find(String),
    /// Shows a message in the open chat; its position comes back in `Found`.
    Jump(String),
    /// Cycles through the chat's pinned messages and jumps to the active one.
    JumpPinned,
    Located(f32),
    Unlight(String),
    Export,
    Exported(String, Option<PathBuf>),
    ExportSaved(Result<(), String>),
    Disappearing(i64),
    CallLink(bool),
    /// Places a voice or video call in a chat.
    StartCall { chat: String, video: bool },
    /// Opens the join dialog with a link found in a message.
    JoinLinkPrompt(String),
    /// The call link typed into the join dialog.
    JoinInput(String),
    /// Joins a call link, optionally with our camera on.
    JoinCall { link: String, video: bool },
    /// Controls the call on screen.
    Call(CallAction),
    /// Closes the call screen after it has ended.
    CallDismiss(String),
    /// Once a second while a call is on screen, for its timer.
    CallTick,
    /// Once a second while anyone shows as typing, to expire stale typing.
    PresenceTick,
    HideDots,
    /// Periodically re-subscribes presence so a missed update cannot leave stale status.
    PresenceRefresh,
    Unblock,
    Sure(Sure),
    ForwardQuery(String),
    ForwardTo(String),
    Copy(String),
    Retry(String),
    File(String),
    Decoded(String, Vec<(String, Option<image::Handle>)>),
    AvatarDecoded { epoch: u64, path: String, handle: Option<image::Handle> },
    Flag(String, Flag),
    MarkAllRead,
    MarkRead(String),
    Phone(String),
    Pair,
    ByPhone(bool),
    Look(Look),
    System(iced::theme::Mode),
    Pattern(bool),
    LogOut,
    Reconnect,
    /// The connection has been down for a while, counted per outage.
    StillDown { outage: u32, notice: Notice },
    Dismiss,
    /// This problem has been shown for long enough.
    Settled(u64),
    Focus(bool),
    Resized(f32, f32),
    Key(Shortcut),
    /// The native window id, used for Windows taskbar call controls.
    WindowHandle(u64),
    CloseWindow(window::Id),
    Window(Chrome),
}

#[derive(Debug, Clone, Copy)]
pub enum Shortcut { Search, Escape, DeleteWord }

pub struct Reply { pub id: String, pub sender: String, pub name: String, pub text: String }

/// Live presence of the other side of a chat. Nothing is persisted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Presence {
    pub online: bool,
    pub typing: bool,
    /// Unix seconds, when WhatsApp shares it and the person is not online.
    pub last_seen: Option<i64>,
    /// When the current typing update arrived, for the 12-second expiry.
    pub(super) typing_at: Option<std::time::Instant>,
}

/// Typing stops by itself if WhatsApp's paused update never arrives.
const TYPING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(12);

pub struct Thread {
    motion: bubble::Motion,
    typist: Option<String>,
    paused: Option<std::time::Instant>,
    pub chat: String,
    pub messages: Vec<MessageRow>,
    pub limit: usize,
    /// Currently pinned messages, oldest first, for the bar under the header.
    pub pins: Vec<Pinned>,
    /// Which pinned message the bar shows and jumps to.
    pub pin_at: usize,
    pub reply: Option<Reply>,
    pub pictures: HashMap<String, image::Handle>,
    decoding: HashSet<String>,
    /// `pictures`, oldest first, so that the ones seen last are kept.
    kept: std::collections::VecDeque<String>,
    /// Tiny previews, and the messages whose preview was looked for.
    pub thumbs: HashMap<String, image::Handle>,
    thumbed: HashSet<String>,
    /// The thread is scrolled up far enough that jumping to the newest message
    /// should be offered.
    pub show_jump: bool,
    scroll: Scroll,
    /// Ticked messages, while selecting.
    pub ticked: Option<Vec<String>>,
    /// The message a jump landed on, lit for a moment.
    pub lit: Option<String>,
    /// Albums showing all their photos instead of the first four.
    pub unfolded: HashSet<String>,
}

/// What the renderer last told us about the history viewport. `from_top` and
/// `overflow` are physical top coordinates (`Anchor::End` in `view`): `from_top`
/// is 0 at the oldest loaded message and `overflow` at the newest, so
/// `overflow - from_top` is the distance in pixels above the newest message.
#[derive(Debug, Clone, Copy)]
struct Scroll {
    from_top: f32,
    overflow: f32,
    known: bool,
    /// Near the bottom: new messages should keep the newest one in view.
    following: bool,
    /// We asked to go to the bottom and have not seen any report since. One
    /// report from far above may be a stale layout; it is corrected once, then
    /// the flag clears even without a bottom report so scrolling cannot be
    /// trapped by repeated restores.
    settling: bool,
    /// After new messages arrive below a reader, put the top edge back here on
    /// the first layout report in which content has grown.
    hold_top: Option<f32>,
}

impl Default for Scroll {
    fn default() -> Self {
        Self { from_top: 0.0, overflow: 0.0, known: false, following: true, settling: true, hold_top: None }
    }
}

/// How loading messages found the window changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change { Unchanged, Fresh, Updated, Prepended, Appended, Both, Slid, Replaced }

/// Scroll work a load asks for: nothing, pin to the newest message, restore a
/// distance from the bottom, or hold the top edge until the next layout report.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScrollEffect { None, Latest, Offset(f32), HoldTop }

/// Scroll work a viewport report asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScrollOutcome { None, Paginate, Restore(f32) }

/// In `view`, the history uses iced 0.14's `anchor_bottom()` (`Anchor::End`).
/// With that anchor an absolute scroll offset is measured from the newest
/// message, so 0 is the bottom. (`operation::snap_to_end` is
/// `RelativeOffset(1.0)`, which under `Anchor::End` lands at the *oldest*
/// message — the bug this replaces.)
fn offset_from_bottom(pixels: f32) -> Task<Message> {
    let offset: AbsoluteOffset<Option<f32>> = AbsoluteOffset { x: None, y: Some(pixels.max(0.0)) };
    operation::scroll_to(view::THREAD, offset)
}

/// A chat as text, one message per line, the way WhatsApp exports it.
fn transcript(messages: &[MessageRow]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for m in messages {
        let at = chrono::DateTime::from_timestamp(m.ts, 0).unwrap_or_default().with_timezone(&chrono::Local).format("%d/%m/%Y, %-I:%M %P");
        let text = match m.text.trim() {
            "" => format!("<{}>", m.file_name.as_deref().unwrap_or(crate::store::label(&m.kind))),
            text => text.to_owned(),
        };
        let _ = writeln!(out, "{at} - {}: {text}", m.sender_name);
    }
    out
}

/// Reads exported messages on a private read-only connection and writes the transcript.
fn export_chat(db: &Path, chat: &str, path: &Path) -> Result<(), String> {
    let store = Store::read_only(db).map_err(|e| e.to_string())?;
    let messages = store.messages(chat, i64::MAX as usize).map_err(|e| e.to_string())?;
    std::fs::write(path, transcript(&messages)).map_err(|e| e.to_string())
}

fn latest() -> Task<Message> { offset_from_bottom(0.0) }

impl Thread {
    fn new(chat: String) -> Self {
        Self {
            motion: Default::default(),
            typist: None,
            paused: None,
            chat,
            messages: vec![],
            limit: PAGE,
            pins: vec![],
            pin_at: 0,
            reply: None,
            pictures: HashMap::new(),
            decoding: HashSet::new(),
            kept: Default::default(),
            thumbs: HashMap::new(),
            thumbed: HashSet::new(),
            show_jump: false,
            scroll: Scroll::default(),
            ticked: None,
            lit: None, unfolded: HashSet::new(),
        }
    }

    /// Marks the thread as pinned to the newest message.
    fn at_latest(&mut self) {
        self.show_jump = false;
        self.scroll.following = true;
        self.scroll.settling = true;
        self.scroll.hold_top = None;
    }

    fn jump_latest(&mut self) { self.at_latest(); }

    fn gap(&self) -> f32 { (self.scroll.overflow - self.scroll.from_top).max(0.0) }

    /// Takes the renderer's latest physical coordinates without running the
    /// settling/pagination decisions (those reports are forwarded immediately).
    fn sync_viewport(&mut self, from_top: f32, overflow: f32) {
        if !from_top.is_finite() || !overflow.is_finite() {
            return;
        }
        let overflow = overflow.max(0.0);
        let reported = from_top.clamp(0.0, overflow);
        self.note(reported, overflow);
    }

    /// Puts freshly loaded messages into the thread and says what the viewport
    /// should do so reading is not disturbed by older pages or new arrivals.
    fn absorb(&mut self, messages: Vec<MessageRow>) -> ScrollEffect {
        let change = classify(&self.messages, &messages);
        self.messages = messages;
        let following = self.scroll.following;
        let known = self.scroll.known;
        let gap = self.gap();
        let top = self.scroll.from_top;
        match change {
            Change::Unchanged => ScrollEffect::None,
            Change::Fresh => {
                self.at_latest();
                ScrollEffect::Latest
            }
            Change::Updated => {
                if following { self.at_latest(); ScrollEffect::Latest } else { ScrollEffect::None }
            }
            // An anchor-bottom viewport keeps its distance from the newest
            // message, so older messages added above it leave the reader in
            // place once the offset is absolute. Restoring it explicitly also
            // covers scrollbar drags, which use relative offsets.
            Change::Prepended | Change::Both => {
                if following {
                    self.at_latest();
                    ScrollEffect::Latest
                } else if known {
                    self.scroll.hold_top = None;
                    ScrollEffect::Offset(gap)
                } else {
                    ScrollEffect::None
                }
            }
            // New messages below the reader would push an anchor-bottom
            // viewport down with them. Remember the physical top edge and
            // restore it once the renderer reports the new overflow.
            Change::Appended => {
                if following {
                    self.at_latest();
                    ScrollEffect::Latest
                } else if known {
                    self.scroll.hold_top = Some(top);
                    ScrollEffect::HoldTop
                } else {
                    ScrollEffect::None
                }
            }
            Change::Slid | Change::Replaced => {
                if following {
                    self.at_latest();
                    ScrollEffect::Latest
                } else if known {
                    self.scroll.hold_top = None;
                    ScrollEffect::Offset(gap)
                } else {
                    ScrollEffect::None
                }
            }
        }
    }

    fn note(&mut self, from_top: f32, overflow: f32) {
        self.scroll.known = true;
        self.scroll.from_top = from_top;
        self.scroll.overflow = overflow;
        let near = overflow - from_top <= NEAR_BOTTOM;
        self.scroll.following = near;
        self.show_jump = !near;
    }

    /// Handles the renderer's physical viewport coordinates.
    fn scrolled(&mut self, from_top: f32, overflow: f32) -> ScrollOutcome {
        if !from_top.is_finite() || !overflow.is_finite() {
            return ScrollOutcome::None;
        }
        let overflow = overflow.max(0.0);
        let reported = from_top.clamp(0.0, overflow);

        // Until the newest message is reached, a report from far above it may
        // be a stale layout left over from the previous chat/position, not a
        // reader. Correct at most one such report: clear the flag before
        // returning, so the next report is accepted as real input even if iced
        // never reports the bottom landing.
        if self.scroll.settling {
            self.scroll.settling = false;
            if overflow - reported > NEAR_BOTTOM {
                return ScrollOutcome::Restore(0.0);
            }
        }

        if let Some(top) = self.scroll.hold_top.take() {
            let top = top.clamp(0.0, overflow);
            if (reported - top).abs() > 0.5 {
                self.note(top, overflow);
                return ScrollOutcome::Restore(overflow - top);
            }
        }

        self.note(reported, overflow);
        self.maybe_paginate()
    }

    fn maybe_paginate(&mut self) -> ScrollOutcome {
        let near_or_pinned = self.scroll.following;
        if !near_or_pinned
            && self.scroll.from_top < LOAD_OLDER
            && self.scroll.overflow > 0.0
            && self.limit > 0
            && self.messages.len() == self.limit
        {
            self.limit += PAGE;
            self.scroll.hold_top = None;
            return ScrollOutcome::Paginate;
        }
        ScrollOutcome::None
    }
}

/// For a reader whose loaded window is full, how many extra messages to fetch
/// when new arrivals pushed the oldest loaded message out of the window.
fn widen(old: &[MessageRow], fetched: &[MessageRow], limit: usize) -> Option<usize> {
    let first = old.first()?;
    let last = old.last()?;
    if fetched.len() < limit || fetched.last().map(|m| m.n) == Some(last.n) {
        return None;
    }
    if fetched.iter().any(|m| m.n == first.n) {
        return None;
    }
    let missing = old.iter().filter(|o| !fetched.iter().any(|m| m.n == o.n)).count();
    (missing > 0).then_some(missing)
}

fn classify(old: &[MessageRow], new: &[MessageRow]) -> Change {
    if old.is_empty() {
        return if new.is_empty() { Change::Unchanged } else { Change::Fresh };
    }
    if new.is_empty() {
        return Change::Replaced;
    }
    let first = new.iter().position(|m| m.n == old[0].n);
    let last = new.iter().position(|m| m.n == old[old.len() - 1].n);
    match (first, last) {
        (Some(first), Some(last)) if first <= last => {
            let prepended = first > 0;
            let appended = last + 1 < new.len();
            let same_window = last - first + 1 == old.len();
            let same = same_window && old.iter().zip(&new[first..=last]).all(|(a, b)| a == b);
            match (prepended, appended) {
                (false, false) if same => Change::Unchanged,
                (false, false) => Change::Updated,
                (true, false) => Change::Prepended,
                (false, true) => Change::Appended,
                (true, true) => Change::Both,
            }
        }
        (None, Some(_)) => Change::Slid,
        _ => Change::Replaced,
    }
}

/// The chat rows `view::list` builds for a scroll offset and viewport height.
/// Rows outside the viewport are kept as overscan so small scrolls need no
/// widget rebuild; the scroll gate forwards only when this window must move.
fn rendered_rows(list_y: f32, height: f32, total: usize) -> Range<usize> {
    let start = ((list_y.max(0.0) / ROW) as usize).saturating_sub(3).min(total);
    let end = (start + (height.max(0.0) / ROW).ceil() as usize + 7).min(total);
    start..end
}

/// The latest physical thread viewport seen by the renderer. Scrolling is
/// handled natively by the scrollable; this lets the app read exact coordinates
/// when it needs them for anchoring even when intermediate reports were gated.
#[derive(Clone)]
struct ScrollMeter {
    from_top: Arc<AtomicU32>,
    overflow: Arc<AtomicU32>,
}

impl Default for ScrollMeter {
    fn default() -> Self {
        let nan = f32::NAN.to_bits();
        Self { from_top: Arc::new(AtomicU32::new(nan)), overflow: Arc::new(AtomicU32::new(nan)) }
    }
}

impl ScrollMeter {
    fn set(&self, from_top: f32, overflow: f32) {
        self.from_top.store(from_top.to_bits(), Ordering::Relaxed);
        self.overflow.store(overflow.to_bits(), Ordering::Relaxed);
    }

    fn latest(&self) -> Option<(f32, f32)> {
        let from_top = f32::from_bits(self.from_top.load(Ordering::Relaxed));
        let overflow = f32::from_bits(self.overflow.load(Ordering::Relaxed));
        (from_top.is_finite() && overflow.is_finite()).then_some((from_top, overflow))
    }

    fn reset(&self) {
        let nan = f32::NAN.to_bits();
        self.from_top.store(nan, Ordering::Relaxed);
        self.overflow.store(nan, Ordering::Relaxed);
    }
}

/// Profile-photo state for chats we have actually shown. The bridge lookup is
/// remembered per chat (`known` or `missing`), failures are retryable, and the
/// decoded-thumbnail cache is bounded separately from that tiny metadata.
#[derive(Default)]
struct Avatars {
    checked: HashMap<String, std::time::Instant>,
    epoch: u64,
    inflight: HashSet<String>,
    known: HashMap<String, String>,
    missing: HashSet<String>,
    failed: HashSet<String>,
    bad: HashSet<String>,
    decoding: HashSet<String>,
    handles: HashMap<String, CachedAvatar>,
    clock: u64,
}

struct CachedAvatar {
    handle: image::Handle,
    used: u64,
}

impl Avatars {
    /// Forgets everything from the previous account/session. Tasks already
    /// running finish under the old epoch and their results are ignored.
    fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.checked.clear();
        self.inflight.clear();
        self.known.clear();
        self.missing.clear();
        self.failed.clear();
        self.bad.clear();
        self.decoding.clear();
        self.handles.clear();
        self.clock = 0;
    }

    fn photo(&self, chat: &str) -> Option<&image::Handle> {
        let path = self.known.get(chat)?;
        self.handles.get(path).map(|cached| &cached.handle)
    }

    fn touch(&mut self, path: &str) {
        if let Some(cached) = self.handles.get_mut(path) {
            self.clock = self.clock.wrapping_add(1);
            cached.used = self.clock;
        }
    }

    fn cache(&mut self, path: String, handle: image::Handle) {
        self.clock = self.clock.wrapping_add(1);
        self.handles.insert(path, CachedAvatar { handle, used: self.clock });
        while self.handles.len() > AVATAR_CACHE {
            let Some(oldest) = self.handles.iter().min_by_key(|(_, cached)| cached.used).map(|(path, _)| path.clone()) else { break };
            self.handles.remove(&oldest);
        }
    }

    /// A merge renames `from` to `to`; carry what we learned so a photo lookup,
    /// a miss, or an in-flight answer follows the chat's new id.
    fn alias(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let path = self.known.remove(from);
        if let Some(at) = self.checked.remove(from) { self.checked.entry(to.to_owned()).or_insert(at); }
        let missing = self.missing.remove(from);
        let failed = self.failed.remove(from);
        let inflight = self.inflight.remove(from);
        if let Some(path) = path {
            self.missing.remove(to);
            self.failed.remove(to);
            self.known.entry(to.to_owned()).or_insert(path);
        } else if !self.known.contains_key(to) {
            if missing {
                self.missing.insert(to.to_owned());
            } else if failed {
                self.failed.insert(to.to_owned());
            }
        }
        if inflight {
            self.inflight.insert(to.to_owned());
        }
    }
}

/// Who got, read and played a message of ours, out of how many people.
#[derive(Debug, Clone)]
pub struct Info { pub chat: String, pub id: String, pub seen: Vec<crate::store::Seen>, pub total: usize }

pub struct App {
    composer: compose::State,
    access: access::Access,
    store: Store,
    commands: UnboundedSender<Command>,
    pub p: &'static Palette,
    look: Look,
    system_dark: bool,
    pub pattern: bool,
    pub link: Link,
    pub linked: bool,
    /// The code to scan, and how wide to draw it.
    pub qr: Option<(image::Handle, f32)>,
    pub by_phone: bool,
    pub phone: String,
    pub code: Option<Result<String, String>>,
    pub history: Option<f64>,
    pub baileys: String,
    pub screen: Screen,
    pub chats: Vec<ChatRow>,
    pub shown: Vec<usize>,
    pub filter: Filter,
    pub search: String,
    pub list_y: f32,
    /// How wide the chat list was dragged; see `list_width` for what fits.
    list_w: f32,
    pub thread: Option<Thread>,
    pub draft: text_editor::Content,
    pub menu: Option<Menu>,
    /// The menu that closed last, and when.
    closing: Option<(Menu, std::time::Instant)>,
    /// Where a message menu was opened, and whether its emoji are expanded.
    menu_at: Point,
    menu_more: bool,
    picker: emoji::Picker,
    reactors: Vec<(String, String, String)>,
    /// The message whose receipts are shown beside the chat.
    pub info: Option<Info>,
    forward_query: String,
    pub find: (String, Vec<Found>),
    side: Side,
    /// The panel that is sliding away, how, and how many did before.
    turn: Option<(Screen, bubble::Turn)>,
    turns: u64,
    /// The call on screen, if one is ringing, running or just ended.
    pub call: Option<call::CallUi>,
    /// Whether the call is collapsed into the small bar at the top.
    pub call_minimized: bool,
    /// Keeps Windows' call platform and incoming-call notification up to date.
    windows_call: platform::WindowsCall,
    /// What is typed into the "Join a call link" dialog.
    pub join_link: String,
    /// The photo that fills the window, and where it grew from.
    viewer: Option<image::Handle>,
    media: Option<MediaViewer>,
    media_key: u64,
    inline_media: Option<(String, String, iced::task::Handle)>,
    viewer_from: Point,
    /// Notifications that wait for a photo: chat, title, words, and whose photo to show.
    notes: Vec<(String, String, String, String, String)>,
    pub problem: Option<String>,
    /// Counts them, so that each leaves by itself in time.
    problems: u64,
    pub fetching: HashSet<String>,
    unavailable: HashSet<String>,
    avatars: Avatars,
    /// Latest offset reported by the list scrollable, updated even when the
    /// scroll gate drops the app message, so chat menus anchor correctly.
    list_y_live: Arc<AtomicU32>,
    /// Latest physical coordinates reported by the thread scrollable.
    thread_scroll: ScrollMeter,
    list_glide: view::Glide,
    thread_glide: view::Glide,
    /// Where the mouse last went down.
    pointer: view::Pressed,
    /// What the list says about the connection, and which outage it is about.
    notice: Notice,
    outage: u32,
    focused: bool,
    /// Last availability sent for us, so focus changes and reconnects do not repeat it.
    online: Option<bool>,
    /// Other people's online and typing state per chat.
    presence: HashMap<String, Presence>,
    activity: HashMap<String, String>,
    /// Counts 15-second presence refreshes; every fourth refreshes every watched chat.
    refresh_ticks: u32,
    composing: bool,
    maximized: bool,
    /// Room for everything below the title bar.
    pub size: (f32, f32),
}

static UPDATES: Mutex<Option<UnboundedReceiver<Update>>> = Mutex::new(None);

/// Two worker threads are plenty for file dialogs and picture decoding.
struct Small(tokio::runtime::Runtime);
impl iced::Executor for Small {
    fn new() -> Result<Self, std::io::Error> {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(4).thread_stack_size(1 << 20).enable_all().build().map(Self)
    }
    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) { drop(self.0.spawn(f)) }
    fn block_on<T>(&self, f: impl Future<Output = T>) -> T { self.0.block_on(f) }
    fn enter<R>(&self, f: impl FnOnce() -> R) -> R { let _g = self.0.enter(); f() }
}

pub fn run(store: Store, commands: UnboundedSender<Command>, updates: UnboundedReceiver<Update>) -> iced::Result {
    *UPDATES.lock().unwrap() = Some(updates);
    let boot = Mutex::new(Some((store, commands)));
    let icon = ::image::load_from_memory(include_bytes!("../../../assets/icon-64.png")).ok().and_then(|i| window::icon::from_rgba(i.to_rgba8().into_raw(), 64, 64).ok());
    iced::application(
        move || {
            let (store, commands) = boot.lock().unwrap().take().expect("one window");
            let mut app = App::new(store, commands);
            if std::env::args_os().any(|s| s == "--mcp") { app.access.start(); }
            let watch = app.watch_outage();
            let handle = window::latest().then(|id| match id {
                Some(id) => window::raw_id::<Message>(id).map(Message::WindowHandle),
                None => Task::none(),
            });
            (app, Task::batch([iced::system::theme().map(Message::System), watch, handle]))
        },
        App::update,
        view::view,
    )
    .title(App::title)
    .theme(App::theme)
    .subscription(App::subscription)
    .executor::<Small>()
    .font(include_bytes!("../../../assets/fonts/Roboto-Regular.ttf").as_slice())
    .font(include_bytes!("../../../assets/fonts/Roboto-Medium.ttf").as_slice())
    .font(include_bytes!("../../../assets/fonts/Roboto-Italic.ttf").as_slice())
    .font(include_bytes!("../../../assets/fonts/Roboto-Bold.ttf").as_slice())
    .font(include_bytes!("../../../assets/fonts/Roboto-BoldItalic.ttf").as_slice())
    .default_font(widgets::REGULAR)
    .window(window::Settings { size: iced::Size::new(1180.0, 760.0), min_size: Some(iced::Size::new(420.0, 480.0)), position: window::Position::Centered, icon, exit_on_close_request: false, decorations: !cfg!(windows), platform_specific: borderless(), ..Default::default() })
    .run()
}

/// Keeps the system's shadow and rounded corners around our own title bar.
fn borderless() -> window::settings::PlatformSpecific {
    #[cfg(windows)]
    return window::settings::PlatformSpecific { undecorated_shadow: true, ..Default::default() };
    #[cfg(not(windows))]
    Default::default()
}

fn delete_word_shortcut(event: iced::Event, _status: iced::event::Status, _window: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if modifiers.jump() && matches!(key.as_ref(), keyboard::Key::Named(keyboard::key::Named::Backspace)) => Some(Message::Key(Shortcut::DeleteWord)),
        _ => None,
    }
}

fn updates() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(64, async |mut out| {
        use iced::futures::SinkExt;
        let Some(mut rx) = UPDATES.lock().unwrap().take() else { return };
        while let Some(u) = rx.recv().await {
            if out.send(Message::Engine(u)).await.is_err() {
                return;
            }
        }
    })
}

impl App {
    fn new(store: Store, commands: UnboundedSender<Command>) -> Self {
        let meta = |k: &str| store.meta(k).ok().flatten();
        let look = match meta("look").as_deref() { Some("dark") => Look::Dark, Some("light") => Look::Light, _ => Look::System };
        let picker = emoji::Picker::load(meta("emoji_recent"));
        let side = Side::load(meta);
        let (pattern, linked) = (meta("pattern").as_deref() != Some("off"), meta("me").is_some());
        let list_w = meta("list_w").and_then(|w| w.parse().ok()).unwrap_or(view::LIST_W);
        let windows_call = platform::WindowsCall::new(commands.clone());
        let mut app = Self {
            composer: Default::default(), access: Default::default(),
            media: None, media_key: 0, inline_media: None,
            activity: HashMap::new(),
            store, commands, p: &DARK, look, system_dark: true, pattern, link: Link::Connecting, linked, qr: None, by_phone: false, phone: String::new(), code: None, history: None,
            baileys: String::new(), screen: Screen::Chats, chats: vec![], shown: vec![], filter: Filter::All, search: String::new(), list_y: 0.0, list_w, thread: None,
            draft: text_editor::Content::new(), menu: None, closing: None, menu_at: Point::ORIGIN, menu_more: false, picker, reactors: vec![], info: None, forward_query: String::new(), find: Default::default(), problem: None, problems: 0, side, turn: None, turns: 0, call: None, call_minimized: false, windows_call, join_link: String::new(), viewer: None, viewer_from: Point::ORIGIN, notes: vec![], fetching: HashSet::new(), unavailable: HashSet::new(), avatars: Avatars::default(), list_y_live: Arc::new(AtomicU32::new(0.0f32.to_bits())), thread_scroll: ScrollMeter::default(), list_glide: view::Glide::default(), thread_glide: view::Glide::default(), pointer: Default::default(), notice: Notice::None, outage: 0, focused: true, online: None, presence: HashMap::new(), refresh_ticks: 0, composing: false, maximized: false, size: (1180.0, 760.0 - frame::BAR_H),
        };
        app.repaint();
        app.load_chats();
        app
    }

    fn title(&self) -> String {
        match self.chats.iter().filter(|c| c.unread != 0 && !c.archived).count() { 0 => "whats-rs".into(), n => format!("({n}) whats-rs") }
    }

    fn theme(&self) -> iced::Theme {
        let p = self.p;
        iced::Theme::custom("whats-rs", iced::theme::Palette { background: p.surface, text: p.ink, primary: p.accent, success: p.accent, warning: p.danger, danger: p.danger })
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(updates),
            iced::system::theme_changes().map(Message::System),
            iced::event::listen_with(|event, _, id| match event {
                iced::Event::Window(window::Event::Focused) => Some(Message::Focus(true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Focus(false)),
                iced::Event::Window(window::Event::Resized(s)) => Some(Message::Resized(s.width, s.height)),
                iced::Event::Window(window::Event::CloseRequested) => Some(Message::CloseWindow(id)),
                iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::Attached(Some(path))),
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key.as_ref() {
                    keyboard::Key::Named(keyboard::key::Named::Escape) => Some(Message::Key(Shortcut::Escape)),
                    keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => Some(Message::MediaStep(-1)),
                    keyboard::Key::Named(keyboard::key::Named::ArrowRight) => Some(Message::MediaStep(1)),
                    keyboard::Key::Character("k" | "n") if modifiers.command() => Some(Message::Key(Shortcut::Search)),
                    _ => None,
                },
                _ => None,
            }),
            if self.draft.cursor().selection.is_none() {
                iced::event::listen_with(delete_word_shortcut)
            } else {
                Subscription::none()
            },
            if self.composer.voice.is_some() || self.composer.playback.as_ref().is_some_and(compose::Playback::playing) || self.access.enabled() {
                let quick = self.composer.playback.as_ref().is_some_and(compose::Playback::playing);
                iced::time::every(std::time::Duration::from_millis(if quick { 100 } else { 250 })).map(|_| Message::ServiceTick)
            } else { Subscription::none() },
            if self.call.is_some() {
                iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::CallTick)
            } else {
                Subscription::none()
            },
            if self.presence.values().any(|p| p.typing) {
                iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::PresenceTick)
            } else {
                Subscription::none()
            },
            if self.linked && self.link == Link::Open && self.focused && !self.side.locked {
                iced::time::every(std::time::Duration::from_secs(15)).map(|_| Message::PresenceRefresh)
            } else {
                Subscription::none()
            },
        ])
    }

    fn tell(&self, c: Command) { let _ = self.commands.send(c); }

    pub fn presence(&self, chat: &str) -> Presence { self.presence.get(chat).copied().unwrap_or_default() }

    fn typing_label(&self, chat: &str) -> &str {
        self.activity.get(chat).map_or("typing…", String::as_str)
    }

    /// Tells WhatsApp we are online only while the window is focused and unlocked.
    fn share_presence(&mut self) {
        let online = self.focused && !self.side.locked;
        if self.link == Link::Open && self.online != Some(online) {
            self.online = Some(online);
            self.tell(Command::Presence { online });
        }
    }

    /// Asks the bridge for presence updates on the open chat and the recent chats
    /// visible in the list, so typing and online state work beyond the open thread.
    fn watch_presence(&mut self) {
        if self.link != Link::Open || !self.linked || self.side.locked {
            return;
        }
        let mut chats = Vec::new();
        if let Some(t) = &self.thread {
            chats.push(t.chat.clone());
        }
        for row in self.visible_rows() {
            if let Some(c) = self.shown.get(row).and_then(|i| self.chats.get(*i))
                && !c.blocked && !chats.contains(&c.id) && chats.len() < 25 {
                chats.push(c.id.clone());
            }
        }
        for c in self.chats.iter().filter(|c| !c.archived && !c.blocked) {
            if chats.len() >= 25 {
                break;
            }
            if !chats.contains(&c.id) {
                chats.push(c.id.clone());
            }
        }
        if !chats.is_empty() {
            self.tell(Command::Watch { chats });
        }
    }

    /// Ends someone's typing state while keeping their online or last-seen status.
    fn end_typing(&mut self, chat: &str) {
        if self.presence(chat).typing && let Some(t) = self.thread.as_mut().filter(|t| t.chat == chat) {
            t.paused = Some(std::time::Instant::now());
        }
        self.activity.remove(chat);
        let Some(p) = self.presence.get_mut(chat) else { return };
        p.typing = false;
        p.typing_at = None;
        if *p == Presence::default() {
            self.presence.remove(chat);
        }
    }

    /// Expires typing indicators whose paused update never arrived.
    fn expire_typing(&mut self, now: std::time::Instant) {
        for p in self.presence.values_mut() {
            if p.typing && p.typing_at.is_some_and(|at| now.saturating_duration_since(at) >= TYPING_TIMEOUT) {
                p.typing = false;
                p.typing_at = None;
            }
        }
        self.presence.retain(|_, p| *p != Presence::default());
        self.activity.retain(|chat,_| self.presence.get(chat).is_some_and(|p| p.typing));
    }

    /// Connecting takes a moment at every start and after short drops, so say
    /// nothing at first, then a word, and only then that something is wrong.
    fn watch_outage(&mut self) -> Task<Message> {
        self.outage += 1;
        let outage = self.outage;
        let after = |seconds, notice| Task::perform(async move { tokio::time::sleep(std::time::Duration::from_secs(seconds)).await }, move |()| Message::StillDown { outage, notice });
        Task::batch([after(2, Notice::Connecting), after(12, Notice::Offline)])
    }

    fn repaint(&mut self) {
        self.p = match self.look { Look::Dark => &DARK, Look::Light => &LIGHT, Look::System if self.system_dark => &DARK, Look::System => &LIGHT };
    }

    pub fn look(&self) -> Look { self.look }

    fn load_chats(&mut self) {
        match self.store.chats(engine::now()) {
            Ok(c) => {
                self.chats = c;
                if self.side.me.is_none() { self.side.me = self.store.meta("me").ok().flatten(); }
            }
            Err(e) => self.problem = Some(format!("whats-rs could not read its files: {e}")),
        }
        self.sift();
    }

    fn sift(&mut self) {
        let q = self.search.trim().to_lowercase();
        let digits: String = q.chars().filter(char::is_ascii_digit).collect();
        let fits = |c: &ChatRow| {
            let kind = match self.filter {
                Filter::All => !c.archived,
                Filter::Unread => c.unread != 0 && !c.archived,
                Filter::Groups => c.is_group() && !c.archived,
                Filter::Archived => c.archived,
            };
            if q.is_empty() { kind } else { c.name.to_lowercase().contains(&q) || (digits.len() > 3 && c.id.contains(&digits)) }
        };
        self.shown = self.chats.iter().enumerate().filter(|(_, c)| fits(c)).map(|(i, _)| i).collect();
    }

    /// A phone number typed into search that is not a chat yet.
    pub fn new_number(&self) -> Option<String> {
        let q = self.search.trim();
        let digits: String = q.chars().filter(char::is_ascii_digit).collect();
        let phone = q.chars().all(|c| c.is_ascii_digit() || " +-()".contains(c)) && (8..=15).contains(&digits.len());
        (phone && self.shown.is_empty()).then_some(digits)
    }

    /// The chat list's width in a window that shows both sides. Each side
    /// keeps enough room to be usable, also after the window shrinks.
    pub fn list_width(&self) -> f32 { self.list_w.min(self.size.0 - view::RAIL_W - 380.0).clamp(280.0, 640.0) }

    pub fn chat(&self, id: &str) -> Option<&ChatRow> { self.chats.iter().find(|c| c.id == id) }

    /// The decoded avatar ready for `chat`, if any. `view` only reads this; all
    /// I/O and decoding happens in tasks started by `pump_avatars`.
    pub fn avatar(&self, chat: &str) -> Option<&image::Handle> {
        self.avatars.photo(chat)
    }

    /// Chat rows whose avatars are actually inside the list viewport, in
    /// on-screen order. `view::list` lays rows out with this same geometry, so
    /// overscan rows are rendered with initials but are not requested.
    fn visible_rows(&self) -> std::ops::Range<usize> {
        if self.screen != Screen::Chats || !self.linked {
            return 0..0;
        }
        // Narrow layout shows either the list or the open thread, never both.
        if self.size.0 < 800.0 && self.thread.is_some() {
            return 0..0;
        }
        let total = self.shown.len();
        if total == 0 {
            return 0..0;
        }
        let chrome = view::LIST_TOP + call::list_reserved(self) + if self.notice == Notice::Offline { NOTICE_H } else { 0.0 };
        let viewport = (self.size.1 - chrome).max(0.0);
        if viewport <= 0.0 {
            return 0..0;
        }
        let lead = if self.new_number().is_some() { ITEM_H } else if self.search.trim().is_empty() { 0.0 } else { panels::HEAD };
        let top = self.live_list_y();
        let first = (((top - lead).max(0.0) / ROW).floor() as usize).min(total);
        let last = (((top + viewport - lead).max(0.0) / ROW).ceil() as usize).max(first).min(total);
        first..last
    }

    /// Avatars worth loading right now: visible chat rows first (viewport
    /// priority), then the active thread's header. Nothing off-screen.
    fn avatar_targets(&self) -> Vec<String> {
        if !self.linked || (self.screen != Screen::Chats && self.size.0 < 800.0) {
            return Vec::new();
        }
        let mut targets = Vec::new();
        for row in self.visible_rows() {
            if let Some(&index) = self.shown.get(row)
                && let Some(chat) = self.chats.get(index)
                && !targets.contains(&chat.id)
            {
                targets.push(chat.id.clone());
            }
        }
        if let Some(thread) = &self.thread
            && !targets.contains(&thread.chat)
        {
            targets.push(thread.chat.clone());
        }
        // In a group, the people who wrote last are shown beside their messages.
        if let Some(thread) = self.thread.as_ref().filter(|t| t.chat.ends_with("@g.us")) {
            let mut people = 0;
            for sender in thread.messages.iter().rev().filter(|m| !m.from_me).filter_map(|m| m.sender.as_ref()) {
                if people == GROUP_FACES { break; }
                if !sender.is_empty() && !targets.contains(sender) {
                    targets.push(sender.clone());
                    people += 1;
                }
            }
        }
        targets
    }

    /// Starts only the work the current viewport needs: at most
    /// `AVATAR_REQUESTS` bridge lookups and `AVATAR_DECODES` image decodes.
    /// Recomputing targets on every call means a scroll immediately gives the
    /// remaining slots to rows now on screen instead of an old queue.
    fn pump_avatars(&mut self) -> Task<Message> {
        if !self.linked || self.side.locked {
            return Task::none();
        }
        let mut targets = self.avatar_targets();
        if let Some(chat) = self.call.as_ref().and_then(|c| c.info.chat.clone()) {
            if !targets.contains(&chat) { targets.push(chat); }
        }
        for who in self.panel_faces() { if !targets.contains(&who) { targets.push(who); } }
        let mut want_paths: Vec<String> = Vec::new();
        for chat in &targets {
            let Some(path) = self.avatars.known.get(chat).cloned() else { continue };
            if self.avatars.handles.contains_key(&path) {
                self.avatars.touch(&path);
            } else if !self.avatars.bad.contains(&path) && !want_paths.contains(&path) {
                want_paths.push(path);
            }
        }
        let mut tasks = Vec::new();
        let epoch = self.avatars.epoch;
        for path in want_paths {
            if self.avatars.decoding.len() >= AVATAR_DECODES {
                break;
            }
            if self.avatars.decoding.contains(&path) || self.avatars.handles.contains_key(&path) || self.avatars.bad.contains(&path) {
                continue;
            }
            self.avatars.decoding.insert(path.clone());
            let file = path.clone();
            tasks.push(Task::perform(
                async move {
                    let decoded = tokio::task::spawn_blocking(move || decode_avatar(Path::new(&file))).await.ok().flatten();
                    (epoch, path, decoded)
                },
                |(epoch, path, handle)| Message::AvatarDecoded { epoch, path, handle },
            ));
        }
        if self.link == Link::Open {
            let mut asks = Vec::new();
            for chat in &targets {
                if self.avatars.inflight.len() + asks.len() >= AVATAR_REQUESTS {
                    break;
                }
                if self.avatars.inflight.contains(chat) { continue; }
                let failed = self.avatars.failed.contains(chat);
                let stale = self.avatars.checked.get(chat).is_some_and(|at| at.elapsed().as_secs() >= if failed { 30 } else { 300 });
                if !stale && (self.avatars.known.contains_key(chat) || self.avatars.missing.contains(chat) || failed) {
                    continue;
                }
                asks.push(chat.clone());
            }
            for chat in asks {
                self.avatars.inflight.insert(chat.clone());
                let _ = self.commands.send(Command::ProfilePhoto { chat });
            }
        }
        Task::batch(tasks)
    }

    fn live_list_y(&self) -> f32 {
        let live = f32::from_bits(self.list_y_live.load(Ordering::Relaxed));
        if live.is_finite() { live.max(0.0) } else { self.list_y }
    }

    /// Refreshes the thread's exact physical scroll coordinates from the last
    /// renderer report before work that depends on them (anchoring on new or
    /// older pages, or holding the top edge when an image changes height).
    /// Settling/hold-top reports are never gated, so those states are left to
    /// `Thread::scrolled` where their one-shot rules live.
    fn sync_thread_viewport(&mut self) {
        let Some((from_top, overflow)) = self.thread_scroll.latest() else { return };
        if let Some(t) = &mut self.thread
            && t.scroll.known
            && !t.scroll.settling
            && t.scroll.hold_top.is_none()
        {
            t.sync_viewport(from_top, overflow);
        }
    }

    /// The message info that belongs to the open chat, if its message is still there.
    pub fn info_here(&self) -> Option<(&Info, &MessageRow)> {
        let info = self.info.as_ref().filter(|i| self.thread.as_ref().is_some_and(|t| t.chat == i.chat))?;
        Some((info, self.message(&info.id).filter(|m| m.kind != "deleted")?))
    }

    fn load_info(&mut self) {
        let Some(info) = &mut self.info else { return };
        match self.store.seen_by(&info.chat, &info.id) {
            Ok((seen, total)) => { info.seen = seen; info.total = total; }
            Err(e) => self.problem = Some(format!("whats-rs could not read its files: {e}")),
        }
    }

    fn load_thread(&mut self) -> Task<Message> {
        self.sync_thread_viewport();
        let Some(t) = &mut self.thread else { return Task::none() };
        let mut fetched = match self.store.messages(&t.chat, t.limit) {
            Ok(m) => m,
            Err(e) => {
                self.problem = Some(format!("whats-rs could not read its files: {e}"));
                return Task::none();
            }
        };
        // While the user is reading older messages, keep the window they already
        // have: if arrivals pushed its oldest message out, ask for a wider one.
        if !t.scroll.following && !t.messages.is_empty() {
            for _ in 0..4 {
                let Some(missing) = widen(&t.messages, &fetched, t.limit) else { break };
                t.limit += missing;
                match self.store.messages(&t.chat, t.limit) {
                    Ok(m) => fetched = m,
                    Err(e) => {
                        self.problem = Some(format!("whats-rs could not read its files: {e}"));
                        break;
                    }
                }
            }
        }
        let effect = t.absorb(fetched);
        if self.info.as_ref().is_some_and(|i| i.chat == t.chat) {
            self.load_info();
        }
        let Some(t) = &mut self.thread else { return Task::none() };
        // Keep the pinned bar in step with pins/unpins, including ones made
        // elsewhere. When the shown pin disappears, fall back to the newest.
        if let Ok(pins) = self.store.pinned(&t.chat) {
            if t.pins != pins {
                let was = t.pins.get(t.pin_at).map(|p| p.id.clone());
                t.pins = pins;
                t.pin_at = was.and_then(|id| t.pins.iter().position(|p| p.id == id)).unwrap_or_else(|| t.pins.len().saturating_sub(1));
            }
        }
        let chat = t.chat.clone();
        let mut pictures = Vec::new();
        // Prefetch only the photos most likely to be visible on opening. The
        // remaining media can still be opened from its message.
        let mut room = 8;
        for (i, m) in t.messages.iter().enumerate().rev() {
            if matches!(m.kind.as_str(), "video" | "gif") && m.path.is_some() { self.fetching.remove(&m.id); }
            if !matches!(m.kind.as_str(), "image" | "sticker") { continue; }
            let open = m.album.as_ref().is_some_and(|a| t.unfolded.contains(a));
            // Asked for when it came into view, and here now.
            let arrived = m.path.is_some() && self.fetching.contains(&m.id);
            if !open && !arrived {
                // An album shows four, so the others can wait.
                let hidden = m.album.is_some() && t.messages[..i].iter().filter(|o| o.pictured() && o.album == m.album).count() >= 4;
                if hidden || room == 0 || i + 20 < t.messages.len() { continue; }
                room -= 1;
            }
            if t.pictures.contains_key(&m.id) || self.unavailable.contains(&m.id) {
                continue;
            }
            match &m.path {
                Some(path) if t.decoding.insert(m.id.clone()) => {
                    pictures.push((m.id.clone(), path.clone()));
                }
                None if self.link == Link::Open && self.fetching.insert(m.id.clone()) => {
                    let _ = self.commands.send(Command::Download { chat: chat.clone(), id: m.id.clone() });
                }
                _ => {}
            }
        }
        let decode = if pictures.is_empty() { Task::none() } else { decode(chat.clone(), pictures) };
        let mut small = vec![];
        for id in self.store.thumbed(&t.chat).unwrap_or_default() {
            if t.messages.iter().any(|m| m.id == id) && !t.thumbed.contains(&id) {
                if let Ok(Some(jpeg)) = self.store.thumb(&t.chat, &id) { small.push((id.clone(), jpeg)); }
                t.thumbed.insert(id);
            }
        }
        let small = if small.is_empty() { Task::none() } else { thumbs(chat.clone(), small) };
        if self.focused {
            self.tell(Command::Read { chat });
        }
        let scroll = match effect {
            ScrollEffect::Latest => latest(),
            ScrollEffect::Offset(offset) => offset_from_bottom(offset),
            ScrollEffect::None | ScrollEffect::HoldTop => Task::none(),
        };
        Task::batch([scroll, decode, small])
    }

    /// Loads far enough to show `id` and scrolls to it, lighting it briefly.
    fn jump(&mut self, id: String) -> Task<Message> {
        self.menu = None;
        let Some(chat) = self.thread.as_ref().map(|t| t.chat.clone()) else { return Task::none() };
        let depth = self.store.depth(&chat, &id).unwrap_or(0);
        if depth == 0 || depth > REACH {
            self.problem = Some(if depth == 0 { "That message is not on this computer." } else { "That message is too far back to show here." }.into());
            return Task::none();
        }
        self.thread_glide.stop();
        if let Some(t) = &mut self.thread {
            t.limit = t.limit.max(depth + 20);
            t.scroll.following = false;
            t.scroll.settling = false;
            t.scroll.hold_top = None;
        }
        // Its old position no longer counts; reading it again would undo the above.
        self.thread_scroll.reset();
        let load = self.load_thread();
        let id = self.together(&id).swap_remove(0);
        if let Some(t) = &mut self.thread { t.lit = Some(id.clone()); }
        let dim = Task::perform(async { tokio::time::sleep(std::time::Duration::from_millis(1600)).await }, { let id = id.clone(); move |()| Message::Unlight(id.clone()) });
        Task::batch([load, iced::advanced::widget::operate(view::Locate::new(&id)).map(Message::Located), dim])
    }

    fn save_draft(&mut self) {
        if let Some(t) = &self.thread {
            let text = self.composer.edit.as_ref().map(|(_, draft, _)| draft.clone()).unwrap_or_else(|| self.draft.text());
            let text = text.trim_end();
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == t.chat) {
                if c.draft != text && self.store.set_draft(&t.chat, text).is_ok() {
                    c.draft = text.to_owned();
                }
            } else if !text.is_empty() {
                let _ = self.store.set_draft(&t.chat, text);
            }
            if self.composing {
                self.composing = false;
                self.tell(Command::Typing { chat: t.chat.clone(), active: false });
            }
        }
    }

    fn open(&mut self, id: String) -> Task<Message> { self.enter(id, true) }

    /// Opens a chat, at its newest message or wherever a jump goes next.
    fn enter(&mut self, id: String, newest: bool) -> Task<Message> {
        self.save_draft();
        self.composer = Default::default();
        let draft = self.chat(&id).map(|c| c.draft.clone()).unwrap_or_default();
        self.draft = text_editor::Content::with_text(&draft);
        if self.link == Link::Open && self.linked && !self.side.locked {
            self.tell(Command::Watch { chats: vec![id.clone()] });
        }
        self.thread = Some(Thread::new(id));
        self.thread_scroll.reset(); self.thread_glide.stop();
        self.fetching.clear();
        self.unavailable.clear();
        self.menu = None;
        // The panel stays beside the chat where there is room for both.
        if self.size.0 < 800.0 || self.screen == Screen::NewGroup { self.screen = Screen::Chats; }
        Task::batch([self.load_thread(), if newest { latest() } else { Task::none() }, operation::focus(COMPOSER), self.pump_avatars()])
    }

    /// Puts `text` where the cursor is in the message bar.
    fn type_in(&mut self, text: String) -> Task<Message> {
        self.menu = None;
        Task::batch([self.update(Message::Edit(text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text))))), operation::focus(COMPOSER)])
    }

    /// Whether a photo or sticker should be loaded once it is on screen.
    pub fn wants(&self, t: &Thread, m: &MessageRow) -> bool {
        (matches!(m.kind.as_str(), "image" | "sticker") || m.kind == "gif" && m.path.is_none())
            && !t.pictures.contains_key(&m.id) && !t.decoding.contains(&m.id) && !self.fetching.contains(&m.id) && !self.unavailable.contains(&m.id)
            && (m.path.is_some() || (self.link == Link::Open && self.side.on("auto_photos")))
    }

    /// Loads what one bubble shows: a photo, a sticker, or the first four of an album.
    fn load_pictures(&mut self, id: &str) -> Task<Message> {
        let mut ids = self.together(id);
        let Some(t) = &self.thread else { return Task::none() };
        if !self.message(id).and_then(|m| m.album.as_ref()).is_some_and(|a| t.unfolded.contains(a)) { ids.truncate(4); }
        let wanted: Vec<_> = ids.iter().filter_map(|id| self.message(id)).filter(|m| self.wants(t, m)).map(|m| (m.id.clone(), m.path.clone())).collect();
        let chat = t.chat.clone();
        let mut here = vec![];
        for (id, path) in wanted {
            match path {
                Some(path) => {
                    if let Some(t) = &mut self.thread { t.decoding.insert(id.clone()); }
                    here.push((id, path));
                }
                None => {
                    self.tell(Command::Download { chat: chat.clone(), id: id.clone() });
                    self.fetching.insert(id);
                }
            }
        }
        if here.is_empty() { Task::none() } else { decode(chat, here) }
    }

    fn open_media(&mut self, id: String) -> Task<Message> {
        self.inline_media = None;
        let Some(t) = &self.thread else { return Task::none() };
        let Some(m) = self.message(&id) else { return Task::none() };
        let download = m.path.as_ref().is_none_or(|p| !Path::new(p).is_file());
        let chat = t.chat.clone();
        let frame = t.pictures.get(&id).or_else(|| t.thumbs.get(&id)).cloned();
        let video = m.kind == "video";
        self.media = Some(MediaViewer { chat: chat.clone(), id: id.clone(), frame, zoom: 1, started: false, playing: false,
            position: 0.0, muted: false, task: None, error: None });
        if download && self.fetching.insert(id.clone()) {
            self.tell(Command::Download { chat, id });
        }
        if video { Task::none() } else { self.start_media(false) }
    }

    fn start_media(&mut self, play: bool) -> Task<Message> {
        let Some(v) = &self.media else { return Task::none() };
        let Some(m) = self.message(&v.id) else { return Task::none() };
        let Some(path) = m.path.clone().filter(|p| Path::new(p).is_file()) else { return Task::none() };
        let kind = m.kind.clone();
        if !play && kind == "video" { return Task::none(); }
        self.media_key = self.media_key.wrapping_add(1);
        let key = self.media_key;
        let v = self.media.as_mut().unwrap();
        v.started = true;
        v.playing = play || kind == "gif" || kind == "sticker" || kind == "video";
        v.error = None;
        let (task, handle) = Task::stream(media_frames(key, path, kind, v.position, v.muted)).abortable();
        v.task = Some(handle.abort_on_drop());
        task
    }

    fn used(&mut self, emoji: &str) {
        if let Some(all) = self.picker.used(emoji) { let _ = self.store.set_meta("emoji_recent", &all); }
    }

    /// The ticked messages, oldest first.
    pub fn ticked(&self) -> Vec<String> {
        let Some(t) = &self.thread else { return vec![] };
        t.ticked.as_ref().map_or_else(Vec::new, |ids| t.messages.iter().filter(|m| ids.contains(&m.id)).map(|m| m.id.clone()).collect())
    }

    /// The messages shown in one bubble with this one: its album, or only itself.
    pub fn together(&self, id: &str) -> Vec<String> {
        let album = self.message(id).filter(|m| m.pictured()).and_then(|m| m.album.as_ref());
        let (Some(album), Some(t)) = (album, &self.thread) else { return vec![id.to_owned()] };
        t.messages.iter().filter(|m| m.pictured() && m.album.as_ref() == Some(album)).map(|m| m.id.clone()).collect()
    }

    /// Reactions to an album go to the album itself, as on the phone.
    pub fn react_to(&self, id: &str) -> String {
        self.message(id).filter(|m| m.pictured()).and_then(|m| m.album.clone()).filter(|a| self.message(a).is_some_and(|m| m.kind == "album")).unwrap_or_else(|| id.to_owned())
    }

    fn message(&self, id: &str) -> Option<&MessageRow> { self.thread.as_ref()?.messages.iter().find(|m| m.id == id) }

    fn update(&mut self, message: Message) -> Task<Message> {
        let was = self.menu.clone();
        let trouble = self.problem.clone();
        let mut task = self.apply(message);
        if self.media.as_ref().is_some_and(|v| self.side.locked || !self.linked || self.thread.as_ref().is_none_or(|t|
            t.chat != v.chat || !t.messages.iter().any(|m| m.id == v.id && (m.pictured() || m.kind == "sticker"))
        )) {
            self.media = None;
        }
        if self.inline_media.as_ref().is_some_and(|(chat, id, _)| !self.focused || self.side.locked
            || self.thread.as_ref().is_none_or(|t| &t.chat != chat || !t.messages.iter().any(|m| &m.id == id))) {
            self.inline_media = None;
        }
        if self.access.scope.as_ref().is_some_and(|chat| self.thread.as_ref().is_none_or(|t| &t.chat != chat)) {
            self.access.scope = None;
        }
        if self.side.locked || !self.linked {
            self.access.scope = None;
            self.composer.voice = None;
        }
        if self.call.is_some() || self.side.locked || !self.linked { self.composer.playback = None; }
        if self.call.is_some() && self.composer.voice.take().is_some() {
            self.problem = Some("Voice recording cancelled for a call.".into());
        }
        if self.problem.is_some() && self.problem != trouble {
            self.problems += 1;
            let n = self.problems;
            task = Task::batch([task, Task::perform(async { tokio::time::sleep(std::time::Duration::from_secs(7)).await }, move |()| Message::Settled(n))]);
        }
        // What just closed fades out first.
        if self.menu.is_some() {
            self.closing = None;
        } else if let Some(menu) = was && !cfg!(test) {
            self.closing = Some((menu, std::time::Instant::now()));
        }
        task
    }

    fn apply(&mut self, message: Message) -> Task<Message> {
        if !self.allowed(&message) { return Task::none(); }
        match message {
            Message::MediaClose => self.media = None,
            Message::MediaAction(action) => {
                if self.media.is_some() {
                    if !matches!(*action, Message::Star(_) | Message::PinMessage(_)) { self.media = None; }
                    return self.apply(*action);
                }
            }
            Message::MediaMenu => {
                if let Some(v) = self.media.take() { self.menu = Some(Menu::Message(v.id)); }
            }
            Message::MediaJump => {
                if let Some(v) = self.media.take() { return self.jump(v.id); }
            }
            Message::MediaStep(delta) => {
                if let (Some(t), Some(v)) = (&self.thread, &self.media) {
                    let photos: Vec<_> = t.messages.iter().filter(|m| m.pictured() || m.kind == "sticker").collect();
                    if let Some(i) = photos.iter().position(|m| m.id == v.id)
                        && let Some(m) = photos.get((i as i32 + delta) as usize) {
                        return self.open_media(m.id.clone());
                    }
                }
            }
            Message::MediaZoom(delta) => {
                if let Some(v) = &mut self.media { v.zoom = (v.zoom + delta).clamp(1, 4); }
            }
            Message::MediaPlay => {
                if let Some(v) = &mut self.media {
                    if v.playing {
                        v.task.take();
                        v.playing = false;
                        self.media_key = self.media_key.wrapping_add(1);
                    } else {
                        return self.start_media(true);
                    }
                }
            }
            Message::MediaSeek(seconds) => {
                if let Some(v) = &mut self.media { v.position = seconds as f32; }
                return self.start_media(true);
            }
            Message::MediaMute => {
                if let Some(v) = &mut self.media {
                    v.muted = !v.muted;
                    if v.playing { return self.start_media(true); }
                }
            }
            Message::InlinePlay(id) => {
                if self.inline_media.as_ref().is_some_and(|(_, current, _)| *current == id) {
                    self.inline_media = None;
                } else if let (Some(t), Some(m)) = (&self.thread, self.message(&id))
                    && let Some(path) = m.path.clone()
                    && matches!(m.kind.as_str(), "gif" | "sticker") {
                    let chat = t.chat.clone();
                    let where_ = chat.clone();
                    let which = id.clone();
                    let stream = media_frames(0, path, m.kind.clone(), 0.0, true);
                    let (task, handle) = Task::stream(stream).map(move |message| match message {
                        Message::MediaFrame(_, frame, _) => Message::InlineFrame(where_.clone(), which.clone(), frame),
                        Message::MediaEnded(_, _) => Message::InlineStop(where_.clone(), which.clone()),
                        _ => unreachable!(),
                    }).abortable();
                    self.inline_media = Some((chat, id, handle.abort_on_drop()));
                    return task;
                } else {
                    return self.open_media(id);
                }
            }
            Message::InlineVisible(id) => {
                if self.inline_media.is_none() && self.focused && self.media.is_none() {
                    return self.apply(Message::InlinePlay(id));
                }
            }
            Message::InlineFrame(chat, id, frame) => {
                if let Some(t) = self.thread.as_mut().filter(|t| t.chat == chat)
                    && self.inline_media.as_ref().is_some_and(|(_, current, _)| *current == id) {
                    if !t.pictures.contains_key(&id) {
                        t.kept.push_back(id.clone());
                        if t.kept.len() > PICTURES && let Some(old) = t.kept.pop_front() { t.pictures.remove(&old); }
                    }
                    t.pictures.insert(id, frame);
                }
            }
            Message::InlineStop(chat, id) => {
                if self.inline_media.as_ref().is_some_and(|(from, current, _)| *from == chat && *current == id) {
                    self.inline_media = None;
                }
            }
            Message::MediaSave => {
                if let Some(v) = &self.media
                    && let Some(path) = self.message(&v.id).and_then(|m| m.path.clone()) {
                    return Task::perform(async move {
                        let name = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("media");
                        let Some(target) = rfd::AsyncFileDialog::new().set_file_name(name).save_file().await else { return Ok(()) };
                        let target = target.path().to_owned();
                        tokio::task::spawn_blocking(move || {
                            std::fs::copy(&path, &target).map(|_| ()).map_err(|e| format!("Could not save media: {e}"))
                        }).await.unwrap_or_else(|e| Err(format!("Could not save media: {e}")))
                    }, Message::MediaSaved);
                }
            }
            Message::MediaSaved(result) => { if let Err(e) = result { self.problem = Some(e); } }
            Message::MediaFrame(key, frame, position) => {
                if key == self.media_key && let Some(v) = &mut self.media {
                    v.frame = Some(frame);
                    v.position = position;
                }
            }
            Message::MediaEnded(key, error) => {
                if key == self.media_key && let Some(v) = &mut self.media {
                    v.playing = false;
                    v.error = error;
                    v.position = 0.0;
                }
            }
            Message::Panel(act) => return self.panel(act),
            Message::Engine(u) => return self.engine(u),
            Message::Go(s) => return self.go(s),
            Message::Open(id) => return self.open(id),
            Message::Close => { self.save_draft(); self.composer = Default::default(); self.thread = None; self.thread_scroll.reset(); self.thread_glide.stop(); self.draft = text_editor::Content::new(); self.menu = None; return self.pump_avatars(); }
            Message::Search(q) => {
                self.search = q;
                self.sift();
                self.list_glide.stop();
                self.list_y = 0.0;
                self.list_y_live.store(0, Ordering::Relaxed);
                return Task::batch([operation::scroll_to(view::CHATS, AbsoluteOffset { x: None, y: Some(0.0) }), self.seek(), self.pump_avatars()]);
            }
            Message::Filter(f) => { self.screen = Screen::Chats; self.list_glide.stop(); self.filter = f; self.menu = None; self.search.clear(); self.sift(); return self.pump_avatars(); }
            Message::ListWidth(w) => { self.list_w = w; self.list_w = self.list_width(); }
            Message::ListWidthDone => { let _ = self.store.set_meta("list_w", &self.list_w.to_string()); }
            Message::ListScrolled(y) => {
                self.list_y = y;
                self.list_y_live.store(y.to_bits(), Ordering::Relaxed);
                return self.pump_avatars();
            }
            Message::ThreadScrolled { from_top, overflow } | Message::ThreadScrollInput { from_top, overflow } => {
                if matches!(message, Message::ThreadScrollInput { .. }) && let Some(t) = &mut self.thread {
                    t.scroll.settling = false;
                }
                let outcome = self.thread.as_mut().map(|t| t.scrolled(from_top, overflow)).unwrap_or(ScrollOutcome::None);
                match outcome {
                    ScrollOutcome::Restore(offset) => return offset_from_bottom(offset),
                    ScrollOutcome::Paginate => return self.load_thread(),
                    ScrollOutcome::None => {}
                }
            }
            Message::JumpLatest => {
                self.thread_glide.stop();
                if let Some(t) = &mut self.thread {
                    t.jump_latest();
                    return latest();
                }
            }
            Message::ToggleAccess => {
                self.menu = None;
                if self.access.enabled() && !self.side.locked && self.linked {
                    if let Some(t) = &self.thread {
                        self.access.scope = (self.access.scope.as_ref() != Some(&t.chat)).then(|| t.chat.clone());
                    }
                }
            }
            Message::ServiceTick => {
                self.access.process(&self.store, self.linked && !self.side.locked && self.link == Link::Open);
                self.voice_action(compose::Action::Tick);
            }
            Message::Voice(action) => self.voice_action(action),
            Message::Seek(id, part) => self.seek_note(&id, part),
            Message::Speed => self.next_speed(),
            Message::Format(style) => return self.format(style),
            Message::EmojiStep(by) => {
                let n = self.composer.emoji.len();
                if n > 0 { self.composer.at = (self.composer.at as i32 + by).rem_euclid(n as i32) as usize; }
            }
            Message::TakeEmoji(i) => return self.take_emoji(i),
            Message::Info(id) => {
                self.menu = None;
                self.info = id.and_then(|id| Some(Info { chat: self.thread.as_ref()?.chat.clone(), id, seen: vec![], total: 0 }));
                self.load_info();
                return self.pump_avatars();
            }
            Message::Amend(id) => return self.amend(id),
            Message::CancelAmend => self.cancel_amend(),
            Message::Mention(id) => return self.choose_mention(id),
            Message::Edit(a) => {
                let edits = a.is_edit();
                let closed = matches!(a, text_editor::Action::Edit(text_editor::Edit::Insert(':')));
                self.draft.perform(a);
                self.suggest_emoji(closed);
                if edits { self.update_mentions(); }
                if edits && let Some(t) = &self.thread {
                    let active = !self.draft.text().trim().is_empty();
                    if active != self.composing {
                        self.composing = active;
                        self.tell(Command::Typing { chat: t.chat.clone(), active });
                    }
                }
            }
            Message::Submit => {
                let text = self.draft.text().trim().to_owned();
                if !text.is_empty() && self.thread.is_some() {
                    let mentions = self.composer.targets(&text);
                    if let Some((id, _, _)) = &self.composer.edit {
                        if self.link != Link::Open {
                            self.problem = Some("Reconnect before editing.".into());
                            return Task::none();
                        }
                        let chat = self.thread.as_ref().unwrap().chat.clone();
                        self.tell(Command::EditText { chat, id: id.clone(), text, mentions });
                        self.cancel_amend();
                        return operation::focus(COMPOSER);
                    }
                    self.composer.selected.clear();
                    self.composer.suggestions.clear();
                    self.composer.emoji.clear();
                    let (quote, chat) = {
                        let t = self.thread.as_mut().unwrap();
                        t.motion.capture();
                        let quote = t.reply.take().map(|r| r.id);
                        t.jump_latest();
                        (quote, t.chat.clone())
                    };
                    self.draft = text_editor::Content::new();
                    if self.composing {
                        self.composing = false;
                        self.tell(Command::Typing { chat: chat.clone(), active: false });
                    }
                    self.tell(Command::Send { chat, text, quote, mentions });
                    return Task::batch([latest(), operation::focus(COMPOSER)]);
                }
            }
            Message::Attach => return Task::perform(async { rfd::AsyncFileDialog::new().set_title("Send a file").pick_file().await.map(|f| f.path().to_owned()) }, Message::Attached),
            Message::AttachMedia(sticker) => {
                self.menu = None;
                let (title, label, ext) = if sticker { ("Send a sticker", "WebP sticker", "webp") } else { ("Send a GIF", "Animated GIF", "gif") };
                return Task::perform(async move {
                    rfd::AsyncFileDialog::new().set_title(title).add_filter(label, &[ext]).pick_file().await.map(|f| f.path().to_owned())
                }, Message::Attached);
            }
            Message::Attached(Some(path)) => {
                if path.is_file() {
                    let chat = self.thread.as_mut().map(|t| {
                        t.jump_latest();
                        t.chat.clone()
                    });
                    if let Some(chat) = chat {
                        self.tell(Command::SendFile { chat, path });
                        return latest();
                    }
                }
            }
            Message::Attached(None) => {}
            Message::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                self.menu_more = false;
                match &self.menu {
                    // These open where the pointer is.
                    Some(Menu::App | Menu::OwnPhoto | Menu::Message(_) | Menu::React(_) | Menu::Reactions(_)) => {
                        let at = self.pointer.at();
                        self.menu_at = Point::new(at.x, at.y - frame::BAR_H);
                        if let (Some(Menu::Reactions(id)), Some(t)) = (&self.menu, &self.thread) {
                            // Reactions to an album may be on it or on one of its photos.
                            let mut ids = self.together(id);
                            let whole = self.react_to(id);
                            if !ids.contains(&whole) { ids.insert(0, whole); }
                            self.reactors = ids.iter().flat_map(|id| self.store.reactors(&t.chat, id).unwrap_or_default()).collect();
                        }
                    }
                    Some(Menu::Emoji) => { self.picker.reset(); return operation::focus(emoji::SEARCH); }
                    Some(Menu::Find) => { self.find = Default::default(); return operation::focus(FIND); }
                    Some(Menu::JoinCall) => { self.join_link.clear(); return operation::focus(JOIN); }
                    Some(Menu::Forward(_)) => { self.forward_query.clear(); return operation::focus(FORWARD); }
                    _ => {}
                }
            }
            Message::Closed => {
                self.closing = None;
                if !matches!(self.menu, Some(Menu::Photo(_))) { self.viewer = None; }
            }
            Message::Turned => self.turn = None,
            Message::NoteDue(id) => self.announce("", Some(&id)),
            Message::MoreReactions => {
                self.menu_more = true;
                if matches!(self.menu, Some(Menu::Message(_) | Menu::React(_))) { self.picker.reset(); return operation::focus(emoji::SEARCH); }
            }
            Message::Emoji(e) => {
                self.used(e);
                let typed = self.type_in(e.to_owned());
                // Stays open, to pick more than one.
                self.menu = Some(Menu::Emoji);
                return typed;
            }
            Message::PickSearch(q) => {
                self.picker.query = q;
                self.picker.y = 0.0;
                return operation::scroll_to(emoji::LIST, AbsoluteOffset { x: None, y: Some(0.0) });
            }
            Message::PickScroll(y) => self.picker.y = y,
            Message::PickTab(i) => {
                self.picker.query.clear();
                self.picker.y = self.picker.start(i);
                return operation::scroll_to(emoji::LIST, AbsoluteOffset { x: None, y: Some(self.picker.y) });
            }
            Message::Browse(url) => if let Err(e) = platform::browse(&url) { self.problem = Some(format!("Could not open the link: {e}")); },
            Message::Want(id) => return self.load_pictures(&id),
            Message::Thumbs(chat, all) => if let Some(t) = self.thread.as_mut().filter(|t| t.chat == chat) {
                t.thumbs.extend(all.into_iter().filter_map(|(id, h)| Some((id, h?))));
            },
            Message::Star(id) => {
                self.menu = None;
                if let (Some(t), Some(m)) = (&self.thread, self.message(&id)) {
                    let (chat, starred) = (t.chat.clone(), !m.starred);
                    for id in self.together(&id) { self.tell(Command::Star { chat: chat.clone(), starred, id }); }
                }
            }
            Message::PinMessage(id) => {
                self.menu = None;
                if let (Some(t), Some(m)) = (&self.thread, self.message(&id)) { self.tell(Command::Pin { chat: t.chat.clone(), pinned: !m.pinned, id }); }
            }
            Message::Remove { mut ids, everyone } => {
                self.menu = None;
                // An album without photos has nothing left to show.
                let gone: HashSet<String> = ids.iter().filter(|id| self.together(id).iter().all(|m| ids.contains(m))).map(|id| self.react_to(id)).collect();
                ids.extend(gone.into_iter().filter(|id| !ids.contains(id)).collect::<Vec<_>>());
                if let Some(t) = &mut self.thread {
                    t.ticked = None;
                    let chat = t.chat.clone();
                    for id in ids { self.tell(Command::Remove { chat: chat.clone(), id, everyone }); }
                }
            }
            Message::Select(on) => {
                self.menu = None;
                if let Some(t) = &mut self.thread { t.ticked = on.then(Vec::new); t.reply = None; }
            }
            Message::Tick(id) => {
                let ids = self.together(&id);
                if let Some(ticked) = self.thread.as_mut().and_then(|t| t.ticked.as_mut()) {
                    if ticked.contains(&id) { ticked.retain(|t| !ids.contains(t)); } else { ticked.extend(ids); }
                }
            }
            Message::Unfold(album) => {
                if let Some(t) = &mut self.thread { t.unfolded.insert(album); }
                return self.load_thread();
            }
            Message::StarTicked => {
                let ids = self.ticked();
                let starred = !ids.iter().all(|id| self.message(id).is_some_and(|m| m.starred));
                if let Some(t) = &mut self.thread {
                    t.ticked = None;
                    let chat = t.chat.clone();
                    for id in ids { self.tell(Command::Star { chat: chat.clone(), id, starred }); }
                }
            }
            Message::Find(q) => {
                let found = match &self.thread {
                    Some(t) if !q.trim().is_empty() => self.store.find(&t.chat, q.trim(), 50).unwrap_or_default(),
                    _ => vec![],
                };
                self.find = (q, found);
            }
            Message::Jump(id) => return self.jump(id),
            Message::JumpPinned => {
                let Some(t) = &mut self.thread else { return Task::none() };
                if t.pins.is_empty() { return Task::none(); }
                t.pin_at = (t.pin_at + 1) % t.pins.len();
                let id = t.pins[t.pin_at].id.clone();
                return self.jump(id);
            }
            Message::Located(offset) => return offset_from_bottom(offset),
            Message::Unlight(id) => if let Some(t) = &mut self.thread && t.lit.as_ref() == Some(&id) { t.lit = None },
            Message::Export => {
                self.menu = None;
                let Some(t) = &self.thread else { return Task::none() };
                let (chat, name) = (t.chat.clone(), self.chat(&t.chat).map_or_else(String::new, |c| c.name.clone()));
                let safe: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
                return Task::perform(
                    async move { rfd::AsyncFileDialog::new().set_title("Export chat").set_file_name(format!("Chat with {safe}.txt")).add_filter("Text", &["txt"]).save_file().await.map(|f| f.path().to_owned()) },
                    move |path| Message::Exported(chat.clone(), path),
                );
            }
            Message::Exported(chat, Some(path)) => {
                let Some(db) = self.store.path() else {
                    self.problem = Some("Could not export the chat: the profile is not on disk.".into());
                    return Task::none();
                };
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || export_chat(&db, &chat, &path))
                            .await
                            .map_err(|e| format!("background task failed: {e}"))
                            .and_then(|result| result)
                    },
                    Message::ExportSaved,
                );
            }
            Message::Exported(_, None) => {}
            Message::ExportSaved(result) => {
                if let Err(e) = result { self.problem = Some(format!("Could not export the chat: {e}")); }
            }
            Message::Disappearing(seconds) => {
                self.menu = None;
                if let Some(t) = &self.thread { self.tell(Command::Disappearing { chat: t.chat.clone(), seconds }); }
            }
            Message::CallLink(video) => {
                self.menu = None;
                if let Some(t) = &self.thread { self.tell(Command::CallLink { chat: t.chat.clone(), video }); }
            }
            Message::StartCall { chat, video } => {
                let task = self.start_call(chat, video);
                self.sync_platform_call();
                return task;
            }
            Message::JoinLinkPrompt(link) => {
                self.join_link = link;
                self.menu = Some(Menu::JoinCall);
                return operation::focus(JOIN);
            }
            Message::JoinInput(value) => self.join_link = value.chars().filter(|c| !c.is_control()).take(512).collect(),
            Message::JoinCall { link, video } => {
                let task = self.start_join_call(link, video);
                self.sync_platform_call();
                return task;
            }
            Message::Call(action) => {
                let task = self.call_action(action);
                self.sync_platform_call();
                return task;
            }
            Message::CallDismiss(id) => {
                if self.call.as_ref().is_some_and(|c| c.info.id == id && c.info.phase == crate::protocol::CallPhase::Ended) {
                    self.call = None;
                    self.call_minimized = false;
                    self.sync_platform_call();
                }
            }
            Message::CallTick => if self.call.is_some() { self.sync_platform_call(); },
            Message::PresenceTick => self.expire_typing(std::time::Instant::now()),
            Message::HideDots => {}
            Message::PresenceRefresh => {
                if self.link != Link::Open || !self.linked || !self.focused || self.side.locked {
                    return Task::none();
                }
                self.refresh_ticks = self.refresh_ticks.wrapping_add(1);
                if self.refresh_ticks % 4 == 0 {
                    // Every minute: refresh our own availability and every recent chat.
                    self.online = None;
                    self.share_presence();
                    self.watch_presence();
                } else if let Some(t) = &self.thread {
                    // Every 15 seconds: refresh the open chat, whose presence is on screen.
                    self.tell(Command::Watch { chats: vec![t.chat.clone()] });
                }
                return self.pump_avatars();
            }
            Message::Unblock => if let Some(t) = &self.thread { self.tell(Command::Block { chat: t.chat.clone(), blocked: false }) },
            Message::Sure(what) => {
                self.menu = None;
                let Some(chat) = self.thread.as_ref().map(|t| t.chat.clone()) else { return Task::none() };
                match what {
                    Sure::Block => self.tell(Command::Block { chat, blocked: true }),
                    Sure::Clear => self.tell(Command::Clear { chat }),
                    Sure::Leave => self.tell(Command::Leave { chat }),
                    Sure::Delete => {
                        self.tell(Command::DeleteChat { chat });
                        return self.update(Message::Close);
                    }
                }
            }
            Message::ForwardQuery(q) => self.forward_query = q,
            Message::ForwardTo(to) => {
                if let (Some(Menu::Forward(ids)), Some(t)) = (self.menu.take(), &self.thread) {
                    for id in ids { self.tell(Command::Forward { chat: t.chat.clone(), id, to: to.clone() }); }
                    return self.open(to);
                }
            }
            Message::ChatMenu(i) => {
                if let Some(&c) = self.shown.get(i) {
                    let at = self.pointer.at();
                    self.menu_at = Point::new(at.x, at.y - frame::BAR_H);
                    self.menu = Some(Menu::Chat { id: self.chats[c].id.clone() });
                }
            }
            Message::Reply(id) => {
                self.cancel_amend();
                let reply = self.message(&id).map(|m| Reply {
                    id: m.id.clone(),
                    sender: m.sender.clone().unwrap_or_default(),
                    name: if m.from_me { "You".into() } else { m.sender_name.clone() },
                    text: if m.text.is_empty() { crate::store::label(&m.kind).into() } else { m.text.clone() },
                });
                if let Some(t) = &mut self.thread { t.reply = reply; }
                self.menu = None;
                return operation::focus(COMPOSER);
            }
            Message::Unreply => if let Some(t) = &mut self.thread { t.reply = None },
            Message::React(id, emoji) => {
                self.menu = None;
                self.used(emoji);
                // An empty emoji is deliberate: it removes our reaction.
                if let Some(t) = &self.thread { self.tell(Command::React { chat: t.chat.clone(), id, emoji: emoji.to_owned() }); }
            }
            Message::Copy(id) => {
                self.menu = None;
                if let Some(m) = self.message(&id) { return iced::clipboard::write(m.text.clone()); }
            }
            Message::Retry(id) => if let Some(t) = &self.thread { self.tell(Command::Retry { chat: t.chat.clone(), id }) },
            Message::File(id) => {
                self.menu = None;
                let (Some(t), Some(m)) = (&self.thread, self.message(&id)) else { return Task::none() };
                if m.pictured() || m.kind == "sticker" { return self.open_media(id); }
                match &m.path {
                    Some(path) if std::path::Path::new(path).exists() => {
                        if compose::sound(&m.kind, m.mime.as_deref()).is_some() {
                            self.play_note(id, path.clone());
                        } else if let Err(e) = platform::open(path) { self.problem = Some(format!("Could not open the file: {e}")); }
                    }
                    _ => {
                        self.tell(Command::Download { chat: t.chat.clone(), id: id.clone() });
                        self.unavailable.remove(&id);
                        self.fetching.insert(id);
                    }
                }
            }
            Message::Decoded(chat, pictures) => {
                // A decoded photo can change bubble heights; use the renderer's
                // exact top edge rather than an older gated report.
                self.sync_thread_viewport();
                if let Some(t) = &mut self.thread && t.chat == chat {
                    let mut resized = false;
                    for (id, handle) in pictures {
                        if !t.decoding.remove(&id) { continue; }
                        self.fetching.remove(&id);
                        if let Some(handle) = handle {
                            t.pictures.insert(id.clone(), handle);
                            t.kept.retain(|k| *k != id);
                            t.kept.push_back(id);
                            if t.kept.len() > PICTURES && let Some(old) = t.kept.pop_front() { t.pictures.remove(&old); }
                            resized = true;
                        } else {
                            self.unavailable.insert(id);
                        }
                    }
                    if resized && t.scroll.following {
                        t.jump_latest();
                        return latest();
                    } else if resized && t.scroll.known {
                        t.scroll.hold_top = Some(t.scroll.from_top);
                    }
                }
            }
            Message::AvatarDecoded { epoch, path, handle } => {
                if epoch == self.avatars.epoch {
                    self.avatars.decoding.remove(&path);
                    if let Some(handle) = handle {
                        self.avatars.cache(path, handle);
                    } else {
                        self.avatars.bad.insert(path);
                    }
                    return self.pump_avatars();
                }
            }
            Message::Flag(chat, flag) => {
                self.menu = None;
                let close = flag == Flag::Reminder(true) && self.thread.as_ref().is_some_and(|t| t.chat == chat);
                self.tell(Command::Flag { chat, flag });
                if close { return self.update(Message::Close); }
            }
            Message::MarkAllRead => {
                self.menu = None;
                for c in self.chats.iter().filter(|c| c.unread != 0) { self.tell(Command::Read { chat: c.id.clone() }); }
            }
            Message::MarkRead(chat) => { self.menu = None; self.tell(Command::Read { chat }); }
            Message::ByPhone(on) => { self.by_phone = on; self.code = None; }
            Message::Phone(s) => { self.phone = s.chars().filter(|c| c.is_ascii_digit() || " +".contains(*c)).collect(); self.code = None; }
            Message::Pair => { self.code = Some(Ok(String::new())); self.tell(Command::Pair { phone: self.phone.clone() }); }
            Message::Look(l) => {
                self.look = l;
                let _ = self.store.set_meta("look", match l { Look::System => "system", Look::Dark => "dark", Look::Light => "light" });
                self.repaint();
            }
            Message::System(m) => { self.system_dark = m != iced::theme::Mode::Light; self.repaint(); }
            Message::Pattern(on) => { self.pattern = on; let _ = self.store.set_meta("pattern", if on { "on" } else { "off" }); }
            Message::LogOut => { self.menu = None; self.tell(Command::Logout); }
            Message::Reconnect => {
                self.tell(Command::Connect);
                self.notice = Notice::Connecting;
                return self.watch_outage();
            }
            Message::StillDown { outage, notice } => {
                if outage == self.outage && self.link != Link::Open { self.notice = notice; }
            }
            Message::Dismiss => self.problem = None,
            Message::Settled(n) => if n == self.problems { self.problem = None },
            Message::Focus(on) => {
                self.focused = on;
                let lock = self.seen(on);
                if !on {
                    self.save_draft();
                    if self.composer.voice.as_ref().is_some_and(|v| v.recording()) { self.voice_action(compose::Action::Stop); }
                }
                self.share_presence();
                if on {
                    self.watch_presence();
                    return Task::batch([lock, self.load_thread(), self.pump_avatars()]);
                }
            }
            Message::Resized(w, h) => {
                self.size = (w, (h - frame::BAR_H).max(0.0));
                self.menu = None;
                let state = window::latest().and_then(window::is_maximized).map(|on| Message::Window(Chrome::Maximized(on)));
                return Task::batch([self.pump_avatars(), state]);
            }
            Message::Window(Chrome::Maximized(on)) => self.maximized = on,
            Message::Window(act) => return window::latest().and_then(move |id| match act {
                Chrome::Drag => window::drag(id),
                Chrome::Resize(edge) => window::drag_resize(id, edge),
                Chrome::Minimize => window::minimize(id, true),
                Chrome::Maximize => window::toggle_maximize(id),
                Chrome::Menu => window::show_system_menu(id),
                Chrome::Close => Task::done(Message::CloseWindow(id)),
                Chrome::Maximized(_) => Task::none(),
            }),
            Message::Key(Shortcut::Search) => { let turned = self.go(Screen::Chats); return Task::batch([turned, operation::focus(SEARCH), operation::select_all(SEARCH), self.pump_avatars()]); }
            Message::Key(Shortcut::Escape) => {
                if self.media.take().is_some() { return Task::none(); }
                if self.menu.take().is_some() {
                } else if !self.composer.emoji.is_empty() { self.composer.emoji.clear();
                } else if self.info_here().is_some() { self.info = None;
                } else if self.thread.as_mut().is_some_and(|t| t.ticked.take().is_some()) {
                } else if self.thread.as_mut().is_some_and(|t| t.reply.take().is_some()) {
                } else if !self.search.is_empty() { self.search.clear(); self.sift(); return self.pump_avatars(); }
                else if self.side.picked.take().is_some() {}
                else if self.screen != Screen::Chats { return self.update(panels::back(self.screen)); }
                else { return self.update(Message::Close); }
            }
            Message::Key(Shortcut::DeleteWord) => {
                let cursor = self.draft.cursor();
                let before = self.draft.text().lines().nth(cursor.position.line).and_then(|line| line.chars().take(cursor.position.column).last());
                if cursor.selection.is_none() && before.is_some_and(|c| !c.is_whitespace()) {
                    let _ = self.update(Message::Edit(text_editor::Action::Select(text_editor::Motion::WordLeft)));
                    return self.update(Message::Edit(text_editor::Action::Edit(text_editor::Edit::Backspace)));
                }
            }
            Message::WindowHandle(raw) => {
                self.windows_call.set_window(raw as isize);
                self.sync_platform_call();
            }
            Message::CloseWindow(id) => { self.save_draft(); return window::close(id); }
        }
        Task::none()
    }

    /// Shows waiting notifications for this chat (or whose sender is `target`),
    /// with the sender's photo if we have it.
    fn announce(&mut self, target: &str, deadline: Option<&str>) {
        let (due, rest) = std::mem::take(&mut self.notes).into_iter().partition(|n| {
            if let Some(id) = deadline { return n.4 == id; }
            if n.3 != target && n.0 != target { return false; }
            // A group picture may arrive before either of two different senders.
            !self.avatars.inflight.contains(&n.3) &&
                (self.avatars.known.contains_key(&n.3) || !self.avatars.inflight.contains(&n.0))
        });
        self.notes = rest;
        for (chat, title, words, face, _) in due {
            let photo = self.avatars.known.get(&face).or_else(|| self.avatars.known.get(&chat)).map(PathBuf::from);
            // The lock may have closed since.
            let (title, words, photo) = if self.side.locked { ("whats-rs".into(), "New message".into(), None) } else { (title, words, photo) };
            if !cfg!(test) { platform::notify(title, words, self.side.on("notify_sound"), photo); }
        }
    }

    fn engine(&mut self, u: Update) -> Task<Message> {
        match u {
            Update::Link { state, qr } => {
                let already_open = self.link == Link::Open;
                let dropped = already_open && state != Link::Open;
                self.link = state;
                if state == Link::Open { self.notice = Notice::None; }
                let watch = if dropped { self.watch_outage() } else { Task::none() };
                self.qr = qr.and_then(|q| qr_image(&q));
                if state == Link::Open {
                    self.linked = true;
                    self.problem = None;
                    self.code = None;
                    // Lookups that failed while the connection was down can be
                    // tried again now; confirmed "no photo" answers stay cached.
                    self.avatars.failed.clear();
                    self.unavailable.clear();
                    // A repeated "open" (for example when the username arrives a
                    // moment later) must not blank live presence; only a real
                    // reconnect from offline clears it.
                    self.online = None;
                    if !already_open { self.presence.clear(); }
                    self.share_presence();
                    self.watch_presence();
                    self.tell(Command::Account);
                    return Task::batch([self.load_thread(), self.pump_avatars()]);
                }
                self.online = None;
                self.presence.clear();
                self.activity.clear();
                if let Some(t) = &mut self.thread { t.paused = None; t.typist = None; }
                if state == Link::Pairing { self.linked = false; }
                if matches!(state, Link::Unlinked | Link::Pairing | Link::Replaced) {
                    self.access.scope = None;
                    self.composer = Default::default();
                    self.avatars.clear();
                    self.thread_scroll.reset(); self.thread_glide.stop();
                } else if state == Link::Offline {
                    // A lost bridge will not answer these; remember them as
                    // retryable (not misses) so the next Open asks for them again.
                    for chat in self.avatars.inflight.drain() {
                        if !self.avatars.known.contains_key(&chat) && !self.avatars.missing.contains(&chat) {
                            self.avatars.failed.insert(chat);
                        }
                    }
                }
                return Task::batch([watch, self.pump_avatars()]);
            }
            Update::Changed { chats, in_chats, merged } => {
                let mut renamed = None;
                for (from, to) in merged {
                    if let Some(t) = &mut self.thread {
                        if t.chat == from {
                            t.chat = to.clone();
                            renamed = Some(to.clone());
                        }
                    }
                    if let Some(p) = self.presence.remove(&from) && !self.presence.contains_key(&to) {
                        self.presence.insert(to.clone(), p);
                    }
                    self.avatars.alias(&from, &to);
                    for note in &mut self.notes {
                        if note.0 == from { note.0 = to.clone(); }
                        if note.3 == from { note.3 = to.clone(); }
                    }
                }
                // A LID chat renamed to its phone number needs its presence
                // subscription under the new id too.
                if let Some(chat) = renamed && self.link == Link::Open && self.linked && !self.side.locked {
                    self.tell(Command::Watch { chats: vec![chat] });
                }
                if chats { self.load_chats(); }
                let load = if self.thread.as_ref().is_some_and(|t| in_chats.contains(&t.chat)) { self.load_thread() } else { Task::none() };
                let media = if self.media.as_ref().is_some_and(|v| !v.started) { self.start_media(false) } else { Task::none() };
                return Task::batch([load, self.pump_avatars(), media]);
            }
            Update::Notify { chat, id } => {
                let watching = self.focused && self.thread.as_ref().is_some_and(|t| t.chat == chat);
                let wanted = self.side.on(if chat.ends_with("@g.us") { "notify_groups" } else { "notify_people" });
                if !watching && wanted && let Ok(Some((kind, text, name))) = self.store.message_text(&chat, &id) {
                    let name = if name.is_empty() { crate::store::number(&chat) } else { name };
                    let words = if !self.side.on("notify_words") || self.side.locked { "New message".into() } else if text.is_empty() { crate::store::label(&kind).into() } else { format::plain(&text).into_owned() };
                    if self.side.locked {
                        platform::notify("whats-rs".into(), words, self.side.on("notify_sound"), None);
                        return Task::none();
                    }
                    // In a group, who said it; their photo is the notification picture.
                    let group = chat.ends_with("@g.us");
                    let who = if group && self.side.on("notify_words") { self.store.message_sender(&chat, &id).ok().flatten() } else { None };
                    let face = if group { self.store.message_author(&chat, &id).ok().flatten().unwrap_or_else(|| chat.clone()) } else { chat.clone() };
                    let key = format!("{chat}:{id}");
                    self.notes.push((chat.clone(), name, who.map_or_else(|| words.clone(), |w| format!("{w}: {words}")), face.clone(), key.clone()));
                    for candidate in [&face, &chat] {
                        let fresh = self.avatars.checked.get(candidate).is_none_or(|at| at.elapsed().as_secs() < 300);
                        if fresh && self.avatars.known.contains_key(candidate) { break; }
                        if fresh && self.avatars.missing.contains(candidate) { continue; }
                        self.avatars.failed.remove(candidate);
                        if self.avatars.inflight.insert(candidate.clone()) { self.tell(Command::ProfilePhoto { chat: candidate.clone() }); }
                    }
                    self.announce(&face, None);
                    if self.notes.iter().any(|n| n.4 == key) {
                        return Task::perform(async { tokio::time::sleep(std::time::Duration::from_secs(4)).await }, move |()| Message::NoteDue(key.clone()));
                    }
                }
            }
            Update::History(p) => self.history = (p < 100.0).then_some(p),
            Update::Presence { chat, online, typing, last_seen } => {
                let previous = self.presence.get(&chat).copied().unwrap_or_default();
                let paused = previous.typing && !typing;
                if let Some(t) = self.thread.as_mut().filter(|t| t.chat == chat) {
                    if typing { t.paused = None; }
                    if paused { t.paused = Some(std::time::Instant::now()); }
                }
                // Being online hides last seen; going offline without a fresh
                // timestamp keeps any last seen we already know.
                self.activity.remove(&chat);
                let last_seen = if online { None } else { last_seen.or(previous.last_seen).filter(|v| *v > 0) };
                let state = Presence { online, typing, last_seen, typing_at: typing.then(std::time::Instant::now) };
                if state == Presence::default() {
                    self.presence.remove(&chat);
                } else {
                    self.presence.insert(chat, state);
                }
                if paused { return hide_dots(); }
            }
            Update::TypingEnded { chat } => {
                let active = self.presence(&chat).typing;
                self.end_typing(&chat);
                if active { return hide_dots(); }
            }
            Update::Arrival { chat, id, sender, outgoing } => {
                let typing = self.presence(&chat).typing;
                if let Some(t) = self.thread.as_mut().filter(|t| t.chat == chat)
                    && self.focused && !self.side.locked && t.scroll.following && t.ticked.is_none() {
                    let recent = t.paused.is_some_and(|at| at.elapsed().as_millis() < 650);
                    let from_dots = !outgoing && (typing || recent) && (!chat.ends_with("@g.us") || t.typist == sender);
                    if from_dots { t.paused = None; t.typist = None; }
                    t.motion.arrive(id, outgoing, from_dots);
                }
            }
            Update::Activity { chat, recording, participant } => {
                if self.presence(&chat).typing {
                    if let Some(t) = self.thread.as_mut().filter(|t| t.chat == chat) { t.typist = participant.clone(); }
                    let action = if recording { "recording audio…" } else { "typing…" };
                    let label = participant.map_or_else(|| action.to_owned(), |id| {
                        let name = self.chat(&id).map(|c| c.name.clone())
                            .or_else(|| self.thread.as_ref().filter(|t| t.chat == chat)?.messages.iter().rev()
                                .find(|m| m.sender.as_ref() == Some(&id)).map(|m| m.sender_name.clone()))
                            .filter(|name| !name.is_empty()).unwrap_or_else(|| crate::store::number(&id));
                        format!("{name} is {action}")
                    });
                    self.activity.insert(chat, label);
                }
            }
            Update::PairCode(c) => self.code = Some(c),
            // Left in the message bar, so that sending it stays a choice.
            Update::CallLink { chat, url } => if self.thread.as_ref().is_some_and(|t| t.chat == chat) {
                return self.type_in(url);
            },
            Update::Call(info) => {
                let task = self.call_update(info);
                self.sync_platform_call();
                return task;
            }
            Update::CallFrame { id, jpeg, local } => self.call_frame(id, jpeg, local),
            Update::CallLost => {
                let task = self.call_lost();
                self.sync_platform_call();
                return task;
            }
            Update::DownloadFailed { id } => {
                self.fetching.remove(&id);
                if let Some(v) = self.media.as_mut().filter(|v| v.id == id) {
                    v.error = Some("Could not download this media.".into());
                }
                self.unavailable.insert(id);
            }
            Update::PhotoChanged { chat, removed } => {
                self.avatars.inflight.remove(&chat);
                self.avatars.failed.remove(&chat);
                self.avatars.missing.remove(&chat);
                self.avatars.checked.remove(&chat);
                if let Some(path) = self.avatars.known.remove(&chat) {
                    self.avatars.handles.remove(&path);
                    self.avatars.bad.remove(&path);
                }
                if removed {
                    self.avatars.checked.insert(chat.clone(), std::time::Instant::now());
                    self.avatars.missing.insert(chat.clone());
                    self.announce(&chat, None);
                } else if self.notes.iter().any(|n| n.3 == chat || n.0 == chat) && self.avatars.inflight.insert(chat.clone()) {
                    self.tell(Command::ProfilePhoto { chat });
                }
                return self.pump_avatars();
            }
            Update::ProfilePhoto { chat, path } => {
                let chat_id = chat.clone();
                // Only answers we are still waiting for in this session count;
                // anything from before logout/restart has already left `inflight`.
                if self.avatars.inflight.remove(&chat) {
                    self.avatars.checked.insert(chat.clone(), std::time::Instant::now());
                    if let Some(path) = path {
                        self.avatars.missing.remove(&chat);
                        self.avatars.failed.remove(&chat);
                        self.avatars.known.insert(chat, path);
                    } else {
                        self.avatars.known.remove(&chat);
                        self.avatars.missing.insert(chat);
                    }
                }
                self.announce(&chat_id, None);
                return self.pump_avatars();
            }
            Update::ProfilePhotoFailed { chat } => {
                self.avatars.checked.insert(chat.clone(), std::time::Instant::now());
                self.avatars.inflight.remove(&chat);
                self.announce(&chat, None);
                if !self.avatars.missing.contains(&chat) {
                    // Retryable: cleared on the next Link::Open, but do not
                    // immediately ask again in a loop while the link is open.
                    self.avatars.failed.insert(chat);
                }
                return self.pump_avatars();
            }
            Update::Account(a) => self.side.account = Some(a),
            Update::FullPhoto { chat, path } => if matches!(&self.menu, Some(Menu::Photo(id)) if *id == chat) { return panels::look(chat, path.into(), true); },
            Update::GroupMade { chat } => return self.open(chat),
            Update::Problem(s) => self.problem = Some(s),
            Update::Versions { baileys } => self.baileys = baileys,
            Update::Wiped => {
                self.composer = Default::default();
                self.access.scope = None;
                self.notes.clear();
                self.viewer = None;
                self.menu = None;
                self.closing = None;
                self.find = Default::default();
                self.fetching.clear();
                self.unavailable.clear();
                self.linked = false;
                self.online = None;
                self.presence.clear();
                self.call = None;
                self.call_minimized = false;
                self.join_link.clear();
                self.sync_platform_call();
                self.side.forget();
                self.avatars.clear();
                self.thread_scroll.reset(); self.thread_glide.stop();
                self.thread = None;
                self.draft = text_editor::Content::new();
                self.screen = Screen::Chats;
                self.filter = Filter::All;
                self.search.clear();
                self.load_chats();
                return self.pump_avatars();
            }
        }
        Task::none()
    }

    pub fn failed_to_load(&self, id: &str) -> bool { self.unavailable.contains(id) }
}

fn thumbs(chat: String, all: Vec<(String, Vec<u8>)>) -> Task<Message> {
    Task::perform(
        async move {
            let decode = tokio::task::spawn_blocking(move || all.into_iter().map(|(id, jpeg)| {
                let mut reader = ::image::ImageReader::new(Cursor::new(jpeg)).with_guessed_format().ok();
                if let Some(r) = &mut reader {
                    let mut limits = ::image::Limits::default();
                    (limits.max_image_width, limits.max_image_height) = (Some(1024), Some(1024));
                    r.limits(limits);
                }
                let handle = reader.and_then(|r| r.decode().ok()).map(|i| { let i = i.into_rgba8(); image::Handle::from_rgba(i.width(), i.height(), i.into_raw()) });
                (id, handle)
            }).collect());
            (chat, decode.await.unwrap_or_default())
        },
        |(chat, all)| Message::Thumbs(chat, all),
    )
}

struct MediaViewer {
    chat: String,
    id: String,
    frame: Option<image::Handle>,
    zoom: i32,
    started: bool,
    playing: bool,
    position: f32,
    muted: bool,
    task: Option<iced::task::Handle>,
    error: Option<String>,
}

fn media_frames(key: u64, path: String, kind: String, start: f32, muted: bool) -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(1, async move |mut out| {
        use iced::futures::SinkExt;
        use tokio::io::AsyncReadExt;
        let result: Result<(), &'static str> = async {
            if matches!(kind.as_str(), "image" | "sticker") {
                let mut still = decode_media_image(&path).await;
                if let Some(frame) = still.take() {
                    let _ = out.send(Message::MediaFrame(key, frame, 0.0)).await;
                } else {
                    return Err("Could not decode this picture.");
                }
                if kind != "sticker" { return Ok(()); }
                let (tx, mut rx) = tokio::sync::mpsc::channel(1);
                tokio::task::spawn_blocking(move || {
                    use ::image::{AnimationDecoder, ImageDecoder, codecs::webp::WebPDecoder};
                    let Ok(file) = std::fs::File::open(path) else { return };
                    let Ok(decoder) = WebPDecoder::new(std::io::BufReader::new(file)) else { return };
                    let (w, h) = decoder.dimensions();
                    if w > 1024 || h > 1024 || !decoder.has_animation() { return; }
                    for frame in decoder.into_frames().take(600) {
                        let Ok(frame) = frame else { return };
                        let (ms, divisor) = frame.delay().numer_denom_ms();
                        let pixels = frame.into_buffer();
                        let handle = image::Handle::from_rgba(w, h, pixels.into_raw());
                        if tx.blocking_send((handle, (ms / divisor.max(1)).clamp(20, 10_000))).is_err() { return; }
                    }
                });
                while let Some((frame, ms)) = rx.recv().await {
                    if out.send(Message::MediaFrame(key, frame, 0.0)).await.is_err() { break; }
                    tokio::time::sleep(std::time::Duration::from_millis(ms.into())).await;
                }
                return Ok(());
            }
            let mut ffmpeg = tokio::process::Command::new(crate::bundle::tool("ffmpeg"));
            ffmpeg.kill_on_drop(true).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).stdout(std::process::Stdio::piped());
            #[cfg(windows)]
            ffmpeg.creation_flags(0x08000000);
            ffmpeg.args(["-nostdin", "-v", "error", "-protocol_whitelist", "file", "-re"]);
            if kind == "gif" { ffmpeg.args(["-stream_loop", "-1"]); }
            let format = if Path::new(&path).extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) { "gif" } else { "mov" };
            let seek = format!("{start:.3}");
            let mut child = ffmpeg.args(["-ss", &seek, "-f", format, "-i"]).arg(&path).args([
                "-map", "0:v:0", "-an", "-sn", "-vf",
                "fps=24,scale=800:450:force_original_aspect_ratio=decrease,pad=800:450:(ow-iw)/2:(oh-ih)/2",
                "-pix_fmt", "rgba", "-f", "rawvideo", "-threads", "1", "pipe:1",
            ]).spawn().map_err(|_| "Could not start the player. Reinstall whats-rs.")?;
            let mut audio = None;
            let mut frames = 0;
            let mut stdout = child.stdout.take().ok_or("Could not start playback.")?;
            loop {
                let mut data = vec![0; 800 * 450 * 4];
                match tokio::time::timeout(std::time::Duration::from_secs(12), stdout.read_exact(&mut data)).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    _ => return Err("Playback stopped while decoding this media."),
                }
                if frames == 0 && kind == "video" && !muted {
                    let mut player = tokio::process::Command::new(crate::bundle::tool("ffplay"));
                    player.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                    #[cfg(windows)]
                    player.creation_flags(0x08000000);
                    audio = player.args(["-nodisp", "-autoexit", "-vn", "-sn", "-protocol_whitelist", "file",
                        "-ss", &seek, "-f", "mov", "-i"]).arg(&path).spawn().ok();
                }
                if out.send(Message::MediaFrame(key, image::Handle::from_rgba(800, 450, data), start + frames as f32 / 24.0)).await.is_err() { return Ok(()); }
                frames += 1;
            }
            drop(audio);
            if !child.wait().await.is_ok_and(|status| status.success()) { return Err("Could not play this media."); }
            Ok(())
        }.await;
        let _ = out.send(Message::MediaEnded(key, result.err().map(str::to_owned))).await;
    })
}

async fn decode_media_image(path: &str) -> Option<image::Handle> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut reader = ::image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        let mut limits = ::image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let pixels = reader.decode().ok()?.thumbnail(1800, 1800).into_rgba8();
        Some(image::Handle::from_rgba(pixels.width(), pixels.height(), pixels.into_raw()))
    }).await.ok().flatten()
}

/// Decodes at display size, so a 12-megapixel photo costs what it shows.
fn decode(chat: String, pictures: Vec<(String, String)>) -> Task<Message> {
    Task::perform(
        async move {
            let decode = tokio::task::spawn_blocking(move || pictures.into_iter().map(|(id, path)| {
                let handle = (|| {
                    let i = ::image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
                    let i = i.thumbnail(440, 540).into_rgba8();
                    Some(image::Handle::from_rgba(i.width(), i.height(), i.into_raw()))
                })();
                (id, handle)
            }).collect());
            (chat, decode.await.unwrap_or_default())
        },
        |(chat, pictures)| Message::Decoded(chat, pictures),
    )
}

/// Loads one profile photo off the UI thread: size/dimension/alloc limits,
/// centre-square crop, downscale to the avatar size, and a soft circular mask.
/// Returns `None` for missing or unreadable files so the caller can remember
/// the bad path instead of retrying it on every frame.
fn decode_avatar(path: &Path) -> Option<image::Handle> { decode_face(path, AVATAR_PX) }

fn decode_face(path: &Path, px: u32) -> Option<image::Handle> {
    let mut file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > AVATAR_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref().take(AVATAR_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > AVATAR_BYTES {
        return None;
    }
    let mut reader = ::image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(AVATAR_SIDE);
    limits.max_image_height = Some(AVATAR_SIDE);
    limits.max_alloc = Some(AVATAR_ALLOC);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return None;
    }
    let side = width.min(height);
    let square = image
        .crop_imm((width - side) / 2, (height - side) / 2, side, side)
        .resize_exact(px, px, ::image::imageops::FilterType::Triangle);
    let mut rgba = square.into_rgba8();
    circular_mask(&mut rgba);
    Some(image::Handle::from_rgba(rgba.width(), rgba.height(), rgba.into_raw()))
}

/// Anti-aliased alpha mask: opaque inside the inscribed circle, transparent
/// in the corners, one-pixel soft edge.
fn circular_mask(rgba: &mut ::image::RgbaImage) {
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return;
    }
    let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
    let radius = cx.min(cy);
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let coverage = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if coverage < 1.0 {
                let pixel = rgba.get_pixel_mut(x, y);
                pixel[3] = (pixel[3] as f32 * coverage).round() as u8;
            }
        }
    }
}

/// Always dark on white, inside the four blank modules that scanners need to
/// find the edges, so that it reads the same on a dark window.
fn qr_image(data: &str) -> Option<(image::Handle, f32)> {
    const QUIET: usize = 4;
    const K: usize = 5;
    let code = qrcode::QrCode::with_error_correction_level(data, qrcode::EcLevel::L).ok()?;
    let (w, dark) = (code.width(), code.to_colors());
    let side = w + 2 * QUIET;
    let mut px = Vec::with_capacity(side * side * K * K * 4);
    for y in 0..side * K {
        for x in 0..side * K {
            let (row, col) = ((y / K).wrapping_sub(QUIET), (x / K).wrapping_sub(QUIET));
            let on = row < w && col < w && dark[row * w + col] == qrcode::Color::Dark;
            let v = if on { 0x0f } else { 0xff };
            px.extend([v, v, v, 255]);
        }
    }
    let n = (side * K) as u32;
    Some((image::Handle::from_rgba(n, n, px), side as f32 * 4.0))
}

fn hide_dots() -> Task<Message> {
    Task::perform(async { tokio::time::sleep(std::time::Duration::from_millis(660)).await }, |_| Message::HideDots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_viewport_updates_do_not_dismiss_an_open_menu() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("dak.db")).unwrap();
        let (commands, _) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(store, commands);

        for menu in [Menu::App, Menu::Chat { id: "chat".into() }, Menu::Message("msg".into())] {
            let _ = app.update(Message::Menu(Some(menu.clone())));
            let _ = app.update(Message::ListScrolled(76.0));
            assert_eq!(app.menu, Some(menu));
            assert_eq!(app.list_y, 76.0);

            let _ = app.update(Message::Menu(None));
            assert_eq!(app.menu, None);
        }
    }

    fn row(n: i64, text: &str) -> MessageRow {
        MessageRow { waveform: vec![],
            n,
            id: format!("m{n}"),
            sender: None,
            sender_name: String::new(),
            from_me: false,
            ts: n,
            kind: "text".into(),
            text: text.into(),
            status: 0,
            quote: None,
            mime: None,
            file_name: None,
            size: None,
            width: None,
            height: None,
            seconds: None,
            path: None,
            edited: false,
            starred: false, pinned: false,
            reactions: String::new(),
            forwarded: 0, album: None, link: None, mentions: vec![], mine: String::new(),
        }
    }

    fn rows(range: std::ops::RangeInclusive<i64>) -> Vec<MessageRow> {
        range.map(|n| row(n, &format!("message {n}"))).collect()
    }

    /// A thread with messages loaded and its viewport settled at the bottom,
    /// then moved `gap` pixels above the newest message (out of `overflow`
    /// pixels of scrollable history).
    fn reading(messages: Vec<MessageRow>, gap: f32, overflow: f32) -> Thread {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(messages), ScrollEffect::Latest);
        assert_eq!(t.scrolled(overflow, overflow), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert_eq!(t.scrolled(overflow - gap, overflow), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert_eq!(t.gap(), gap);
        t
    }

    #[test]
    fn new_thread_starts_at_latest_and_hides_jump() {
        let mut t = Thread::new("chat".into());
        assert!(!t.show_jump);
        assert!(t.scroll.following);
        assert!(t.scroll.settling);

        assert_eq!(t.absorb(rows(1..=3)), ScrollEffect::Latest);
        assert!(!t.show_jump);
        assert!(t.scroll.following);

        assert_eq!(t.scrolled(300.0, 300.0), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert!(!t.show_jump);
        assert!(t.scroll.following);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (300.0, 300.0));
    }

    #[test]
    fn stale_report_before_bottom_arrives_is_sent_back_to_latest() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(1..=PAGE as i64)), ScrollEffect::Latest);

        // A report from the old scroll position arrives before our jump lands.
        assert_eq!(t.scrolled(0.0, 4000.0), ScrollOutcome::Restore(0.0));
        assert_eq!(t.limit, PAGE, "a stale report must not paginate");
        assert!(!t.show_jump);
        assert!(t.scroll.following);

        // Once the jump lands, the thread is settled at the newest message.
        assert_eq!(t.scrolled(4000.0, 4000.0), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert!(!t.show_jump);
        assert!(t.scroll.following);
    }

    #[test]
    fn first_drag_after_stale_report_works_without_a_bottom_callback() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(100..=159)), ScrollEffect::Latest);

        // A stale report from the previous position is corrected once.
        assert_eq!(t.scrolled(0.0, 4000.0), ScrollOutcome::Restore(0.0));
        assert!(!t.scroll.settling);
        assert!(!t.show_jump);
        assert_eq!(t.limit, PAGE);

        // iced never reports the jump landing; the user's first real drag must
        // still be accepted, not answered with another Restore(0).
        assert_eq!(t.scrolled(1200.0, 4000.0), ScrollOutcome::None);
        assert!(!t.scroll.following);
        assert!(t.show_jump);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (1200.0, 4000.0));

        // And that drag can carry on to load the earlier page.
        assert_eq!(t.scrolled(100.0, 4000.0), ScrollOutcome::Paginate);
        assert_eq!(t.limit, PAGE * 2);
        assert!(t.show_jump);
    }

    #[test]
    fn drag_without_any_initial_callback_is_corrected_at_most_once() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(100..=159)), ScrollEffect::Latest);

        // No ThreadScrolled has ever arrived (iced may skip reporting the
        // bottom). The first far report gets the single stale correction...
        assert_eq!(t.scrolled(3000.0, 4000.0), ScrollOutcome::Restore(0.0));
        assert!(!t.scroll.settling);
        assert!(!t.show_jump);

        // ...and the continuing drag is real input immediately, even though a
        // bottom callback still never arrives.
        assert_eq!(t.scrolled(2800.0, 4000.0), ScrollOutcome::None);
        assert!(!t.scroll.following);
        assert!(t.show_jump);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (2800.0, 4000.0));
    }

    #[test]
    fn jump_latest_clears_button_and_stays_pinned() {
        let mut t = reading(rows(1..=4), 600.0, 2000.0);
        assert!(t.show_jump);
        assert!(!t.scroll.following);
        t.scroll.hold_top = Some(1400.0);

        t.jump_latest();
        assert!(!t.show_jump);
        assert!(t.scroll.following);
        assert!(t.scroll.hold_top.is_none());
        assert!(t.scroll.settling);

        // A report from the old reading position is overridden once, never
        // shown as a user scroll and never reopening the button on its own.
        assert_eq!(t.scrolled(1400.0, 2000.0), ScrollOutcome::Restore(0.0));
        assert!(!t.show_jump);
        assert!(t.scroll.following);
        assert!(!t.scroll.settling, "one stale correction only");

        assert_eq!(t.scrolled(2000.0, 2000.0), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert!(!t.show_jump);
        assert!(t.scroll.following);
    }

    #[test]
    fn scrolling_up_shows_jump_and_near_bottom_hides_it() {
        let mut t = reading(rows(1..=4), 500.0, 2000.0);
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        assert_eq!(t.scrolled(1450.0, 2000.0), ScrollOutcome::None); // gap 550
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        assert_eq!(t.scrolled(1881.0, 2000.0), ScrollOutcome::None); // gap 119
        assert!(!t.show_jump);
        assert!(t.scroll.following);

        assert_eq!(t.scrolled(1879.0, 2000.0), ScrollOutcome::None); // gap 121
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        assert_eq!(t.scrolled(1920.0, 2000.0), ScrollOutcome::None); // gap 80
        assert!(!t.show_jump);
        assert!(t.scroll.following);
    }

    #[test]
    fn nearing_the_top_asks_for_an_earlier_page_only_when_there_is_more() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(100..=159)), ScrollEffect::Latest);
        assert_eq!(t.scrolled(5000.0, 5000.0), ScrollOutcome::None); // settle at bottom
        assert_eq!(t.scrolled(150.0, 5000.0), ScrollOutcome::Paginate); // top 150, gap 4850
        assert_eq!(t.limit, PAGE * 2);
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        // Not near the top yet: no request.
        let mut t = reading(rows(100..=159), 4700.0, 5000.0); // top 300
        assert_eq!(t.scrolled(300.0, 5000.0), ScrollOutcome::None);
        assert_eq!(t.limit, PAGE);

        // Whole history already loaded: no request even at the very top.
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(1..=20)), ScrollEffect::Latest);
        assert_eq!(t.scrolled(5000.0, 5000.0), ScrollOutcome::None); // settle at bottom
        assert_eq!(t.scrolled(0.0, 5000.0), ScrollOutcome::None);
        assert_eq!(t.limit, PAGE);
        assert!(t.show_jump);

        // At the bottom of a short thread the top coordinate is also < 200;
        // that must never be mistaken for reaching the top.
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(1..=PAGE as i64)), ScrollEffect::Latest);
        assert_eq!(t.scrolled(100.0, 100.0), ScrollOutcome::None); // gap 0, settles
        assert_eq!(t.scrolled(10.0, 100.0), ScrollOutcome::None); // gap 90, still near bottom
        assert_eq!(t.limit, PAGE);
        assert!(!t.show_jump);
    }

    #[test]
    fn loading_an_earlier_page_keeps_the_reader_in_place() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(100..=159)), ScrollEffect::Latest);
        assert_eq!(t.scrolled(5000.0, 5000.0), ScrollOutcome::None);
        assert_eq!(t.scrolled(150.0, 5000.0), ScrollOutcome::Paginate);
        assert_eq!(t.limit, PAGE * 2);
        assert_eq!(t.gap(), 4850.0);

        // 60 older messages add 2500px above the window that was on screen.
        let mut older = rows(40..=99);
        older.extend(rows(100..=159));
        assert_eq!(t.absorb(older), ScrollEffect::Offset(4850.0));
        assert_eq!(t.limit, PAGE * 2);
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        // With offset 4850 under anchor_bottom, overflow 7500 puts the
        // physical top at 2650: the same visible messages, 2500px further in.
        assert_eq!(t.scrolled(2650.0, 7500.0), ScrollOutcome::None);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (2650.0, 7500.0));
        assert_eq!(t.gap(), 4850.0);
        assert!(t.show_jump);
        assert!(!t.scroll.following);
    }

    #[test]
    fn arrival_while_reading_holds_the_top_edge_and_restores_it() {
        let mut t = reading(rows(1..=4), 1000.0, 2000.0); // top 1000
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        let mut with_new = rows(1..=4);
        with_new.push(row(5, "new"));
        assert_eq!(t.absorb(with_new), ScrollEffect::HoldTop);
        assert_eq!(t.scroll.hold_top, Some(1000.0));
        assert_eq!(t.limit, PAGE, "window stays intact, so no pagination");
        assert!(!t.scroll.following);
        assert!(t.show_jump);

        // The new message is 70px tall: an anchor-bottom viewport with its
        // offset untouched now reports top 1070, overflow 2070. The reader
        // must stay at 1000, which is absolute offset 2070 - 1000 = 1070.
        assert_eq!(t.scrolled(1070.0, 2070.0), ScrollOutcome::Restore(1070.0));
        assert_eq!(t.scroll.hold_top, None);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (1000.0, 2070.0));
        assert!(!t.scroll.following);
        assert!(t.show_jump);

        // Confirmation after scroll_to(1070).
        assert_eq!(t.scrolled(1000.0, 2070.0), ScrollOutcome::None);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (1000.0, 2070.0));
        assert_eq!(t.gap(), 1070.0);
        assert!(!t.scroll.following);
        assert!(t.show_jump);
    }

    #[test]
    fn arrival_near_bottom_snaps_to_newest_and_keeps_following() {
        let mut t = reading(rows(1..=4), 80.0, 2000.0);
        assert!(!t.show_jump);
        assert!(t.scroll.following);

        let mut with_new = rows(1..=4);
        with_new.push(row(5, "new"));
        assert_eq!(t.absorb(with_new), ScrollEffect::Latest);
        assert_eq!(t.scroll.hold_top, None);
        assert!(t.scroll.following);
        assert!(t.scroll.settling);
        assert!(!t.show_jump);

        // Pinned at offset 0, the grown content reports its new bottom.
        assert_eq!(t.scrolled(2080.0, 2080.0), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert!(t.scroll.following);
        assert!(!t.show_jump);
    }

    #[test]
    fn same_window_updates_keep_a_reader_but_follow_a_follower() {
        let mut t = reading(rows(1..=4), 600.0, 2000.0);
        let mut edited = rows(1..=4);
        edited[1].text = "edited".into();
        assert_eq!(t.absorb(edited), ScrollEffect::None);
        assert_eq!(t.scroll.from_top, 1400.0);
        assert_eq!(t.scroll.hold_top, None);
        assert!(t.show_jump);
        assert!(!t.scroll.following);

        let mut t = reading(rows(1..=4), 0.0, 2000.0);
        let mut edited = rows(1..=4);
        edited[1].text = "edited".into();
        assert_eq!(t.absorb(edited), ScrollEffect::Latest);
        assert!(!t.show_jump);
        assert!(t.scroll.following);
    }

    #[test]
    fn slid_or_replaced_windows_keep_distance_from_bottom_when_reading() {
        let mut t = reading(rows(10..=13), 600.0, 2000.0);
        let slid = rows(11..=14);
        assert_eq!(t.absorb(slid.clone()), ScrollEffect::Offset(600.0));
        assert_eq!(t.absorb(rows(50..=53)), ScrollEffect::Offset(600.0));
        assert!(!t.scroll.following);
        assert!(t.show_jump);

        let mut t = reading(rows(10..=13), 50.0, 2000.0);
        assert_eq!(t.absorb(slid), ScrollEffect::Latest);
        assert!(t.scroll.following);
        assert!(!t.show_jump);
    }

    #[test]
    fn earlier_page_with_a_new_arrival_keeps_the_reading_offset() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(100..=159)), ScrollEffect::Latest);
        assert_eq!(t.scrolled(5000.0, 5000.0), ScrollOutcome::None);
        assert_eq!(t.scrolled(150.0, 5000.0), ScrollOutcome::Paginate);

        let mut next = rows(40..=99);
        next.extend(rows(100..=159));
        next.push(row(160, "new"));
        assert_eq!(t.absorb(next), ScrollEffect::Offset(4850.0));
        assert_eq!(t.limit, PAGE * 2);
        assert!(t.show_jump);
    }

    #[test]
    fn classifies_how_the_message_window_changed() {
        let base = rows(10..=13);
        assert_eq!(classify(&[], &[]), Change::Unchanged);
        assert_eq!(classify(&[], &base), Change::Fresh);
        assert_eq!(classify(&base, &[]), Change::Replaced);
        assert_eq!(classify(&base, &base), Change::Unchanged);

        let mut older = rows(8..=9);
        older.extend(base.clone());
        assert_eq!(classify(&base, &older), Change::Prepended);

        let mut newer = base.clone();
        newer.push(row(14, "new"));
        assert_eq!(classify(&base, &newer), Change::Appended);

        let mut both = rows(8..=9);
        both.extend(base.clone());
        both.push(row(14, "new"));
        assert_eq!(classify(&base, &both), Change::Both);

        let mut slid = base[1..].to_vec();
        slid.push(row(14, "new"));
        assert_eq!(classify(&base, &slid), Change::Slid);

        let mut edited = base.clone();
        edited[2].text = "changed".into();
        assert_eq!(classify(&base, &edited), Change::Updated);
    }

    #[test]
    fn reading_window_widens_only_when_arrivals_push_old_messages_out() {
        let old = rows(100..=159); // full PAGE-sized window
        let slid = rows(101..=160); // one arrival pushed 100 out
        assert_eq!(widen(&old, &slid, PAGE), Some(1));
        let two = rows(102..=161); // two arrivals pushed 100 and 101 out
        assert_eq!(widen(&old, &two, PAGE), Some(2));

        // Nothing new after the window: no need to fetch more.
        assert_eq!(widen(&old, &old, PAGE), None);
        // Store had fewer than `limit` messages: everything is already there.
        let short_old = rows(1..=4);
        let mut short_new = rows(1..=4);
        short_new.push(row(5, "new"));
        assert_eq!(widen(&short_old, &short_new, PAGE), None);
        // Oldest is still there, so the window did not slide.
        let mut kept = rows(100..=158);
        kept.push(row(160, "new"));
        assert_eq!(widen(&rows(100..=158), &kept, 59), None);
    }

    #[test]
    fn odd_viewport_reports_do_not_break_state() {
        let mut t = Thread::new("chat".into());
        assert_eq!(t.absorb(rows(1..=2)), ScrollEffect::Latest);
        assert_eq!(t.scrolled(f32::NAN, 500.0), ScrollOutcome::None);
        assert_eq!(t.scrolled(0.0, f32::INFINITY), ScrollOutcome::None);
        assert!(t.scroll.settling);

        // Content shorter than the viewport can report a negative overflow;
        // everything is visible, so the thread is at the newest message.
        assert_eq!(t.scrolled(-40.0, -40.0), ScrollOutcome::None);
        assert!(!t.scroll.settling);
        assert_eq!((t.scroll.from_top, t.scroll.overflow), (0.0, 0.0));
        assert!(t.scroll.following);
        assert!(!t.show_jump);
    }

    // --- synthetic avatar/sidebar tests -------------------------------------

    fn avatar_store(count: usize) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("dak.db")).unwrap();
        let chats: Vec<crate::protocol::Chat> = (0..count).map(|i| crate::protocol::Chat { blocked: None, disappearing: None,
            id: format!("{}@s.whatsapp.net", 1000 + i),
            name: Some(format!("Person {i}")),
            ts: Some(1000 + i as i64),
            unread: None,
            pinned: None,
            muted_until: None,
            archived: None,
        }).collect();
        store.apply(1, &crate::protocol::Event::Chats { chats }, 0).unwrap();
        (dir, store)
    }

    /// An app with synthetic chats, still `Connecting` so no lookup has gone
    /// out yet. Tests choose the viewport, then send `Link::Open` to start work.
    fn avatar_app_idle(count: usize) -> (tempfile::TempDir, App, tokio::sync::mpsc::UnboundedReceiver<Command>) {
        let (dir, store) = avatar_store(count);
        let (commands, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(store, commands);
        (dir, app, rx)
    }

    fn open(app: &mut App) -> Task<Message> {
        app.update(Message::Engine(Update::Link { state: Link::Open, qr: None }))
    }

    #[test]
    fn ctrl_backspace_deletes_word_to_cursor() {
        let (_d, mut app, _) = avatar_app_idle(0);
        app.draft = text_editor::Content::with_text("hello world");
        app.draft
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let _ = app.update(Message::Key(Shortcut::DeleteWord));
        assert_eq!(app.draft.text(), "hello ");
        app.draft.perform(text_editor::Action::SelectAll);
        let _ = app.update(Message::Key(Shortcut::DeleteWord));
        assert_eq!(app.draft.text(), "hello ");
        // The editor widget processes the key before this handler, so it has
        // already deleted one character. The handler deletes the rest.
        app.draft = text_editor::Content::with_text("hello world");
        app.draft
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let _ = app.update(Message::Edit(text_editor::Action::Edit(text_editor::Edit::Backspace)));
        let _ = app.update(Message::Key(Shortcut::DeleteWord));
        assert_eq!(app.draft.text(), "hello ");
        // A selection deleted by the widget leaves the cursor after a space.
        // The handler must not delete the word before that space too.
        app.draft = text_editor::Content::with_text("one two three");
        app.draft
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        app.draft.perform(text_editor::Action::Select(text_editor::Motion::WordLeft));
        let _ = app.update(Message::Edit(text_editor::Action::Edit(text_editor::Edit::Backspace)));
        let _ = app.update(Message::Key(Shortcut::DeleteWord));
        assert_eq!(app.draft.text(), "one two ");
    }

    #[test]
    fn edit_submits_original_key_and_restores_the_unrelated_draft() {
        let (_d, mut app, mut rx) = avatar_app_idle(1);
        app.linked = true;
        app.link = Link::Open;
        let mut t = Thread::new("1000@s.whatsapp.net".into());
        let mut m = row(42, "before");
        m.from_me = true;
        m.status = 3;
        t.messages.push(m);
        app.thread = Some(t);
        app.draft = text_editor::Content::with_text("draft");
        let _ = app.update(Message::Amend("m42".into()));
        assert_eq!(app.draft.text().trim(), "before");
        app.draft = text_editor::Content::with_text("after");
        let _ = app.update(Message::Submit);
        assert_eq!(app.draft.text().trim(), "draft");
        assert_eq!(app.message("m42").unwrap().text, "before");
        assert!(matches!(rx.try_recv(), Ok(Command::EditText {id,text,..}) if id=="m42" && text=="after"));
    }

    #[test]
    fn group_completion_selects_by_id_and_plain_paste_does_not_ping() {
        let (_d, mut app, _) = avatar_app_idle(0);
        let group = "99@g.us";
        let id = "111@s.whatsapp.net";
        app.store.apply(2, &crate::protocol::Event::Members {chat:group.into(), people:vec![id.into(),"112@s.whatsapp.net".into()]}, 0).unwrap();
        app.thread = Some(Thread::new(group.into()));
        app.draft = text_editor::Content::with_text("hello @11");
        app.update_mentions();
        assert_eq!(app.composer.suggestions.len(), 2);
        assert!(app.composer.targets("@111").is_empty());
        let _ = app.choose_mention(id.into());
        assert_eq!(app.composer.targets(&app.draft.text()), [id]);
        assert!(app.composer.targets("@1117").is_empty());
    }

    fn photo_asks(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(command) = rx.try_recv() {
            if let Command::ProfilePhoto { chat } = command {
                out.push(chat);
            }
        }
        out
    }

    fn swatch(value: u8) -> image::Handle {
        image::Handle::from_rgba(1, 1, vec![value, value, value, 255])
    }

    #[test]
    fn avatars_request_only_visible_rows_bounded_and_remember_misses() {
        let (_dir, mut app, mut rx) = avatar_app_idle(30);
        let _ = open(&mut app);
        let targets = app.avatar_targets();
        let visible = app.visible_rows();
        assert!(!visible.is_empty() && visible.len() <= 9, "{visible:?}");
        assert!(visible.len() < 30);
        assert_eq!(targets.len(), visible.len(), "no header, no off-screen chats");
        let sent = photo_asks(&mut rx);
        assert_eq!(sent.len(), AVATAR_REQUESTS, "bounded by in-flight cap");
        assert_eq!(sent, targets[..AVATAR_REQUESTS].to_vec(), "viewport rows in order");

        // Re-rendering/scroll events while a row is in flight do not ask again.
        let _ = app.update(Message::ListScrolled(0.0));
        let _ = app.update(Message::Resized(1180.0, 760.0));
        assert!(photo_asks(&mut rx).is_empty(), "no duplicate in-flight requests");

        // A null answer is remembered as a miss; its slot goes to the next
        // visible row, never back to the missed chat.
        let _ = app.update(Message::Engine(Update::ProfilePhoto { chat: targets[0].clone(), path: None }));
        assert_eq!(photo_asks(&mut rx), vec![targets[AVATAR_REQUESTS].clone()]);
        assert!(app.avatars.missing.contains(&targets[0]));
        for _ in 0..3 {
            let _ = app.update(Message::ListScrolled(0.0));
        }
        assert!(photo_asks(&mut rx).is_empty());
        assert_eq!(app.avatars.inflight.len(), AVATAR_REQUESTS);
    }

    #[test]
    fn avatar_requests_follow_the_viewport_after_scrolling() {
        let (_dir, mut app, mut rx) = avatar_app_idle(40);
        app.size = (1180.0, 156.0 + ROW * 3.0); // exactly three rows visible
        let _ = app.update(Message::ListScrolled(0.0));
        assert!(photo_asks(&mut rx).is_empty(), "nothing is asked while offline/connecting");
        let _ = app.update(Message::ListScrolled(ROW * 30.0));
        let _ = open(&mut app);
        let targets = app.avatar_targets();
        assert_eq!(app.visible_rows().len(), 3);
        assert_eq!(photo_asks(&mut rx), targets);
        assert_ne!(targets[0], app.chats.last().unwrap().id, "not the top of the list");
    }

    #[test]
    fn avatars_prioritise_viewport_rows_over_a_queued_header() {
        let (_dir, mut app, mut rx) = avatar_app_idle(20);
        let _ = open(&mut app);
        let _ = photo_asks(&mut rx);
        app.avatars.inflight.clear(); // isolate the priority decision below
        app.size = (1180.0, 156.0 + ROW * 2.0);
        let header = app.chats[10].id.clone(); // not in the top two visible rows
        let _ = app.update(Message::Open(header.clone()));
        let targets = app.avatar_targets();
        assert_eq!(targets.len(), 3, "two visible rows + active header");
        assert_eq!(targets.last(), Some(&header));
        assert!(targets[..2].iter().all(|id| id != &header));
        let sent = photo_asks(&mut rx);
        assert_eq!(sent, targets, "visible rows precede the header request");
    }

    #[test]
    fn avatar_decodes_are_bounded_cached_and_skip_bad_paths() {
        let (_dir, mut app, mut rx) = avatar_app_idle(4);
        app.size = (1180.0, 156.0 + ROW * 4.0);
        let _ = open(&mut app);
        let chats: Vec<String> = app.chats.iter().map(|c| c.id.clone()).collect();
        let asked = photo_asks(&mut rx);
        assert_eq!(asked, chats, "store order is newest first");
        let paths: Vec<String> = (0..4).map(|i| format!("synthetic-avatar-{i}.jpg")).collect();
        for (chat, path) in chats.iter().zip(&paths) {
            let _ = app.update(Message::Engine(Update::ProfilePhoto { chat: chat.clone(), path: Some(path.clone()) }));
        }
        assert_eq!(app.avatars.decoding.len(), AVATAR_DECODES, "only two decodes run at once");
        assert!(app.avatars.decoding.contains(&paths[0]) && app.avatars.decoding.contains(&paths[1]));
        assert!(!app.avatars.decoding.contains(&paths[2]));
        assert!(photo_asks(&mut rx).is_empty(), "known paths need no second bridge lookup");

        let epoch = app.avatars.epoch;
        let first = swatch(10);
        let _ = app.update(Message::AvatarDecoded { epoch, path: paths[0].clone(), handle: Some(first.clone()) });
        assert_eq!(app.avatar(&chats[0]), Some(&first));
        assert!(!app.avatars.decoding.contains(&paths[0]));
        assert!(app.avatars.decoding.contains(&paths[2]), "next decode starts when a slot frees");
        assert!(!app.avatars.decoding.contains(&paths[3]));
        let _ = app.update(Message::AvatarDecoded { epoch, path: paths[1].clone(), handle: Some(swatch(20)) });
        assert!(app.avatars.decoding.contains(&paths[3]));
        let _ = app.update(Message::AvatarDecoded { epoch, path: paths[2].clone(), handle: Some(swatch(30)) });
        let _ = app.update(Message::AvatarDecoded { epoch, path: paths[3].clone(), handle: None });
        assert!(app.avatars.bad.contains(&paths[3]));
        assert!(app.avatar(&chats[3]).is_none(), "bad file falls back to initials");
        assert!(app.avatars.decoding.is_empty());
        let _ = app.update(Message::Resized(1180.0, frame::BAR_H + 156.0 + ROW * 4.0));
        assert!(app.avatars.decoding.is_empty(), "a bad path is not decoded again");

        // A completion from before a reset is ignored.
        let _ = app.update(Message::AvatarDecoded { epoch: epoch.wrapping_sub(1), path: "stale.jpg".into(), handle: Some(swatch(99)) });
        assert_eq!(app.avatars.handles.len(), 3);
    }

    #[test]
    fn avatar_cache_is_bounded_lru() {
        let mut avatars = Avatars::default();
        for i in 0..(AVATAR_CACHE + 7) {
            avatars.cache(format!("p{i}"), swatch(i as u8));
        }
        assert_eq!(avatars.handles.len(), AVATAR_CACHE);
        assert!(!avatars.handles.contains_key("p0"));
        assert!(avatars.handles.contains_key(&format!("p{}", AVATAR_CACHE + 6)));
        avatars.touch(&format!("p{}", AVATAR_CACHE + 6));
        avatars.cache("new".into(), swatch(1));
        assert_eq!(avatars.handles.len(), AVATAR_CACHE);
        assert!(avatars.handles.contains_key(&format!("p{}", AVATAR_CACHE + 6)), "recently touched stays");
    }

    #[test]
    fn avatar_lookup_failures_retry_on_reconnect_but_misses_do_not() {
        let (_dir, mut app, mut rx) = avatar_app_idle(1);
        app.size = (1180.0, 156.0 + ROW);
        let chat = app.chats[0].id.clone();
        let _ = open(&mut app);
        assert_eq!(photo_asks(&mut rx), vec![chat.clone()]);
        let _ = app.update(Message::Engine(Update::ProfilePhotoFailed { chat: chat.clone() }));
        assert!(app.avatars.failed.contains(&chat) && app.avatars.inflight.is_empty());
        assert!(photo_asks(&mut rx).is_empty(), "a failure while open does not loop");
        let _ = open(&mut app);
        assert_eq!(photo_asks(&mut rx), vec![chat.clone()], "reconnect retries transient failures");
        let _ = app.update(Message::Engine(Update::ProfilePhoto { chat: chat.clone(), path: None }));
        assert!(app.avatars.missing.contains(&chat));
        let _ = open(&mut app);
        assert!(photo_asks(&mut rx).is_empty(), "a confirmed miss is not asked again after reconnect");

        // A bridge drop without a per-request failure message still clears the
        // in-flight slot and retries once the link opens again.
        let (_dir2, mut app2, mut rx2) = avatar_app_idle(1);
        app2.size = (1180.0, 156.0 + ROW);
        let chat2 = app2.chats[0].id.clone();
        let _ = open(&mut app2);
        assert_eq!(photo_asks(&mut rx2), vec![chat2.clone()]);
        let _ = app2.update(Message::Engine(Update::Link { state: Link::Offline, qr: None }));
        assert!(app2.avatars.inflight.is_empty() && app2.avatars.failed.contains(&chat2));
        assert!(photo_asks(&mut rx2).is_empty());
        let _ = open(&mut app2);
        assert_eq!(photo_asks(&mut rx2), vec![chat2]);
    }

    #[test]
    fn logout_clears_avatars_and_ignores_late_answers() {
        let (_dir, mut app, mut rx) = avatar_app_idle(2);
        app.size = (1180.0, 156.0 + ROW * 2.0);
        let _ = open(&mut app);
        let chats: Vec<String> = app.chats.iter().map(|c| c.id.clone()).collect();
        assert_eq!(photo_asks(&mut rx), chats);
        let epoch = app.avatars.epoch;
        let _ = app.update(Message::Engine(Update::ProfilePhoto { chat: chats[0].clone(), path: Some("a.jpg".into()) }));
        let _ = app.update(Message::AvatarDecoded { epoch, path: "a.jpg".into(), handle: Some(swatch(7)) });
        assert!(app.avatar(&chats[0]).is_some());

        let _ = app.update(Message::Engine(Update::Wiped));
        assert!(app.avatars.handles.is_empty() && app.avatars.known.is_empty() && app.avatars.inflight.is_empty());
        assert!(app.avatar(&chats[0]).is_none());
        assert!(app.avatars.epoch > epoch);
        // Late reply for the old session (even for a still-pending chat) is ignored.
        let _ = app.update(Message::Engine(Update::ProfilePhoto { chat: chats[1].clone(), path: Some("old.jpg".into()) }));
        let _ = app.update(Message::AvatarDecoded { epoch, path: "a.jpg".into(), handle: Some(swatch(8)) });
        assert!(app.avatars.known.is_empty() && app.avatars.handles.is_empty());
        assert!(photo_asks(&mut rx).is_empty());

        // Unlink/re-pair also clears without needing Wiped.
        let _ = open(&mut app);
        let _ = photo_asks(&mut rx);
        let _ = app.update(Message::Engine(Update::Link { state: Link::Unlinked, qr: None }));
        assert!(app.avatars.known.is_empty() && app.avatars.inflight.is_empty());
        let _ = app.update(Message::Engine(Update::Link { state: Link::Pairing, qr: None }));
        assert!(app.avatars.handles.is_empty());
    }

    #[test]
    fn avatar_alias_moves_known_photo_miss_and_inflight_lookup() {
        let (_dir, mut app, mut rx) = avatar_app_idle(1);
        app.size = (1180.0, 156.0 + ROW);
        let lid = app.chats[0].id.clone();
        let pn = "2000@s.whatsapp.net".to_owned();
        let _ = open(&mut app);
        assert_eq!(photo_asks(&mut rx), vec![lid.clone()]);

        // Merge arrives while the lookup for the LID is still in flight.
        app.store.apply(2, &crate::protocol::Event::Merge { from: lid.clone(), to: pn.clone() }, 0).unwrap();
        let _ = app.update(Message::Engine(Update::Changed {
            chats: true,
            in_chats: vec![pn.clone()],
            merged: vec![(lid.clone(), pn.clone())],
        }));
        assert!(photo_asks(&mut rx).is_empty(), "the aliased chat is not looked up twice");
        assert!(app.avatars.inflight.contains(&pn) && !app.avatars.inflight.contains(&lid));
        // Engine answers with the retargeted canonical id.
        let _ = app.update(Message::Engine(Update::ProfilePhoto { chat: pn.clone(), path: Some("canonical.jpg".into()) }));
        assert!(app.avatars.known.contains_key(&pn) && !app.avatars.known.contains_key(&lid));
        assert_eq!(app.avatars.decoding.len(), 1);
        let epoch = app.avatars.epoch;
        let decoded = swatch(42);
        let _ = app.update(Message::AvatarDecoded { epoch, path: "canonical.jpg".into(), handle: Some(decoded.clone()) });
        assert_eq!(app.avatar(&pn), Some(&decoded));

        // A confirmed miss also follows the alias and prevents a new lookup.
        let (_dir2, mut app2, mut rx2) = avatar_app_idle(1);
        app2.size = (1180.0, 156.0 + ROW);
        let lid2 = app2.chats[0].id.clone();
        let pn2 = "3000@s.whatsapp.net".to_owned();
        let _ = open(&mut app2);
        let _ = photo_asks(&mut rx2);
        let _ = app2.update(Message::Engine(Update::ProfilePhoto { chat: lid2.clone(), path: None }));
        app2.store.apply(2, &crate::protocol::Event::Merge { from: lid2.clone(), to: pn2.clone() }, 0).unwrap();
        let _ = app2.update(Message::Engine(Update::Changed {
            chats: true,
            in_chats: vec![pn2.clone()],
            merged: vec![(lid2.clone(), pn2.clone())],
        }));
        assert!(app2.avatars.missing.contains(&pn2) && !app2.avatars.missing.contains(&lid2));
        assert!(photo_asks(&mut rx2).is_empty(), "aliased miss is not re-requested");
    }

    #[test]
    fn avatars_stop_when_the_list_or_header_is_not_visible() {
        let (_dir, mut app, mut rx) = avatar_app_idle(10);
        app.size = (1180.0, 156.0 + ROW);
        let _ = open(&mut app);
        let first = photo_asks(&mut rx);
        assert_eq!(first.len(), 1);

        // Settings hides both the list and the thread.
        let _ = app.update(Message::Go(Screen::You(Page::Home)));
        assert!(app.avatar_targets().is_empty());
        let _ = app.update(Message::Resized(1180.0, frame::BAR_H + 156.0 + ROW));
        assert!(photo_asks(&mut rx).is_empty());
        let _ = app.update(Message::Go(Screen::Chats));

        // Narrow layout: with a thread open the list is hidden, header remains.
        let header = app.chats[3].id.clone();
        let _ = app.update(Message::Open(header.clone()));
        let _ = app.update(Message::Resized(500.0, 700.0));
        assert!(app.visible_rows().is_empty());
        assert_eq!(app.avatar_targets(), vec![header.clone()]);
    }

    #[test]
    fn synthetic_scroll_gate_drops_only_redundant_reports() {
        use view::GatePolicy;
        let list = GatePolicy::List { row: 5 };
        assert!(!list.allows(&Message::ListScrolled(ROW * 5.0)));
        assert!(!list.allows(&Message::ListScrolled(ROW * 5.0 + ROW - 0.1)), "inside the same row");
        assert!(list.allows(&Message::ListScrolled(ROW * 6.0)), "next row down");
        assert!(list.allows(&Message::ListScrolled(ROW * 5.0 - 0.1)), "previous row up");
        assert!(!list.allows(&Message::ListScrolled(f32::NAN)));
        assert!(list.allows(&Message::Open("chat".into())), "non-scroll messages always pass");

        let thread = GatePolicy::Thread { settling: false, hold_top: false, known: true, near: true, full: true };
        assert!(!thread.allows(&Message::ThreadScrolled { from_top: 1920.0, overflow: 2000.0 }), "gap 80 stays near");
        assert!(thread.allows(&Message::ThreadScrolled { from_top: 1879.0, overflow: 2000.0 }), "gap 121 shows jump");
        assert!(thread.allows(&Message::ThreadScrolled { from_top: 0.0, overflow: 5000.0 }), "far reading can paginate");
        let far_no_more = GatePolicy::Thread { settling: false, hold_top: false, known: true, near: false, full: false };
        assert!(!far_no_more.allows(&Message::ThreadScrolled { from_top: 0.0, overflow: 5000.0 }), "no pagination when the page is not full");
        assert!(!far_no_more.allows(&Message::ThreadScrolled { from_top: 1500.0, overflow: 5000.0 }), "far scroll within one zone");
        let settling = GatePolicy::Thread { settling: true, hold_top: false, known: true, near: true, full: true };
        assert!(settling.allows(&Message::ThreadScrolled { from_top: 1900.0, overflow: 2000.0 }));
        let holding = GatePolicy::Thread { settling: false, hold_top: true, known: true, near: false, full: true };
        assert!(holding.allows(&Message::ThreadScrolled { from_top: 1500.0, overflow: 5000.0 }));
        let unknown = GatePolicy::Thread { settling: false, hold_top: false, known: false, near: false, full: true };
        assert!(unknown.allows(&Message::ThreadScrolled { from_top: 1500.0, overflow: 5000.0 }));
    }

    #[test]
    fn gated_scroll_sync_keeps_exact_old_message_anchor() {
        let mut t = reading(rows(1..=4), 1000.0, 2000.0);
        // Reports were dropped while the reader moved within the far zone;
        // the meter still holds the true top edge (600) for the next arrival.
        t.sync_viewport(600.0, 2000.0);
        assert_eq!(t.gap(), 1400.0);
        assert!(t.show_jump && !t.scroll.following);
        let mut with_new = rows(1..=4);
        with_new.push(row(5, "new"));
        assert_eq!(t.absorb(with_new), ScrollEffect::HoldTop);
        assert_eq!(t.scroll.hold_top, Some(600.0), "restores the real top edge, not a stale one");

        // Near-bottom state also follows the exact latest coordinates.
        t.sync_viewport(1920.0, 2000.0);
        assert!(t.scroll.following && !t.show_jump);
        let meter = ScrollMeter::default();
        assert!(meter.latest().is_none());
        meter.set(10.0, 20.0);
        assert_eq!(meter.latest(), Some((10.0, 20.0)));
        meter.reset();
        assert!(meter.latest().is_none());
    }

    #[test]
    fn gated_arrival_uses_latest_meter_coordinates_for_anchoring() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("dak.db")).unwrap();
        let chat = "1@s.whatsapp.net".to_owned();
        let messages = |range: std::ops::RangeInclusive<i64>| -> Vec<crate::protocol::Message> {
            range.map(|n| crate::protocol::Message { forwarded: None, album: None, thumb: None, link: None, mentions: None,
                id: format!("m{n}"), chat: chat.clone(), sender: None, sender_name: None, from_me: false, ts: n, kind: "text".into(), text: format!("t{n}"), status: 3, quote: None, media: None,
            }).collect()
        };
        store.apply(1, &crate::protocol::Event::Messages { messages: messages(1..=4), origin: crate::protocol::Origin::History }, 0).unwrap();
        let (commands, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(store, commands);
        let _ = app.update(Message::Open(chat.clone()));
        // First report is the stale-position correction, then settle far from bottom.
        let _ = app.update(Message::ThreadScrolled { from_top: 500.0, overflow: 2000.0 });
        let _ = app.update(Message::ThreadScrolled { from_top: 1900.0, overflow: 2000.0 });
        let _ = app.update(Message::ThreadScrolled { from_top: 500.0, overflow: 2000.0 });
        assert!(app.thread.as_ref().unwrap().show_jump && !app.thread.as_ref().unwrap().scroll.following);
        assert_eq!(app.thread.as_ref().unwrap().scroll.from_top, 500.0);

        // Scroll reports from a reading position now move 200 px down within
        // the same far zone; the gate would drop them, but the meter has them.
        app.thread_scroll.set(700.0, 2000.0);
        app.store.apply(2, &crate::protocol::Event::Messages { messages: messages(5..=5), origin: crate::protocol::Origin::Live }, 0).unwrap();
        let _ = app.update(Message::Engine(Update::Changed { chats: false, in_chats: vec![chat], merged: vec![] }));
        let t = app.thread.as_ref().unwrap();
        assert_eq!(t.messages.len(), 5);
        assert_eq!(t.scroll.hold_top, Some(700.0), "anchors at the true top edge, not the stale 500");
        assert!(t.show_jump && !t.scroll.following);
    }

    #[test]
    fn menus_open_with_a_corner_at_the_pointer() {
        let (_dir, store) = avatar_store(20);
        let (commands, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(store, commands);
        app.pointer.set(Point::new(240.0, 300.0));
        let _ = app.update(Message::ChatMenu(3));
        assert!(matches!(app.menu, Some(Menu::Chat { .. })));
        assert_eq!(app.menu_at, Point::new(240.0, 300.0 - frame::BAR_H));
        let put = |x, y| view::at_pointer(Point::new(x, y), 200.0, 300.0, (1000.0, 700.0));
        assert_eq!(put(240.0, 100.0), (240.0, 100.0, (0.0, 0.0)), "top left at the pointer");
        assert_eq!(put(950.0, 100.0), (750.0, 100.0, (1.0, 0.0)), "too far right: top right instead");
        assert_eq!(put(240.0, 650.0), (240.0, 350.0, (0.0, 1.0)), "too far down: bottom left instead");
    }

    #[test]
    fn avatar_decode_makes_a_square_circular_thumbnail_with_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        // 80x40 synthetic image: blue left tenth, orange elsewhere. The centre
        // square crop drops the blue strip entirely.
        let mut source = ::image::RgbaImage::from_pixel(80, 40, ::image::Rgba([200, 100, 50, 255]));
        for y in 0..40 {
            for x in 0..10 {
                source.put_pixel(x, y, ::image::Rgba([0, 0, 255, 255]));
            }
        }
        ::image::DynamicImage::ImageRgba8(source).save(&path).unwrap();
        let handle = decode_avatar(&path).expect("synthetic png decodes");
        let image::Handle::Rgba { width, height, pixels, .. } = handle else { panic!("expected RGBA handle") };
        assert_eq!((width, height), (AVATAR_PX, AVATAR_PX));
        assert_eq!(pixels.len(), (AVATAR_PX * AVATAR_PX * 4) as usize);
        let pixel = |x: u32, y: u32| {
            let at = ((y * AVATAR_PX + x) * 4) as usize;
            [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
        };
        assert_eq!(pixel(0, 0)[3], 0, "corner clipped");
        assert_eq!(pixel(AVATAR_PX - 1, AVATAR_PX - 1)[3], 0);
        assert_eq!(pixel(AVATAR_PX / 2, AVATAR_PX / 2), [200, 100, 50, 255]);
        let edge = pixel(0, AVATAR_PX / 2)[3];
        assert!(edge > 0 && edge < 255, "soft circular edge, got {edge}");
        assert!(decode_avatar(&dir.path().join("missing.png")).is_none());
        let junk = dir.path().join("junk.png");
        std::fs::write(&junk, b"not an image").unwrap();
        assert!(decode_avatar(&junk).is_none());
    }

    #[test]
    fn export_reads_the_store_and_writes_a_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("dak.db");
        let mut store = Store::open(&db).unwrap();
        let chat = "919800000001@s.whatsapp.net";
        let peer = "919800000002@s.whatsapp.net";
        store.apply(1, &crate::protocol::Event::Contacts {
            contacts: vec![crate::protocol::Contact { id: peer.into(), name: Some("Synthetic Peer".into()), notify: None }],
        }, 0).unwrap();
        store.apply(2, &crate::protocol::Event::Messages {
            origin: crate::protocol::Origin::Live,
            messages: vec![crate::protocol::Message {
                id: "m1".into(), chat: chat.into(), sender: Some(peer.into()), sender_name: None,
                from_me: false, ts: 1000, kind: "text".into(), text: "hello export".into(), status: 3,
                quote: None, media: None, forwarded: None, album: None, thumb: None, link: None, mentions: None,
            }],
        }, 0).unwrap();
        drop(store);
        let out = dir.path().join("chat.txt");
        export_chat(&db, chat, &out).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.contains("Synthetic Peer: hello export"), "{text}");
    }
}
