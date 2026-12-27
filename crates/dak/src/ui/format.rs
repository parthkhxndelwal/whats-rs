// WhatsApp's text formatting: *bold*, _italic_, ~struck~, `code`, ```blocks```,
// "> quotes", "- bullets" and "1. numbers".
use super::bubble::{self, Mark, Part, Piece};
use super::theme::Palette;
use super::view::{Seg, text_segments, web_links};
use super::widgets::{BOLD, BOLD_ITALIC, ITALIC, MEDIUM, MONO, boxed, gap, pad};
use super::Element;
use crate::store::Mention;
use iced::widget::{column, container, row, stack};
use iced::{Border, Fill, border};
use std::borrow::Cow;
use std::ops::Range;

const STRONG: u8 = 1;
const SLANT: u8 = 2;
const STRUCK: u8 = 4;
const CODE: u8 = 8;

#[derive(Debug, PartialEq)]
enum Block<'a> {
    Text(&'a str),
    Quote(Vec<&'a str>),
    /// What stands in front of the line, and the line.
    Item(Cow<'a, str>, &'a str),
    Code(&'a str),
}

/// Whether there is anything here to format. Cheap, as every message is asked.
pub fn marked(text: &str) -> bool {
    text.bytes().any(|b| matches!(b, b'*' | b'_' | b'~' | b'`')) || text.lines().any(|l| lead(l).is_some())
}

/// The quote, bullet or number a line starts with, and the rest of the line.
fn lead(line: &str) -> Option<Block<'_>> {
    if let Some(rest) = line.strip_prefix("> ") { return Some(Block::Quote(vec![rest])); }
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return (!rest.trim().is_empty()).then_some(Block::Item("•".into(), rest));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line.get(digits..)?.strip_prefix(". ")?;
    ((1..=3).contains(&digits) && !rest.trim().is_empty()).then(|| Block::Item(line[..=digits].into(), rest))
}

fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut out = vec![];
    let mut rest = text;
    while !rest.is_empty() {
        // A block of code over several lines. On one line it is like `code`.
        let code = rest.match_indices("```").find_map(|(from, _)| {
            let inner = &rest[from + 3..];
            let len = inner.find("```")?;
            let body = &inner[..len];
            (body.contains('\n') && !body.trim().is_empty() && (from == 0 || rest[..from].ends_with(char::is_whitespace))).then_some((from, body, from + len + 6))
        });
        let (words, code, after) = code.map_or((rest, None, rest.len()), |(from, body, to)| (&rest[..from], Some(body), to));
        lines(if code.is_some() { words.strip_suffix('\n').unwrap_or(words) } else { words }, &mut out);
        if let Some(body) = code { out.push(Block::Code(body.trim_matches(['\n', '\r']))); }
        rest = &rest[after..];
        if code.is_some() { rest = rest.strip_prefix('\n').unwrap_or(rest); }
    }
    out
}

fn lines<'a>(text: &'a str, out: &mut Vec<Block<'a>>) {
    // Where the plain lines before this one start.
    let (mut plain, mut at): (Option<usize>, usize) = (None, 0);
    let end = |plain: &mut Option<usize>, to: usize, out: &mut Vec<Block<'a>>| {
        if let Some(from) = plain.take() {
            let words = text[from..to].strip_suffix('\n').unwrap_or(&text[from..to]);
            if !words.trim().is_empty() { out.push(Block::Text(words)); }
        }
    };
    for whole in text.split_inclusive('\n') {
        let line = whole.trim_end_matches(['\n', '\r']);
        match lead(line) {
            Some(block) => {
                end(&mut plain, at, out);
                match (block, out.last_mut()) {
                    (Block::Quote(mut more), Some(Block::Quote(all))) if text[..at].ends_with('\n') => all.append(&mut more),
                    (block, _) => out.push(block),
                }
            }
            None => { plain.get_or_insert(at); }
        }
        at += whole.len();
    }
    end(&mut plain, text.len(), out);
}

/// The parts of a text and how each looks, without the marks.
fn runs(text: &str) -> Vec<(Range<usize>, u8)> {
    let mut links = vec![];
    let mut at = 0;
    for (part, link) in web_links(text) {
        if link { links.push(at..at + part.len()); }
        at += part.len();
    }
    let mut out = vec![];
    // Marks do not reach past the end of a line.
    let mut from = 0;
    for line in text.split_inclusive('\n') {
        inline(text, from..from + line.len(), 0, &links, &mut out);
        from += line.len();
    }
    // Pieces that look the same are one.
    out.dedup_by(|b, a| { let one = a.1 == b.1 && a.0.end == b.0.start; if one { a.0.end = b.0.end; } one });
    out
}

fn inline(text: &str, range: Range<usize>, style: u8, links: &[Range<usize>], out: &mut Vec<(Range<usize>, u8)>) {
    let bytes = text.as_bytes();
    let link = |i: usize| links.get(links.partition_point(|l| l.end <= i)).filter(|l| l.start <= i);
    let solid = |i: usize, before: bool| if before { text[..i].ends_with(char::is_alphanumeric) } else { text[i..].starts_with(char::is_alphanumeric) };
    let mut plain = range.start;
    let mut i = range.start;
    // Marks known to have no partner further on.
    let mut single = 0;
    while i < range.end {
        if let Some(l) = link(i) { i = l.end.max(i + 1); continue; }
        let (kind, wide) = match bytes[i] {
            b'`' if text[i..range.end].starts_with("```") => (CODE, 3),
            b'`' => (CODE, 1),
            b'*' => (STRONG, 1),
            b'_' => (SLANT, 1),
            b'~' => (STRUCK, 1),
            _ => { i += 1; continue; }
        };
        let flag = if wide == 3 { 16 } else { kind };
        let open = i + wide;
        let opens = style & kind == 0 && single & flag == 0 && !(i > 0 && solid(i, true)) && open < range.end
            && !text[open..].starts_with(char::is_whitespace) && bytes[open] != bytes[i];
        if !opens { i += wide; continue; }
        let mark = &text[i..open];
        let close = text[open..range.end].match_indices(mark).map(|(n, _)| open + n).find(|&end| {
            end > open && !text[..end].ends_with(char::is_whitespace) && !solid(end + wide, false) && (kind == CODE || link(end).is_none())
        });
        let Some(close) = close else { single |= flag; i = open; continue };
        if plain < i { out.push((plain..i, style)); }
        if kind == CODE { out.push((open..close, style | CODE)); } else { inline(text, open..close, style | kind, links, out); }
        i = close + wide;
        plain = i;
    }
    if plain < range.end { out.push((plain..range.end, style)); }
}

/// The text without its marks, for places that show it on one line.
pub fn plain(text: &str) -> Cow<'_, str> {
    if !marked(text) { return text.into(); }
    let strip = |s: &str| runs(s).into_iter().map(|(r, _)| &s[r]).collect::<String>();
    blocks(text).iter().map(|b| match b {
        Block::Text(s) => strip(s),
        Block::Quote(all) => all.iter().map(|s| strip(s)).collect::<Vec<_>>().join("\n"),
        Block::Item(mark, s) => format!("{mark} {}", strip(s)),
        Block::Code(s) => (*s).to_owned(),
    }).collect::<Vec<_>>().join("\n").into()
}

/// Byte length of the longest emoji sequence at the start of `s`, if any.
/// Emoji sequences (flags, skin tones, ZWJ chains, keycaps) run to a few
/// dozen bytes, so the search stays in a small window.
fn emoji_at(s: &str) -> Option<usize> {
    let mut best = None;
    for (i, c) in s.char_indices() {
        let end = i + c.len_utf8();
        if end > 32 { break; }
        if emojis::get(&s[..end]).is_some() { best = Some(end); }
    }
    best
}

/// Splits plain text into alternating runs of text and emoji clusters, so
/// emoji can carry the color emoji font while the rest keeps its style.
pub(super) fn emoji_chunks(s: &str) -> Vec<(&str, bool)> {
    if s.is_ascii() { return vec![(s, false)]; }
    let mut chunks = vec![];
    let (mut plain, mut i) = (0, 0);
    while i < s.len() {
        if let Some(len) = emoji_at(&s[i..]) {
            if plain < i { chunks.push((&s[plain..i], false)); }
            chunks.push((&s[i..i + len], true));
            i += len;
            plain = i;
        } else {
            i += s[i..].chars().next().unwrap().len_utf8();
        }
    }
    if plain < s.len() { chunks.push((&s[plain..], false)); }
    if chunks.is_empty() { chunks.push((s, false)); }
    chunks
}

fn words<'a>(p: &'static Palette, text: &'a str, mentions: &[Mention], ink: iced::Color) -> Element<'a> {
    let mut parts = vec![];
    for (range, style) in runs(text) {
        let mut font = match (style & CODE > 0, style & STRONG > 0, style & SLANT > 0) {
            (true, ..) => Some(MONO),
            (_, true, true) => Some(BOLD_ITALIC),
            (_, true, _) => Some(BOLD),
            (_, _, true) => Some(ITALIC),
            _ => None,
        };
        let mark = Mark { strike: style & STRUCK > 0, code: (style & CODE > 0).then(|| p.ink.scale_alpha(0.1)) };
        if style & CODE > 0 {
            parts.push(Part { text: text[range].into(), tint: None, link: None, font, mark });
            continue;
        }
        for (s, kind) in text_segments(&text[range], mentions) {
            if kind == Seg::Mention { font = font.or(Some(MEDIUM)); }
            let link = (kind == Seg::Link).then(|| s.to_string());
            if kind == Seg::Plain {
                parts.push(Part { text: s, tint: None, link: None, font, mark });
                continue;
            }
            parts.push(Part { text: s, tint: (kind != Seg::Plain).then_some(p.link), link, font, mark });
        }
    }
    bubble::styled(parts, 15.0, 20.0, ink)
}

/// A formatted text as pieces of a bubble.
pub fn pieces<'a>(p: &'static Palette, text: &'a str, mentions: &[Mention]) -> Vec<(Piece, Element<'a>)> {
    let mut all = blocks(text);
    if all.is_empty() { return vec![(Piece::Words, bubble::words(vec![(text, None, None)], 15.0, 20.0, p.ink))]; }
    // The time follows the last words.
    let last = match all.last() { Some(Block::Text(s)) => { let s = *s; all.pop(); Some(s) } _ => None };
    let mut out = vec![];
    if !all.is_empty() {
        let mut stacked = column![].spacing(3);
        for block in all {
            stacked = stacked.push(match block {
                Block::Text(s) => words(p, s, mentions, p.ink),
                Block::Item(mark, s) => {
                    let room = if mark == "•" { 14.0 } else { 9.0 + 8.0 * (mark.len() - 1) as f32 };
                    row![container(super::widgets::body(mark, p.ink)).width(room), words(p, s, mentions, p.ink)].spacing(5).padding(pad(0.0, 0.0, 0.0, 6.0)).into()
                }
                Block::Quote(all) => {
                    let bar = container(gap(4.0, 1.0)).height(Fill).style(move |_| container::Style { background: Some(p.ink_muted.into()), border: Border { radius: border::radius(2.0), ..Border::default() }, ..container::Style::default() });
                    let lines = all.into_iter().fold(column![], |c, s| c.push(words(p, s, mentions, p.ink_muted)));
                    stack![container(lines).padding(pad(1.0, 0.0, 1.0, 12.0))].push_under(bar).into()
                }
                Block::Code(s) => boxed(bubble::styled(vec![Part { text: s.into(), tint: None, link: None, font: Some(MONO), mark: Mark::default() }], 14.0, 20.0, p.ink), p.ink.scale_alpha(0.1), 6.0).padding([6, 9]).into(),
            });
        }
        out.push((if last.is_some() { Piece::Block } else { Piece::Flow }, stacked.into()));
    }
    if let Some(s) = last { out.push((Piece::Words, words(p, s, mentions, p.ink))); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looks(text: &str) -> Vec<(&str, u8)> { runs(text).into_iter().map(|(r, s)| (&text[r], s)).collect() }

    #[test]
    fn emoji_chunks_split_only_emoji_clusters() {
        assert_eq!(emoji_chunks("hi 😀 there 🤣!"), [("hi ", false), ("😀", true), (" there ", false), ("🤣", true), ("!", false)]);
        assert_eq!(emoji_chunks("👍🏽x"), [("👍🏽", true), ("x", false)]);
        assert_eq!(emoji_chunks("plain text"), [("plain text", false)]);
        assert_eq!(emoji_chunks("😀😀"), [("😀", true), ("😀", true)]);
    }

    #[test]
    fn marks_become_styles() {
        assert_eq!(looks("a *b* _c_ ~d~ `e`"), [("a ", 0), ("b", STRONG), (" ", 0), ("c", SLANT), (" ", 0), ("d", STRUCK), (" ", 0), ("e", CODE)]);
        assert_eq!(looks("*b _bi ~all~_*"), [("b ", STRONG), ("bi ", STRONG | SLANT), ("all", STRONG | SLANT | STRUCK)]);
        assert_eq!(looks("(*b*), ```x *y*```"), [("(", 0), ("b", STRONG), ("), ", 0), ("x *y*", CODE)]);
        assert_eq!(looks("*नमस्ते* 😀"), [("नमस्ते", STRONG), (" 😀", 0)]);
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for s in ["2*3*4", "snake_case_name", "* a*", "*a *", "*a", "**", "****", "_ _", "*a\nb*", "https://x.com/_a_/*b*", "5 * 3 * 2", "```", "a ~ b ~ c"] {
            assert_eq!(looks(s).iter().map(|r| r.0).collect::<String>(), s);
            assert!(looks(s).iter().all(|r| r.1 == 0), "{s}: {:?}", looks(s));
        }
        assert!(!marked("Hello there, 3.5 > 2"));
        // Many marks without a partner stay quick.
        assert_eq!(looks(&"*a _b ~c ".repeat(20_000)).len(), 1);
    }

    #[test]
    fn lines_become_blocks() {
        assert_eq!(blocks("Hi\n- one\n* two\n12. three\n> q1\n> q2\n\nbye\nnow"), [
            Block::Text("Hi"), Block::Item("•".into(), "one"), Block::Item("•".into(), "two"), Block::Item("12.".into(), "three"),
            Block::Quote(vec!["q1", "q2"]), Block::Text("\nbye\nnow"),
        ]);
        assert_eq!(blocks("see\n```\nlet a = *b*;\n- c\n```\nok"), [Block::Text("see"), Block::Code("let a = *b*;\n- c"), Block::Text("ok")]);
        assert_eq!(blocks("-1\n2.5\n- "), [Block::Text("-1\n2.5\n- ")]);
    }

    #[test]
    fn previews_have_no_marks() {
        assert_eq!(plain("*Hi* _there_\n- `one`\n> two"), "Hi there\n• one\ntwo");
        assert!(matches!(plain("nothing here"), Cow::Borrowed(_)));
    }
}
