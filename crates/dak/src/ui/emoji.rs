//! Every emoji, by category and by name.
use super::theme::Palette;
use super::widgets::{Icon, draw, flat, gap, icon, menu_box, pad, preview, scroll, strong, thin};
use super::{Element, Message};
use emojis::Group;
use iced::widget::{Row, button, column, container, row, scrollable, text, text_input};
use iced::{Border, Center, Fill, Font, border};

/// The platform color emoji font. Without this fallback picks the first
/// system font covering each codepoint, which on Linux is often a
/// monochrome outline font instead of the color one.
#[cfg(windows)]
const EMOJI_FONT_NAME: &str = "Segoe UI Emoji";
#[cfg(target_os = "macos")]
const EMOJI_FONT_NAME: &str = "Apple Color Emoji";
#[cfg(not(any(windows, target_os = "macos")))]
const EMOJI_FONT_NAME: &str = "Noto Color Emoji";
const EMOJI_FONT: Font = Font::with_name(EMOJI_FONT_NAME);

/// The search field and the list, for focus and scrolling.
pub const SEARCH: &str = "emoji-search";
pub const LIST: &str = "emoji-list";
pub const WIDTH: f32 = 376.0;
pub const HEIGHT: f32 = 416.0;
const TABS_H: f32 = 44.0;
const FIELD_H: f32 = 52.0;
const LIST_H: f32 = HEIGHT - TABS_H - FIELD_H;
const HEAD: f32 = 36.0;
const CELL: f32 = 44.0;
const ACROSS: usize = 8;
const RECENT: usize = 24;

type Section = (&'static str, &'static Icon, &'static [Group]);
const SECTIONS: [Section; 8] = [
    ("Smileys & People", &icon::face, &[Group::SmileysAndEmotion, Group::PeopleAndBody]),
    ("Animals & Nature", &icon::animal, &[Group::AnimalsAndNature]),
    ("Food & Drink", &icon::food, &[Group::FoodAndDrink]),
    ("Activity", &icon::sport, &[Group::Activities]),
    ("Travel & Places", &icon::travel, &[Group::TravelAndPlaces]),
    ("Objects", &icon::object, &[Group::Objects]),
    ("Symbols", &icon::symbol, &[Group::Symbols]),
    ("Flags", &icon::flag, &[Group::Flags]),
];

/// Newer ones show as an empty box in Windows' font.
fn known(e: &&'static emojis::Emoji) -> bool { e.unicode_version() <= emojis::UnicodeVersion::new(15, 1) }

/// Every emoji with the words that describe it, from emojibase.
static WORDS: std::sync::LazyLock<Vec<(&'static str, Vec<&'static str>)>> = std::sync::LazyLock::new(|| {
    include_str!("../../assets/emoji-words.txt").lines().filter_map(|l| {
        let (e, words) = l.split_once('\t')?;
        Some((emojis::get(e).filter(known)?.as_str(), words.split(' ').collect()))
    }).collect()
});

/// The most used ones, which come first among equals.
const POPULAR: &str = "😂 ❤️ 🤣 👍 😭 🙏 😘 🥰 😍 😊 🎉 😁 💕 🥺 😅 🔥 🤦 🤷 🙄 😆 🤗 😉 🎂 🤔 👏 🙂 😳 🥳 😎 👌 💜 😔 💪 ✨ 💖 👀 😋 😏 😢 👉 💗 😩 💯 🌹 💞 🎈 💙 😃 😡 💐 😜 🙈 🤞 😄 🤤 🙌 🤪 😀 💋 💀 👇 💔 😌 💓 🤩 🙃 😬 😱 😴 🤭 😐 🌞 😒 😇 🌸 😈 🎶 ✌️ 🎊 🥵 😞 💚 ☀️ 🖤 💰 😚 👑 🎁 💥 🙋 😑 🥴 👈 💩 ✅ 👋 🤮 😤 🤢 🌟 ❗ 😥 🌈 💛 😝 😫 😲 🔴 🌻 🤯 💃 👊 🤬 🏃 😕 ⚡ ☕ 🍀 💦 ⭐ 🦋 😹";

/// Emoji for a word or a :name:, the best first.
pub fn search(query: &str, recent: &[&'static str]) -> Vec<&'static str> {
    let query = query.trim().to_lowercase();
    let terms: Vec<&str> = query.split([' ', '_']).filter(|t| !t.is_empty()).collect();
    if terms.is_empty() { return vec![]; }
    let named = emojis::get_by_shortcode(&query).map(|e| e.as_str());
    let mut found: Vec<_> = WORDS.iter().enumerate().filter_map(|(order, (e, words))| {
        // Every term has to fit. A whole word is better than the start of one.
        let mut far = 0;
        for t in &terms {
            far += words.iter().filter(|w| w.starts_with(t)).map(|w| usize::from(w.len() > t.len())).min()?;
        }
        let used = recent.iter().position(|r| r == e).unwrap_or(usize::MAX);
        let liked = POPULAR.split(' ').position(|r| r == *e).unwrap_or(usize::MAX);
        Some(((Some(*e) != named, far, used, liked, order), *e))
    }).collect();
    if let Some(e) = named && !found.iter().any(|f| f.1 == e) { found.push(((false, 0, 0, 0, 0), e)); }
    found.sort_unstable_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// The ":name" being typed at the end of `before`: where it starts, and its letters.
pub fn typed(before: &str) -> Option<(usize, &str)> {
    let from = before.rfind(':')?;
    let name = &before[from + 1..];
    let fits = name.len() >= 2 && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '+') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'));
    (fits && (from == 0 || before[..from].ends_with(char::is_whitespace))).then_some((from, name))
}

#[derive(Default)]
pub struct Picker {
    pub query: String,
    /// How far the list is scrolled.
    pub y: f32,
    pub recent: Vec<&'static str>,
}

enum Line { Head(&'static str), Cells(Vec<&'static str>) }
impl Line {
    fn height(&self) -> f32 { if matches!(self, Self::Head(_)) { HEAD } else { CELL } }
}

impl Picker {
    pub fn load(saved: Option<String>) -> Self {
        Self { recent: saved.iter().flat_map(|s| s.split(' ')).filter_map(|e| emojis::get(e)).map(|e| e.as_str()).collect(), ..Self::default() }
    }

    /// Puts an emoji first among the recent ones, and returns them all to be saved.
    pub fn used(&mut self, emoji: &str) -> Option<String> {
        let emoji = emojis::get(emoji)?.as_str();
        self.recent.retain(|e| *e != emoji);
        self.recent.insert(0, emoji);
        self.recent.truncate(RECENT);
        Some(self.recent.join(" "))
    }

    pub fn reset(&mut self) {
        self.query.clear();
        self.y = 0.0;
    }

    fn lines(&self) -> Vec<Line> {
        let query = self.query.trim().to_lowercase();
        let mut lines = vec![];
        let mut add = |head: Option<&'static str>, all: Vec<&'static str>| {
            if all.is_empty() { return; }
            lines.extend(head.map(Line::Head));
            lines.extend(all.chunks(ACROSS).map(|c| Line::Cells(c.to_vec())));
        };
        if !query.is_empty() {
            add(None, search(&query, &[]));
            return lines;
        }
        add(Some("Recent reactions"), self.recent.clone());
        for (name, _, groups) in SECTIONS {
            add(Some(name), groups.iter().flat_map(Group::emojis).filter(known).map(|e| e.as_str()).collect());
        }
        lines
    }

    /// Where a tab's section starts. The first tab is the recent ones.
    pub fn start(&self, tab: usize) -> f32 {
        let Some((name, ..)) = tab.checked_sub(1).and_then(|i| SECTIONS.get(i)) else { return 0.0 };
        self.lines().iter().take_while(|l| !matches!(l, Line::Head(h) if h == name)).map(Line::height).sum()
    }

    /// `pick` is what choosing an emoji does.
    pub fn view<'a>(&'a self, p: &'static Palette, hint: &'a str, pick: impl Fn(&'static str) -> Message) -> Element<'a> {
        let lines = self.lines();
        let mut now = 0;
        let mut at = 0.0;
        for l in &lines {
            if at > self.y + 1.0 { break; }
            if let Line::Head(h) = l { now = SECTIONS.iter().position(|s| s.0 == *h).map_or(0, |i| i + 1); }
            at += l.height();
        }
        let searching = !self.query.trim().is_empty();
        let tabs = std::iter::once(&icon::recent).chain(SECTIONS.iter().map(|s| s.1)).enumerate().map(|(i, mark)| {
            let on = i == now && !searching;
            let face = container(draw(mark, 20.0, if on { p.ink } else { p.ink_muted })).center_x(Fill).center_y(TABS_H - 3.0);
            let under = container(gap(1.0, 3.0)).width(Fill).style(move |_| container::Style { background: on.then(|| p.accent.into()), border: Border { radius: border::top(2.0), ..Border::default() }, ..container::Style::default() });
            button(column![face, under]).width(Fill).padding(0).on_press(Message::PickTab(i)).style(flat(None, p.surface_raised, p.ink, 8.0)).into()
        });
        let field = text_input(hint, &self.query)
            .id(SEARCH)
            .on_input(Message::PickSearch)
            .size(15)
            .padding(pad(0.0, 8.0, 0.0, 8.0))
            .style(move |_, _| text_input::Style { background: iced::Color::TRANSPARENT.into(), border: Border::default(), icon: p.ink_muted, placeholder: p.ink_muted, value: p.ink, selection: p.selection });
        let field = container(row![draw(&icon::search, 18.0, p.ink_muted), field].align_y(Center).height(Fill)).padding([0, 14]).height(36).width(Fill).style(move |_| container::Style {
            background: Some(p.surface_raised.into()),
            border: Border { radius: 18.0.into(), ..Border::default() },
            ..container::Style::default()
        });
        // Only what is in view is made, as there are almost two thousand.
        let mut list = column![].width(Fill);
        let (mut y, mut skipped) = (0.0, 0.0);
        let empty = lines.is_empty();
        for l in lines {
            let h = l.height();
            if y + h < self.y - CELL * 4.0 || y > self.y + LIST_H + CELL * 4.0 {
                skipped += h;
            } else {
                if skipped > 0.0 { list = list.push(gap(1.0, skipped)); skipped = 0.0; }
                list = list.push(match l {
                    Line::Head(s) => Element::from(container(strong(s, p.ink_muted)).padding(pad(0.0, 0.0, 0.0, 6.0)).center_y(HEAD)),
                    Line::Cells(all) => Row::with_children(all.into_iter().map(|e| {
                        button(container(text(e).font(EMOJI_FONT).size(25.0).line_height(iced::Pixels(32.0))).center(CELL)).padding(0).on_press(pick(e)).style(flat(None, p.surface_raised, p.ink, 10.0)).into()
                    })).into(),
                });
            }
            y += h;
        }
        if skipped > 0.0 { list = list.push(gap(1.0, skipped)); }
        if empty { list = list.push(container(preview("No emoji found", p.ink_muted)).center_x(Fill).padding(24)); }
        let list = scrollable(container(list).padding([0, 12])).id(LIST).width(Fill).height(LIST_H - 8.0).direction(thin()).style(scroll(p)).on_scroll(|v| Message::PickScroll(v.absolute_offset().y));
        container(column![container(Row::with_children(tabs)).padding([0, 8]), container(field).padding([8, 12]), list]).width(WIDTH).height(HEIGHT).style(menu_box(p)).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_cells_use_platform_color_emoji_font() {
        #[cfg(windows)]
        assert_eq!(EMOJI_FONT_NAME, "Segoe UI Emoji");
        #[cfg(target_os = "macos")]
        assert_eq!(EMOJI_FONT_NAME, "Apple Color Emoji");
        #[cfg(not(any(windows, target_os = "macos")))]
        assert_eq!(EMOJI_FONT_NAME, "Noto Color Emoji");
    }

    #[test]
    fn typing_a_name_suggests_emoji() {
        assert_eq!(search("laugh", &[])[..3], ["😂", "🤣", "😆"]);
        assert_eq!(search("laugh", &["😹"])[0], "😹");
        assert_eq!(search("joy", &[])[0], "😂");
        assert_eq!(search("+1", &[])[0], "👍");
        assert!(search("birthday", &[]).contains(&"🎂") && search("qqqq", &[]).is_empty());
        assert_eq!(typed("so :lau"), Some((3, "lau")));
        assert_eq!(typed(":+1"), Some((0, "+1")));
        for no in ["10:30", ":l", "a:laugh", ": laugh", ":30", "http://x", ":-)"] { assert_eq!(typed(no), None, "{no}"); }
    }

    #[test]
    fn emoji_are_found_by_name_and_section() {
        let mut picker = Picker::load(Some("👍 nonsense 🎉".into()));
        assert_eq!(picker.recent, ["👍", "🎉"]);
        assert_eq!(picker.used("🎉").as_deref(), Some("🎉 👍"));
        assert_eq!(picker.start(0), 0.0);
        assert_eq!(picker.start(1), HEAD + CELL);
        assert!(picker.start(8) > picker.start(7));
        picker.query = " Heart ".into();
        assert!(picker.lines().iter().any(|l| matches!(l, Line::Cells(c) if c.contains(&"❤️"))));
        picker.query = "zzzz".into();
        assert!(picker.lines().is_empty());
    }
}
