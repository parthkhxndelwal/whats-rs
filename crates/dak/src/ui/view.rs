use super::theme::Palette;
use super::bubble::{self, Bubble, Piece, line};
use super::{Message as M, widgets::*, *};
use crate::store::{Mention, Pinned};
use iced::{
    Center, Fill, Right,
    widget::{button, column, container, image, row, scrollable, stack, text, text_input},
};
use std::borrow::Cow;
pub const THREAD: &str = "thread";
pub const CHATS: &str = "chats";
pub const LIST_TOP: f32 = 156.;

pub(super) fn time(ts: i64) -> String {
    let Some(d) = chrono::DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&chrono::Local)) else { return String::new() };
    match (chrono::Local::now().date_naive() - d.date_naive()).num_days() {
        ..=0 => d.format("%-I:%M %P").to_string(),
        1 => "Yesterday".into(),
        2..=6 => d.format("%A").to_string(),
        _ => d.format("%d/%m/%Y").to_string(),
    }
}

/// WhatsApp's wording for when someone was last seen, in local time.
pub fn last_seen(ts: i64) -> String {
    // Presence timestamps are Unix seconds; tolerate milliseconds from odd bridges.
    let ts = if ts > 10_000_000_000 { ts / 1000 } else { ts };
    let Some(d) = chrono::DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&chrono::Local)) else { return String::new() };
    let clock = d.format("%-I:%M %P");
    match (chrono::Local::now().date_naive() - d.date_naive()).num_days() {
        ..=0 => format!("last seen today at {clock}"),
        1 => format!("last seen yesterday at {clock}"),
        _ => format!("last seen {} at {clock}", d.format("%d/%m/%Y")),
    }
}

pub fn view(a: &App) -> Element<'_> {
    let p = a.p;
    let rail = (iced::Length::Fixed(RAIL_W), p.surface_rail);
    // The title bar continues the conversation header's colour, so the two
    // read as one bar instead of two stacked bands.
    let main = (Fill, if a.thread.is_some() { p.surface } else { p.ground });
    let under = if !a.linked {
        vec![(Fill, link_ground(p))]
    } else if a.side.locked || matches!(a.menu, Some(Menu::Photo(_))) {
        vec![(Fill, p.surface)]
    } else if a.size.0 >= 800.0 {
        vec![rail, (iced::Length::Fixed(a.list_width()), p.surface), main]
    } else {
        vec![rail, if a.thread.is_some() && a.screen == Screen::Chats { main } else { (Fill, p.surface) }]
    };
    // The call screen sits over the app, with notices still readable above it.
    let call_layer: Element = if a.call.is_some() { call::view(a) } else { gap(0.0, 0.0) };
    // Always a stack, so that a notice coming or going leaves the rest alone.
    let inside = stack![content(a), call_layer, a.problem.as_ref().map_or_else(|| gap(0.0, 0.0), |s| toast(a, s)), Element::new(Pointer(a.pointer.clone()))];
    frame::framed(p, a.maximized, under, inside.into())
}

/// A short notice in the corner, which leaves by itself.
fn toast<'a>(a: &'a App, words: &'a str) -> Element<'a> {
    let p = if a.p.dark { a.p } else { &theme::DARK };
    let close = button(container(draw(&icon::x, 18.0, p.ink_muted)).center(28)).padding(0).on_press(M::Dismiss).style(flat(None, p.line, p.ink, 14.0));
    let card = container(row![draw(&icon::alert, 20.0, p.danger), container(preview(words, p.ink)).max_width(360), close].spacing(12).align_y(Center))
        .padding(pad(10.0, 10.0, 10.0, 16.0))
        .style(move |_| container::Style {
            shadow: iced::Shadow { color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.35), offset: iced::Vector::new(0.0, 4.0), blur_radius: 16.0 },
            ..fill(p.surface_raised, 14.0)
        });
    container(bubble::reveal(card, a.problems, (0.0, 1.0), false)).width(Fill).height(Fill).align_y(iced::alignment::Vertical::Bottom).padding(20).into()
}

/// A text link, underlined like the ones on the real sign-in page.
fn hyperlink<'a>(p: &'static Palette, s: &'a str, m: Message) -> Element<'a> {
    let line = iced::widget::rich_text![iced::widget::span::<(), _>(s).underline(true)]
        .size(15)
        .font(MEDIUM)
        .color(p.ink);
    button(line).padding([6, 0]).style(flat(None, iced::Color::TRANSPARENT, p.ink, 0.)).on_press(m).into()
}

fn link_ground(p: &'static Palette) -> iced::Color {
    if p.dark { p.ground } else { iced::color!(0xfcf5eb) }
}

/// The sign-in screen: steps on one side, the code on the other.
fn link(a: &App) -> Element<'_> {
    use Message as M;
    let p = a.p;
    let narrow = a.size.0 < 820.;
    let steps: [&str; 3] = if a.by_phone {
        ["Enter your phone number to get a code", "On your phone, go to Linked devices, Link a device", "Tap Link with phone number and type the code"]
    } else {
        ["Open WhatsApp on your phone", "Go to Linked devices, then tap Link a device", "Point your phone at this screen to scan the QR code"]
    };
    let mut list = column![];
    for (n, step) in steps.into_iter().enumerate() {
        if n > 0 {
            list = list.push(container(boxed(gap(1., 20.), p.ink, 0.)).center_x(28));
        }
        let ring = container(preview((n + 1).to_string(), p.ink)).center(28).style(move |_| container::Style {
            border: iced::Border { color: p.ink, width: 1., radius: 14.0.into() },
            ..container::Style::default()
        });
        list = list.push(row![ring, body(step, p.ink).width(Fill)].spacing(14).align_y(Center));
    }
    let guide = column![display(if a.by_phone { "Enter code on phone" } else { "Scan to log in" }, p.ink), list].spacing(28).width(Fill);
    let mut side = column![].spacing(16).align_x(Center);
    if a.by_phone {
        let digits = a.phone.chars().filter(char::is_ascii_digit).count();
        side = side
            .push(text_input("Phone number with country code", &a.phone).on_input(M::Phone).padding(12))
            .push(primary(p, "Get pairing code", (8..=15).contains(&digits).then_some(M::Pair)));
        side = match &a.code {
            Some(Ok(s)) if s.is_empty() => side.push(body("Requesting code…", p.ink_muted)),
            Some(Ok(s)) => side.push(display(s, p.ink)),
            Some(Err(e)) => side.push(body(e, p.danger)),
            None => side,
        };
    } else if let Some((code, side_len)) = &a.qr {
        side = side.push(image(code.clone()).width(*side_len).height(*side_len).filter_method(image::FilterMethod::Nearest));
    } else {
        side = side.push(
            container(column![body("Waiting for QR code…", p.ink_muted), outline(p, "Reconnect", p.ink, M::Reconnect)].spacing(16).align_x(Center))
                .center_x(276)
                .center_y(276),
        );
    }
    side = side.push(hyperlink(p, if a.by_phone { "Log in with QR code" } else { "Log in with phone number" }, M::ByPhone(!a.by_phone)));
    let side = side.width(if narrow { Fill } else { iced::Length::Fixed(300.) });
    let inside: Element = if narrow { column![guide, side].spacing(28).into() } else { row![guide, side].spacing(40).align_y(Center).into() };
    let card = container(inside).padding(if narrow { 24 } else { 44 }).max_width(840).style(move |_| container::Style {
        border: iced::Border { color: if p.dark { p.line } else { p.ink }, width: 1., radius: 28.0.into() },
        ..fill(p.surface, 28.)
    });
    let ground = link_ground(p);
    let page = column![
        card,
        row![draw(&icon::lock, 16., p.ink_muted), preview("Your personal messages are end-to-end encrypted", p.ink_muted)].spacing(6).align_y(Center),
        meta("whats-rs is an unofficial client. WhatsApp may restrict your account.", p.ink_muted),
    ]
    .spacing(18)
    .align_x(Center);
    // Centred while it fits, and scrolled from the top when it does not.
    let page = container(page).center_x(Fill).padding(24);
    boxed(container(scrollable(page).style(scroll(p))).center_y(Fill), ground, 0.).width(Fill).height(Fill).into()
}

fn media_viewer<'a>(a: &'a App, v: &'a super::MediaViewer) -> Element<'a> {
    let p = a.p;
    let Some(m) = a.message(&v.id) else { return gap(0.0, 0.0) };
    let action = |label: &'static str, message| button(meta(label, p.ink))
        .padding([8, 12]).on_press(message).style(flat(Some(p.surface_raised), p.line, p.ink, 14.0));
    let icon_action = |glyph: &'static Icon, label: &'static str, message| iced::widget::tooltip(
        button(container(draw(glyph, 21.0, p.ink)).center(40)).padding(0)
            .on_press(message).style(flat(None, p.surface_raised, p.ink, 20.0)),
        boxed(meta(label, p.ink), p.surface_raised, 6.0).padding([5, 8]),
        iced::widget::tooltip::Position::Bottom,
    );
    let title = if m.from_me { "You" } else if !m.sender_name.is_empty() { m.sender_name.as_str() }
        else { a.chat(&v.chat).map_or("Media", |chat| chat.name.as_str()) };
    let sender = m.sender.as_deref().unwrap_or(&v.chat);
    let sender_info = row![avatar(p, sender, title, 40.0, a.avatar(sender)),
        column![strong(title, p.ink), meta(last_seen(m.ts).trim_start_matches("last seen ").to_owned(), p.ink_muted)]]
        .align_y(Center).spacing(10);
    let media_action = |m| M::MediaAction(Box::new(m));
    let mut tools = row![container(sender_info).width(Fill), action("−", M::MediaZoom(-1)), action("+", M::MediaZoom(1))]
        .align_y(Center).spacing(4);
    if a.size.0 >= 820.0 {
        tools = tools.push(action("Go to message", M::MediaJump))
            .push(icon_action(&icon::reply, "Reply", media_action(M::Reply(m.id.clone()))))
            .push(icon_action(&icon::star, if m.starred { "Unstar" } else { "Star" }, media_action(M::Star(m.id.clone()))))
            .push(icon_action(&icon::pin, if m.pinned { "Unpin" } else { "Pin" }, media_action(M::PinMessage(m.id.clone()))))
            .push(icon_action(&icon::smile, "React", media_action(M::Menu(Some(Menu::React(m.id.clone()))))))
            .push(icon_action(&icon::forward, "Forward", media_action(M::Menu(Some(Menu::Forward(a.together(&m.id)))))));
    }
    if m.path.is_some() { tools = tools.push(icon_action(&icon::download, "Download", M::MediaSave)); }
    tools = tools.push(action("More", M::MediaMenu)).push(icon_action(&icon::x, "Close", M::MediaClose));
    let picture: Element = if let Some(frame) = &v.frame {
        if v.zoom == 1 {
            image(frame.clone()).width(Fill).height(Fill).content_fit(iced::ContentFit::Contain).into()
        } else {
            let scale = v.zoom as f32 * 0.65;
            scrollable(image(frame.clone()).width(a.size.0 * scale).height(a.size.1 * scale)
                .content_fit(iced::ContentFit::Contain))
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::default(),
                    horizontal: scrollable::Scrollbar::default(),
                }).into()
        }
    } else {
        let label = if m.path.is_some() && m.kind == "video" && !v.playing { "Ready to play" } else { "Loading media…" };
        container(meta(v.error.as_deref().unwrap_or(label), p.ink_muted)).center(Fill).into()
    };
    let body = row![action("‹", M::MediaStep(-1)), container(picture).center(Fill), action("›", M::MediaStep(1))]
        .height(Fill).align_y(Center).spacing(8);
    let mut footer = row![container(meta(v.error.as_deref().unwrap_or(&m.text), p.ink_muted)).width(Fill)].spacing(8);
    if a.size.0 < 820.0 { footer = footer.push(action("Go to message", M::MediaJump)); }
    if m.path.is_some() && matches!(m.kind.as_str(), "video" | "gif" | "sticker") {
        let label = if v.playing { "Pause" } else if v.position > 0.0 { "Resume" } else { "Play" };
        footer = footer.push(action(label, M::MediaPlay));
        if m.kind == "video" {
            let seconds = v.position as u32;
            footer = footer.push(meta(format!("{}:{:02}", seconds / 60, seconds % 60), p.ink_muted))
                .push(action("−10s", M::MediaSeek(seconds.saturating_sub(10))))
                .push(action("+10s", M::MediaSeek((seconds + 10).min(m.seconds.unwrap_or(i64::MAX) as u32))))
                .push(action(if v.muted { "Unmute" } else { "Mute" }, M::MediaMute));
        }
    }
    let mut content = column![tools, body, footer].padding(16).spacing(10);
    if let Some(thread) = &a.thread {
        let gallery: Vec<_> = thread.messages.iter().filter(|m| m.pictured() || m.kind == "sticker").collect();
        if let Some(index) = gallery.iter().position(|m| m.id == v.id) {
            let mut filmstrip = row![].spacing(6);
            for item in &gallery[index.saturating_sub(2)..(index + 3).min(gallery.len())] {
                let thumbnail: Element = if let Some(pic) = thread.pictures.get(&item.id).or_else(|| thread.thumbs.get(&item.id)) {
                    image(pic.clone()).width(44).height(44).content_fit(iced::ContentFit::Cover).border_radius(6.0).into()
                } else {
                    container(meta(match item.kind.as_str() { "gif" => "GIF", "video" => "Video", "sticker" => "Sticker", _ => "Photo" }, p.ink_muted)).center(44).into()
                };
                filmstrip = filmstrip.push(button(thumbnail).padding(2).on_press(M::File(item.id.clone()))
                    .style(flat(Some(if item.id == v.id { p.accent } else { p.surface_raised }), p.line, p.ink, 7.0)));
            }
            content = content.push(container(filmstrip).center_x(Fill));
        }
    }
    boxed(content, p.ground, 0.0).width(Fill).height(Fill).into()
}

fn content(a: &App) -> Element<'_> {
    if !a.side.locked && let Some(viewer) = &a.media {
        return media_viewer(a, viewer);
    }
    let p = a.p;
    if !a.linked {
        return link(a);
    }
    let content: Element = if a.side.locked {
        boxed(panels::locked(a), p.surface, 0.).width(Fill).height(Fill).into()
    } else {
        let chats = round(&icon::chat, M::Go(Screen::Chats), matches!(a.screen, Screen::Chats).then_some(p.surface_raised), p.surface_raised, p.ink);
        let rail = boxed(column![chats, iced::widget::Space::new().height(Fill), panels::rail_face(a)].padding(10), p.surface_rail, 0.);
        let content: Element = if a.size.0 >= 800. {
            stack![row![panels::side(a), beside(a)], frame::Divider { at: a.list_width(), color: p.accent, line: p.line }].into()
        } else if a.thread.is_some() && a.screen == Screen::Chats {
            beside(a)
        } else {
            panels::side(a)
        };
        row![rail, content].height(Fill).into()
    };
    let base = column![content];
    // One that just closed stays a moment longer, to fade out.
    let gone = a.closing.as_ref().filter(|(_, at)| at.elapsed().as_millis() < 250).map(|(m, _)| m);
    let leaving = a.menu.is_none();
    let Some(menu) = a.menu.as_ref().or(gone) else {
        // Keep the same root and base child when adding a popup. Replacing the
        // root would discard the scrollables' state and reset their offsets.
        return stack![base].into();
    };
    // Dismissing sits on its own full-window layer, so a press outside the
    // popup closes the menu and never reaches the controls underneath it.
    let dismiss: Element = if leaving { iced::widget::Space::new().into() } else { button(iced::widget::Space::new().width(Fill).height(Fill))
        .width(Fill)
        .height(Fill)
        .padding(0)
        .style(flat(None, iced::Color::TRANSPARENT, p.ink, 0.))
        .on_press(M::Menu(None)).into() };
    let desktop = a.size.0 >= 800.0;
    // A menu that opens another one starts the movement again.
    let key = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        std::mem::discriminant(menu).hash(&mut hasher);
        (a.menu_more && matches!(menu, Menu::Message(_) | Menu::React(_))).hash(&mut hasher);
        hasher.finish()
    };
    let show = Show(key, leaving);
    match menu {
        // Logging out stays a confirmation, centred over the window.
        Menu::LogOut => {
            let body = MenuBody::dialog()
                .push(heading("Log out of whats-rs?", p.ink), 22.0)
                .item(p, &icon::logout, "Confirm logout", M::LogOut)
                .item(p, &icon::x, "Cancel", M::Menu(None));
            stack![base, dismiss, container(show.on(body.panel(p), MIDDLE)).center(Fill)].into()
        }
        // Opened from the down button in the chat list header.
        Menu::App => {
            let mut body = MenuBody::new();
            for entry in panels::app_menu() {
                body = match entry { Some((i, s, m)) => body.item(p, i, s, m), None => body.rule(p) };
            }
            let (left, top, from) = at_pointer(a.menu_at, body.width(), body.h, a.size);
            stack![base, dismiss, anchored(top, left, show.on(body.panel(p), from))].into()
        }
        Menu::OwnPhoto => {
            let mut body = MenuBody::new();
            for entry in panels::photo_menu(a) {
                body = match entry { Some((i, s, m)) => body.item(p, i, s, m), None => body.rule(p) };
            }
            let (left, top, from) = at_pointer(a.menu_at, body.width(), body.h, a.size);
            stack![base, dismiss, anchored(top, left, show.on(body.panel(p), from))].into()
        }
        Menu::DropPhoto => {
            let body = MenuBody::dialog()
                .push(heading("Remove your profile photo?", p.ink), 22.0)
                .item(p, &icon::trash, "Remove", M::Panel(Do::NoPhoto))
                .item(p, &icon::x, "Cancel", M::Menu(None));
            stack![base, dismiss, container(show.on(body.panel(p), MIDDLE)).center(Fill)].into()
        }
        Menu::Photo(id) => stack![base, dismiss, bubble::viewer(panels::photo_head(a, id), a.viewer.clone(), a.viewer_from, p.surface, leaving)].into(),
        Menu::JoinCall => stack![base, dismiss, container(show.on(join_popup(a), MIDDLE)).center(Fill)].into(),
        // Opened from a chat row's arrow or by right-click, at the pointer.
        Menu::Chat { id } => {
            let Some(c) = a.chat(id) else {
                return stack![base, dismiss].into();
            };
            let mut body = MenuBody::new()
                .item(
                    p,
                    &icon::pin,
                    if c.pinned { "Unpin" } else { "Pin" },
                    M::Flag(id.clone(), Flag::Pinned(!c.pinned)),
                )
                .item(
                    p,
                    &icon::archive,
                    if c.archived { "Unarchive" } else { "Archive" },
                    M::Flag(id.clone(), Flag::Archived(!c.archived)),
                )
                .item(
                    p,
                    &icon::belloff,
                    if c.muted { "Unmute" } else { "Mute for 8 hours" },
                    M::Flag(
                        id.clone(),
                        Flag::MutedUntil(if c.muted {
                            0
                        } else {
                            chrono::Utc::now().timestamp() + 28800
                        }),
                    ),
                );
            if c.unread != 0 {
                body = body.item(p, &icon::delivered, "Mark read", M::MarkRead(id.clone()));
            } else if c.last.is_some() {
                body = body.item(p, &icon::delivered, "Mark unread", M::Flag(id.clone(), Flag::Reminder(true)));
            }
            if a.thread.as_ref().is_some_and(|t| &t.chat == id) {
                body = body.item(p, &icon::x, "Close chat", M::Close);
            }
            let (left, top, from) = at_pointer(a.menu_at, body.width(), body.h, a.size);
            stack![base, dismiss, anchored(top, left, show.on(body.panel(p), from))].into()
        }
        // Opened from a message's arrow or by right-click, at the pointer.
        Menu::Message(id) | Menu::React(id) => {
            let Some(m) = a.message(id).filter(|m| m.kind != "deleted") else {
                return stack![base, dismiss].into();
            };
            let at = a.menu_at;
            let cheer = a.react_to(id);
            let whole = a.together(id);
            let react = container(emoji_tray(p, a.message(&cheer).map_or("", |m| &m.mine), |e| M::React(cheer.clone(), e))).padding(TRAY_PAD).style(move |t| { let mut s = menu_box(p)(t); s.border.radius = (EMOJI / 2.0 + TRAY_PAD).into(); s });
            let tray_h = EMOJI + TRAY_PAD * 2.0;
            let tray_w = EMOJI * 7.0 + TRAY_PAD * 2.0;
            let across = |left: f32, w: f32| left.min(a.size.0 - w - 8.0).max(8.0);
            if a.menu_more {
                let top = clamp_top(at.y - emoji::HEIGHT / 2.0, emoji::HEIGHT, a.size);
                let picker = a.picker.view(p, "Search reaction", |e| M::React(cheer.clone(), e));
                return stack![base, dismiss, anchored(top, across(at.x - emoji::WIDTH / 2.0, emoji::WIDTH), show.on(picker, MIDDLE))].into();
            }
            if matches!(menu, Menu::React(_)) {
                let top = clamp_top(at.y - tray_h - 14.0, tray_h, a.size);
                return stack![base, dismiss, anchored(top, across(at.x - tray_w / 2.0, tray_w), show.on(react, bubble::POP))].into();
            }
            let mut body = MenuBody::sized(176.0, 8.0, 0.0);
            if m.from_me && m.status >= 2 { body = body.item(p, &icon::info, "Message info", M::Info(Some(newest(a, &whole, id)))); }
            body = body.item(p, &icon::reply, "Reply", M::Reply(id.clone()));
            if m.from_me && m.kind == "text" && m.status >= 2 && a.composer.voice.is_none() {
                body = body.item(p, &icon::edit, "Edit", M::Amend(id.clone()));
            }
            if !m.text.trim().is_empty() {
                body = body.item(p, &icon::copy, "Copy", M::Copy(id.clone()));
            }
            let media = matches!(
                m.kind.as_str(),
                "image" | "video" | "gif" | "audio" | "voice" | "document" | "sticker" | "file"
            );
            let local = m
                .path
                .as_deref()
                .is_some_and(|path| std::path::Path::new(path).exists());
            // An album's photos open one by one, from the bubble.
            if whole.len() > 1 {
            } else if local {
                let i = if matches!(m.kind.as_str(), "image" | "video" | "gif" | "sticker") {
                    &icon::media
                } else {
                    &icon::file
                };
                body = body.item(p, i, "Open", M::File(id.clone()));
            } else if media && !a.fetching.contains(id) {
                body = body.item(p, &icon::download, "Download", M::File(id.clone()));
            }
            body = body.item(p, &icon::smile, "React", M::MoreReactions);
            // The rest needs a message WhatsApp already has.
            if m.status >= 2 {
                if m.kind != "viewOnce" {
                    body = body.item(p, &icon::forward, "Forward", M::Menu(Some(Menu::Forward(whole.clone()))));
                }
                body = body
                    .item(p, &icon::pin, if m.pinned { "Unpin" } else { "Pin" }, M::PinMessage(id.clone()))
                    .item(p, &icon::star, if m.starred { "Unstar" } else { "Star" }, M::Star(id.clone()))
                    .rule(p)
                    .item(p, &icon::trash, "Delete", M::Menu(Some(Menu::Delete(whole.clone()))));
            }
            let (left, top, from) = at_pointer(at, body.width(), body.h, a.size);
            // The emoji go above the menu, or below it at the top of the window.
            let above = top - tray_h - 6.0;
            let tray = if above >= 8.0 { above } else { top + body.h + 6.0 };
            stack![
                base,
                dismiss,
                anchored(tray, across(left, tray_w), show.on(react, bubble::POP)),
                anchored(top, left, show.on(body.panel(p), from))
            ]
            .into()
        }
        Menu::Delete(ids) => {
            let what = if ids.len() == 1 { "Delete message?".to_owned() } else { format!("Delete {} messages?", ids.len()) };
            let mut body = MenuBody::dialog().push(heading(what, p.ink), 22.0);
            if ids.iter().all(|id| a.message(id).is_some_and(|m| m.from_me)) {
                body = body.item(p, &icon::trash, "Delete for everyone", M::Remove { ids: ids.clone(), everyone: true });
            }
            let body = body
                .item(p, &icon::trash, "Delete for me", M::Remove { ids: ids.clone(), everyone: false })
                .item(p, &icon::x, "Cancel", M::Menu(None));
            stack![base, dismiss, container(show.on(body.panel(p), MIDDLE)).center(Fill)].into()
        }
        Menu::Forward(_) => {
            let q = a.forward_query.trim().to_lowercase();
            let mut body = MenuBody::sized(320.0, 16.0, 0.0)
                .push(heading("Forward to", p.ink), 30.0)
                .push(
                    text_input("Search name", &a.forward_query).id(FORWARD).on_input(M::ForwardQuery).padding(10),
                    40.0,
                );
            for c in a.chats.iter().filter(|c| c.name.to_lowercase().contains(&q)).take(7) {
                let row = row![avatar(p, &c.id, &c.name, 32.0, a.avatar(&c.id)), line(c.name.as_str(), 15.0, 20.0, REGULAR, p.ink)]
                    .spacing(12)
                    .align_y(Center);
                body = body.push(
                    button(row).width(Fill).padding([5, 8]).on_press(M::ForwardTo(c.id.clone())).style(flat(None, p.surface_raised, p.ink, 8.0)),
                    42.0,
                );
            }
            stack![base, dismiss, container(show.on(body.panel(p), MIDDLE)).center(Fill)].into()
        }
        // Who reacted, and with what.
        Menu::Reactions(id) => {
            let own = a.message(id).map_or("", |m| &m.mine);
            let mut list = column![];
            for (who, name, e) in &a.reactors {
                let me = !own.is_empty() && name == "You";
                let mut words = column![line(name, 15.0, 20.0, REGULAR, p.ink)].width(Fill);
                if me { words = words.push(meta("Click to remove", p.ink_muted)); }
                let row = row![avatar(p, who, name.trim_start_matches('~'), 36.0, a.avatar(who)), words, iced::widget::text(e).size(22.0)].spacing(12).align_y(Center);
                list = list.push(button(row).width(Fill).padding([6, 10]).on_press_maybe(me.then(|| M::React(id.clone(), ""))).style(flat(None, p.surface_raised, p.ink, 10.0)));
            }
            let rows = a.reactors.len().min(6) as f32 * 50.0;
            let body = MenuBody::sized(280.0, 8.0, 4.0)
                .push(container(strong(format!("All {}", a.reactors.len()), p.ink)).padding([4, 10]), 28.0)
                .push(scrollable(list).height(rows).direction(thin()).style(scroll(p)), rows);
            let top = clamp_top(a.menu_at.y - body.h - 14.0, body.h, a.size);
            let left = (a.menu_at.x - 40.0).min(a.size.0 - body.width() - 8.0).max(8.0);
            stack![base, dismiss, anchored(top, left, show.on(body.panel(p), (0.0, 1.0)))].into()
        }
        Menu::Emoji => {
            let shortcut = |label, sticker| button(meta(label, p.ink)).padding([6, 12])
                .on_press(M::AttachMedia(sticker)).style(flat(None, p.surface_raised, p.ink, 10.0));
            let tray = column![
                a.picker.view(p, "Search emoji", M::Emoji),
                boxed(row![shortcut("Choose GIF…", false), shortcut("Choose sticker…", true)].spacing(6), p.surface, 10.0)
                    .padding(4),
            ];
            let reply = if a.thread.as_ref().is_some_and(|t| t.reply.is_some()) { 60.0 } else { 0.0 };
            let height = emoji::HEIGHT + 36.0;
            let top = clamp_top(a.size.1 - 74.0 - reply - height, height, a.size);
            let left = if desktop { RAIL_W + a.list_width() } else { RAIL_W } + 12.0;
            stack![base, dismiss, anchored(top, left, show.on(tray, (0.0, 1.0)))].into()
        }
        Menu::Thread | Menu::Info | Menu::Find | Menu::Disappearing | Menu::CallLink | Menu::Sure(_) => {
            let Some(t) = &a.thread else {
                return stack![base, dismiss].into();
            };
            stack![base, dismiss, chat_popup(a, t, menu, &show)].into()
        }
    }
}

/// Opens and closes popups with movement.
struct Show(u64, bool);
/// Where one in the middle of the window grows from.
const MIDDLE: (f32, f32) = (0.5, 0.5);
impl Show {
    fn on<'a>(&self, popup: impl Into<Element<'a>>, from: (f32, f32)) -> Element<'a> {
        bubble::reveal(popup, self.0, from, self.1)
    }
}

/// What the open chat's menu shows, and what its entries open.
fn chat_popup<'a>(a: &'a App, t: &'a Thread, menu: &'a Menu, show: &Show) -> Element<'a> {
    let p = a.p;
    let c = a.chat(&t.chat);
    let group = t.chat.ends_with("@g.us");
    let own = c.is_some_and(|c| c.name.ends_with(" (You)"));
    let name = c.map_or_else(|| crate::store::number(&t.chat), |c| c.name.clone());
    let muted = c.is_some_and(|c| c.muted);
    let vanish = c.map_or(0, |c| c.disappearing);
    let blocked = c.is_some_and(|c| c.blocked);
    // Under the three dots.
    let corner = |popup: Element<'a>| -> Element<'a> { container(show.on(popup, (1.0, 0.0))).width(Fill).height(Fill).align_x(Right).padding(pad(54.0, 12.0, 0.0, 0.0)).into() };
    let centre = |body: MenuBody<'a>| -> Element<'a> { container(show.on(body.panel(p), MIDDLE)).center(Fill).into() };
    let open = |menu| M::Menu(Some(menu));
    match menu {
        Menu::Thread => {
            let mut body = MenuBody::new()
                .item(p, &icon::info, if group { "Group info" } else { "Contact info" }, open(Menu::Info))
                .item(p, &icon::search, "Search", open(Menu::Find))
                .item(p, &icon::checkbox, "Select messages", M::Select(true));
            if a.access.enabled() {
                let shared = a.access.scope.as_ref() == Some(&t.chat);
                body = body.item(p, &icon::info, if shared { "Revoke MCP access" } else { "Allow MCP to read chat" }, M::ToggleAccess);
            }
            if muted {
                body = body.item(p, &icon::bell, "Unmute notifications", M::Flag(t.chat.clone(), Flag::MutedUntil(0)));
            } else if !own {
                let label = row![draw(&icon::belloff, 20.0, p.ink), preview("Mute notifications", p.ink).width(Fill), draw(&icon::arrow, 20.0, p.ink_muted)].spacing(12).align_y(Center);
                let idle = a.menu_more.then_some(p.surface_raised);
                let mute = button(label).width(Fill).padding(8).on_press(M::MoreReactions).style(flat(idle, p.surface_raised, p.ink, 12.0));
                body = body.push(iced::widget::mouse_area(mute).on_enter(M::MoreReactions), MENU_ROW);
            }
            body = body
                .item(p, &icon::timer, "Disappearing messages", open(Menu::Disappearing))
                .item(p, &icon::download, "Export chat", M::Export)
                .item(p, &icon::closec, "Close chat", M::Close)
                .rule(p)
                .item(p, &icon::link, "Send call link", open(Menu::CallLink))
                .rule(p);
            if group {
                body = body.item(p, &icon::clear, "Clear chat", open(Menu::Sure(Sure::Clear))).item(p, &icon::logout, "Exit group", open(Menu::Sure(Sure::Leave)));
            } else {
                if blocked {
                    body = body.item(p, &icon::block, "Unblock", M::Unblock);
                } else if !own {
                    body = body.item(p, &icon::block, "Block", open(Menu::Sure(Sure::Block)));
                }
                body = body.item(p, &icon::clear, "Clear chat", open(Menu::Sure(Sure::Clear))).item(p, &icon::trash, "Delete chat", open(Menu::Sure(Sure::Delete)));
            }
            let mut both = row![].spacing(4);
            if a.menu_more && !muted {
                let until = |s: i64| M::Flag(t.chat.clone(), Flag::MutedUntil(chrono::Utc::now().timestamp() + s));
                let times = MenuBody::sized(120.0, MENU_PAD, 0.0)
                    .item(p, &icon::clock, "8 hours", until(28_800))
                    .item(p, &icon::clock, "1 week", until(604_800))
                    .item(p, &icon::belloff, "Always", M::Flag(t.chat.clone(), Flag::MutedUntil(FOREVER)));
                both = both.push(container(show.on(times.panel(p), (1.0, 0.0))).padding(pad(MENU_ROW * 3.0, 0.0, 0.0, 0.0)));
            }
            corner(both.push(body.panel(p)).into())
        }
        Menu::Info => {
            let person = t.chat.ends_with("@s.whatsapp.net");
            let photo = button(avatar(p, &t.chat, &name, 96.0, a.avatar(&t.chat))).padding(0).style(flat(None, iced::Color::TRANSPARENT, p.ink, 48.0));
            let at = iced::Point::new(a.size.0 / 2.0, a.size.1 / 2.0 - 90.0);
            let photo = photo.on_press_maybe(a.avatars.known.contains_key(&t.chat).then(|| M::Panel(Do::View(t.chat.clone(), at))));
            let mut about = column![photo, gap(1.0, 6.0), title(name, p.ink).align_x(Center)].spacing(4).align_x(Center).width(Fill);
            if person {
                about = about.push(body(crate::store::number(&t.chat), p.ink_muted));
            }
            let line = |i, label, value: &'a str| row![draw(i, 20.0, p.ink_muted), preview(label, p.ink).width(Fill), preview(value, p.ink_muted)].spacing(12).align_y(Center).padding(8);
            let card = MenuBody::dialog()
                .push(about, 170.0)
                .rule(p)
                .push(line(&icon::timer, "Disappearing messages", lasting(vanish)), MENU_ROW)
                .push(line(&icon::belloff, "Notifications", if muted { "Muted" } else { "On" }), MENU_ROW)
                .rule(p)
                .item(p, &icon::x, "Close", M::Menu(None));
            centre(card)
        }
        Menu::Find => {
            let (q, found) = &a.find;
            let input = text_input("Search in this chat", q).id(FIND).on_input(M::Find).size(15.0).padding([9, 14]).style(move |_, _| iced::widget::text_input::Style {
                background: p.surface_raised.into(),
                border: iced::Border { radius: 20.0.into(), ..iced::Border::default() },
                icon: p.ink_muted,
                placeholder: p.ink_muted,
                value: p.ink,
                selection: p.selection,
            });
            let mut results = column![].width(Fill);
            for f in found {
                let entry = column![meta(format!("{}  {}", day_label(f.ts), clock_time(f.ts)), p.ink_muted), line(around(&f.text, q), 14.0, 20.0, REGULAR, p.ink)].spacing(2);
                results = results.push(button(entry).width(Fill).padding([7, 10]).on_press(M::Jump(f.id.clone())).style(flat(None, p.surface_raised, p.ink, 12.0)));
            }
            if found.is_empty() && !q.trim().is_empty() {
                results = results.push(container(preview("No messages found", p.ink_muted)).padding(12));
            }
            let list = scrollable(results).direction(thin()).style(scroll(p));
            corner(container(column![input, list].spacing(6)).width(340.0).max_height((a.size.1 - 90.0).clamp(120.0, 460.0)).padding(10).style(menu_box(p)).into())
        }
        Menu::Disappearing => {
            let mut card = MenuBody::dialog().push(heading("Disappearing messages", p.ink), 22.0).push(
                preview("New messages in this chat will disappear for everyone after this long.", p.ink_muted),
                40.0,
            );
            for seconds in [86_400, 604_800, 7_776_000, 0] {
                card = card.item(p, if vanish == seconds { &icon::check } else { &icon::timer }, lasting(seconds), M::Disappearing(seconds));
            }
            centre(card)
        }
        Menu::CallLink => centre(
            MenuBody::dialog()
                .push(heading("Send call link", p.ink), 22.0)
                .push(preview("Anyone with the link can join. It is put in the message bar for you to send.", p.ink_muted), 40.0)
                .item(p, &icon::link, "Video call link", M::CallLink(true))
                .item(p, &icon::link, "Voice call link", M::CallLink(false))
                .rule(p)
                .item(p, &icon::phone, "Join a call link", open(Menu::JoinCall))
                .item(p, &icon::x, "Cancel", M::Menu(None)),
        ),
        Menu::Sure(what) => {
            let (ask, tell, i, yes): (_, _, &'static Icon, _) = match what {
                Sure::Block => (format!("Block {name}?"), "They will no longer be able to call you or send you messages.", &icon::block, "Block"),
                Sure::Clear => ("Clear this chat?".into(), "All its messages, also the starred ones, are deleted from your devices. This cannot be undone.", &icon::clear, "Clear chat"),
                Sure::Delete => ("Delete this chat?".into(), "The chat and its messages are deleted from your devices. This cannot be undone.", &icon::trash, "Delete chat"),
                Sure::Leave => (format!("Exit {name}?"), "Only the group's admins will be told.", &icon::logout, "Exit group"),
            };
            centre(
                MenuBody::dialog()
                    .push(heading(ask, p.ink), 22.0)
                    .push(preview(tell, p.ink_muted), 40.0)
                    .item(p, i, yes, M::Sure(*what))
                    .item(p, &icon::x, "Cancel", M::Menu(None)),
            )
        }
        _ => gap(0.0, 0.0),
    }
}

/// Pasting or picking a WhatsApp call link from anywhere in the app.
fn join_popup<'a>(a: &'a App) -> Element<'a> {
    let p = a.p;
    let parsed = call::call_link_in(&a.join_link);
    let video = parsed.as_deref().is_some_and(call::link_is_video);
    let input = text_input("https://call.whatsapp.com/…", &a.join_link).id(JOIN).on_input(M::JoinInput).size(15.0).padding([10, 14]).style(move |_, _| iced::widget::text_input::Style {
        background: p.surface_raised.into(),
        border: iced::Border { radius: 14.0.into(), ..iced::Border::default() },
        icon: p.ink_muted,
        placeholder: p.ink_muted,
        value: p.ink,
        selection: p.selection,
    });
    let mut body = MenuBody::sized(380.0, 14.0, 2.0)
        .push(heading("Join a call link", p.ink), 26.0)
        .push(preview("Paste a WhatsApp call link to join in whats-rs. Voice links stay voice; video links can join with or without your camera.", p.ink_muted), 44.0)
        .push(container(input).padding(pad(0.0, 8.0, 4.0, 8.0)), 54.0);
    if !a.join_link.trim().is_empty() && parsed.is_none() {
        body = body.push(container(meta("That does not look like a WhatsApp call link.", p.danger)).padding(pad(0.0, 12.0, 0.0, 12.0)), 24.0);
    }
    if let Some(link) = parsed {
        if video {
            body = body
                .item(p, &icon::video, "Join with video", M::JoinCall { link: link.clone(), video: true })
                .item(p, &icon::phone, "Join without video", M::JoinCall { link, video: false });
        } else {
            body = body.item(p, &icon::phone, "Join call", M::JoinCall { link, video: false });
        }
    } else {
        let disabled = row![draw(&icon::phone, 20.0, p.ink_muted), preview("Join call", p.ink_muted)].spacing(12).align_y(Center).padding(8);
        body = body.push(disabled, MENU_ROW);
    }
    body.item(p, &icon::x, "Cancel", M::Menu(None)).panel(p)
}

/// "Muted always", in the largest number the bridge can hold exactly.
const FOREVER: i64 = 9_007_199_254_740_991;

fn lasting(seconds: i64) -> &'static str {
    match seconds {
        0 => "Off",
        86_400 => "24 hours",
        604_800 => "7 days",
        7_776_000 => "90 days",
        _ => "On",
    }
}

/// The part of a message around what was searched for, on one line.
fn around(text: &str, q: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let at = text.to_lowercase().find(&q.trim().to_lowercase()).unwrap_or(0);
    let before = text.char_indices().map(|(i, _)| i).take_while(|i| *i <= at).count().saturating_sub(16);
    if before == 0 { text } else { format!("…{}", text.chars().skip(before).collect::<String>()) }
}

/// Finds how far above the newest message to scroll to show one message.
pub struct Locate {
    id: iced::widget::Id,
    view: Option<(iced::Rectangle, iced::Rectangle)>,
    offset: Option<f32>,
}

impl Locate {
    pub fn new(id: &str) -> Self {
        Self { id: id.to_owned().into(), view: None, offset: None }
    }
}

impl iced::advanced::widget::Operation<f32> for Locate {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<f32>)) {
        operate(self);
    }

    fn scrollable(&mut self, id: Option<&iced::widget::Id>, bounds: iced::Rectangle, content: iced::Rectangle, _: iced::Vector, _: &mut dyn iced::advanced::widget::operation::Scrollable) {
        if id == Some(&iced::widget::Id::new(THREAD)) {
            self.view = Some((bounds, content));
        }
    }

    fn container(&mut self, id: Option<&iced::widget::Id>, bounds: iced::Rectangle) {
        if id == Some(&self.id) && let Some((view, content)) = self.view {
            let top = (bounds.y - content.y - (view.height - bounds.height).max(0.0) / 2.0).max(0.0);
            self.offset = Some((content.height - view.height - top).max(0.0));
        }
    }

    fn finish(&self) -> iced::advanced::widget::operation::Outcome<f32> {
        self.offset.map_or(iced::advanced::widget::operation::Outcome::None, iced::advanced::widget::operation::Outcome::Some)
    }
}

// As measured in WhatsApp Web.
const MENU_W: f32 = 208.0;
const MENU_PAD: f32 = 6.0;
const MENU_ROW: f32 = 36.0;
const MENU_GAP: f32 = 0.0;
pub const RAIL_W: f32 = 60.0;
pub const LIST_W: f32 = 380.0;
const EMOJI: f32 = 34.0;
const TRAY_PAD: f32 = 5.0;
const QUICK_REACTIONS: &[&str] = &["👍", "❤️", "😂", "😮", "😢", "🙏"];

/// Keeps a popup inside the window, with a little air around it.
/// Puts a menu's top left corner at `at`, or another corner where it would not
/// fit. Returns left and top, and the corner it grows from.
pub(super) fn at_pointer(at: iced::Point, w: f32, h: f32, size: (f32, f32)) -> (f32, f32, (f32, f32)) {
    let side = |at: f32, long: f32, room: f32| {
        if at + long + 8.0 <= room { (at.max(0.0), 0.0) }
        else if at - long >= 8.0 { (at - long, 1.0) }
        else { ((room - long - 8.0).max(8.0), 0.0) }
    };
    let ((left, x), (top, y)) = (side(at.x, w, size.0), side(at.y, h, size.1));
    (left, top, (x, y))
}

/// Where the mouse last went down, in the window. Widgets inside a scrollable
/// only see positions within its content.
#[derive(Debug, Clone, Default)]
pub(super) struct Pressed(std::sync::Arc<std::sync::Mutex<iced::Point>>);

impl Pressed {
    pub(super) fn at(&self) -> iced::Point { *self.0.lock().unwrap() }
    #[cfg(test)]
    pub(super) fn set(&self, at: iced::Point) { *self.0.lock().unwrap() = at; }
}

/// Lies over everything, so that it sees each press before what is pressed.
struct Pointer(Pressed);

impl iced::advanced::Widget<M, iced::Theme, iced::Renderer> for Pointer {
    fn size(&self) -> iced::Size<iced::Length> { iced::Size::new(iced::Length::Shrink, iced::Length::Shrink) }
    fn layout(&mut self, _: &mut iced::advanced::widget::Tree, _: &iced::Renderer, _: &iced::advanced::layout::Limits) -> iced::advanced::layout::Node { iced::advanced::layout::Node::new(iced::Size::ZERO) }
    fn update(&mut self, _: &mut iced::advanced::widget::Tree, event: &iced::Event, _: iced::advanced::Layout<'_>, cursor: iced::mouse::Cursor, _: &iced::Renderer, _: &mut dyn iced::advanced::Clipboard, _: &mut iced::advanced::Shell<'_, M>, _: &iced::Rectangle) {
        if let (iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_)), Some(at)) = (event, cursor.position()) {
            *self.0.0.lock().unwrap() = at;
        }
    }
    fn draw(&self, _: &iced::advanced::widget::Tree, _: &mut iced::Renderer, _: &iced::Theme, _: &iced::advanced::renderer::Style, _: iced::advanced::Layout<'_>, _: iced::mouse::Cursor, _: &iced::Rectangle) {}
}

fn clamp_top(top: f32, height: f32, size: (f32, f32)) -> f32 {
    top.max(8.0).min((size.1 - height - 8.0).max(8.0))
}

/// Which scroll reports the app still needs to see. The scrollable keeps
/// scrolling natively and redraws itself; only reports that change app-level
/// state are published, so the whole declarative tree is not rebuilt per pixel.
#[derive(Clone)]
pub(super) enum GatePolicy {
    /// Currently rendered row bucket (offset / ROW). A report in the same row
    /// needs no rebuild; the scrollable keeps scrolling and redraws itself, and
    /// overscan already covers it. Crossing a row forwards the exact offset so
    /// avatar visibility and row rendering catch up.
    List { row: usize },
    Thread {
        settling: bool,
        hold_top: bool,
        known: bool,
        /// Currently within `NEAR_BOTTOM` (so the jump button is hidden).
        near: bool,
        /// The loaded window equals the page limit, so the top may paginate.
        full: bool,
    },
}

impl GatePolicy {
    pub(super) fn allows(&self, message: &M) -> bool {
        match (self, message) {
            (GatePolicy::List { row }, M::ListScrolled(y)) => {
                y.is_finite() && (y.max(0.0) / ROW).floor() as usize != *row
            }
            (GatePolicy::Thread { settling, hold_top, known, near, full }, M::ThreadScrolled { from_top, overflow }) => {
                if *settling || *hold_top || !*known {
                    return true;
                }
                if !from_top.is_finite() || !overflow.is_finite() {
                    return true;
                }
                let overflow = overflow.max(0.0);
                let from_top = from_top.clamp(0.0, overflow);
                let near_now = overflow - from_top <= NEAR_BOTTOM;
                if near_now != *near {
                    return true;
                }
                *full && !near_now && overflow > 0.0 && from_top < LOAD_OLDER
            }
            _ => true,
        }
    }
}

/// Transparent pass-through wrapper for a scrollable: forwards events, drawing,
/// layout and all non-gated messages, dropping only redundant scroll reports.
/// The scrollable keeps its own state in the one child tree, which is replaced
/// when `key` changes.
struct ScrollGate<'a> {
    inner: Element<'a>,
    policy: GatePolicy,
    glide: Glide,
    /// Whose scroll state this is; another key starts afresh.
    key: u64,
}

/// Wheel distance still to travel. A notch is spread over a few frames, as
/// browsers do, instead of jumping 60 pixels at once.
#[derive(Debug, Clone, Default)]
pub(super) struct Glide(
    std::sync::Arc<std::sync::Mutex<(f32, Option<std::time::Instant>)>>,
    /// When a touchpad last scrolled.
    std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
);

impl Glide {
    const NOTCH: f32 = 60.0;
    /// Seconds in which about two thirds of the distance is covered.
    const PACE: f32 = 0.04;
    /// Pixels per second below which it never slows. Without it the last few
    /// pixels trickle out one by one, long after the wheel has stopped.
    const SLOWEST: f32 = 700.0;

    pub(super) fn stop(&self) {
        *self.0.lock().unwrap() = (0.0, None);
    }

    #[cfg(test)]
    pub(super) fn remaining(&self) -> f32 {
        self.0.lock().unwrap().0
    }

    /// Whether `lines` come from a touchpad. Windows already gives those
    /// momentum, so gliding too would carry on after the fingers stop. They
    /// arrive as parts of a notch; a fast swipe has whole ones in between.
    pub(super) fn is_touchpad(&self, lines: f32, now: std::time::Instant) -> bool {
        const SWIPE: std::time::Duration = std::time::Duration::from_millis(400);
        let mut last = self.1.lock().unwrap();
        let touchpad = lines.fract() != 0.0 || last.is_some_and(|t| now.saturating_duration_since(t) < SWIPE);
        if touchpad {
            *last = Some(now);
            self.stop();
        }
        touchpad
    }

    pub(super) fn push(&self, lines: f32) {
        let mut g = self.0.lock().unwrap();
        let more = lines * Self::NOTCH;
        // Turning the wheel back answers at once.
        g.0 = if g.0 * more < 0.0 { more } else { g.0 + more };
    }

    /// How far to move in the frame drawn at `now`, and whether more follows.
    /// Asking again for the same frame moves nothing.
    pub(super) fn step(&self, now: std::time::Instant) -> (f32, bool) {
        let mut g = self.0.lock().unwrap();
        if g.0 == 0.0 {
            g.1 = None;
            return (0.0, false);
        }
        let dt = g.1.map_or(1.0 / 60.0, |last| now.saturating_duration_since(last).as_secs_f32());
        g.1 = Some(now);
        let eased = g.0.abs() * (1.0 - (-dt / Self::PACE).exp());
        let by = eased.max(Self::SLOWEST * dt).min(g.0.abs()).copysign(g.0);
        g.0 -= by;
        (by, true)
    }
}

impl<'a> ScrollGate<'a> {
    fn new(inner: impl Into<Element<'a>>, policy: GatePolicy, glide: Glide, key: u64) -> Self {
        Self { inner: inner.into(), policy, glide, key }
    }
}

fn gated<'a>(inner: impl Into<Element<'a>>, policy: GatePolicy, glide: Glide, key: u64) -> Element<'a> {
    Element::new(ScrollGate::new(inner, policy, glide, key))
}

impl<'a> iced::advanced::Widget<M, iced::Theme, iced::Renderer> for ScrollGate<'a> {
    fn size(&self) -> iced::Size<iced::Length> {
        self.inner.as_widget().size()
    }

    fn size_hint(&self) -> iced::Size<iced::Length> {
        self.inner.as_widget().size_hint()
    }

    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<u64>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(self.key)
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        let key = tree.state.downcast_mut::<u64>();
        if *key == self.key {
            tree.diff_children(std::slice::from_ref(&self.inner));
        } else {
            *key = self.key;
            tree.children = self.children();
        }
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.inner.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.inner.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, M>,
        viewport: &iced::Rectangle,
    ) {
        if shell.is_event_captured() {
            return;
        }
        use iced::mouse::{Event as Mouse, ScrollDelta};
        if let iced::Event::Mouse(Mouse::WheelScrolled { delta: ScrollDelta::Lines { y, .. } }) = event
            && !shell.is_event_captured()
            && cursor.is_over(layout.bounds())
            && !self.glide.is_touchpad(*y, std::time::Instant::now())
        {
            self.glide.push(*y);
            shell.capture_event();
            shell.request_redraw();
            return;
        }

        let mut messages = Vec::new();
        let mut inner = iced::advanced::Shell::new(&mut messages);
        if let iced::Event::Window(window::Event::RedrawRequested(now)) = event {
            let (by, more) = self.glide.step(*now);
            if by != 0.0 {
                let wheel = iced::Event::Mouse(Mouse::WheelScrolled { delta: ScrollDelta::Pixels { x: 0.0, y: by } });
                let over = iced::mouse::Cursor::Available(layout.bounds().center());
                self.inner.as_widget_mut().update(&mut tree.children[0], &wheel, layout, over, renderer, clipboard, &mut inner, viewport);
            }
            if more {
                inner.request_redraw();
            }
        }
        self.inner.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, &mut inner, viewport);
        if inner.is_event_captured() {
            shell.capture_event();
        }
        if inner.is_layout_invalid() {
            shell.invalidate_layout();
        }
        if inner.are_widgets_invalid() {
            shell.invalidate_widgets();
        }
        // Keep native scrolling/redraws immediate even when its message is gated.
        shell.request_redraw_at(inner.redraw_request());
        for message in messages {
            if self.policy.allows(&message) {
                let message = match (event, message) {
                    (iced::Event::Mouse(_) | iced::Event::Touch(_),
                        M::ThreadScrolled { from_top, overflow }) if shell.is_event_captured() => {
                        M::ThreadScrollInput { from_top, overflow }
                    }
                    (_, message) => message,
                };
                shell.publish(message);
            }
        }
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.inner.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        self.inner.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        self.inner.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

/// Places a popup at (top, left) on a full-window layer that lets clicks pass
/// through to the dismiss layer everywhere else.
fn anchored<'a>(top: f32, left: f32, popup: impl Into<Element<'a>>) -> Element<'a> {
    container(popup)
        .padding(pad(top, 0.0, 0.0, left))
        .width(Fill)
        .height(Fill)
        .into()
}

/// A menu column that tracks its own height so the popup can be positioned to fit.
struct MenuBody<'a> {
    col: iced::widget::Column<'a, M>,
    w: f32,
    pad: f32,
    gap: f32,
    h: f32,
    n: usize,
}

impl<'a> MenuBody<'a> {
    fn new() -> Self {
        Self::sized(MENU_W, MENU_PAD, MENU_GAP)
    }

    /// Wider and roomier, for a question in the middle of the window.
    fn dialog() -> Self {
        Self::sized(320.0, 20.0, 4.0)
    }

    fn sized(w: f32, pad: f32, gap: f32) -> Self {
        Self { col: column![].spacing(gap).width(w), w, pad, gap, h: pad * 2.0, n: 0 }
    }

    fn width(&self) -> f32 {
        self.w + self.pad * 2.0
    }

    fn push(mut self, e: impl Into<Element<'a>>, h: f32) -> Self {
        if self.n > 0 {
            self.h += self.gap;
        }
        self.col = self.col.push(e);
        self.h += h;
        self.n += 1;
        self
    }

    fn item(self, p: &'static Palette, i: &'static Icon, s: &'a str, m: M) -> Self {
        self.push(item(p, i, s, m), MENU_ROW)
    }

    fn rule(self, p: &'static Palette) -> Self {
        let line = container(iced::widget::Space::new().width(Fill).height(1.0))
            .width(Fill)
            .style(move |_| fill(p.line, 0.0));
        self.push(container(line).padding([4, 8]), 9.0)
    }

    fn panel(self, p: &'static Palette) -> Element<'a> {
        container(self.col).padding(self.pad).style(menu_box(p)).into()
    }
}

/// The six usual emoji and a "+". Our own reaction is marked, and picking it again takes it back.
fn emoji_tray<'a>(p: &'static Palette, mine: &str, pick: impl Fn(&'static str) -> M) -> Element<'a> {
    let plain = |e: &str| e.trim_end_matches('\u{fe0f}').to_owned();
    let other = emojis::get(mine).map(|e| e.as_str()).filter(|m| !QUICK_REACTIONS.iter().any(|e| plain(e) == plain(m)));
    let mut line = row![].align_y(Center);
    for &e in QUICK_REACTIONS.iter().take(if other.is_some() { 5 } else { 6 }).chain(&other) {
        let on = plain(e) == plain(mine);
        line = line.push(
            button(container(iced::widget::text(e).size(22.0).line_height(iced::Pixels(28.0))).center(EMOJI))
                .padding(0)
                .on_press(pick(if on { "" } else { e }))
                .style(flat(on.then_some(p.surface_raised), p.surface_raised, p.ink, EMOJI / 2.0)),
        );
    }
    line.push(button(container(draw(&icon::plus, 20.0, p.ink)).center(EMOJI)).padding(0).on_press(M::MoreReactions).style(flat(None, p.surface_raised, p.ink, EMOJI / 2.0))).into()
}

/// How a piece of a message's text should be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seg {
    Plain,
    Link,
    Mention,
}

/// WhatsApp writes mentions as `@<phone or lid>`. Replace each with the name
/// the app already knows for that person, keeping the raw `@user` key too.
fn mention_replacements(mentions: &[Mention]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for m in mentions {
        let name = m.name.trim();
        if name.is_empty() || name == "Unknown contact" {
            continue;
        }
        let mut keys = vec![m.user.clone()];
        if let Some((user, _)) = m.id.split_once('@') && !user.is_empty() && !keys.iter().any(|k| k == user) {
            keys.push(user.to_owned());
        }
        for key in keys {
            if key.is_empty() {
                continue;
            }
            let needle = format!("@{key}");
            if !out.iter().any(|(n, _)| n == &needle) {
                out.push((needle, format!("@{name}")));
            }
        }
    }
    // Longer placeholders first so a shorter number cannot split a longer one.
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    out
}

fn plain_segments<'a>(text: &'a str, replacements: &[(String, String)], out: &mut Vec<(Cow<'a, str>, Seg)>) {
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find('@') {
        let pos = cursor + rel;
        let before = text[..pos].chars().next_back();
        if before.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '@')) {
            let rest = &text[pos..];
            if let Some((needle, display)) = replacements.iter().find(|(needle, _)| rest.starts_with(needle.as_str())) {
                let after = rest[needle.len()..].chars().next();
                if after.is_none_or(|c| !(c.is_alphanumeric() || c == '_')) {
                    if pos > cursor {
                        out.push((Cow::Borrowed(&text[cursor..pos]), Seg::Plain));
                    }
                    out.push((Cow::Owned(display.clone()), Seg::Mention));
                    cursor = pos + needle.len();
                    continue;
                }
            }
        }
        cursor = pos + 1;
    }
    if cursor < text.len() {
        out.push((Cow::Borrowed(&text[cursor..]), Seg::Plain));
    }
}

/// Splits text into plain, link and mention pieces, resolving mention names.
pub(super) fn text_segments<'a>(text: &'a str, mentions: &[Mention]) -> Vec<(Cow<'a, str>, Seg)> {
    let replacements = mention_replacements(mentions);
    let mut out = Vec::new();
    for (chunk, link) in web_links(text) {
        if chunk.is_empty() {
            continue;
        }
        if link {
            out.push((Cow::Borrowed(chunk), Seg::Link));
        } else if replacements.is_empty() {
            out.push((Cow::Borrowed(chunk), Seg::Plain));
        } else {
            plain_segments(chunk, &replacements, &mut out);
        }
    }
    out
}

/// Mention placeholders replaced with names, without link or colour styling.
fn shown_text(text: &str, mentions: &[Mention]) -> String {
    text_segments(&super::format::plain(text), mentions).into_iter().map(|(s, _)| s.into_owned()).collect()
}

/// Splits text into what is and is not a web address.
pub(super) fn web_links(text: &str) -> Vec<(&str, bool)> {
    let mut parts = vec![];
    let mut plain = 0;
    let mut at = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let from = at + word.find(|c: char| !"([{<\"'*_~".contains(c)).unwrap_or(0);
        at += word.len();
        let link = text[from..at].trim_end().trim_end_matches(|c: char| ".,;:!?)]}>\"'*_~".contains(c));
        let start = link.get(..8).unwrap_or(link).to_ascii_lowercase();
        let host = ["https://", "http://", "www."].iter().find(|s| start.starts_with(**s)).map(|s| &link[s.len()..]);
        if host.is_some_and(|h| h.starts_with(char::is_alphanumeric)) {
            if plain < from { parts.push((&text[plain..from], false)); }
            parts.push((link, true));
            plain = from + link.len();
        }
    }
    if plain < text.len() { parts.push((&text[plain..], false)); }
    parts
}

/// What a link leads to: a title, a few words and the site.
fn link_card<'a>(p: &'static Palette, l: &'a crate::protocol::LinkCard, thumb: Option<&image::Handle>, ground: iced::Color) -> Element<'a> {
    let site = l.url.split("://").last().unwrap_or(&l.url).split(['/', '?', '#']).next().unwrap_or_default().trim_start_matches("www.");
    let cut = |s: &'a str, most: usize| -> std::borrow::Cow<'a, str> { s.char_indices().nth(most).map_or_else(|| s.into(), |(end, _)| format!("{}…", s[..end].trim_end()).into()) };
    let glyph = iced::widget::text::Wrapping::WordOrGlyph;
    let words = column![
        strong(cut(&l.title, 90), p.ink).wrapping(glyph),
        preview(cut(l.text.as_deref().unwrap_or(&l.url), 120), p.ink_muted).size(13.0).line_height(iced::Pixels(18.0)).wrapping(glyph),
        meta(site.to_owned(), p.ink_muted),
    ]
    .spacing(3)
    .padding(pad(8.0, 10.0, 8.0, 10.0));
    let mut card = row![];
    if let Some(thumb) = thumb {
        card = card.push(image(thumb.clone()).width(84).height(84).content_fit(iced::ContentFit::Cover).border_radius(iced::border::left(9.0)));
    }
    button(card.push(words)).width(Fill).padding(0).on_press(M::Browse(l.url.clone())).style(flat(Some(ground), ground, p.ink, 9.0)).into()
}

/// A photo, video or sticker at the size it will have, whether or not it is here yet.
fn picture<'a>(a: &'a App, t: &'a Thread, m: &'a crate::store::MessageRow, most: f32, over: bool, ground: iced::Color) -> Element<'a> {
    let p = a.p;
    let sticker = m.kind == "sticker";
    let shape = match (m.width, m.height) { (Some(w), Some(h)) if w > 0 && h > 0 => h as f32 / w as f32, _ => 1.0 };
    let w = if sticker { 150.0 } else if shape > 1.0 { 240.0_f32.min(most) } else { 320.0_f32.min(most) };
    let h = if sticker { w } else { (w * shape).clamp(110.0, w * 1.42) };
    let white = iced::Color::WHITE;
    let shade = |k| iced::Color::from_rgba(0.0, 0.0, 0.0, k);
    let photo = t.pictures.get(&m.id);
    let fit = if sticker { iced::ContentFit::Contain } else { iced::ContentFit::Cover };
    let mut face = stack![match photo.or_else(|| t.thumbs.get(&m.id)) {
        Some(pic) => Element::from(image(pic.clone()).width(w).height(h).content_fit(fit).border_radius(if sticker { 0.0 } else { 9.0 })),
        None => boxed(gap(1.0, 1.0), ground, 9.0).width(w).height(h).into(),
    }];
    let pill = |inside: Element<'a>| container(boxed(inside, shade(0.55), 18.0).padding([8, 14])).center_x(w).center_y(h);
    let video = m.kind == "video";
    let gif = m.kind == "gif";
    if a.fetching.contains(&m.id) {
        face = face.push(pill(meta("Loading…", white).into()));
    } else if video {
        face = face.push(container(boxed(draw(&icon::play, 34.0, white), shade(0.55), 26.0).center(52)).center_x(w).center_y(h));
    } else if photo.is_none() && (m.path.is_none() || a.failed_to_load(&m.id)) {
        let label = if a.failed_to_load(&m.id) { "Try again".to_owned() } else { m.size.map_or_else(|| "Download".to_owned(), file_size) };
        face = face.push(pill(row![draw(&icon::download, 18.0, white), meta(label, white).size(13.0)].spacing(6).align_y(Center).into()));
    }
    if (over || video) && !sticker {
        // Keeps the time readable on a bright picture.
        let dim = iced::gradient::Linear::new(iced::Radians(std::f32::consts::PI)).add_stop(0.0, shade(0.0)).add_stop(1.0, shade(0.5));
        let dim = container(gap(1.0, 1.0)).width(w).height(44).style(move |_| container::Style { background: Some(dim.into()), border: iced::Border { radius: iced::border::bottom(9.0), ..iced::Border::default() }, ..container::Style::default() });
        face = face.push(container(dim).width(w).height(h).align_y(iced::alignment::Vertical::Bottom));
    }
    if video {
        let mut mark = row![draw(&icon::video, 16.0, white)].spacing(5).align_y(Center);
        if let Some(s) = m.seconds { mark = mark.push(meta(format!("{}:{:02}", s / 60, s % 60), white)); }
        face = face.push(container(mark).width(w).height(h).padding(pad(0.0, 0.0, 5.0, 8.0)).align_y(iced::alignment::Vertical::Bottom));
    }
    let open = button(face).padding(0).on_press(M::File(m.id.clone()))
        .style(flat(None, iced::Color::TRANSPARENT, p.ink, 9.0));
    if gif || sticker && m.path.is_some() {
        let active = a.inline_media.as_ref().is_some_and(|(_, id, _)| id == &m.id);
        let label = if active { "Stop" } else if gif { "Play GIF" } else { "Animate sticker" };
        column![open, button(meta(label, p.ink_muted)).padding([2, 6]).on_press(M::InlinePlay(m.id.clone()))
            .style(flat(None, p.surface_raised, p.ink, 6.0))].into()
    } else {
        open.into()
    }
}

fn file_size(bytes: i64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb < 1000.0 { format!("{kb:.0} kB") } else { format!("{:.1} MB", kb / 1024.0) }
}

pub(super) fn list(a: &App) -> Element<'_> {
    static MORE: std::sync::LazyLock<iced::widget::svg::Handle> = std::sync::LazyLock::new(|| {
        iced::widget::svg::Handle::from_memory(include_bytes!("../../assets/icons/more.svg"))
    });

    fn chat_row<'a>(
        p: &'static Palette,
        c: &'a crate::store::ChatRow,
        i: usize,
        active: bool,
        photo: Option<&image::Handle>,
        q: &str,
        tick: Option<Element<'a>>,
        presence: Presence,
        typing_label: &'a str,
    ) -> Element<'a> {
        let first = row![
            panels::lit(p, &c.name, q, 16.0, 22.0, p.ink),
            meta(
                time(c.ts),
                if c.unread != 0 { p.accent } else { p.ink_muted }
            ),
        ]
        .spacing(8)
        .align_y(Center)
        .width(Fill)
        .height(22.0);

        let quiet = |s: std::borrow::Cow<'a, str>, c| emoji_preview(s, c);
        let mut lead = row![].spacing(4).align_y(Center).width(Fill);
        if presence.typing {
            lead = lead.push(quiet(typing_label.into(), p.accent));
        } else if !c.draft.is_empty() {
            let line = c.draft.trim().lines().next().unwrap_or_default();
            lead = lead.push(quiet(format!("Draft: {line}").into(), p.accent));
        } else if let Some(l) = &c.last {
            if l.from_me {
                lead = lead.push(ticks(p, l.status, p.ink_muted));
            }
            use std::borrow::Cow;
            let line: Cow<'a, str> = match super::format::plain(l.text.trim()) {
                Cow::Borrowed(s) => s.lines().next().unwrap_or_default().into(),
                Cow::Owned(s) => s.lines().next().unwrap_or_default().to_owned().into(),
            };
            let body = if line.is_empty() {
                crate::store::label(&l.kind).into()
            } else {
                line
            };
            let prefix: Option<&'a str> = if c.is_group() {
                if l.from_me {
                    Some("You")
                } else {
                    l.sender.as_deref().map(str::trim).filter(|s| !s.is_empty())
                }
            } else {
                None
            };
            if let Some(sender) = prefix {
                lead = lead.push(quiet(format!("{sender}: {body}").into(), p.ink_muted));
            } else {
                lead = lead.push(quiet(body, p.ink_muted));
            }
        }

        // The menu arrow appears while the row is hovered, moving the badges
        // over: a second lane, on the hover colour, is laid over the first.
        let badges = move || {
            let mut side = row![].spacing(4).align_y(Center).height(22.0);
            if c.muted {
                side = side.push(draw(&icon::belloff, 16.0, p.ink_muted));
            }
            if c.pinned {
                side = side.push(draw(&icon::pin, 16.0, p.ink_muted));
            }
            if c.unread != 0 {
                side = side.push(badge(p, c.unread));
            }
            side
        };
        let side = badges();
        let arrow = badges().push(
            button(container(draw(&icon::down, 20.0, p.ink_muted)).center(22))
                .padding(0)
                .on_press(M::ChatMenu(i))
                .style(flat(None, p.surface_input, p.ink, 11.0)),
        );
        let second = row![lead, side]
            .spacing(6)
            .align_y(Center)
            .width(Fill)
            .height(22.0);
        let picking = tick.is_some();
        let main = row![].push(tick).push(row![
            avatar(p, &c.id, &c.name, 48.0, photo),
            column![first, second].spacing(4).width(Fill),
        ]
        .spacing(12)
        .align_y(Center))
        .spacing(12)
        .align_y(Center)
        .width(Fill);

        // Idle/active background is the button's own `Status`; hovering the
        // row needs no second widget tree and no style rebuild.
        let whole = button(main)
            .width(Fill)
            .padding(pad(12.0, 15.0, 12.0, 12.0))
            .on_press(if picking { M::Panel(Do::Tick(c.id.clone())) } else { M::Open(c.id.clone()) })
            .style(flat(active.then_some(p.surface_raised), p.surface_raised, p.ink, 12.0));
        if picking { return whole.into(); }
        let lane = container(boxed(arrow, p.surface_raised, 0.0).padding(pad(0.0, 0.0, 0.0, 6.0)))
            .width(Fill)
            .height(Fill)
            .padding(pad(0.0, 15.0, 13.0, 0.0))
            .align_x(Right)
            .align_y(iced::alignment::Vertical::Bottom);
        iced::widget::hover(whole, lane)
    }

    let p = a.p;
    let dim = |c: iced::Color, k: f32| iced::Color {
        r: c.r * k,
        g: c.g * k,
        b: c.b * k,
        a: c.a,
    };
    let new_chat = button(container(draw(&icon::newchat, 20.0, p.on_accent)).center(40))
        .padding(0)
        .on_press(M::Key(Shortcut::Search))
        .style(move |_, status| {
            let ground = match status {
                iced::widget::button::Status::Hovered => dim(p.accent, 0.88),
                iced::widget::button::Status::Pressed => dim(p.accent, 0.78),
                _ => p.accent,
            };
            iced::widget::button::Style {
                background: Some(iced::Background::Color(ground)),
                text_color: p.on_accent,
                border: iced::Border {
                    radius: 20.0.into(),
                    ..iced::Border::default()
                },
                ..iced::widget::button::Style::default()
            }
        });
    let wordmark = column![title("whats-rs", p.accent), tiny("Unofficial client", p.ink_muted)].spacing(0);
    let header = row![
        wordmark,
        container(meta(if a.notice == Notice::Connecting { "Connecting…" } else { "" }, p.ink_muted)).width(Fill).padding(pad(5.0, 0.0, 0.0, 6.0)),
        tool(p, &MORE, M::Menu(Some(Menu::App))),
        new_chat,
    ]
    .spacing(6)
    .align_y(Center)
    .width(Fill);

    let header: Element = match &a.side.picked { Some(picked) => panels::picking(a, picked), None => header.into() };
    let wipe = (!a.search.is_empty()).then(|| button(container(draw(&icon::x, 18.0, p.ink_muted)).center(28)).padding(0).on_press(M::Search(String::new())).style(flat(None, p.surface_input, p.ink, 14.0)));
    let search = stack![
        text_input("Search or start a new chat", &a.search)
            .id(SEARCH)
            .on_input(M::Search)
            .size(15.0)
            .line_height(iced::Pixels(20.0))
            .padding(pad(10.0, 40.0, 10.0, 40.0))
            .style(move |_, status| {
                let edge = match status {
                    iced::widget::text_input::Status::Focused { .. } => p.accent,
                    _ => p.surface_raised,
                };
                iced::widget::text_input::Style {
                    background: iced::Background::Color(p.surface_raised),
                    border: iced::Border {
                        radius: 20.0.into(),
                        width: 1.0,
                        color: edge,
                    },
                    icon: p.ink_muted,
                    placeholder: p.ink_muted,
                    value: p.ink,
                    selection: p.selection,
                }
            }),
        container(draw(&icon::search, 18.0, p.ink_muted))
            .width(Fill)
            .height(Fill)
            .padding([0, 14])
            .align_y(Center),
        container(row![].push(wipe)).width(Fill).height(Fill).padding([0, 6]).align_x(Right).align_y(Center),
    ]
    .width(Fill)
    .height(40.0);

    let unread = a
        .chats
        .iter()
        .filter(|c| c.unread != 0 && !c.archived)
        .count();
    let groups = a
        .chats
        .iter()
        .filter(|c| c.is_group() && !c.archived)
        .count();
    let current = a.filter;
    let filter_chip = move |label: String, f: Filter| {
        let on = current == f;
        let ink = if on { p.on_accent_soft } else { p.ink_muted };
        let idle = if on { p.accent_soft } else { p.surface };
        let edge = if on { p.accent_soft } else { p.line };
        button(
            iced::widget::text(label)
                .font(MEDIUM)
                .size(13.0)
                .line_height(iced::Pixels(18.0))
                .color(ink),
        )
        .padding([5, 10])
        .on_press(M::Filter(f))
        .style(move |_, status| {
            let ground = if on {
                p.accent_soft
            } else {
                match status {
                    iced::widget::button::Status::Hovered
                    | iced::widget::button::Status::Pressed => p.surface_raised,
                    _ => idle,
                }
            };
            iced::widget::button::Style {
                background: Some(iced::Background::Color(ground)),
                text_color: ink,
                border: iced::Border {
                    color: edge,
                    width: 1.0,
                    radius: 14.0.into(),
                },
                ..iced::widget::button::Style::default()
            }
        })
    };
    let filters = row![
        filter_chip("All".to_owned(), Filter::All),
        filter_chip(format!("Unread {unread}"), Filter::Unread),
        filter_chip(format!("Groups {groups}"), Filter::Groups),
        filter_chip("Archive".to_owned(), Filter::Archived),
    ]
    .spacing(6)
    .align_y(Center)
    .width(Fill)
    .clip(true);

    let mut rows = column![].width(Fill).padding(pad(0.0, 20.0, 0.0, 10.0));
    if let Some(n) = a.new_number() {
        rows = rows.push(item(
            p,
            &icon::newchat,
            &a.search,
            M::Open(format!("{n}@s.whatsapp.net")),
        ));
    } else if a.shown.is_empty() && a.search.trim().is_empty() {
        rows = rows.push(container(body(match a.filter { Filter::Archived => "No archived chats", Filter::Unread => "No unread chats", _ => "No chats yet" }, p.ink_muted)).padding(16));
    }
    let chat = |i: usize| -> Element<'_> {
        let c = &a.chats[a.shown[i]];
        let active = a.thread.as_ref().is_some_and(|t| t.chat == c.id);
        // One stable row tree per chat. The row button handles its own hover
        // highlight; rebuilding a second "hovered" row here was what made
        // sliding between chats lag.
        iced::widget::mouse_area(
            container(chat_row(p, c, i, active, a.avatar(&c.id), a.search.trim(), panels::tick(a, &c.id), a.presence(&c.id), a.typing_label(&c.id)))
                .width(Fill)
                .height(ROW)
                .align_y(Center),
        )
        .on_right_press(M::ChatMenu(i))
        .into()
    };
    if a.search.trim().is_empty() {
        let rendered = rendered_rows(a.list_y, a.size.1, a.shown.len());
        let (start, end) = (rendered.start, rendered.end);
        rows = rows.push(gap(1., start as f32 * ROW));
        for i in start..end { rows = rows.push(chat(i)); }
        rows = rows.push(gap(1., (a.shown.len() - end) as f32 * ROW));
    } else {
        rows = rows.push(panels::results(a, chat));
    }

    let top = column![header, search, filters]
        .spacing(10)
        .padding(pad(14.0, 20.0, 14.0, 20.0))
        .height(LIST_TOP)
        .width(Fill);
    let mut panel = column![top];
    if let Some(card) = call::list_card(a) {
        panel = panel.push(card);
    }
    if a.notice == Notice::Offline {
        let notice = row![
            draw(&icon::alert, 20.0, p.ink_muted),
            column![strong("No connection", p.ink), meta("whats-rs keeps trying to reach WhatsApp", p.ink_muted)].spacing(1).width(Fill),
            button(strong("Retry", p.accent)).padding([6, 12]).on_press(M::Reconnect).style(flat(None, p.surface_raised, p.accent, 16.0)),
        ]
        .spacing(12)
        .align_y(Center);
        panel = panel.push(
            container(boxed(notice, p.surface_input, 12.0).width(Fill).height(Fill).align_y(Center).padding(pad(0.0, 6.0, 0.0, 14.0)))
                .height(NOTICE_H)
                .padding(pad(0.0, 20.0, 12.0, 20.0)),
        );
    }
    let live_y = a.list_y_live.clone();
    let scroller = scrollable(rows)
        .id(CHATS)
        .height(Fill)
        .direction(thin())
        .style(scroll(p))
        .on_scroll(move |v| {
            let y = v.absolute_offset().y;
            // Remembered even when the gate drops the app update, so a row
            // menu opened mid-scroll still anchors at the true offset.
            live_y.store(y.to_bits(), std::sync::atomic::Ordering::Relaxed);
            M::ListScrolled(y)
        });
    let gate = GatePolicy::List {
        row: (a.list_y.max(0.0) / ROW).floor() as usize,
    };
    boxed(
        panel.push(gated(scroller, gate, a.list_glide.clone(), 0)),
        p.surface,
        0.,
    )
    .width(if a.size.0 < 800. {
        iced::Length::Fill
    } else {
        iced::Length::Fixed(a.list_width())
    })
    .height(Fill)
    .into()
}

/// The preview shown in the pinned bar: mention names resolved, one line.
fn pin_preview(pin: &Pinned) -> String {
    let raw = shown_text(pin.text.trim(), &pin.mentions);
    let mut text = if raw.trim().is_empty() {
        crate::store::label(&pin.kind).to_owned()
    } else {
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    if text.chars().count() > 120 {
        text = text.chars().take(119).collect::<String>();
        text.push('…');
    }
    text
}

/// The strip below the conversation header listing the pinned message.
fn pinned_bar<'a>(p: &'static Palette, t: &'a Thread) -> Option<Element<'a>> {
    let pin = t.pins.get(t.pin_at)?;
    let mut lead = row![].spacing(8).align_y(Center);
    if t.pins.len() > 1 {
        let mut rails = column![].spacing(2).align_x(Center);
        let active = t.pin_at.min(3);
        for i in 0..t.pins.len().min(4) {
            rails = rails.push(boxed(gap(2.0, 8.0), if i == active { p.ink } else { p.line_strong }, 2.0));
        }
        lead = lead.push(rails);
    }
    lead = lead.push(draw(&icon::pin, 24.0, p.ink_muted));

    let preview = pin_preview(pin);
    let mut spans = Vec::new();
    let sender = pin.sender.trim();
    if !sender.is_empty() {
        spans.push((Cow::Owned(format!("{sender}: ")), Some(p.ink_muted), None, Some(MEDIUM)));
    }
    spans.push((Cow::Owned(preview), Some(p.ink_muted), None, None));
    let text_box = container(bubble::rich_words(spans, 14.0, 20.0, p.ink_muted)).width(Fill).height(20.0).clip(true);

    Some(
        button(row![lead, text_box].spacing(18).align_y(Center).width(Fill).height(Fill))
            .width(Fill)
            .height(49.0)
            .padding(pad(0.0, 16.0, 0.0, 16.0))
            .on_press(M::JumpPinned)
            .style(move |_, status| {
                let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(iced::Background::Color(if over { p.surface_raised } else { p.surface_rail })),
                    text_color: p.ink,
                    border: iced::Border::default(),
                    ..button::Style::default()
                }
            })
            .into(),
    )
}

/// A centred notice in the timeline, such as "Aarav pinned a message.".
fn system_notice<'a>(p: &'static Palette, m: &crate::store::MessageRow) -> Element<'a> {
    let who = if m.from_me || m.sender_name == "You" { "You" } else { m.sender_name.trim() };
    let line = if who.is_empty() { m.text.clone() } else { format!("{who} {}", m.text) };
    container(
        container(text(line).size(12.5).line_height(iced::Pixels(17.0)).color(p.ink_muted))
            .padding(pad(5.0, 12.0, 6.0, 12.0))
            .style(move |_| fill(p.surface_rail, 7.5)),
    )
    .width(Fill)
    .center_x(Fill)
    .into()
}

fn thread(a: &App) -> Element<'_> {
    let p = a.p;
    let Some(t) = &a.thread else {
        return boxed(
            column![
                display("whats-rs", p.ink),
                body("Select a chat to start messaging", p.ink_muted)
            ]
            .spacing(10)
            .align_x(Center),
            p.ground,
            0.,
        )
        .center(Fill)
        .into();
    };
    let who = a.chat(&t.chat).map_or(t.chat.as_str(), |c| &c.name);
    let presence = a.presence(&t.chat);
    // WhatsApp Web's conversation header: 64px tall, 40px avatar with a 15px
    // gap, 16px semibold name on a 21px line, and a 13px muted status on 20px.
    let mut label = column![line(who, 16.0, 21.0, MEDIUM, p.ink)].spacing(0).width(Fill);
    let status = |s: String| preview(s, p.ink_muted).size(13.0).line_height(iced::Pixels(20.0));
    if a.access.scope.as_ref() == Some(&t.chat) {
        label = label.push(status("MCP read access on · revoke in chat menu".into()));
    } else if presence.typing {
        label = label.push(status(a.typing_label(&t.chat).into()));
    } else if !t.chat.ends_with("@g.us") {
        if presence.online {
            label = label.push(status("online".into()));
        } else if let Some(at) = presence.last_seen {
            label = label.push(status(last_seen(at)));
        }
    }
    let mut head = row![].spacing(8).align_y(Center).width(Fill).height(64.0);
    if a.size.0 < 800.0 {
        head = head.push(tool(p, &icon::x, M::Close));
    }
    let callable = a.chat(&t.chat).is_some_and(|c| !c.blocked && !c.name.ends_with(" (You)"));
    head = head.push(
        row![avatar(p, &t.chat, who, 40.0, a.avatar(&t.chat)), label]
            .spacing(15)
            .align_y(Center)
            .width(Fill),
    );
    if callable && a.link == Link::Open {
        head = head
            .push(tool(p, &icon::phone, M::StartCall { chat: t.chat.clone(), video: false }))
            .push(tool(p, &icon::video, M::StartCall { chat: t.chat.clone(), video: true }));
    }
    head = head.push(tool(
        p,
        &THREAD_MORE,
        M::Menu(Some(Menu::Thread)),
    ));
    let header = container(head)
        .width(Fill)
        .height(64.0)
        .padding(pad(0.0, 16.0, 0.0, 16.0))
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(p.surface)),
            ..container::Style::default()
        });

    let pane_w = thread_width(a);
    let group = t.chat.ends_with("@g.us");
    let face = if group { FACE + 10.0 } else { 0.0 };
    let bubble_max = ((pane_w - 44.0 - face - bubble::LANE) * 0.78).clamp(220.0, 620.0);

    let mut messages = column![]
        .spacing(2)
        // The tails need room beside the scrollbar.
        .padding(pad(12.0, 22.0, 12.0, 22.0))
        .width(Fill);
    if !t.messages.is_empty() && t.messages.len() < t.limit {
        messages = messages.push(container(preview("Start of local history · Check your phone for older messages", p.ink_muted)).center_x(Fill).padding(8));
    }
    let mut prev_day: Option<chrono::NaiveDate> = None;
    // Who wrote the message above: us, or in a group which person.
    let mut prev_from: Option<(bool, &str)> = None;
    let mut albums = std::collections::HashMap::<&str, Vec<&crate::store::MessageRow>>::new();
    for m in t.messages.iter().filter(|m| m.pictured()) {
        if let Some(album) = &m.album {
            albums.entry(album).or_default().push(m);
        }
    }
    for (i, m) in t.messages.iter().enumerate() {
        // An album is one bubble, in the place of its first photo.
        let album: &[&crate::store::MessageRow] = m.album.as_deref().filter(|_| m.pictured()).and_then(|id| albums.get(id)).map_or(&[], Vec::as_slice);
        if album.first().is_some_and(|first| first.id != m.id) || (m.kind == "album" && albums.contains_key(m.id.as_str())) {
            continue;
        }
        let newest = album.last().copied().unwrap_or(m);
        let out = m.from_me;
        let from = (out, if group && !out { m.sender.as_deref().unwrap_or(&m.sender_name) } else { "" });
        let day = day_key(m.ts);
        let new_day = day.is_some() && day != prev_day;
        if new_day {
            if i > 0 {
                messages = messages.push(gap(1.0, 8.0));
            }
            messages = messages.push(day_separator(p, m.ts));
            prev_from = None;
        } else if prev_from.is_some_and(|who| who != from) {
            messages = messages.push(gap(1.0, 5.0));
        }
        if m.kind == "system" {
            messages = messages.push(system_notice(p, m));
            prev_from = None;
            prev_day = day;
            continue;
        }
        let first = prev_from != Some(from);
        prev_from = Some(from);
        prev_day = day;

        let inset = if out { p.bubble_inset } else { p.surface_raised };
        let mut b: Vec<(Piece, Element)> = Vec::with_capacity(4);
        let forwarded = (m.forwarded > 0 && m.kind != "deleted").then(|| {
            let many = if m.forwarded >= 5 { "Forwarded many times" } else { "Forwarded" };
            row![draw(&icon::forward, 16.0, p.ink_muted), meta(many, p.ink_muted).size(13.0).font(ITALIC)].spacing(4).align_y(Center)
        });
        if !out && first && group {
            let (tint, _) = person(p, m.sender.as_deref().unwrap_or(&m.sender_name));
            let mut who = row![strong(&m.sender_name, tint)].spacing(12).align_y(Center);
            // A name people chose themselves comes with their number.
            if m.sender_name.starts_with('~') && let Some(id) = &m.sender && id.ends_with("@s.whatsapp.net") {
                who = who.push(meta(crate::store::number(id), p.ink_muted));
            }
            b.push((Piece::Block, who.into()));
        }
        if let Some(forwarded) = forwarded {
            b.push((Piece::Block, forwarded.into()));
        }
        if let Some((_, sender, s, q)) = &m.quote {
            let (tint, _) = person(p, sender.as_deref().unwrap_or(s));
            let tint = if s == "You" { p.you } else { tint };
            b.push((Piece::Wide, quoted(tint, s, q, p.ink_muted, if out { inset } else { p.quote_in }, Fill)));
        }
        let caption_msg = if !m.text.trim().is_empty() {
            m
        } else {
            album.iter().copied().find(|x| !x.text.trim().is_empty()).unwrap_or(m)
        };
        let caption = caption_msg.text.as_str();
        let captioned = !caption.trim().is_empty() && m.kind != "deleted";
        // The time goes on the picture when there are no words below it.
        let over = !captioned && album.len() < 2 && m.pictured();
        let segments = if captioned { text_segments(caption, &caption_msg.mentions) } else { Vec::new() };
        let linked = m.link.is_some() || segments.iter().any(|(_, kind)| *kind == Seg::Link);
        if let Some(l) = &m.link {
            b.push((Piece::Wide, link_card(p, l, t.thumbs.get(&m.id), inset)));
        }
        if album.len() > 1 {
            let open = m.album.as_ref().is_some_and(|id| t.unfolded.contains(id));
            b.push((Piece::Media, album_grid(a, t, album, open, (bubble_max - 18.0).clamp(140.0, 330.0), inset)));
        } else if m.pictured() || m.kind == "sticker" {
            b.push((if over { Piece::Over } else { Piece::Media }, picture(a, t, m, bubble_max - 18.0, over, inset)));
        } else if super::compose::sound(&m.kind, m.mime.as_deref()).is_some() {
            b.push((Piece::Flow, voice_note(a, m, (bubble_max - 90.0).min(300.0))));
        } else if matches!(
            m.kind.as_str(),
            "audio" | "voice" | "document" | "file"
        ) {
            let label = if a.fetching.contains(&m.id) {
                "Downloading…"
            } else if a.failed_to_load(&m.id) {
                "Retry download"
            } else {
                m.file_name
                    .as_deref()
                    .unwrap_or_else(|| crate::store::label(&m.kind))
            };
            b.push((Piece::Block,
                button(preview(label, p.ink).wrapping(iced::widget::text::Wrapping::WordOrGlyph))
                    .padding([5.0, 8.0])
                    .style(flat(Some(inset), p.surface_raised, p.ink, 8.0))
                    .on_press(M::File(m.id.clone()))
                    .into(),
            ));
        } else if m.kind == "poll" {
            b.push((Piece::Block, body("Poll · Open on your phone to vote or see results", p.ink_muted).into()));
        } else if m.kind == "viewOnce" {
            let tell = if out { "You sent a view once message. It can only be opened on a phone." } else { "You received a view once message. For added privacy, you can only open it on your phone." };
            let words = body(tell, p.ink_muted).font(ITALIC).wrapping(iced::widget::text::Wrapping::WordOrGlyph);
            b.push((Piece::Block, row![draw(&icon::once, 24.0, p.ink_muted), words].spacing(8).into()));
        } else if !captioned {
            b.push((Piece::Text, body(crate::store::label(&m.kind), p.ink_muted).into()));
        }
        if captioned && super::format::marked(caption) {
            b.extend(super::format::pieces(p, caption, &caption_msg.mentions));
        } else if captioned && segments.iter().any(|(_, kind)| *kind != Seg::Plain) {
            let parts = segments
                .into_iter()
                .map(|(s, kind)| match kind {
                    Seg::Plain => (s, None, None, None),
                    Seg::Link => {
                        let link = s.to_string();
                        (s, Some(p.link), Some(link), None)
                    }
                    Seg::Mention => (s, Some(p.link), None, Some(MEDIUM)),
                })
                .collect();
            b.push((Piece::Words, bubble::rich_words(parts, 15.0, 20.0, p.ink)));
        } else if captioned && out && m.kind == "text" {
            b.push((Piece::Words, bubble::words(vec![(caption, None, None)], 15.0, 20.0, p.ink)));
        } else if captioned && super::format::emoji_chunks(caption).iter().any(|(_, emoji)| *emoji) {
            b.push((Piece::Words, bubble::styled(vec![bubble::Part { text: caption.into(), tint: None, link: None, font: None, mark: bubble::Mark::default() }], 15.0, 20.0, p.ink)));
        } else if captioned {
            b.push((Piece::Text, body(caption, p.ink).wrapping(iced::widget::text::Wrapping::WordOrGlyph).into()));
        }
        if m.kind != "deleted" && let Some(link) = call::call_link_in(caption) {
            let video = call::link_is_video(&link);
            let join = button(
                row![
                    draw(if video { &icon::video } else { &icon::phone }, 18.0, p.on_accent),
                    strong(if video { "Join video call" } else { "Join voice call" }, p.on_accent),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .padding([7, 12])
            .on_press(M::JoinLinkPrompt(link))
            .style(flat(Some(p.accent), p.accent, p.on_accent, 18.0));
            b.push((Piece::Block, join.into()));
        }
        let parent = m.album.as_deref().filter(|_| m.pictured()).and_then(|id| a.message(id));
        let mut reactions = parent.map_or_else(String::new, |m| m.reactions.clone());
        let alone = [m];
        for r in if album.is_empty() { &alone[..] } else { album }.iter().map(|m| &m.reactions).filter(|r| !r.is_empty()) {
            if !reactions.is_empty() { reactions.push(' '); }
            reactions.push_str(r);
        }
        let cheers = (!reactions.is_empty()).then(|| {
            button(iced::widget::text(reactions).font(super::widgets::EMOJI_FONT).size(15.0).line_height(iced::Pixels(20.0)).color(p.ink))
                .padding(pad(3.0, 7.0, 3.0, 7.0))
                .style(move |t, st| button::Style { border: iced::Border { color: if p.dark { p.ground } else { p.line }, width: 1.0, radius: 13.0.into() }, ..flat(Some(p.bubble_in), p.surface_raised, p.ink, 13.0)(t, st) })
                .on_press(M::Menu(Some(Menu::Reactions(m.id.clone()))))
                .into()
        });
        let faint = if over { iced::Color::WHITE } else { p.ink_muted };
        let mut foot = row![].spacing(4).align_y(Center).height(16.0);
        if m.pinned {
            foot = foot.push(draw(&icon::pin, 13.0, faint));
        }
        if m.starred {
            foot = foot.push(draw(&icon::star, 13.0, faint));
        }
        if m.edited {
            foot = foot.push(meta("Edited", faint));
        }
        foot = foot.push(meta(clock_time(newest.ts), faint));
        if out {
            foot = foot.push(ticks(p, newest.status, faint));
            if m.status == 0 {
                foot = foot.push(
                    button(meta("Retry", p.danger))
                        .padding([0.0, 4.0])
                        .style(flat(None, p.surface_raised, p.danger, 6.0))
                        .on_press(M::Retry(m.id.clone())),
                );
            }
        }
        let sticker = m.kind == "sticker";
        let fill = if sticker { iced::Color::TRANSPARENT } else if out { p.bubble_out } else { p.bubble_in };
        let small = |i: &'static Icon, size: f32, icon: f32, idle, menu| -> Element {
            button(container(draw(i, icon, p.ink)).center(size))
                .padding(0)
                .on_press(M::Menu(Some(menu)))
                .style(flat(Some(idle), p.surface_raised, p.ink, size / 2.0))
                .into()
        };
        let held = matches!(&a.menu, Some(Menu::Message(id) | Menu::React(id)) if *id == m.id);
        let live = m.kind != "deleted" && t.ticked.is_none();
        let open = m.album.as_ref().is_some_and(|id| t.unfolded.contains(id));
        let shown = if album.len() < 2 { &alone[..] } else if open { album } else { &album[..album.len().min(4)] };
        let fetch = shown.iter().any(|m| a.wants(t, m));
        let bubble = Bubble::new(
            b,
            foot.into(),
            small(&icon::smile, 28.0, 18.0, p.surface, Menu::React(m.id.clone())),
            small(&icon::down, 24.0, 20.0, fill, Menu::Message(m.id.clone())),
            out,
            bubble_max,
            fill,
            bubble_radius(out, first),
            live.then(|| M::Menu(Some(Menu::Message(m.id.clone())))),
            live.then(|| M::Reply(m.id.clone())),
            held,
        )
        .tail(first && !sticker)
        .want(fetch.then(|| M::Want(m.id.clone())))
        .forward(((m.pictured() || linked) && live && m.status >= 2).then(|| {
            button(container(draw(&icon::forward, 18.0, p.ink_muted)).center(28)).padding(0).on_press(M::Menu(Some(Menu::Forward(a.together(&m.id))))).style(flat(Some(p.surface), p.surface_raised, p.ink, 14.0)).into()
        }))
        .hang(cheers)
        .named(&m.id, (t.lit.as_ref() == Some(&m.id)).then(|| p.accent.scale_alpha(0.18)));
        let bubble = if matches!(m.kind.as_str(), "gif" | "sticker") && m.path.is_some() {
            bubble.inline(M::InlineVisible(m.id.clone()), M::InlineStop(t.chat.clone(), m.id.clone()))
        } else { bubble };
        let bubble = if a.focused && t.scroll.following && t.ticked.is_none() {
            bubble.animate(&t.motion, if out { p.ink } else { p.ink_muted })
        } else { bubble };
        let bubble: Element = if group && !out {
            let photo: Element = match m.sender.as_deref().filter(|_| first) {
                Some(id) => avatar(p, id, m.sender_name.trim_start_matches('~'), FACE, a.avatar(id)),
                None => gap(FACE, 1.0),
            };
            row![photo, bubble].spacing(10).into()
        } else {
            bubble.into()
        };
        messages = messages.push(match &t.ticked {
            None => bubble,
            Some(ticked) => {
                let on = ticked.contains(&m.id);
                let can = !matches!(m.kind.as_str(), "deleted" | "viewOnce") && m.status >= 2;
                let mark: Element = if can { draw(if on { &icon::checkbox } else { &icon::uncheck }, 22.0, if on { p.accent } else { p.ink_muted }).into() } else { gap(22.0, 22.0) };
                let mark = container(mark).width(34.0);
                let whole = button(iced::widget::Space::new()).width(Fill).height(Fill).padding(0).on_press_maybe(can.then(|| M::Tick(m.id.clone()))).style(flat(None, iced::Color::TRANSPARENT, p.ink, 0.0));
                stack![row![mark, bubble].align_y(Center), whole].into()
            }
        });
    }

    if a.focused && t.scroll.following && t.ticked.is_none() &&
        (presence.typing || t.paused.is_some_and(|at| at.elapsed().as_millis() < 650)) {
        messages = messages.push(container(bubble::dots(p.bubble_in, p.ink_muted))
            .padding(pad(4.0, 0.0, 0.0, face)));
    }
    let meter = a.thread_scroll.clone();
    let history = scrollable(
        container(messages)
            .width(Fill)
            .height(Fill)
            .align_y(iced::alignment::Vertical::Bottom),
    )
    .id(THREAD)
    .width(Fill)
    .height(Fill)
    .direction(thin())
    .style(scroll(p))
    .anchor_bottom()
    .on_scroll(move |v| {
        // Under iced 0.14's anchor_bottom the offset is measured from the
        // newest message (0 = bottom); report the physical distance from the
        // oldest loaded message instead.
        let overflow = (v.content_bounds().height - v.bounds().height).max(0.0);
        let from_top = (overflow - v.absolute_offset().y).clamp(0.0, overflow);
        // Exact latest coordinates for anchoring when intermediate app
        // rebuilds are skipped; see `App::sync_thread_viewport`.
        meter.set(from_top, overflow);
        M::ThreadScrolled { from_top, overflow }
    });
    let history_gate = GatePolicy::Thread {
        settling: t.scroll.settling,
        hold_top: t.scroll.hold_top.is_some(),
        known: t.scroll.known,
        near: !t.show_jump,
        full: t.limit > 0 && t.messages.len() == t.limit,
    };
    // Scroll state belongs to one chat. Sharing it between chats left the next
    // one with a stale position, and its first scroll snapped back.
    let key = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        t.chat.hash(&mut hasher);
        hasher.finish()
    };
    let history = gated(history, history_gate, a.thread_glide.clone(), key);

    let mut area = stack![];
    area = area.push(history);
    if t.show_jump {
        area = area.push(
            container(jump_latest(p))
                .width(Fill)
                .height(Fill)
                .align_x(Right)
                .align_y(iced::alignment::Vertical::Bottom)
                .padding(pad(0.0, 18.0, 16.0, 0.0)),
        );
    }
    let writing = t.ticked.is_none() && a.composer.voice.is_none();
    if writing && !a.composer.emoji.is_empty() {
        area = area.push(floating(emoji_row(a)));
    } else if writing && a.selecting() {
        area = area.push(floating(format_bar(p)));
    }
    area = area.width(Fill).height(Fill).clip(true);

    let editor = text_editor(&a.draft)
        .id(COMPOSER)
        .placeholder("Type a message")
        .padding([8.0, 10.0])
        .size(15.0)
        .min_height(24.0)
        .max_height(112.0)
        .style(editor_style(p))
        .on_action(M::Edit)
        .key_binding(|k| {
            let send = if a.side.on("enter_sends") { !k.modifiers.shift() } else { k.modifiers.command() };
            use keyboard::key::Named;
            use text_editor::Binding::Custom;
            if let keyboard::Key::Named(key) = &k.key && !a.composer.emoji.is_empty() {
                match key {
                    Named::Enter | Named::Tab => return Some(Custom(M::TakeEmoji(None))),
                    Named::ArrowLeft => return Some(Custom(M::EmojiStep(-1))),
                    Named::ArrowRight => return Some(Custom(M::EmojiStep(1))),
                    // Closing the row is done by the shortcut, without leaving the message.
                    Named::Escape => return Some(text_editor::Binding::Sequence(vec![])),
                    _ => {}
                }
            }
            if k.modifiers.command() && !k.modifiers.alt() && let keyboard::Key::Character(c) = &k.key {
                use super::compose::Style as S;
                let style = match (c.to_lowercase().as_str(), k.modifiers.shift()) {
                    ("b", false) => Some(S::Bold),
                    ("i", false) => Some(S::Italic),
                    ("x", true) => Some(S::Strike),
                    ("m", true) => Some(S::Code),
                    _ => None,
                };
                if let Some(style) = style { return Some(Custom(M::Format(style))); }
            }
            if k.key == keyboard::Key::Named(Named::Enter) && send {
                Some(text_editor::Binding::Custom(M::Submit))
            } else {
                text_editor::Binding::from_key_press(k)
            }
        });
    let mut entry = row![
        tool(p, &icon::clip, M::Attach),
        tool(p, &icon::smile, M::Menu(Some(Menu::Emoji))),
        stack![editor, t.motion.measure_editor()],
    ]
    .spacing(4)
    .align_y(Center);
    if !a.draft.text().trim().is_empty() {
        entry = entry.push(round(&icon::send, M::Submit, Some(p.send), p.accent, p.on_send));
    } else if a.call.is_none() && a.composer.edit.is_none() && t.reply.is_none() {
        entry = entry.push(tool(p, &icon::mic, M::Voice(super::compose::Action::Record)));
    }
    if let Some(v) = &a.composer.voice {
        use super::compose::Action as V;
        entry = row![tool(p, &icon::trash, M::Voice(V::Cancel))].spacing(6).align_y(Center);
        if v.recording() {
            let secs = v.started.elapsed().as_secs();
            entry = entry.push(body(format!("Recording  {}:{:02}", secs/60, secs%60), p.ink).width(Fill))
                .push(button("Stop").on_press_maybe((!v.stopping).then_some(M::Voice(V::Stop))));
        } else {
            entry = entry.push(body("Voice note", p.ink).width(Fill))
                .push(button("Preview").on_press(M::Voice(V::Preview)))
                .push(round(&icon::send, M::Voice(V::Send), Some(p.send), p.accent, p.on_send));
        }
    }
    let mut composer = column![].width(Fill);
    if a.composer.edit.is_some() {
        composer = composer.push(row![draw(&icon::edit, 16.0, p.accent), body("Edit message", p.accent).width(Fill),
            tool(p, &icon::x, M::CancelAmend)].align_y(Center).spacing(8).padding([0, 12]));
    }
    for (id, name) in &a.composer.suggestions {
        let choice = format!("{}  ·  @{}", name, id.split('@').next().unwrap_or_default());
        composer = composer.push(button(body(choice, p.ink)).width(Fill).padding([6, 14])
            .style(flat(None, p.surface_raised, p.ink, 12.0)).on_press(M::Mention(id.clone())));
    }
    if let Some(r) = &t.reply {
        let (tint, _) = person(p, &r.sender);
        let close = container(tool(p, &icon::x, M::Unreply))
            .width(Fill)
            .height(Fill)
            .padding([0, 8])
            .align_x(Right)
            .align_y(Center);
        composer = composer.push(
            container(stack![quoted(if r.name == "You" { p.you } else { tint }, &r.name, &r.text, p.ink_muted, p.surface_rail, Fill), close])
                .width(Fill)
                .padding(pad(4.0, 4.0, 2.0, 4.0)),
        );
    }
    let ticked = a.ticked();
    if t.ticked.is_some() {
        // Selecting takes the place of writing.
        let act = |i: &'static Icon, m: M| -> Element<'_> {
            let on = !ticked.is_empty();
            button(container(draw(i, 20.0, if on { p.ink } else { p.line_strong })).center(40)).padding(0).on_press_maybe(on.then_some(m)).style(flat(None, p.surface_raised, p.ink, 20.0)).into()
        };
        entry = row![
            tool(p, &icon::x, M::Select(false)),
            body(format!("{} selected", ticked.len()), p.ink).width(Fill),
            act(&icon::star, M::StarTicked),
            act(&icon::trash, M::Menu(Some(Menu::Delete(ticked.clone())))),
            act(&icon::forward, M::Menu(Some(Menu::Forward(ticked.clone())))),
        ]
        .spacing(4)
        .align_y(Center);
    } else if a.chat(&t.chat).is_some_and(|c| c.blocked) {
        entry = row![container(preview("You blocked this contact.", p.ink_muted)).width(Fill).padding([0, 12]), button(strong("Unblock", p.accent)).padding([10, 16]).on_press(M::Unblock).style(flat(None, p.surface_raised, p.accent, 20.0))].align_y(Center);
    }
    let composer = container(composer.push(entry))
        .width(Fill)
        .padding(4.0)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(p.surface_input)),
            border: iced::Border {
                radius: 24.0.into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        });
    let footer = container(stack![composer, t.motion.measure()]).width(Fill).padding(pad(4.0, 12.0, 10.0, 12.0));
    // The message bar floats on the same wallpaper as the messages.
    let mut below = stack![column![area, footer].width(Fill).height(Fill)].width(Fill).height(Fill);
    below = below.push(t.motion.overlay(p.bubble_out, a.draft.text().trim().is_empty().then_some(p.surface_input)));
    if a.pattern {
        below = below.push_under(iced::Element::new(Wallpaper(p)));
    }
    let mut top = column![header].width(Fill);
    if let Some(bar) = pinned_bar(p, t) {
        top = top.push(bar);
    }
    boxed(column![top, hairline(p), below].width(Fill).height(Fill), p.ground, 0.0)
        .width(Fill)
        .height(Fill)
        .into()
}

/// One-line text that may contain emoji: rich spans when it does, the plain
/// preview widget otherwise.
fn emoji_preview<'a>(text: Cow<'a, str>, ink: iced::Color) -> Element<'a> {
    if super::format::emoji_chunks(&text).iter().any(|(_, emoji)| *emoji) {
        bubble::styled(vec![bubble::Part { text, tint: None, link: None, font: Some(REGULAR), mark: bubble::Mark::default() }], 14.0, 20.0, ink)
    } else {
        preview(text, ink).into()
    }
}

/// A quoted message: a coloured bar, who wrote it, and the start of it.
fn quoted<'a>(tint: iced::Color, who: &'a str, text: &'a str, ink: iced::Color, ground: iced::Color, width: iced::Length) -> Element<'a> {
    const MOST: usize = 140;
    let mut short = super::format::plain(text.trim());
    if let Some((end, _)) = short.char_indices().nth(MOST) {
        short = format!("{}…", short[..end].trim_end()).into();
    }
    let shown: Element<'a> = if super::format::emoji_chunks(&short).iter().any(|(_, emoji)| *emoji) {
        bubble::styled(vec![bubble::Part { text: short, tint: None, link: None, font: Some(REGULAR), mark: bubble::Mark::default() }], 14.0, 20.0, ink)
    } else {
        preview(short, ink).wrapping(iced::widget::text::Wrapping::WordOrGlyph).into()
    };
    let words = column![strong(who, tint), shown].spacing(1).padding(pad(6.0, 10.0, 6.0, 8.0));
    // The bar is a coloured box showing from under the left end, so it follows the corners.
    let inner = container(words).width(width).style(move |_| container::Style { background: Some(ground.into()), border: iced::Border { radius: iced::border::right(8.0), ..iced::Border::default() }, ..container::Style::default() });
    let bar = container(iced::widget::Space::new().width(8.0).height(Fill)).style(move |_| container::Style { background: Some(tint.into()), border: iced::Border { radius: iced::border::left(8.0), ..iced::Border::default() }, ..container::Style::default() });
    stack![container(inner).padding(pad(0.0, 0.0, 0.0, 4.0)).width(width)].push_under(bar).width(width).into()
}

static THREAD_MORE: std::sync::LazyLock<iced::widget::svg::Handle> =
    std::sync::LazyLock::new(|| {
        iced::widget::svg::Handle::from_memory(include_bytes!("../../assets/icons/more.svg"))
    });

/// The photo beside a group member's messages.
const FACE: f32 = 28.0;

fn thread_width(a: &App) -> f32 {
    let chrome = if a.size.0 < 800.0 { RAIL_W } else { RAIL_W + a.list_width() };
    let info = if a.info_here().is_some() { info_width(a).unwrap_or(0.0) } else { 0.0 };
    (a.size.0 - chrome - info).max(260.0)
}

/// How wide message info is beside the chat. None when it takes the chat's place.
fn info_width(a: &App) -> Option<f32> {
    let room = a.size.0 - RAIL_W - a.list_width();
    (a.size.0 >= 800.0 && room >= 700.0).then(|| (a.size.0 * 0.3).clamp(320.0, 460.0))
}

/// The chat, and the info of one of its messages next to it.
fn beside(a: &App) -> Element<'_> {
    match (a.info_here(), info_width(a)) {
        (None, _) => row![thread(a)].into(),
        (Some((info, m)), None) => message_info(a, info, m, Fill),
        (Some((info, m)), Some(w)) => row![thread(a), boxed(gap(1.0, 1.0), a.p.line, 0.0).height(Fill), message_info(a, info, m, iced::Length::Fixed(w))].into(),
    }
}

/// The last sent message of an album, which the bubble's ticks are about.
fn newest(a: &App, whole: &[String], id: &str) -> String {
    whole.iter().filter_map(|id| a.message(id)).max_by_key(|m| m.ts).map_or_else(|| id.to_owned(), |m| m.id.clone())
}

/// "Today at 7:22 pm".
fn moment(ts: i64) -> String {
    let seen = last_seen(ts);
    let when = seen.strip_prefix("last seen ").unwrap_or(&seen);
    when.char_indices().nth(1).map_or_else(String::new, |(i, _)| when[..i].to_uppercase() + &when[i..])
}

fn message_info<'a>(a: &'a App, info: &'a super::Info, m: &'a crate::store::MessageRow, width: iced::Length) -> Element<'a> {
    let p = a.p;
    let group = info.chat.ends_with("@g.us");
    let head = container(row![tool(p, &icon::x, M::Info(None)), body("Message info", p.ink).size(16.0)].spacing(10).align_y(Center)).height(64.0).align_y(Center).padding(pad(0.0, 16.0, 0.0, 14.0));

    // The message as it looks in the chat.
    let mut inside = column![].spacing(4);
    if m.pictured() || m.kind == "sticker" {
        if let Some(t) = &a.thread { inside = inside.push(picture(a, t, m, 240.0, false, p.bubble_inset)); }
    } else if super::compose::sound(&m.kind, m.mime.as_deref()).is_some() {
        inside = inside.push(voice_note(a, m, 230.0));
    } else if m.text.trim().is_empty() {
        inside = inside.push(body(m.file_name.as_deref().unwrap_or_else(|| crate::store::label(&m.kind)), p.ink_muted));
    }
    if !m.text.trim().is_empty() {
        for (_, piece) in super::format::pieces(p, &m.text, &m.mentions) { inside = inside.push(piece); }
    }
    inside = inside.push(row![meta(clock_time(m.ts), p.ink_muted), ticks(p, m.status, p.ink_muted)].spacing(4).align_y(Center));
    let bubble = boxed(inside.align_x(Right), p.bubble_out, 12.0).padding(pad(6.0, 9.0, 6.0, 9.0)).max_width(300.0);
    let shown = container(scrollable(container(bubble).width(Fill).align_x(Right).padding(16)).direction(thin()).style(scroll(p))).max_height(272.0).width(Fill).clip(true);
    let mut shown = stack![shown];
    if a.pattern { shown = shown.push_under(iced::Element::new(Wallpaper(p))); }
    let shown = container(boxed(shown, p.ground, 8.0)).padding(pad(4.0, 20.0, 16.0, 20.0));

    let voice = m.kind == "voice";
    let mut list = column![].width(Fill);
    if group {
        let section = |list: iced::widget::Column<'a, M>, label: &'a str, ink: iced::Color, people: Vec<(&'a crate::store::Seen, Option<i64>)>| {
            if people.is_empty() { return list; }
            let title = row![draw(&icon::delivered, 18.0, ink), preview(label, p.ink_muted)].spacing(10).align_y(Center);
            let list = list.push(container(title).padding(pad(14.0, 20.0, 6.0, 24.0)));
            people.into_iter().fold(list, |list, (s, at)| {
                let mut top = row![container(line(s.name.as_str(), 16.0, 22.0, REGULAR, p.ink)).width(Fill)].spacing(8).align_y(Center);
                if s.name.starts_with('~') && s.id.ends_with("@s.whatsapp.net") { top = top.push(meta(crate::store::number(&s.id), p.ink_muted)); }
                let words = column![top, preview(at.map_or_else(|| "Time not known".into(), moment), p.ink_muted)].spacing(1);
                list.push(container(row![avatar(p, &s.id, s.name.trim_start_matches('~'), 48.0, a.avatar(&s.id)), words].spacing(14).align_y(Center)).height(72.0).align_y(Center).padding(pad(0.0, 20.0, 0.0, 20.0)))
            })
        };
        // A person is listed once, by the furthest they got.
        let rank = |s: &crate::store::Seen| if voice && s.played.is_some() { 2 } else if s.read.or(s.played).is_some() { 1 } else { 0 };
        let of = |n: i32| info.seen.iter().filter(|s| rank(s) == n).map(|s| (s, match n { 2 => s.played, 1 => s.read.or(s.played), _ => s.delivered })).collect::<Vec<_>>();
        list = section(list, "Played by", p.read, of(2));
        list = section(list, "Read by", p.read, of(1));
        list = section(list, "Delivered to", p.ink_muted, of(0));
        let rest = info.total.saturating_sub(info.seen.len());
        let note = if info.seen.is_empty() {
            Some("Nobody is known to have received this yet. WhatsApp tells this when it happens, so it can be missing for messages from before whats-rs was linked.".to_owned())
        } else { (rest > 0).then(|| format!("{rest} remaining")) };
        if let Some(note) = note { list = list.push(container(preview(note, p.ink_muted)).padding(pad(14.0, 20.0, 20.0, 24.0))); }
    } else {
        let one = info.seen.first();
        let entry = |label: &'a str, ink: iced::Color, at: Option<i64>, sure: bool| -> Element<'a> {
            let when = at.map_or_else(|| if sure { "Time not known".into() } else { "—".into() }, moment);
            container(column![row![draw(&icon::delivered, 18.0, ink), body(label, p.ink).size(16.0)].spacing(10).align_y(Center), preview(when, p.ink_muted)].spacing(4)).height(72.0).align_y(Center).padding(pad(0.0, 20.0, 0.0, 40.0)).into()
        };
        if voice { list = list.push(entry("Played", p.read, one.and_then(|s| s.played), false)); }
        list = list.push(entry("Read", p.read, one.and_then(|s| s.read.or(s.played)), m.status >= 4))
            .push(entry("Delivered", p.ink_muted, one.and_then(|s| s.delivered), m.status >= 3));
    }
    let all = column![head, shown, scrollable(list).width(Fill).height(Fill).direction(thin()).style(scroll(p))];
    boxed(all, p.surface, 0.0).width(width).height(Fill).into()
}

/// A voice message or song: who sent it, a button, its loudness and how long it is.
fn voice_note<'a>(a: &'a App, m: &'a crate::store::MessageRow, width: f32) -> Element<'a> {
    let p = a.p;
    let now = a.composer.playback.as_ref().filter(|b| b.id == m.id);
    let here = m.path.is_some();
    let mark = if a.fetching.contains(&m.id) { &icon::clock } else if !here { &icon::download } else if now.is_some_and(|b| b.playing()) { &icon::pause } else { &icon::play };
    let play = button(container(draw(mark, 26.0, p.ink_muted)).center(36)).padding(0).on_press(M::File(m.id.clone())).style(flat(None, p.surface_raised, p.ink, 18.0));
    // Its speed takes the place of the photo while it is open.
    let side: Element = if let Some(b) = now {
        let speed = if b.speed == 1.5 { "1.5×" } else if b.speed == 2.0 { "2×" } else { "1×" };
        container(button(container(strong(speed, p.ink)).center_x(44).center_y(24)).padding(0).on_press(M::Speed).style(flat(Some(p.ink.scale_alpha(0.14)), p.ink.scale_alpha(0.22), p.ink, 12.0))).center(44).into()
    } else {
        let photo = if m.from_me { panels::face(a, 44.0) } else {
            let id = m.sender.as_deref().unwrap_or_default();
            avatar(p, id, m.sender_name.trim_start_matches('~'), 44.0, a.avatar(id))
        };
        let badge = container(draw(if m.kind == "voice" { &icon::mic } else { &icon::file }, 16.0, if m.from_me { p.ink_muted } else { p.accent })).width(44).height(44).align_x(if m.from_me { Right } else { iced::alignment::Horizontal::Left }).align_y(iced::alignment::Vertical::Bottom);
        stack![photo, badge].into()
    };
    let length = m.seconds.unwrap_or(0);
    let secs = now.map_or(length, |b| b.position() as i64);
    let wave = bubble::wave(&m.waveform, now.map_or(0.0, |b| b.part()), [p.ink, p.ink_muted.scale_alpha(0.55), p.read], move |at| M::Seek(m.id.clone(), at));
    let label = if a.failed_to_load(&m.id) { "Retry download".into() } else { format!("{}:{:02}", secs / 60, secs % 60) };
    let mut middle = column![wave, meta(label, p.ink_muted)].spacing(1).width(Fill);
    if let Some(name) = m.file_name.as_deref().filter(|_| m.kind == "audio") { middle = middle.push(line(name, 12.0, 16.0, REGULAR, p.ink_muted)); }
    let all = if m.from_me { row![side, play, middle] } else { row![play, middle, side] };
    container(all.spacing(8).align_y(Center)).width(width).padding(pad(4.0, 0.0, 0.0, 0.0)).into()
}

/// Puts something just above the message bar, over the chat.
fn floating<'a>(inside: Element<'a>) -> Element<'a> {
    container(inside).width(Fill).height(Fill).align_x(iced::alignment::Horizontal::Left).align_y(iced::alignment::Vertical::Bottom).padding(pad(0.0, 12.0, 4.0, 12.0)).into()
}

/// Emoji that fit the ":name" being typed.
fn emoji_row(a: &App) -> Element<'_> {
    let p = a.p;
    let cells = a.composer.emoji.iter().enumerate().map(|(i, e)| {
        let on = i == a.composer.at;
        button(container(iced::widget::text(*e).size(26.0).line_height(iced::Pixels(32.0))).center(46)).padding(0).on_press(M::TakeEmoji(Some(i)))
            .style(move |t, st| button::Style { border: iced::Border { color: if on { p.line_strong } else { iced::Color::TRANSPARENT }, width: 1.5, radius: 12.0.into() }, ..flat(on.then_some(p.surface_raised), p.surface_raised, p.ink, 12.0)(t, st) })
            .into()
    });
    container(iced::widget::Row::with_children(cells).spacing(2)).padding(6).style(menu_box(p)).into()
}

/// What can be done to the selected words.
fn format_bar<'a>(p: &'static Palette) -> Element<'a> {
    use super::compose::Style as S;
    let marks: [(&'static Icon, S); 7] = [(&icon::bold, S::Bold), (&icon::italic, S::Italic), (&icon::strike, S::Strike), (&icon::code, S::Code), (&icon::numbers, S::Numbers), (&icon::bullets, S::Bullets), (&icon::quote, S::Quote)];
    let all = marks.into_iter().map(|(i, s)| button(container(draw(i, 20.0, p.ink)).center(36)).padding(0).on_press(M::Format(s)).style(flat(None, p.surface_raised, p.ink, 18.0)).into());
    container(iced::widget::Row::with_children(all).spacing(2)).padding(4).style(move |t| { let mut s = menu_box(p)(t); s.border.radius = 22.0.into(); s }).into()
}

/// Photos and videos sent together: two side by side, three with a tall one, or
/// a square of four with the number of others on the last.
fn album_grid<'a>(a: &'a App, t: &'a Thread, album: &[&'a crate::store::MessageRow], open: bool, w: f32, ground: iced::Color) -> Element<'a> {
    const GAP: f32 = 3.0;
    let p = a.p;
    let half = (w - GAP) / 2.0;
    let tile = |m: &'a crate::store::MessageRow, w: f32, h: f32, more: usize| -> Element<'a> {
        let white = iced::Color::WHITE;
        let shade = |k| iced::Color::from_rgba(0.0, 0.0, 0.0, k);
        let mut face = stack![match t.pictures.get(&m.id) {
            Some(pic) => Element::from(image(pic.clone()).width(w).height(h).content_fit(iced::ContentFit::Cover).border_radius(6.0)),
            None => {
                let (i, size) = if m.kind == "video" { (&icon::play, 32.0) } else { (&icon::download, 24.0) };
                let mark: Element = if a.fetching.contains(&m.id) { meta("Downloading…", p.ink_muted).into() } else { draw(i, size, p.ink_muted).into() };
                boxed(mark, ground, 6.0).center_x(w).center_y(h).into()
            }
        }];
        if let Some(s) = m.seconds.filter(|_| m.kind == "video" && more == 0) {
            face = face.push(container(meta(format!("{}:{:02}", s / 60, s % 60), p.ink_muted)).width(w).height(h).padding(6).align_y(iced::alignment::Vertical::Bottom));
        }
        if more > 0 {
            face = face.push(boxed(title(format!("+{more}"), white), shade(0.55), 6.0).center_x(w).center_y(h));
        }
        let press = match &m.album { Some(album) if more > 0 => M::Unfold(album.clone()), _ => M::File(m.id.clone()) };
        button(face).padding(0).on_press(press).style(flat(None, p.surface_raised, p.ink, 6.0)).into()
    };
    match album {
        [x, y] => {
            // As tall as the pictures are, within reason.
            let tall = |m: &crate::store::MessageRow| match (m.width, m.height) { (Some(w), Some(h)) if w > 0 && h > 0 => h as f32 / w as f32, _ => 1.0 };
            let h = half * ((tall(x) + tall(y)) / 2.0).clamp(1.0, 1.8);
            row![tile(x, half, h, 0), tile(y, half, h, 0)].spacing(GAP).into()
        }
        [x, y, z] => row![tile(x, half, half * 2.0 + GAP, 0), column![tile(y, half, half, 0), tile(z, half, half, 0)].spacing(GAP)].spacing(GAP).into(),
        _ => {
            let shown = if open { album.len() } else { 4 };
            let mut grid = column![].spacing(GAP);
            for (r, pair) in album[..shown].chunks(2).enumerate() {
                let mut line = row![].spacing(GAP);
                for (c, m) in pair.iter().enumerate() {
                    let more = if r * 2 + c == 3 && !open { album.len() - 4 } else { 0 };
                    line = line.push(tile(m, if pair.len() == 1 { w } else { half }, half, more));
                }
                grid = grid.push(line);
            }
            grid.into()
        }
    }
}

fn clock_time(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%-I:%M %P").to_string())
        .unwrap_or_default()
}

fn day_key(ts: i64) -> Option<chrono::NaiveDate> {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&chrono::Local).date_naive())
}

fn day_label(ts: i64) -> String {
    use chrono::Datelike;
    let Some(d) = chrono::DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&chrono::Local))
    else {
        return String::new();
    };
    let today = chrono::Local::now().date_naive();
    let date = d.date_naive();
    if date == today {
        "TODAY".into()
    } else if today.pred_opt() == Some(date) {
        "YESTERDAY".into()
    } else if date.year() == today.year() {
        d.format("%A, %d %B").to_string().to_uppercase()
    } else {
        d.format("%d %B %Y").to_string().to_uppercase()
    }
}

fn day_separator<'a>(p: &'static Palette, ts: i64) -> Element<'a> {
    // WhatsApp Web's date chip: 12px semibold, #1d1f1f in dark mode, 6px radius,
    // 4x12 padding, 12px of breathing room below.
    container(
        container(text(day_label(ts)).size(12.0).line_height(iced::Pixels(16.0)).font(MEDIUM).color(p.ink_muted))
            .padding([4.0, 12.0])
            .style(move |_| fill(p.surface_rail, 6.0)),
    )
    .width(Fill)
    .center_x(Fill)
    .padding(pad(2.0, 0.0, 10.0, 0.0))
    .into()
}

fn bubble_radius(out: bool, first: bool) -> iced::border::Radius {
    let radius = iced::border::Radius::new(12.0);
    if !first {
        radius
    } else if out {
        radius.top_right(0.0)
    } else {
        radius.top_left(0.0)
    }
}

fn jump_latest<'a>(p: &'static Palette) -> Element<'a> {
    let base = flat(Some(p.surface), p.surface_raised, p.ink, 20.0);
    button(container(draw(&icon::down, 20.0, p.ink)).center(40.0))
        .padding(0)
        .on_press(M::JumpLatest)
        .style(move |theme, status| {
            let mut style = base(theme, status);
            style.shadow = iced::Shadow {
                color: iced::Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.45 } else { 0.18 }),
                offset: iced::Vector::new(0.0, 2.0),
                blur_radius: 10.0,
            };
            style
        })
        .into()
}

fn hairline<'a>(p: &'static Palette) -> Element<'a> {
    iced::widget::rule::horizontal(1.0)
        .style(move |_| iced::widget::rule::Style {
            color: p.line,
            radius: 0.0.into(),
            fill_mode: iced::widget::rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn editor_style(
    p: &'static Palette,
) -> impl Fn(&iced::Theme, iced::widget::text_editor::Status) -> iced::widget::text_editor::Style {
    move |_, _| iced::widget::text_editor::Style {
        background: iced::Background::Color(iced::Color::TRANSPARENT),
        border: iced::Border::default(),
        placeholder: p.ink_muted,
        value: p.ink,
        selection: p.selection,
    }
}

struct Wallpaper(&'static Palette);

/// The pattern on its ground colour. A tile with no transparency is copied
/// instead of blended, which was most of the work of drawing a scrolled frame.
fn wallpaper(p: &Palette) -> iced::widget::svg::Handle {
    let make = |p: &Palette| {
        let hex = |c: iced::Color| { let [r, g, b, _] = c.into_rgba8(); format!("#{r:02x}{g:02x}{b:02x}") };
        let art = include_str!("../../assets/icons/doodle.svg").replace("currentColor", &hex(p.doodle)).replace("#fff", &hex(p.doodle));
        let ground = format!("<rect x=\"-99\" y=\"-99\" width=\"999\" height=\"999\" fill=\"{}\"/>", hex(p.ground));
        let at = art.find('>').map_or(0, |i| i + 1);
        iced::widget::svg::Handle::from_memory(format!("{}{ground}{}", &art[..at], &art[at..]).into_bytes())
    };
    static BOTH: std::sync::OnceLock<[iced::widget::svg::Handle; 2]> = std::sync::OnceLock::new();
    BOTH.get_or_init(|| [make(&LIGHT), make(&DARK)])[p.dark as usize].clone()
}


impl iced::advanced::Widget<M, iced::Theme, iced::Renderer> for Wallpaper {
    fn size(&self) -> iced::Size<iced::Length> {
        iced::Size::new(Fill, Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::Node::new(limits.resolve(Fill, Fill, iced::Size::ZERO))
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::{Renderer as _, svg};
        use svg::Renderer as _;

        const WIDTH: f32 = 374.0;
        const HEIGHT: f32 = 666.0;
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let tile = svg::Svg::new(wallpaper(self.0));
        // Draw the edge tiles at full size too; only the viewport clips them.
        renderer.with_layer(clip, |renderer| {
            for row in 0..(bounds.height / HEIGHT).ceil() as u32 {
                for col in 0..(bounds.width / WIDTH).ceil() as u32 {
                    renderer.draw_svg(
                        tile.clone(),
                        iced::Rectangle {
                            x: bounds.x + col as f32 * WIDTH,
                            y: bounds.y + row as f32 * HEIGHT,
                            width: WIDTH,
                            height: HEIGHT,
                        },
                        clip,
                    );
                }
            }
        });
    }
}
