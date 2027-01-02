//! Translate the bridge's versioned JSON into desktop events.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;

use super::Event;
use crate::model::{
    Chat, ChatActivity, ChatKind, Contact, Content, Delivery, LastMessage, LinkPreview, Media,
    MentionRef, Message, MessageReceipts, PollState, Quoted, Recipient,
};

#[path = "baileys/expiry.rs"]
pub(super) mod expiry;

const BRIDGE_MUTE_FOREVER: i64 = 9_007_199_254_740_991;

/// Convert one frame without earlier frames. The worker can keep a `Mapping`
/// per account to combine patches into the snapshots expected by the UI.
pub(super) fn events(value: &Value) -> Vec<Event> {
    Mapping::default().events(value)
}

#[derive(Default)]
pub(super) struct Mapping {
    chats: HashMap<String, Chat>,
    contacts: HashMap<String, Contact>,
    messages: HashMap<String, HashMap<String, Message>>,
    latest: HashMap<String, (i64, String)>,
    receipts: BTreeMap<(String, String), MessageReceipts>,
    active_typers: HashMap<String, String>,
}

impl Mapping {
    pub(super) fn events(&mut self, value: &Value) -> Vec<Event> {
        match string(value, "event") {
            Some("chats") => self.chats(value),
            Some("contacts") => self.contacts(value),
            Some("history") => history(value),
            Some("messages") => self.messages(value),
            Some("status") => self.status(value),
            Some("receipts") => self.receipts(value),
            Some("presence") => self.presence(value),
            _ => Vec::new(),
        }
    }

    fn chat(&mut self, id: &str) -> &mut Chat {
        self.chats.entry(id.to_owned()).or_insert_with(|| {
            let name = crate::model::phone_of(id).unwrap_or(id);
            Chat::new(id.to_owned(), name.to_owned())
        })
    }

    fn chats(&mut self, value: &Value) -> Vec<Event> {
        rows(value, "chats")
            .filter_map(|row| {
                let chat = self.chat(nonempty(row, "id")?);
                if let Some(name) = nonempty(row, "name") {
                    chat.name = name.to_owned();
                    chat.group_subject_known = chat.is_group();
                }
                if let Some(timestamp) = row["ts"].as_i64() {
                    chat.last_activity = chat.last_activity.max(timestamp);
                }
                if let Some(unread) = row["unread"].as_i64() {
                    chat.unread = u32::try_from(unread).unwrap_or_default();
                    chat.marked_unread = unread == -1;
                }
                if let Some(pinned) = row["pinned"].as_bool() {
                    chat.pinned = pinned;
                }
                if let Some(archived) = row["archived"].as_bool() {
                    chat.archived = archived;
                }
                if let Some(until) = row["mutedUntil"].as_i64() {
                    chat.muted_until = match until {
                        BRIDGE_MUTE_FOREVER | -1 => Some(0),
                        1.. => Some(until),
                        _ => None,
                    };
                }
                if let Some(seconds) = unsigned(row, "disappearing") {
                    chat.ephemeral_expiration = Some(seconds);
                }
                Some(Event::ChatUpdated(Box::new(chat.clone())))
            })
            .collect()
    }

    fn contacts(&mut self, value: &Value) -> Vec<Event> {
        let contacts: Vec<_> = rows(value, "contacts")
            .filter_map(|row| {
                let id = nonempty(row, "id")?;
                let contact = self
                    .contacts
                    .entry(id.to_owned())
                    .or_insert_with(|| Contact {
                        id: id.to_owned(),
                        ..Contact::default()
                    });
                if let Some(name) = nonempty(row, "name") {
                    contact.full_name = Some(name.to_owned());
                    contact.saved = true;
                }
                if let Some(notify) = nonempty(row, "notify") {
                    contact.push_name = Some(notify.to_owned());
                }
                Some(contact.clone())
            })
            .collect();
        if contacts.is_empty() {
            Vec::new()
        } else {
            vec![Event::Contacts(contacts)]
        }
    }

    fn messages(&mut self, value: &Value) -> Vec<Event> {
        let Some(origin @ ("history" | "offline" | "live")) = string(value, "origin") else {
            return Vec::new();
        };
        let mut pages: BTreeMap<String, Vec<Message>> = BTreeMap::new();
        let mut incoming = Vec::new();
        let now = crate::util::now();
        let expired: BTreeSet<_> = rows(value, "messages")
            .filter(|row| expiry::State::from_row(row).expired_at(now))
            .filter_map(|row| Some((nonempty(row, "chat")?, nonempty(row, "id")?)))
            .collect();
        let mut events = Vec::new();
        for &(chat, id) in &expired {
            if let Some(known) = self.messages.get_mut(chat) {
                known.remove(id);
                if self.latest.get(chat).is_some_and(|(_, latest)| latest == id) {
                    let previous = known.values().max_by(|left, right| {
                        (left.timestamp, &left.id).cmp(&(right.timestamp, &right.id))
                    });
                    let preview = previous.map(last_message);
                    if let Some(message) = previous {
                        self.latest.insert(chat.into(), (message.timestamp, message.id.clone()));
                    } else {
                        self.latest.remove(chat);
                    }
                    self.chat(chat).last = preview;
                }
            }
            self.receipts.remove(&(chat.into(), id.into()));
            events.push(Event::MessageDeleted { chat: chat.into(), id: id.into() });
        }
        for row in rows(value, "messages") {
            let Some(mut message) = message(row) else {
                continue;
            };
            if expired.contains(&(message.chat.as_str(), message.id.as_str())) {
                continue;
            }
            let chat_id = message.chat.clone();
            let known = self.messages.entry(chat_id.clone()).or_default();
            let is_new = !known.contains_key(&message.id);
            if let Some(previous) = known.get(&message.id) {
                preserve_poll(&mut message, previous);
                message.status = advance(previous.status, message.status);
                message.delivered_at = previous.delivered_at;
                message.read_at = previous.read_at;
                if matches!(previous.content, Content::Revoked) {
                    message.content = Content::Revoked;
                    message.thumbnail = None;
                }
            }
            // Embedded history receipts can precede their message frame.
            if message.from_me
                && ChatKind::from_id(&chat_id) == ChatKind::Direct
                && let Some(receipts) = self.receipts.get(&(chat_id.clone(), message.id.clone()))
            {
                for recipient in &receipts.recipients {
                    apply_receipt(&mut message, recipient);
                }
            }
            known.insert(message.id.clone(), message.clone());
            let counts = is_new
                && !message.from_me
                && origin != "history"
                && !matches!(string(row, "kind"), Some("deleted" | "album" | "system"));
            let latest = (message.timestamp, message.id.clone());
            let update_preview = self
                .latest
                .get(&chat_id)
                .is_none_or(|known| known <= &latest);
            if update_preview {
                self.latest.insert(chat_id.clone(), latest);
            }
            let chat = self.chat(&chat_id);
            chat.last_activity = chat.last_activity.max(message.timestamp);
            if update_preview {
                chat.last = Some(last_message(&message));
            }
            if counts {
                chat.unread = chat.unread.saturating_add(1);
                chat.marked_unread = false;
                incoming.push(Event::Incoming {
                    chat: chat_id.clone(),
                    notify: origin == "live",
                    message: Box::new(message.clone()),
                });
            }
            pages.entry(chat_id).or_default().push(message);
        }
        for (chat, mut messages) in pages {
            events.push(Event::ChatUpdated(Box::new(self.chats[&chat].clone())));
            // Siblings often share a second. Keep wire order for ties, since
            // random message IDs carry no information about album position.
            messages.sort_by_key(|message| message.timestamp);
            events.push(Event::Messages {
                chat,
                messages,
                older: false,
                complete: false,
            });
        }
        events.extend(incoming);
        events
    }

    fn status(&mut self, value: &Value) -> Vec<Event> {
        let mut events = Vec::new();
        for row in rows(value, "updates") {
            if let (Some(chat), Some(id), Some(status)) = (
                nonempty(row, "chat"),
                nonempty(row, "id"),
                row["status"].as_u64().and_then(delivery),
            ) && let Some(message) = self.outgoing(chat, id)
            {
                let next = advance(message.status, status);
                if next != message.status {
                    message.status = next;
                    let message = message.clone();
                    self.emit_message_update(message, &mut events);
                }
            }
        }
        events
    }

    fn receipts(&mut self, value: &Value) -> Vec<Event> {
        let mut events = Vec::new();
        let mut changed = BTreeSet::new();
        for row in rows(value, "updates") {
            let (Some(chat), Some(id), Some(person)) = (
                nonempty(row, "chat"),
                nonempty(row, "id"),
                nonempty(row, "person"),
            ) else {
                continue;
            };
            let delivered = timestamp(row, "delivered");
            let read = timestamp(row, "read");
            let played = timestamp(row, "played");
            if delivered.or(read).or(played).is_none() {
                continue;
            }
            let key = (chat.to_owned(), id.to_owned());
            let receipts = self
                .receipts
                .entry(key.clone())
                .or_insert_with(|| MessageReceipts {
                    chat: chat.to_owned(),
                    message: id.to_owned(),
                    recipients: Vec::new(),
                });
            let index = match receipts
                .recipients
                .binary_search_by(|r| r.id.as_str().cmp(person))
            {
                Ok(index) => index,
                Err(index) => {
                    receipts.recipients.insert(
                        index,
                        Recipient {
                            id: person.to_owned(),
                            expected: false,
                            delivered_at: None,
                            read_at: None,
                            played_at: None,
                        },
                    );
                    index
                }
            };
            let recipient = &mut receipts.recipients[index];
            recipient.delivered_at = earliest(recipient.delivered_at, delivered);
            recipient.read_at = earliest(recipient.read_at, read);
            recipient.played_at = earliest(recipient.played_at, played);
            let recipient = recipient.clone();
            changed.insert(key);

            // A group receipt reports just one recipient; advancing the
            // message's ticks there would falsely say everyone has read it.
            if ChatKind::from_id(chat) == ChatKind::Direct
                && let Some(message) = self.outgoing(chat, id)
            {
                apply_receipt(message, &recipient);
                let message = message.clone();
                self.emit_message_update(message, &mut events);
            }
        }
        events.extend(
            changed
                .into_iter()
                .map(|key| Event::Receipts(self.receipts[&key].clone())),
        );
        events
    }

    fn outgoing(&mut self, chat: &str, id: &str) -> Option<&mut Message> {
        self.messages
            .get_mut(chat)?
            .get_mut(id)
            .filter(|message| message.from_me)
    }

    fn emit_message_update(&mut self, message: Message, events: &mut Vec<Event>) {
        if self
            .latest
            .get(&message.chat)
            .is_some_and(|(_, id)| *id == message.id)
        {
            let chat = self.chat(&message.chat);
            chat.last = Some(last_message(&message));
            events.push(Event::ChatUpdated(Box::new(chat.clone())));
        }
        events.push(Event::MessageUpdated(Box::new(message)));
    }

    fn presence(&mut self, value: &Value) -> Vec<Event> {
        let (Some(chat), Some(online), Some(typing)) = (
            nonempty(value, "chat"),
            value["online"].as_bool(),
            value["typing"].as_bool(),
        ) else {
            return Vec::new();
        };
        let mut events = vec![Event::Presence {
            id: chat.to_owned(),
            online,
            last_seen: timestamp(value, "lastSeen"),
        }];
        let sender = nonempty(value, "participant").unwrap_or(chat);
        let previous = self.active_typers.remove(chat);
        if let Some(previous) = previous.filter(|previous| previous != sender) {
            events.push(Event::Typing {
                chat: chat.to_owned(),
                sender: previous,
                activity: None,
            });
        }
        let activity = typing.then(|| {
            if value["recording"].as_bool() == Some(true) {
                ChatActivity::RecordingAudio
            } else {
                ChatActivity::Typing
            }
        });
        if activity.is_some() {
            self.active_typers
                .insert(chat.to_owned(), sender.to_owned());
        }
        events.push(Event::Typing {
            chat: chat.to_owned(),
            sender: sender.to_owned(),
            activity,
        });
        events
    }
}

fn history(value: &Value) -> Vec<Event> {
    match value.get("progress") {
        Some(Value::Null) | None => vec![Event::Syncing(true)],
        Some(Value::Number(number)) => {
            let Some(progress) = number.as_f64() else {
                return Vec::new();
            };
            let percent = progress.clamp(0.0, 100.0) as u32;
            if percent >= 100 {
                vec![Event::SyncProgress(100), Event::Syncing(false)]
            } else {
                vec![Event::Syncing(true), Event::SyncProgress(percent)]
            }
        }
        Some(_) => Vec::new(),
    }
}

fn message(row: &Value) -> Option<Message> {
    let id = nonempty(row, "id")?;
    let chat = nonempty(row, "chat")?;
    let from_me = row["fromMe"].as_bool()?;
    let kind = nonempty(row, "kind")?;
    // Album headers carry counts and a key for the bridge, never a bubble.
    if kind == "album" {
        return None;
    }
    let text = string(row, "text")?;
    let sender = nonempty(row, "sender").unwrap_or_else(|| {
        if !from_me && ChatKind::from_id(chat) == ChatKind::Direct {
            chat
        } else {
            ""
        }
    });
    Some(Message {
        id: id.to_owned(),
        chat: chat.to_owned(),
        sender: sender.to_owned(),
        sender_name: nonempty(row, "senderName").map(str::to_owned),
        from_me,
        timestamp: row["ts"].as_i64()?,
        history_order: row["albumIndex"].as_i64(),
        content: content(row, kind, text),
        status: if from_me {
            delivery(row["status"].as_u64()?)?
        } else {
            Delivery::None
        },
        delivered_at: None,
        read_at: None,
        quoted: quote(&row["quote"]),
        reactions: Vec::new(),
        edited: false,
        mentions: mention_refs(row),
        forwarded: row["forwarded"].as_u64().is_some_and(|count| count > 0),
        thumbnail: (!matches!(kind, "viewOnce" | "deleted"))
            .then(|| bytes(row, "thumb"))
            .flatten(),
    })
}

fn content(row: &Value, kind: &str, text: &str) -> Content {
    if matches!(kind, "text" | "unsupported")
        && let Some(card) = super::baileys::interactive::content(row, text)
    {
        return card;
    }
    let attachment = &row["media"];
    let media = || Media {
        mime: string(attachment, "mime").unwrap_or_default().to_owned(),
        size: attachment["size"].as_u64().unwrap_or_default(),
        width: unsigned(attachment, "width"),
        height: unsigned(attachment, "height"),
        album: nonempty(row, "album").map(str::to_owned),
        path: None,
        state: Default::default(),
    };
    let caption = || (!text.is_empty()).then(|| text.to_owned());
    match kind {
        "text" | "system" => Content::Text {
            text: text.to_owned(),
            preview: link(&row["link"]),
        },
        "image" => Content::Image {
            caption: caption(),
            media: media(),
            motion: (attachment["motionPhoto"].as_bool() == Some(true))
                .then(crate::model::Motion::default),
        },
        "video" | "gif" => Content::Video {
            caption: caption(),
            media: media(),
            seconds: unsigned(attachment, "seconds"),
            gif: kind == "gif",
            note: false,
        },
        "audio" | "voice" => Content::Audio {
            media: media(),
            seconds: unsigned(attachment, "seconds"),
            voice_note: kind == "voice",
            waveform: bytes(attachment, "waveform")
                .filter(|wave| wave.len() <= 256 && wave.iter().any(|&bar| bar != 0))
                .unwrap_or_default(),
        },
        "document" => Content::Document {
            media: media(),
            file_name: nonempty(attachment, "name")
                .unwrap_or("Document")
                .to_owned(),
            caption: caption(),
            pages: None,
        },
        "sticker" => Content::Sticker {
            media: media(),
            animated: false,
            audio: (attachment["stickerAudio"].as_bool() == Some(true))
                .then(crate::model::Motion::default),
        },
        "stickerPack" => {
            let pack = &attachment["stickerPack"];
            Content::StickerPack {
                name: string(pack, "name").unwrap_or_default().to_owned(),
                publisher: string(pack, "publisher").unwrap_or_default().to_owned(),
                count: unsigned(pack, "count").unwrap_or_default(),
                caption: caption(),
            }
        }
        "location" => location(text).unwrap_or_else(|| unsupported(kind, text)),
        "contact" => Content::Contact {
            display_name: text.to_owned(),
            vcard: row["vcard"].as_str().unwrap_or_default().to_owned(),
        },
        "groupInvite" => {
            let invite = &row["groupInvite"];
            Content::GroupInvitation {
                name: nonempty(invite, "name").map(str::to_owned),
                caption: caption(),
                expires: invite["expiresAt"].as_i64().filter(|expires| *expires >= 0),
                missing_join_fields: invite["canJoin"].as_bool() != Some(true),
            }
        }
        "poll" => poll_content(&row["poll"]).unwrap_or_else(|| Content::Poll {
            question: text.to_owned(),
            options: Vec::new(),
            state: PollState {
                refresh_needed: true,
                ..PollState::default()
            },
        }),
        "deleted" => Content::Revoked,
        "viewOnce" => Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: None,
        },
        "unsupported" if text.is_empty() => Content::PhoneOnly {
            view_once: false,
            live_location: false,
            once: None,
        },
        _ => unsupported(kind, text),
    }
}

pub(super) fn valid_coordinates(latitude: f64, longitude: f64) -> bool {
    (-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude)
}

fn location(text: &str) -> Option<Content> {
    let (latitude, longitude) = text.split_once(',')?;
    let latitude = latitude.trim().parse().ok()?;
    let longitude = longitude.trim().parse().ok()?;
    valid_coordinates(latitude, longitude).then_some(Content::Location {
        latitude,
        longitude,
        name: None,
        address: None,
    })
}

pub(super) fn poll_content(row: &Value) -> Option<Content> {
    let question = nonempty(row, "question")?.to_owned();
    let options = row["options"]
        .as_array()?
        .iter()
        .map(|option| {
            option
                .as_str()
                .filter(|option| !option.trim().is_empty())
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    if !(2..=12).contains(&options.len())
        || options.iter().collect::<BTreeSet<_>>().len() != options.len()
    {
        return None;
    }
    let selectable = usize::try_from(row["selectableCount"].as_u64()?).ok()?;
    if selectable > options.len() {
        return None;
    }
    let selectable = if selectable == 0 {
        options.len()
    } else {
        selectable
    };
    Some(Content::Poll {
        question,
        state: PollState {
            selectable,
            counts: vec![0; options.len()],
            can_vote: true,
            refresh_needed: true,
            ..PollState::default()
        },
        options,
    })
}

/// A poll's message echo contains only its creation; the tally is separate.
pub(super) fn preserve_poll(message: &mut Message, previous: &Message) {
    if matches!(message.content, Content::Poll { .. })
        && let Content::Poll { options, state, .. } = &previous.content
        && (!options.is_empty() || state.refresh_failed)
    {
        message.content = previous.content.clone();
    }
}

fn unsupported(kind: &str, text: &str) -> Content {
    Content::Unsupported {
        what: if text.is_empty() { kind } else { text }.to_owned(),
    }
}

fn link(row: &Value) -> Option<LinkPreview> {
    Some(LinkPreview {
        url: crate::safety::preview_url(nonempty(row, "url")?)?,
        title: nonempty(row, "title").map(str::to_owned),
        description: nonempty(row, "text").map(str::to_owned),
    })
}

fn mention_refs(row: &Value) -> Vec<MentionRef> {
    rows(row, "mentions")
        .filter_map(|mention| {
            Some(MentionRef {
                id: nonempty(mention, "id")?.to_owned(),
                user: nonempty(mention, "user")?.to_owned(),
            })
        })
        .collect()
}

fn quote(row: &Value) -> Option<Quoted> {
    Some(Quoted {
        chat: None,
        id: nonempty(row, "id")?.to_owned(),
        sender: string(row, "sender").unwrap_or_default().to_owned(),
        sender_name: None,
        summary: string(row, "text")?.to_owned(),
        labelled: None,
        mentions: mention_refs(row),
    })
}

fn last_message(message: &Message) -> LastMessage {
    LastMessage {
        mentions: message.mentions.clone(),
        from_me: message.from_me,
        sender: message.sender.clone(),
        sender_name: message.sender_name.clone(),
        summary: message.summary(),
        full: message.content.full_summary(),
        labelled: !matches!(message.content, Content::Text { .. }),
        missed_call: false,
        status: message.status,
    }
}

fn delivery(status: u64) -> Option<Delivery> {
    Some(match status {
        0 => Delivery::Failed,
        1 => Delivery::Pending,
        2 => Delivery::Sent,
        3 => Delivery::Delivered,
        4 => Delivery::Read,
        _ => return None,
    })
}

fn advance(current: Delivery, next: Delivery) -> Delivery {
    match (current, next) {
        (Delivery::Pending | Delivery::Sent, Delivery::Failed) => Delivery::Failed,
        (_, Delivery::Failed) | (Delivery::Failed, Delivery::Pending) => current,
        (Delivery::Failed, _) => next,
        _ => current.max(next),
    }
}

fn apply_receipt(message: &mut Message, receipt: &Recipient) {
    let status = if receipt.played_at.is_some() {
        Delivery::Played
    } else if receipt.read_at.is_some() {
        Delivery::Read
    } else {
        Delivery::Delivered
    };
    message.status = advance(message.status, status);
    message.delivered_at = earliest(message.delivered_at, receipt.delivered_at);
    message.read_at = earliest(
        message.read_at,
        earliest(receipt.read_at, receipt.played_at),
    );
}

fn earliest(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        _ => left.or(right),
    }
}

fn rows<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str()
}

fn nonempty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    string(value, key).filter(|text| !text.trim().is_empty())
}

fn unsigned(value: &Value, key: &str) -> Option<u32> {
    u32::try_from(value[key].as_u64()?).ok()
}

fn timestamp(value: &Value, key: &str) -> Option<i64> {
    value[key].as_i64().filter(|time| *time > 0)
}

fn bytes(value: &Value, key: &str) -> Option<Vec<u8>> {
    STANDARD.decode(nonempty(value, key)?).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DIRECT: &str = "15550000010@s.whatsapp.net";
    const GROUP: &str = "sample@g.us";
    const PERSON: &str = "15550000011@s.whatsapp.net";

    #[test]
    fn only_explicit_sticker_audio_enables_a_motion_download() {
        for (media, expected) in [
            (json!({}), false),
            (json!({"stickerAudio": false}), false),
            (json!({"stickerAudio": "true"}), false),
            (json!({"stickerAudio": true}), true),
        ] {
            let row = json!({"media": media});
            let Content::Sticker { audio, .. } = content(&row, "sticker", "") else {
                panic!("expected sticker");
            };
            assert_eq!(audio.is_some(), expected);
        }
    }

    #[test]
    fn a_revealed_scheduled_message_replaces_a_placeholder_at_its_original_time() {
        let mut mapping = Mapping::default();
        let placeholder = mapping.events(&json!({
            "event": "messages", "origin": "live", "messages": [{
                "id": "scheduled", "chat": GROUP, "fromMe": false, "ts": 1000,
                "kind": "unsupported", "text": "", "status": 3
            }]
        }));
        assert!(placeholder.iter().any(|event| matches!(event, Event::Incoming { .. })));

        let result = mapping.events(&json!({
            "event": "messages", "origin": "live", "messages": [{
                "id": "scheduled", "chat": GROUP, "fromMe": false, "sender": PERSON,
                "senderName": "Sender", "ts": 2000, "kind": "text",
                "text": "Revealed scheduled text", "status": 3
            }]
        }));
        assert!(result.iter().any(|event| matches!(
            event,
            Event::Messages { messages, .. }
                if messages.len() == 1
                    && messages[0].id == "scheduled"
                    && messages[0].timestamp == 2000
                    && matches!(&messages[0].content, Content::Text { text, .. }
                        if text == "Revealed scheduled text")
        )));
        assert!(
            !result.iter().any(|event| matches!(event, Event::Incoming { .. })),
            "replacing the placeholder must not notify twice"
        );
        assert_eq!(mapping.chats[GROUP].unread, 1);
        assert_eq!(mapping.chats[GROUP].last_activity, 2000);
        assert_eq!(
            mapping.chats[GROUP].last.as_ref().unwrap().summary,
            "Revealed scheduled text"
        );
    }

    #[test]
    fn an_expired_frame_only_removes_and_cannot_notify_or_update_the_preview() {
        let mut mapping = Mapping::default();
        let row = |ephemeral| json!({
            "id": "vanished", "chat": DIRECT, "fromMe": false, "ts": 1,
            "kind": "text", "text": "synthetic temporary text", "status": 3,
            "ephemeral": ephemeral
        });
        let initial = json!({
            "event": "messages", "origin": "history",
            "messages": [row(json!({"kind": "disappearing", "expiresAt": i64::MAX}))]
        });
        assert!(mapping.events(&initial).iter().any(|event| matches!(event, Event::Messages { .. })));

        let late = json!({
            "event": "messages", "origin": "live",
            "messages": [row(Value::Null), row(json!({"kind": "disappearing", "expiresAt": 1}))]
        });
        assert!(matches!(
            &mapping.events(&late)[..],
            [Event::MessageDeleted { chat, id }] if chat == DIRECT && id == "vanished"
        ));
        assert!(mapping.chats[DIRECT].last.is_none());
        assert!(mapping.messages[DIRECT].is_empty());
    }

    #[test]
    fn chat_patches_preserve_existing_fields_and_distinguish_unmute() {
        let mut mapping = Mapping::default();
        let initial = mapping.events(&json!({
            "event": "chats",
            "chats": [{"id": GROUP, "name": "A group", "ts": 20, "unread": -1,
                "mutedUntil": BRIDGE_MUTE_FOREVER, "pinned": true, "archived": true,
                "disappearing": 86400}]
        }));
        assert!(matches!(&initial[..], [Event::ChatUpdated(chat)]
            if chat.marked_unread && chat.muted_until == Some(0)));
        let updated = mapping.events(&json!({
            "event": "chats", "chats": [{"id": GROUP, "mutedUntil": 0, "unread": 0}]
        }));
        assert!(matches!(&updated[..], [Event::ChatUpdated(chat)]
            if chat.id == GROUP && chat.name == "A group" && chat.group_subject_known
                && chat.archived && chat.pinned && chat.last_activity == 20
                && chat.ephemeral_expiration == Some(86400) && !chat.marked_unread
                && chat.muted_until.is_none()));
    }

    #[test]
    fn contact_patches_keep_saved_and_push_names_separate() {
        let mut mapping = Mapping::default();
        mapping
            .events(&json!({"event": "contacts", "contacts": [{"id": DIRECT, "name": "Saved"}]}));
        let result = mapping.events(&json!({
            "event": "contacts", "contacts": [{"id": DIRECT, "notify": "Push"}, {"id": PERSON, "notify": "Another"}]
        }));
        let [Event::Contacts(contacts)] = &result[..] else {
            panic!("{result:?}")
        };
        assert_eq!(contacts[0].full_name.as_deref(), Some("Saved"));
        assert_eq!(contacts[0].push_name.as_deref(), Some("Push"));
        assert!(contacts[0].saved);
        assert!(!contacts[1].saved);
    }

    #[test]
    fn origin_controls_unread_notifications_and_replay() {
        let mut mapping = Mapping::default();
        let send = |origin, id, ts| {
            json!({
                "event": "messages", "origin": origin,
                "messages": [{"id": id, "chat": DIRECT, "fromMe": false, "ts": ts,
                    "kind": "text", "text": "Synthetic message", "status": 3}, {"id": ""}]
            })
        };
        let history = send("history", "a", 1);
        let offline = send("offline", "b", 2);
        let live = send("live", "c", 3);
        let result = mapping.events(&history);
        assert!(
            matches!(&result[..], [Event::ChatUpdated(chat), Event::Messages { messages, .. }]
            if chat.unread == 0 && messages[0].sender == DIRECT && messages[0].status == Delivery::None)
        );
        let result = mapping.events(&offline);
        assert!(
            matches!(&result[..], [Event::ChatUpdated(chat), Event::Messages { .. }, Event::Incoming { notify: false, .. }]
            if chat.unread == 1)
        );
        let result = mapping.events(&live);
        assert!(
            matches!(&result[..], [Event::ChatUpdated(chat), Event::Messages { .. }, Event::Incoming { notify: true, .. }]
            if chat.unread == 2)
        );
        let result = mapping.events(&live);
        assert!(
            matches!(&result[..], [Event::ChatUpdated(chat), Event::Messages { .. }]
            if chat.unread == 2)
        );
    }

    #[test]
    fn image_metadata_quotes_and_mentions_are_kept_but_view_once_is_a_placeholder() {
        let result = events(&json!({
            "event": "messages", "origin": "history", "messages": [
                {"id": "once", "chat": GROUP, "ts": 2, "fromMe": false, "sender": PERSON,
                    "kind": "viewOnce", "text": "", "status": 3, "thumb": "AQID"},
                {"id": "photo", "chat": GROUP, "ts": 1, "fromMe": false, "sender": PERSON,
                    "senderName": "Sender", "kind": "image", "text": "Caption", "status": 3,
                    "media": {"mime": "image/jpeg", "size": 123, "width": 16, "height": 8},
                    "thumb": "AQID", "quote": {"id": "original", "sender": DIRECT, "text": "Quoted"},
                    "forwarded": 2, "album": "album", "mentions": [{"id": PERSON, "user": "15550000011"}]}
            ]
        }));
        let [
            Event::ChatUpdated(_),
            Event::Messages {
                messages,
                older: false,
                complete: false,
                ..
            },
        ] = &result[..]
        else {
            panic!("{result:?}")
        };
        let image = &messages[0];
        assert!(
            matches!(&image.content, Content::Image { caption, media, .. }
            if caption.as_deref() == Some("Caption") && media.album.as_deref() == Some("album")
                && media.size == 123 && media.width == Some(16) && media.height == Some(8))
        );
        assert_eq!(image.thumbnail, Some(vec![1, 2, 3]));
        assert_eq!(image.quoted.as_ref().unwrap().sender, DIRECT);
        assert_eq!(image.mentions[0].id, PERSON);
        assert!(image.forwarded);
        assert!(matches!(
            messages[1].content,
            Content::PhoneOnly {
                view_once: true,
                once: None,
                ..
            }
        ));
        assert!(messages[1].thumbnail.is_none());
    }

    #[test]
    fn early_direct_receipts_are_applied_without_regressing_delivery() {
        let mut mapping = Mapping::default();
        mapping.events(&json!({
            "event": "receipts", "updates": [{"chat": DIRECT, "id": "voice", "person": DIRECT,
                "delivered": 15, "read": 18, "played": 21}]
        }));
        let result = mapping.events(&json!({
            "event": "messages", "origin": "history", "messages": [{"id": "voice", "chat": DIRECT,
                "ts": 10, "fromMe": true, "sender": PERSON, "kind": "voice", "text": "", "status": 2,
                "media": {"seconds": 2, "waveform": "AQID"}}]
        }));
        let [_, Event::Messages { messages, .. }] = &result[..] else {
            panic!("{result:?}")
        };
        assert_eq!(messages[0].status, Delivery::Played);
        assert_eq!(messages[0].delivered_at, Some(15));
        assert_eq!(messages[0].read_at, Some(18));
        assert!(
            matches!(&messages[0].content, Content::Audio { waveform, seconds: Some(2), voice_note: true, .. }
            if waveform == &[1, 2, 3])
        );
        assert!(
            mapping
                .events(&json!({
                    "event": "status", "updates": [{"chat": DIRECT, "id": "voice", "status": 3}]
                }))
                .is_empty()
        );
    }

    #[test]
    fn group_receipts_accumulate_independently_by_message_and_recipient() {
        let mut mapping = Mapping::default();
        mapping.events(&json!({"event": "messages", "origin": "live", "messages": [
            {"id": "a", "chat": GROUP, "ts": 1, "fromMe": true, "kind": "text", "text": "First", "status": 2}
        ]}));
        mapping.events(&json!({"event": "receipts", "updates": [
            {"chat": GROUP, "id": "a", "person": DIRECT, "delivered": 8, "read": 12}
        ]}));
        let result = mapping.events(&json!({"event": "receipts", "updates": [
            {"chat": GROUP, "id": "a", "person": DIRECT, "delivered": 10, "read": 11},
            {"chat": GROUP, "id": "a", "person": PERSON, "delivered": 20},
            {"chat": GROUP, "id": "b", "person": PERSON, "delivered": 22}
        ]}));
        let [Event::Receipts(first), Event::Receipts(second)] = &result[..] else {
            panic!("{result:?}")
        };
        assert_eq!(first.message, "a");
        assert_eq!(first.recipients.len(), 2);
        assert_eq!(first.recipients[0].delivered_at, Some(8));
        assert_eq!(first.recipients[0].read_at, Some(11));
        assert_eq!(second.message, "b");
        assert_eq!(second.recipients.len(), 1);
        assert!(!first.audience_known());
    }

    #[test]
    fn presence_clears_the_previous_group_participant_and_history_reports_progress() {
        let mut mapping = Mapping::default();
        let recording = mapping.events(&json!({
            "event": "presence", "chat": GROUP, "participant": PERSON,
            "online": true, "typing": true, "recording": true
        }));
        assert!(
            matches!(&recording[..], [Event::Presence { online: true, .. },
            Event::Typing { activity: Some(ChatActivity::RecordingAudio), sender, .. }]
            if sender == PERSON)
        );
        let stopped = mapping.events(&json!({
            "event": "presence", "chat": GROUP, "online": false, "typing": false, "lastSeen": 0
        }));
        assert!(
            matches!(&stopped[..], [Event::Presence { online: false, last_seen: None, .. },
            Event::Typing { activity: None, sender, .. }, ..] if sender == PERSON)
        );
        assert!(matches!(
            &events(&json!({"event": "history", "progress": 42}))[..],
            [Event::Syncing(true), Event::SyncProgress(42)]
        ));
        assert!(matches!(
            &events(&json!({"event": "history", "progress": 100}))[..],
            [Event::SyncProgress(100), Event::Syncing(false)]
        ));
        assert!(matches!(
            &events(&json!({"event": "history", "progress": null}))[..],
            [Event::Syncing(true)]
        ));
        assert!(matches!(
            &events(&json!({"event": "history", "progress": 150}))[..],
            [Event::SyncProgress(100), Event::Syncing(false)]
        ));
        assert!(events(&json!({"event": "history", "progress": "unknown"})).is_empty());
        assert!(events(&json!({"event": "connection", "state": "open"})).is_empty());
    }

    #[test]
    fn location_checks_coordinates_including_zero_and_boundary_values() {
        assert!(
            matches!(content(&Value::Null, "location", "0, -180"), Content::Location { latitude, longitude, .. }
                if latitude == 0.0 && longitude == -180.0)
        );
        assert!(
            matches!(content(&Value::Null, "location", " -32.5, 80"), Content::Location { latitude, longitude, .. }
                if latitude == -32.5 && longitude == 80.0)
        );
        assert!(matches!(
            content(&Value::Null, "location", "NaN, 80"),
            Content::Unsupported { .. }
        ));
        assert!(matches!(
            content(&Value::Null, "location", "91, 80"),
            Content::Unsupported { .. }
        ));
    }

    #[test]
    fn replayed_poll_creation_keeps_the_separate_tally() {
        let frame = json!({
            "id": "poll", "chat": DIRECT, "fromMe": false, "ts": 20,
            "kind": "poll", "text": "Pick one", "status": 2,
        });
        let mut replay = message(&frame).unwrap();
        let mut previous = replay.clone();
        previous.content = Content::Poll {
            question: "Pick one".into(),
            options: vec!["First".into(), "Second".into()],
            state: PollState {
                selectable: 1,
                counts: vec![1, 0],
                selected: vec![0],
                voters: 1,
                can_vote: true,
                ..PollState::default()
            },
        };
        preserve_poll(&mut replay, &previous);
        assert_eq!(replay.content, previous.content);
    }
}
