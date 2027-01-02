//! The Updates feed and its separate bridge requests.

use super::*;

use std::fs;

use tempfile::{NamedTempFile, TempDir};

use crate::archive::{Result, STATUS_CHAT};
use crate::model::{Content, Media, STATUS_LIFE_SECS, StatusUpdate};

const DOWNLOADS: usize = 4;
const CACHE_PREFIX: &str = "status-";

#[derive(Default)]
pub(super) struct State {
    early_views: HashMap<String, i64>,
    /// Unresolved status posts by account and draft, so a duplicate click or
    /// retry after an uncertain outcome reuses the same durable client/wire ID
    /// and prepared picture instead of posting again.
    posts: HashMap<String, PostEntry>,
    /// Maps an in-flight RPC's attempt number back to its draft entry.
    post_attempts: HashMap<(String, u64), String>,
}

struct PostEntry {
    client_id: String,
    wire_id: String,
    picture: Option<NamedTempFile>,
}

pub(super) enum Pending {
    Post {
        account: String,
        attempt: u64,
        _picture: Option<NamedTempFile>,
    },
    Media {
        account: String,
        id: String,
        timestamp: i64,
        staging: TempDir,
    },
}

fn post_key(account: &str, draft: &Value) -> String {
    format!("{account}\n{draft}")
}

fn ensure_text_post(w: &mut Worker<'_>, key: &str) -> (String, String) {
    let entry = w.statuses.posts.entry(key.to_owned()).or_insert_with(|| {
        let id = message_id();
        PostEntry {
            client_id: id.clone(),
            wire_id: id,
            picture: None,
        }
    });
    (entry.client_id.clone(), entry.wire_id.clone())
}

fn ensure_image_post(
    w: &mut Worker<'_>,
    key: &str,
    path: &Path,
) -> std::result::Result<(String, String, PathBuf), ()> {
    if !w.statuses.posts.contains_key(key) {
        let picture = prepare_image(path).map_err(|_| ())?;
        let id = message_id();
        w.statuses.posts.insert(
            key.to_owned(),
            PostEntry {
                client_id: id.clone(),
                wire_id: id,
                picture: Some(picture),
            },
        );
    }
    let entry = w.statuses.posts.get(key).ok_or(())?;
    let picture = entry.picture.as_ref().ok_or(())?.path().to_owned();
    Ok((entry.client_id.clone(), entry.wire_id.clone(), picture))
}

/// A stored refusal cannot become a success on replay. Clear that draft's
/// identity so a later user attempt starts a fresh client attempt.
fn terminal_post_failure(error: &str) -> bool {
    error.starts_with("WhatsApp refused the message")
        || error == "Client message ID already used with different content"
}

pub(super) fn command(
    w: &mut Worker<'_>,
    bridge: &mut Bridge,
    cmd: Command,
) -> Result<Option<Command>> {
    match cmd {
        Command::SendStatusText {
            attempt,
            text,
            background,
        } => {
            let Some(account) = w.me.clone() else {
                fail(w, attempt, "offline");
                return Ok(None);
            };
            let key = post_key(&account, &json!({ "text": &text, "background": background }));
            let (client_id, wire_id) = ensure_text_post(w, &key);
            w.statuses
                .post_attempts
                .insert((account.clone(), attempt), key);
            bridge.ask(
                "postStatus",
                json!({
                    "text": text, "background": background,
                    "clientId": client_id, "id": wire_id,
                }),
                Request::Statuses(Box::new(Pending::Post {
                    account,
                    attempt,
                    _picture: None,
                })),
            );
        }
        Command::SendStatusImage {
            attempt,
            path,
            caption,
        } => {
            let Some(account) = w.me.clone() else {
                fail(w, attempt, "offline");
                return Ok(None);
            };
            let key = post_key(
                &account,
                &json!({ "path": path.as_path(), "caption": caption.as_deref() }),
            );
            let Ok((client_id, wire_id, picture)) = ensure_image_post(w, &key, &path) else {
                fail(w, attempt, "Could not prepare the status picture");
                return Ok(None);
            };
            w.statuses
                .post_attempts
                .insert((account.clone(), attempt), key);
            bridge.ask(
                "postStatus",
                json!({
                    "path": picture.as_path(), "caption": caption,
                    "clientId": client_id, "id": wire_id,
                }),
                Request::Statuses(Box::new(Pending::Post {
                    account,
                    attempt,
                    _picture: None,
                })),
            );
        }
        Command::FetchStatusMedia { id } => {
            if let Some(post) = w
                .archive
                .status(&id)?
                .filter(|post| post.is_live(crate::util::now()))
            {
                fetch(w, bridge, &post, false)?;
            } else {
                publish(w)?;
            }
        }
        Command::MarkStatusViewed {
            id,
            receipts: true,
            sender,
        } => mark_viewed(w, &id, &sender, Some(bridge))?,
        other => return local(w, other),
    }
    Ok(None)
}

/// These operations also work while the bridge is disconnected.
pub(super) fn local(w: &mut Worker<'_>, cmd: Command) -> Result<Option<Command>> {
    match cmd {
        Command::LoadStatuses { muted_lids } => {
            for from in muted_lids {
                let to = w.archive.canonical_sender(&from)?;
                if to != from {
                    w.ui.emit(Event::StatusSenderMapped { from, to });
                }
            }
            publish(w)?;
        }
        command @ Command::MarkStatusViewed { receipts: true, .. } if w.link.is_connected() => {
            return Ok(Some(command));
        }
        Command::MarkStatusViewed { id, sender, .. } => mark_viewed(w, &id, &sender, None)?,
        Command::FetchStatusMedia { id } if !w.link.is_connected() => offline_download(w, &id)?,
        Command::PickStatusImage { token } => {
            let (events, waker, locale) = (w.ui.events.clone(), w.ui.waker.clone(), w.locale);
            tokio::task::spawn_blocking(move || {
                let path = rfd::FileDialog::new()
                    .set_title(gettext(locale, "Choose a picture for your status").into_owned())
                    .add_filter(
                        gettext(locale, "Images").into_owned(),
                        &["jpg", "jpeg", "png", "webp", "gif"],
                    )
                    .pick_file();
                if events
                    .send(Event::StatusImagePicked { token, path })
                    .is_ok()
                {
                    waker.wake();
                }
            });
        }
        other => return Ok(Some(other)),
    }
    Ok(None)
}

fn mark_viewed(w: &Worker<'_>, id: &str, sender: &str, bridge: Option<&mut Bridge>) -> Result<()> {
    if let Some(post) = w.archive.status(id)?
        && post.sender == sender
        && !post.from_me
        && !post.viewed
        && post.is_live(crate::util::now())
    {
        // Keep the local view even if the network or phone privacy suppresses the receipt.
        w.archive.mark_status_viewed(id)?;
        if let Some(bridge) = bridge {
            bridge.ask(
                "viewStatus",
                json!({ "id": id, "sender": sender }),
                Request::Quiet,
            );
        }
    }
    publish(w)
}

fn offline_download(w: &Worker<'_>, id: &str) -> Result<()> {
    if let Some(post) = w.archive.status(id)?
        && post.is_live(crate::util::now())
        && let Some(media) = post.content.media()
        && !media.path.as_ref().is_some_and(|path| path.is_file())
    {
        w.archive.set_status_download_failed(id, true)?;
    }
    publish(w)
}

fn prepare_image(path: &Path) -> io::Result<NamedTempFile> {
    use image::codecs::jpeg::JpegEncoder;

    if fs::metadata(path)?.len() > crate::model::ATTACHMENT_DOWNLOAD_LIMIT {
        return Err(io::Error::other("status picture too large"));
    }
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let picture = reader.decode().map_err(io::Error::other)?;
    let mut file = NamedTempFile::new()?;
    JpegEncoder::new_with_quality(&mut file, 90)
        .encode_image(&picture.to_rgb8())
        .map_err(io::Error::other)?;
    Ok(file)
}

pub(super) fn is_event(value: &Value) -> bool {
    matches!(
        value["event"].as_str(),
        Some("statusPosts" | "statusRevoked" | "statusViewed")
    ) || (value["event"] == "delete" && value["chat"] == STATUS_CHAT)
}

pub(super) fn event(w: &mut Worker<'_>, value: &Value) -> Result<()> {
    match value["event"].as_str() {
        Some("statusPosts") => {
            for row in value["posts"].as_array().into_iter().flatten() {
                ingest(w, row)?;
            }
        }
        Some("statusRevoked" | "delete") if is_event(value) => {
            if let Some(id) = string(&value["id"]) {
                w.statuses.early_views.remove(&id);
                let old = w.archive.status(&id)?;
                w.archive.remove_status(&id)?;
                if let Some(post) = old {
                    remove_cached(w, &post);
                }
            }
        }
        Some("statusViewed") => {
            if let Some(id) = string(&value["id"]) {
                if w.archive.status(&id)?.is_some() {
                    w.archive.mark_status_viewed(&id)?;
                } else if !w.archive.status_removed(&id)? {
                    let now = crate::util::now();
                    w.statuses
                        .early_views
                        .retain(|_, seen| *seen > now - STATUS_LIFE_SECS);
                    if w.statuses.early_views.len() < 4096 {
                        w.statuses.early_views.insert(id, now);
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn ingest(w: &mut Worker<'_>, row: &Value) -> Result<()> {
    let now = crate::util::now();
    let Some(mut post) = story(row, now) else {
        return Ok(());
    };
    if w.archive.status_removed(&post.id)? {
        return Ok(());
    }
    if let Some(old) = w.archive.status(&post.id)? {
        if old.from_me != post.from_me {
            return Ok(());
        }
        // Keep the existing sender when an alias was learned between copies.
        post.sender = old.sender;
    }
    if let Some(seen) = w.statuses.early_views.remove(&post.id)
        && seen > now - STATUS_LIFE_SECS
    {
        post.viewed = true;
    }
    w.archive.put_status(&post)
}

fn story(row: &Value, now: i64) -> Option<StatusUpdate> {
    let ts = row["ts"].as_i64()?;
    if ts <= 0 || ts > now + 300 || ts <= now - STATUS_LIFE_SECS {
        return None;
    }
    let kind = row["kind"].as_str()?;
    let text = row["text"].as_str()?.to_owned();
    let media = &row["media"];
    let dimensions = |field: &str| media[field].as_u64().and_then(|n| u32::try_from(n).ok());
    let attachment = |mime| Media {
        mime: media["mime"].as_str().unwrap_or(mime).to_owned(),
        size: media["size"].as_u64().unwrap_or_default(),
        width: dimensions("width"),
        height: dimensions("height"),
        album: None,
        path: None,
        state: Default::default(),
    };
    let caption = || (!text.is_empty()).then(|| text.clone());
    let content = match kind {
        "text" => Content::Text {
            text,
            preview: None,
        },
        "image" => Content::Image {
            caption: caption(),
            media: attachment("image/jpeg"),
            motion: None,
        },
        "video" | "gif" => Content::Video {
            caption: caption(),
            media: attachment("video/mp4"),
            seconds: dimensions("seconds"),
            gif: kind == "gif",
            note: false,
        },
        _ => return None,
    };
    let from_me = row["fromMe"].as_bool()?;
    Some(StatusUpdate {
        id: string(&row["id"])?,
        sender: string(&row["sender"])?,
        sender_name: string(&row["senderName"]),
        timestamp: ts,
        from_me,
        content,
        background: row["background"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok()),
        viewed: from_me,
        download_failed: false,
    })
}

pub(super) fn publish(w: &Worker<'_>) -> Result<()> {
    let now = crate::util::now();
    let mut posts = w.archive.statuses()?;
    for post in &posts {
        if !post.is_live(now) {
            remove_cached(w, post);
        }
    }
    w.archive.prune_statuses(now - STATUS_LIFE_SECS + 1)?;
    posts.retain(|post| post.is_live(now));
    w.ui.emit(Event::Statuses(posts));
    Ok(())
}

/// Advance automatic pictures after a feed event, connection, or media reply.
pub(super) fn pump(w: &Worker<'_>, bridge: &mut Bridge) -> Result<()> {
    if !matches!(w.link, LinkStatus::Connected) {
        return Ok(());
    }
    let pending = bridge.pending.values().filter(|(req, _)| {
        matches!(req, Request::Statuses(p) if matches!(p.as_ref(), Pending::Media { .. }))
    }).count();
    let mut remaining = DOWNLOADS.saturating_sub(pending);
    if remaining == 0 {
        return Ok(());
    }
    let now = crate::util::now();
    for post in w.archive.statuses()? {
        if post.is_live(now)
            && !post.download_failed
            && matches!(&post.content, Content::Image { .. })
            && fetch(w, bridge, &post, true)?
        {
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
    }
    Ok(())
}

fn fetch(
    w: &Worker<'_>,
    bridge: &mut Bridge,
    post: &StatusUpdate,
    automatic: bool,
) -> Result<bool> {
    if post
        .content
        .media()
        .is_none_or(|media| media.path.as_ref().is_some_and(|path| path.is_file()))
        || bridge.pending.values().any(|(req, _)| {
            matches!(req, Request::Statuses(p) if matches!(p.as_ref(), Pending::Media { id, .. } if id == &post.id))
        })
    {
        if !automatic {
            publish(w)?;
        }
        return Ok(false);
    }
    let Some(account) = w.me.clone() else {
        offline_download(w, &post.id)?;
        return Ok(false);
    };
    let staging = w
        .dirs
        .as_ref()
        .map(AccountDirs::media_cache_dir)
        .ok_or_else(|| io::Error::other("account directory unavailable"))
        .and_then(|dir| {
            fs::create_dir_all(&dir)?;
            tempfile::Builder::new()
                .prefix(CACHE_PREFIX)
                .tempdir_in(dir.canonicalize()?)
        });
    let Ok(staging) = staging else {
        offline_download(w, &post.id)?;
        return Ok(false);
    };
    bridge.ask(
        "statusMedia",
        json!({ "id": post.id, "sender": post.sender, "dir": staging.path(), "automatic": automatic }),
        Request::Statuses(Box::new(Pending::Media {
            account,
            id: post.id.clone(),
            timestamp: post.timestamp,
            staging,
        })),
    );
    Ok(true)
}

fn remove_cached(w: &Worker<'_>, post: &StatusUpdate) {
    let Some(path) = post.content.media().and_then(|media| media.path.as_deref()) else {
        return;
    };
    let Some(parent) = path.parent() else { return };
    let Some(root) = w
        .dirs
        .as_ref()
        .and_then(|dirs| dirs.media_cache_dir().canonicalize().ok())
    else {
        return;
    };
    if parent.parent() == Some(root.as_path())
        && parent
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with(CACHE_PREFIX))
        && valid_cache_file(path, parent)
    {
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(parent);
    }
}

fn valid_cache_file(path: &Path, parent: &Path) -> bool {
    path.parent() == Some(parent)
        && path.file_stem().is_some_and(|name| name == "status")
        && path.canonicalize().is_ok_and(|actual| actual == path)
        && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

pub(super) fn response(w: &mut Worker<'_>, pending: Pending, value: &Value) -> Result<()> {
    let account = match &pending {
        Pending::Post { account, .. } | Pending::Media { account, .. } => account,
    };
    if w.me.as_ref() != Some(account) || matches!(w.link, LinkStatus::LoggedOut) {
        return Ok(());
    }
    match pending {
        Pending::Post {
            account,
            attempt,
            ..
        } => {
            let key = w.statuses.post_attempts.remove(&(account, attempt));
            if value.get("error").is_none()
                && story(&value["ok"], crate::util::now()).is_some_and(|post| post.from_me)
            {
                ingest(w, &value["ok"])?;
                if let Some(key) = &key {
                    w.statuses.posts.remove(key);
                }
                w.ui.emit(Event::StatusPosted { attempt });
                publish(w)?;
            } else {
                let error = value["error"]
                    .as_str()
                    .unwrap_or("Could not post the status");
                if terminal_post_failure(error)
                    && let Some(key) = &key
                {
                    // Do not clear the identity for an uncertain outcome: the
                    // same client/wire ID lets the bridge replay a confirmed
                    // post without retransmitting.
                    w.statuses.posts.remove(key);
                }
                fail(w, attempt, error);
            }
        }
        Pending::Media {
            id,
            timestamp,
            staging,
            ..
        } => {
            if let Some(post) = w.archive.status(&id)?.filter(|post| {
                post.timestamp == timestamp
                    && post.is_live(crate::util::now())
                    && post.content.media().is_some()
            }) {
                let path = value["ok"]["path"].as_str().map(PathBuf::from);
                if let Some(path) = path.filter(|path| valid_cache_file(path, staging.path())) {
                    w.archive.set_status_media_path(&id, &path)?;
                    let _ = staging.keep();
                    w.archive.set_status_download_failed(&id, false)?;
                    remove_cached(w, &post);
                } else {
                    w.archive.set_status_download_failed(&id, true)?;
                }
            }
            publish(w)?;
        }
    }
    Ok(())
}

fn fail(w: &Worker<'_>, attempt: u64, error: &str) {
    let error = match error {
        "Your status audience has not reached this device yet" => gettext(
            w.locale,
            "Your status audience has not reached this device yet",
        ),
        "No contacts to share the status with" => {
            gettext(w.locale, "No contacts to share the status with")
        }
        "Your status audience names someone this device does not know yet" => gettext(
            w.locale,
            "Your status audience names someone this device does not know yet",
        ),
        "Could not prepare the status picture" => {
            gettext(w.locale, "Could not prepare the status picture")
        }
        "offline" | "interrupted" => gettext(w.locale, "Not connected to WhatsApp"),
        _ => gettext(w.locale, "Could not post the status"),
    };
    w.ui.emit(Event::StatusFailed {
        attempt,
        error: error.into_owned(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "15550000000@s.whatsapp.net";
    const PEER: &str = "15550000001@s.whatsapp.net";

    fn post(id: &str, kind: &str) -> Value {
        json!({
            "id": id, "sender": PEER, "fromMe": false,
            "ts": crate::util::now(), "kind": kind, "text": "Fixture",
        })
    }

    #[test]
    fn unresolved_status_posts_reuse_their_client_and_wire_ids() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        w.me = Some(ME.into());
        let key = post_key(
            ME,
            &json!({ "text": "Synthetic status", "background": 0x11223344u32 }),
        );
        let first = ensure_text_post(&mut w, &key);
        assert!(first.0.starts_with("3EB0"));
        assert_eq!(first.0, first.1);
        assert_eq!(ensure_text_post(&mut w, &key), first);
        let other = ensure_text_post(
            &mut w,
            &post_key(
                ME,
                &json!({ "text": "Synthetic other", "background": 0x11223344u32 }),
            ),
        );
        assert_ne!(first, other);

        // An uncertain outcome keeps the attempt identity and prepared state
        // so the user's retry asks the bridge to replay instead of resending.
        w.statuses.post_attempts.insert((ME.into(), 1), key.clone());
        response(
            &mut w,
            Pending::Post {
                account: ME.into(),
                attempt: 1,
                _picture: None,
            },
            &json!({ "error": "WhatsApp delivery is uncertain; this message was not retried" }),
        )
        .unwrap();
        assert!(received.try_iter().any(|event| matches!(
            event,
            Event::StatusFailed { attempt: 1, .. }
        )));
        assert_eq!(ensure_text_post(&mut w, &key), first);

        // A replay response after out-of-band status evidence updates the
        // existing archive row and completes the pending UI attempt once.
        let row = json!({
            "id": &first.1, "sender": ME, "fromMe": true,
            "ts": crate::util::now(), "kind": "text",
            "text": "Synthetic status", "background": 0x11223344u32,
        });
        event(&mut w, &json!({ "event": "statusPosts", "posts": [row.clone()] })).unwrap();
        assert!(w.archive.status(&first.1).unwrap().is_some());
        w.statuses.post_attempts.insert((ME.into(), 2), key.clone());
        response(
            &mut w,
            Pending::Post {
                account: ME.into(),
                attempt: 2,
                _picture: None,
            },
            &json!({ "ok": row }),
        )
        .unwrap();
        let events: Vec<_> = received.try_iter().collect();
        assert!(events.iter().any(|event| matches!(
            event,
            Event::StatusPosted { attempt: 2 }
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            Event::Statuses(posts) if posts.len() == 1 && posts[0].id == first.1
        )));
        assert_eq!(w.archive.statuses().unwrap().len(), 1);
        assert!(!w.statuses.posts.contains_key(&key));

        // Once confirmed, posting the same text again is a fresh attempt.
        let next = ensure_text_post(&mut w, &key);
        assert_ne!(next, first);
    }

    #[test]
    fn refused_status_posts_drop_the_attempt_identity() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        w.me = Some(ME.into());
        let key = post_key(
            ME,
            &json!({ "text": "Synthetic refused", "background": 0u32 }),
        );
        let first = ensure_text_post(&mut w, &key);
        w.statuses.post_attempts.insert((ME.into(), 3), key.clone());
        response(
            &mut w,
            Pending::Post {
                account: ME.into(),
                attempt: 3,
                _picture: None,
            },
            &json!({ "error": "WhatsApp refused the message (463)" }),
        )
        .unwrap();
        assert!(received.try_iter().any(|event| matches!(
            event,
            Event::StatusFailed { attempt: 3, .. }
        )));
        assert!(!w.statuses.posts.contains_key(&key));
        assert_ne!(ensure_text_post(&mut w, &key), first);
    }

    #[test]
    fn status_image_retries_reuse_the_prepared_picture_after_the_source_is_gone() {
        let (events, _) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        let source = Path::new("synthetic-missing-status-source.jpg");
        let caption = Some("Synthetic caption");
        let key = post_key(
            ME,
            &json!({ "path": source, "caption": caption }),
        );
        let picture = NamedTempFile::new().unwrap();
        let path = picture.path().to_owned();
        w.statuses.posts.insert(
            key.clone(),
            PostEntry {
                client_id: "status-client-fixture".into(),
                wire_id: "status-wire-fixture".into(),
                picture: Some(picture),
            },
        );
        let (client_id, wire_id, retained) =
            ensure_image_post(&mut w, &key, source).unwrap();
        assert_eq!(client_id, "status-client-fixture");
        assert_eq!(wire_id, "status-wire-fixture");
        assert_eq!(retained, path);
        assert!(retained.is_file());
    }

    #[test]
    fn status_mutes_resolve_saved_lids_before_replaying_posts() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        let mut row = post("story", "text");
        row["sender"] = json!("42@lid");
        ingest(&mut w, &row).unwrap();
        w.archive.put_lid("42", "15550000001").unwrap();
        local(
            &mut w,
            Command::LoadStatuses {
                muted_lids: vec!["42@lid".into(), "99@lid".into()],
            },
        )
        .unwrap();
        assert!(matches!(received.try_recv().unwrap(),
            Event::StatusSenderMapped { from, to } if from == "42@lid" && to == PEER));
        assert!(matches!(received.try_recv().unwrap(),
            Event::Statuses(posts) if posts.len() == 1 && posts[0].sender == PEER));
    }

    #[test]
    fn local_views_publish_without_marking_a_different_senders_post() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        ingest(&mut w, &post("story", "text")).unwrap();

        for (sender, viewed) in [(ME, false), (PEER, true), (PEER, true)] {
            assert!(
                local(
                    &mut w,
                    Command::MarkStatusViewed {
                        id: "story".into(),
                        sender: sender.into(),
                        receipts: false,
                    },
                )
                .unwrap()
                .is_none()
            );
            assert!(matches!(
                received.try_recv().unwrap(),
                Event::Statuses(posts) if posts.len() == 1 && posts[0].viewed == viewed
            ));
        }
    }

    #[test]
    fn offline_media_failure_only_changes_downloadable_posts() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        ingest(&mut w, &post("text", "text")).unwrap();
        ingest(&mut w, &post("video", "video")).unwrap();

        for id in ["missing", "text", "video"] {
            offline_download(&w, id).unwrap();
            assert!(matches!(
                received.try_recv().unwrap(),
                Event::Statuses(posts) if posts.len() == 2
                    && posts.iter().all(|post| post.download_failed == (id == "video" && post.id == id))
            ));
        }
    }

    #[test]
    fn status_delete_is_authoritative_and_prevents_replay_or_a_late_view() {
        let (events, _) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        let row = post("story", "image");
        ingest(&mut w, &row).unwrap();

        event(
            &mut w,
            &json!({ "event": "delete", "chat": STATUS_CHAT, "id": "story" }),
        )
        .unwrap();
        event(&mut w, &json!({ "event": "statusViewed", "id": "story" })).unwrap();
        ingest(&mut w, &row).unwrap();
        assert!(w.archive.status("story").unwrap().is_none());
        assert!(w.statuses.early_views.is_empty());
    }

    #[test]
    fn a_media_reply_from_an_old_account_cannot_file_or_fail_the_current_post() {
        let (events, received) = std::sync::mpsc::channel();
        let ui = Ui {
            events,
            waker: Waker::default(),
        };
        let mut w = Worker::new(&ui, Archive::in_memory().unwrap(), Locale::English);
        w.me = Some(ME.into());
        let row = post("story", "image");
        let timestamp = row["ts"].as_i64().unwrap();
        ingest(&mut w, &row).unwrap();
        let staging = tempfile::tempdir().unwrap();
        let staged = staging.path().join("status.jpg");
        fs::write(&staged, b"synthetic fixture").unwrap();
        response(
            &mut w,
            Pending::Media {
                account: PEER.into(),
                id: "story".into(),
                timestamp,
                staging,
            },
            &json!({ "ok": { "path": staged } }),
        )
        .unwrap();
        assert!(!staged.exists());
        assert!(received.try_recv().is_err());
        let current = w.archive.status("story").unwrap().unwrap();
        assert!(!current.download_failed);
        assert!(current.content.media().unwrap().path.is_none());

        response(
            &mut w,
            Pending::Media {
                account: ME.into(),
                id: "story".into(),
                timestamp,
                staging: tempfile::tempdir().unwrap(),
            },
            &json!({ "error": "interrupted" }),
        )
        .unwrap();
        assert!(matches!(
            received.try_recv().unwrap(),
            Event::Statuses(posts) if posts.len() == 1 && posts[0].download_failed
        ));

        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(root.path().canonicalize().unwrap()).unwrap();
        let path = staging.path().join("status.jpg");
        fs::write(&path, b"synthetic retry fixture").unwrap();
        response(
            &mut w,
            Pending::Media {
                account: ME.into(),
                id: "story".into(),
                timestamp,
                staging,
            },
            &json!({ "ok": { "path": path } }),
        )
        .unwrap();
        assert!(path.is_file());
        assert!(matches!(
            received.try_recv().unwrap(),
            Event::Statuses(posts) if posts.len() == 1 && !posts[0].download_failed
                && posts[0].content.media().unwrap().path.as_ref() == Some(&path)
        ));
    }
}
