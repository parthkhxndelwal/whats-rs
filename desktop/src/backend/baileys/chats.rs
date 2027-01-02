//! Chat actions acknowledged by the bridge before they change the archive.

use std::collections::HashSet;

use super::*;
use crate::backend::{ArchiveFailure, LocalClearBoundary};
use crate::blocking::{self, Blocklist, Failure};

const BLOCKLIST_KEY: &str = "baileys_blocklist";
const KEEP_ARCHIVED_KEY: &str = "baileys_keep_chats_archived";
const MUTE_FOREVER: i64 = 9_007_199_254_740_991;

pub(super) enum Pending {
    Modify {
        chat: String,
        change: Change,
        at: i64,
    },
    Block {
        chat: String,
        blocked: bool,
    },
    FetchBlocklist,
    Disappearing {
        chat: String,
        seconds: u32,
        at: i64,
    },
    Leave {
        chat: String,
        archive: bool,
    },
    Delete {
        chat: String,
    },
    PrepareClear {
        chat: String,
        request: u64,
        boundary: LocalClearBoundary,
    },
    Clear {
        chat: String,
    },
}

impl Pending {
    /// A leave and an archive are separate RPCs. Archive only after the leave
    /// succeeded; a refused archive must not undo the confirmed leave.
    pub(super) fn follow_up(&self, value: &Value) -> Option<Command> {
        match self {
            Self::Leave {
                chat,
                archive: true,
            } if accepted(value) => Some(Command::SetArchived(chat.clone(), true)),
            _ => None,
        }
    }
}

pub(super) enum Change {
    Mute(Option<i64>),
    Archive(bool),
    Pin(bool),
    Unread,
}

impl Change {
    fn params(&self, chat: &str) -> Value {
        match self {
            Self::Mute(until) => json!({
                "chat": chat,
                "mutedUntil": match until {
                    None => 0,
                    Some(0) => MUTE_FOREVER,
                    Some(until) => *until,
                }
            }),
            Self::Archive(archived) => json!({ "chat": chat, "archived": archived }),
            Self::Pin(pinned) => json!({ "chat": chat, "pinned": pinned }),
            Self::Unread => json!({ "chat": chat, "markRead": false }),
        }
    }

    fn save(self, archive: &Archive, chat: &str, at: i64) -> crate::archive::Result<()> {
        match self {
            Self::Mute(until) => archive.set_muted_at(chat, until, at),
            Self::Archive(archived) => archive.set_archived_at(chat, archived, at),
            Self::Pin(pinned) => archive.set_pinned_at(chat, pinned, at),
            Self::Unread => {
                // New messages received during the RPC already make this chat
                // unread. Keep their count instead of replacing it with a mark.
                if archive.chat(chat)?.is_some_and(|row| row.unread == 0) {
                    archive.set_marked_unread(chat, true)?;
                }
                Ok(())
            }
        }
    }

    fn failure(&self, w: &Worker<'_>) {
        if let Self::Archive(archived) = self {
            w.ui.emit(Event::ArchiveFailed {
                archived: *archived,
                failure: ArchiveFailure::Sync,
            });
        } else {
            let message = match self {
                Self::Mute(_) => "Could not change this chat's mute setting.",
                Self::Pin(_) => "Could not change this chat's pin.",
                _ => "Could not mark this chat as unread.",
            };
            w.ui.emit(Event::Error(gettext(w.locale, message).into_owned()));
        }
    }
}

/// Handle saved preferences and offline chat commands before connected dispatch.
pub(super) fn local_command(
    w: &mut Worker<'_>,
    connected: bool,
    cmd: Command,
) -> crate::archive::Result<Option<Command>> {
    match cmd {
        Command::SetKeepChatsArchived(keep) => {
            w.archive
                .set_meta(KEEP_ARCHIVED_KEY, if keep { "1" } else { "0" })?;
        }
        Command::FetchBlocklist if !connected => {
            w.ui.emit(blocklist_event(blocklist(&w.archive)?, None));
        }
        Command::SetBlocked { .. } if !connected => {
            w.ui.emit(blocklist_event(
                blocklist(&w.archive)?,
                Some(Failure::Offline),
            ));
        }
        Command::SetArchived(chat, archived) if !connected => {
            refuse_archive(w, &chat, archived, ArchiveFailure::Offline)?;
        }
        Command::PrepareLocalClear { chat, request } if !connected => {
            let boundary = local_clear_boundary(&w.archive, &chat, None)?;
            w.ui.emit(Event::LocalClearPrepared {
                chat,
                request,
                boundary,
                synced: false,
            });
        }
        Command::ClearChatLocal { chat, boundary, synced: false } => {
            clear_chat_local(w, &chat, boundary)?;
        }
        Command::ClearChatLocal { synced: true, .. } if !connected => clear_failed(w),
        cmd => return Ok(Some(cmd)),
    }
    Ok(None)
}

fn clear_failed(w: &Worker<'_>) {
    w.ui.emit(Event::Error(
        gettext(w.locale, "Could not confirm that WhatsApp cleared this chat.").into_owned(),
    ));
}

fn synced_clear_anchor(
    archive: &Archive,
    chat: &str,
    boundary: &LocalClearBoundary,
) -> crate::archive::Result<Option<Value>> {
    if !is_clear_chat(chat) {
        return Ok(None);
    }
    for (id, timestamp) in &boundary.messages {
        if *timestamp != boundary.through {
            break;
        }
        if archive.message(chat, id)?.is_some_and(|row| {
            !matches!(row.status, Delivery::Pending | Delivery::Failed)
        }) {
            return Ok(Some(json!({ "chat": chat, "id": id, "ts": timestamp })));
        }
    }
    Ok(None)
}

fn is_clear_chat(chat: &str) -> bool {
    chat.split_once('@').is_some_and(|(user, server)| {
        !user.is_empty() && matches!(server, "s.whatsapp.net" | "lid" | "g.us")
    })
}

fn local_clear_boundary(
    archive: &Archive,
    chat: &str,
    through: Option<i64>,
) -> crate::archive::Result<Option<LocalClearBoundary>> {
    if archive.chat(chat)?.is_none_or(|row| row.locked) {
        return Ok(None);
    }
    let mut messages = Vec::new();
    let mut page = archive.messages(chat, None, PAGE_SIZE)?;
    let Some(through) = through.or_else(|| page.last().map(|row| row.timestamp)) else {
        return Ok(None);
    };
    if !(1..=now()).contains(&through) {
        return Ok(None);
    }
    loop {
        for row in page.iter().rev().filter(|row| row.timestamp <= through) {
            if row.status == Delivery::Pending {
                return Ok(None);
            }
            messages.push((row.id.clone(), row.timestamp));
        }
        if page.len() < PAGE_SIZE {
            break;
        }
        let oldest = &page[0];
        page = archive.messages(chat, Some((oldest.timestamp, &oldest.id)), PAGE_SIZE)?;
    }
    let stars = archive.starred_ids(chat)?;
    Ok(messages
        .iter()
        .any(|(id, _)| !stars.contains(id))
        .then_some(LocalClearBoundary { through, messages }))
}

fn clear_chat_local(
    w: &Worker<'_>,
    chat: &str,
    boundary: LocalClearBoundary,
) -> crate::archive::Result<()> {
    let archive = &w.archive;
    // A range of whole seconds cannot distinguish two arrivals in the same
    // second. Refuse a changed range instead of expanding what was approved.
    if local_clear_boundary(archive, chat, Some(boundary.through))?.as_ref() != Some(&boundary) {
        w.ui.emit(Event::Error(
            gettext(w.locale, "The saved messages changed. Open Clear Chat and try again.")
                .into_owned(),
        ));
        return Ok(());
    }

    let stars = archive.starred_ids(chat)?;
    let cleared: Vec<String> = boundary
        .messages
        .iter()
        .filter_map(|(id, _)| (!stars.contains(id)).then(|| id.as_str().to_owned()))
        .collect();
    archive.begin_batch()?;
    let removed = archive.clear_chat_through(chat, boundary.through, false)?;
    for (id, _) in boundary.messages {
        if !stars.contains(&id) {
            // The exact local tombstone also covers a bridge replay of this ID.
            archive.delete_message(chat, &id)?;
        }
    }
    archive.end_batch()?;
    if let Some(dirs) = &w.dirs {
        drop_local_clear_media(archive, &dirs.media_cache_dir(), &removed.media);
    }
    super::media::forget_removed(w, chat, &cleared);
    w.ui.emit(Event::ChatCleared {
        chat: chat.to_owned(),
        through: boundary.through,
        delete_starred: false,
        kept_starred: removed.kept_starred,
    });
    w.emit_chat(chat)?;
    w.ui.emit(Event::Pins {
        chat: chat.to_owned(),
        items: archive.chat_pins(chat, now())?,
    });
    w.ui.emit(Event::ChatSharedChanged(chat.to_owned()));
    Ok(())
}

fn drop_local_clear_media(archive: &Archive, cache: &Path, paths: &[PathBuf]) {
    use std::fs;
    use std::path::Component;

    fn plain(path: &Path) -> Option<fs::Metadata> {
        let meta = fs::symlink_metadata(path).ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
        (!meta.file_type().is_symlink()).then_some(meta)
    }

    let root = cache.join("baileys");
    if ![cache.parent(), Some(cache), Some(root.as_path())]
        .into_iter()
        .all(|dir| dir.and_then(plain).is_some_and(|meta| meta.is_dir()))
    {
        return;
    }
    let Ok(canonical) = root.canonicalize() else {
        return;
    };
    for path in paths {
        let Ok(relative) = path.strip_prefix(&root).or_else(|_| path.strip_prefix(&canonical))
        else {
            continue;
        };
        let mut components = relative.components();
        let (Some(Component::Normal(dir)), Some(Component::Normal(file)), None) =
            (components.next(), components.next(), components.next())
        else {
            continue;
        };
        if !dir.to_string_lossy().starts_with("download-")
            || file.to_string_lossy().starts_with('.')
            || !matches!(archive.file_in_use(path), Ok(false))
            || !matches!(archive.file_in_use(&root.join(relative)), Ok(false))
            || !matches!(archive.file_in_use(&canonical.join(relative)), Ok(false))
        {
            continue;
        }
        let dir = canonical.join(dir);
        let file = dir.join(file);
        if plain(&dir).is_some_and(|meta| meta.is_dir())
            && plain(&file).is_some_and(|meta| meta.is_file())
            && fs::remove_file(file).is_ok()
        {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// Called for a newly filed live or offline message before publishing its chat.
pub(super) fn unarchive_for_message(
    archive: &Archive,
    chat: &str,
    timestamp: i64,
) -> crate::archive::Result<()> {
    let unarchive = match archive.unarchive_chats()? {
        Some(unarchive) => unarchive,
        None => archive.meta(KEEP_ARCHIVED_KEY)?.as_deref() == Some("0"),
    };
    if unarchive && timestamp > 0 {
        archive.unarchive_for_message(chat, timestamp.saturating_mul(1000))?;
    }
    Ok(())
}

fn refuse_archive(
    w: &Worker<'_>,
    chat: &str,
    archived: bool,
    failure: ArchiveFailure,
) -> crate::archive::Result<()> {
    w.ui.emit(Event::ArchiveFailed { archived, failure });
    w.emit_chat(chat)
}

pub(super) fn command(
    w: &mut Worker<'_>,
    bridge: &mut Bridge,
    cmd: Command,
) -> crate::archive::Result<Option<Command>> {
    let at = timestamp().as_millis() as i64;
    let (chat, change) = match cmd {
        Command::PrepareLocalClear { chat, request } => {
            let boundary = local_clear_boundary(&w.archive, &chat, None)?;
            w.ui.emit(Event::LocalClearPrepared {
                chat: chat.clone(),
                request,
                boundary: boundary.clone(),
                synced: false,
            });
            if let Some(boundary) = boundary
                && let Some(anchor) = synced_clear_anchor(&w.archive, &chat, &boundary)?
            {
                bridge.ask(
                    "clearKeepStarredAvailable",
                    anchor,
                    Request::Chats(Box::new(Pending::PrepareClear { chat, request, boundary })),
                );
            }
            return Ok(None);
        }
        Command::ClearChatLocal { chat, boundary, synced: true } => {
            if local_clear_boundary(&w.archive, &chat, Some(boundary.through))?.as_ref()
                != Some(&boundary)
            {
                w.ui.emit(Event::Error(
                    gettext(w.locale, "The saved messages changed. Open Clear Chat and try again.")
                        .into_owned(),
                ));
                return Ok(None);
            }
            let Some(anchor) = synced_clear_anchor(&w.archive, &chat, &boundary)? else {
                clear_failed(w);
                return Ok(None);
            };
            if !bridge.pending.values().any(|(request, _)| {
                matches!(request, Request::Chats(pending)
                    if matches!(pending.as_ref(), Pending::Clear { chat: active } if *active == chat))
            }) {
                let scope: Vec<_> = boundary.messages.into_iter().map(|(id, _)| id).collect();
                let starred = w.archive.starred_ids(&chat)?;
                bridge.ask(
                    "clearKeepStarred",
                    json!({ "boundary": anchor, "scope": scope, "starred": starred }),
                    Request::Chats(Box::new(Pending::Clear { chat })),
                );
            }
            return Ok(None);
        }
        Command::SetMuted(chat, until) if ChatKind::from_id(&chat) != ChatKind::Broadcast => {
            (chat, Change::Mute(until))
        }
        Command::SetArchived(chat, archived) => {
            if ChatKind::from_id(&chat) == ChatKind::Broadcast {
                refuse_archive(w, &chat, archived, ArchiveFailure::Sync)?;
                return Ok(None);
            }
            if w.archive.chat(&chat)?.is_none() {
                refuse_archive(w, &chat, archived, ArchiveFailure::Read)?;
                return Ok(None);
            }
            (chat, Change::Archive(archived))
        }
        Command::SetPinned(chat, pinned) if ChatKind::from_id(&chat) != ChatKind::Broadcast => {
            (chat, Change::Pin(pinned))
        }
        Command::MarkUnread(chat) if ChatKind::from_id(&chat) != ChatKind::Broadcast => {
            if w.archive.chat(&chat)?.is_none_or(|row| row.unread > 0) {
                w.emit_chat(&chat)?;
                return Ok(None);
            }
            (chat, Change::Unread)
        }
        Command::FetchBlocklist => {
            let mut state = blocklist(&w.archive)?;
            state.pending = block_pending(bridge);
            state.loading = blocklist_loading(bridge);
            if !state.pending && !state.loading {
                state.loading = true;
                bridge.ask(
                    "fetchBlocklist",
                    json!({}),
                    Request::Chats(Box::new(Pending::FetchBlocklist)),
                );
            }
            w.ui.emit(blocklist_event(state, None));
            return Ok(None);
        }
        Command::SetBlocked { chat, blocked } => {
            let mut state = blocklist(&w.archive)?;
            state.pending = block_pending(bridge);
            state.loading = blocklist_loading(bridge);
            state.failed = state.ids.is_none() && !state.loading;
            if state.ids.is_none()
                || state.pending
                || state.loading
                || !blocking::eligible(&chat, w.me.as_deref(), None)
            {
                w.ui.emit(blocklist_event(state, Some(Failure::Refused)));
                return Ok(None);
            }
            state.pending = true;
            w.ui.emit(blocklist_event(state, None));
            bridge.ask(
                "block",
                json!({ "chat": chat, "blocked": blocked }),
                Request::Chats(Box::new(Pending::Block { chat, blocked })),
            );
            return Ok(None);
        }
        Command::SetDisappearingTimer { chat, seconds }
            if ChatKind::from_id(&chat) != ChatKind::Broadcast =>
        {
            w.ui.emit(Event::TimerSaving {
                chat: chat.clone(),
                saving: true,
            });
            bridge.ask(
                "disappearing",
                json!({ "chat": chat, "seconds": seconds }),
                Request::Chats(Box::new(Pending::Disappearing { chat, seconds, at })),
            );
            return Ok(None);
        }
        Command::LeaveGroup { chat, archive } if ChatKind::from_id(&chat) == ChatKind::Group => {
            bridge.ask(
                "leave",
                json!({ "chat": chat }),
                Request::Chats(Box::new(Pending::Leave { chat, archive })),
            );
            return Ok(None);
        }
        Command::DeleteChat(chat) if ChatKind::from_id(&chat) != ChatKind::Broadcast => {
            let Some(boundary) = w.archive.messages(&chat, None, 1)?.pop().filter(|row| {
                row.timestamp > 0 && !matches!(row.status, Delivery::Pending | Delivery::Failed)
            }) else {
                w.ui.emit(Event::Error(
                    gettext(w.locale, "Could not read this chat's messages. Try again")
                        .into_owned(),
                ));
                return Ok(None);
            };
            if !bridge.pending.values().any(|(request, _)| {
                matches!(request, Request::Chats(pending)
                    if matches!(pending.as_ref(), Pending::Delete { chat: active } if *active == chat))
            }) {
                bridge.ask(
                    "deleteChat",
                    json!({ "boundary": { "chat": chat, "id": boundary.id, "ts": boundary.timestamp } }),
                    Request::Chats(Box::new(Pending::Delete { chat })),
                );
            }
            return Ok(None);
        }
        Command::ClearChat(_) => {
            // The desktop promises to keep stars; the legacy RPC deletes them.
            w.ui.unavailable(w.locale);
            return Ok(None);
        }
        cmd => return Ok(Some(cmd)),
    };
    bridge.ask(
        "modify",
        change.params(&chat),
        Request::Chats(Box::new(Pending::Modify { chat, change, at })),
    );
    Ok(None)
}

pub(super) fn response(
    w: &mut Worker<'_>,
    pending: Pending,
    value: &Value,
) -> crate::archive::Result<()> {
    let success = accepted(value);
    match pending {
        Pending::Modify { chat, change, at } => {
            if success {
                let archived = match &change {
                    Change::Archive(archived) => Some(*archived),
                    _ => None,
                };
                if let Err(error) = change.save(&w.archive, &chat, at) {
                    if let Some(archived) = archived {
                        return refuse_archive(w, &chat, archived, ArchiveFailure::Write);
                    }
                    return Err(error);
                }
            } else {
                change.failure(w);
            }
            w.emit_chat(&chat)?;
        }
        Pending::Block { chat, blocked } => {
            let mut state = blocklist(&w.archive)?;
            let error = if success {
                if let Some(ids) = &mut state.ids {
                    set_blocked(ids, &chat, blocked);
                    save_blocklist(&w.archive, ids)?;
                }
                None
            } else {
                Some(Failure::Refused)
            };
            w.ui.emit(blocklist_event(state, error));
        }
        Pending::FetchBlocklist => {
            let mut state = blocklist(&w.archive)?;
            // The durable snapshot is the only writer. It may still be behind
            // older outbox events when this reply arrives.
            state.failed = !value["ok"]["chats"].is_array();
            w.ui.emit(blocklist_event(state, None));
        }
        Pending::Disappearing { chat, seconds, at } => {
            w.ui.emit(Event::TimerSaving {
                chat: chat.clone(),
                saving: false,
            });
            if success {
                w.archive.set_ephemeral(&chat, seconds, at / 1000)?;
            } else {
                w.ui.emit(Event::Error(
                    gettext(w.locale, "Could not change disappearing messages.").into_owned(),
                ));
            }
            w.emit_chat(&chat)?;
        }
        Pending::Leave { chat, .. } => {
            if success {
                if let Some(row) = w.archive.chat(&chat)? {
                    let mut participants = row.participants;
                    participants.retain(|id| Some(id.as_str()) != w.me.as_deref());
                    w.archive.begin_batch()?;
                    w.archive.set_group_info(&chat, None, &participants, true)?;
                    w.archive.set_left(&chat, true)?;
                    w.archive.end_batch()?;
                }
            } else {
                w.ui.emit(Event::Error(
                    gettext(w.locale, "Could not leave the group.").into_owned(),
                ));
            }
            w.emit_chat(&chat)?;
        }
        Pending::Delete { chat } => {
            // The durable per-message deletions, not this unbounded reply,
            // are the authority on which rows have gone.
            if !success {
                w.ui.emit(Event::Error(
                    gettext(
                        w.locale,
                        "The phone did not delete this chat. Try again when connected",
                    )
                    .into_owned(),
                ));
                w.emit_chat(&chat)?;
            }
        }
        Pending::PrepareClear { chat, request, boundary } => {
            if value["ok"].as_bool() == Some(true)
                && w.link.is_connected()
                && local_clear_boundary(&w.archive, &chat, Some(boundary.through))?.as_ref()
                    == Some(&boundary)
            {
                w.ui.emit(Event::LocalClearPrepared {
                    chat,
                    request,
                    boundary: Some(boundary),
                    synced: true,
                });
            }
        }
        Pending::Clear { .. } => {
            // The durable bounded event applies the removal.
            if !success {
                clear_failed(w);
            }
        }
    }
    Ok(())
}

fn accepted(value: &Value) -> bool {
    // Each chat mutation returns an explicit JSON null on success.
    value.get("ok") == Some(&Value::Null)
}

/// Select only rows covered by the authenticated bridge event. A clear
/// submitted from desktop carries its exact reviewed IDs, even if a message
/// with the same timestamp arrived before the RPC completed.
pub(super) fn clear_targets(
    archive: &Archive,
    value: &Value,
) -> crate::archive::Result<Option<(String, Vec<String>)>> {
    let (Some(chat), Some(through), Some(keep_starred)) = (
        value["chat"].as_str(),
        value["through"].as_i64(),
        value["keepStarred"].as_bool(),
    ) else {
        return Ok(None);
    };
    if !is_clear_chat(chat) || !(1..=now()).contains(&through) {
        return Ok(None);
    }
    let scope = if let Some(scope) = value.get("scope") {
        let Some(scope) = scope.as_array().and_then(|ids| {
            ids.iter().map(Value::as_str).collect::<Option<HashSet<_>>>()
        }) else {
            return Ok(None);
        };
        Some(scope)
    } else {
        None
    };
    let stars = if keep_starred { archive.starred_ids(chat)? } else { HashSet::new() };
    let mut ids = Vec::new();
    let mut page = archive.messages(chat, None, PAGE_SIZE)?;
    loop {
        ids.extend(page.iter().filter(|row| {
            (1..=through).contains(&row.timestamp)
                && !matches!(row.status, Delivery::Pending | Delivery::Failed)
                && !stars.contains(&row.id)
                && scope.as_ref().is_none_or(|scope| scope.contains(row.id.as_str()))
        }).map(|row| row.id.clone()));
        if page.len() < PAGE_SIZE {
            break;
        }
        let oldest = &page[0];
        page = archive.messages(chat, Some((oldest.timestamp, &oldest.id)), PAGE_SIZE)?;
    }
    Ok(Some((chat.to_owned(), ids)))
}

/// The caller commits these removals and the bridge sequence together.
pub(super) fn persist_chat_clear(
    archive: &Archive,
    value: &Value,
) -> crate::archive::Result<Vec<Event>> {
    let Some((chat, ids)) = clear_targets(archive, value)? else {
        return Ok(Vec::new());
    };
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    for id in &ids {
        archive.delete_message(&chat, id)?;
    }
    let mut output = vec![Event::SyncedChatCleared { chat: chat.clone(), ids }];
    if let Some(mut row) = archive.chat(&chat)? {
        let unread = archive.unread_incoming(&chat, row.unread)?.len() as u32;
        if unread != row.unread {
            archive.set_unread(&chat, unread)?;
            row.unread = unread;
        }
        output.push(Event::ChatUpdated(Box::new(row)));
    }
    output.push(Event::Pins {
        chat: chat.clone(),
        items: archive.chat_pins(&chat, now())?,
    });
    output.push(Event::ChatSharedChanged(chat));
    Ok(output)
}

/// The marker has no message range. Remove an empty conversation only;
/// individual deletion events identify the messages that WhatsApp removed.
pub(super) fn persist_chat_gone(
    archive: &Archive,
    chat: &str,
) -> crate::archive::Result<Option<Event>> {
    if !archive.messages(chat, None, 1)?.is_empty() {
        return Ok(archive
            .chat(chat)?
            .map(|row| Event::ChatUpdated(Box::new(row))));
    }
    let removed = archive.delete_chat(chat)?;
    Ok(removed
        .existed
        .then(|| Event::ChatRemoved { chat: chat.into() }))
}

/// Apply explicit phone settings even after request acknowledgments have
/// established a version in the archive.
pub(super) fn persist_flags(
    archive: &Archive,
    chat: &Chat,
    patch: &Value,
) -> crate::archive::Result<()> {
    let at = timestamp().as_millis() as i64;
    if patch["mutedUntil"].is_i64() {
        archive.set_muted_at(&chat.id, chat.muted_until, at)?;
    }
    if patch["archived"].is_boolean() {
        archive.set_archived_at(&chat.id, chat.archived, at)?;
    }
    if patch["pinned"].is_boolean() {
        archive.set_pinned_at(&chat.id, chat.pinned, at)?;
        if let Some(pinned_at) = patch["pinnedAt"].as_i64() {
            archive.set_pin_time(&chat.id, pinned_at)?;
        }
    }
    Ok(())
}

/// Called inside the durable bridge event transaction so advancing its cursor
/// cannot lose the confirmed blocklist.
pub(super) fn persist_blocklist(
    archive: &Archive,
    value: &Value,
) -> crate::archive::Result<Option<Event>> {
    let Some(rows) = value["chats"].as_array() else {
        return Ok(None);
    };
    let ids = match value["event"].as_str() {
        Some("blocklist") => rows
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| blocking::eligible(id, None, None))
            .map(str::to_owned)
            .collect(),
        Some("chats") => {
            let patches: Vec<_> = rows
                .iter()
                .filter_map(|row| Some((row["id"].as_str()?, row["blocked"].as_bool()?)))
                .filter(|(id, _)| blocking::eligible(id, None, None))
                .collect();
            if patches.is_empty() {
                return Ok(None);
            }
            let Some(mut ids) = blocklist(archive)?.ids else {
                // The bridge fetches a complete snapshot when it connects.
                return Ok(None);
            };
            for (id, blocked) in patches {
                set_blocked(&mut ids, id, blocked);
            }
            ids
        }
        _ => return Ok(None),
    };
    save_blocklist(archive, &ids)?;
    Ok(Some(blocklist_event(
        Blocklist {
            ids: Some(ids),
            ..Blocklist::default()
        },
        None,
    )))
}

pub(super) fn blocklist(archive: &Archive) -> crate::archive::Result<Blocklist> {
    Ok(Blocklist {
        ids: archive
            .meta(BLOCKLIST_KEY)?
            .and_then(|value| serde_json::from_str(&value).ok()),
        ..Blocklist::default()
    })
}

fn save_blocklist(archive: &Archive, ids: &HashSet<String>) -> crate::archive::Result<()> {
    archive.set_meta(BLOCKLIST_KEY, &json!(ids).to_string())
}

fn set_blocked(ids: &mut HashSet<String>, chat: &str, blocked: bool) {
    if blocked {
        ids.insert(chat.to_owned());
    } else {
        ids.remove(chat);
    }
}

fn blocklist_event(state: Blocklist, error: Option<Failure>) -> Event {
    Event::Blocklist { state, error }
}

fn block_pending(bridge: &Bridge) -> bool {
    bridge.pending.values().any(|(request, _)| {
        matches!(request, Request::Chats(pending) if matches!(pending.as_ref(), Pending::Block { .. }))
    })
}

fn blocklist_loading(bridge: &Bridge) -> bool {
    bridge.pending.values().any(|(request, _)| {
        matches!(request, Request::Chats(pending) if matches!(pending.as_ref(), Pending::FetchBlocklist))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = "15550002222@s.whatsapp.net";
    const GROUP: &str = "120363000000001@g.us";

    fn with_worker(test: impl FnOnce(&mut Worker<'_>, std::sync::mpsc::Receiver<Event>)) {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut worker = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        worker.archive.ensure_chat(CHAT, "Fixture").unwrap();
        test(&mut worker, received);
    }

    #[test]
    fn mute_encoding_distinguishes_off_forever_and_an_expiry() {
        for (until, wire) in [(None, 0), (Some(0), MUTE_FOREVER), (Some(12_345), 12_345)] {
            assert_eq!(
                Change::Mute(until).params(CHAT),
                json!({ "chat": CHAT, "mutedUntil": wire })
            );
        }
        assert_eq!(
            Change::Unread.params(CHAT),
            json!({ "chat": CHAT, "markRead": false })
        );
    }

    #[test]
    fn settings_wait_for_success_and_failures_restore_the_saved_chat() {
        with_worker(|worker, received| {
            for (change, reply) in [
                (Change::Mute(Some(0)), json!({ "ok": null })),
                (Change::Pin(true), json!({ "ok": null })),
                (Change::Archive(true), json!({ "ok": null })),
                (Change::Unread, json!({ "ok": null })),
                (Change::Pin(false), json!({ "ok": false })),
                (Change::Mute(None), json!({ "error": "fixture rejection" })),
            ] {
                response(
                    worker,
                    Pending::Modify {
                        chat: CHAT.into(),
                        change,
                        at: 1234,
                    },
                    &reply,
                )
                .unwrap();
            }
            let row = worker.archive.chat(CHAT).unwrap().unwrap();
            assert!(row.pinned && row.archived && row.marked_unread);
            assert_eq!(row.muted_until, Some(0));
            assert_eq!(row.pinned_at, 1234);
            assert!(received.try_iter().any(|event| matches!(
                event, Event::ChatUpdated(row) if row.pinned && row.muted_until == Some(0)
            )));

            let mut phone = row;
            phone.pinned = false;
            persist_flags(&worker.archive, &phone, &json!({ "pinned": false })).unwrap();
            let row = worker.archive.chat(CHAT).unwrap().unwrap();
            assert!(!row.pinned && row.archived);
            assert_eq!(row.muted_until, Some(0));
        });
    }

    #[test]
    fn block_changes_use_the_confirmed_list_and_a_failed_unblock_leaves_it_intact() {
        with_worker(|worker, received| {
            let snapshot = json!({ "event": "blocklist", "chats": [] });
            assert!(matches!(
                persist_blocklist(&worker.archive, &snapshot).unwrap(),
                Some(Event::Blocklist { state, .. }) if state.ids.is_some()
            ));
            response(
                worker,
                Pending::Block {
                    chat: CHAT.into(),
                    blocked: true,
                },
                &json!({ "ok": null }),
            )
            .unwrap();
            response(
                worker,
                Pending::Block {
                    chat: CHAT.into(),
                    blocked: false,
                },
                &json!({ "ok": false }),
            )
            .unwrap();
            assert!(received.try_iter().any(|event| matches!(
                event,
                Event::Blocklist { state, error: Some(Failure::Refused) }
                    if state.contains(CHAT) && !state.pending
            )));
            persist_blocklist(
                &worker.archive,
                &json!({ "event": "chats", "chats": [{ "id": CHAT, "blocked": false }] }),
            )
            .unwrap();
            assert!(!blocklist(&worker.archive).unwrap().contains(CHAT));
        });
    }

    #[test]
    fn blocklist_refresh_replaces_the_cache_and_offline_reads_use_it() {
        with_worker(|worker, received| {
            let previous = "15550003333@s.whatsapp.net";
            for chats in [json!([previous]), json!([CHAT])] {
                persist_blocklist(
                    &worker.archive,
                    &json!({ "event": "blocklist", "chats": chats }),
                )
                .unwrap();
            }
            response(worker, Pending::FetchBlocklist, &json!({ "ok": false })).unwrap();
            assert!(matches!(
                received.try_recv(),
                Ok(Event::Blocklist { state, .. })
                    if state.failed && state.contains(CHAT) && !state.contains(previous)
            ));
            assert!(
                local_command(worker, false, Command::FetchBlocklist)
                    .unwrap()
                    .is_none()
            );
            assert!(matches!(
                received.try_recv(),
                Ok(Event::Blocklist { state, error: None })
                    if state.contains(CHAT) && !state.loading
            ));
            assert!(
                local_command(worker, true, Command::FetchBlocklist)
                    .unwrap()
                    .is_some()
            );
        });
    }

    #[test]
    fn offline_archive_rolls_back_and_keep_archived_respects_the_message_boundary() {
        with_worker(|worker, received| {
            worker.archive.set_archived_at(CHAT, true, 2_000).unwrap();
            assert!(
                local_command(worker, false, Command::SetArchived(CHAT.into(), false))
                    .unwrap()
                    .is_none()
            );
            assert!(matches!(
                received.try_recv(),
                Ok(Event::ArchiveFailed {
                    archived: false,
                    failure: ArchiveFailure::Offline
                })
            ));
            assert!(matches!(received.try_recv(), Ok(Event::ChatUpdated(row)) if row.archived));
            unarchive_for_message(&worker.archive, CHAT, 3).unwrap();
            assert!(worker.archive.chat(CHAT).unwrap().unwrap().archived);

            assert!(
                local_command(worker, false, Command::SetKeepChatsArchived(false))
                    .unwrap()
                    .is_none()
            );
            unarchive_for_message(&worker.archive, CHAT, 2).unwrap();
            assert!(worker.archive.chat(CHAT).unwrap().unwrap().archived);
            unarchive_for_message(&worker.archive, CHAT, 3).unwrap();
            assert!(!worker.archive.chat(CHAT).unwrap().unwrap().archived);
        });
    }

    #[test]
    fn interrupted_timer_clears_saving_without_changing_the_expiration() {
        with_worker(|worker, received| {
            for (seconds, reply) in [(86_400, json!({ "ok": null })), (0, json!({ "ok": false }))] {
                response(
                    worker,
                    Pending::Disappearing {
                        chat: CHAT.into(),
                        seconds,
                        at: 1234,
                    },
                    &reply,
                )
                .unwrap();
            }
            assert_eq!(
                worker.archive.ephemeral_expiration(CHAT).unwrap(),
                Some(86_400)
            );
            assert_eq!(
                received
                    .try_iter()
                    .filter(|event| matches!(
                        event,
                        Event::TimerSaving { chat, saving: false } if chat == CHAT
                    ))
                    .count(),
                2,
            );
        });
    }

    #[test]
    fn leave_marks_membership_only_on_success_and_archives_as_a_follow_up() {
        with_worker(|worker, _| {
            worker.archive.ensure_chat(GROUP, "Fixture group").unwrap();
            for (reply, success) in [
                (json!({ "ok": false }), false),
                (json!({ "ok": null }), true),
            ] {
                let pending = Pending::Leave {
                    chat: GROUP.into(),
                    archive: true,
                };
                let follow_up = pending.follow_up(&reply);
                assert_eq!(
                    matches!(follow_up, Some(Command::SetArchived(chat, true)) if chat == GROUP),
                    success
                );
                response(worker, pending, &reply).unwrap();
                let row = worker.archive.chat(GROUP).unwrap().unwrap();
                assert_eq!(row.left, success);
                assert_eq!(row.read_only, success);
                assert!(!row.archived);
            }
        });
    }

    #[test]
    fn a_chat_gone_marker_leaves_unlisted_messages_intact() {
        with_worker(|worker, received| {
            persist(
                &worker.archive,
                &json!({
                    "event": "messages", "origin": "live", "messages": [
                        {"chat": CHAT, "id": "old", "kind": "text", "text": "old", "ts": 200, "fromMe": false},
                        {"chat": CHAT, "id": "new", "kind": "text", "text": "new", "ts": 200, "fromMe": false},
                    ]
                }),
            )
            .unwrap();
            response(
                worker,
                Pending::Delete { chat: CHAT.into() },
                &json!({ "ok": false }),
            )
            .unwrap();
            assert!(
                received
                    .try_iter()
                    .any(|event| matches!(event, Event::Error(_)))
            );
            assert_eq!(worker.archive.messages(CHAT, None, 10).unwrap().len(), 2);
            worker.archive.delete_message(CHAT, "old").unwrap();
            assert!(matches!(
                persist_chat_gone(&worker.archive, CHAT).unwrap(),
                Some(Event::ChatUpdated(_))
            ));
            assert!(worker.archive.message(CHAT, "new").unwrap().is_some());
            worker.archive.delete_message(CHAT, "new").unwrap();
            assert!(matches!(
                persist_chat_gone(&worker.archive, CHAT).unwrap(),
                Some(Event::ChatRemoved { chat }) if chat == CHAT
            ));
        });
    }

    #[test]
    fn local_clear_preserves_stars_newer_messages_and_shared_or_external_media() {
        with_worker(|worker, _| {
            let root = tempfile::tempdir().unwrap();
            let dirs = crate::paths::AppDirs::under(root.path()).as_account();
            dirs.ensure().unwrap();
            let media = dirs.media_cache_dir().join("baileys").join("download-fixture");
            std::fs::create_dir_all(&media).unwrap();
            let discarded = media.join("discarded.jpg");
            let shared = media.join("shared.jpg");
            let external = root.path().join("saved.jpg");
            for path in [&discarded, &shared, &external] {
                std::fs::write(path, b"fixture").unwrap();
            }
            worker.dirs = Some(dirs);
            let rows = |rows| {
                json!({ "event": "messages", "origin": "history", "messages": rows })
            };
            persist(
                &worker.archive,
                &rows(json!([
                    { "chat": CHAT, "id": "discarded", "ts": 1, "kind": "image", "fromMe": false, "text": "" },
                    { "chat": CHAT, "id": "also-shared", "ts": 2, "kind": "image", "fromMe": false, "text": "" },
                    { "chat": CHAT, "id": "external", "ts": 3, "kind": "image", "fromMe": false, "text": "" },
                    { "chat": CHAT, "id": "star", "ts": 4, "kind": "image", "fromMe": false, "text": "" },
                ])),
            )
            .unwrap();
            for (id, path) in [
                ("discarded", &discarded),
                ("also-shared", &shared),
                ("external", &external),
                ("star", &shared),
            ] {
                assert!(worker.archive.set_media_path(CHAT, id, path).unwrap().is_some());
            }
            worker.archive.star(CHAT, "star", 4).unwrap();
            let boundary = local_clear_boundary(&worker.archive, CHAT, None).unwrap().unwrap();
            persist(
                &worker.archive,
                &rows(json!([{ "chat": CHAT, "id": "later", "ts": 5, "kind": "text", "fromMe": false, "text": "later" }])),
            )
            .unwrap();
            clear_chat_local(worker, CHAT, boundary).unwrap();
            let ids: Vec<_> = worker.archive.messages(CHAT, None, 10).unwrap()
                .into_iter().map(|row| row.id).collect();
            assert_eq!(ids, ["star", "later"]);
            assert!(worker.archive.message_removed(CHAT, "discarded").unwrap());
            assert!(!discarded.exists());
            assert!(shared.exists() && external.exists());
        });
    }

    #[test]
    fn local_clear_refuses_an_arrival_in_the_confirmed_second() {
        with_worker(|worker, received| {
            for id in ["confirmed", "later"] {
                persist(
                    &worker.archive,
                    &json!({
                        "event": "messages", "origin": "live",
                        "messages": [{"chat": CHAT, "id": id, "kind": "text", "ts": 100, "text": id, "fromMe": false}]
                    }),
                )
                .unwrap();
                if id == "confirmed" {
                    continue;
                }
                let stale = LocalClearBoundary {
                    through: 100,
                    messages: vec![("confirmed".into(), 100)],
                };
                clear_chat_local(worker, CHAT, stale).unwrap();
            }
            assert_eq!(worker.archive.messages(CHAT, None, 10).unwrap().len(), 2);
            assert!(matches!(received.try_recv(), Ok(Event::Error(_))));
            assert!(worker.archive.removal_point(CHAT).unwrap().is_none());
        });
    }

    #[test]
    fn synced_clear_preserves_a_star_and_arrivals_outside_the_reviewed_ids() {
        with_worker(|worker, _| {
            let archive = &worker.archive;
            for (id, ts) in [("old", 1), ("star", 2), ("same-second", 2), ("new", 3)] {
                persist(
                    archive,
                    &json!({
                        "event": "messages", "origin": "live",
                        "messages": [{"chat": CHAT, "id": id, "kind": "text", "ts": ts, "text": id, "fromMe": false}]
                    }),
                ).unwrap();
            }
            archive.star(CHAT, "star", 2).unwrap();
            let clear = json!({
                "event": "chatClearRange", "chat": CHAT, "through": 2,
                "keepStarred": true, "scope": ["old", "star"]
            });
            let events = persist(archive, &clear).unwrap();
            assert!(matches!(
                events.first(),
                Some(Event::SyncedChatCleared { chat, ids }) if chat == CHAT && ids == &["old"]
            ));
            assert!(archive.message_removed(CHAT, "old").unwrap());
            for id in ["star", "same-second", "new"] {
                assert!(archive.message(CHAT, id).unwrap().is_some());
            }
            let malformed = json!({
                "event": "chatClearRange", "chat": CHAT, "through": 3,
                "keepStarred": false, "scope": null
            });
            assert!(persist(archive, &malformed).unwrap().is_empty());
            let remote = json!({
                "event": "chatClearRange", "chat": CHAT, "through": 2, "keepStarred": false
            });
            persist(archive, &remote).unwrap();
            assert!(archive.message(CHAT, "star").unwrap().is_none());
            assert!(archive.message(CHAT, "same-second").unwrap().is_none());
            assert!(archive.message(CHAT, "new").unwrap().is_some());
        });
    }
}
