//! Supervises one bridge process per desktop account.

pub(super) mod access;
mod actions;
pub(super) mod migration;
mod calling;
mod chats;
mod contacts;
mod extended;
mod groups;
mod incoming;
pub(super) mod interactive;
mod privacy;
mod previews;
mod local;
mod media;
mod profile;
mod statuses;
mod utilities;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command as Process};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::time::{Instant, interval, timeout};

use super::{Command, Event, LinkStatus, Refusal, Unsent, Waker, baileys_mapping};
use crate::archive::Archive;
use crate::i18n::{Locale, gettext};
use crate::model::{Chat, ChatKind, Delivery, ReplyTarget};
use crate::paths::AccountDirs;

const PROTOCOL: u64 = 1;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);

fn request_timeout(method: &str) -> Duration {
    // A slow attachment should not tear down an otherwise healthy connection.
    // Heartbeats retain the shorter deadline even while a transfer is active.
    match method {
        "sendFile" | "download" | "postStatus" | "statusMedia" => Duration::from_secs(600),
        "seedRaw" => Duration::from_secs(15),
        _ => REQUEST_TIMEOUT,
    }
}
const STOP_TIMEOUT: Duration = Duration::from_secs(4);
const PAGE_SIZE: usize = 100;
/// Delay after the last history activity before syncing ends without an
/// explicit completion. A fresh link to an account with no chats receives no
/// history chunks, so this is what clears the empty-state banner there.
const SYNC_QUIET: Duration = Duration::from_secs(20);
const STORE_KEY: &str = "baileys_store";
const SEQUENCE_KEY: &str = "baileys_sequence";
const ACCOUNT_KEY: &str = "baileys_account";

fn timestamp() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}

fn request_params(method: &str, mut params: Value) -> Value {
    // The RPC sequence resets on restart. Scope duplicate suppression to
    // the outgoing message ID instead, including media and sticker packs.
    // Only send RPCs whose bridge contract accepts `clientId` get it; legacy
    // methods with an `id` parameter (edit, react, votePoll, statusMedia, ...)
    // keep their old request shape.
    if matches!(
        method,
        "send"
            | "sendFile"
            | "sendContact"
            | "sendPoll"
            | "sendLocation"
            | "replyInteractive"
            | "postStatus"
    ) && params.get("clientId").is_none()
        && params.get("id").is_some_and(Value::is_string)
    {
        let id = params["id"].clone();
        params["clientId"] = id;
    }
    params
}

/// A send RPC is confirmed only by a positive timestamp with no error. The
/// same check handles a first reply and a durable replay after recovery.
fn confirmed_send_timestamp(value: &Value) -> Option<i64> {
    if value.get("error").is_some() {
        return None;
    }
    value
        .get("ok")?
        .get("ts")?
        .as_i64()
        .filter(|ts| *ts > 0)
}

/// Formats an RPC error for the desktop log using only the request method and
/// a sanitized reason; response payloads and request params stay out of it.
fn rpc_error_line(method: &str, value: &Value) -> Option<String> {
    let error = value.get("error").filter(|error| !error.is_null())?;
    let reason = error.as_str().unwrap_or("operation failed");
    let sanitized = crate::diagnostics::sanitize_bridge_error(reason);
    let detail = if sanitized.is_empty() {
        "operation failed"
    } else {
        sanitized.as_str()
    };
    Some(format!("bridge RPC {method} failed: {detail}"))
}

/// Records only the line's byte length and serde error category, never its
/// content, so malformed bridge output cannot leak payloads into logs.
fn malformed_json_line(line: &str, error: &serde_json::Error) -> String {
    format!(
        "malformed bridge JSON line (length {} bytes, category {:?})",
        line.len(),
        error.classify()
    )
}

struct Config {
    node: PathBuf,
    script: PathBuf,
    data: PathBuf,
}

impl Config {
    fn locate(data: PathBuf) -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        let here = exe.parent().unwrap_or(Path::new("."));
        // A macOS bundle keeps everything but its executable in Resources.
        #[cfg(target_os = "macos")]
        let resources = here.join("../Resources");
        #[cfg(target_os = "macos")]
        let here = if resources.join("bridge").is_dir() {
            resources.as_path()
        } else {
            here
        };
        let node = if cfg!(windows) { "node.exe" } else { "node" };
        let installed_node = here.join("runtime").join(node);
        let installed_script = here.join("bridge").join("bridge.mjs");
        let node = std::env::var_os("DAK_NODE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if installed_node.is_file() {
                    installed_node
                } else {
                    PathBuf::from(node)
                }
            });
        let script = std::env::var_os("DAK_BRIDGE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if installed_script.is_file() {
                    installed_script
                } else {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bridge/dist/bridge.mjs")
                }
            });
        Self { node, script, data }
    }
}

struct Bridge {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    writer: mpsc::UnboundedSender<String>,
    writer_task: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<()>,
    next: u64,
    pending: HashMap<u64, (Request, Instant)>,
    /// Request method by RPC id, kept beside `pending` so RPC error logs can
    /// name the operation without changing the request payload shape.
    methods: HashMap<u64, String>,
    account_ids: Vec<String>,
}

enum Request {
    StickerPacks(Box<local::stickers::Pending>),
    Privacy(Box<privacy::Pending>),
    Contacts(Box<contacts::Pending>),
    Extended(Box<extended::Pending>),
    Groups(Box<groups::Pending>),
    Statuses(Box<statuses::Pending>),
    Actions(Box<actions::Pending>),
    Calling(Box<calling::Pending>),
    Chats(Box<chats::Pending>),
    Interactive(Box<interactive::Pending>),
    Media(Box<media::Pending>),
    Profile(Box<profile::Pending>),
    MigrationSeed(Box<migration::SeedPending>),
    Hello,
    Connect,
    Ack,
    Pair(String),
    Send(Value, Option<ReplyTarget>),
    Logout { remove: bool },
    Quiet,
}

impl Request {
    fn keep_pending(&self, deadline: Instant, now: Instant) -> bool {
        // A stale typing/presence/receipt reply is disposable. Heartbeats
        // independently detect a hung bridge without interrupting active sends.
        deadline > now || !matches!(self, Self::Quiet)
    }
}

impl Bridge {
    // A delayed RPC from the old account must never mutate the next archive.
    fn forget_account_requests(&mut self) {
        self.account_ids.clear();
        self.pending.retain(|_, (request, _)| {
            matches!(
                request,
                Request::Hello | Request::Ack | Request::Connect | Request::Logout { .. }
            )
        });
        let pending = &self.pending;
        self.methods.retain(|id, _| pending.contains_key(id));
    }

    fn spawn(config: &Config) -> io::Result<Self> {
        let mut process = Process::new(&config.node);
        // Resolve bundled tools beside the desktop executable, independently
        // of the working directory used by Explorer or the login item.
        for (key, name) in [("FFMPEG_PATH", "ffmpeg"), ("FFPLAY_PATH", "ffplay")] {
            if (cfg!(windows) || std::env::var_os(key).is_none())
                && let Some(tool) = crate::animation::media_tool(name)
            {
                process.env(key, tool);
            }
        }
        process
            .arg("--no-warnings")
            // The bridge mostly waits, so a small heap matters more than speed.
            .args([
                "--optimize-for-size",
                "--max-semi-space-size=1",
                "--single-threaded-gc",
                "--v8-pool-size=1",
            ])
            .arg(&config.script)
            .arg(&config.data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Bridge diagnostics are already fixed/sanitized by bridge/src/log.ts.
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        process.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = process.spawn()?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let stderr_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log::warn!(target: "whats_rs::bridge", "bridge: {line}");
            }
        });
        // Reading must continue while a write is waiting for pipe capacity.
        let (writer, mut requests) = mpsc::unbounded_channel::<String>();
        let writer_task = tokio::spawn(async move {
            while let Some(line) = requests.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            lines: BufReader::new(stdout).lines(),
            writer,
            writer_task,
            stderr_task,
            next: 1,
            pending: HashMap::new(),
            methods: HashMap::new(),
            account_ids: Vec::new(),
        })
    }

    fn ask(&mut self, method: &str, params: Value, request: Request) {
        let params = request_params(method, params);
        let id = self.next;
        self.next += 1;
        self.pending
            .insert(id, (request, Instant::now() + request_timeout(method)));
        self.methods.insert(id, method.to_owned());
        let _ = self.writer.send(format!(
            "{}\n",
            json!({ "id": id, "method": method, "params": params })
        ));
    }

    async fn stop(mut self) {
        self.ask("shutdown", json!({}), Request::Quiet);
        drop(self.writer); // Close stdin after the writer flushes queued requests.
        let stopped = timeout(STOP_TIMEOUT, async {
            // Keep draining stdout while the child flushes and closes.
            tokio::select! {
                status = self.child.wait() => status.map(|_| ()),
                result = async {
                    while self.lines.next_line().await?.is_some() {}
                    Ok(())
                } => result,
            }?;
            self.child.wait().await.map(|_| ())
        })
        .await;
        if !matches!(stopped, Ok(Ok(()))) {
            let _ = self.child.kill().await;
        }
        self.writer_task.abort();
        self.stderr_task.abort();
        let _ = self.stderr_task.await;
    }
}

enum Action {
    Continue,
    Retry,
    Restart,
    Wait,
    Stop,
    Remove,
}

struct Ui {
    events: Sender<Event>,
    waker: Waker,
}

impl Ui {
    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok() {
            self.waker.wake();
        }
    }

    fn link(&self, state: LinkStatus) {
        self.emit(Event::Link(state));
    }

    fn unavailable(&self, locale: Locale) {
        self.emit(Event::Error(
            gettext(
                locale,
                "This action is not available in this version of whats-rs.",
            )
            .into_owned(),
        ));
    }
}

pub(super) async fn run(
    dirs: AccountDirs,
    mut locale: Locale,
    events: Sender<Event>,
    mut commands: UnboundedReceiver<Command>,
    waker: Waker,
) {
    let ui = Ui { events, waker };
    let bridge_dirs = AccountDirs {
        state: dirs.state.join("baileys"),
        ..dirs
    };
    let config = Config::locate(bridge_dirs.state.clone());
    loop {
        let opened = bridge_dirs
            .ensure()
            .map_err(anyhow::Error::from)
            .and_then(|()| Archive::open(&bridge_dirs.archive_db()));
        match opened {
            Ok(archive) => {
                let mut worker = Worker::new(&ui, archive, locale);
                worker.dirs = Some(bridge_dirs.clone());
                let result = worker.run(&config, &mut commands).await;
                locale = worker.locale;
                match result {
                    Ok(Action::Remove) => {
                        drop(worker);
                        // The UI removes the rest of the account's folders.
                        let path = bridge_dirs.archive_db();
                        let key = crate::archive::archive_key_identity(&path).ok();
                        if std::fs::remove_dir_all(&bridge_dirs.state).is_ok()
                            && let Some(key) = key
                        {
                            let _ = crate::archive::forget_archive_key(&key);
                        }
                        ui.emit(Event::AccountRemoved);
                        return;
                    }
                    Ok(_) => return,
                    Err(_) => ui.link(LinkStatus::Failed(
                        "Could not save the Baileys message archive. Retry to recover.".into(),
                    )),
                }
            }
            Err(error) => ui.link(super::worker::archive_status(locale, &error)),
        }
        // Dropping a failed archive also rolls back any uncommitted bridge event.
        loop {
            match commands.recv().await {
                Some(Command::Reconnect | Command::Relink | Command::SetProxy(_)) => break,
                Some(Command::StartOverArchive) => {
                    // Preserve the database and all SQLite sidecars together,
                    // and force a fresh link so the phone can sync again.
                    let recovery = bridge_dirs
                        .state
                        .with_file_name(format!("baileys-recovery-{}", timestamp().as_nanos()));
                    match std::fs::rename(&bridge_dirs.state, recovery) {
                        Ok(()) => {
                            ui.link(LinkStatus::LoggedOut);
                            break;
                        }
                        Err(_) => ui.link(LinkStatus::Failed(
                            "Could not set the Baileys archive aside.".into(),
                        )),
                    }
                }
                Some(Command::SetLocale(value)) => locale = value,
                Some(Command::RemoveAccount) => {
                    ui.emit(Event::Error(gettext(locale,
                        "The bridge is unavailable. Reconnect before unlinking.").into_owned()));
                }
                None | Some(Command::Shutdown) => return,
                Some(command) => {
                    let _ = reject_command(&ui, locale, None, command);
                }
            }
        }
    }
}

struct Worker<'a> {
    deferred: Option<mpsc::UnboundedSender<Command>>,
    deferred_rx: UnboundedReceiver<Command>,
    dirs: Option<AccountDirs>,
    local: local::State,
    utilities: utilities::State,
    previews: previews::State,
    preview_access: Option<std::sync::Arc<access::Lease>>,
    calling: calling::State,
    extended: extended::State,
    statuses: statuses::State,
    ui: &'a Ui,
    archive: Archive,
    locale: Locale,
    mapping: baileys_mapping::Mapping,
    link: LinkStatus,
    me: Option<String>,
    online: bool,
    watched_chat: Option<String>,
    sequence: u64,
    syncing: bool,
    sync_deadline: Option<Instant>,
    sync_progress_reported: bool,
}

impl<'a> Worker<'a> {
    fn new(ui: &'a Ui, archive: Archive, locale: Locale) -> Self {
        Self {
            deferred: None,
            deferred_rx: mpsc::unbounded_channel().1,
            dirs: None,
            local: local::State::default(),
            utilities: utilities::State::default(),
            previews: previews::State::default(),
            preview_access: None,
            calling: calling::State::default(),
            extended: extended::State::default(),
            statuses: statuses::State::default(),
            ui,
            archive,
            locale,
            mapping: baileys_mapping::Mapping::default(),
            link: LinkStatus::Starting,
            me: None,
            online: false,
            watched_chat: None,
            sequence: 0,
            syncing: false,
            sync_deadline: None,
            sync_progress_reported: false,
        }
    }

    fn clear_sync(&mut self) {
        self.syncing = false;
        self.sync_deadline = None;
        self.sync_progress_reported = false;
    }

    fn begin_syncing(&mut self) {
        self.sync_deadline = Some(Instant::now() + SYNC_QUIET);
        if !self.syncing {
            self.syncing = true;
            self.sync_progress_reported = false;
            self.ui.emit(Event::Syncing(true));
        }
    }

    fn stop_syncing(&mut self) {
        self.clear_sync();
        self.ui.emit(Event::Syncing(false));
    }

    fn history_progress(&mut self, value: &Value) {
        match value.get("progress") {
            Some(Value::Null) | None => self.begin_syncing(),
            Some(Value::Number(number)) => {
                let Some(progress) = number.as_f64() else {
                    return;
                };
                let percent = progress.clamp(0.0, 100.0) as u32;
                if percent >= 100 {
                    self.ui.emit(Event::SyncProgress(100));
                    self.stop_syncing();
                } else {
                    self.begin_syncing();
                    self.sync_progress_reported = true;
                    self.ui.emit(Event::SyncProgress(percent));
                }
            }
            Some(_) => {}
        }
    }

    fn chats_snapshot(&mut self, value: &Value) {
        let non_empty = value["event"].as_str() == Some("chats")
            && value["chats"]
                .as_array()
                .is_some_and(|chats| !chats.is_empty());
        if !non_empty || !self.syncing {
            return;
        }
        self.sync_deadline = Some(Instant::now() + SYNC_QUIET);
        // Some history chunks carry no progress at all. Once their chats have
        // arrived, waiting for a 100% update that may never come would leave
        // the banner up until the quiet deadline.
        if !self.sync_progress_reported {
            self.stop_syncing();
        }
    }

    fn sync_tick(&mut self) {
        if self.syncing
            && self
                .sync_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.stop_syncing();
        }
    }

    fn link(&mut self, link: LinkStatus) {
        if self.link != link {
            if self.link.is_connected() && !link.is_connected() {
                self.ui.emit(Event::FavoriteChatsAvailable(false));
            }
            if let Some(lease) = self.preview_access.take() {
                lease.close();
            }
            // Never carry a delayed send across a logout or reconnection.
            if link.is_connected() {
                let (tx, rx) = mpsc::unbounded_channel();
                self.deferred = Some(tx);
                self.deferred_rx = rx;
            } else {
                previews::reset(self);
                self.deferred = None;
                self.deferred_rx.close();
            }
            if matches!(
                link,
                LinkStatus::Disconnected { .. } | LinkStatus::LoggedOut
            ) {
                calling::reset(self);
                extended::reset(self);
                self.stop_syncing();
            } else if !link.is_connected() {
                if self.syncing {
                    self.stop_syncing();
                } else {
                    self.clear_sync();
                }
            }
            self.ui.link(link.clone());
            self.link = link;
        }
    }

    async fn run(
        &mut self,
        config: &Config,
        commands: &mut UnboundedReceiver<Command>,
    ) -> crate::archive::Result<Action> {
        previews::reset(self);
        let mut backoff = Duration::from_secs(1);
        let mut archive_ready = false;
        loop {
            self.link(LinkStatus::Connecting);
            let (action, uptime) = if !config.script.is_file() {
                self.link(LinkStatus::Failed(
                    "Baileys bridge is missing. Build bridge/dist/bridge.mjs or set DAK_BRIDGE."
                        .into(),
                ));
                (Action::Wait, Duration::ZERO)
            } else if let Ok(mut bridge) = Bridge::spawn(config) {
                let started = Instant::now();
                let action = self.serve(&mut bridge, commands, &mut archive_ready).await;
                let sends = match &action {
                    Ok(Action::Restart | Action::Retry | Action::Stop) => {
                        self.finish_interrupted_sends(&mut bridge)
                    }
                    _ => Ok(()),
                };
                bridge.stop().await;
                self.deferred = None;
                self.deferred_rx.close();
                calling::reset(self);
                extended::reset(self);
                sends?;
                (action?, started.elapsed())
            } else {
                self.link(LinkStatus::Failed("Could not start the Baileys bridge. Check that Node is installed or set DAK_NODE.".into()));
                (Action::Wait, Duration::ZERO)
            };

            let delay = match action {
                Action::Stop | Action::Remove => return Ok(action),
                Action::Restart => {
                    self.clear_watched_typing();
                    backoff = Duration::from_secs(1);
                    continue;
                }
                Action::Retry => {
                    self.clear_watched_typing();
                    self.link(LinkStatus::Disconnected {
                        reason: "Baileys bridge stopped responding.".into(),
                    });
                    if uptime >= Duration::from_secs(60) {
                        backoff = Duration::from_secs(1);
                    }
                    let delay = backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    Some(delay)
                }
                Action::Wait => None,
                Action::Continue => unreachable!(),
            };

            let restart_at = delay.map(|delay| Instant::now() + delay);
            loop {
                tokio::select! {
                    _ = async {
                        match restart_at {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    } => break,
                    command = commands.recv() => match command {
                        None | Some(Command::Shutdown) => return Ok(Action::Stop),
                        Some(Command::RemoveAccount) if matches!(self.link, LinkStatus::LoggedOut) => return Ok(Action::Remove),
                        Some(Command::Reconnect | Command::Relink | Command::Resumed | Command::SetProxy(_)) => break,
                        Some(Command::Unlink | Command::RemoveAccount) => {
                            self.ui.emit(Event::Error(gettext(
                                self.locale,
                                "The bridge is unavailable. Reconnect before unlinking.",
                            ).into_owned()));
                        }
                        Some(command) if archive_ready => { self.command(command, None)?; }
                        Some(command) => reject_command(self.ui, self.locale, None, command)?,
                    }
                }
            }
        }
    }

    /// An absent device store means this is a fresh phone link, as in the
    /// legacy worker. A previous logout's archive wipe may have failed, so
    /// old Calls tombstones and backfill watermarks must not survive it.
    fn fresh_call_log_reset(&mut self) -> crate::archive::Result<()> {
        let fresh = self
            .dirs
            .as_ref()
            .is_some_and(|dirs| matches!(dirs.session_db().try_exists(), Ok(false)));
        if fresh {
            self.archive.reset_call_log_state()?;
        }
        Ok(())
    }

    async fn serve(
        &mut self,
        bridge: &mut Bridge,
        commands: &mut UnboundedReceiver<Command>,
        archive_ready: &mut bool,
    ) -> crate::archive::Result<Action> {
        if let Err(error) = self.fresh_call_log_reset() {
            log::warn!("[CALL] could not reset the Calls view for a fresh link: {error}");
            self.link(LinkStatus::Failed(
                gettext(self.locale, "Couldn't clear call history.").into_owned(),
            ));
            return Ok(Action::Wait);
        }
        let owner = self.archive.meta(ACCOUNT_KEY)?;
        let previous_store = self.archive.meta(STORE_KEY)?;
        let proxy = match crate::proxy::preview_proxy() {
            Ok(proxy) => proxy,
            Err(_) => {
                self.link(LinkStatus::Failed(
                    gettext(
                        self.locale,
                        "The saved proxy is not supported by this preview. Update it in Settings and restart.",
                    )
                    .into_owned(),
                ));
                return Ok(Action::Wait);
            }
        };
        let mut hello = json!({
            "protocol": PROTOCOL,
            "accountProof": { "owner": owner.as_deref(), "store": previous_store.as_deref() },
        });
        if let Some(proxy) = &proxy {
            hello["proxy"] = json!({
                "mode": proxy.mode(),
                "endpoint": proxy.endpoint(),
            });
        }
        bridge.ask("hello", hello, Request::Hello);
        *archive_ready = false;
        self.me = None;
        // A restarted bridge has no live connection until it reports one again.
        self.ui.emit(Event::FavoriteChatsAvailable(false));
        // Node schedules outbox replay before replying to hello.
        let mut before_hello = Some(Vec::new());
        let mut tick = interval(Duration::from_secs(1));
        let mut heartbeat = Instant::now() + Duration::from_secs(20);
        let (pictures, mut selected) = mpsc::unbounded_channel();
        let mut picking = false;
        loop {
            let action = tokio::select! {
                line = bridge.lines.next_line() => {
                    let line = match line {
                        Ok(Some(line)) => line,
                        Ok(None) => {
                            log::warn!("bridge stdout closed");
                            return Ok(Action::Retry);
                        }
                        Err(error) => {
                            log::warn!("bridge stdout read failed: {}", error.kind());
                            return Ok(Action::Retry);
                        }
                    };
                    let value = match serde_json::from_str::<Value>(&line) {
                        Ok(value) => value,
                        Err(error) => {
                            log::warn!("{}", malformed_json_line(&line, &error));
                            return Ok(Action::Retry);
                        }
                    };
                    if let Some(id) = value["id"].as_u64() {
                        let method = bridge
                            .methods
                            .remove(&id)
                            .unwrap_or_else(|| "unknown".to_owned());
                        let pending_request = bridge.pending.remove(&id);
                        if let Some(line) = rpc_error_line(&method, &value) {
                            log::warn!("{line}");
                        }
                        match pending_request {
                            Some((Request::Hello, _)) => {
                                if !hello_proxy_matches(&value, proxy.as_ref()) {
                                    return Ok(self.proxy_not_confirmed(proxy.is_some()));
                                }
                                let Some((store, ids)) = hello_proof(&value) else {
                                    return Ok(self.unverified_account());
                                };
                                let allowed = if let Some(owner) = &owner {
                                    ids.iter().any(|id| id == owner) && previous_store.as_deref() == Some(store)
                                        && before_hello.as_ref().is_some_and(|frames: &Vec<Value>| {
                                            frames.iter().all(|frame| frame["seq"].as_u64().is_some())
                                        })
                                } else {
                                    ids.is_empty()
                                        && before_hello.as_ref().is_some_and(Vec::is_empty)
                                        && self.archive.meta(SEQUENCE_KEY)?.is_none_or(|seq| seq == "0")
                                        && self.archive.chats()?.is_empty()
                                        && self.archive.contacts()?.is_empty()
                                        && self.archive.drafts()?.is_empty()
                                        && value["ok"]["lockedChats"].as_array().is_some_and(Vec::is_empty)
                                };
                                if !allowed {
                                    return Ok(self.unverified_account());
                                }
                                if !privacy::prepare_replay(&self.archive, &value)? {
                                    self.link(LinkStatus::Failed("The bridge did not provide chat lock information.".into()));
                                    return Ok(Action::Wait);
                                }
                                self.sequence = self.resume_sequence(store)?;
                                bridge.account_ids = ids;
                                self.me.clone_from(&owner);
                                if self.me.is_some() {
                                    self.publish_archive()?;
                                    *archive_ready = true;
                                }
                                for event in before_hello.take().unwrap_or_default() {
                                    let action = self.event(bridge, event)?;
                                    if !matches!(action, Action::Continue) {
                                        *archive_ready = false;
                                        return Ok(action);
                                    }
                                }
                                bridge.ask("connect", json!({}), Request::Connect);
                                Action::Continue
                            }
                            Some((Request::Chats(pending), _)) => {
                                let next = pending.follow_up(&value);
                                chats::response(self, *pending, &value)?;
                                if let Some(command) = next {
                                    self.command(command, Some(bridge))?
                                } else {
                                    Action::Continue
                                }
                            }
                            Some((Request::Profile(mut pending), _)) => {
                                let next = profile::group_picture(&mut pending, &value);
                                profile::response(self, *pending, &value)?;
                                if let Some(command) = next {
                                    self.command(command, Some(bridge))?
                                } else {
                                    Action::Continue
                                }
                            }
                            Some((Request::Statuses(p), _)) => {
                                statuses::response(self, *p, &value)?;
                                statuses::pump(self, bridge)?;
                                Action::Continue
                            }
                            Some((Request::MigrationSeed(pending), _)) => {
                                migration::seed_response(self, bridge, *pending, &value)?;
                                Action::Continue
                            }
                            Some((request, _)) => self.response(request, &value)?,
                            None => Action::Continue,
                        }
                    } else if let Some(deferred) = &mut before_hello {
                        if deferred.len() >= 100 {
                            return Ok(Action::Retry);
                        }
                        deferred.push(value);
                        Action::Continue
                    } else {
                        let action = self.event(bridge, value)?;
                        if !*archive_ready && self.me.is_some() && matches!(action, Action::Continue) {
                            self.publish_archive()?;
                        }
                        *archive_ready = self.me.is_some() && matches!(action, Action::Continue);
                        action
                    }
                }
                Some(command) = self.deferred_rx.recv(), if self.deferred.is_some() => {
                    self.command(command, Some(bridge))?
                }
                Some((owner, group, result)) = selected.recv() => {
                    picking = false;
                    if self.link.is_connected() && self.me == owner {
                        match result {
                            Some(Ok(jpeg)) => {
                                let command = match group {
                                    Some(chat) => Command::SetGroupPicture { chat, jpeg: Some(jpeg) },
                                    None => Command::SetProfilePicture(jpeg),
                                };
                                self.command(command, Some(bridge))?
                            }
                            Some(Err(error)) => {
                                self.ui.emit(Event::Error(error));
                                Action::Continue
                            }
                            None => Action::Continue,
                        }
                    } else {
                        Action::Continue
                    }
                }
                command = commands.recv(), if before_hello.is_none() => match command {
                    Some(cmd @ (Command::PickProfilePicture | Command::PickGroupPicture(_))) if self.link.is_connected() && self.me.is_some() => {
                        if !picking {
                            let group = match cmd {
                                Command::PickGroupPicture(chat) => {
                                    if !groups::may_pick_picture(self, &chat)? {
                                        self.ui.unavailable(self.locale);
                                        continue;
                                    }
                                    Some(chat)
                                }
                                _ => None,
                            };
                            picking = true;
                            let sender = pictures.clone();
                            let owner = self.me.clone();
                            let locale = self.locale;
                            tokio::task::spawn_blocking(move || {
                                let result = if group.is_some() {
                                    groups::pick_picture(locale)
                                } else {
                                    profile::pick_profile_picture(locale)
                                };
                                let _ = sender.send((owner, group, result));
                            });
                        }
                        Action::Continue
                    }
                    None | Some(Command::Shutdown) => Action::Stop,
                    Some(command) if *archive_ready || matches!(&command,
                        Command::SetLocale(_) | Command::PairWithPhone(_) | Command::Reconnect
                        | Command::Relink | Command::Resumed | Command::Unlink | Command::RemoveAccount
                        | Command::SetProxy(_)
                        // The UI sends these once, before first pairing completes.
                        | Command::SetDownloadFolder(_) | Command::SetPreferredDevices(_)
                        | Command::SetKeepChatsArchived(_) | Command::SetHistoryPrefetch { .. }
                        | Command::SetChatExportAllowed(_) | Command::CancelChatExport
                    ) => self.command(command, Some(bridge))?,
                    Some(command) => {
                        reject_command(self.ui, self.locale, None, command)?;
                        Action::Continue
                    }
                },
                _ = tick.tick() => {
                    extended::tick(self);
                    self.sync_tick();
                    if before_hello.is_none() && self.link.is_connected() {
                        extended::pump_prefetch(self, bridge)?;
                    }
                    let now = Instant::now();
                    bridge.pending.retain(|_, (request, deadline)| request.keep_pending(*deadline, now));
                    {
                        let pending = &bridge.pending;
                        bridge.methods.retain(|id, _| pending.contains_key(id));
                    }
                    if bridge.writer_task.is_finished() || bridge.pending.values().any(|(_, deadline)| *deadline <= now) {
                        Action::Retry
                    } else {
                        if before_hello.is_none() && now >= heartbeat {
                            bridge.ask("ack", json!({ "seq": 0 }), Request::Ack);
                            heartbeat = now + Duration::from_secs(20);
                        }
                        Action::Continue
                    }
                }
            };
            if !matches!(action, Action::Continue) {
                return Ok(action);
            }
            calling::flush(self, bridge);
        }
    }

    fn resume_sequence(&mut self, store: &str) -> crate::archive::Result<u64> {
        let previous = self.archive.meta(STORE_KEY)?;
        let sequence = if previous.as_deref() == Some(store) {
            self.archive
                .meta(SEQUENCE_KEY)?
                .and_then(|s| s.parse().ok())
                .unwrap_or(0)
        } else {
            self.mapping = baileys_mapping::Mapping::default();
            // An outbox replacement resets numbering. The WhatsApp session
            // belongs to the account directory and may still be intact.
            self.archive.set_meta(SEQUENCE_KEY, "0")?;
            self.archive.set_meta(STORE_KEY, store)?;
            0
        };
        Ok(sequence)
    }

    fn publish_archive(&self) -> crate::archive::Result<()> {
        self.ui.emit(Event::Chats(self.archive.chats()?));
        self.ui.emit(Event::Contacts(self.archive.contacts()?));
        self.ui.emit(Event::Drafts(self.archive.drafts()?));
        contacts::emit_labels(self)?;
        self.ui.emit(Event::Communities(self.archive.communities()?));
        statuses::publish(self)
    }

    fn unverified_account(&mut self) -> Action {
        self.me = None;
        self.link(LinkStatus::Failed(
            "Could not verify the WhatsApp account for this archive.".into(),
        ));
        Action::Wait
    }

    fn proxy_not_confirmed(&mut self, requested: bool) -> Action {
        self.me = None;
        let message = if requested {
            gettext(
                self.locale,
                "The bridge did not confirm the preview proxy. Check the saved proxy and restart.",
            )
        } else {
            gettext(
                self.locale,
                "The bridge reported an unexpected preview proxy. Restart whats-rs.",
            )
        }
        .into_owned();
        self.link(LinkStatus::Failed(message));
        Action::Wait
    }

    fn event(&mut self, bridge: &mut Bridge, value: Value) -> crate::archive::Result<Action> {
        if let Some(lease) = &self.preview_access {
            lease.restrict(&value);
        }
        let sequence = value["seq"].as_u64();
        if let Some(seq) = sequence {
            if self.me.is_none() {
                return Ok(self.unverified_account());
            }
            if seq > self.sequence {
                let cleanup = media::before_event(self, &value)?;
                self.archive.begin_batch()?;
                let events = if statuses::is_event(&value) {
                    statuses::event(self, &value)?;
                    Vec::new()
                } else {
                    persist(&self.archive, &value)?
                };
                self.archive.set_meta(SEQUENCE_KEY, &seq.to_string())?;
                self.archive.end_batch()?;
                self.sequence = seq;
                media::after_commit(self, cleanup);
                if statuses::is_event(&value) {
                    statuses::publish(self)?;
                    statuses::pump(self, bridge)?;
                }
                for event in events {
                    self.ui.emit(event);
                }
                self.chats_snapshot(&value);
            }
            bridge.ask("ack", json!({ "seq": seq }), Request::Ack);
            return Ok(Action::Continue);
        }
        if self.me.is_none() && value["event"] != "connection" {
            return Ok(Action::Continue);
        }
        if statuses::is_event(&value) {
            statuses::event(self, &value)?;
            return Ok(Action::Continue);
        }
        match value["event"].as_str() {
            Some("historyPage") => extended::event(self, &value),
            Some(name) if name.starts_with("call") => calling::event(self, &value),
            Some("photoChanged") => profile::photo_changed(self, bridge, &value),
            Some("linkPreviewsDisabled") => previews::event(self, &value),
            Some("favoriteChatsAvailable") => privacy::availability(self, &value),
            Some("stickerFavorite" | "stickerRecentRemoved") => local::stickers::event(self, &value)?,
            Some("groupChanged") => groups::event(self, bridge, &value)?,
            Some("connection") => match value["state"].as_str() {
                Some("connecting") => self.link(LinkStatus::Connecting),
                Some("pairing") => {
                    if self.me.is_some() {
                        return Ok(self.unverified_account());
                    }
                    let pair_code = match &self.link {
                        LinkStatus::Unlinked { pair_code, .. } => pair_code.clone(),
                        _ => None,
                    };
                    let pairing_phone = match &self.link {
                        LinkStatus::Unlinked { pairing_phone, .. } => pairing_phone.clone(),
                        _ => None,
                    };
                    self.link(LinkStatus::Unlinked {
                        qr: string(&value["qr"]),
                        pair_code,
                        pairing_phone,
                    });
                }
                Some("open") => {
                    let Some(id) = account_id(&value["user"]["id"]) else {
                        return Ok(self.unverified_account());
                    };
                    if self.me.is_none() {
                        if let Err(error) = self.fresh_call_log_reset() {
                            log::warn!("[CALL] could not reset the Calls view for a fresh link: {error}");
                            self.link(LinkStatus::Failed(
                                gettext(self.locale, "Couldn't clear call history.").into_owned(),
                            ));
                            return Ok(Action::Wait);
                        }
                        if !bridge.account_ids.is_empty() || !self.set_account(id)? {
                            return Ok(self.unverified_account());
                        }
                        bridge.account_ids.push(id.into());
                        self.me = Some(id.into());
                    } else if !bridge.account_ids.iter().any(|owner| owner == id) {
                        return Ok(self.unverified_account());
                    }
                    profile::connected(self, bridge, value["user"]["name"].as_str())?;
                    self.link(LinkStatus::Connected);
                    if self.archive.chats()?.is_empty() {
                        self.begin_syncing();
                    }
                    statuses::pump(self, bridge)?;
                    groups::refresh_communities(self, bridge, false)?;
                    bridge.ask("presence", json!({ "online": self.online }), Request::Quiet);
                    if let Some(chat) = &self.watched_chat {
                        groups::refresh(self, bridge, chat)?;
                        bridge.ask("watch", json!({ "chats": [chat] }), Request::Quiet);
                    }
                }
                Some("offline" | "replaced") => {
                    self.clear_watched_typing();
                    let reason = if value["state"] == "replaced" {
                        "WhatsApp replaced this connection."
                    } else {
                        "WhatsApp connection lost."
                    };
                    self.link(LinkStatus::Disconnected {
                        reason: reason.into(),
                    });
                }
                Some("unlinked") => {
                    bridge.forget_account_requests();
                    self.logged_out()?;
                }
                _ => {}
            },
            Some("presence")
                if self.watched_chat.is_none()
                    || value["chat"].as_str() != self.watched_chat.as_deref() => {}
            Some("presence") => {
                for event in self.mapping.events(&value) {
                    self.ui.emit(event);
                }
            }
            Some("history") => self.history_progress(&value),
            _ => {}
        }
        Ok(Action::Continue)
    }

    fn set_account(&self, id: &str) -> crate::archive::Result<bool> {
        let stored = self.archive.meta(ACCOUNT_KEY)?;
        if stored.as_deref().is_some_and(|stored| stored != id) {
            return Ok(false);
        }
        self.archive.set_meta(ACCOUNT_KEY, id)?;
        Ok(true)
    }

    fn logged_out(&mut self) -> crate::archive::Result<()> {
        self.local.reset_export();
        self.extended = extended::State::default();
        self.statuses = statuses::State::default();
        self.me = None;
        self.clear_watched_typing();
        self.watched_chat = None;
        self.mapping = baileys_mapping::Mapping::default();
        let store = self.archive.meta(STORE_KEY)?;
        self.archive.begin_batch()?;
        self.archive.clear()?;
        // The running bridge retains the store id and its sequence counter
        // when logout empties its outbox. There is no remaining replay cursor.
        if let Some(store) = store {
            self.archive.set_meta(STORE_KEY, &store)?;
        }
        self.archive.end_batch()?;
        media::reset(self);
        self.link(LinkStatus::LoggedOut);
        Ok(())
    }

    fn response(&mut self, request: Request, value: &Value) -> crate::archive::Result<Action> {
        let ok = value.get("ok");
        match request {
            Request::StickerPacks(p) => local::stickers::response(self, *p, value)?,
            Request::Privacy(p) => privacy::response(self, *p, value)?,
            Request::Contacts(p) => contacts::response(self, *p, value)?,
            Request::Extended(p) => extended::response(self, *p, value)?,
            Request::Groups(p) => groups::response(self, *p, value)?,
            Request::Statuses(p) => statuses::response(self, *p, value)?,
            Request::Actions(p) => actions::response(self, *p, value)?,
            Request::Calling(p) => calling::response(self, *p, value)?,
            Request::Chats(p) => chats::response(self, *p, value)?,
            Request::Interactive(p) => interactive::response(self, *p, value)?,
            Request::Media(p) => media::response(self, *p, value)?,
            Request::Profile(p) => profile::response(self, *p, value)?,
            Request::MigrationSeed(pending) => migration::seed_interrupted(self, *pending)?,
            Request::Ack | Request::Connect if ok.is_none() => return Ok(Action::Retry),
            Request::Pair(phone) if !self.link.is_connected() => {
                if let Some(code) = ok.and_then(|value| string(&value["code"])) {
                    let qr = match &self.link {
                        LinkStatus::Unlinked { qr, .. } => qr.clone(),
                        _ => None,
                    };
                    self.link(LinkStatus::Unlinked {
                        qr,
                        pair_code: Some(code),
                        pairing_phone: Some(phone),
                    });
                } else {
                    self.ui.emit(Event::Error(
                        gettext(
                            self.locale,
                            "Could not request a pairing code from WhatsApp.",
                        )
                        .into_owned(),
                    ));
                }
            }
            Request::Send(mut message, quoting) if !matches!(self.link, LinkStatus::LoggedOut) => {
                if value["error"] == "mention everyone unavailable"
                    && let (Some(chat), Some(text)) = (string(&message["chat"]), string(&message["text"]))
                {
                    self.refuse_text(chat, text, quoting, Refusal::Unavailable);
                    return Ok(Action::Continue);
                }
                if quoting.is_some() && value["error"] == "quote not found" {
                    if let (Some(chat), Some(text)) =
                        (string(&message["chat"]), string(&message["text"]))
                    {
                        self.refuse_text(chat, text, quoting, Refusal::QuoteUnavailable);
                        return Ok(Action::Continue);
                    }
                }
                let timestamp = ok
                    .filter(|_| value.get("error").is_none())
                    .and_then(|value| value["ts"].as_i64())
                    .filter(|ts| *ts > 0);
                if let Some(timestamp) = timestamp {
                    message["ts"] = json!(timestamp);
                    previews::sent(&mut message, &value["ok"]);
                }
                self.finish_send(message, timestamp.is_some())?;
            }
            Request::Logout { remove } => {
                if ok != Some(&Value::Null) || value.get("error").is_some() {
                    self.ui.emit(Event::Error(
                        gettext(self.locale, "Could not unlink this device from WhatsApp.")
                            .into_owned(),
                    ));
                } else if remove {
                    return Ok(Action::Remove);
                } else if !matches!(self.link, LinkStatus::LoggedOut) {
                    self.logged_out()?;
                }
            }
            _ => {}
        }
        Ok(Action::Continue)
    }

    fn finish_interrupted_sends(&mut self, bridge: &mut Bridge) -> crate::archive::Result<()> {
        if !matches!(self.link, LinkStatus::LoggedOut) {
            for (_, (request, _)) in bridge.pending.drain() {
                match request {
                    Request::Send(message, _) => self.finish_send(message, false)?,
                    Request::Logout { .. }
                    | Request::StickerPacks(_)
                    | Request::Privacy(_)
                    | Request::Contacts(_)
                    | Request::Extended(_)
                    | Request::Groups(_)
                    | Request::Statuses(_)
                    | Request::Actions(_)
                    | Request::Calling(_)
                    | Request::Chats(_)
                    | Request::Interactive(_)
                    | Request::Media(_)
                    | Request::Profile(_)
                    | Request::MigrationSeed(_) => {
                        // A lost response cannot establish success. Never retry a mutation
                        // blindly; let the feature unwind its own pending UI state.
                        self.response(request, &json!({"error":"interrupted"}))?;
                    }
                    _ => {}
                }
            }
            bridge.methods.clear();
        }
        Ok(())
    }

    fn finish_send(&mut self, mut message: Value, confirmed: bool) -> crate::archive::Result<()> {
        let chat = message["chat"].as_str().unwrap_or_default();
        let id = message["id"].as_str().unwrap_or_default();
        let mut failed = false;
        if let Some(existing) = self.archive.message(chat, id)? {
            // A richer bridge echo or receipt may precede the RPC response.
            if !existing.from_me {
                return Ok(());
            }
            if confirmed {
                let mut changed = false;
                if let Some(timestamp) = message["ts"].as_i64() {
                    changed |= self.archive.restamp_sent(chat, id, timestamp)?;
                }
                if existing.status == Delivery::Failed {
                    changed |=
                        self.archive
                            .recover_outgoing_status(chat, id, Delivery::Sent)?;
                }
                changed |= self.archive.set_status(chat, id, Delivery::Sent, now())?;
                if changed {
                    if let Some(row) = self.archive.message(chat, id)? {
                        self.ui.emit(Event::MessageUpdated(Box::new(row)));
                    }
                    self.emit_chat(chat)?;
                }
            } else if existing.status == Delivery::Pending
                && self.archive.set_status(chat, id, Delivery::Failed, now())?
            {
                failed = true;
                if let Some(row) = self.archive.message(chat, id)? {
                    self.ui.emit(Event::MessageUpdated(Box::new(row)));
                }
                self.emit_chat(chat)?;
            }
            // A duplicate error reply after a recorded failure or a confirmed
            // delivery changes nothing and must not repeat the error toast.
        } else {
            message["status"] = json!(if confirmed { 2 } else { 0 });
            for event in persist(
                &self.archive,
                &json!({
                    "event": "messages", "messages": [message], "origin": "live",
                }),
            )? {
                self.ui.emit(event);
            }
            failed = !confirmed;
        }
        if failed {
            self.ui.emit(Event::Error(
                gettext(self.locale, "WhatsApp did not confirm the message.").into_owned(),
            ));
        }
        Ok(())
    }

    fn command(
        &mut self,
        command: Command,
        mut bridge: Option<&mut Bridge>,
    ) -> crate::archive::Result<Action> {
        if matches!(command, Command::PickNewGroupPicture)
            && let Some(dirs) = &self.dirs
        {
            let cache = dirs.media_cache_dir();
            let locale = self.locale;
            let ui = Ui {
                events: self.ui.events.clone(),
                waker: self.ui.waker.clone(),
            };
            tokio::task::spawn_blocking(move || {
                if let Some(result) = groups::pick_new_picture(locale, &cache) {
                    ui.emit(Event::NewGroupPicture(result));
                }
            });
            return Ok(Action::Continue);
        }
        let Some(command) = migration::command(self, bridge.as_deref_mut(), command)? else {
            return Ok(Action::Continue);
        };
        if actions::query(self, &command)? {
            return Ok(Action::Continue);
        }
        let Some(command) = local::command(self, command)? else {
            return Ok(Action::Continue);
        };
        let Some(command) = calling::local_command(self, command)? else {
            return Ok(Action::Continue);
        };
        let Some(command) = contacts::local_command(self, command)? else {
            return Ok(Action::Continue);
        };
        let Some(command) = utilities::command(self, command)? else {
            return Ok(Action::Continue);
        };
        let Some(command) = extended::local_command(self, command) else {
            return Ok(Action::Continue);
        };
        let Some(command) = statuses::local(self, command)? else {
            return Ok(Action::Continue);
        };
        let Some(command) = chats::local_command(self, self.link.is_connected() && bridge.is_some(), command)? else {
            return Ok(Action::Continue);
        };
        let command = if self.link.is_connected()
            && let Some(b) = bridge.as_deref_mut()
        {
            let mut next = local::stickers::bridge_command(self, b, command, |pending| {
                Request::StickerPacks(Box::new(pending))
            })?;
            for handle in [
                actions::command,
                chats::command,
                interactive::command,
                media::command,
                profile::command,
                calling::command,
                extended::command,
                groups::command,
                contacts::command,
                privacy::command,
                statuses::command,
            ] {
                let Some(cmd) = next else {
                    return Ok(Action::Continue);
                };
                next = handle(self, b, cmd)?;
            }
            let Some(cmd) = next else {
                return Ok(Action::Continue);
            };
            cmd
        } else {
            command
        };
        match command {
            Command::Shutdown => return Ok(Action::Stop),
            Command::SetProxy(_) => return Ok(Action::Restart),
            Command::SetLocale(locale) => self.locale = locale,
            Command::PreviewAccess(request) => access::command(self, request.0),
            Command::Reconnect | Command::Relink | Command::Resumed => {
                if let Some(lease) = self.preview_access.take() {
                    lease.close();
                }
                if matches!(self.link, LinkStatus::LoggedOut)
                    && let Some(bridge) = bridge
                {
                    self.link(LinkStatus::Connecting);
                    bridge.ask("connect", json!({}), Request::Connect);
                } else {
                    return Ok(Action::Restart);
                }
            }
            Command::PairWithPhone(phone) => {
                if let Some(bridge) =
                    bridge.filter(|_| matches!(self.link, LinkStatus::Unlinked { .. }))
                {
                    bridge.ask("pair", json!({ "phone": phone }), Request::Pair(phone));
                } else {
                    self.ui.emit(Event::Error(
                        gettext(
                            self.locale,
                            "Wait for the WhatsApp linking screen before requesting a pairing code.",
                        )
                        .into_owned(),
                    ));
                }
            }
            Command::Unlink | Command::RemoveAccount => {
                if let Some(lease) = self.preview_access.take() {
                    lease.close();
                }
                let remove = matches!(command, Command::RemoveAccount);
                if remove && matches!(self.link, LinkStatus::LoggedOut | LinkStatus::Unlinked { .. })
                    && self.me.is_none() && self.archive.meta(ACCOUNT_KEY)?.is_none()
                {
                    return Ok(Action::Remove);
                } else if let Some(bridge) = bridge.filter(|_| self.link.is_connected()) {
                    if !bridge.pending.values().any(|(req, _)| matches!(req, Request::Logout { .. })) {
                        bridge.ask("logout", json!({}), Request::Logout { remove });
                    }
                } else {
                    self.ui.emit(Event::Error(
                        gettext(
                            self.locale,
                            "The bridge is unavailable. Reconnect before unlinking.",
                        )
                        .into_owned(),
                    ));
                }
            }
            Command::FetchLinkPreview { url } => previews::fetch(self, url),
            Command::SendText {
                chat,
                text,
                quoting,
                mentions,
                preview,
                ..
            } => {
                if let Some(bridge) = bridge.filter(|_| self.link.is_connected()) {
                    // Bridge v1 only accepts a quoted message from the destination chat.
                    let quoted = if let Some(quote) = &quoting {
                        self.archive.message(&chat, &quote.id)?
                    } else {
                        None
                    };
                    if quoting.as_ref().is_some_and(|quote| {
                        quote.source_chat(&chat) != chat
                            || quoted.as_ref().is_none_or(|row| {
                                matches!(row.content, crate::model::Content::Revoked)
                            })
                    }) {
                        self.refuse_text(chat, text, quoting, Refusal::QuoteUnavailable);
                        return Ok(Action::Continue);
                    }
                    let id = message_id();
                    let fresh = self.archive.messages(&chat, None, 1)?.is_empty();
                    let quote = quoting.as_ref().map(|quote| &quote.id);
                    let fallback = json!({
                        "chat": chat, "id": id, "text": text, "ts": now(), "kind": "text",
                        "fromMe": true, "sender": self.me,
                        "quote": quoted.map(|row| json!({ "id": row.id, "sender": row.sender,
                            "text": row.content.summary() })),
                        "mentions": mentions.iter().filter_map(|id| crate::mentions::outgoing_user(id).map(|user| json!({ "id": id, "user": user }))).collect::<Vec<_>>(),
                    });
                    let preview = previews::outgoing(self, &text, preview);
                    bridge.ask("send", json!({ "chat": chat, "id": id, "text": text, "quote": quote, "mentions": mentions, "fresh": fresh, "preview": preview }), Request::Send(fallback, quoting));
                } else {
                    self.refuse_text(chat, text, quoting, Refusal::Offline);
                }
            }
            Command::LoadChat { chat, before } => {
                if before.is_none() {
                    actions::load_chat(self, &chat)?;
                }
                if before.is_none() && self.watched_chat.as_deref() != Some(chat.as_str()) {
                    self.clear_watched_typing();
                    self.watched_chat = Some(chat.clone());
                    if let Some(bridge) = bridge.filter(|_| self.link.is_connected()) {
                        groups::refresh(self, bridge, &chat)?;
                        bridge.ask("watch", json!({ "chats": [chat] }), Request::Quiet);
                    }
                }
                let mut messages = self.archive.messages(
                    &chat,
                    before.as_ref().map(|(time, id)| (*time, id.as_str())),
                    PAGE_SIZE + 1,
                )?;
                let complete = messages.len() <= PAGE_SIZE;
                if !complete {
                    messages.remove(0);
                }
                self.ui.emit(Event::Messages {
                    chat,
                    messages,
                    older: before.is_some(),
                    complete,
                });
            }
            Command::EnsureChat { chat, name } => {
                self.archive.ensure_chat(&chat, &name)?;
                privacy::protect(&self.archive, &chat)?;
                self.emit_chat(&chat)?;
            }
            Command::SaveDraft { chat, text } => self.archive.set_draft(&chat, &text, now())?,
            Command::MarkRead { chat, receipts } => {
                let current = self.archive.chat(&chat)?;
                if let Some(current) =
                    current.filter(|current| current.unread > 0 || current.marked_unread)
                {
                    if let Some(bridge) = bridge.filter(|_| receipts && self.link.is_connected()) {
                        let ids: Vec<_> = self
                            .archive
                            .unread_incoming(&chat, current.unread.min(1000))?
                            .into_iter()
                            .map(|(id, _)| id)
                            .collect();
                        if !ids.is_empty() {
                            bridge.ask("read", json!({ "chat": chat, "ids": ids }), Request::Quiet);
                        }
                    }
                    self.archive.mark_read(&chat)?;
                    self.emit_chat(&chat)?;
                }
            }
            Command::Composing { chat, composing } => {
                if let Some(bridge) = bridge.filter(|_| self.link.is_connected()) {
                    bridge.ask(
                        "typing",
                        json!({ "chat": chat, "active": composing }),
                        Request::Quiet,
                    );
                }
            }
            Command::WatchReceipts(Some((chat, message))) => {
                let recipients = self.archive.receipts(&chat, &message)?;
                self.ui.emit(Event::Receipts(crate::model::MessageReceipts {
                    chat,
                    message,
                    recipients,
                }));
            }
            Command::MarkPlayed { chat, message, .. } => {
                interactive::store_played(self, &chat, &message)?;
            }
            Command::SetOnline(online) => {
                self.online = online;
                if let Some(bridge) = bridge.filter(|_| self.link.is_connected()) {
                    bridge.ask("presence", json!({ "online": online }), Request::Quiet);
                }
            }
            command => reject_command(self.ui, self.locale, Some(&self.archive), command)?,
        }
        Ok(Action::Continue)
    }

    fn emit_chat(&self, chat: &str) -> crate::archive::Result<()> {
        if let Some(row) = self.archive.chat(chat)? {
            self.ui.emit(Event::ChatUpdated(Box::new(row)));
        }
        Ok(())
    }

    fn clear_watched_typing(&mut self) {
        if let Some(chat) = &self.watched_chat {
            let clear =
                json!({ "event": "presence", "chat": chat, "online": false, "typing": false });
            for event in self.mapping.events(&clear) {
                if matches!(event, Event::Typing { activity: None, .. }) {
                    self.ui.emit(event);
                }
            }
        }
    }

    fn refuse_text(
        &self,
        chat: String,
        text: String,
        quoting: Option<ReplyTarget>,
        reason: Refusal,
    ) {
        self.ui.emit(Event::SendRefused {
            chat,
            quoting,
            unsent: Unsent::Text(text),
            reason,
        });
    }
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.preview_access.take() {
            lease.close();
        }
    }
}

/// Complete requests using the same events as the UI's normal failure paths.
/// The archive is optional because commands can also arrive while it is locked.
fn reject_command(
    ui: &Ui,
    locale: Locale,
    archive: Option<&Archive>,
    command: Command,
) -> crate::archive::Result<()> {
    use Command::*;
    actions::reject_optimistic(ui, archive, &command)?;

    let unavailable = || {
        gettext(
            locale,
            "This action is not available in this version of whats-rs.",
        )
        .into_owned()
    };
    let refuse_send = |chat, quoting, unsent| {
        ui.emit(Event::SendRefused {
            chat,
            quoting,
            unsent,
            reason: Refusal::Unavailable,
        });
    };

    match command {
        ImportDakHistory(request) => migration::reject(ui, locale, request),
        DakImportStep(_) => {}
        SendFiles {
            chat,
            paths,
            documents,
            view_once,
            caption,
            quoting,
            ..
        } => {
            refuse_send(
                chat,
                quoting,
                Unsent::Files {
                    paths,
                    documents,
                    view_once,
                    caption,
                },
            );
        }
        SendImage {
            chat,
            width,
            height,
            rgba,
            view_once,
            caption,
            quoting,
            ..
        } => {
            refuse_send(
                chat,
                quoting,
                Unsent::Image {
                    width,
                    height,
                    rgba,
                    view_once,
                    caption,
                },
            );
        }
        SendVoice {
            chat,
            samples,
            quoting,
        } => refuse_send(chat, quoting, Unsent::Voice(samples)),
        SendLocation {
            chat,
            latitude,
            longitude,
            quoting,
        } => {
            refuse_send(
                chat,
                quoting,
                Unsent::Location {
                    latitude,
                    longitude,
                },
            );
        }
        SendSticker { chat, quoting, .. } if quoting.is_some() => {
            refuse_send(chat, quoting, Unsent::Sticker);
        }
        SendGif { chat, quoting, .. } if quoting.is_some() => {
            refuse_send(chat, quoting, Unsent::Gif);
        }
        // Text is supported, but reaches here if opening the archive failed.
        SendText {
            chat,
            text,
            quoting,
            ..
        } => ui.emit(Event::SendRefused {
            chat,
            quoting,
            unsent: Unsent::Text(text),
            reason: Refusal::Offline,
        }),
        EditText { chat, id, text, .. } => {
            ui.emit(Event::EditRefused { chat, id, text });
            ui.unavailable(locale);
        }
        CreatePoll { chat, .. } => ui.emit(Event::PollCreated {
            chat,
            error: Some(unavailable()),
        }),
        VotePoll { chat, message, .. } => {
            ui.emit(Event::PollVoted {
                chat,
                message,
                error: Some(unavailable()),
            });
        }
        ReplyInteractive { chat, message, .. } => {
            ui.emit(Event::InteractiveReplyState {
                chat,
                message,
                pending: false,
            });
            ui.unavailable(locale);
        }
        SendStatusText { attempt, .. } | SendStatusImage { attempt, .. } => {
            ui.emit(Event::StatusFailed {
                attempt,
                error: unavailable(),
            });
        }
        StartCall {
            chat,
            video,
            generation,
            ..
        } => {
            ui.emit(Event::Call(Box::new(
                crate::calls::CallUpdate::placing(generation, chat, video).not_placed(),
            )));
            ui.unavailable(locale);
        }
        JoinCallLink {
            video, generation, ..
        } => {
            ui.emit(Event::Call(Box::new(
                crate::calls::CallUpdate::placing(generation, String::new(), video).not_placed(),
            )));
            ui.unavailable(locale);
        }
        ClearCallLog { .. } => ui.emit(Event::CallLogClearFailed),
        SetAccountPrivacy { kind, .. } => {
            ui.emit(Event::AccountPrivacyFailed { kind });
            ui.unavailable(locale);
        }
        SetMuted(chat, _)
        | SetLocked(chat, _)
        | SetPinned(chat, _)
        | SetFavorite(chat, _)
        | MarkUnread(chat)
        | LeaveGroup { chat, .. }
        | SetChatSound { chat, .. }
        | SetChatVoiceSpeed { chat, .. } => {
            if let Some(archive) = archive
                && let Some(row) = archive.chat(&chat)?
            {
                ui.emit(Event::ChatUpdated(Box::new(row)));
            }
            ui.unavailable(locale);
        }
        SetDisappearingTimer { chat, .. } => {
            ui.emit(Event::TimerSaving {
                chat,
                saving: false,
            });
            ui.unavailable(locale);
        }
        SetGroupName { chat, .. }
        | SetGroupDescription { chat, .. }
        | SetGroupPicture { chat, .. } => {
            ui.emit(Event::GroupSaving {
                chat,
                saving: false,
            });
            ui.unavailable(locale);
        }
        CreateGroup { request, .. } => {
            ui.emit(Event::GroupCreated {
                request,
                result: Err(crate::new_group::CreateFailure::Failed),
            });
            ui.unavailable(locale);
        }
        GroupInviteLink { chat, reset } => {
            ui.emit(Event::GroupInviteLink {
                chat,
                reset,
                result: Err(crate::group_admin::Failure::Failed),
            });
            ui.unavailable(locale);
        }
        AddGroupMembers { chat, .. } => {
            ui.emit(Event::GroupMembersAdded {
                chat,
                result: Err(crate::group_admin::Failure::Failed),
            });
            ui.unavailable(locale);
        }
        JoinCommunitySubgroup {
            community,
            subgroup,
        } => {
            ui.emit(Event::SubgroupJoined {
                community,
                subgroup,
                error: Some(unavailable()),
            });
        }
        CommunitySubgroup {
            community,
            subgroup,
            request,
            approval,
        } => ui.emit(Event::CommunitySubgroupResult {
            community,
            subgroup,
            request,
            joining: approval.is_some(),
            result: Err(unavailable()),
        }),
        NewContact { request, .. } => ui.emit(Event::ContactFailed {
            request,
            error: unavailable(),
        }),
        PreviewInvite(target) => ui.emit(Event::InvitePreview {
            target,
            result: Err(unavailable()),
        }),
        JoinInvite(target) => ui.emit(Event::InviteJoined {
            target,
            result: Err(unavailable()),
        }),
        ExportChat { request, .. } => {
            ui.emit(Event::ChatExportFinished {
                request,
                result: Err(unavailable()),
            });
        }
        LoadUntil { chat, .. } => {
            ui.emit(Event::HistoryUnavailable {
                chat,
                error: unavailable(),
            });
        }
        ReloadHistory { chat, .. } => {
            ui.emit(Event::OlderFetched {
                chat,
                more: false,
                silent: false,
            });
            ui.unavailable(locale);
        }
        Download {
            card,
            chat,
            message,
            manual,
        } => {
            ui.emit(Event::Media {
                card,
                chat,
                message,
                result: Err(unavailable()),
            });
            if manual {
                ui.unavailable(locale);
            }
        }
        DownloadMotion { chat, message } => {
            ui.emit(Event::Motion {
                chat,
                message,
                result: Err(unavailable()),
            });
        }
        AttachmentMissing {
            chat,
            message,
            card,
            ..
        } => {
            ui.emit(Event::Media {
                card,
                chat,
                message,
                result: Err(unavailable()),
            });
            ui.unavailable(locale);
        }
        InspectPicture { target, .. } => {
            ui.emit(Event::PictureInspected {
                target,
                result: Err(unavailable()),
            });
        }
        SamplePicture { target, .. } => {
            ui.emit(Event::PictureSampled {
                target,
                result: Err(unavailable()),
            });
        }
        ApplyPictureEdit { target, .. } => {
            ui.emit(Event::PictureEdited {
                target,
                result: Err(unavailable()),
            });
        }
        PreparePicturePreview { target, .. } => {
            ui.emit(Event::PicturePreviewReady {
                target,
                image: None,
            });
        }
        ViewStickerPack { .. } => ui.emit(Event::StickerPackPreview(Err(unavailable()))),
        SearchGifs {
            query,
            offset,
            request,
            ..
        } => ui.emit(Event::Gifs {
            query,
            offset,
            request,
            results: Err(crate::model::GifError {
                message: unavailable(),
                bad_key: false,
            }),
        }),
        ListChatShared { request, .. } => {
            ui.emit(Event::ChatShared {
                request,
                result: Err(unavailable()),
            });
        }
        // utilities::command answers these before the reject path; keep the
        // fallback consistent with the same disabled wording if it is reached.
        CheckForUpdates => ui.emit(Event::UpdateChecked(Err(crate::updates::DISABLED.into()))),
        FetchUpdateNotes { to, .. } => ui.emit(Event::UpdateNotes {
            version: to,
            result: Err(crate::updates::DISABLED.into()),
        }),
        InspectUpdate => ui.emit(Event::UpdateSupport(Err(crate::updates::DISABLED.into()))),
        DownloadUpdate { .. } => {
            ui.emit(Event::UpdateDownloaded(Err(crate::updates::DISABLED.into())))
        }
        InstallUpdate { .. } => {
            ui.emit(Event::UpdateInstalling(Err(crate::updates::DISABLED.into())))
        }
        ClearMediaCache { token } => ui.emit(Event::StorageClearFailed {
            token,
            error: unavailable(),
        }),
        FetchLinkPreview { url } => ui.emit(Event::LinkPreview { url, preview: None }),
        FetchAccountPrivacy => ui.emit(Event::AccountPrivacy {
            values: Vec::new(),
            failed: true,
        }),
        FetchAvatar { id, full, .. } => {
            ui.emit(Event::Avatar {
                id,
                full,
                path: None,
                changed: false,
            });
        }
        SearchMessages { query } => {
            ui.emit(Event::SearchHits {
                query,
                messages: Vec::new(),
            });
        }
        SearchChatMessages { request, .. } => ui.emit(Event::ChatSearchFailed(request)),
        RecentStickers => ui.emit(Event::Stickers {
            favorites: Vec::new(),
            packs: Vec::new(),
            recent: Vec::new(),
            received: Vec::new(),
            emojis: HashMap::new(),
        }),
        RefreshCommunities => {
            let communities = archive
                .map(Archive::communities)
                .transpose()?
                .unwrap_or_default();
            ui.emit(Event::Communities(communities));
        }
        FetchOlder { chat, explicit } => {
            ui.emit(Event::OlderFetched {
                chat,
                more: false,
                silent: false,
            });
            if explicit {
                ui.unavailable(locale);
            }
        }

        // User actions with no pending result or recoverable payload.
        SendContact { .. }
        | SendSticker { .. }
        | SendGif { .. }
        | SendStickerPack { .. }
        | Forward { .. }
        | React { .. }
        | Revoke { .. }
        | DeleteLocal { .. }
        | SetArchived(..)
        | DeleteChat(_)
        | ClearChatLocal { .. }
        | PrepareLocalClear { .. }
        | ClearChat(_)
        | SetStar { .. }
        | SetMessagePinned { .. }
        | SetBlocked { .. }
        | CreateLabel { .. }
        | UpdateLabel { .. }
        | DeleteLabel(_)
        | SetChatLabels { .. }
        | PickFiles { .. }
        | PickStatusImage { .. }
        | AnswerCall
        | DeclineCall
        | HangupCall
        | SetCallMuted(_)
        | SetCallSpeakerMuted(_)
        | SetCallCamera(_)
        | SetCallMicrophone(_)
        | SetCallSpeaker(_)
        | SetCallCameraDevice(_)
        | SaveSticker { .. }
        | RemoveRecentSticker { .. }
        | ForgetSticker { .. }
        | ImportStickerUrl { .. }
        | PickStickerArchive
        | PickNotificationSound { .. }
        | PickChatSound(_)
        | PickDownloadFolder
        | PickWallpaperImage
        | RemoveWallpaperImage
        | SetProfile { .. }
        | PickProfilePicture
        | SetProfilePicture(_)
        | PickGroupPicture(_)
        | PickNewGroupPicture
        | SetGroupPermission { .. }
        | ChangeGroupMember { .. }
        | SaveAttachmentAs { .. }
        | OpenLog(_)
        | ShowFileInFolder { .. }
        | SaveAttachments { .. }
        | PrepareClipboardImage(_)
        | DeleteStickerPack { .. }
        | AddStickerPack { .. }
        | PickStickerPicture
        | MakeSticker { .. }
        | CreateStickerPack { .. }
        | SetStickerPack { .. }
        | SaveContact { .. }
        | SetProxy(_)
        | PairWithPhone(_)
        | Unlink
        | StartOverArchive => ui.unavailable(locale),

        // Passive UI queries and settings replay can run on every chat or
        // account switch. They must not generate a stream of error toasts.
        FetchBlocklist
        | ForwardLimit { .. }
        | RefreshPoll { .. }
        | LoadPins(_)
        | LoadChatMedia { .. }
        | LoadStarred
        | RefreshCallDevices
        | LoadCallLog
        | LoadStatuses { .. }
        | FetchStatusMedia { .. }
        | FetchGifAnimation { .. }
        | LoadStorageStats { .. }
        | SetChatExportAllowed(_)
        | CancelChatExport
        | SetHistoryPrefetch { .. }
        | SetDownloadFolder(_)
        | SetPreferredDevices(_)
        | SetKeepChatsArchived(_)
        | AdoptSound { .. }
        | AdoptChatSounds
        | MarkStatusViewed { .. }
        | MarkPlayed { .. }
        | WatchReceipts(_)
        | Composing { .. }
        | SaveDraft { .. }
        | MarkRead { .. }
        | LoadChat { .. }
        | EnsureChat { .. }
        | RemoveAccount
        | Reconnect
        | Relink
        | Resumed
        | PreviewAccess(_)
        | SetLocale(_)
        | SetOnline(_)
        | Shutdown => {}

        // Completion messages belong to the legacy worker's own jobs.
        BlocklistFetched { .. }
        | BlockedSet { .. }
        | PollHistoryFailed { .. }
        | PollCreated { .. }
        | PollVoted { .. }
        | PollDecoded { .. }
        | ChatExportTarget { .. }
        | ChatExportProgress { .. }
        | ChatExportFinished { .. }
        | ReadSyncFinished { .. }
        | UnreadSyncFinished { .. }
        | Starred { .. }
        | OlderSent { .. }
        | OlderFailed { .. }
        | GroupInfoFailed { .. }
        | EditSent { .. }
        | EditSettled { .. }
        | RevokeAccepted { .. }
        | RevokeFailed { .. }
        | MessageDeletedForMe { .. }
        | StatusPosted { .. }
        | StatusDownloaded { .. }
        | StatusFailed { .. }
        | FavoritePushed { .. }
        | FavoritesPushed
        | FavoritesRecovered { .. }
        | FirstNamesRecovered { .. }
        | BotNames { .. }
        | StarsRecovered { .. }
        | WasaRootsRecovered { .. }
        | FavoriteFetched { .. }
        | ChatSoundsAdopted(_)
        | TimerSet { .. }
        | GroupCreated { .. }
        | GroupManaged { .. }
        | GroupEdited { .. }
        | ProfileSaved { .. }
        | StickerPackImported { .. }
        | StickerPackViewed { .. }
        | StickerPicturePicked { .. }
        | StickerMade { .. }
        | PicturePreviewReady { .. }
        | PictureInspected { .. }
        | PictureSampled { .. }
        | PictureEdited { .. }
        | ContactSaved { .. }
        | ContactChecked { .. }
        | Archived { .. }
        | ChatDeleted { .. }
        | ChatCleared { .. }
        | MessagePinned { .. }
        | FavoritesSent { .. }
        | Sent { .. }
        | Downloaded { .. }
        | MotionDownloaded { .. }
        | StickerFetched { .. }
        | AvatarFetched { .. }
        | AvatarFailed { .. }
        | MeInfo { .. }
        | GifResults { .. }
        | GifAnimated { .. }
        | StorageMeasured { .. }
        | Picked { .. }
        | Outbound { .. }
        | StickerFiled { .. }
        | StickerUploadFailed { .. }
        | LearnNumbers(_)
        | GroupRecipients { .. }
        | ResolveMessageSecret { .. }
        | ReactionSent { .. }
        | GroupInfo { .. }
        | GroupCommunityMeta { .. }
        | CommunitiesLoaded { .. }
        | CommunitiesRefreshFailed { .. }
        | JoinSubgroupResult { .. }
        | PairCode { .. }
        | ReceiptsPrivacy { .. }
        | AccountPrivacy { .. }
        | AccountPrivacySaved { .. }
        | AccountPrivacyFailed { .. }
        | ChannelMutes(_)
        | ChannelNames { .. }
        | ChannelPictures(_)
        | InviteJoined { .. } => {}
    }
    Ok(())
}

fn hello_proof(reply: &Value) -> Option<(&str, Vec<String>)> {
    let hello = &reply["ok"];
    let store = hello["store"].as_str()?;
    if hello["protocol"].as_u64() != Some(PROTOCOL) || store.trim().is_empty() {
        return None;
    }
    let ids = match hello.get("account")? {
        Value::Null => Vec::new(),
        Value::Array(ids) if (1..=2).contains(&ids.len()) => {
            ids.iter().map(|id| account_id(id).map(str::to_owned)).collect::<Option<Vec<_>>>()?
        }
        _ => return None,
    };
    Some((store, ids))
}

fn hello_proxy_matches(
    reply: &Value,
    expected: Option<&crate::proxy::PreviewProxy>,
) -> bool {
    let Some(hello) = reply.get("ok").and_then(Value::as_object) else {
        return false;
    };
    let ack = hello.get("proxy");
    match (expected, ack) {
        (None, None) => true,
        (Some(proxy), Some(Value::String(mode))) => mode == proxy.mode(),
        _ => false,
    }
}

fn account_id(value: &Value) -> Option<&str> {
    let id = value.as_str()?;
    let (user, server) = id.split_once('@')?;
    (!user.is_empty() && user.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(server, "s.whatsapp.net" | "lid")).then_some(id)
}

fn string(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn now() -> i64 {
    timestamp().as_secs() as i64
}

fn message_id() -> String {
    // Match the bridge host's client-generated message IDs.
    use std::hash::{BuildHasher, Hasher};
    let random = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    };
    format!("3EB0{:016X}{:02X}", random() ^ now() as u64, random() as u8)
}

fn persist(archive: &Archive, value: &Value) -> crate::archive::Result<Vec<Event>> {
    if let Some(events) = calling::persist(archive, value)? {
        return Ok(events);
    }
    if let Some(events) = privacy::persist(archive, value)? {
        return Ok(events);
    }
    if matches!(value["event"].as_str(), Some("messages" | "forwarded")) {
        // Record forwarding limits before the normal message/metadata merge.
        actions::persist(archive, value)?;
    }
    if value["event"] == "delete" && value["reason"] == "revoke"
        && let (Some(chat), Some(id)) = (value["chat"].as_str(), value["id"].as_str())
    {
        let mut events = Vec::new();
        if archive.message(chat, id)?.is_some() {
            incoming::revoke(archive, chat, id, &mut events)?;
        } else {
            archive.delete_message(chat, id)?;
        }
        return Ok(events);
    }
    if value["event"] == "delete" && value["reason"] == "placeholder"
        && let (Some(chat), Some(id)) = (value["chat"].as_str(), value["id"].as_str())
    {
        let mut events = Vec::new();
        if archive.remove_hidden_message(chat, id)? {
            events.push(Event::MessageDeleted {
                chat: chat.into(),
                id: id.into(),
            });
            if let Some(chat) = archive.chat(chat)? {
                events.push(Event::ChatUpdated(Box::new(chat)));
            }
        }
        return Ok(events);
    }
    if value["event"] == "contacts" {
        return contacts::persist(archive, value);
    }
    if let Some(events) = extended::persist(archive, value)? {
        return Ok(events);
    }
    if !matches!(value["event"].as_str(), Some("blocklist" | "chats"))
        && let Some(events) = incoming::persist(archive, value)?
    {
        return Ok(events);
    }
    let mut output = Vec::new();
    let kind = value["event"].as_str();
    if matches!(kind, Some("blocklist" | "chats"))
        && let Some(event) = chats::persist_blocklist(archive, value)?
    {
        output.push(event);
    }
    match kind {
        Some("status") => return persist_status(archive, value),
        Some("delete" | "mark")
            if kind == Some("delete") || value["gone"].as_bool() == Some(true) =>
        {
            if let (Some(chat), Some(id)) = (value["chat"].as_str(), value["id"].as_str()) {
                archive.delete_message(chat, id)?;
                output.push(Event::MessageDeleted {
                    chat: chat.into(),
                    id: id.into(),
                });
            }
            return Ok(output);
        }
        Some("chatGone") => {
            if let Some(chat) = value["chat"].as_str() {
                output.extend(chats::persist_chat_gone(archive, chat)?);
            }
            return Ok(output);
        }
        Some("chatClearRange") => {
            output.extend(chats::persist_chat_clear(archive, value)?);
            return Ok(output);
        }
        Some("chatCleared") => {
            // Older bridges omit the boundary. Only apply explicit ID deletions.
            return Ok(output);
        }
        _ => {}
    }
    // Durable state belongs to the archive, including receipts that precede
    // their messages. Avoid retaining a second copy of the account's history
    // in Mapping; its live instance holds the watched chat's typing state.
    let mapped = baileys_mapping::events(value);
    let unread: std::collections::HashSet<_> = mapped
        .iter()
        .filter_map(|event| match event {
            Event::Incoming { chat, message, .. } => Some((chat.clone(), message.id.clone())),
            _ => None,
        })
        .collect();
    for event in mapped {
        match event {
            Event::MessageDeleted { chat, id } => {
                output.extend(baileys_mapping::expiry::remove(archive, &chat, &id)?);
            }
            Event::ChatUpdated(chat) if kind == Some("chats") => {
                if let Some(row) = persist_chat(archive, value, *chat)? {
                    output.push(Event::ChatUpdated(Box::new(row)));
                }
            }
            Event::Contacts(contacts) => {
                for contact in &contacts {
                    archive.upsert_contact(contact)?;
                }
                output.push(Event::Contacts(archive.contacts()?));
            }
            Event::Messages {
                chat,
                messages,
                older,
                complete,
            } => {
                archive.ensure_chat(&chat, crate::model::phone_of(&chat).unwrap_or(&chat))?;
                privacy::protect(archive, &chat)?;
                let origin = value["origin"].as_str();
                let mut incoming = Vec::new();
                let mut stored = Vec::new();
                for mut message in messages {
                    let previous = archive.message(&chat, &message.id)?;
                    let is_new = previous.is_none();
                    if let Some(previous) = &previous {
                        actions::preserve_body(&mut message, previous);
                        baileys_mapping::preserve_poll(&mut message, previous);
                    }
                    media::preserve_replayed_path(&mut message, previous.as_ref());
                    archive.insert_message(&message, None)?;
                    if message.from_me && ChatKind::from_id(&chat) == ChatKind::Direct {
                        archive.settle_direct(&chat, &message.id)?;
                    }
                    if let Some(row) = archive.message(&chat, &message.id)? {
                        if is_new && matches!(origin, Some("live" | "offline")) {
                            chats::unarchive_for_message(archive, &chat, row.timestamp)?;
                        }
                        if is_new && unread.contains(&(chat.clone(), row.id.clone())) {
                            incoming.push(row.clone());
                        }
                        stored.push(row);
                    }
                }
                if let Some(chat_row) = archive.chat(&chat)? {
                    if !incoming.is_empty() {
                        archive.set_unread(
                            &chat,
                            chat_row.unread.saturating_add(incoming.len() as u32),
                        )?;
                    }
                    output.push(Event::ChatUpdated(Box::new(
                        archive.chat(&chat)?.unwrap_or(chat_row),
                    )));
                }
                output.push(Event::Messages {
                    chat: chat.clone(),
                    messages: stored,
                    older,
                    complete,
                });
                for message in incoming {
                    output.push(Event::Incoming {
                        chat: chat.clone(),
                        message: Box::new(message),
                        notify: origin == Some("live"),
                    });
                }
            }
            Event::Receipts(mut receipts) => {
                let direct = ChatKind::from_id(&receipts.chat) == ChatKind::Direct;
                for recipient in &receipts.recipients {
                    for (status, at) in [
                        (Delivery::Delivered, recipient.delivered_at),
                        (Delivery::Read, recipient.read_at),
                        (Delivery::Played, recipient.played_at),
                    ] {
                        if let Some(at) = at {
                            archive.file_receipt(
                                &receipts.chat,
                                &receipts.message,
                                &recipient.id,
                                status,
                                at,
                            )?;
                        }
                    }
                }
                if direct {
                    if archive
                        .settle_direct(&receipts.chat, &receipts.message)?
                        .is_some()
                    {
                        if let Some(message) = archive.message(&receipts.chat, &receipts.message)? {
                            output.push(Event::MessageUpdated(Box::new(message)));
                        }
                        if let Some(chat) = archive.chat(&receipts.chat)? {
                            output.push(Event::ChatUpdated(Box::new(chat)));
                        }
                    }
                } else {
                    receipts.recipients = archive.receipts(&receipts.chat, &receipts.message)?;
                    output.push(Event::Receipts(receipts));
                }
            }
            // Chat and message snapshots come from the archive. Receipts
            // update those rows once, through settle_direct above.
            Event::Incoming { .. }
            | Event::ChatUpdated(_)
            | Event::MessageUpdated(_)
            | Event::FavoriteChatsAvailable(_) => {}
            event => output.push(event),
        }
    }
    Ok(output)
}

fn persist_chat(
    archive: &Archive,
    value: &Value,
    mut chat: Chat,
) -> crate::archive::Result<Option<Chat>> {
    let patch = value["chats"].as_array().and_then(|chats| {
        chats
            .iter()
            .find(|row| row["id"].as_str() == Some(chat.id.as_str()))
    });
    if let Some(previous) = archive.chat(&chat.id)?
        && let Some(patch) = patch
    {
        if patch.get("name").is_none() {
            chat.name = previous.name;
            chat.group_subject_known = previous.group_subject_known;
        }
        if patch.get("pinned").is_none() {
            chat.pinned = previous.pinned;
            chat.pinned_at = previous.pinned_at;
        }
        if patch.get("archived").is_none() {
            chat.archived = previous.archived;
        }
        if patch.get("mutedUntil").is_none() {
            chat.muted_until = previous.muted_until;
        }
    }
    archive.upsert_chat(&chat)?;
    privacy::protect(archive, &chat.id)?;
    if let Some(patch) = patch {
        chats::persist_flags(archive, &chat, patch)?;
    }
    if patch.is_some_and(|patch| patch.get("unread").is_some()) {
        archive.set_unread(&chat.id, chat.unread)?;
        archive.set_marked_unread(&chat.id, chat.marked_unread)?;
    }
    if patch.is_some_and(|patch| patch.get("disappearing").is_some())
        && let Some(seconds) = chat.ephemeral_expiration
    {
        archive.set_ephemeral(&chat.id, seconds, now())?;
    }
    archive.chat(&chat.id)
}

fn persist_status(archive: &Archive, value: &Value) -> crate::archive::Result<Vec<Event>> {
    let mut events = Vec::new();
    for update in value["updates"].as_array().into_iter().flatten() {
        let (Some(chat), Some(id), Some(status)) = (
            update["chat"].as_str(),
            update["id"].as_str(),
            update["status"].as_u64(),
        ) else {
            continue;
        };
        let status = match status {
            0 => Delivery::Failed,
            1 => Delivery::Pending,
            2 => Delivery::Sent,
            3 => Delivery::Delivered,
            4 => Delivery::Read,
            _ => continue,
        };
        if let Some(mut message) = archive.message(chat, id)?
            && message.from_me
            && match (message.status, status) {
                (Delivery::Failed, _) => status >= Delivery::Sent && status != Delivery::Failed,
                (_, Delivery::Failed) => message.status == Delivery::Pending,
                (previous, next) => previous < next,
            }
        {
            // A status-only frame establishes the ticks, not when they happened.
            if message.status == Delivery::Failed {
                if !archive.recover_outgoing_status(chat, id, status)? {
                    continue;
                }
            } else {
                message.status = status;
                archive.insert_message(&message, None)?;
            }
            message.status = status;
            events.push(Event::MessageUpdated(Box::new(message)));
            if let Some(chat) = archive.chat(chat)? {
                events.push(Event::ChatUpdated(Box::new(chat)));
            }
        }
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = "10000001@s.whatsapp.net";

    #[test]
    fn hello_requires_matching_protocol_and_explicit_account_proof() {
        assert_eq!(
            hello_proof(&json!({ "ok": { "protocol": 1, "store": "fixture", "account": null } })),
            Some(("fixture", Vec::new()))
        );
        for hello in [
            json!({ "protocol": 1, "store": "fixture" }),
            json!({ "protocol": 2, "store": "fixture", "account": null }),
            json!({ "protocol": 1, "store": "", "account": null }),
            json!({ "protocol": 1, "store": "fixture", "account": [] }),
            json!({ "protocol": 1, "store": "fixture", "account": ["1@g.us"] }),
        ] {
            assert!(hello_proof(&json!({ "ok": hello })).is_none());
        }
    }

    #[test]
    fn hello_proxy_must_match_the_requested_mode() {
        let proxy = crate::proxy::PreviewProxy::parse("http://proxy.invalid:8080").unwrap();
        let ok = |proxy| json!({ "ok": { "protocol": 1, "store": "fixture", "account": null, "proxy": proxy } });
        assert!(hello_proxy_matches(&json!({ "ok": { "protocol": 1 } }), None));
        assert!(!hello_proxy_matches(&ok("http-connect-v1"), None));
        assert!(!hello_proxy_matches(&json!({ "ok": null }), None));
        assert!(hello_proxy_matches(&ok("http-connect-v1"), Some(&proxy)));
        for reply in [
            json!({ "ok": { "protocol": 1 } }),
            ok("socks5"),
            ok("http-connect-v2"),
            json!({ "ok": { "protocol": 1, "store": "fixture", "account": null, "proxy": null } }),
            json!({ "id": 1, "error": "Preview proxy refused." }),
        ] {
            assert!(!hello_proxy_matches(&reply, Some(&proxy)), "{reply}");
        }
    }

    #[test]
    fn proxy_changes_restart_the_bridge_to_renegotiate_hello() {
        let (events, _received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        assert!(matches!(
            worker
                .command(Command::SetProxy("http://proxy.invalid:8080".into()), None)
                .unwrap(),
            Action::Restart
        ));
    }

    #[test]
    fn replay_keeps_edits_and_revokes_but_expiry_removes_the_row() {
        let archive = Archive::in_memory().unwrap();
        let frame = json!({"event":"messages","origin":"history","messages":[
            {"chat":CHAT,"id":"m1","fromMe":false,"kind":"text","text":"original","ts":100}
        ]});
        persist(&archive, &frame).unwrap();
        persist(&archive, &json!({"event":"edit","chat":CHAT,"id":"m1","text":"updated"})).unwrap();
        persist(&archive, &frame).unwrap();
        let row = archive.message(CHAT,"m1").unwrap().unwrap();
        assert!(row.edited);
        assert_eq!(row.content.summary(), "updated");
        persist(&archive, &json!({"event":"delete","reason":"revoke","chat":CHAT,"id":"m1"})).unwrap();
        persist(&archive, &frame).unwrap();
        assert!(matches!(archive.message(CHAT,"m1").unwrap().unwrap().content, crate::model::Content::Revoked));
        persist(&archive, &json!({"event":"delete","chat":CHAT,"id":"m1"})).unwrap();
        assert!(archive.message(CHAT,"m1").unwrap().is_none());
    }

    #[test]
    fn quiet_timeouts_do_not_interrupt_the_bridge_or_hide_expired_heartbeats() {
        let now = Instant::now();
        assert!(!Request::Quiet.keep_pending(now, now));
        assert!(Request::Quiet.keep_pending(now + REQUEST_TIMEOUT, now));
        assert!(Request::Ack.keep_pending(now, now));
        assert!(Request::Logout { remove: true }.keep_pending(now, now));
    }

    #[test]
    fn transfer_deadlines_do_not_extend_control_requests() {
        for method in ["sendFile", "download", "postStatus", "statusMedia"] {
            assert!(request_timeout(method) > REQUEST_TIMEOUT);
        }
        for method in ["hello", "ack", "connect", "send", "shutdown"] {
            assert_eq!(request_timeout(method), REQUEST_TIMEOUT);
        }
    }

    #[test]
    fn rpc_error_log_lines_name_method_and_sanitize_reason_without_payloads() {
        let reply = json!({
            "id": 7,
            "error": "download failed for 15550002222@s.whatsapp.net at https://mmg.whatsapp.net/v/t62?token=SECRET",
            "params": { "chat": "10000001@s.whatsapp.net", "text": "private message" },
            "ok": { "secret": "PRIVATE" },
        });
        let line = rpc_error_line("download", &reply).unwrap();
        assert_eq!(
            line,
            "bridge RPC download failed: download failed for [jid] at [url]"
        );
        for leaked in [
            "15550002222",
            "s.whatsapp.net",
            "https://",
            "SECRET",
            "10000001",
            "private message",
            "PRIVATE",
        ] {
            assert!(!line.contains(leaked), "{line}");
        }
        assert_eq!(rpc_error_line("send", &json!({ "ok": { "ts": 1 } })), None);
        assert_eq!(rpc_error_line("send", &json!({ "error": null })), None);
        assert_eq!(
            rpc_error_line("send", &json!({ "error": "" })).unwrap(),
            "bridge RPC send failed: operation failed"
        );
        assert_eq!(
            rpc_error_line("hello", &json!({ "error": "protocol 1 required" })).unwrap(),
            "bridge RPC hello failed: protocol 1 required"
        );
        assert_eq!(
            rpc_error_line("connect", &json!({ "error": "offline" })).unwrap(),
            "bridge RPC connect failed: offline"
        );
        assert_eq!(
            rpc_error_line("send", &json!({ "error": 12345 })).unwrap(),
            "bridge RPC send failed: operation failed"
        );
    }

    #[test]
    fn malformed_bridge_json_logs_only_length_and_category() {
        let line = "not json 15550002222@s.whatsapp.net SECRET";
        let error = serde_json::from_str::<Value>(line).unwrap_err();
        let logged = malformed_json_line(line, &error);
        assert_eq!(
            logged,
            format!(
                "malformed bridge JSON line (length {} bytes, category {:?})",
                line.len(),
                error.classify()
            )
        );
        assert!(logged.contains("Syntax"));
        for leaked in ["15550002222", "s.whatsapp.net", "SECRET", "not json"] {
            assert!(!logged.contains(leaked), "{logged}");
        }
    }

    #[test]
    fn durable_messages_update_the_archive_and_do_not_notify_on_replay() {
        let archive = Archive::in_memory().unwrap();
        let frame = json!({
            "event": "messages", "origin": "live", "seq": 4,
            "messages": [{ "chat": CHAT, "id": "fixture-text", "fromMe": false,
                           "kind": "text", "text": "Synthetic text", "status": 2, "ts": 123 }],
        });
        let events = persist(&archive, &frame).unwrap();
        assert_eq!(archive.chat(CHAT).unwrap().unwrap().unread, 1);
        assert_eq!(archive.messages(CHAT, None, 10).unwrap().len(), 1);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Event::Incoming { notify: true, .. }))
                .count(),
            1
        );
        // A new process or a cache eviction may no longer remember the row.
        let replay = persist(&archive, &frame).unwrap();
        assert!(
            !replay
                .iter()
                .any(|event| matches!(event, Event::Incoming { .. }))
        );
        assert_eq!(archive.chat(CHAT).unwrap().unwrap().unread, 1);
    }

    #[test]
    fn a_revealed_scheduled_message_survives_placeholder_backfill_and_notifies_once() {
        let archive = Archive::in_memory().unwrap();
        let placeholder = json!({
            "event": "messages", "origin": "live", "messages": [{
                "chat": CHAT, "id": "scheduled", "fromMe": false, "sender": CHAT,
                "kind": "unsupported", "text": "", "status": 3, "ts": 100
            }],
        });
        let initial = persist(&archive, &placeholder).unwrap();
        assert!(initial.iter().any(
            |event| matches!(event, Event::Incoming { notify: true, .. })
        ));
        assert_eq!(archive.chat(CHAT).unwrap().unwrap().unread, 1);
        assert_eq!(
            archive.chat(CHAT).unwrap().unwrap().last.unwrap().summary,
            "Message on your phone"
        );

        let removed = persist(
            &archive,
            &json!({"event": "delete", "reason": "placeholder", "chat": CHAT, "id": "scheduled"}),
        )
        .unwrap();
        assert!(removed.iter().any(|event| matches!(
            event,
            Event::MessageDeleted { chat, id } if chat == CHAT && id == "scheduled"
        )));
        assert!(removed.iter().any(|event| matches!(event, Event::ChatUpdated(_))));
        assert!(archive.message(CHAT, "scheduled").unwrap().is_none());
        assert!(!archive.message_removed(CHAT, "scheduled").unwrap());
        assert_eq!(archive.chat(CHAT).unwrap().unwrap().unread, 0);
        assert!(archive.chat(CHAT).unwrap().unwrap().last.is_none());

        let reveal = json!({
            "event": "messages", "origin": "live", "messages": [{
                "chat": CHAT, "id": "scheduled", "fromMe": false, "sender": CHAT,
                "senderName": "Sender", "kind": "text", "text": "Scheduled reveal",
                "status": 3, "ts": 200
            }],
        });
        let events = persist(&archive, &reveal).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Event::Incoming { notify: true, .. }))
                .count(),
            1
        );
        let message = archive.message(CHAT, "scheduled").unwrap().unwrap();
        assert_eq!(message.timestamp, 200);
        assert_eq!(message.content.summary(), "Scheduled reveal");
        let chat = archive.chat(CHAT).unwrap().unwrap();
        assert_eq!(chat.unread, 1);
        assert_eq!(chat.last.unwrap().summary, "Scheduled reveal");

        // A stale placeholder removal cannot remove the revealed message.
        let stale = persist(
            &archive,
            &json!({"event": "delete", "reason": "placeholder", "chat": CHAT, "id": "scheduled"}),
        )
        .unwrap();
        assert!(stale.is_empty());
        assert!(archive.message(CHAT, "scheduled").unwrap().is_some());
    }

    #[test]
    fn a_reveal_replaces_an_existing_legacy_placeholder_at_its_scheduled_time() {
        let archive = Archive::in_memory().unwrap();
        persist(
            &archive,
            &json!({
                "event": "messages", "origin": "live", "messages": [{
                    "chat": CHAT, "id": "scheduled", "fromMe": false, "sender": CHAT,
                    "kind": "unsupported", "text": "", "status": 3, "ts": 100
                }],
            }),
        )
        .unwrap();
        let events = persist(
            &archive,
            &json!({
                "event": "messages", "origin": "live", "messages": [{
                    "chat": CHAT, "id": "scheduled", "fromMe": false, "sender": CHAT,
                    "senderName": "Sender", "kind": "text", "text": "Revealed in place",
                    "status": 3, "ts": 250
                }],
            }),
        )
        .unwrap();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Incoming { .. })),
            "the earlier placeholder already stood for this message"
        );
        let message = archive.message(CHAT, "scheduled").unwrap().unwrap();
        assert_eq!(message.timestamp, 250);
        assert_eq!(message.content.summary(), "Revealed in place");
        let chat = archive.chat(CHAT).unwrap().unwrap();
        assert_eq!(chat.unread, 1);
        assert_eq!(chat.last.unwrap().summary, "Revealed in place");
    }

    #[test]
    fn sparse_chat_patches_preserve_the_saved_name_and_flags() {
        let archive = Archive::in_memory().unwrap();
        persist(&archive, &json!({
            "event": "chats", "chats": [{ "id": CHAT, "name": "Fixture", "archived": true, "pinned": true }],
        })).unwrap();
        persist(
            &archive,
            &json!({
                "event": "chats", "chats": [{ "id": CHAT, "unread": -1 }],
            }),
        )
        .unwrap();
        let chat = archive.chat(CHAT).unwrap().unwrap();
        assert_eq!(chat.name, "Fixture");
        assert!(chat.archived && chat.pinned && chat.marked_unread);
    }

    #[test]
    fn pins_keep_the_phone_order_however_they_arrive() {
        let archive = Archive::in_memory().unwrap();
        let (newer, older) = ("1@s.whatsapp.net", "2@g.us");
        let patch = |chat: Value| {
            persist(&archive, &json!({ "event": "chats", "chats": [chat] })).unwrap();
        };
        let pinned = || {
            [newer, older].map(|id| {
                let chat = archive.chat(id).unwrap().unwrap();
                (chat.pinned, chat.pinned_at)
            })
        };
        // An account linked earlier has these saved with the time they arrived.
        patch(json!({ "id": newer, "pinned": true }));
        patch(json!({ "id": older, "pinned": true }));
        patch(json!({ "id": newer, "pinned": true, "pinnedAt": 2_000 }));
        patch(json!({ "id": older, "pinned": true, "pinnedAt": 1_000 }));
        patch(json!({ "id": older, "ts": 50, "unread": 0 }));
        assert_eq!(pinned(), [(true, 2_000), (true, 1_000)]);

        // Pinning again moves it to the top, even from a phone whose clock is behind.
        patch(json!({ "id": older, "pinned": false }));
        assert_eq!(pinned()[1], (false, 0));
        patch(json!({ "id": older, "pinned": true, "pinnedAt": 3_000 }));
        assert_eq!(pinned(), [(true, 2_000), (true, 3_000)]);

        // So does pinning it here.
        archive.set_pinned(newer, true).unwrap();
        assert!(pinned()[0].1 > 3_000);
    }

    #[test]
    fn store_replacement_resets_the_replay_cursor() {
        let (events, _) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::default());
        assert_eq!(worker.resume_sequence("first").unwrap(), 0);
        worker.archive.set_meta(SEQUENCE_KEY, "42").unwrap();
        assert_eq!(worker.resume_sequence("first").unwrap(), 42);
        assert_eq!(worker.resume_sequence("replacement").unwrap(), 0);
    }

    #[test]
    fn removal_requires_a_successful_logout_for_a_bound_account() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui { events, waker: Waker::default() };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::default());
        worker.archive.set_meta(ACCOUNT_KEY, CHAT).unwrap();
        worker.archive.ensure_chat(CHAT, "Fixture").unwrap();
        assert!(matches!(worker.command(Command::RemoveAccount, None).unwrap(), Action::Continue));
        assert!(matches!(received.try_recv(), Ok(Event::Error(_))));
        for reply in [json!({}), json!({"error":"interrupted"}), json!({"ok":false}),
                      json!({"ok":null,"error":"refused"})] {
            let action = worker.response(Request::Logout { remove: true }, &reply).unwrap();
            assert!(matches!(action, Action::Continue));
            assert!(matches!(received.try_recv(), Ok(Event::Error(_))));
            assert!(worker.archive.chat(CHAT).unwrap().is_some());
            assert_eq!(worker.archive.meta(ACCOUNT_KEY).unwrap().as_deref(), Some(CHAT));
        }
        assert!(matches!(
            worker.response(Request::Logout { remove: true }, &json!({"ok":null})).unwrap(),
            Action::Remove
        ));
    }

    #[test]
    fn bridge_toasts_follow_a_locale_change() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::default());
        worker
            .command(Command::SetLocale(Locale::Dutch), None)
            .unwrap();
        worker.command(Command::Unlink, None).unwrap();
        assert!(matches!(
            received.try_recv().unwrap(),
            Event::Error(message) if message == "De verbindingsservice is niet beschikbaar. Maak opnieuw verbinding voordat je dit apparaat ontkoppelt."
        ));
    }

    #[test]
    fn malformed_send_replies_never_confirm_a_message() {
        let (events, _received) = std::sync::mpsc::channel();
        let ui = Ui { events, waker: Waker::default() };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.link = LinkStatus::Connected;
        for (i, reply) in [json!({"ok":null}), json!({"ok":{"ts":0}}),
            json!({"ok":{"ts":100},"error":"offline"})].iter().enumerate() {
            let id = format!("ambiguous-{i}");
            let message = json!({"chat":CHAT,"id":id,"kind":"text","text":"fixture","ts":99,"fromMe":true});
            worker.response(Request::Send(message, None), reply).unwrap();
            assert_eq!(worker.archive.message(CHAT, &id).unwrap().unwrap().status, Delivery::Failed);
            persist_status(&worker.archive, &json!({"updates":[{"chat":CHAT,"id":id,"status":2}]})).unwrap();
            assert_eq!(worker.archive.message(CHAT, &id).unwrap().unwrap().status, Delivery::Sent);
        }
    }

    #[test]
    fn send_requests_scope_duplicate_suppression_to_the_message_id() {
        for method in [
            "send",
            "sendFile",
            "sendContact",
            "sendPoll",
            "sendLocation",
            "replyInteractive",
            "postStatus",
        ] {
            let params = request_params(method, json!({"chat": CHAT, "id": "3EB0fixture"}));
            assert_eq!(params["clientId"].as_str(), Some("3EB0fixture"), "{method}");
            let explicit = request_params(
                method,
                json!({"chat": CHAT, "id": "3EB0fixture", "clientId": "kept"}),
            );
            assert_eq!(explicit["clientId"].as_str(), Some("kept"), "{method}");
            let missing = request_params(method, json!({"chat": CHAT}));
            assert!(missing.get("clientId").is_none(), "{method}");
            let numeric = request_params(method, json!({"chat": CHAT, "id": 7}));
            assert!(numeric.get("clientId").is_none(), "{method}");
        }
        // Methods whose RPC contract does not accept clientId keep their old
        // request shape even when they carry an id.
        for method in [
            "edit",
            "fetchHistory",
            "votePoll",
            "pollResults",
            "react",
            "forward",
            "star",
            "pin",
            "remove",
            "markPlayed",
            "statusMedia",
            "viewStatus",
            "saveContact",
        ] {
            let params = request_params(method, json!({"chat": CHAT, "id": "fixture"}));
            assert!(params.get("clientId").is_none(), "{method}");
        }
    }

    #[test]
    fn send_confirmations_require_a_positive_timestamp_and_no_error() {
        assert_eq!(
            confirmed_send_timestamp(&json!({"ok": {"ts": 12}})),
            Some(12)
        );
        for reply in [
            json!({"ok": null}),
            json!({"ok": {}}),
            json!({"ok": {"ts": 0}}),
            json!({"ok": {"ts": -1}}),
            json!({"error": "uncertain"}),
            json!({"ok": {"ts": 12}, "error": "offline"}),
            json!({"ok": {"ts": 12}, "error": null}),
        ] {
            assert_eq!(confirmed_send_timestamp(&reply), None, "{reply}");
        }
    }

    #[test]
    fn late_positive_acknowledgments_and_confirmations_recover_failed_sends_once() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.link = LinkStatus::Connected;

        let message = json!({
            "chat": CHAT, "id": "late-status", "kind": "text", "text": "fixture",
            "ts": 99, "fromMe": true, "sender": "10000002@s.whatsapp.net",
        });
        worker
            .response(
                Request::Send(message.clone(), None),
                &json!({"error": "uncertain"}),
            )
            .unwrap();
        let first: Vec<_> = received.try_iter().collect();
        assert_eq!(
            first
                .iter()
                .filter(|event| matches!(event, Event::Error(_)))
                .count(),
            1
        );
        assert_eq!(
            worker
                .archive
                .message(CHAT, "late-status")
                .unwrap()
                .unwrap()
                .status,
            Delivery::Failed
        );

        // A duplicate error reply changes nothing and does not repeat the toast.
        worker
            .response(Request::Send(message.clone(), None), &json!({"error": "uncertain"}))
            .unwrap();
        assert!(received.try_iter().next().is_none());

        // A scoped status-only acknowledgment recovers the row exactly once.
        let updates = persist_status(
            &worker.archive,
            &json!({"updates": [{"chat": CHAT, "id": "late-status", "status": 3}]}),
        )
        .unwrap();
        assert!(matches!(
            updates.as_slice(),
            [Event::MessageUpdated(row), Event::ChatUpdated(_)]
                if row.status == Delivery::Delivered && row.delivered_at.is_none()
        ));
        assert_eq!(
            worker
                .archive
                .message(CHAT, "late-status")
                .unwrap()
                .unwrap()
                .status,
            Delivery::Delivered
        );
        assert!(
            persist_status(
                &worker.archive,
                &json!({"updates": [{"chat": CHAT, "id": "late-status", "status": 3}]}),
            )
            .unwrap()
            .is_empty()
        );

        // A late duplicate error after recovery must not downgrade or toast.
        worker
            .response(Request::Send(message, None), &json!({"error": "uncertain"}))
            .unwrap();
        assert!(received.try_iter().next().is_none());
        assert_eq!(
            worker
                .archive
                .message(CHAT, "late-status")
                .unwrap()
                .unwrap()
                .status,
            Delivery::Delivered
        );

        let confirmed = json!({
            "chat": CHAT, "id": "late-confirm", "kind": "text", "text": "fixture",
            "ts": 99, "fromMe": true, "sender": "10000002@s.whatsapp.net",
        });
        worker
            .response(
                Request::Send(confirmed.clone(), None),
                &json!({"error": "uncertain"}),
            )
            .unwrap();
        let _: Vec<_> = received.try_iter().collect();
        worker
            .response(
                Request::Send(confirmed.clone(), None),
                &json!({"ok": {"ts": 123}}),
            )
            .unwrap();
        let recovered: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            recovered.as_slice(),
            [Event::MessageUpdated(row), Event::ChatUpdated(_)]
                if row.status == Delivery::Sent && row.timestamp == 123
        ));
        assert!(!recovered.iter().any(|event| matches!(event, Event::Error(_))));
        worker
            .response(Request::Send(confirmed.clone(), None), &json!({"ok": {"ts": 123}}))
            .unwrap();
        assert!(received.try_iter().next().is_none());
        worker
            .response(Request::Send(confirmed, None), &json!({"error": "uncertain"}))
            .unwrap();
        assert!(received.try_iter().next().is_none());
        assert_eq!(
            worker
                .archive
                .message(CHAT, "late-confirm")
                .unwrap()
                .unwrap()
                .status,
            Delivery::Sent
        );
    }

    #[test]
    fn echoed_pending_send_fails_on_error_and_recovers_on_late_status() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.link = LinkStatus::Connected;
        persist(
            &worker.archive,
            &json!({
                "event": "messages", "origin": "live", "messages": [{
                    "chat": CHAT, "id": "echo-pending", "kind": "text", "text": "fixture",
                    "ts": 99, "fromMe": true, "sender": "10000002@s.whatsapp.net", "status": 1,
                }],
            }),
        )
        .unwrap();
        let _: Vec<_> = received.try_iter().collect();
        let message = json!({
            "chat": CHAT, "id": "echo-pending", "kind": "text", "text": "fixture",
            "ts": 99, "fromMe": true, "sender": "10000002@s.whatsapp.net",
        });
        worker
            .response(Request::Send(message, None), &json!({"error": "uncertain"}))
            .unwrap();
        let transitioned: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            transitioned.as_slice(),
            [Event::MessageUpdated(row), Event::ChatUpdated(_), Event::Error(_)]
                if row.status == Delivery::Failed
        ));
        let updates = persist_status(
            &worker.archive,
            &json!({"updates": [{"chat": CHAT, "id": "echo-pending", "status": 2}]}),
        )
        .unwrap();
        assert!(matches!(
            updates.as_slice(),
            [Event::MessageUpdated(row), Event::ChatUpdated(_)]
                if row.status == Delivery::Sent
        ));
    }

    #[test]
    fn only_scoped_positive_acknowledgments_recover_failed_outgoing_rows() {
        let archive = Archive::in_memory().unwrap();
        persist(
            &archive,
            &json!({
                "event": "messages", "origin": "live", "messages": [{
                    "chat": CHAT, "id": "failed", "fromMe": true, "kind": "text",
                    "text": "fixture", "ts": 10, "status": 0,
                }],
            }),
        )
        .unwrap();
        assert_eq!(
            archive.message(CHAT, "failed").unwrap().unwrap().status,
            Delivery::Failed
        );
        for invalid in [Delivery::None, Delivery::Pending, Delivery::Failed] {
            assert!(!archive.recover_outgoing_status(CHAT, "failed", invalid).unwrap());
        }
        assert!(
            !archive
                .recover_outgoing_status("10000009@s.whatsapp.net", "failed", Delivery::Sent)
                .unwrap()
        );
        assert!(!archive.recover_outgoing_status(CHAT, "missing", Delivery::Sent).unwrap());
        assert_eq!(
            archive.message(CHAT, "failed").unwrap().unwrap().status,
            Delivery::Failed
        );
        assert!(archive.recover_outgoing_status(CHAT, "failed", Delivery::Read).unwrap());
        assert_eq!(
            archive.message(CHAT, "failed").unwrap().unwrap().status,
            Delivery::Read
        );
        assert!(!archive.recover_outgoing_status(CHAT, "failed", Delivery::Delivered).unwrap());
        assert_eq!(
            archive.message(CHAT, "failed").unwrap().unwrap().status,
            Delivery::Read
        );
    }

    #[test]
    fn mention_everyone_refusal_restores_the_text_draft_without_a_failed_row() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.link = LinkStatus::Connected;
        let target = ReplyTarget::from("quoted-fixture");
        let message = json!({"chat": CHAT, "id": "everyone", "text": "@all fixture", "ts": 99});
        worker
            .response(
                Request::Send(message, Some(target.clone())),
                &json!({"error": "mention everyone unavailable"}),
            )
            .unwrap();
        let events: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            events.as_slice(),
            [Event::SendRefused {
                chat, quoting: Some(quote), unsent: Unsent::Text(text),
                reason: Refusal::Unavailable, ..
            }] if chat == CHAT && quote == &target && text == "@all fixture"
        ));
        assert!(worker.archive.message(CHAT, "everyone").unwrap().is_none());
    }

    #[test]
    fn missing_bridge_quote_restores_original_reply_without_a_failed_duplicate() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        let target = ReplyTarget::from("missing");
        let message = json!({"chat":CHAT, "id":"reply", "text":"draft"});
        worker
            .response(
                Request::Send(message, Some(target.clone())),
                &json!({"error":"quote not found"}),
            )
            .unwrap();
        assert!(matches!(received.try_recv().unwrap(), Event::SendRefused {
            quoting: Some(quote), unsent: Unsent::Text(text), reason: Refusal::QuoteUnavailable, ..
        } if quote == target && text == "draft"));
        assert!(worker.archive.message(CHAT, "reply").unwrap().is_none());
    }

    #[test]
    fn unsupported_file_send_returns_only_the_refused_draft() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        let target = ReplyTarget::from("quoted-message");
        let path = PathBuf::from("fixture.jpg");
        worker
            .command(
                Command::SendFiles {
                    chat: CHAT.into(),
                    paths: vec![path.clone()],
                    documents: false,
                    view_once: true,
                    caption: Some("fixture caption".into()),
                    mentions: Vec::new(),
                    quoting: Some(target.clone()),
                },
                None,
            )
            .unwrap();
        let events: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            events.as_slice(),
            [Event::SendRefused { chat, quoting: Some(quote),
                unsent: Unsent::Files { paths, documents: false, view_once: true, caption: Some(caption) },
                reason: Refusal::Unavailable }]
                if chat == CHAT && quote == &target && paths.as_slice() == std::slice::from_ref(&path)
                    && caption == "fixture caption"
        ));
    }

    #[test]
    fn unsupported_cache_clear_returns_a_failure_for_the_request() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::Dutch);
        worker
            .command(Command::ClearMediaCache { token: 7 }, None)
            .unwrap();
        let events: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            events.as_slice(),
            [Event::StorageClearFailed { token: 7, error }]
                if error == "Deze actie is niet beschikbaar in deze versie van whats-rs."
        ));
    }

    #[test]
    fn refusal_unwinds_an_optimistic_chat_change_and_a_pending_status() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.archive.ensure_chat(CHAT, "Fixture").unwrap();
        worker
            .command(Command::SetLocked(CHAT.into(), true), None)
            .unwrap();
        worker
            .command(
                Command::SendStatusText {
                    attempt: 17,
                    text: "synthetic status".into(),
                    background: 0,
                },
                None,
            )
            .unwrap();
        let events: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            events.as_slice(),
            [Event::ChatUpdated(chat), Event::Error(_), Event::StatusFailed { attempt: 17, error }]
                if chat.id == CHAT && !chat.locked && !error.is_empty()
        ));
    }

    #[test]
    fn automatic_requests_do_not_toast_but_manual_download_gets_feedback() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        let download = |manual| Command::Download {
            manual,
            card: Some(0),
            chat: CHAT.into(),
            message: "fixture".into(),
        };
        for command in [
            Command::FetchAvatar {
                id: CHAT.into(),
                full: true,
                force: false,
            },
            Command::FetchAccountPrivacy,
            Command::RefreshCommunities,
            Command::FetchOlder {
                chat: CHAT.into(),
                explicit: false,
            },
            Command::SetPreferredDevices(Default::default()),
            download(false),
        ] {
            worker.command(command, None).unwrap();
        }
        let quiet: Vec<_> = received.try_iter().collect();
        assert!(quiet.iter().all(|event| !matches!(event, Event::Error(_))));
        assert!(quiet.iter().any(|event| matches!(
            event,
            Event::Media {
                card: Some(0),
                result: Err(_),
                ..
            }
        )));
        assert!(quiet.iter().any(|event| matches!(
            event,
            Event::OlderFetched {
                more: false,
                silent: false,
                ..
            }
        )));

        worker.command(download(true), None).unwrap();
        let manual: Vec<_> = received.try_iter().collect();
        assert!(matches!(
            manual.as_slice(),
            [Event::Media { result: Err(_), .. }, Event::Error(_)]
        ));
    }

    #[test]
    fn group_typing_remembers_its_sender_until_the_link_is_reset() {
        const GROUP: &str = "10000000@g.us";
        let (events, _) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::default());
        worker.set_account("10000002@s.whatsapp.net").unwrap();
        let start = json!({
            "event": "presence", "chat": GROUP, "participant": CHAT, "online": true, "typing": true,
        });
        let stop = json!({
            "event": "presence", "chat": GROUP, "online": false, "typing": false,
        });
        let clears_sender = |event: &Event| matches!(event, Event::Typing { sender, activity: None, .. } if sender == CHAT);
        worker.mapping.events(&start);
        assert!(worker.mapping.events(&stop).iter().any(clears_sender));
        worker.mapping.events(&start);
        worker.logged_out().unwrap();
        worker.set_account("10000003@s.whatsapp.net").unwrap();
        assert!(!worker.mapping.events(&stop).iter().any(clears_sender));
    }

    #[test]
    fn direct_receipt_before_message_is_settled_once_in_the_archive() {
        let archive = Archive::in_memory().unwrap();
        persist(&archive, &json!({
            "event": "receipts",
            "updates": [{ "chat": CHAT, "id": "sent", "person": CHAT, "delivered": 11, "read": 12 }],
        })).unwrap();
        // A service restart or cache eviction between the two frames must
        // preserve the receipt, independently of the mapping's live state.
        persist(
            &archive,
            &json!({
                "event": "messages", "origin": "history",
                "messages": [{ "chat": CHAT, "id": "sent", "fromMe": true,
                               "kind": "text", "text": "Fixture", "status": 2, "ts": 10 }],
            }),
        )
        .unwrap();
        let row = archive.message(CHAT, "sent").unwrap().unwrap();
        assert_eq!(row.status, Delivery::Read);
        assert_eq!(row.delivered_at, Some(11));
        assert_eq!(row.read_at, Some(12));
        assert!(archive.receipts(CHAT, "sent").unwrap().is_empty());
    }

    #[test]
    fn direct_status_frames_before_receipts_frame_keep_receipt_times() {
        let archive = Archive::in_memory().unwrap();
        persist(
            &archive,
            &json!({
                "event": "messages", "origin": "live",
                "messages": [{ "chat": CHAT, "id": "sent", "fromMe": true,
                               "kind": "text", "text": "Fixture", "status": 2, "ts": 10 }],
            }),
        )
        .unwrap();
        // The bridge sends status-only frames before the timestamped receipt.
        persist(
            &archive,
            &json!({"event": "status", "updates": [{"chat": CHAT, "id": "sent", "status": 3}]}),
        )
        .unwrap();
        persist(
            &archive,
            &json!({"event": "status", "updates": [{"chat": CHAT, "id": "sent", "status": 4}]}),
        )
        .unwrap();
        let row = archive.message(CHAT, "sent").unwrap().unwrap();
        assert_eq!(row.status, Delivery::Read);
        assert_eq!(row.delivered_at, None, "a status frame has no receipt time");
        assert_eq!(row.read_at, None);
        let events = persist(
            &archive,
            &json!({
                "event": "receipts",
                "updates": [{ "chat": CHAT, "id": "sent", "person": CHAT,
                              "delivered": 11, "read": 12 }],
            }),
        )
        .unwrap();
        let row = archive.message(CHAT, "sent").unwrap().unwrap();
        assert_eq!(row.status, Delivery::Read);
        assert_eq!(row.delivered_at, Some(11));
        assert_eq!(row.read_at, Some(12));
        assert!(
            matches!(
                events.as_slice(),
                [Event::MessageUpdated(message), Event::ChatUpdated(_)]
                    if message.delivered_at == Some(11) && message.read_at == Some(12)
            ),
            "the timestamps must reach an open Message info: {events:?}"
        );
        let again = persist(
            &archive,
            &json!({
                "event": "receipts",
                "updates": [{ "chat": CHAT, "id": "sent", "person": CHAT,
                              "delivered": 11, "read": 12 }],
            }),
        )
        .unwrap();
        assert!(again.is_empty());
    }

    #[test]
    fn direct_receipts_frame_before_status_frames_keeps_receipt_times() {
        let archive = Archive::in_memory().unwrap();
        persist(
            &archive,
            &json!({
                "event": "messages", "origin": "live",
                "messages": [{ "chat": CHAT, "id": "sent", "fromMe": true,
                               "kind": "text", "text": "Fixture", "status": 2, "ts": 10 }],
            }),
        )
        .unwrap();
        let events = persist(
            &archive,
            &json!({
                "event": "receipts",
                "updates": [{ "chat": CHAT, "id": "sent", "person": CHAT,
                              "delivered": 11, "read": 12 }],
            }),
        )
        .unwrap();
        assert!(matches!(
            events.as_slice(),
            [Event::MessageUpdated(message), Event::ChatUpdated(_)]
                if message.status == Delivery::Read
                    && message.delivered_at == Some(11)
                    && message.read_at == Some(12)
        ));
        // Later status-only frames cannot regress the ticks or lose the times.
        assert!(
            persist(
                &archive,
                &json!({"event": "status", "updates": [{"chat": CHAT, "id": "sent", "status": 3}]}),
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            persist(
                &archive,
                &json!({"event": "status", "updates": [{"chat": CHAT, "id": "sent", "status": 4}]}),
            )
            .unwrap()
            .is_empty()
        );
        let row = archive.message(CHAT, "sent").unwrap().unwrap();
        assert_eq!(row.status, Delivery::Read);
        assert_eq!(row.delivered_at, Some(11));
        assert_eq!(row.read_at, Some(12));
    }

    #[test]
    fn group_receipt_frames_merge_in_one_archive_snapshot() {
        let archive = Archive::in_memory().unwrap();
        let group = "10000000@g.us";
        let receipt = |person, read| {
            json!({
                "event": "receipts",
                "updates": [{ "chat": group, "id": "sent", "person": person, "read": read }],
            })
        };
        persist(&archive, &receipt(CHAT, 11)).unwrap();
        let events = persist(&archive, &receipt("10000002@s.whatsapp.net", 12)).unwrap();
        let [Event::Receipts(receipts)] = events.as_slice() else {
            panic!("expected one merged group receipt snapshot");
        };
        assert_eq!(receipts.recipients.len(), 2);
        assert_eq!(receipts.recipients[0].read_at, Some(11));
        assert_eq!(receipts.recipients[1].read_at, Some(12));
    }

    #[tokio::test]
    async fn startup_gates_replay_and_connection_on_account_proof() {
        let node = PathBuf::from(if cfg!(windows) { "node.exe" } else { "node" });
        if std::process::Command::new(&node).arg("--version").output().is_err() {
            return;
        }
        let _lock = crate::proxy::PREVIEW_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::proxy::configure("");
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("proof.mjs");
        std::fs::write(&script, r#"
import { createInterface } from 'node:readline';
import { appendFileSync } from 'node:fs';
import { basename, join } from 'node:path';
const data = process.argv[2];
const mode = basename(data);
const owner = '10000002@s.whatsapp.net';
const other = '10000003@s.whatsapp.net';
const emit = value => process.stdout.write(JSON.stringify(value) + '\n');
createInterface({ input: process.stdin }).on('line', line => {
  const { id, method } = JSON.parse(line);
  appendFileSync(join(data, 'requests'), method + '\n');
  let ok = null;
  if (method === 'hello') {
    if (mode === 'hello-mismatch') {
      emit({ event: 'chats', seq: 1, chats: [{ id: '10000001@s.whatsapp.net', name: 'Wrong' }] });
    }
    ok = { protocol: 1, store: 'fixture-store', lockedChats: [],
           account: mode === 'fresh' ? null : [mode === 'hello-mismatch' ? other : owner] };
  } else if (method === 'connect') {
    if (mode === 'offline') emit({ event: 'connection', state: 'offline' });
    if (mode === 'fresh') {
      emit({ event: 'connection', state: 'pairing', qr: 'fixture-code' });
      emit({ event: 'connection', state: 'open', user: { id: owner } });
    }
    if (mode === 'open-missing') emit({ event: 'connection', state: 'open' });
    if (mode === 'open-mismatch') emit({ event: 'connection', state: 'open', user: { id: other } });
  }
  emit({ id, ok });
  if (method === 'shutdown') process.exit(0);
});
"#).unwrap();

        for mode in ["hello-mismatch", "open-missing", "open-mismatch", "offline", "fresh"] {
            let data = temp.path().join(mode);
            std::fs::create_dir(&data).unwrap();
            let config = Config { node: node.clone(), script: script.clone(), data: data.clone() };
            let (events, received) = std::sync::mpsc::channel();
            let ui = Ui { events, waker: Waker::default() };
            let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::default());
            let owner = "10000002@s.whatsapp.net";
            if mode != "fresh" {
                worker.archive.set_meta(STORE_KEY, "fixture-store").unwrap();
                assert!(worker.set_account(owner).unwrap());
                worker.archive.ensure_chat(CHAT, "Saved").unwrap();
            }
            let (send, mut commands) = mpsc::unbounded_channel();
            let drive = async {
                let mut published = false;
                let mut paired = false;
                loop {
                    for event in received.try_iter() {
                        match event {
                            Event::Chats(chats) => published |= chats.iter().any(|chat| chat.name == "Saved"),
                            Event::Link(LinkStatus::Unlinked { qr: Some(_), .. }) => paired = true,
                            Event::Link(link) => {
                                let finished = match link {
                                    LinkStatus::Failed(_) => {
                                        assert!(matches!(mode, "hello-mismatch" | "open-missing" | "open-mismatch"));
                                        assert_eq!(published, mode != "hello-mismatch");
                                        true
                                    }
                                    LinkStatus::Disconnected { .. } if mode == "offline" => {
                                        assert!(published);
                                        true
                                    }
                                    LinkStatus::Connected => {
                                        assert_eq!(mode, "fresh");
                                        assert!(paired);
                                        true
                                    }
                                    _ => false,
                                };
                                if finished {
                                    send.send(Command::Shutdown).unwrap();
                                    return;
                                }
                            }
                            _ => {}
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (action, ()) = timeout(Duration::from_secs(12), async {
                tokio::join!(worker.run(&config, &mut commands), drive)
            }).await.unwrap();
            assert!(matches!(action.unwrap(), Action::Stop));
            let requests = std::fs::read_to_string(data.join("requests")).unwrap();
            assert!(!requests.lines().any(|method| method == "ack"));
            assert_eq!(requests.lines().any(|method| method == "connect"), mode != "hello-mismatch");
            assert_eq!(worker.archive.meta(ACCOUNT_KEY).unwrap().as_deref(), Some(owner));
            if mode != "fresh" {
                assert_eq!(worker.archive.chat(CHAT).unwrap().unwrap().name, "Saved");
            }
        }
    }

    #[tokio::test]
    async fn startup_requires_matching_proxy_ack_before_replay_or_connect() {
        let node = PathBuf::from(if cfg!(windows) { "node.exe" } else { "node" });
        if std::process::Command::new(&node).arg("--version").output().is_err() {
            return;
        }
        let _lock = crate::proxy::PREVIEW_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        struct ResetPreview;
        impl Drop for ResetPreview {
            fn drop(&mut self) {
                crate::proxy::configure("");
            }
        }
        let _reset = ResetPreview;
        crate::proxy::configure("http://proxy.invalid:8080");
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("proxy.mjs");
        std::fs::write(&script, r#"
import { createInterface } from 'node:readline';
import { appendFileSync } from 'node:fs';
import { basename, join } from 'node:path';
const data = process.argv[2];
const mode = basename(data);
const owner = '10000002@s.whatsapp.net';
const emit = value => process.stdout.write(JSON.stringify(value) + '\n');
createInterface({ input: process.stdin }).on('line', line => {
  const { id, method, params } = JSON.parse(line);
  appendFileSync(join(data, 'requests'), JSON.stringify({
    method, seq: params?.seq ?? null, proxy: params?.proxy ?? null,
  }) + '\n');
  let ok = null;
  if (method === 'hello') {
    emit({ event: 'messages', seq: 1, origin: 'history', messages: [{
      chat: '10000001@s.whatsapp.net', id: 'replay-fixture', fromMe: false,
      ts: 10, kind: 'text', text: 'Synthetic replay', status: 2,
    }] });
    if (mode === 'error') {
      emit({ id, error: 'Preview proxy refused.' });
      return;
    }
    ok = { protocol: 1, store: 'fixture-store', lockedChats: [], account: [owner] };
    if (mode === 'match') ok.proxy = 'http-connect-v1';
    if (mode === 'wrong') ok.proxy = 'http-connect-v2';
  } else if (method === 'connect') {
    emit({ event: 'connection', state: 'open', user: { id: owner } });
  } else if (method === 'shutdown') {
    emit({ id, ok: null });
    process.exit(0);
    return;
  }
  emit({ id, ok });
});
"#).unwrap();

        for (mode, allowed) in [
            ("match", true),
            ("missing", false),
            ("wrong", false),
            ("error", false),
        ] {
            let data = temp.path().join(mode);
            std::fs::create_dir(&data).unwrap();
            let config = Config {
                node: node.clone(),
                script: script.clone(),
                data: data.clone(),
            };
            let (events, received) = std::sync::mpsc::channel();
            let ui = Ui {
                events,
                waker: Waker::default(),
            };
            let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
            let owner = "10000002@s.whatsapp.net";
            worker.archive.set_meta(STORE_KEY, "fixture-store").unwrap();
            assert!(worker.set_account(owner).unwrap());
            worker.archive.ensure_chat(CHAT, "Saved").unwrap();
            let (send, mut commands) = mpsc::unbounded_channel();
            let drive = async {
                loop {
                    for event in received.try_iter() {
                        match event {
                            Event::Link(status @ (LinkStatus::Connected | LinkStatus::Failed(_))) => {
                                send.send(Command::Shutdown).unwrap();
                                return status;
                            }
                            _ => {}
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (action, seen) = timeout(Duration::from_secs(12), async {
                tokio::join!(worker.run(&config, &mut commands), drive)
            })
            .await
            .unwrap();
            assert!(matches!(action.unwrap(), Action::Stop));
            if allowed {
                assert_eq!(seen, LinkStatus::Connected, "{mode}");
            } else {
                assert!(
                    matches!(&seen, LinkStatus::Failed(reason) if reason.contains("preview proxy")),
                    "{mode}: {seen:?}"
                );
            }
            let requests: Vec<Value> = std::fs::read_to_string(data.join("requests"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            let hello = requests
                .iter()
                .find(|row| row.get("method").and_then(Value::as_str) == Some("hello"))
                .unwrap();
            assert_eq!(
                hello["proxy"],
                json!({ "mode": "http-connect-v1", "endpoint": "http://proxy.invalid:8080" }),
                "{mode}"
            );
            assert_eq!(
                requests.iter().any(|row| {
                    row.get("method").and_then(Value::as_str) == Some("connect")
                }),
                allowed,
                "{mode}"
            );
            assert_eq!(
                requests.iter().any(|row| {
                    row.get("method").and_then(Value::as_str) == Some("ack")
                        && row.get("seq").and_then(Value::as_u64) == Some(1)
                }),
                allowed,
                "{mode}"
            );
            assert_eq!(
                worker.archive.message(CHAT, "replay-fixture").unwrap().is_some(),
                allowed,
                "{mode}"
            );
        }
    }

    #[tokio::test]
    async fn subprocess_replays_before_hello_sends_text_and_shuts_down_cleanly() {
        let node = PathBuf::from(if cfg!(windows) { "node.exe" } else { "node" });
        if std::process::Command::new(&node)
            .arg("--version")
            .output()
            .is_err()
        {
            return; // This synthetic subprocess requires a JS runtime on PATH.
        }
        let _lock = crate::proxy::PREVIEW_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::proxy::configure("");
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("fixture.mjs");
        std::fs::write(
            &script,
            r#"
import { createInterface } from 'node:readline';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
const emit = value => process.stdout.write(JSON.stringify(value) + '\n');
let acknowledged = false;
createInterface({ input: process.stdin }).on('line', line => {
  const { id, method, params } = JSON.parse(line);
  let ok = null;
  if (method === 'hello') {
    emit({ event: 'chats', seq: 1, chats: [{ id: '10000001@s.whatsapp.net', name: 'Fixture' }] });
    if (params.accountProof?.owner !== '10000002@s.whatsapp.net' ||
        params.accountProof?.store !== 'fixture-store') throw new Error('expected proof request');
    ok = { protocol: 1, store: 'fixture-store', lockedChats: [], account: ['10000002@s.whatsapp.net'] };
  } else if (method === 'ack') {
    acknowledged ||= params.seq === 1;
  } else if (method === 'connect') {
    emit({ event: 'connection', state: 'open', user: { id: '10000002@s.whatsapp.net' } });
    emit({ event: 'messages', seq: 2, origin: 'history', messages: [{
      chat: '10000001@s.whatsapp.net', id: 'incoming', fromMe: false,
      ts: 10, kind: 'text', text: 'Synthetic inbound', status: 2
    }] });
  } else if (method === 'send') {
    if (!params.id.startsWith('3EB0') || params.chat !== '10000001@s.whatsapp.net' ||
        params.text !== 'Synthetic outbound' || params.clientId !== params.id) throw new Error('unexpected send');
    ok = { ts: 11 };
  } else if (method === 'shutdown') {
    if (acknowledged) writeFileSync(join(process.argv[2], 'stopped'), 'ok');
    emit({ id, ok });
    process.exit(0);
    return;
  }
  emit({ id, ok });
});
"#,
        )
        .unwrap();
        let config = Config {
            node,
            script,
            data: temp.path().into(),
        };
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::default());
        worker.archive.set_meta(STORE_KEY, "fixture-store").unwrap();
        assert!(worker.set_account("10000002@s.whatsapp.net").unwrap());
        let (send, mut commands) = mpsc::unbounded_channel();
        let drive = async {
            loop {
                for event in received.try_iter() {
                    match event {
                        Event::Link(LinkStatus::Connected) => {
                            send.send(Command::SendText {
                                chat: CHAT.into(),
                                text: "Synthetic outbound".into(),
                                quoting: None,
                                mentions: Vec::new(),
                                preview: None,
                            })
                            .unwrap();
                        }
                        Event::Messages { messages, .. }
                            if messages.iter().any(|row| row.from_me) =>
                        {
                            send.send(Command::Shutdown).unwrap();
                            return;
                        }
                        _ => {}
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let (action, ()) = timeout(Duration::from_secs(12), async {
            tokio::join!(worker.run(&config, &mut commands), drive)
        })
        .await
        .unwrap();
        assert!(matches!(action.unwrap(), Action::Stop));
        assert_eq!(worker.archive.chat(CHAT).unwrap().unwrap().name, "Fixture");
        let messages = worker.archive.messages(CHAT, None, 10).unwrap();
        assert_eq!(messages.len(), 2);
        assert!(!messages[0].from_me && messages[1].from_me);
        assert_eq!(messages[1].timestamp, 11);
        assert_eq!(messages[1].status, Delivery::Sent);
        assert_eq!(
            std::fs::read_to_string(temp.path().join("stopped")).unwrap(),
            "ok"
        );
    }

    #[test]
    fn fresh_link_without_device_store_resets_call_log_state() {
        let (events, _) = std::sync::mpsc::channel();
        let ui = Ui { events, waker: Waker::default() };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.archive.set_meta(ACCOUNT_KEY, CHAT).unwrap();
        persist(&worker.archive, &json!({
            "event": "callHistory", "backfill": false,
            "entries": [{"id": "CALLRESET", "chat": "10000003@s.whatsapp.net",
                "source": "message", "ts": 100, "fromMe": false, "outcome": "answered"}],
        })).unwrap();
        worker.archive.clear_call_log(100).unwrap();
        assert!(worker.archive.call_log(10).unwrap().is_empty());
        let dir = tempfile::tempdir().unwrap();
        let mut dirs = crate::paths::AppDirs::under(&dir.path().join("p")).as_account();
        dirs.ensure().unwrap();
        worker.dirs = Some(dirs.clone());
        worker.fresh_call_log_reset().unwrap();
        assert_eq!(worker.archive.call_log(10).unwrap().len(), 1);
        assert!(worker.archive.meta("call_log_cleared_through").unwrap().is_none());

        worker.archive.clear_call_log(100).unwrap();
        std::fs::write(dirs.session_db(), b"linked").unwrap();
        worker.fresh_call_log_reset().unwrap();
        assert!(worker.archive.call_log(10).unwrap().is_empty());
    }

    #[test]
    fn history_progress_clamps_and_finishes_syncing() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui { events, waker: Waker::default() };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.begin_syncing();
        assert!(worker.syncing);
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(true))));

        worker.history_progress(&json!({"event": "history", "progress": 42.9}));
        assert!(matches!(received.try_recv(), Ok(Event::SyncProgress(42))));
        assert!(worker.syncing);

        // A null progress frame shows the indeterminate state without a stale percent.
        worker.history_progress(&json!({"event": "history", "progress": null}));
        assert!(matches!(received.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        assert!(worker.syncing);

        worker.history_progress(&json!({"event": "history", "progress": 150}));
        assert!(matches!(received.try_recv(), Ok(Event::SyncProgress(100))));
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(false))));
        assert!(!worker.syncing);
        assert!(worker.sync_deadline.is_none());

        worker.history_progress(&json!({"event": "history", "progress": -4}));
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(true))));
        assert!(matches!(received.try_recv(), Ok(Event::SyncProgress(0))));
        assert!(worker.syncing);
    }

    #[test]
    fn chats_snapshot_ends_indeterminate_sync_and_deadline_ends_empty_accounts() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui { events, waker: Waker::default() };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.begin_syncing();
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(true))));
        worker.history_progress(&json!({"event": "history", "progress": null}));
        worker.chats_snapshot(&json!({"event": "chats", "chats": []}));
        assert!(worker.syncing);
        worker.chats_snapshot(&json!({"event": "chats", "chats": [{"id": CHAT, "name": "Fixture"}]}));
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(false))));
        assert!(!worker.syncing);

        // With numeric progress, a chats snapshot does not claim completion;
        // the quiet deadline still ends a sync whose 100% frame never arrives.
        worker.begin_syncing();
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(true))));
        worker.history_progress(&json!({"event": "history", "progress": 40}));
        assert!(matches!(received.try_recv(), Ok(Event::SyncProgress(40))));
        worker.chats_snapshot(&json!({"event": "chats", "chats": [{"id": CHAT}]}));
        assert!(worker.syncing);
        assert!(worker.sync_deadline.is_some());
        worker.sync_deadline = Some(Instant::now());
        worker.sync_tick();
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(false))));
        assert!(!worker.syncing);
        assert!(worker.sync_deadline.is_none());
    }

    #[test]
    fn disconnecting_clears_history_sync() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui { events, waker: Waker::default() };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.begin_syncing();
        assert!(matches!(received.try_recv(), Ok(Event::Syncing(true))));
        worker.link(LinkStatus::Disconnected { reason: "fixture".into() });
        let mut cleared = false;
        while let Ok(event) = received.try_recv() {
            if matches!(event, Event::Syncing(false)) {
                cleared = true;
            }
        }
        assert!(cleared);
        assert!(!worker.syncing);
        assert!(worker.sync_deadline.is_none());
    }
}
