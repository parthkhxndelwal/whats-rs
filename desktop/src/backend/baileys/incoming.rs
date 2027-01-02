//! Archive updates for durable bridge metadata frames.

use std::collections::{BTreeSet, HashSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::*;
use crate::archive::{Pinner, Result};
use crate::blocking::Blocklist;
use crate::model::{Content, LinkPreview, MentionRef, PinDuration};

const BLOCKLIST_KEY: &str = "baileys_blocklist";

pub(super) fn persist(archive: &Archive, value: &Value) -> Result<Option<Vec<Event>>> {
    let mut events = Vec::new();
    match value["event"].as_str() {
        Some("callHistory") => return calling::persist(archive, value),
        Some("edit") => edit(archive, value, &mut events)?,
        Some("reaction") => reaction(archive, value, &mut events)?,
        Some("mark") if value["gone"].as_bool() != Some(true) => {
            mark(archive, value, &mut events)?;
        }
        Some("blocklist") => events.extend(chats::persist_blocklist(archive, value)?),
        Some("members") => members(archive, value, &mut events)?,
        Some("merge") => merge(archive, value, &mut events)?,
        Some("forwarded") => backfill(archive, value, &mut events)?,
        _ => return Ok(None),
    }
    Ok(Some(events))
}

fn target(value: &Value) -> Option<(&str, &str)> {
    Some((field(value, "chat")?, field(value, "id")?))
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value[name].as_str().filter(|text| !text.trim().is_empty())
}

fn mentions(rows: &[Value]) -> Vec<MentionRef> {
    rows.iter()
        .filter_map(|row| {
            Some(MentionRef {
                id: field(row, "id")?.to_owned(),
                user: field(row, "user")?.to_owned(),
            })
        })
        .collect()
}

fn edit(archive: &Archive, value: &Value, events: &mut Vec<Event>) -> Result<()> {
    let (Some((chat, id)), Some(text)) = (target(value), value["text"].as_str()) else {
        return Ok(());
    };
    let Some(mut message) = archive.message(chat, id)? else {
        return Ok(());
    };
    match &mut message.content {
        Content::Image { caption, .. }
        | Content::Video { caption, .. }
        | Content::Document { caption, .. } => {
            *caption = (!text.is_empty()).then(|| text.to_owned());
        }
        Content::Text { .. } => {
            message.content = Content::Text {
                text: text.into(),
                preview: None,
            };
        }
        _ => return Ok(()),
    }
    // Older edit frames did not send mentions; an explicit empty list clears them.
    if let Some(rows) = value["mentions"].as_array() {
        message.mentions = mentions(rows);
    }
    if archive.set_edited_content(chat, id, &message.content, &message.mentions)? {
        message.edited = true;
        events.push(Event::MessageUpdated(Box::new(message)));
        events.push(Event::ChatSharedChanged(chat.into()));
        push_pins(archive, chat, now(), events)?;
        push_chat(archive, chat, events)?;
    }
    Ok(())
}

fn reaction(archive: &Archive, value: &Value, events: &mut Vec<Event>) -> Result<()> {
    let (Some((chat, id)), Some(sender), Some(emoji)) = (
        target(value),
        field(value, "sender"),
        value["emoji"].as_str(),
    ) else {
        return Ok(());
    };
    if archive
        .message(chat, id)?
        .is_none_or(|row| matches!(row.content, Content::Revoked))
    {
        return Ok(());
    }
    let from_me = archive.meta(ACCOUNT_KEY)?.as_deref() == Some(sender);
    if let Some(row) = archive.set_reaction(chat, id, sender, from_me, emoji.trim())? {
        events.push(Event::MessageUpdated(Box::new(row)));
    }
    Ok(())
}

fn mark(archive: &Archive, value: &Value, events: &mut Vec<Event>) -> Result<()> {
    let Some((chat, id)) = target(value) else {
        return Ok(());
    };
    let at = now();
    if let Some(starred) = value["starred"].as_bool()
        && !archive.message_removed(chat, id)?
        && !archive
            .message(chat, id)?
            .is_some_and(|row| matches!(row.content, Content::Revoked))
        && archive.set_star(chat, id, starred, at, false)?
    {
        events.push(Event::StarChanged {
            chat: chat.into(),
            message: id.into(),
            starred,
            local: false,
        });
    }
    if let Some(pinned) = value["pinned"].as_bool()
        && persist_pin(archive, chat, id, pinned, value, at)?
    {
        push_pins(archive, chat, at, events)?;
    }
    Ok(())
}

fn persist_pin(
    archive: &Archive,
    chat: &str,
    id: &str,
    pinned: bool,
    value: &Value,
    now: i64,
) -> Result<bool> {
    let pinned_at = value["pinnedAt"].as_i64().filter(|&at| at > 0);
    let at = pinned_at.unwrap_or(now);
    if !pinned {
        return archive.unpin(chat, id, at);
    }
    let duration = value["pinDuration"]
        .as_i64()
        .and_then(actions::pin_duration);
    if duration.is_none()
        && archive
            .chat_pins(chat, pinned_at.unwrap_or(0))?
            .iter()
            .any(|pin| pin.id == id && pinned_at.is_none_or(|at| at == pin.pinned_at))
    {
        // An echo without duration must not extend an already recorded pin.
        return Ok(false);
    }
    let expires_at = at.saturating_add(duration.unwrap_or(PinDuration::Days30).secs());
    let pinner = Pinner {
        by_me: false,
        sender: String::new(),
    };
    archive.pin_from(chat, id, at, expires_at, &pinner)
}

/// Keep the original bubble when the caller has identified a revoke for everyone.
pub(super) fn revoke(
    archive: &Archive,
    chat: &str,
    id: &str,
    events: &mut Vec<Event>,
) -> Result<()> {
    if archive.set_content(chat, id, &Content::Revoked, false)? {
        if archive.starred_ids(chat)?.contains(id) {
            archive.unstar(chat, id, now())?;
            events.push(Event::StarChanged {
                chat: chat.into(),
                message: id.into(),
                starred: false,
                local: false,
            });
        }
        if let Some(row) = archive.message(chat, id)? {
            events.push(Event::MessageUpdated(Box::new(row)));
        }
        events.push(Event::ChatSharedChanged(chat.into()));
        push_pins(archive, chat, now(), events)?;
        push_chat(archive, chat, events)?;
    }
    Ok(())
}

fn push_chat(archive: &Archive, chat: &str, events: &mut Vec<Event>) -> Result<()> {
    if let Some(row) = archive.chat(chat)? {
        events.push(Event::ChatUpdated(Box::new(row)));
    }
    Ok(())
}

fn push_pins(archive: &Archive, chat: &str, at: i64, events: &mut Vec<Event>) -> Result<()> {
    let items = if archive.chat(chat)?.is_some_and(|row| row.locked) {
        Vec::new()
    } else {
        archive.chat_pins(chat, at)?
    };
    events.push(Event::Pins {
        chat: chat.into(),
        items,
    });
    Ok(())
}

fn blocklist(archive: &Archive) -> Result<Blocklist> {
    let ids = archive
        .meta(BLOCKLIST_KEY)?
        .and_then(|stored| serde_json::from_str(&stored).ok());
    Ok(Blocklist {
        ids,
        ..Blocklist::default()
    })
}

fn members(archive: &Archive, value: &Value, events: &mut Vec<Event>) -> Result<()> {
    let (Some(chat), Some(people)) = (field(value, "chat"), value["people"].as_array()) else {
        return Ok(());
    };
    if ChatKind::from_id(chat) != ChatKind::Group {
        return Ok(());
    }
    let mut seen = HashSet::new();
    let people: Vec<_> = people
        .iter()
        .filter_map(Value::as_str)
        .filter(|person| !person.trim().is_empty() && seen.insert(*person))
        .map(str::to_owned)
        .collect();
    archive.ensure_chat(chat, chat)?;
    archive.set_participants(chat, &people)?;
    push_chat(archive, chat, events)
}

fn merge(archive: &Archive, value: &Value, events: &mut Vec<Event>) -> Result<()> {
    let (Some(from), Some(to)) = (field(value, "from"), field(value, "to")) else {
        return Ok(());
    };
    let (Some(lid), Some(phone)) = (
        from.strip_suffix("@lid").filter(|id| !id.is_empty()),
        to.strip_suffix("@s.whatsapp.net")
            .filter(|id| !id.is_empty()),
    ) else {
        return Ok(());
    };
    archive.put_lid(lid, phone)?;
    let mut state = blocklist(archive)?;
    if let Some(ids) = &mut state.ids
        && ids.remove(from)
    {
        ids.insert(to.into());
        chats::persist_blocklist(
            archive,
            &json!({
                "event": "chats",
                "chats": [{"id": from, "blocked": false}, {"id": to, "blocked": true}],
            }),
        )?;
    }
    let mut chats = archive.chats()?;
    for chat in &mut chats {
        if chat.participants.iter().any(|person| person == from) {
            let mut seen = HashSet::new();
            chat.participants.retain_mut(|person| {
                if person.as_str() == from {
                    *person = to.into();
                }
                seen.insert(person.clone())
            });
            archive.set_participants(&chat.id, &chat.participants)?;
        }
    }
    events.push(Event::BlocklistMapped {
        from: from.into(),
        to: to.into(),
        chats,
        state,
    });
    events.push(Event::Contacts(archive.contacts()?));
    Ok(())
}

fn backfill(archive: &Archive, value: &Value, events: &mut Vec<Event>) -> Result<()> {
    let mut changed = BTreeSet::new();
    for kind in [
        "messages",
        "mentions",
        "albums",
        "waveforms",
        "previews",
        "viewOnce",
    ] {
        for row in value[kind].as_array().into_iter().flatten() {
            let Some((chat, id)) = target(row) else {
                continue;
            };
            let Some(mut message) = archive.message(chat, id)? else {
                continue;
            };
            if matches!(message.content, Content::Revoked) {
                continue;
            }
            match kind {
                "messages" if row["count"].as_u64().is_some_and(|count| count > 0) => {
                    message.forwarded = true;
                }
                "mentions" if !message.edited => {
                    let Some(rows) = row["mentions"].as_array() else {
                        continue;
                    };
                    message.mentions = mentions(rows);
                }
                "albums" => {
                    if let Some(parent) = field(row, "album") {
                        let Some(media) = message.content.media_mut() else {
                            continue;
                        };
                        media.album = Some(parent.into());
                        if let Some(index) = row["albumIndex"].as_i64() {
                            archive.set_album_index(chat, id, index)?;
                        }
                    } else {
                        // Older bridges filed the protocol header as an unsupported row.
                        if matches!(&message.content, Content::Unsupported { what } if what == "Album")
                            && archive.remove_hidden_message(chat, id)?
                        {
                            events.push(Event::MessageDeleted { chat: chat.into(), id: id.into() });
                            push_chat(archive, chat, events)?;
                        }
                        continue;
                    }
                }
                "waveforms" => {
                    let (Content::Audio { waveform, .. }, Some(wave)) = (
                        &mut message.content,
                        decoded(row, "waveform")
                            .filter(|wave| wave.len() <= 256 && wave.iter().any(|&bar| bar != 0)),
                    ) else {
                        continue;
                    };
                    *waveform = wave;
                }
                "previews"
                    if !message.edited && !matches!(message.content, Content::PhoneOnly { .. }) =>
                {
                    if let Content::Text { preview, .. } = &mut message.content
                        && let Some(link) = link_preview(&row["link"])
                    {
                        *preview = Some(link);
                    }
                    message.thumbnail = message.thumbnail.or_else(|| decoded(row, "thumb"));
                }
                "viewOnce" => {
                    message.content = Content::PhoneOnly {
                        view_once: true,
                        live_location: false,
                        once: None,
                    };
                    message.mentions.clear();
                }
                _ => continue,
            }
            archive.set_derived(
                chat,
                id,
                &message.content,
                &message.mentions,
                message.thumbnail.as_deref(),
                message.forwarded,
            )?;
            changed.insert((chat, id));
        }
    }
    let mut chats = BTreeSet::new();
    for (chat, id) in changed {
        if let Some(row) = archive.message(chat, id)? {
            events.push(Event::MessageUpdated(Box::new(row)));
            chats.insert(chat);
        }
    }
    for chat in chats {
        events.push(Event::ChatSharedChanged(chat.into()));
        push_chat(archive, chat, events)?;
    }
    Ok(())
}

fn decoded(value: &Value, name: &str) -> Option<Vec<u8>> {
    STANDARD.decode(field(value, name)?).ok()
}

fn link_preview(value: &Value) -> Option<LinkPreview> {
    Some(LinkPreview {
        url: crate::safety::preview_url(field(value, "url")?)?,
        title: field(value, "title").map(str::to_owned),
        description: field(value, "text").map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: &str = "15550000001@s.whatsapp.net";
    const OTHER: &str = "15550000002@s.whatsapp.net";
    const ME: &str = "15550000003@s.whatsapp.net";
    const GROUP: &str = "120363000000001@g.us";
    const ID: &str = "shared-fixture-id";

    fn insert(archive: &Archive, chat: &str, kind: &str) {
        let frame = json!({
            "event": "messages", "origin": "history", "messages": [{
                "chat": chat, "id": ID, "kind": kind, "text": "original",
                "ts": 123, "fromMe": false, "status": 2, "sender": OTHER
            }]
        });
        for event in baileys_mapping::events(&frame) {
            if let Event::Messages { chat, messages, .. } = event {
                archive.ensure_chat(&chat, &chat).unwrap();
                for message in messages {
                    archive.insert_message(&message, None).unwrap();
                }
            }
        }
    }

    fn apply(archive: &Archive, frame: Value) -> Vec<Event> {
        persist(archive, &frame).unwrap().unwrap()
    }

    #[test]
    fn reaction_replaces_and_removes_only_its_sender_in_the_target_chat() {
        let archive = Archive::in_memory().unwrap();
        archive.set_meta(ACCOUNT_KEY, ME).unwrap();
        insert(&archive, CHAT, "text");
        insert(&archive, OTHER, "text");
        for (sender, emoji) in [(ME, "👍"), (OTHER, "💛"), (ME, "🎉")] {
            let events = apply(
                &archive,
                json!({
                    "event": "reaction", "chat": CHAT, "id": ID, "sender": sender, "emoji": emoji,
                }),
            );
            assert!(matches!(&events[..], [Event::MessageUpdated(row)] if row.chat == CHAT));
        }
        let row = archive.message(CHAT, ID).unwrap().unwrap();
        assert_eq!(row.reactions.len(), 2);
        assert!(row.reactions.iter().any(|r| r.from_me && r.emoji == "🎉"));
        assert!(
            archive
                .message(OTHER, ID)
                .unwrap()
                .unwrap()
                .reactions
                .is_empty()
        );
        apply(
            &archive,
            json!({
                "event": "reaction", "chat": CHAT, "id": ID, "sender": ME, "emoji": "",
            }),
        );
        let row = archive.message(CHAT, ID).unwrap().unwrap();
        assert_eq!(row.reactions.len(), 1);
        assert_eq!(row.reactions[0].sender, OTHER);
    }

    #[test]
    fn edits_preserve_attachments_and_distinguish_omitted_and_empty_mentions() {
        let archive = Archive::in_memory().unwrap();
        insert(&archive, CHAT, "image");
        insert(&archive, OTHER, "text");
        apply(
            &archive,
            json!({
                "event": "edit", "chat": CHAT, "id": ID, "text": "caption",
                "mentions": [{"id": OTHER, "user": "15550000002"}],
            }),
        );
        apply(
            &archive,
            json!({"event": "edit", "chat": CHAT, "id": ID, "text": "new caption"}),
        );
        let row = archive.message(CHAT, ID).unwrap().unwrap();
        assert!(
            matches!(row.content, Content::Image { caption: Some(ref caption), .. } if caption == "new caption")
        );
        assert!(row.edited);
        assert_eq!(row.mentions[0].id, OTHER);
        apply(
            &archive,
            json!({"event": "edit", "chat": CHAT, "id": ID, "text": "", "mentions": []}),
        );
        assert!(
            archive
                .message(CHAT, ID)
                .unwrap()
                .unwrap()
                .mentions
                .is_empty()
        );
        assert!(!archive.message(OTHER, ID).unwrap().unwrap().edited);
    }

    #[test]
    fn marks_are_independent_and_revoke_preserves_the_bubble() {
        let archive = Archive::in_memory().unwrap();
        insert(&archive, CHAT, "text");
        insert(&archive, OTHER, "text");
        let events = apply(
            &archive,
            json!({
                "event": "mark", "chat": CHAT, "id": ID, "starred": true, "pinned": true,
            }),
        );
        assert!(
            matches!(&events[..], [Event::StarChanged { local: false, .. }, Event::Pins { items, .. }] if items.len() == 1)
        );
        apply(
            &archive,
            json!({"event": "mark", "chat": CHAT, "id": ID, "starred": false}),
        );
        assert!(!archive.starred_ids(CHAT).unwrap().contains(ID));
        assert!(archive.pinned_ids(CHAT, now()).unwrap().contains(ID));
        assert!(archive.pinned_ids(OTHER, now()).unwrap().is_empty());
        let mut events = Vec::new();
        revoke(&archive, CHAT, ID, &mut events).unwrap();
        assert!(events.iter().any(|event| matches!(event, Event::MessageUpdated(row) if matches!(row.content, Content::Revoked))));
        assert!(archive.pinned_ids(CHAT, now()).unwrap().is_empty());
        assert!(!archive.message(OTHER, ID).unwrap().unwrap().edited);
        assert!(
            apply(
                &archive,
                json!({
                    "event": "edit", "chat": CHAT, "id": ID, "text": "should stay revoked",
                })
            )
            .is_empty()
        );
        for event in [
            json!({"event": "delete", "chat": CHAT, "id": ID}),
            json!({"event": "mark", "chat": CHAT, "id": ID, "gone": true, "pinned": true}),
            json!({"event": "pollResults", "chat": CHAT, "id": ID}),
        ] {
            assert!(persist(&archive, &event).unwrap().is_none());
        }
    }

    #[test]
    fn an_expired_timed_pin_is_not_revived_by_replay_or_a_legacy_echo() {
        let archive = Archive::in_memory().unwrap();
        insert(&archive, CHAT, "text");
        let pinned_at = now() - PinDuration::Hours24.secs() - 60;
        let frame = json!({
            "event": "mark", "chat": CHAT, "id": ID,
            "pinned": true, "pinnedAt": pinned_at, "pinDuration": 86400,
        });
        apply(&archive, frame.clone());
        apply(&archive, frame);
        apply(
            &archive,
            json!({
                "event": "mark", "chat": CHAT, "id": ID, "pinned": true,
            }),
        );
        assert!(archive.chat_pins(CHAT, now()).unwrap().is_empty());
        let original = archive.chat_pins(CHAT, pinned_at).unwrap();
        assert_eq!(
            original[0].expires_at,
            pinned_at + PinDuration::Hours24.secs()
        );
    }

    #[test]
    fn member_and_blocklist_snapshots_replace_and_follow_privacy_merges() {
        const LID: &str = "987654321@lid";
        let archive = Archive::in_memory().unwrap();
        insert(&archive, LID, "text");
        apply(
            &archive,
            json!({"event": "members", "chat": GROUP, "people": [LID, CHAT, LID]}),
        );
        apply(
            &archive,
            json!({"event": "blocklist", "chats": [LID, OTHER]}),
        );
        let events = apply(&archive, json!({"event": "merge", "from": LID, "to": CHAT}));
        assert!(events.iter().any(|event| matches!(event, Event::BlocklistMapped { state, .. } if state.contains(CHAT) && !state.contains(LID))));
        assert!(archive.message(LID, ID).unwrap().is_none());
        assert!(archive.message(CHAT, ID).unwrap().is_some());
        assert_eq!(archive.chat(GROUP).unwrap().unwrap().participants, [CHAT]);
        apply(
            &archive,
            json!({"event": "members", "chat": GROUP, "people": []}),
        );
        apply(&archive, json!({"event": "blocklist", "chats": []}));
        assert!(
            archive
                .chat(GROUP)
                .unwrap()
                .unwrap()
                .participants
                .is_empty()
        );
        assert!(blocklist(&archive).unwrap().ids.unwrap().is_empty());
    }

    #[test]
    fn backfill_does_not_replace_an_edit_or_cross_chats() {
        let archive = Archive::in_memory().unwrap();
        insert(&archive, CHAT, "text");
        insert(&archive, OTHER, "text");
        apply(
            &archive,
            json!({"event": "edit", "chat": CHAT, "id": ID, "text": "new"}),
        );
        apply(
            &archive,
            json!({
                "event": "forwarded",
                "messages": [{"chat": CHAT, "id": ID, "count": 5}],
                "mentions": [{"chat": CHAT, "id": ID, "mentions": [{"id": OTHER, "user": "old"}]}],
                "previews": [{"chat": CHAT, "id": ID, "link": {"url": "https://example.com", "title": "old"}}],
            }),
        );
        let row = archive.message(CHAT, ID).unwrap().unwrap();
        assert!(row.forwarded && row.edited && row.mentions.is_empty());
        assert!(matches!(row.content, Content::Text { text, preview: None } if text == "new"));
        assert!(!archive.message(OTHER, ID).unwrap().unwrap().forwarded);
    }
}
