//! Two widgets iced has no equivalent for: a message that keeps its time and
//! buttons in place, and a line of text that ends in "…" when it is too long.
use super::widgets::icon;
use super::{Element, Message};
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer};
use iced::{Border, Color, Event, Font, Length, Padding, Pixels, Point, Rectangle, Renderer, Size, Theme, border};
use std::borrow::Cow;

type Paragraph = <Renderer as text::Renderer>::Paragraph;

/// How a piece of a message shares its last line with the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    /// The time goes on a line of its own below.
    Block,
    /// Like `Block`, and as wide as the bubble, close to its edges.
    Wide,
    /// Like `Block`, close to the bubble's edges.
    Media,
    /// A `text` widget: the time follows its last line when there is room.
    Text,
    /// Like `Text`, for a `words` widget.
    Words,
    /// Like `Media`, with the time on top of it.
    Over,
    /// The time follows when there is room beside it.
    Flow,
}

const PAD_X: f32 = 9.0;
const PAD_TOP: f32 = 6.0;
const PAD_BOTTOM: f32 = 8.0;
/// Around quotes and pictures.
const EDGE: f32 = 3.0;
const GAP: f32 = 4.0;
/// Between the last word and the time.
const FOOT_GAP: f32 = 5.0;
/// The time hangs slightly below the line it follows.
const FOOT_DROP: f32 = 6.0;
const TAIL: f32 = 8.0;
const REACT: f32 = 28.0;
/// Room kept beside a bubble for the reaction button.
pub const LANE: f32 = REACT + 12.0;
/// How far the reactions reach up over the bubble they hang from.
const HANG: f32 = 4.0;
/// How long a message is in view before its picture is fetched.
const DWELL: std::time::Duration = std::time::Duration::from_millis(150);

const FLIGHT: f32 = 0.32;
type Geometry = std::sync::Arc<std::sync::Mutex<Frames>>;

#[derive(Default)]
struct Frames {
    bar: Option<Rectangle>,
    editor: Option<Rectangle>,
    source: Option<Rectangle>,
    source_editor: Option<Rectangle>,
    destination: Option<FlightFrame>,
}

struct FlightFrame {
    rect: Rectangle,
    progress: f32,
    radius: border::Radius,
    letters: Paragraph,
    text_offset: iced::Vector,
    ink: Color,
}

#[derive(Default)]
pub struct Motion {
    frames: Geometry,
    active: std::collections::HashMap<String, (std::time::Instant, bool, bool)>,
}

impl Motion {
    pub fn capture(&self) {
        let mut f = self.frames.lock().unwrap();
        f.source = f.bar;
        f.source_editor = f.editor;
    }
    pub fn arrive(&mut self, id: String, outgoing: bool, dots: bool) {
        self.active.retain(|_, (at, sent, _)| at.elapsed().as_secs_f32() < FLIGHT && !(*sent && outgoing));
        if self.active.len() >= 24 { self.active.clear(); }
        self.active.insert(id, (std::time::Instant::now(), outgoing, dots));
    }
    pub fn measure<'a>(&self) -> Element<'a> {
        Element::new(MotionLayer::Measure(self.frames.clone(), false))
    }
    pub fn measure_editor<'a>(&self) -> Element<'a> {
        Element::new(MotionLayer::Measure(self.frames.clone(), true))
    }
    pub fn overlay<'a>(&self, fill: Color, blank_editor: Option<Color>) -> Element<'a> {
        Element::new(MotionLayer::Flight(self.frames.clone(), fill, blank_editor))
    }
}

enum MotionLayer {
    Measure(Geometry, bool),
    Flight(Geometry, Color, Option<Color>),
    Dots(Color, Color),
}

pub fn dots<'a>(fill: Color, ink: Color) -> Element<'a> {
    Element::new(MotionLayer::Dots(fill, ink))
}

fn interpolate(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

fn morph(a: Rectangle, b: Rectangle, t: f32) -> Rectangle {
    Rectangle {
        x: interpolate(a.x,b.x,t), y: interpolate(a.y,b.y,t),
        width: interpolate(a.width,b.width,t), height: interpolate(a.height,b.height,t),
    }
}

fn pill(renderer: &mut Renderer, bounds: Rectangle, radius: f32, color: Color) {
    renderer.fill_quad(renderer::Quad { bounds, border: Border { radius: radius.into(), ..Border::default() }, ..renderer::Quad::default() }, color);
}

fn pulse(renderer: &mut Renderer, rect: Rectangle, color: Color) {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let time = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    for i in 0..3 {
        let phase = ((time - i as f32 * 0.13).rem_euclid(1.2) / 0.5).min(1.0);
        let lift = (phase * std::f32::consts::PI).sin();
        let r = 3.0 + lift * 0.55;
        let x = rect.center_x() + (i as f32 - 1.0) * 11.0 - r;
        let y = rect.center_y() + 1.0 - lift * 4.0 - r;
        pill(renderer, Rectangle {x,y,width:r*2.0,height:r*2.0}, r, color.scale_alpha(0.55 + 0.45 * lift));
    }
}

impl Widget<Message, Theme, Renderer> for MotionLayer {
    fn size(&self) -> Size<Length> {
        if matches!(self, Self::Dots(..)) { Size::new(58.0.into(), 34.0.into()) }
        else { Size::new(Length::Fill, Length::Fill) }
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.size().width, self.size().height, Size::ZERO))
    }
    fn update(&mut self, _: &mut Tree, event: &Event, layout: Layout<'_>, _: mouse::Cursor, _: &Renderer, _: &mut dyn Clipboard, shell: &mut Shell<'_,Message>, viewport: &Rectangle) {
        if let (Self::Dots(..), Event::Window(iced::window::Event::RedrawRequested(now))) = (self,event)
            && layout.bounds().intersects(viewport) {
            shell.request_redraw_at(*now + std::time::Duration::from_millis(33));
        }
    }
    fn draw(&self, _: &Tree, renderer: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        let bounds = layout.bounds();
        match self {
            Self::Measure(frames, editor) => {
                let mut frame = frames.lock().unwrap();
                if *editor { frame.editor = Some(bounds); } else { frame.bar = Some(bounds); }
            }
            Self::Dots(fill, ink) => {
                pill(renderer, bounds, 17.0, *fill);
                pulse(renderer, bounds, *ink);
            }
            Self::Flight(frames, fill, blank_editor) => {
                let mut f = frames.lock().unwrap();
                let (Some(bar), Some(FlightFrame { rect: mut dest, progress, radius, letters, text_offset, ink })) =
                    (f.bar, f.destination.take()) else { return };
                dest.y += bar.y - 4.0;
                dest.x += bounds.x;
                // Start the fill below the composer edge. Its own clip keeps the
                // composer in front, while the text has a separate layer above it.
                let source = Rectangle { y: bar.y, ..f.source.unwrap_or(bar) };
                let k = bezier(0.22, 0.65, 0.28, 1.0, progress);
                let shape = morph(source, dest, k);
                if let Some(clip) = bounds.intersection(viewport) {
                    let history = Rectangle { height: (bar.y - 4.0 - clip.y).clamp(0.0, clip.height), ..clip };
                    if let Some(visible) = shape.intersection(&history) {
                        let radius = border::Radius {
                            top_left: interpolate(24.0, radius.top_left, k),
                            top_right: interpolate(24.0, radius.top_right, k),
                            bottom_left: interpolate(24.0, radius.bottom_left, k),
                            bottom_right: interpolate(24.0, radius.bottom_right, k),
                        };
                        renderer.with_layer(visible, |r| r.fill_quad(renderer::Quad {
                            bounds: shape, border: Border { radius, ..Border::default() }, ..renderer::Quad::default()
                        }, *fill));
                    }
                    let target = dest.position() + text_offset;
                    let editor = f.source_editor.or(f.editor).unwrap_or(bar);
                    let start = Point::new(editor.x + 10.0, editor.y + 8.0);
                    let at = Point::new(interpolate(start.x, target.x, k), interpolate(start.y, target.y, k));
                    let text_bounds = Rectangle::new(at, Size::new(
                        interpolate((editor.width - 12.0).max(1.0), letters.min_width() + 1.0, k),
                        interpolate((editor.height - 8.0).max(20.0), letters.min_height() + 1.0, k),
                    ));
                    if let (Some(color), Some(now)) = (*blank_editor, f.editor) {
                        let placeholder = Rectangle { x: now.x + 8.0, y: now.y + 6.0, width: now.width.min(130.0), height: 22.0 };
                        if text_bounds.intersects(&placeholder) {
                            renderer.with_layer(clip, |r| pill(r, placeholder, 0.0, color));
                        }
                    }
                    if let Some(visible) = text_bounds.intersection(&clip) {
                        renderer.with_layer(visible, |r| r.fill_paragraph(&letters, at, ink, visible));
                    }
                }
            }
        }
    }
}

/// One message: a bubble that always contains its pieces and its time, the
/// reaction button beside it (shown over the whole row) and the menu button in
/// its corner (shown over the bubble).
pub struct Bubble<'a> {
    arrival: Option<(std::time::Instant, bool, Option<Geometry>, Color)>,
    kinds: Vec<Piece>,
    /// The pieces, the time, the two buttons, then what `forward` and `hang` add.
    children: Vec<Element<'a>>,
    out: bool,
    max: f32,
    fill: Color,
    radius: border::Radius,
    /// Sent by a right-click; `None` also hides both buttons.
    menu: Option<Message>,
    /// Sent by a double-click beside the bubble.
    reply: Option<Message>,
    /// Keeps the buttons visible, while this message's menu is open.
    held: bool,
    /// The first of a run points at its sender.
    tail: bool,
    /// Lets a search jump here, and shows which message it found.
    id: String,
    lit: Option<Color>,
    forward: bool,
    hang: bool,
    /// Sent once this has been in view for a moment.
    want: Option<Message>,
    inline: Option<(Message, Message)>,
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Over {
    row: bool,
    bubble: bool,
}

#[derive(Default)]
struct State {
    over: Over,
    click: Option<mouse::Click>,
    seen: Option<std::time::Instant>,
    asked: bool,
    visible_animation: bool,
}

impl<'a> Bubble<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(pieces: Vec<(Piece, Element<'a>)>, foot: Element<'a>, react: Element<'a>, more: Element<'a>, out: bool, max: f32, fill: Color, radius: border::Radius, menu: Option<Message>, reply: Option<Message>, held: bool) -> Self {
        let (kinds, mut children): (Vec<_>, Vec<_>) = pieces.into_iter().unzip();
        children.extend([foot, react, more]);
        Self { arrival: None, kinds, children, out, max, fill, radius, menu, reply, held, tail: false, id: String::new(), lit: None, forward: false, hang: false, want: None, inline: None }
    }

    pub fn animate(mut self, motion: &Motion, ink: Color) -> Self {
        if let Some(&(at, sent, dots)) = motion.active.get(&self.id)
            && (at.elapsed().as_secs_f32() < FLIGHT || cfg!(test) && STILL.get().is_some()) {
            self.arrival = Some((at, dots, sent.then(|| motion.frames.clone()), ink));
        }
        self
    }

    pub fn tail(mut self, on: bool) -> Self {
        self.tail = on;
        self
    }

    pub fn want(mut self, want: Option<Message>) -> Self {
        self.want = want;
        self
    }

    pub fn inline(mut self, show: Message, hide: Message) -> Self {
        self.inline = Some((show, hide));
        self
    }

    /// A button beside the bubble that is always shown.
    pub fn forward(mut self, button: Option<Element<'a>>) -> Self {
        assert!(!self.hang);
        self.forward = button.is_some();
        self.children.extend(button);
        self
    }

    /// Reactions, hanging from the bubble's lower edge. Comes after `forward`.
    pub fn hang(mut self, chip: Option<Element<'a>>) -> Self {
        self.hang = chip.is_some();
        self.children.extend(chip);
        self
    }

    pub fn named(mut self, id: &str, lit: Option<Color>) -> Self {
        self.id = id.to_owned();
        self.lit = lit;
        self
    }

    /// The bubble itself is the last node.
    fn body(&self, layout: Layout<'_>) -> Rectangle {
        layout.children().last().map_or(layout.bounds(), |l| l.bounds())
    }

    fn over(&self, layout: Layout<'_>, cursor: mouse::Cursor) -> Over {
        let on = self.menu.is_some();
        Over { row: on && cursor.is_over(layout.bounds()), bubble: on && cursor.is_over(self.body(layout)) }
    }
}

/// Width of a paragraph's last line, or `None` when it is read right to left
/// and so ends where the time would be.
fn last_line(paragraph: &Paragraph) -> Option<f32> {
    paragraph.buffer().layout_runs().last().map_or(Some(0.0), |run| (!run.rtl).then_some(run.line_w))
}

impl Widget<Message, Theme, Renderer> for Bubble<'_> {
    fn size(&self) -> Size<Length> { Size::new(Length::Fill, Length::Shrink) }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<State>() }
    fn state(&self) -> tree::State { tree::State::new(State::default()) }
    fn children(&self) -> Vec<Tree> { self.children.iter().map(Tree::new).collect() }
    fn diff(&self, tree: &mut Tree) { tree.diff_children(&self.children) }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let full = limits.max().width;
        let aside = if self.forward { REACT + 6.0 } else { 0.0 };
        let most = (self.max.min(full - LANE - aside) - PAD_X * 2.0).max(40.0);
        let loose = layout::Limits::new(Size::ZERO, Size::new(most, f32::INFINITY));
        // How far quotes and pictures reach out beyond the text, on both sides.
        let wider = (PAD_X - EDGE) * 2.0;
        let edgy = |kinds: &[Piece], i: usize| matches!(kinds.get(i), Some(Piece::Wide | Piece::Media | Piece::Over));
        let count = self.kinds.len();
        // Those that fill the bubble are first asked how wide they need to be.
        let snug = layout::Limits::with_compression(Size::ZERO, Size::new(most + wider, f32::INFINITY), Size::new(true, false));
        let mut nodes: Vec<layout::Node> = self.children.iter_mut().zip(&mut tree.children).enumerate().map(|(i, (c, t))| c.as_widget_mut().layout(t, renderer, if self.kinds.get(i) == Some(&Piece::Wide) { &snug } else { &loose })).collect();
        let foot = nodes[count].size();

        // Where the last piece ends decides whether the time fits beside it.
        let end = match self.kinds.last() {
            Some(Piece::Text) => last_line(tree.children[count - 1].state.downcast_ref::<iced::advanced::widget::text::State<Paragraph>>().raw()),
            Some(Piece::Words) => last_line(&tree.children[count - 1].state.downcast_ref::<Worded>().paragraph),
            Some(Piece::Flow) => Some(nodes[count - 1].size().width),
            _ => None,
        };
        let beside = end.map(|w| (w + FOOT_GAP + foot.width).ceil()).filter(|w| *w <= most);
        let width = nodes[..=count].iter().enumerate().map(|(i, n)| n.size().width - if edgy(&self.kinds, i) { wider } else { 0.0 }).fold(beside.unwrap_or(0.0), f32::max).min(most).ceil();
        for i in 0..count {
            if self.kinds[i] == Piece::Wide {
                let exact = layout::Limits::new(Size::new(width + wider, 0.0), Size::new(width + wider, f32::INFINITY));
                nodes[i] = self.children[i].as_widget_mut().layout(&mut tree.children[i], renderer, &exact);
            }
        }

        let mut y = if edgy(&self.kinds, 0) { EDGE } else { PAD_TOP };
        let mut places = Vec::with_capacity(count + 1);
        for (i, n) in nodes[..count].iter().enumerate() {
            if i > 0 { y += GAP }
            places.push(Point::new(if edgy(&self.kinds, i) { EDGE } else { PAD_X }, y));
            y += n.size().height;
        }
        let over = self.kinds.last() == Some(&Piece::Over);
        let body = if over {
            places.push(Point::new(PAD_X + width - foot.width, y - foot.height - 5.0));
            Size::new(width + PAD_X * 2.0, y + EDGE)
        } else {
            y += if beside.is_some() { FOOT_DROP } else { foot.height + if count > 0 { 2.0 } else { 0.0 } };
            places.push(Point::new(PAD_X + width - foot.width, y - foot.height));
            Size::new(width + PAD_X * 2.0, y + PAD_BOTTOM - if beside.is_some() { FOOT_DROP } else { 0.0 })
        };
        let x = if self.out { full - body.width } else { 0.0 };

        let more = nodes[count + 2].size().width;
        let middle = ((body.height - REACT) / 2.0).max(0.0);
        places.push(Point::new(if self.out { -REACT - 6.0 - aside } else { body.width + 6.0 + aside }, middle));
        places.push(Point::new(body.width - more - 3.0, 3.0));
        if self.forward {
            places.push(Point::new(if self.out { -REACT - 6.0 } else { body.width + 6.0 }, middle));
        }
        let mut below = 0.0;
        if self.hang {
            let chip = nodes[nodes.len() - 1].size();
            places.push(Point::new(if self.out { (body.width - chip.width - 6.0).max(0.0) } else { 6.0 }, body.height - HANG));
            below = chip.height - HANG + 4.0;
        }
        let mut placed: Vec<_> = nodes.into_iter().zip(places).map(|(n, at)| n.move_to(Point::new(x + at.x, at.y))).collect();
        placed.push(layout::Node::new(body).move_to(Point::new(x, 0.0)));
        layout::Node::with_children(Size::new(full, body.height + below), placed)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        operation.container(Some(&self.id.clone().into()), layout.bounds());
        operation.traverse(&mut |operation| {
            let pieces = self.kinds.len() + 1;
            for ((c, t), l) in self.children.iter_mut().zip(&mut tree.children).zip(layout.children()).take(pieces) {
                c.as_widget_mut().operate(t, l, renderer, operation);
            }
        });
    }

    fn update(&mut self, tree: &mut Tree, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &Renderer, clipboard: &mut dyn Clipboard, shell: &mut Shell<'_, Message>, viewport: &Rectangle) {
        let now = self.over(layout, cursor);
        let was = &mut tree.state.downcast_mut::<State>().over;
        let near = *was != Over::default() || now != Over::default() || self.held;
        if *was != now {
            *was = now;
            shell.request_redraw();
        }
        if let Event::Window(iced::window::Event::RedrawRequested(at)) = event {
            if self.arrival.as_ref().is_some_and(|(start,..)| at.saturating_duration_since(*start).as_secs_f32() < FLIGHT)
                && layout.bounds().intersects(viewport) { shell.request_redraw(); }
            let state = tree.state.downcast_mut::<State>();
            let visible = self.inline.is_some() && self.body(layout).intersects(viewport);
            if visible != state.visible_animation {
                state.visible_animation = visible;
                if let Some((show, hide)) = &self.inline {
                    shell.publish(if visible { show.clone() } else { hide.clone() });
                }
            }
            match &self.want {
                Some(want) if layout.bounds().intersects(viewport) => {
                    let due = *state.seen.get_or_insert(*at) + DWELL;
                    if state.asked {
                    } else if *at >= due {
                        state.asked = true;
                        shell.publish(want.clone());
                    } else {
                        shell.request_redraw_at(due);
                    }
                }
                _ => (state.seen, state.asked) = (None, false),
            }
        }
        let pieces = self.kinds.len() + 1;
        let layouts: Vec<_> = layout.children().collect();
        for i in pieces + 2..self.children.len() {
            self.children[i].as_widget_mut().update(&mut tree.children[i], event, layouts[i], cursor, renderer, clipboard, shell, viewport);
        }
        if near {
            // The corner button lies over the pieces, so it goes first.
            for (i, shown) in [(pieces + 1, now.bubble || self.held), (pieces, now.row || self.held)] {
                let cursor = if shown { cursor } else { mouse::Cursor::Unavailable };
                self.children[i].as_widget_mut().update(&mut tree.children[i], event, layouts[i], cursor, renderer, clipboard, shell, viewport);
            }
            if shell.is_event_captured() {
                return;
            }
        }
        for i in 0..pieces {
            self.children[i].as_widget_mut().update(&mut tree.children[i], event, layouts[i], cursor, renderer, clipboard, shell, viewport);
        }
        if let (Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)), true, Some(menu)) = (event, now.bubble, &self.menu) {
            shell.publish(menu.clone());
            shell.capture_event();
        }
        if let (Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)), Some(reply), Some(at)) = (event, &self.reply, cursor.position()) {
            let last = &mut tree.state.downcast_mut::<State>().click;
            if now.row && !now.bubble && !shell.is_event_captured() {
                let click = mouse::Click::new(at, mouse::Button::Left, *last);
                *last = Some(click);
                if click.kind() == mouse::click::Kind::Double {
                    shell.publish(reply.clone());
                    shell.capture_event();
                }
            } else {
                *last = None;
            }
        }
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        self.children.iter().zip(&tree.children).zip(layout.children()).map(|((c, t), l)| c.as_widget().mouse_interaction(t, l, cursor, viewport, renderer)).max().unwrap_or_default()
    }

    fn draw(&self, tree: &Tree, renderer: &mut Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        if !layout.bounds().intersects(viewport) {
            return;
        }
        let body = self.body(layout);
        if let Some((at, dots, frames, ink)) = &self.arrival {
            let t = if cfg!(test) { STILL.get() } else { None }.unwrap_or(at.elapsed().as_secs_f32() / FLIGHT).min(1.0);
            if t < 1.0 {
                if let Some(frames) = frames {
                    let dest = Rectangle { x: body.x - viewport.x, y: body.y - viewport.y - viewport.height, ..body };
                    if let Some(i) = self.kinds.iter().position(|piece| *piece == Piece::Words)
                        && let Some(words) = layout.children().nth(i) {
                        let paragraph = tree.children[i].state.downcast_ref::<Worded>().paragraph.clone();
                        frames.lock().unwrap().destination = Some(FlightFrame {
                            rect: dest, progress: t, radius: self.radius,
                            letters: paragraph, text_offset: words.position() - body.position(), ink: *ink,
                        });
                        return;
                    }
                } else {
                    let k = bezier(0.18,0.75,0.25,1.0,t);
                    let start = Rectangle {x:body.x,y:viewport.y+viewport.height-46.0,width:58.0,height:34.0};
                    let shape = if *dots { morph(start,body,k) } else {
                        Rectangle {y:interpolate(viewport.y+viewport.height+4.0,body.y,k), ..body}
                    };
                    let reveal = if *dots { ((t-0.27)/0.48).clamp(0.0,1.0) } else { (t/0.42).min(1.0) };
                    if let Some(clip) = shape.intersection(viewport) {
                        renderer.with_layer(clip, |r| {
                            pill(r,shape,interpolate(if *dots {17.0} else {10.0},9.0,k),self.fill);
                            if *dots && t < 0.4 { pulse(r,shape,ink.scale_alpha(1.0-t/0.4)); }
                            let by = iced::Vector::new(0.0,(shape.y-body.y).round());
                            r.with_translation(by, |r| iced_tiny_skia::fade::with(reveal, || {
                                for ((child, child_tree), place) in self.children.iter().zip(&tree.children).zip(layout.children()).take(self.kinds.len()+1) {
                                    child.as_widget().draw(child_tree,r,theme,style,place,mouse::Cursor::Unavailable,viewport);
                                }
                            }));
                        });
                    }
                    return;
                }
            }
        }
        if let Some(lit) = self.lit {
            renderer.fill_quad(renderer::Quad { bounds: layout.bounds().expand(Padding::from([2.0, 14.0])), ..renderer::Quad::default() }, lit);
        }
        if self.tail {
            use iced::advanced::svg::{Renderer as _, Svg};
            let icon = if self.out { &icon::tail_out } else { &icon::tail_in };
            let bounds = Rectangle { x: if self.out { body.x + body.width } else { body.x - TAIL }, width: TAIL, height: TAIL * 1.5, ..body };
            renderer.draw_svg(Svg::new((**icon).clone()).color(self.fill), bounds, *viewport);
        }
        renderer.fill_quad(renderer::Quad { bounds: body, border: Border { radius: self.radius, ..Border::default() }, ..renderer::Quad::default() }, self.fill);
        let layouts: Vec<_> = layout.children().collect();
        let one = |renderer: &mut Renderer, i: usize| self.children[i].as_widget().draw(&tree.children[i], renderer, theme, style, layouts[i], cursor, viewport);
        let pieces = self.kinds.len() + 1;
        // Pictures cover the fills of their own layer, so what lies on one needs another.
        let covered = matches!(self.kinds.last(), Some(Piece::Over | Piece::Media));
        let above = |renderer: &mut Renderer, i: usize| if let (true, Some(area)) = (covered, layouts[i].bounds().expand(1.0).intersection(viewport)) {
            renderer.with_layer(area, |renderer| one(renderer, i));
        } else {
            one(renderer, i);
        };
        for i in 0..pieces - 1 {
            one(renderer, i);
        }
        above(renderer, pieces - 1);
        for i in pieces + 2..self.children.len() {
            above(renderer, i);
        }
        let over = self.over(layout, cursor);
        if over.row || self.held {
            one(renderer, pieces);
        }
        if over.bubble || self.held {
            // A layer of its own: within one layer, text is drawn over fills.
            if let Some(area) = layouts[pieces + 1].bounds().intersection(viewport) {
                renderer.with_layer(area, |renderer| one(renderer, pieces + 1));
            }
        }
    }
}

/// A popup that opens and closes as WhatsApp's do: it grows from one point,
/// slides down a little and fades in, then only fades out.
/// It starts over when `key` changes.
pub struct Reveal<'a> {
    child: Element<'a>,
    key: u64,
    /// The point it grows from, as a part of its width and height.
    from: (f32, f32),
    leaving: bool,
}

#[derive(Default)]
struct Reveals {
    key: Option<(u64, bool)>,
    since: Option<std::time::Instant>,
    /// How far along it is, in seconds. `None` before the first frame.
    at: Option<f32>,
}

const OPEN: f32 = 0.3;
const SHUT: f32 = 0.15;

/// Where the reaction bar grows from: the middle of its bottom edge.
pub const POP: (f32, f32) = (0.5, 1.0);

/// WhatsApp's curve for its menus.
fn ease(t: f32) -> f32 { bezier(0.17, 0.17, 0.0, 1.0, t) }

/// CSS's `cubic-bezier`.
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let at = |a: f32, b: f32, u: f32| 3.0 * (1.0 - u) * (1.0 - u) * u * a + 3.0 * (1.0 - u) * u * u * b + u * u * u;
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..16 {
        let mid = f32::midpoint(low, high);
        if at(x1, x2, mid) < t { low = mid } else { high = mid }
    }
    if t >= 1.0 { 1.0 } else { at(y1, y2, low) }
}

/// The same for the reaction bar, which grows out of nothing.
fn popping(at: f32) -> (f32, f32, f32) {
    let curve = |t: f32| bezier(0.1, 0.82, 0.25, 1.0, t.clamp(0.0, 1.0));
    (curve(at / 0.1), curve(at / OPEN), 0.0)
}

/// Opacity, size and how far up it still is, `at` seconds after it opened.
fn opening(at: f32) -> (f32, f32, f32) {
    let t = (at / OPEN).clamp(0.0, 1.0);
    let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
    // Each half of the movement follows the curve by itself, as in CSS.
    if t < 0.5 {
        let k = ease(t * 2.0);
        (ease(t), mix(0.95, 1.01, k), mix(-8.0, 0.0, k))
    } else {
        (ease(t), mix(1.01, 1.0, ease(t * 2.0 - 1.0)), 0.0)
    }
}

pub fn reveal<'a>(child: impl Into<Element<'a>>, key: u64, from: (f32, f32), leaving: bool) -> Element<'a> { Element::new(Reveal { child: child.into(), key, from, leaving }) }

impl Widget<Message, Theme, Renderer> for Reveal<'_> {
    fn size(&self) -> Size<Length> { self.child.as_widget().size() }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<Reveals>() }
    fn state(&self) -> tree::State { tree::State::new(Reveals { key: Some((self.key, self.leaving)), ..Reveals::default() }) }
    fn children(&self) -> Vec<Tree> { vec![Tree::new(&self.child)] }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<Reveals>();
        let key = Some((self.key, self.leaving));
        if state.key != key {
            *state = Reveals { key, ..Reveals::default() };
        }
        tree.diff_children(std::slice::from_ref(&self.child));
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.child.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.child.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }
    fn update(&mut self, tree: &mut Tree, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &Renderer, clipboard: &mut dyn Clipboard, shell: &mut Shell<'_, Message>, viewport: &Rectangle) {
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            let state = tree.state.downcast_mut::<Reveals>();
            let at = now.saturating_duration_since(*state.since.get_or_insert(*now)).as_secs_f32();
            state.at = Some(at);
            if at < if self.leaving { SHUT } else { OPEN } {
                shell.request_redraw();
            } else if self.leaving {
                shell.publish(Message::Closed);
            }
        }
        if !self.leaving {
            self.child.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        }
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        if self.leaving { return mouse::Interaction::None }
        self.child.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }
    fn draw(&self, tree: &Tree, renderer: &mut Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        let at = tree.state.downcast_ref::<Reveals>().at.unwrap_or(0.0);
        // Pictures of the window are taken after a single frame.
        let at = if cfg!(test) { OPEN } else { at };
        let draw = |renderer: &mut Renderer| self.child.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        if self.leaving {
            return iced_tiny_skia::fade::with(1.0 - ease(at / SHUT), || draw(renderer));
        }
        if at >= OPEN {
            return draw(renderer);
        }
        let (seen, size, up) = if self.from == POP { popping(at) } else { opening(at) };
        if size < 0.02 {
            return;
        }
        let b = layout.bounds();
        let (x, y) = (b.x + b.width * self.from.0, b.y + b.height * self.from.1);
        let grow = iced::Transformation::translate(x, y + up) * iced::Transformation::scale(size) * iced::Transformation::translate(-x, -y);
        iced_tiny_skia::fade::with(seen, || renderer.with_transformation(grow, draw));
    }
}

/// How one panel takes another's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// The new one pushes the old one out to the left.
    Next,
    /// The other way round.
    Back,
    /// The new one comes from the left over the old one.
    Cover,
    /// The old one leaves to the left, off the new one.
    Uncover,
}

impl Turn {
    /// Where the old and the new panel are, in widths, `k` of the way there.
    fn places(self, k: f32) -> (f32, f32) {
        match self {
            Self::Next => (-k, 1.0 - k),
            Self::Back => (k, k - 1.0),
            Self::Cover => (0.0, k - 1.0),
            Self::Uncover => (-k, 0.0),
        }
    }
}

/// WhatsApp's curve for panels and photos.
fn glide(t: f32) -> f32 { bezier(0.1, 0.82, 0.25, 1.0, t.clamp(0.0, 1.0)) }

thread_local! {
    /// Tests draw everything as it ends up, unless they stop the clock here.
    pub static STILL: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}
fn clock(at: Option<f32>, end: f32) -> f32 { if cfg!(test) { STILL.get().unwrap_or(end) } else { at.unwrap_or(0.0) } }

/// Shows a panel, while the one before it slides away. Each keeps its state,
/// such as how far it is scrolled, for as long as it is shown.
pub struct Slide<'a> {
    /// The old one, if it is still leaving, then the current one.
    panels: Vec<Element<'a>>,
    keys: Vec<u64>,
    turn: Option<Turn>,
    n: u64,
}

#[derive(Default)]
struct Slides {
    keys: Vec<u64>,
    n: u64,
    since: Option<std::time::Instant>,
    at: Option<f32>,
}

pub fn slide<'a>(gone: Option<(u64, Element<'a>, Turn)>, key: u64, panel: Element<'a>, n: u64) -> Element<'a> {
    let (mut panels, mut keys, mut turn) = (vec![], vec![], None);
    if let Some((k, e, t)) = gone {
        panels.push(e);
        keys.push(k);
        turn = Some(t);
    }
    panels.push(panel);
    keys.push(key);
    Element::new(Slide { panels, keys, turn, n })
}

impl Slide<'_> {
    fn now(&self) -> usize { self.panels.len() - 1 }
}

impl Widget<Message, Theme, Renderer> for Slide<'_> {
    fn size(&self) -> Size<Length> { self.panels[self.now()].as_widget().size() }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<Slides>() }
    fn state(&self) -> tree::State { tree::State::new(Slides { keys: self.keys.clone(), n: self.n, ..Slides::default() }) }
    fn children(&self) -> Vec<Tree> { self.panels.iter().map(Tree::new).collect() }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<Slides>();
        if state.n != self.n {
            state.n = self.n;
            state.since = None;
            state.at = None;
        }
        let mut old: Vec<_> = std::mem::replace(&mut state.keys, self.keys.clone()).into_iter().zip(std::mem::take(&mut tree.children)).collect();
        tree.children = self.keys.iter().zip(&self.panels).map(|(key, panel)| match old.iter().position(|o| o.0 == *key) {
            Some(i) => {
                let mut kept = old.swap_remove(i).1;
                kept.diff(panel);
                kept
            }
            None => Tree::new(panel),
        }).collect();
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let nodes: Vec<_> = self.panels.iter_mut().zip(&mut tree.children).map(|(p, t)| p.as_widget_mut().layout(t, renderer, limits)).collect();
        layout::Node::with_children(nodes[nodes.len() - 1].size(), nodes)
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        let i = self.now();
        self.panels[i].as_widget_mut().operate(&mut tree.children[i], layout.child(i), renderer, operation);
    }
    fn update(&mut self, tree: &mut Tree, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &Renderer, clipboard: &mut dyn Clipboard, shell: &mut Shell<'_, Message>, viewport: &Rectangle) {
        if let (Some(_), Event::Window(iced::window::Event::RedrawRequested(now))) = (self.turn, event) {
            let state = tree.state.downcast_mut::<Slides>();
            let at = now.saturating_duration_since(*state.since.get_or_insert(*now)).as_secs_f32();
            state.at = Some(at);
            if at < OPEN { shell.request_redraw() } else { shell.publish(Message::Turned) }
        }
        let i = self.now();
        self.panels[i].as_widget_mut().update(&mut tree.children[i], event, layout.child(i), cursor, renderer, clipboard, shell, viewport);
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        let i = self.now();
        self.panels[i].as_widget().mouse_interaction(&tree.children[i], layout.child(i), cursor, viewport, renderer)
    }
    fn draw(&self, tree: &Tree, renderer: &mut Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        let at = clock(tree.state.downcast_ref::<Slides>().at, OPEN);
        let i = self.now();
        let turn = match self.turn {
            Some(turn) if at < OPEN => turn,
            _ => return self.panels[i].as_widget().draw(&tree.children[i], renderer, theme, style, layout.child(i), cursor, viewport),
        };
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else { return };
        let (old, new) = turn.places(glide(at / OPEN));
        let order = if turn == Turn::Uncover { [(1, new), (0, old)] } else { [(0, old), (1, new)] };
        for (i, x) in order {
            // Whole pixels keep the words sharp.
            let by = iced::Vector::new((x * bounds.width).round(), 0.0);
            let Some(seen) = (bounds + by).intersection(&clip) else { continue };
            renderer.with_layer(seen, |renderer| renderer.with_translation(by, |renderer| {
                self.panels[i].as_widget().draw(&tree.children[i], renderer, theme, style, layout.child(i), mouse::Cursor::Unavailable, &(seen - by));
            }));
        }
    }
}

/// A photo that grows out of its small version until it fills the window, and
/// goes back when closed.
pub struct Viewer<'a> {
    head: Element<'a>,
    photo: Option<iced::widget::image::Handle>,
    from: Point,
    ground: Color,
    leaving: bool,
}

/// How long the ground takes to cover the window, and the photo to grow and to go back.
const DIM: f32 = 0.35;
const GROW: f32 = 0.5;
const LEAVE: f32 = 0.2;
const SMALL: f32 = 120.0;

pub fn viewer<'a>(head: Element<'a>, photo: Option<iced::widget::image::Handle>, from: Point, ground: Color, leaving: bool) -> Element<'a> {
    Element::new(Viewer { head, photo, from, ground, leaving })
}

impl Widget<Message, Theme, Renderer> for Viewer<'_> {
    fn size(&self) -> Size<Length> { Size::new(Length::Fill, Length::Fill) }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<Reveals>() }
    fn state(&self) -> tree::State { tree::State::new(Reveals { key: Some((0, self.leaving)), ..Reveals::default() }) }
    fn children(&self) -> Vec<Tree> { vec![Tree::new(&self.head)] }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<Reveals>();
        let key = Some((0, self.leaving));
        if state.key != key { *state = Reveals { key, ..Reveals::default() }; }
        tree.diff_children(std::slice::from_ref(&self.head));
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let head = self.head.as_widget_mut().layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(limits.max(), vec![head])
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.head.as_widget_mut().operate(&mut tree.children[0], layout.child(0), renderer, operation);
    }
    fn update(&mut self, tree: &mut Tree, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &Renderer, clipboard: &mut dyn Clipboard, shell: &mut Shell<'_, Message>, viewport: &Rectangle) {
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            let state = tree.state.downcast_mut::<Reveals>();
            let at = now.saturating_duration_since(*state.since.get_or_insert(*now)).as_secs_f32();
            state.at = Some(at);
            if at < if self.leaving { LEAVE } else { GROW } { shell.request_redraw() } else if self.leaving { shell.publish(Message::Closed) }
        }
        if !self.leaving {
            self.head.as_widget_mut().update(&mut tree.children[0], event, layout.child(0), cursor, renderer, clipboard, shell, viewport);
        }
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        if self.leaving { return mouse::Interaction::None }
        self.head.as_widget().mouse_interaction(&tree.children[0], layout.child(0), cursor, viewport, renderer)
    }
    fn draw(&self, tree: &Tree, renderer: &mut Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        use iced::advanced::image::Renderer as _;
        let at = clock(tree.state.downcast_ref::<Reveals>().at, if self.leaving { 0.0 } else { GROW });
        let (seen, k) = if self.leaving { (1.0 - at / LEAVE, 1.0 - glide(at / LEAVE)) } else { (at / DIM, glide(at / GROW)) };
        let seen = seen.clamp(0.0, 1.0);
        let b = layout.bounds();
        renderer.with_layer(b, |renderer| renderer.fill_quad(renderer::Quad { bounds: b, ..renderer::Quad::default() }, self.ground.scale_alpha(0.97 * seen)));
        if let Some(photo) = &self.photo {
            let full = (b.height - 136.0).min(b.width - 80.0).clamp(SMALL, 640.0);
            let mix = |a: f32, b: f32| a + (b - a) * k;
            let (x, y, side) = (mix(self.from.x, b.width / 2.0), mix(self.from.y, b.height / 2.0 + 30.0), mix(SMALL, full));
            // Not every photo is square.
            let size = renderer.measure_image(photo).map_or(Size::new(1.0, 1.0), |s| Size::new(s.width as f32, s.height as f32));
            let scale = side / size.width.max(size.height);
            let (w, h) = (size.width * scale, size.height * scale);
            let area = Rectangle { x: b.x + x - w / 2.0, y: b.y + y - h / 2.0, width: w, height: h };
            renderer.with_layer(b, |renderer| renderer.draw_image(iced::advanced::image::Image::new(photo.clone()).opacity(seen.max(0.2)), area, b));
        }
        renderer.with_layer(b, |renderer| iced_tiny_skia::fade::with(seen, || self.head.as_widget().draw(&tree.children[0], renderer, theme, style, layout.child(0), cursor, viewport)));
    }
}

impl<'a> From<Bubble<'a>> for Element<'a> {
    fn from(b: Bubble<'a>) -> Self { Element::new(b) }
}

/// Text with parts that stand out: links to open, or what a search found.
pub struct Words<'a> {
    spans: Vec<text::Span<'a, (), Font>>,
    /// The address behind each span.
    links: Vec<Option<String>>,
    marks: Vec<Mark>,
    size: f32,
    height: f32,
    color: Color,
}

/// What is drawn over or under a part.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mark {
    pub strike: bool,
    /// The box behind code.
    pub code: Option<Color>,
}

pub struct Part<'a> {
    pub text: Cow<'a, str>,
    pub tint: Option<Color>,
    pub link: Option<String>,
    pub font: Option<Font>,
    pub mark: Mark,
}

/// Gives emoji clusters the color emoji font, leaving code and link parts
/// alone.
fn emoji_parts<'a>(parts: Vec<Part<'a>>) -> Vec<Part<'a>> {
    let mut out = vec![];
    for part in parts {
        let Part { text, tint, link, font, mark } = part;
        if link.is_some() || mark.code.is_some() {
            out.push(Part { text, tint, link, font, mark });
            continue;
        }
        match &text {
            Cow::Borrowed(whole) => {
                for (chunk, emoji) in super::format::emoji_chunks(whole) {
                    out.push(Part { text: chunk.into(), tint, link: None, font: if emoji { Some(super::widgets::EMOJI_FONT) } else { font }, mark });
                }
            }
            Cow::Owned(_) => {
                let chunks: Vec<(String, bool)> = super::format::emoji_chunks(&text).iter().map(|(c, e)| (c.to_string(), *e)).collect();
                for (chunk, emoji) in chunks {
                    out.push(Part { text: Cow::Owned(chunk), tint, link: None, font: if emoji { Some(super::widgets::EMOJI_FONT) } else { font }, mark });
                }
            }
        }
    }
    out
}

/// Like `rich_words`, with parts that can be struck out or code.
pub fn styled<'a>(parts: Vec<Part<'a>>, size: f32, height: f32, color: Color) -> Element<'a> {
    let parts = emoji_parts(parts);
    let marks = parts.iter().map(|p| p.mark).collect();
    let (spans, links) = parts.into_iter().map(|p| (text::Span::new(p.text).color_maybe(p.tint).underline(p.link.is_some()).font_maybe(p.font), p.link)).unzip();
    Element::new(Words { spans, links, marks, size, height, color })
}

#[derive(Default)]
pub struct Worded {
    paragraph: Paragraph,
    shaped: Option<(String, Vec<usize>, f32)>,
    pressed: Option<usize>,
}

/// `parts` are pieces of text, the colour of those that stand out, and where they lead.
pub fn words<'a>(parts: Vec<(&'a str, Option<Color>, Option<String>)>, size: f32, height: f32, color: Color) -> Element<'a> {
    styled(parts.into_iter().map(|(s, tint, link)| Part { text: s.into(), tint, link, font: None, mark: Mark::default() }).collect(), size, height, color)
}

/// Like `words`, with owned text (for resolved mentions) and an optional font per span.
pub fn rich_words<'a>(parts: Vec<(Cow<'a, str>, Option<Color>, Option<String>, Option<Font>)>, size: f32, height: f32, color: Color) -> Element<'a> {
    styled(parts.into_iter().map(|(s, tint, link, font)| Part { text: s, tint, link, font, mark: Mark::default() }).collect(), size, height, color)
}

impl Words<'_> {
    fn hit(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor) -> Option<usize> {
        let at = cursor.position_in(layout.bounds())?;
        tree.state.downcast_ref::<Worded>().paragraph.hit_span(at).filter(|i| self.links.get(*i).is_some_and(Option::is_some))
    }
}

impl Widget<Message, Theme, Renderer> for Words<'_> {
    fn size(&self) -> Size<Length> { Size::new(Length::Shrink, Length::Shrink) }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<Worded>() }
    fn state(&self) -> tree::State { tree::State::new(Worded::default()) }

    fn layout(&mut self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let width = limits.max().width;
        let s = tree.state.downcast_mut::<Worded>();
        let whole: String = self.spans.iter().map(|s| &*s.text).collect();
        // Where the parts end and how heavy or slanted they are.
        let cuts: Vec<usize> = self.spans.iter().map(|s| s.text.len() << 2 | s.font.map_or(0, |f| usize::from(f.weight == iced::font::Weight::Bold) | usize::from(f.style == iced::font::Style::Italic) << 1)).collect();
        if !s.shaped.as_ref().is_some_and(|(t, c, w)| *t == whole && *c == cuts && *w == width) {
            s.paragraph = Paragraph::with_spans(text::Text {
                content: &self.spans[..],
                bounds: Size::new(width, f32::INFINITY),
                size: Pixels(self.size),
                line_height: text::LineHeight::Absolute(Pixels(self.height)),
                font: Font::with_name("Roboto"),
                align_x: text::Alignment::Default,
                align_y: iced::alignment::Vertical::Top,
                shaping: text::Shaping::default(),
                wrapping: text::Wrapping::WordOrGlyph,
            });
            s.shaped = Some((whole, cuts, width));
        }
        layout::Node::new(limits.resolve(Length::Shrink, Length::Shrink, s.paragraph.min_bounds()))
    }

    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        operation.text(None, layout.bounds(), &self.spans.iter().map(|s| &*s.text).collect::<String>());
    }

    fn update(&mut self, tree: &mut Tree, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, _: &Renderer, _: &mut dyn Clipboard, shell: &mut Shell<'_, Message>, _: &Rectangle) {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let on = self.hit(tree, layout, cursor);
                tree.state.downcast_mut::<Worded>().pressed = on;
                if on.is_some() { shell.capture_event(); }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let was = tree.state.downcast_mut::<Worded>().pressed.take();
                if let Some(i) = was.filter(|_| was == self.hit(tree, layout, cursor)) && let Some(link) = &self.links[i] {
                    shell.publish(Message::Browse(link.clone()));
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if self.hit(tree, layout, cursor).is_some() { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }

    fn draw(&self, tree: &Tree, renderer: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        if !layout.bounds().intersects(viewport) { return; }
        let paragraph = &tree.state.downcast_ref::<Worded>().paragraph;
        let origin = layout.position() - Point::ORIGIN;
        for (i, span) in self.spans.iter().enumerate().filter(|(_, s)| s.underline) {
            for line in paragraph.span_bounds(i) {
                let y = line.y + self.size + (self.height - self.size) / 2.0;
                let bounds = Rectangle { y, height: 1.0, ..line } + origin;
                renderer.fill_quad(renderer::Quad { bounds, ..renderer::Quad::default() }, span.color.unwrap_or(self.color));
            }
        }
        for (i, mark) in self.marks.iter().enumerate() {
            let Some(ground) = mark.code else { continue };
            for line in paragraph.span_bounds(i) {
                let bounds = Rectangle { x: line.x - 2.0, width: line.width + 4.0, ..line } + origin;
                renderer.fill_quad(renderer::Quad { bounds, border: iced::border::rounded(4.0), ..renderer::Quad::default() }, ground);
            }
        }
        renderer.fill_paragraph(paragraph, layout.position(), self.color, *viewport);
        for (i, _) in self.marks.iter().enumerate().filter(|(_, m)| m.strike) {
            for line in paragraph.span_bounds(i) {
                let bounds = Rectangle { y: line.y + (self.height + self.size * 0.12) / 2.0, height: 1.2, ..line } + origin;
                renderer.fill_quad(renderer::Quad { bounds, ..renderer::Quad::default() }, self.spans[i].color.unwrap_or(self.color));
            }
        }
    }
}

/// The loudness of a voice message, which can be pressed to play from there.
pub struct Wave<'a> { steps: &'a [u8], at: f32, inks: [Color; 3], seek: Box<dyn Fn(f32) -> Message + 'a> }

/// `at` is how much was played, 0 to 1. `inks` are for the played part, the rest and the dot.
pub fn wave<'a>(steps: &'a [u8], at: f32, inks: [Color; 3], seek: impl Fn(f32) -> Message + 'a) -> Element<'a> {
    Element::new(Wave { steps, at: at.clamp(0.0, 1.0), inks, seek: Box::new(seek) })
}

impl Widget<Message, Theme, Renderer> for Wave<'_> {
    fn size(&self) -> Size<Length> { Size::new(Length::Fill, Length::Fixed(26.0)) }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<bool>() }
    fn state(&self) -> tree::State { tree::State::new(false) }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node { layout::atomic(limits, Length::Fill, 26.0) }

    fn update(&mut self, tree: &mut Tree, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, _: &Renderer, _: &mut dyn Clipboard, shell: &mut Shell<'_, Message>, _: &Rectangle) {
        let held = tree.state.downcast_mut::<bool>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if cursor.is_over(layout.bounds()) => {
                *held = true;
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if std::mem::take(held) => {
                if let Some(to) = cursor.position() {
                    let b = layout.bounds();
                    shell.publish((self.seek)(((to.x - b.x) / b.width).clamp(0.0, 1.0)));
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(&self, _: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, _: &Rectangle, _: &Renderer) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) { mouse::Interaction::Pointer } else { mouse::Interaction::None }
    }

    fn draw(&self, _: &Tree, renderer: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        let b = layout.bounds();
        if !b.intersects(viewport) { return; }
        let count = ((b.width + 2.0) / 5.0).floor().max(1.0) as usize;
        let mut bar = |bounds: Rectangle, radius: f32, ink: Color| renderer.fill_quad(renderer::Quad { bounds, border: iced::border::rounded(radius), ..renderer::Quad::default() }, ink);
        for i in 0..count {
            let x = i as f32 * 5.0;
            let loud = self.steps.get(i * self.steps.len() / count).map_or(0.0, |s| f32::from((*s).min(100)) / 100.0);
            let h = (loud * 24.0).max(3.0);
            bar(Rectangle { x: b.x + x, y: b.center_y() - h / 2.0, width: 3.0, height: h }, 1.5, self.inks[usize::from(x >= self.at * b.width)]);
        }
        bar(Rectangle { x: b.x + self.at * (b.width - 12.0), y: b.center_y() - 6.0, width: 12.0, height: 12.0 }, 6.0, self.inks[2]);
    }
}

/// One line of text, as wide as it is allowed to be, ending in "…" if cut.
pub struct Line<'a> {
    text: Cow<'a, str>,
    size: f32,
    height: f32,
    font: Font,
    color: Color,
}

pub fn line<'a>(text: impl Into<Cow<'a, str>>, size: f32, height: f32, font: Font, color: Color) -> Element<'a> {
    Element::new(Line { text: text.into(), size, height, font, color })
}

#[derive(Default)]
struct Shaped {
    text: String,
    /// The widths for which `paragraph` is right.
    fits: Option<(f32, f32)>,
    size: f32,
    font: Option<Font>,
    paragraph: Paragraph,
}

impl Line<'_> {
    fn shape(&self, content: &str) -> Paragraph {
        let spans: Vec<text::Span<'_, (), Font>> = super::format::emoji_chunks(content).into_iter().map(|(chunk, emoji)| text::Span::new(chunk).font(if emoji { super::widgets::EMOJI_FONT } else { self.font })).collect();
        Paragraph::with_spans(text::Text {
            content: &spans,
            bounds: Size::new(f32::INFINITY, self.height),
            size: Pixels(self.size),
            line_height: text::LineHeight::Absolute(Pixels(self.height)),
            font: self.font,
            align_x: text::Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::default(),
            wrapping: text::Wrapping::None,
        })
    }
}

impl Widget<Message, Theme, Renderer> for Line<'_> {
    fn size(&self) -> Size<Length> { Size::new(Length::Fill, Length::Shrink) }
    fn tag(&self) -> tree::Tag { tree::Tag::of::<Shaped>() }
    fn state(&self) -> tree::State { tree::State::new(Shaped::default()) }

    fn layout(&mut self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let width = limits.max().width;
        let s = tree.state.downcast_mut::<Shaped>();
        let same = s.text == self.text && s.size == self.size && s.font == Some(self.font);
        if !same || !s.fits.is_some_and(|(from, to)| from <= width && width <= to) {
            let whole = self.shape(&self.text);
            let needs = whole.min_width();
            if needs <= width {
                s.paragraph = whole;
                s.fits = Some((needs, f32::INFINITY));
            } else {
                let room = (width - self.shape("…").min_width()).max(0.0);
                let mut end = match whole.hit_test(Point::new(room, self.height / 2.0)) {
                    Some(text::Hit::CharOffset(at)) => at.min(self.text.len()),
                    None => 0,
                };
                // Right-to-left text starts at the far edge; find its cut from the end.
                if end == 0 { end = self.text.len() }
                // The hit may round up to the letter that does not fit.
                loop {
                    while !self.text.is_char_boundary(end) { end -= 1 }
                    s.paragraph = self.shape(&format!("{}…", self.text[..end].trim_end()));
                    if end == 0 || s.paragraph.min_width() <= width { break }
                    end -= 1;
                }
                s.fits = Some((width, width));
            }
            s.text = self.text.clone().into_owned();
            s.size = self.size;
            s.font = Some(self.font);
        }
        layout::Node::new(Size::new(width, self.height))
    }

    fn operate(&mut self, _: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        operation.text(None, layout.bounds(), &self.text);
    }

    fn draw(&self, tree: &Tree, renderer: &mut Renderer, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        renderer.fill_paragraph(&tree.state.downcast_ref::<Shaped>().paragraph, layout.position(), self.color, *viewport);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::{Space, text as label};

    /// Lays out one message and returns the bubble, its pieces and its time.
    fn lay(text: &str, foot: f32, out: bool, full: f32) -> (Rectangle, Vec<Rectangle>, Rectangle) {
        for f in [&include_bytes!("../../assets/fonts/Roboto-Regular.ttf")[..]] {
            iced::advanced::graphics::text::font_system().write().unwrap().load_font(Cow::Borrowed(f));
        }
        let button = || Element::from(Space::new().width(24.0).height(24.0));
        let words = label(text.to_owned()).size(15.0).line_height(Pixels(20.0)).wrapping(text::Wrapping::WordOrGlyph);
        let mut b: Element = Bubble::new(vec![(Piece::Text, words.into())], Space::new().width(foot).height(16.0).into(), button(), button(), out, 400.0, Color::BLACK, 12.0.into(), Some(Message::Unreply), None, false).into();
        let renderer = Renderer::new(Font::with_name("Roboto"), Pixels(16.0));
        let mut tree = Tree::new(&b);
        let node = b.as_widget_mut().layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, Size::new(full, f32::INFINITY)));
        let all: Vec<Rectangle> = node.children().iter().map(layout::Node::bounds).collect();
        (all[4], vec![all[0]], all[1])
    }

    fn inside(outer: Rectangle, inner: Rectangle) -> bool {
        inner.x >= outer.x && inner.y >= outer.y && inner.x + inner.width <= outer.x + outer.width + 0.5 && inner.y + inner.height <= outer.y + outer.height + 0.5
    }

    #[test]
    fn emoji_parts_split_owned_text_too() {
        let parts = emoji_parts(vec![Part { text: Cow::Owned("hi 😀 bold".into()), tint: None, link: None, font: Some(Font::with_name("Roboto")), mark: Mark::default() }]);
        assert_eq!(parts.len(), 3);
        assert_eq!(&*parts[0].text, "hi ");
        assert_eq!(&*parts[1].text, "😀");
        assert_eq!(parts[1].font, Some(crate::ui::widgets::EMOJI_FONT));
        assert_eq!(&*parts[2].text, " bold");
        assert_eq!(parts[2].font, Some(Font::with_name("Roboto")));
    }

    #[test]
    fn popups_open_as_whatsapps_do() {
        assert_eq!(opening(0.0), (ease(0.0), 0.95, -8.0));
        let (_, size, up) = opening(OPEN / 2.0);
        assert!((size - 1.01).abs() < 0.001 && up == 0.0);
        assert_eq!(opening(OPEN), (1.0, 1.0, 0.0));
        assert!((1..=100).all(|i| ease(i as f32 / 100.0) >= ease((i - 1) as f32 / 100.0)));
        assert!(ease(0.25) > 0.6, "{}", ease(0.25));
        assert!(popping(0.0).1 < 0.001);
        assert_eq!(popping(OPEN), (1.0, 1.0, 0.0));
        assert!(popping(0.1).1 > 0.8);
    }

    #[test]
    fn panels_meet_edge_to_edge_and_end_in_place() {
        for turn in [Turn::Next, Turn::Back, Turn::Cover, Turn::Uncover] {
            let (_, new) = turn.places(1.0);
            assert_eq!(new, 0.0, "{turn:?}");
        }
        for k in [0.0, 0.3, 1.0] {
            let (old, new) = Turn::Next.places(k);
            assert!((new - old - 1.0).abs() < 1e-6);
            let (old, new) = Turn::Back.places(k);
            assert!((old - new - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_quote_is_as_wide_as_its_bubble() {
        let button = || Element::from(Space::new().width(24.0).height(24.0));
        let quote = iced::widget::container(label("So fast")).width(Length::Fill);
        let mut b: Element = Bubble::new(vec![(Piece::Wide, quote.into()), (Piece::Text, label("Umm").into())], Space::new().width(90.0).height(16.0).into(), button(), button(), true, 400.0, Color::BLACK, 12.0.into(), None, None, false).into();
        let renderer = Renderer::new(Font::with_name("Roboto"), Pixels(16.0));
        let mut tree = Tree::new(&b);
        let node = b.as_widget_mut().layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, Size::new(800.0, f32::INFINITY)));
        let all: Vec<Rectangle> = node.children().iter().map(layout::Node::bounds).collect();
        assert_eq!(all[0].width, all[5].width - EDGE * 2.0);
        assert!(all[5].width < 200.0);
    }

    #[test]
    fn everything_stays_inside_the_bubble() {
        let long = "A".repeat(300);
        let words = "several ordinary words ".repeat(12);
        for text in ["", "k", "Hai", "Bring a jacket", words.trim(), &long, "नमस्ते दुनिया 🎄", "שלום עולם"] {
            for foot in [44.0, 90.0, 180.0] {
                for (out, full) in [(false, 800.0), (true, 800.0), (true, 260.0)] {
                    let (body, pieces, time) = lay(text, foot, out, full);
                    assert!(pieces.iter().all(|p| inside(body, *p)), "{text:?} {foot} {full}: {pieces:?} outside {body:?}");
                    assert!(inside(body, time), "{text:?} {foot} {full}: {time:?} outside {body:?}");
                    assert!(body.x >= -0.5 && body.x + body.width <= full + 0.5);
                }
            }
        }
    }

    #[test]
    fn the_time_shares_the_last_line_only_when_it_fits() {
        let (short, pieces, time) = lay("Hai", 50.0, false, 800.0);
        assert!(time.x >= pieces[0].x + pieces[0].width && short.height < 36.0, "{short:?}");
        // Fills the line, so the time needs one of its own.
        let (_, pieces, time) = lay("several ordinary words that nearly fill the whole line", 90.0, false, 800.0);
        assert!(time.y >= pieces[0].y + pieces[0].height, "{time:?} {pieces:?}");
    }

    #[test]
    fn a_long_line_ends_in_an_ellipsis_within_its_width() {
        let renderer = Renderer::new(Font::with_name("Roboto"), Pixels(16.0));
        for text in ["Businnect WhatsApp User Group 1", "हिंदी में एक लंबा नाम जो नहीं समाता", "🎄🎄🎄🎄🎄🎄🎄🎄🎄🎄🎄🎄"] {
            let mut l = line(text, 16.0, 22.0, Font::with_name("Roboto"), Color::WHITE);
            let mut tree = Tree::new(&l);
            for width in [90.0, 140.0, 2000.0, 120.0] {
                let _ = l.as_widget_mut().layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, Size::new(width, 40.0)));
                assert!(tree.state.downcast_ref::<Shaped>().paragraph.min_width() <= width, "{text} {width}");
            }
        }
    }
}
