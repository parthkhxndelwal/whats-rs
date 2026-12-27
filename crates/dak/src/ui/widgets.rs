//! Small building blocks from the design system.
use super::theme::Palette;
use super::{Element, Message};
use iced::widget::{Space, button, container, image, row, scrollable, svg, text};
use iced::{Background, Border, Center, Color, Font, Length, Padding, Shadow, Vector, font, padding};
use std::sync::LazyLock;

pub const REGULAR: Font = Font::with_name("Roboto");
pub const MEDIUM: Font = Font { weight: font::Weight::Medium, ..Font::with_name("Roboto") };

pub const BOLD: Font = Font { weight: font::Weight::Bold, ..Font::with_name("Roboto") };
pub const BOLD_ITALIC: Font = Font { style: font::Style::Italic, ..BOLD };
pub const MONO: Font = Font::with_name("Consolas");
pub const ITALIC: Font = Font { style: font::Style::Italic, ..Font::with_name("Roboto") };

/// The platform color emoji font. Without it, shaping falls back to the
/// first system font covering each codepoint, often a monochrome outline
/// font on Linux instead of the color emoji font.
#[cfg(windows)]
pub const EMOJI_FONT_NAME: &str = "Segoe UI Emoji";
#[cfg(target_os = "macos")]
pub const EMOJI_FONT_NAME: &str = "Apple Color Emoji";
#[cfg(not(any(windows, target_os = "macos")))]
pub const EMOJI_FONT_NAME: &str = "Noto Color Emoji";
pub const EMOJI_FONT: Font = Font::with_name(EMOJI_FONT_NAME);

macro_rules! icons {
    ($($name:ident)*) => { $(
        #[allow(non_upper_case_globals)]
        pub static $name: LazyLock<svg::Handle> = LazyLock::new(|| svg::Handle::from_memory(include_bytes!(concat!("../../assets/icons/", stringify!($name), ".svg"))));
    )* };
}
#[allow(non_upper_case_globals)]
pub mod icon {
    use super::*;
    icons!(bold italic strike code numbers bullets quote pause eye folder add back edit shield key keyboard help at phone person next bellring alert archive arrow belloff bell block call_end check checkbox clear link timer uncheck recent face animal food sport travel object symbol flag video video_off chat clip clock closec copy delivered down download file forward group info lock logout maximize media mic mic_off minimize newchat once pin play plus reply restore search send sent smile star tail_in tail_out trash x);
}
pub type Icon = LazyLock<svg::Handle>;

/// The whats-rs mark, drawn from the vector master used for the README and icon set.
pub static BRAND: LazyLock<svg::Handle> = LazyLock::new(|| svg::Handle::from_memory(include_bytes!("../../assets/icon.svg")));

pub fn brand<'a>(size: f32) -> svg::Svg<'a> {
    svg((*BRAND).clone()).width(size).height(size)
}

pub fn draw<'a>(i: &'static Icon, size: f32, color: Color) -> svg::Svg<'a> {
    svg((**i).clone()).width(size).height(size).style(move |_, _| svg::Style { color: Some(color) })
}

fn label<'a>(s: impl text::IntoFragment<'a>, size: f32, line: f32, font: Font, color: Color) -> text::Text<'a, iced::Theme> {
    text(s).size(size).line_height(iced::Pixels(line)).font(font).color(color)
}
pub fn display<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 32.0, 40.0, REGULAR, c) }
pub fn title<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 22.0, 28.0, MEDIUM, c) }
pub fn heading<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 16.0, 22.0, MEDIUM, c) }
pub fn body<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 15.0, 20.0, REGULAR, c) }
pub fn preview<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 14.0, 20.0, REGULAR, c) }
pub fn strong<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 14.0, 20.0, MEDIUM, c) }
pub fn meta<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 12.0, 16.0, REGULAR, c) }
pub fn tiny<'a>(s: impl text::IntoFragment<'a>, c: Color) -> text::Text<'a, iced::Theme> { label(s, 10.0, 11.0, REGULAR, c) }

pub fn fill(c: Color, radius: f32) -> container::Style {
    container::Style { background: Some(Background::Color(c)), border: Border { radius: radius.into(), ..Border::default() }, ..container::Style::default() }
}
pub fn boxed<'a>(content: impl Into<Element<'a>>, c: Color, radius: f32) -> container::Container<'a, Message> {
    container(content).style(move |_| fill(c, radius))
}

pub fn menu_box(p: &'static Palette) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        border: Border { color: p.line, width: 1.0, radius: 16.0.into() },
        shadow: Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.5 } else { 0.18 }), offset: Vector::new(0.0, 6.0), blur_radius: 20.0 },
        ..fill(p.surface_rail, 16.0)
    }
}

/// A button filled with `idle`, or `over` while hovered.
pub fn flat(idle: Option<Color>, over: Color, ink: Color, radius: f32) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => Some(over.into()),
            _ => idle.map(Background::Color),
        },
        text_color: ink,
        border: Border { radius: radius.into(), ..Border::default() },
        ..button::Style::default()
    }
}

pub fn round<'a>(i: &'static Icon, m: Message, idle: Option<Color>, over: Color, ink: Color) -> button::Button<'a, Message> {
    button(container(draw(i, 20.0, ink)).center(40)).padding(0).on_press(m).style(flat(idle, over, ink, 20.0))
}
pub fn tool<'a>(p: &'static Palette, i: &'static Icon, m: Message) -> button::Button<'a, Message> {
    round(i, m, None, p.surface_raised, p.ink)
}

pub fn primary<'a>(p: &'static Palette, s: &'a str, m: Option<Message>) -> button::Button<'a, Message> {
    let ink = if m.is_some() { p.on_accent } else { p.ink_muted };
    let idle = if m.is_some() { p.accent } else { p.surface_raised };
    button(strong(s, ink)).padding([10, 24]).on_press_maybe(m).style(flat(Some(idle), idle, ink, 20.0))
}
pub fn outline<'a>(p: &'static Palette, s: &'a str, ink: Color, m: Message) -> button::Button<'a, Message> {
    let edge = if ink == p.danger { p.danger } else { p.line_strong };
    button(strong(s, ink)).padding([10, 24]).on_press(m).style(move |t, st| button::Style { border: Border { color: edge, width: 1.0, radius: 20.0.into() }, ..flat(None, p.surface_raised, ink, 20.0)(t, st) })
}
pub fn item<'a>(p: &'static Palette, i: &'static Icon, s: &'a str, m: Message) -> Element<'a> {
    button(row![draw(i, 20.0, p.ink), preview(s, p.ink)].spacing(12).align_y(Center)).width(Length::Fill).padding(8).on_press(m).style(flat(None, p.surface_raised, p.ink, 12.0)).into()
}

pub fn person(p: &'static Palette, id: &str) -> (Color, Color) {
    // Numbers in one group are often alike, so every digit has to count.
    let hash = id.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    p.person[(hash >> 13) as usize % p.person.len()]
}
pub fn avatar<'a>(p: &'static Palette, id: &str, who: &str, size: f32, photo: Option<&image::Handle>) -> Element<'a> {
    if let Some(photo) = photo {
        // The decoded thumbnail is already square; the radius clips it to the
        // same circle as the initials badge.
        return container(
            image(photo.clone())
                .width(size)
                .height(size)
                .content_fit(iced::ContentFit::Cover)
                .border_radius(size / 2.0),
        )
        .width(size)
        .height(size)
        .clip(true)
        .into();
    }
    let (ink, ground) = person(p, id);
    if id.ends_with("@g.us") {
        return boxed(draw(&icon::group, size * 0.5, ink), ground, size / 2.0).center(size).into();
    }
    let initial = who.chars().find(|c| c.is_alphanumeric()).map_or_else(|| "?".into(), |c| c.to_uppercase().to_string());
    boxed(label(initial, size * 0.38, size * 0.5, MEDIUM, ink), ground, size / 2.0).center(size).into()
}
pub fn badge<'a>(p: &'static Palette, n: i64) -> Element<'a> {
    let s = if n < 0 { " ".into() } else if n > 99 { "99+".into() } else { n.to_string() };
    boxed(label(s, 12.0, 16.0, MEDIUM, p.on_accent), p.accent, 10.0).padding([2, 6]).center_x(Length::Shrink).into()
}

pub fn scroll(p: &'static Palette) -> impl Fn(&iced::Theme, scrollable::Status) -> scrollable::Style {
    move |t, s| {
        let rail = scrollable::Rail { background: None, border: Border::default(), scroller: scrollable::Scroller { background: p.scrollbar.into(), border: Border { radius: 3.0.into(), ..Border::default() } } };
        scrollable::Style { container: container::Style::default(), vertical_rail: rail, horizontal_rail: rail, gap: None, ..scrollable::default(t, s) }
    }
}
pub fn thin() -> scrollable::Direction {
    scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6).margin(2))
}

pub fn ticks<'a>(p: &'static Palette, status: u8, ink: Color) -> Element<'a> {
    match status {
        1 => draw(&icon::clock, 14.0, ink).into(),
        2 => draw(&icon::sent, 16.0, ink).into(),
        3 => draw(&icon::delivered, 16.0, ink).into(),
        4 => draw(&icon::delivered, 16.0, p.read).into(),
        _ => row![draw(&icon::alert, 14.0, p.danger), meta("Not sent", p.danger)].spacing(4).align_y(Center).into(),
    }
}

pub fn gap<'a>(w: f32, h: f32) -> Element<'a> { Space::new().width(w).height(h).into() }
pub fn pad(top: f32, right: f32, bottom: f32, left: f32) -> Padding { padding::top(top).right(right).bottom(bottom).left(left) }
