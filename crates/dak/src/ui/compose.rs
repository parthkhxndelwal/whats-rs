use super::*;
use std::io::Write;
use std::process::{Child, Command as Process, Stdio};
use std::time::Instant;

#[derive(Default)]
pub(super) struct State {
    pub edit: Option<(String, String, Vec<String>)>,
    pub selected: Vec<String>,
    pub suggestions: Vec<(String, String)>,
    pub voice: Option<Voice>,
    pub playback: Option<Playback>,
    /// Emoji for the ":name" being typed, and which one is chosen.
    pub emoji: Vec<&'static str>,
    pub at: usize,
}

impl State {
    pub fn targets(&self, text: &str) -> Vec<String> {
        self.selected.iter().filter(|id| {
            let tag = format!("@{}", id.split('@').next().unwrap_or_default());
            text.match_indices(&tag).any(|(i, _)| {
                !text[..i].ends_with(char::is_alphanumeric)
                    && !text[i + tag.len()..].starts_with(char::is_alphanumeric)
            })
        }).cloned().collect()
    }
}

fn content(text: &str) -> text_editor::Content {
    let mut draft = text_editor::Content::with_text(text);
    draft.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
    draft
}

impl App {
    pub(super) fn amend(&mut self, id: String) -> Task<Message> {
        self.menu = None;
        self.cancel_amend();
        let Some(m) = self.message(&id).filter(|m| m.from_me && m.kind == "text" && m.status >= 2) else { return Task::none() };
        let draft = content(&m.text);
        let tags = m.mentions.iter().map(|m| m.id.clone()).collect();
        self.composer.edit = Some((id, self.draft.text(), std::mem::replace(&mut self.composer.selected, tags)));
        self.composer.suggestions.clear();
        self.draft = draft;
        if let Some(t) = &mut self.thread { t.reply = None; }
        operation::focus(COMPOSER)
    }

    pub(super) fn cancel_amend(&mut self) {
        if let Some((_, draft, tags)) = self.composer.edit.take() {
            self.draft = content(&draft);
            self.composer.selected = tags;
            self.composer.suggestions.clear();
        }
    }

    pub(super) fn update_mentions(&mut self) {
        self.composer.suggestions.clear();
        let Some(t) = self.thread.as_ref().filter(|t| t.chat.ends_with("@g.us")) else { return };
        let text = self.draft.text();
        self.composer.selected = self.composer.targets(&text);
        let Some((prefix, query)) = text.rsplit_once('@') else { return };
        if (!prefix.is_empty() && !prefix.ends_with(char::is_whitespace)) || query.contains(char::is_whitespace) { return; }
        let query = query.to_lowercase();
        self.composer.suggestions = self.store.group_people(&t.chat).unwrap_or_default().into_iter()
            .filter(|(id, name)| name.to_lowercase().contains(&query) || id.starts_with(&query))
            .take(5).collect();
    }

    pub(super) fn choose_mention(&mut self, id: String) -> Task<Message> {
        if !self.composer.suggestions.iter().any(|(key, _)| key == &id) { return Task::none(); }
        if let Some((prefix, _)) = self.draft.text().rsplit_once('@') {
            let user = id.split('@').next().unwrap_or_default();
            self.draft = content(&format!("{prefix}@{user} "));
            if !self.composer.selected.contains(&id) { self.composer.selected.push(id); }
        }
        self.composer.suggestions.clear();
        operation::focus(COMPOSER)
    }
}

/// What the bar over selected text does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style { Bold, Italic, Strike, Code, Numbers, Bullets, Quote }

/// The words with or without their marks. Marks go around each line, without the space at its ends.
fn wrap(text: &str, mark: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let on = |l: &str| l.trim().len() > mark.len() * 2 && l.trim().starts_with(mark) && l.trim().ends_with(mark);
    let all = lines.iter().filter(|l| !l.trim().is_empty()).all(|l| on(l));
    lines.iter().map(|l| {
        let core = l.trim();
        if core.is_empty() { return (*l).to_owned(); }
        let from = l.len() - l.trim_start().len();
        let new = if all { core[mark.len()..core.len() - mark.len()].to_owned() } else if on(l) { core.to_owned() } else { format!("{mark}{core}{mark}") };
        format!("{}{new}{}", &l[..from], &l[from + core.len()..])
    }).collect::<Vec<_>>().join("\n")
}

/// The lines as a list or a quote, or plain again.
fn list(lines: &[String], style: Style) -> String {
    let bare = |l: &str| -> (Option<Style>, String) {
        if let Some(s) = l.strip_prefix("> ") { return (Some(Style::Quote), s.into()); }
        if let Some(s) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) { return (Some(Style::Bullets), s.into()); }
        let digits = l.bytes().take_while(u8::is_ascii_digit).count();
        match l[digits..].strip_prefix(". ") { Some(s) if digits > 0 => (Some(Style::Numbers), s.into()), _ => (None, l.into()) }
    };
    let all = lines.iter().all(|l| bare(l).0 == Some(style));
    lines.iter().enumerate().map(|(i, l)| {
        let (_, s) = bare(l);
        match style { _ if all => s, Style::Quote => format!("> {s}"), Style::Numbers => format!("{}. {s}", i + 1), _ => format!("- {s}") }
    }).collect::<Vec<_>>().join("\n")
}

impl App {
    /// Whether words are selected in the message bar, which shows the format bar.
    pub(super) fn selecting(&self) -> bool { self.draft.selection().is_some_and(|s| !s.trim().is_empty()) }

    fn paste(&mut self, text: String) -> Task<Message> {
        self.update(Message::Edit(text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text)))))
    }

    pub(super) fn format(&mut self, style: Style) -> Task<Message> {
        let Some(chosen) = self.draft.selection().filter(|s| !s.trim().is_empty()) else { return operation::focus(COMPOSER) };
        let mark = match style { Style::Bold => "*", Style::Italic => "_", Style::Strike => "~", Style::Code => "`", _ => "" };
        let new = if style == Style::Code && chosen.trim().contains('\n') {
            let core = chosen.trim();
            core.strip_prefix("```").and_then(|s| s.strip_suffix("```")).map_or_else(|| format!("```{core}```"), |s| s.trim_matches('\n').to_owned())
        } else if !mark.is_empty() {
            wrap(&chosen, mark)
        } else {
            // Lists take whole lines.
            let c = self.draft.cursor();
            let other = c.selection.map_or(c.position.line, |s| s.line);
            let (first, last) = (c.position.line.min(other), c.position.line.max(other));
            let lines: Vec<String> = (first..=last).filter_map(|i| self.draft.line(i)).map(|l| l.text.into_owned()).collect();
            let end = lines.last().map_or(0, String::len);
            self.draft.move_to(text_editor::Cursor { position: text_editor::Position { line: last, column: end }, selection: Some(text_editor::Position { line: first, column: 0 }) });
            list(&lines, style)
        };
        let task = self.paste(new.clone());
        // Keep the new words selected, so that another style can be added.
        let end = self.draft.cursor().position;
        let line = end.line.saturating_sub(new.matches('\n').count());
        let first = new.split('\n').next().unwrap_or_default().len();
        let whole = if line == end.line { end.column } else { self.draft.line(line).map_or(0, |l| l.text.len()) };
        let start = text_editor::Position { line, column: whole.saturating_sub(first) };
        self.draft.move_to(text_editor::Cursor { position: end, selection: Some(start) });
        Task::batch([task, operation::focus(COMPOSER)])
    }

    /// Looks for a ":name" before the cursor. `closed` is whether a colon was just typed.
    pub(super) fn suggest_emoji(&mut self, closed: bool) {
        self.composer.emoji.clear();
        self.composer.at = 0;
        let c = self.draft.cursor();
        if c.selection.is_some_and(|s| s != c.position) { return; }
        let Some(before) = self.draft.line(c.position.line).and_then(|l| l.text.get(..c.position.column).map(str::to_owned)) else { return };
        if closed {
            let named = before.strip_suffix(':').and_then(emoji::typed).and_then(|(from, name)| Some((from, emojis::get_by_shortcode(name)?)));
            if let Some((from, e)) = named { self.swap(from, e.as_str()); }
            return;
        }
        if let Some((_, name)) = emoji::typed(&before) {
            self.composer.emoji = emoji::search(name, &self.picker.recent);
            self.composer.emoji.truncate(8);
        }
    }

    /// Puts an emoji in the place of what was typed from `from` on.
    fn swap(&mut self, from: usize, e: &'static str) {
        let position = self.draft.cursor().position;
        self.draft.move_to(text_editor::Cursor { position, selection: Some(text_editor::Position { line: position.line, column: from }) });
        self.draft.perform(text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(e.to_owned()))));
        self.used(e);
    }

    pub(super) fn take_emoji(&mut self, i: Option<usize>) -> Task<Message> {
        let chosen = self.composer.emoji.get(i.unwrap_or(self.composer.at)).copied();
        let c = self.draft.cursor().position;
        let from = self.draft.line(c.line).and_then(|l| emoji::typed(l.text.get(..c.column)?).map(|t| t.0));
        if let (Some(e), Some(from)) = (chosen, from) { self.swap(from, e); }
        self.composer.emoji.clear();
        operation::focus(COMPOSER)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Action { Record, Stop, Preview, Cancel, Send, Tick }

/// A voice message or song that is playing or paused.
pub(super) struct Playback {
    pub id: String,
    path: String,
    format: &'static str,
    child: Option<Child>,
    /// Where the player says it is, as the bits of an f32; not a number before it starts.
    clock: Arc<AtomicU32>,
    /// Where this stretch started, in seconds.
    from: f32,
    pub speed: f32,
    length: f32,
}

impl Playback {
    pub fn playing(&self) -> bool { self.child.is_some() }

    /// How far it is, in seconds.
    pub fn position(&self) -> f32 {
        let clock = f32::from_bits(self.clock.load(Ordering::Relaxed));
        let at = if self.playing() && clock.is_finite() { self.from + (clock - self.from).max(0.0) * self.speed } else { self.from };
        if self.length > 0.0 { at.min(self.length) } else { at }
    }

    pub fn part(&self) -> f32 { if self.length > 0.0 { self.position() / self.length } else { 0.0 } }

    fn start(&mut self) -> std::io::Result<()> {
        self.stop();
        self.clock = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        let mut cmd = tool("ffplay");
        cmd.args(["-nodisp", "-autoexit", "-vn", "-sn", "-v", "error", "-stats", "-protocol_whitelist", "file", "-ss", &format!("{:.2}", self.from)]);
        if self.speed != 1.0 { cmd.args(["-af", &format!("atempo={}", self.speed)]); }
        let mut child = cmd.args(["-f", self.format, "-i"]).arg(&self.path).stderr(Stdio::piped()).spawn()?;
        if let Some(mut out) = child.stderr.take() {
            let clock = self.clock.clone();
            std::thread::spawn(move || {
                let (mut line, mut buf) = (vec![], [0; 512]);
                while let Ok(n @ 1..) = out.read(&mut buf) {
                    for b in &buf[..n] {
                        if !matches!(b, b'\r' | b'\n') { if line.len() < 400 { line.push(*b); } continue; }
                        let at = std::str::from_utf8(&line).ok().and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse::<f32>().ok());
                        if let Some(at) = at.filter(|s| s.is_finite()) { clock.store(at.to_bits(), Ordering::Relaxed); }
                        line.clear();
                    }
                }
            });
        }
        self.child = Some(child);
        Ok(())
    }

    fn stop(&mut self) {
        self.from = self.position();
        terminate(&mut self.child);
    }
}

impl Drop for Playback {
    fn drop(&mut self) { terminate(&mut self.child); }
}

/// How FFplay reads a sound file, named so that it never has to guess. None for others.
pub(super) fn sound(kind: &str, mime: Option<&str>) -> Option<&'static str> {
    if kind == "voice" { return Some("ogg"); }
    if kind != "audio" { return None; }
    Some(match mime.unwrap_or_default().split(';').next().unwrap_or_default().trim() {
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "mov",
        "audio/aac" => "aac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/flac" => "flac",
        "audio/amr" => "amr",
        _ => return None,
    })
}

impl App {
    /// Plays, pauses or goes on with a sound.
    pub(super) fn play_note(&mut self, id: String, path: String) {
        if let Some(now) = self.composer.playback.as_mut().filter(|p| p.id == id) {
            if now.playing() { now.stop(); return; }
        } else {
            let Some((format, length)) = self.message(&id).and_then(|m| Some((sound(&m.kind, m.mime.as_deref())?, m.seconds.unwrap_or(0) as f32))) else { return };
            let speed = self.composer.playback.as_ref().map_or(1.0, |p| p.speed);
            self.composer.playback = Some(Playback { id, path, format, child: None, clock: Arc::default(), from: 0.0, speed, length });
        }
        self.resume();
    }

    fn resume(&mut self) {
        if self.side.locked || self.call.is_some() || self.composer.voice.is_some() { self.composer.playback = None; return; }
        if let Some(now) = &mut self.composer.playback && let Err(e) = now.start() {
            self.composer.playback = None;
            self.problem = Some(format!("Could not start the player. Reinstall whats-rs. ({e})"));
        }
    }

    pub(super) fn seek_note(&mut self, id: &str, part: f32) {
        let Some(path) = self.message(id).and_then(|m| m.path.clone()).filter(|p| Path::new(p).is_file()) else { return };
        if self.composer.playback.as_ref().is_none_or(|p| p.id != id) { self.play_note(id.to_owned(), path); }
        let Some(now) = &mut self.composer.playback else { return };
        let playing = now.playing();
        now.stop();
        now.from = part * now.length;
        if playing { self.resume(); }
    }

    pub(super) fn next_speed(&mut self) {
        let Some(now) = &mut self.composer.playback else { return };
        let playing = now.playing();
        now.stop();
        now.speed = if now.speed < 1.25 { 1.5 } else if now.speed < 1.75 { 2.0 } else { 1.0 };
        if playing { self.resume(); }
    }
}

fn tool(name: &str) -> Process {
    let mut cmd = Process::new(crate::bundle::tool(name));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Reads `ffmpeg -sources pulse`, which marks the default source with `*`. Without a
/// microphone the default can be a monitor, which records what the computer is playing.
fn default_is_microphone(sources: &str) -> bool {
    sources.lines().find_map(|s| s.strip_prefix("* ")).and_then(|s| s.split_whitespace().next())
        .is_some_and(|name| !name.ends_with(".monitor"))
}

pub(super) struct Voice {
    path: PathBuf,
    capture: Option<Child>,
    player: Option<Child>,
    pub started: Instant,
    pub stopping: bool,
}

fn terminate(child: &mut Option<Child>) {
    if let Some(mut child) = child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        terminate(&mut self.capture);
        terminate(&mut self.player);
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Voice {
    pub fn recording(&self) -> bool { self.capture.is_some() }

    fn start(dir: &Path) -> Result<Self, &'static str> {
        let (format, input) = if cfg!(windows) {
            let devices = tool("ffmpeg").args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"])
                .stderr(Stdio::piped()).output().map_err(|_| "Could not start the recorder. Reinstall whats-rs.")?;
            let list = String::from_utf8_lossy(&devices.stderr);
            let mic = list.lines().find(|s| s.trim().ends_with("(audio)")).and_then(|s| s.split('"').nth(1))
                .ok_or("No microphone found. Check Windows microphone permissions.")?;
            ("dshow", format!("audio={mic}"))
        } else {
            // PulseAudio, or PipeWire through pipewire-pulse.
            let sources = tool("ffmpeg").args(["-hide_banner", "-sources", "pulse"])
                .stdout(Stdio::piped()).output().map_err(|_| "Could not start the recorder. Reinstall whats-rs.")?;
            if !default_is_microphone(&String::from_utf8_lossy(&sources.stdout)) {
                return Err("No microphone found. Check the default input in your sound settings.");
            }
            ("pulse", "default".to_owned())
        };
        std::fs::create_dir_all(dir).map_err(|_| "Cannot create the voice note folder.")?;
        let path = dir.join(format!("draft-{}-{}.ogg", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let capture = tool("ffmpeg").stdin(Stdio::piped()).args(["-hide_banner", "-nostats", "-n", "-f", format, "-i",
            &input, "-t", "300", "-ac", "1", "-ar", "16000", "-c:a", "libopus", "-b:a", "32k", "-f", "ogg"])
            .arg(&path).spawn().map_err(|_| "Cannot start voice recording.")?;
        Ok(Self { path, capture: Some(capture), player: None, started: Instant::now(), stopping: false })
    }

    fn tick(&mut self) -> Result<(), &'static str> {
        if let Some(child) = self.capture.as_mut()
            && let Some(status) = child.try_wait().map_err(|_| "Recording failed.")? {
            self.capture = None;
            if !status.success() || self.path.metadata().map_or(true, |m| m.len() < 200) {
                return Err(if cfg!(windows) { "No audio recorded. Check Windows microphone permissions." }
                    else { "No audio recorded. Check that your microphone and sound server are working." });
            }
        }
        if let Some(child) = self.player.as_mut() && child.try_wait().ok().flatten().is_some() { self.player = None; }
        Ok(())
    }
}

impl App {
    pub(super) fn voice_action(&mut self, action: Action) {
        if matches!(action, Action::Cancel) { self.composer.voice = None; return; }
        let Some(t) = &self.thread else { return };
        if self.side.locked || self.call.is_some() { return; }
        if matches!(action, Action::Record) && self.composer.voice.is_none() {
            self.composer.playback = None;
            let Some(db) = self.store.path() else { return };
            let Some(dir) = db.parent() else { return };
            match Voice::start(&dir.join("voice")) {
                Ok(v) => self.composer.voice = Some(v),
                Err(s) => self.problem = Some(s.into()),
            }
            return;
        }
        if let Some(now) = &mut self.composer.playback && matches!(action, Action::Tick)
            && let Some(child) = &mut now.child && !matches!(child.try_wait(), Ok(None)) {
            let failed = !f32::from_bits(now.clock.load(Ordering::Relaxed)).is_finite() && now.length > now.from + 1.0;
            self.composer.playback = None;
            if failed { self.problem = Some("Could not play this sound.".into()); }
        }
        let Some(v) = self.composer.voice.as_mut() else { return };
        match action {
            Action::Tick => if let Err(e) = v.tick() {
                self.problem = Some(e.into());
                self.composer.voice = None;
            },
            Action::Stop if !v.stopping => {
                v.stopping = true;
                if let Some(input) = v.capture.as_mut().and_then(|c| c.stdin.as_mut())
                    && input.write_all(b"q\n").is_err() { self.composer.voice = None; }
            }
            Action::Preview if !v.recording() => {
                terminate(&mut v.player);
                match tool("ffplay").args(["-nodisp", "-autoexit", "-i"]).arg(&v.path).spawn() {
                    Ok(child) => v.player = Some(child),
                    Err(_) => self.problem = Some("Could not start the player. Reinstall whats-rs.".into()),
                }
            }
            Action::Send if !v.recording() => {
                terminate(&mut v.player);
                let path = v.path.with_file_name(format!("voice-{}.ogg", chrono::Utc::now().timestamp_micros()));
                if std::fs::rename(&v.path, &path).is_err() {
                    self.problem = Some("Could not save the voice note.".into());
                    return;
                }
                self.composer.voice = None;
                self.tell(Command::Voice { chat: t.chat.clone(), path });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_go_on_and_off() {
        assert_eq!(wrap(" hi there ", "*"), " *hi there* ");
        assert_eq!(wrap("*hi*", "*"), "hi");
        assert_eq!(wrap("a\n\nb", "_"), "_a_\n\n_b_");
        let l = |s: &str| s.split('\n').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(list(&l("a\nb"), Style::Numbers), "1. a\n2. b");
        assert_eq!(list(&l("1. a\n2. b"), Style::Bullets), "- a\n- b");
        assert_eq!(list(&l("- a\n- b"), Style::Bullets), "a\nb");
        assert_eq!(list(&l("a"), Style::Quote), "> a");
    }

    /// Needs FFMPEG_PATH and FFPLAY_PATH, and a sound device.
    #[test]
    #[ignore]
    fn the_real_player_reports_its_position() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ogg");
        assert!(tool("ffmpeg").args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono", "-t", "6", "-c:a", "libopus"]).arg(&path).status().unwrap().success());
        let mut p = Playback { id: "a".into(), path: path.to_string_lossy().into_owned(), format: "ogg", child: None, clock: Arc::default(), from: 1.0, speed: 2.0, length: 6.0 };
        p.start().unwrap();
        let begun = Instant::now();
        while p.position() < 3.0 { assert!(begun.elapsed().as_secs() < 8, "stuck at {}", p.position()); std::thread::sleep(std::time::Duration::from_millis(20)); }
        p.stop();
        let at = p.position();
        assert!((3.0..4.0).contains(&at), "{at}");
        p.speed = 1.0;
        p.start().unwrap();
        assert!(p.child.as_mut().unwrap().wait().unwrap().success());
        assert!(p.position() > 5.5, "{}", p.position());
    }

    #[test]
    fn only_a_microphone_is_recorded() {
        let mic = "Auto-detected sources for pulse:\n  out.monitor [Monitor of Speakers] (none)\n* in.mono [Mic] (none)\n";
        let speakers = "Auto-detected sources for pulse:\n* out.monitor [Monitor of Speakers] (none)\n  in.mono [Mic] (none)\n";
        let no_server = "Auto-detected sources for pulse:\nCannot list sources: Generic error in an external library\n";
        assert!(default_is_microphone(mic));
        assert!(!default_is_microphone(speakers));
        assert!(!default_is_microphone(no_server));
    }

    /// Needs FFMPEG_PATH and a microphone.
    #[test]
    #[ignore]
    fn the_real_recorder_saves_a_voice_note() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let mut voice = Voice::start(dir.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        voice.capture.as_mut().unwrap().stdin.take().unwrap().write_all(b"q").unwrap();
        let begun = Instant::now();
        while voice.recording() { assert!(begun.elapsed().as_secs() < 8, "did not stop"); voice.tick().unwrap(); std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert!(voice.path.metadata().unwrap().len() >= 200);
    }

    #[test]
    fn a_sound_knows_where_it_is() {
        let clock = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        let mut p = Playback { id: "a".into(), path: String::new(), format: "ogg", child: None, clock: clock.clone(), from: 4.0, speed: 2.0, length: 10.0 };
        assert_eq!(p.position(), 4.0);
        p.child = Some(Process::new(if cfg!(windows) { "cmd" } else { "true" }).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap());
        assert_eq!(p.position(), 4.0, "not started yet");
        clock.store(5.0f32.to_bits(), Ordering::Relaxed);
        assert_eq!(p.position(), 6.0);
        p.stop();
        assert_eq!((p.position(), p.playing()), (6.0, false));
        assert_eq!(sound("audio", Some("audio/mpeg")), Some("mp3"));
        assert_eq!(sound("audio", Some("application/x-msdownload")), None);
    }
}
