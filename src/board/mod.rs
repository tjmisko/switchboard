//! The board, in the macOS menu bar or on a Wayland layer surface: one circle or
//! chip per session. Everything here is portable (model, layout, hit-testing,
//! rasterizing, menu) and draws its rows from `present::cells`, as `bar` does,
//! so the board and every status bar agree on labels and statuses. `macos.rs`
//! and `wayland.rs` put a `Frame` on screen.

use crate::{
    bar::{
        card::{Card, Missing},
        palette::{Palette, Style},
    },
    model::status::{Status, Tone},
    present::{self, Cell, Feed, Projects},
};
use std::{
    io, net::SocketAddr, os::unix::fs::MetadataExt, path::PathBuf, sync::mpsc, time::SystemTime,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::run;
#[cfg(all(target_os = "linux", feature = "bar"))]
mod glyphs;
#[cfg(all(target_os = "linux", feature = "bar"))]
mod notify;
#[cfg(all(target_os = "linux", feature = "bar"))]
mod wayland;
#[cfg(all(target_os = "linux", feature = "bar"))]
mod x11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Wayland,
    X11,
}

// Wayland wins when both are set, as under XWayland.
pub fn host(wayland_display: Option<&str>, display: Option<&str>) -> Option<Host> {
    let set = |value: Option<&str>| value.is_some_and(|v| !v.is_empty());
    if set(wayland_display) {
        return Some(Host::Wayland);
    }
    if set(display) {
        return Some(Host::X11);
    }
    None
}

#[cfg(all(target_os = "linux", feature = "bar"))]
pub fn run() -> io::Result<()> {
    let var = |name| std::env::var(name).ok();
    match host(var("WAYLAND_DISPLAY").as_deref(), var("DISPLAY").as_deref()) {
        Some(Host::Wayland) => wayland::run(),
        Some(Host::X11) => x11::run(),
        None => Err(io::Error::other(
            "no display: set WAYLAND_DISPLAY or DISPLAY",
        )),
    }
}

/// Asked for a frame on every refresh tick; `None` keeps what the bar shows.
pub type Poll = Box<dyn FnMut() -> Option<Frame>>;
/// Receives clicks on the bar and choices from its menu.
pub type Act = Box<dyn Fn(Action)>;

/// Sessions drawn on the bar, as in Waybar; the menu lists all of them.
pub const MAX_SEGMENTS: usize = 10;
/// Pixel scale of the rasterized image; the menu bar is a Retina surface.
pub const SCALE: f64 = 2.;
/// Menu bar space for chip labels, as `SWITCHBOARD_BAR_WIDTH` is for Waybar.
const BOARD_WIDTH: f64 = 720.;

// Sizes are in points.
const HEIGHT: f64 = 21.;
const GAP: f64 = 4.;
const CIRCLE: f64 = 15.;
const CIRCLE_BORDER: f64 = 2.5;
const CHIP_PAD: f64 = 7.;
const CHIP_BORDER: f64 = 1.5;
const CHIP_RADIUS: f64 = 5.;
pub const CHIP_FONT: f64 = 12.;
const DIM: f64 = 0.4;

// The Linux strip, after the Waybar style; sizes are in points.
pub const STRIP_HEIGHT: f64 = 30.;
const STRIP_RULE: [u8; 3] = [0x45, 0x47, 0x5a];
const STRIP_RULE_ALPHA: f64 = 0.45;
const STRIP_CHIP_MARGIN: f64 = 3.;
const STRIP_CHIP_PAD: f64 = 8.;
const STRIP_CHIP_PAD_Y: f64 = 4.;
const STRIP_CHIP_EDGE: f64 = 1.;
const STRIP_CHIP_REMOTE_EDGE: f64 = 3.;
const STRIP_CHIP_RADIUS: f64 = 8.;
const STRIP_CHIP_REST: f64 = 0.95;
const STRIP_CHIP_DIM: f64 = 0.4;
const STRIP_CHIP_GLOW_INNER: f64 = 6.;
const STRIP_CHIP_GLOW_OUTER: f64 = 3.;
// Idle and attention chips: a resting edge of the border color this far over the
// fill, and a wider edge in the focus color.
const STRIP_CHIP_REST_EDGE: f64 = 0.35;
const STRIP_CHIP_FOCUS_EDGE: f64 = 2.;
const STRIP_DOT: f64 = 10.;
const STRIP_DOT_MARGIN: f64 = 7.;
const STRIP_DOT_RING: f64 = 2.;
const STRIP_DOT_REST: f64 = 0.7;
const STRIP_DOT_DIM: f64 = 0.3;
const STRIP_DOT_GLOW: f64 = 6.;
const STRIP_DOT_GLOW_SPREAD: f64 = 1.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Circles,
    Chips,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Mode> {
        match text {
            "circles" => Some(Mode::Circles),
            "chips" => Some(Mode::Chips),
            _ => None,
        }
    }
}

/// The display mode file, or the platform default when it is missing or bad.
pub fn current_mode() -> Mode {
    present::mode()
        .ok()
        .and_then(|mode| Mode::parse(&mode))
        .unwrap_or(Mode::Circles)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub selector: String,
    /// The whole label, for the menu.
    pub label: String,
    /// The label fitted to the bar, for chips.
    pub short: String,
    pub status: Status,
    pub focused: bool,
    /// Suspended or stale rows are drawn at 40% opacity.
    pub dim: bool,
    pub remote: bool,
    pub tooltip: String,
    pub card: Card,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// False when the daemon is not publishing.
    pub up: bool,
    pub sessions: Vec<Session>,
}

pub fn model(cells: &[Cell], up: bool) -> Model {
    if !up {
        return Model {
            up,
            sessions: Vec::new(),
        };
    }
    let labels: Vec<String> = cells
        .iter()
        .take(MAX_SEGMENTS)
        .map(|cell| cell.label.clone())
        .collect();
    let width = label_budget(BOARD_WIDTH);
    let mut fitted = present::fit(&labels, width).into_iter();
    let sessions = cells
        .iter()
        .map(|cell| Session {
            selector: cell.selector.clone(),
            short: fitted.next().unwrap_or_else(|| cell.label.clone()),
            label: cell.label.clone(),
            status: cell.status,
            focused: cell.focused,
            dim: cell.dim,
            remote: cell.remote,
            tooltip: cell.tooltip.clone(),
            card: Card::of(cell, Missing::Drop),
        })
        .collect();
    Model { up, sessions }
}

// Points for chip labels: `SWITCHBOARD_BOARD_WIDTH` when set, else `width`.
fn label_budget(width: f64) -> f64 {
    std::env::var("SWITCHBOARD_BOARD_WIDTH")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.)
        .unwrap_or(width)
}

// Labels cut with an ellipsis, longest first, until they and `overhead` points per
// label fit in `width`; none goes below three characters.
fn fit_measured(
    labels: &[String],
    width: f64,
    overhead: f64,
    measure: &dyn Fn(&str) -> f64,
) -> Vec<String> {
    let mut kept: Vec<Vec<char>> = labels.iter().map(|label| label.chars().collect()).collect();
    let mut shown: Vec<String> = labels.to_vec();
    let mut widths: Vec<f64> = shown.iter().map(|label| measure(label)).collect();
    let room = width - overhead * labels.len() as f64;
    while widths.iter().sum::<f64>() > room {
        let longest = (0..kept.len())
            .filter(|&index| kept[index].len() > 3)
            .max_by(|&a, &b| widths[a].total_cmp(&widths[b]));
        let Some(index) = longest else {
            break;
        };
        kept[index].pop();
        let text: String = kept[index].iter().collect();
        shown[index] = format!("{}…", text.trim_end());
        widths[index] = measure(&shown[index]);
    }
    shown
}

/// A horizontal span of the image, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub x: f64,
    pub width: f64,
}

/// Lay segments of the given widths in a row; returns them and the row's width.
pub fn layout(widths: &[f64], gap: f64) -> (Vec<Segment>, f64) {
    let mut x = 0.;
    let segments = widths
        .iter()
        .map(|&width| {
            let segment = Segment { x, width };
            x += width + gap;
            segment
        })
        .collect();
    (segments, (x - gap).max(0.))
}

/// The segment under `x`; a click in a gap goes to the nearer neighbour, so
/// only clicks outside the row miss.
pub fn hit(segments: &[Segment], x: f64) -> Option<usize> {
    let last = segments.last()?;
    if !(x >= segments[0].x && x < last.x + last.width) {
        return None;
    }
    let distance = |s: &Segment| (s.x - x).max(x - (s.x + s.width)).max(0.);
    (0..segments.len()).min_by(|&a, &b| distance(&segments[a]).total_cmp(&distance(&segments[b])))
}

/// Premultiplied RGBA, row 0 at the top.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// A rounded rectangle with a border, in pixels; a square with `radius` of half
/// its side is a circle.
pub struct Shape {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub border: f64,
    pub style: Style,
    pub opacity: f64,
}

impl Image {
    pub fn new(width: usize, height: usize) -> Image {
        Image {
            width,
            height,
            rgba: vec![0; width * height * 4],
        }
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let at = (y * self.width + x) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    /// This image cropped or padded with transparency on the right to `width` pixels,
    /// so a status item can show it while its length eases toward the full width.
    pub fn fit_width(&self, width: usize) -> Image {
        let mut fitted = Image::new(width, self.height);
        let row = width.min(self.width) * 4;
        for y in 0..self.height {
            let from = y * self.width * 4;
            let to = y * width * 4;
            fitted.rgba[to..to + row].copy_from_slice(&self.rgba[from..from + row]);
        }
        fitted
    }

    /// Anti-aliased by the distance from each pixel center to the shape's edge.
    pub fn draw(&mut self, shape: &Shape) {
        let (half_w, half_h) = (shape.width / 2., shape.height / 2.);
        let (cx, cy) = (shape.x + half_w, shape.y + half_h);
        let x0 = ((shape.x - 1.).floor().max(0.)) as usize;
        let y0 = ((shape.y - 1.).floor().max(0.)) as usize;
        let x1 = (((shape.x + shape.width + 1.).ceil()) as usize).min(self.width);
        let y1 = (((shape.y + shape.height + 1.).ceil()) as usize).min(self.height);
        for y in y0..y1 {
            for x in x0..x1 {
                let qx = (x as f64 + 0.5 - cx).abs() - (half_w - shape.radius);
                let qy = (y as f64 + 0.5 - cy).abs() - (half_h - shape.radius);
                let outside = qx.max(0.).hypot(qy.max(0.));
                let distance = outside + qx.max(qy).min(0.) - shape.radius;
                let outer = (0.5 - distance).clamp(0., 1.);
                let inner = (0.5 - distance - shape.border).clamp(0., 1.);
                if outer == 0. {
                    continue;
                }
                let at = (y * self.width + x) * 4;
                let alpha = outer * shape.opacity;
                for channel in 0..3 {
                    let color = f64::from(shape.style.border[channel]) * (outer - inner)
                        + f64::from(shape.style.fill[channel]) * inner;
                    let below = f64::from(self.rgba[at + channel]) * (1. - alpha);
                    self.rgba[at + channel] = (color * shape.opacity + below).round() as u8;
                }
                let below = f64::from(self.rgba[at + 3]) * (1. - alpha);
                self.rgba[at + 3] = (alpha * 255. + below).round() as u8;
            }
        }
    }
}

// A rectangle in pixels: x, y, width, height.
pub type Rect = [f64; 4];

impl Image {
    // Blend `color` over each pixel at the alpha `alpha` gives for its signed distance to
    // the rounded rectangle, in pixels and negative inside; `reach` bounds it outside.
    pub fn shade(
        &mut self,
        rect: Rect,
        radius: f64,
        reach: f64,
        color: [u8; 3],
        alpha: impl Fn(f64) -> f64,
    ) {
        let [x, y, width, height] = rect;
        let (half_w, half_h) = (width / 2., height / 2.);
        let radius = radius.min(half_w).min(half_h).max(0.);
        let (cx, cy) = (x + half_w, y + half_h);
        let clamp = |v: f64, max: usize| (v.max(0.) as usize).min(max);
        let x0 = clamp((x - reach - 1.).floor(), self.width);
        let y0 = clamp((y - reach - 1.).floor(), self.height);
        let x1 = clamp((x + width + reach + 1.).ceil(), self.width);
        let y1 = clamp((y + height + reach + 1.).ceil(), self.height);
        for py in y0..y1 {
            for px in x0..x1 {
                let qx = (px as f64 + 0.5 - cx).abs() - (half_w - radius);
                let qy = (py as f64 + 0.5 - cy).abs() - (half_h - radius);
                let outside = qx.max(0.).hypot(qy.max(0.));
                let distance = outside + qx.max(qy).min(0.) - radius;
                let a = alpha(distance).clamp(0., 1.);
                if a <= 0. {
                    continue;
                }
                let at = (py * self.width + px) * 4;
                for (channel, &over) in color.iter().enumerate() {
                    let below = f64::from(self.rgba[at + channel]) * (1. - a);
                    self.rgba[at + channel] = (f64::from(over) * a + below).round() as u8;
                }
                let below = f64::from(self.rgba[at + 3]) * (1. - a);
                self.rgba[at + 3] = (a * 255. + below).round() as u8;
            }
        }
    }
}

// `from` moved `part` of the way toward `to`.
fn mix(from: [u8; 3], to: [u8; 3], part: f64) -> [u8; 3] {
    [0, 1, 2].map(|c| (f64::from(from[c]) * (1. - part) + f64::from(to[c]) * part).round() as u8)
}

// How much of a pixel at signed distance `distance` lies `inset` or more inside the edge.
fn cover(distance: f64, inset: f64) -> f64 {
    (0.5 - distance - inset).clamp(0., 1.)
}

// A blurred edge at `x`: one well before it, half at it, none `blur` past it.
fn falloff(x: f64, blur: f64) -> f64 {
    if blur <= 0. {
        return cover(x, 0.);
    }
    let t = ((x + blur) / (2. * blur)).clamp(0., 1.);
    1. - t * t * (3. - 2. * t)
}

/// Cubic ease-out of progress `t`, clamped to `0..=1`: fast at first, settling gently.
pub fn ease_out(t: f64) -> f64 {
    let t = if t.is_nan() { 1. } else { t.clamp(0., 1.) };
    1. - (1. - t).powi(3)
}

/// A small status dot for the menu, `scale` pixels per point.
pub fn dot(style: Style, scale: f64) -> Image {
    const SIDE: f64 = 10.;
    let side = (SIDE * scale).ceil();
    let mut image = Image::new(side as usize, side as usize);
    image.draw(&Shape {
        x: 0.,
        y: 0.,
        width: side,
        height: side,
        radius: side / 2.,
        border: scale,
        style,
        opacity: 1.,
    });
    image
}

/// Text for the platform to draw over the image, in points.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub x: f64,
    pub text: String,
    pub color: [u8; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub image: Image,
    /// Points per image pixel is `1 / scale`.
    pub scale: f64,
    pub segments: Vec<Segment>,
    /// The selector each segment focuses.
    pub targets: Vec<String>,
    pub labels: Vec<Label>,
    pub tooltip: String,
    pub menu: Vec<Entry>,
    pub model: Model,
    pub mode: Mode,
}

impl Frame {
    pub fn width_points(&self) -> f64 {
        self.image.width as f64 / self.scale
    }

    pub fn height_points(&self) -> f64 {
        self.image.height as f64 / self.scale
    }
}

/// Draw the board. `measure` gives the width in points of chip text.
pub fn render(model: &Model, mode: Mode, scale: f64, measure: &dyn Fn(&str) -> f64) -> Frame {
    render_in(&Palette::DEFAULT, model, mode, scale, measure)
}

pub fn render_in(
    palette: &Palette,
    model: &Model,
    mode: Mode,
    scale: f64,
    measure: &dyn Fn(&str) -> f64,
) -> Frame {
    struct Cell {
        text: String,
        style: Style,
        opacity: f64,
    }
    let placeholder = (!model.up)
        .then_some("Switchboard down")
        .or(model.sessions.is_empty().then_some("no sessions"));
    let cells: Vec<Cell> = match placeholder {
        Some(text) => vec![Cell {
            text: text.into(),
            style: palette.style(Status::Unknown, false),
            opacity: DIM,
        }],
        None => model
            .sessions
            .iter()
            .take(MAX_SEGMENTS)
            .map(|s| Cell {
                text: s.short.clone(),
                style: palette.style(s.status, s.focused),
                opacity: if s.dim { DIM } else { 1. },
            })
            .collect(),
    };
    let widths: Vec<f64> = cells
        .iter()
        .map(|cell| match mode {
            Mode::Circles => CIRCLE,
            Mode::Chips => measure(&cell.text) + 2. * CHIP_PAD,
        })
        .collect();
    let (segments, total) = layout(&widths, GAP);
    let mut image = Image::new(
        (total * scale).ceil() as usize,
        (HEIGHT * scale).round() as usize,
    );
    let mut labels = Vec::new();
    for (cell, segment) in cells.iter().zip(&segments) {
        let (side, border, radius) = match mode {
            Mode::Circles => (CIRCLE, CIRCLE_BORDER, CIRCLE / 2.),
            Mode::Chips => (HEIGHT, CHIP_BORDER, CHIP_RADIUS),
        };
        image.draw(&Shape {
            x: segment.x * scale,
            y: (HEIGHT - side) / 2. * scale,
            width: segment.width * scale,
            height: side * scale,
            radius: radius * scale,
            border: border * scale,
            style: cell.style,
            opacity: cell.opacity,
        });
        if mode == Mode::Chips {
            let [r, g, b] = palette.text;
            labels.push(Label {
                x: segment.x + CHIP_PAD,
                text: cell.text.clone(),
                color: [r, g, b, (cell.opacity * 255.).round() as u8],
            });
        }
    }
    let (segments, targets) = match placeholder {
        Some(_) => (Vec::new(), Vec::new()),
        None => (
            segments,
            model
                .sessions
                .iter()
                .take(MAX_SEGMENTS)
                .map(|s| s.selector.clone())
                .collect(),
        ),
    };
    Frame {
        image,
        scale,
        segments,
        targets,
        labels,
        tooltip: tooltip(model),
        menu: Vec::new(),
        model: model.clone(),
        mode,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    // In points.
    pub width: f64,
    pub height: f64,
    // The label font size.
    pub font: f64,
    // At the bottom of the output, so the rule runs along the top.
    pub bottom: bool,
}

// A strip chip's height: a line of `font`-point text, its padding and border.
fn chip_height(font: f64) -> f64 {
    (font * 7. / 6. - 1e-9).ceil() + 2. * (STRIP_CHIP_PAD_Y + STRIP_CHIP_EDGE)
}

// The strip's height in points for `font`-point labels, never below `STRIP_HEIGHT`.
pub fn bar_height(font: f64) -> f64 {
    (chip_height(font) + 2. * STRIP_CHIP_MARGIN).max(STRIP_HEIGHT)
}

// Where a row `row` points wide starts so it is centered in `width`, on a whole pixel
// at `scale`; 0 when it does not fit.
fn center_offset(width: f64, row: f64, scale: f64) -> f64 {
    if row >= width || scale <= 0. {
        return 0.;
    }
    ((width - row) / 2. * scale).round() / scale
}

// The drawn chip or dot inside a strip segment, without its margins.
pub fn strip_box(mode: Mode, segment: Segment) -> Segment {
    let margin = match mode {
        Mode::Circles => STRIP_DOT_MARGIN,
        Mode::Chips => STRIP_CHIP_MARGIN,
    };
    Segment {
        x: segment.x + margin,
        width: (segment.width - 2. * margin).max(0.),
    }
}

// The board as the Linux strip: the row on a bar the strip's width, chips and dots
// styled after the Waybar bars.
pub fn render_strip(
    palette: &Palette,
    model: &Model,
    mode: Mode,
    scale: f64,
    strip: Strip,
    measure: &dyn Fn(&str) -> f64,
) -> Frame {
    struct Cell {
        text: String,
        status: Status,
        focused: bool,
        dim: bool,
        remote: bool,
    }
    let placeholder = (!model.up)
        .then_some("Switchboard down")
        .or(model.sessions.is_empty().then_some("no sessions"));
    let mut cells: Vec<Cell> = match placeholder {
        Some(text) => vec![Cell {
            text: text.into(),
            status: Status::Unknown,
            focused: false,
            dim: true,
            remote: false,
        }],
        None => model
            .sessions
            .iter()
            .take(MAX_SEGMENTS)
            .map(|s| Cell {
                text: s.short.clone(),
                status: s.status,
                focused: s.focused,
                dim: s.dim,
                remote: s.remote,
            })
            .collect(),
    };
    if mode == Mode::Chips && placeholder.is_none() {
        let labels: Vec<String> = model
            .sessions
            .iter()
            .take(MAX_SEGMENTS)
            .map(|s| s.label.clone())
            .collect();
        let overhead = 2. * (STRIP_CHIP_PAD + STRIP_CHIP_EDGE + STRIP_CHIP_MARGIN);
        let fitted = fit_measured(&labels, label_budget(strip.width), overhead, measure);
        for (cell, text) in cells.iter_mut().zip(fitted) {
            cell.text = text;
        }
    }
    let any_focused = cells.iter().any(|cell| cell.focused);
    let chip_box = |text: &str| measure(text) + 2. * (STRIP_CHIP_PAD + STRIP_CHIP_EDGE);
    let widths: Vec<f64> = cells
        .iter()
        .map(|cell| match mode {
            Mode::Circles => STRIP_DOT + 2. * STRIP_DOT_MARGIN,
            Mode::Chips => chip_box(&cell.text) + 2. * STRIP_CHIP_MARGIN,
        })
        .collect();
    let (mut segments, row) = layout(&widths, 0.);
    let offset = center_offset(strip.width, row, scale);
    for segment in &mut segments {
        segment.x += offset;
    }
    let mut image = Image::new(
        // less a hair, so float noise does not add a column
        (strip.width * scale - 1e-6).ceil().max(0.) as usize,
        (strip.height * scale - 1e-6).ceil().max(0.) as usize,
    );
    let full = [0., 0., image.width as f64, image.height as f64];
    image.shade(full, 0., 0., palette.background, |_| 1.);
    let rule_y = if strip.bottom {
        0.
    } else {
        image.height as f64 - scale
    };
    image.shade([0., rule_y, full[2], scale], 0., 0., STRIP_RULE, |d| {
        STRIP_RULE_ALPHA * cover(d, 0.)
    });
    let mut labels = Vec::new();
    for (cell, segment) in cells.iter().zip(&segments) {
        let shades = palette.shades(cell.status);
        let focus = cell.focused && !cell.dim;
        match mode {
            Mode::Circles => {
                let opacity = if cell.dim {
                    STRIP_DOT_DIM
                } else if any_focused && !cell.focused {
                    STRIP_DOT_REST
                } else {
                    1.
                };
                let side = STRIP_DOT * scale;
                let rect = [
                    (segment.x + STRIP_DOT_MARGIN) * scale,
                    (image.height as f64 - side) / 2.,
                    side,
                    side,
                ];
                let edge = shades.border;
                if focus {
                    let strength = if cell.status.tone() == Tone::Muted {
                        0.5
                    } else {
                        0.7
                    };
                    let (blur, spread) = (STRIP_DOT_GLOW * scale, STRIP_DOT_GLOW_SPREAD * scale);
                    image.shade(rect, side / 2., blur + spread, edge, |d| {
                        strength * falloff(d - spread, blur) * (1. - cover(d, 0.))
                    });
                }
                let ring = STRIP_DOT_RING * scale;
                image.shade(rect, side / 2., 0., edge, |d| {
                    let body = if cell.remote {
                        cover(d, 0.) - cover(d, ring)
                    } else {
                        cover(d, 0.)
                    };
                    opacity * body
                });
            }
            Mode::Chips => {
                let opacity = if cell.dim { STRIP_CHIP_DIM } else { 1. };
                let chip = chip_height(strip.font);
                let rect = [
                    (segment.x + STRIP_CHIP_MARGIN) * scale,
                    (strip.height - chip) / 2. * scale,
                    (segment.width - 2. * STRIP_CHIP_MARGIN) * scale,
                    chip * scale,
                ];
                let radius = STRIP_CHIP_RADIUS * scale;
                let quiet = matches!(cell.status.tone(), Tone::Idle | Tone::Attention) && !cell.dim;
                let edge_color = match (focus, quiet) {
                    (true, _) => shades.focus,
                    (false, true) => mix(shades.fill, shades.border, STRIP_CHIP_REST_EDGE),
                    (false, false) => shades.border,
                };
                let (inner, outer) = match cell.status.tone() {
                    Tone::Attention => (0.40, 0.60),
                    Tone::Muted => (0.30, 0.50),
                    _ => (0.35, 0.55),
                };
                let edge = if cell.remote {
                    STRIP_CHIP_REMOTE_EDGE
                } else {
                    STRIP_CHIP_EDGE
                } * scale;
                if focus {
                    let blur = STRIP_CHIP_GLOW_OUTER * scale;
                    image.shade(rect, radius, blur, shades.focus, |d| {
                        outer * falloff(d, blur) * (1. - cover(d, 0.))
                    });
                }
                let rest = if focus { 1. } else { STRIP_CHIP_REST };
                image.shade(rect, radius, 0., shades.fill, |d| {
                    opacity * rest * cover(d, edge)
                });
                let line = match focus && quiet && !cell.remote {
                    true => STRIP_CHIP_FOCUS_EDGE,
                    false => STRIP_CHIP_EDGE,
                } * scale;
                image.shade(rect, radius, 0., edge_color, |d| {
                    let ring = cover(d, 0.) - cover(d, line);
                    let second = if cell.remote {
                        cover(d, edge - line) - cover(d, edge)
                    } else {
                        0.
                    };
                    opacity * (ring + second)
                });
                if focus {
                    let blur = STRIP_CHIP_GLOW_INNER * scale;
                    image.shade(rect, radius, 0., shades.focus, |d| {
                        inner * falloff(-d - edge, blur) * cover(d, edge)
                    });
                }
                let ink = if cell.dim {
                    palette.muted.border
                } else {
                    palette.text
                };
                let [r, g, b] = ink;
                labels.push(Label {
                    x: segment.x + STRIP_CHIP_MARGIN + STRIP_CHIP_EDGE + STRIP_CHIP_PAD,
                    text: cell.text.clone(),
                    color: [r, g, b, (opacity * 255.).round() as u8],
                });
            }
        }
    }
    let (segments, targets) = match placeholder {
        Some(_) => (Vec::new(), Vec::new()),
        None => (
            segments,
            model
                .sessions
                .iter()
                .take(MAX_SEGMENTS)
                .map(|s| s.selector.clone())
                .collect(),
        ),
    };
    Frame {
        image,
        scale,
        segments,
        targets,
        labels,
        tooltip: tooltip(model),
        menu: Vec::new(),
        model: model.clone(),
        mode,
    }
}

fn tooltip(model: &Model) -> String {
    if !model.up {
        return "Switchboard is not running".into();
    }
    match model.sessions.iter().find(|s| s.focused) {
        Some(focused) => focused.tooltip.clone(),
        None if model.sessions.is_empty() => "no sessions".into(),
        None => model
            .sessions
            .iter()
            .map(|s| s.tooltip.replace('\n', " · "))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Focus(String),
    Attention,
    ToggleMode,
    Dashboard,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    /// None for a disabled line.
    pub action: Option<Action>,
    pub checked: bool,
    /// The status dot shown beside a session.
    pub dot: Option<Style>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Separator,
    Item(Item),
}

/// `attention` is the hotkey to show beside Attention; `dashboard` adds the
/// Open dashboard item.
pub fn menu(model: &Model, mode: Mode, attention: Option<&str>, dashboard: bool) -> Vec<Entry> {
    menu_in(&Palette::DEFAULT, model, mode, attention, dashboard)
}

pub fn menu_in(
    palette: &Palette,
    model: &Model,
    mode: Mode,
    attention: Option<&str>,
    dashboard: bool,
) -> Vec<Entry> {
    let item = |title: &str, action: Option<Action>| {
        Entry::Item(Item {
            title: title.into(),
            action,
            checked: false,
            dot: None,
        })
    };
    let mut entries: Vec<Entry> = model
        .sessions
        .iter()
        .map(|s| {
            Entry::Item(Item {
                title: format!("{}  ·  {}", s.label, s.status.name()),
                action: Some(Action::Focus(s.selector.clone())),
                checked: s.focused,
                dot: Some(palette.style(s.status, s.focused)),
            })
        })
        .collect();
    if entries.is_empty() {
        entries.push(item(
            if model.up {
                "No sessions"
            } else {
                "Switchboard down"
            },
            None,
        ));
    }
    entries.push(Entry::Separator);
    entries.push(item(
        &match attention {
            Some(combo) => format!("Attention  ({combo})"),
            None => "Attention".into(),
        },
        Some(Action::Attention),
    ));
    entries.push(item(
        match mode {
            Mode::Circles => "Show chips",
            Mode::Chips => "Show circles",
        },
        Some(Action::ToggleMode),
    ));
    if dashboard {
        entries.push(item("Open dashboard", Some(Action::Dashboard)));
    }
    entries
}

/// What a drawn frame depends on: feed version, display mode, publisher identity, and
/// when the project names last changed, so a rename redraws.
/// Focus is rewritten without a new version, so the focused session is part of it too.
type Shown = (
    Option<u64>,
    Mode,
    Option<(i32, u64)>,
    Option<SystemTime>,
    Option<String>,
);

/// Re-reads `live.json` when it changes and renders when what is drawn changes.
pub struct Board {
    feed: PathBuf,
    attention: Option<String>,
    dashboard: bool,
    measure: Box<dyn Fn(&str) -> f64>,
    scale: f64,
    stamp: Option<(SystemTime, u64, u64)>,
    latest: Feed,
    shown: Option<Shown>,
}

impl Board {
    pub fn new(
        feed: PathBuf,
        attention: Option<String>,
        dashboard: bool,
        measure: Box<dyn Fn(&str) -> f64>,
    ) -> Board {
        Board {
            feed,
            attention,
            dashboard,
            measure,
            scale: SCALE,
            stamp: None,
            latest: Feed::default(),
            shown: None,
        }
    }

    // Pixels per point of the frames it renders; `SCALE` until set.
    pub fn at_scale(mut self, scale: f64) -> Board {
        self.scale = scale;
        self
    }

    fn refresh_view(&mut self) {
        let stamp = std::fs::metadata(&self.feed)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len(), m.ino())));
        if stamp == self.stamp && stamp.is_some() {
            return;
        }
        self.stamp = stamp;
        self.latest = stamp
            .and_then(|_| present::read(&self.feed).ok())
            .unwrap_or_default();
    }

    /// A new frame when the version, the mode, or the publisher's liveness changed.
    pub fn poll(&mut self, mode: Mode) -> Option<Frame> {
        self.refresh_view();
        let owner = present::live_owner(&self.latest);
        let key = (
            Some(self.latest.version),
            mode,
            owner.map(|o| (o.pid, o.starttime)),
            std::fs::metadata(crate::names::path())
                .and_then(|m| m.modified())
                .ok(),
            self.latest
                .rows
                .iter()
                .find(|row| row.focused)
                .map(|row| row.selector.clone()),
        );
        if self.shown.as_ref() == Some(&key) {
            return None;
        }
        self.shown = Some(key);
        let now = chrono::Utc::now().timestamp_millis();
        let cells = present::cells(&self.latest, &Projects::load(), now);
        let model = model(&cells, owner.is_some());
        let mut frame = render(&model, mode, self.scale, &*self.measure);
        frame.menu = menu(&model, mode, self.attention.as_deref(), self.dashboard);
        Some(frame)
    }
}

pub fn wire(
    mut board: Board,
    commands: mpsc::SyncSender<String>,
    dashboard: Option<SocketAddr>,
    open: impl Fn(&str) -> io::Result<()> + 'static,
) -> (Poll, Act) {
    let poll = move || board.poll(current_mode());
    let act = move |action| match action {
        Action::Focus(selector) => {
            let _ = commands.try_send(format!("focus {selector}"));
        }
        Action::Attention => {
            let _ = commands.try_send("attention".into());
        }
        Action::ToggleMode => {
            if let Err(error) = present::set_mode("toggle") {
                eprintln!("switchboard ui: display mode: {error}");
            }
        }
        Action::Dashboard => {
            if let Some(address) = dashboard
                && let Err(error) = open(&format!("http://{address}"))
            {
                eprintln!("switchboard ui: open dashboard: {error}");
            }
        }
    };
    (Box::new(poll), Box::new(act))
}

#[cfg(test)]
#[path = "../../tests/common/scratch.rs"]
mod scratch_helper;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::palette::style;
    use crate::process;
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};

    fn session(label: &str, status: &str, focused: bool) -> Session {
        Session {
            selector: format!("sel-{label}"),
            label: label.into(),
            short: label.into(),
            status: Status::from_name(status),
            focused,
            dim: status == "suspended",
            remote: false,
            tooltip: format!("{label}\n{status}"),
            card: Card::default(),
        }
    }

    fn up(sessions: Vec<Session>) -> Model {
        Model { up: true, sessions }
    }

    fn chars(text: &str) -> f64 {
        text.chars().count() as f64 * 6.
    }

    fn striped(width: usize, height: usize) -> Image {
        let mut image = Image::new(width, height);
        for (i, byte) in image.rgba.iter_mut().enumerate() {
            *byte = (i % 251) as u8 + 1;
        }
        image
    }

    #[test]
    fn should_keep_the_left_columns_when_fitting_to_a_narrower_width() {
        let image = striped(5, 3);
        let fitted = image.fit_width(2);
        assert_eq!((fitted.width, fitted.height), (2, 3));
        for y in 0..3 {
            for x in 0..2 {
                assert_eq!(fitted.pixel(x, y), image.pixel(x, y));
            }
        }
    }

    #[test]
    fn should_pad_with_transparency_when_fitting_to_a_wider_width() {
        let image = striped(2, 3);
        let fitted = image.fit_width(4);
        assert_eq!((fitted.width, fitted.height), (4, 3));
        for y in 0..3 {
            assert_eq!(fitted.pixel(1, y), image.pixel(1, y));
            assert_eq!(fitted.pixel(2, y), [0, 0, 0, 0]);
            assert_eq!(fitted.pixel(3, y), [0, 0, 0, 0]);
        }
    }

    #[test]
    fn should_return_an_empty_image_when_fitting_to_zero_or_from_empty() {
        assert_eq!(striped(3, 2).fit_width(0).rgba.len(), 0);
        let grown = Image::new(0, 2).fit_width(3);
        assert_eq!(grown, Image::new(3, 2));
        assert_eq!(striped(3, 2).fit_width(3), striped(3, 2));
    }

    #[test]
    fn should_ease_from_zero_to_one_monotonically_when_progress_advances() {
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(1.), 1.);
        assert!(ease_out(0.5) > 0.5, "ease-out leads the linear ramp");
        let steps: Vec<f64> = (0..=20).map(|i| ease_out(f64::from(i) / 20.)).collect();
        assert!(steps.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn should_clamp_progress_when_it_is_out_of_range_or_nan() {
        assert_eq!(ease_out(-3.), 0.);
        assert_eq!(ease_out(7.), 1.);
        assert_eq!(ease_out(f64::NAN), 1.);
        assert_eq!(ease_out(f64::INFINITY), 1.);
    }

    #[test]
    fn should_place_segments_left_to_right_when_laying_out() {
        let (segments, total) = layout(&[10., 20., 10.], 4.);
        assert_eq!(segments[0], Segment { x: 0., width: 10. });
        assert_eq!(segments[1], Segment { x: 14., width: 20. });
        assert_eq!(segments[2], Segment { x: 38., width: 10. });
        assert_eq!(total, 48.);
        assert_eq!(layout(&[], 4.), (vec![], 0.));
    }

    #[test]
    fn should_find_the_segment_when_x_is_inside_one() {
        let (segments, _) = layout(&[10., 20., 10.], 4.);
        assert_eq!(hit(&segments, 0.), Some(0));
        assert_eq!(hit(&segments, 9.9), Some(0));
        assert_eq!(hit(&segments, 20.), Some(1));
        assert_eq!(hit(&segments, 47.9), Some(2));
    }

    #[test]
    fn should_pick_the_nearer_segment_when_x_is_in_a_gap() {
        let (segments, _) = layout(&[10., 20., 10.], 4.);
        assert_eq!(hit(&segments, 11.), Some(0));
        assert_eq!(hit(&segments, 13.), Some(1));
        assert_eq!(hit(&segments, 35.), Some(1));
        assert_eq!(hit(&segments, 37.5), Some(2));
    }

    #[test]
    fn should_find_no_segment_when_x_is_outside_the_row() {
        let (segments, _) = layout(&[10., 20., 10.], 4.);
        for x in [48., 100., -0.1, f64::NAN] {
            assert_eq!(hit(&segments, x), None, "{x}");
        }
        assert_eq!(hit(&[], 1.), None);
    }

    fn circle(style: Style, opacity: f64) -> Image {
        let mut image = Image::new(36, 36);
        image.draw(&Shape {
            x: 0.,
            y: 0.,
            width: 36.,
            height: 36.,
            radius: 18.,
            border: 6.,
            style,
            opacity,
        });
        image
    }

    #[test]
    fn should_fill_the_center_with_the_status_fill_when_drawing_a_circle() {
        let image = circle(style(Status::Working, false), 1.);
        assert_eq!(image.pixel(18, 18), [0x22, 0x58, 0x2f, 255]);
        assert_eq!(
            circle(style(Status::Idle, false), 1.).pixel(18, 18),
            [0x60, 0x4a, 0x1c, 255]
        );
        assert_eq!(
            circle(style(Status::Permission, false), 1.).pixel(18, 18),
            [0x5a, 0x1e, 0x1e, 255]
        );
        assert_eq!(
            circle(style(Status::Limited, false), 1.).pixel(18, 18),
            [0x60, 0x4a, 0x1c, 255]
        );
    }

    #[test]
    fn should_draw_the_border_when_the_pixel_is_inside_the_ring() {
        let image = circle(style(Status::Working, false), 1.);
        assert_eq!(image.pixel(18, 2), [0x3f, 0xb9, 0x50, 255]);
        assert_eq!(image.pixel(2, 18), [0x3f, 0xb9, 0x50, 255]);
    }

    #[test]
    fn should_use_the_focused_border_when_the_session_is_focused() {
        assert_eq!(
            circle(style(Status::Working, true), 1.).pixel(18, 2)[..3],
            [0x8c, 0xd5, 0x96]
        );
        assert_eq!(
            circle(style(Status::Idle, true), 1.).pixel(18, 2)[..3],
            [0xe4, 0xc2, 0x7a]
        );
        assert_eq!(
            circle(style(Status::Permission, true), 1.).pixel(18, 2)[..3],
            [0xec, 0x80, 0x80]
        );
        assert_eq!(
            circle(style(Status::Unknown, true), 1.).pixel(18, 2)[..3],
            [0x8b, 0x8b, 0xa8]
        );
        assert_eq!(
            circle(style(Status::Working, true), 1.).pixel(18, 18)[..3],
            [0x22, 0x58, 0x2f]
        );
    }

    #[test]
    fn should_treat_delegating_like_working_when_choosing_colors() {
        assert_eq!(
            style(Status::Delegating, false),
            style(Status::Working, false)
        );
    }

    #[test]
    fn should_draw_every_status_in_its_tone_colors_when_choosing_colors() {
        for focused in [false, true] {
            assert_eq!(
                style(Status::Waiting, focused),
                style(Status::Working, focused)
            );
            assert_eq!(
                style(Status::Scheduled, focused),
                style(Status::Idle, focused)
            );
            assert_eq!(
                style(Status::Limited, focused),
                style(Status::Idle, focused)
            );
            assert_eq!(
                style(Status::Suspended, focused),
                style(Status::Unknown, focused)
            );
        }
    }

    #[test]
    fn should_leave_the_corners_transparent_when_drawing_a_circle() {
        let image = circle(style(Status::Working, false), 1.);
        for (x, y) in [(0, 0), (35, 0), (0, 35), (35, 35)] {
            assert_eq!(image.pixel(x, y), [0, 0, 0, 0]);
        }
    }

    #[test]
    fn should_blend_the_edge_when_the_circle_is_anti_aliased() {
        let image = circle(style(Status::Working, false), 1.);
        let alpha = image.pixel(4, 6)[3];
        assert!(alpha > 0 && alpha < 255, "{alpha}");
    }

    #[test]
    fn should_draw_at_forty_percent_when_the_opacity_is_dim() {
        let image = circle(style(Status::Working, false), DIM);
        // 0.4 of the fill, premultiplied, at 0.4 alpha
        assert_eq!(image.pixel(18, 18), [14, 35, 19, 102]);
        assert_eq!(image.pixel(0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn should_draw_a_dim_circle_when_the_session_is_suspended_or_stale() {
        let model = up(vec![
            session("a", "working", false),
            session("b", "suspended", false),
        ]);
        let frame = render(&model, Mode::Circles, 2., &chars);
        let second = frame.segments[1];
        let at = (second.x + second.width / 2.) * 2.;
        assert_eq!(frame.image.pixel(at as usize, 18)[3], 102);
        assert_eq!(frame.image.pixel(18, 18)[3], 255);
    }

    #[test]
    fn should_make_one_segment_per_session_when_rendering_circles() {
        let model = up(vec![
            session("a", "idle", true),
            session("b", "working", false),
        ]);
        let frame = render(&model, Mode::Circles, 2., &chars);
        assert_eq!(frame.segments.len(), 2);
        assert_eq!(frame.targets, ["sel-a", "sel-b"]);
        assert_eq!(frame.image.height, (HEIGHT * 2.) as usize);
        assert_eq!(frame.image.width as f64, (2. * CIRCLE + GAP) * 2.);
        assert!(frame.labels.is_empty());
        assert_eq!(frame.image.pixel(15, 18)[..3], [0x60, 0x4a, 0x1c]);
    }

    #[test]
    fn should_size_chips_by_their_text_when_rendering_chips() {
        let model = up(vec![
            session("ab", "idle", false),
            session("abcdef", "idle", false),
        ]);
        let frame = render(&model, Mode::Chips, 2., &chars);
        assert_eq!(frame.segments[0].width, 12. + 2. * CHIP_PAD);
        assert_eq!(frame.segments[1].width, 36. + 2. * CHIP_PAD);
        assert_eq!(frame.labels.len(), 2);
        assert_eq!(frame.labels[0].x, CHIP_PAD);
        assert_eq!(frame.labels[0].text, "ab");
        assert_eq!(frame.labels[0].color[3], 255);
    }

    #[test]
    fn should_fade_the_chip_text_when_the_session_is_dim() {
        let model = up(vec![session("a", "suspended", false)]);
        assert_eq!(
            render(&model, Mode::Chips, 2., &chars).labels[0].color[3],
            102
        );
    }

    #[test]
    fn should_show_a_dim_placeholder_without_targets_when_the_daemon_is_down() {
        let down = Model {
            up: false,
            sessions: vec![],
        };
        let circles = render(&down, Mode::Circles, 2., &chars);
        assert!(circles.segments.is_empty() && circles.targets.is_empty());
        assert!(circles.image.width > 0);
        assert_eq!(circles.tooltip, "Switchboard is not running");
        let chips = render(&down, Mode::Chips, 2., &chars);
        assert_eq!(chips.labels[0].text, "Switchboard down");
        assert_eq!(
            render(&up(vec![]), Mode::Chips, 2., &chars).labels[0].text,
            "no sessions"
        );
    }

    #[test]
    fn should_describe_the_focused_session_when_it_has_a_tooltip() {
        let model = up(vec![
            session("a", "idle", false),
            session("b", "working", true),
        ]);
        assert_eq!(
            render(&model, Mode::Circles, 2., &chars).tooltip,
            "b\nworking"
        );
        let none = up(vec![
            session("a", "idle", false),
            session("b", "working", false),
        ]);
        assert_eq!(
            render(&none, Mode::Circles, 2., &chars).tooltip,
            "a · idle\nb · working"
        );
    }

    fn titles(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Separator => "-".into(),
                Entry::Item(i) => i.title.clone(),
            })
            .collect()
    }

    #[test]
    fn should_list_sessions_in_order_then_the_actions_when_building_the_menu() {
        let model = up(vec![
            session("a", "idle", false),
            session("b", "working", true),
        ]);
        let entries = menu(&model, Mode::Circles, Some("ctrl+alt+a"), true);
        assert_eq!(
            titles(&entries),
            [
                "a  ·  idle",
                "b  ·  working",
                "-",
                "Attention  (ctrl+alt+a)",
                "Show chips",
                "Open dashboard"
            ]
        );
        let Entry::Item(first) = &entries[0] else {
            panic!()
        };
        let Entry::Item(second) = &entries[1] else {
            panic!()
        };
        assert_eq!((first.checked, second.checked), (false, true));
        assert_eq!(first.action, Some(Action::Focus("sel-a".into())));
        assert_eq!(second.dot, Some(style(Status::Working, true)));
    }

    #[test]
    fn should_offer_the_other_mode_when_building_the_menu() {
        let model = up(vec![]);
        assert!(titles(&menu(&model, Mode::Chips, None, false)).contains(&"Show circles".into()));
        let plain = titles(&menu(&model, Mode::Circles, None, false));
        assert!(plain.contains(&"Attention".into()));
        assert!(!plain.contains(&"Open dashboard".into()));
    }

    #[test]
    fn should_list_no_sessions_when_the_daemon_is_down() {
        let entries = menu(
            &Model {
                up: false,
                sessions: vec![],
            },
            Mode::Circles,
            None,
            true,
        );
        let focusable = entries
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Entry::Item(Item {
                        action: Some(Action::Focus(_)),
                        ..
                    })
                )
            })
            .count();
        assert_eq!(focusable, 0);
        assert_eq!(titles(&entries)[0], "Switchboard down");
    }

    #[test]
    fn should_build_the_model_from_the_presentation_when_the_view_has_targets() {
        let view = json!({"targets":[
            {"boot":"00000000000000000000000000000001","pid":42,"starttime":100,"title":"proj",
             "project":"proj","agent":"claude","cwd":"/nonexistent/proj","status":1,"focused":true},
            {"boot":"00000000000000000000000000000001","pid":43,"starttime":101,"title":"other",
             "project":"other","agent":"claude","cwd":"/nonexistent/other","status":5}]});
        let cells = present::cells(&Feed::from_json(&view), &Projects::default(), 0);
        let model = model(&cells, true);
        assert!(model.up);
        let names: Vec<_> = model.sessions.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(names, ["proj", "other"]);
        assert_eq!(model.sessions[0].status, Status::Working);
        assert!(model.sessions[0].focused && !model.sessions[1].focused);
        assert!(model.sessions[1].dim && !model.sessions[0].dim);
        assert_eq!(
            model.sessions[0].selector,
            "boot:00000000000000000000000000000001:pid:42:start:100"
        );
        let down = super::model(&cells, false);
        assert!(!down.up && down.sessions.is_empty());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = super::scratch_helper::scratch(format!(
            "switchboard-board-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("live.json")
    }

    fn write_view(path: &PathBuf, version: u64, publisher: i32) {
        let key = process::key_for_pid(publisher).unwrap();
        let view = json!({"version": version, "publisher_pid": key.pid, "publisher_started": key.starttime,
            "publisher_boot": format!("{:032x}", key.boot), "targets": [
            {"boot":"00000000000000000000000000000001","pid":42,"starttime":100,"title":"proj",
             "project":"proj","agent":"claude","cwd":"/nonexistent/proj","status":2}]});
        std::fs::write(path, view.to_string()).unwrap();
    }

    #[test]
    fn should_render_only_when_the_version_or_mode_changes_when_polling() {
        let path = scratch("poll");
        write_view(&path, 1, std::process::id() as i32);
        let mut board = Board::new(path.clone(), None, false, Box::new(chars));
        let first = board.poll(Mode::Circles).expect("first frame");
        assert_eq!(first.segments.len(), 1);
        assert!(board.poll(Mode::Circles).is_none());
        let chips = board.poll(Mode::Chips).expect("mode change");
        assert_eq!(chips.labels.len(), 1);
        assert!(board.poll(Mode::Chips).is_none());
        write_view(&path, 2, std::process::id() as i32);
        assert!(board.poll(Mode::Chips).is_some());
        assert!(board.poll(Mode::Chips).is_none());
    }

    #[test]
    fn should_render_when_only_the_focus_changes_when_polling() {
        let path = scratch("focus");
        write_view(&path, 1, std::process::id() as i32);
        let mut board = Board::new(path.clone(), None, false, Box::new(chars));
        assert!(board.poll(Mode::Chips).is_some());
        let text = std::fs::read_to_string(&path).unwrap();
        let mut view: serde_json::Value = serde_json::from_str(&text).unwrap();
        view["targets"][0]["focused"] = true.into();
        let focused = view.to_string();
        std::fs::write(&path, &focused).unwrap();
        let frame = board.poll(Mode::Chips).expect("focus change");
        assert!(frame.model.sessions[0].focused);
        assert!(board.poll(Mode::Chips).is_none());
        std::fs::write(&path, &text).unwrap();
        let frame = board.poll(Mode::Chips).expect("focus moved away");
        assert!(!frame.model.sessions[0].focused);
    }

    #[test]
    fn should_show_down_when_the_file_is_missing_or_the_publisher_is_dead() {
        let path = scratch("down");
        let mut board = Board::new(path.clone(), None, true, Box::new(chars));
        let missing = board.poll(Mode::Circles).expect("frame without a file");
        assert!(missing.segments.is_empty());
        assert_eq!(missing.tooltip, "Switchboard is not running");
        // a live file whose publisher started at another time is a dead publisher
        write_view(&path, 1, std::process::id() as i32);
        let text = std::fs::read_to_string(&path).unwrap();
        let key = process::key_for_pid(std::process::id() as i32).unwrap();
        let stale = text.replace(
            &format!("\"publisher_started\":{}", key.starttime),
            "\"publisher_started\":1",
        );
        std::fs::write(&path, stale).unwrap();
        let dead = board
            .poll(Mode::Circles)
            .expect("frame for a dead publisher");
        assert!(dead.segments.is_empty());
        write_view(&path, 2, std::process::id() as i32);
        assert_eq!(
            board.poll(Mode::Circles).expect("recovered").segments.len(),
            1
        );
    }

    #[test]
    fn should_attach_the_menu_when_polling() {
        let path = scratch("menu");
        write_view(&path, 1, std::process::id() as i32);
        let mut board = Board::new(path, Some("ctrl+alt+a".into()), true, Box::new(chars));
        let frame = board.poll(Mode::Circles).unwrap();
        assert_eq!(titles(&frame.menu)[0], "proj  ·  idle");
        assert!(titles(&frame.menu).contains(&"Attention  (ctrl+alt+a)".into()));
    }

    #[test]
    fn should_render_at_the_board_scale_when_one_is_set() {
        let path = scratch("scale");
        write_view(&path, 1, std::process::id() as i32);
        let frame = Board::new(path.clone(), None, false, Box::new(chars))
            .at_scale(1.)
            .poll(Mode::Circles)
            .unwrap();
        assert_eq!(frame.scale, 1.);
        assert_eq!(frame.image.height, HEIGHT as usize);
        let retina = Board::new(path, None, false, Box::new(chars))
            .poll(Mode::Circles)
            .unwrap();
        assert_eq!(retina.image.height, (HEIGHT * SCALE) as usize);
    }

    fn strip(width: f64) -> Strip {
        Strip {
            width,
            height: STRIP_HEIGHT,
            font: CHIP_FONT,
            bottom: true,
        }
    }

    fn on_strip(model: &Model, mode: Mode) -> Frame {
        render_strip(&Palette::DEFAULT, model, mode, 2., strip(400.), &chars)
    }

    // A pixel at a point of the strip drawn at scale 2.
    fn at(frame: &Frame, x: f64, y: f64) -> [u8; 4] {
        frame.image.pixel((x * 2.) as usize, (y * 2.) as usize)
    }

    fn opaque(color: [u8; 3]) -> [u8; 4] {
        [color[0], color[1], color[2], 255]
    }

    // `color` at `alpha` over the strip background.
    fn over(color: [u8; 3], alpha: f64) -> [u8; 4] {
        let below = Palette::DEFAULT.background;
        let mix = |c: usize| {
            (f64::from(color[c]) * alpha + f64::from(below[c]) * (1. - alpha)).round() as u8
        };
        [mix(0), mix(1), mix(2), 255]
    }

    fn remote(mut session: Session) -> Session {
        session.remote = true;
        session
    }

    #[test]
    fn should_fill_the_strip_with_the_background_and_a_rule_when_rendering_the_strip() {
        let frame = on_strip(&up(vec![session("a", "idle", false)]), Mode::Chips);
        assert_eq!((frame.image.width, frame.image.height), (800, 60));
        let background = opaque(Palette::DEFAULT.background);
        assert_eq!(frame.image.pixel(799, 30), background);
        // anchored at the bottom, the rule runs along the top
        assert_ne!(frame.image.pixel(799, 0), background);
        assert_eq!(frame.image.pixel(799, 59), background);
        let top = render_strip(
            &Palette::DEFAULT,
            &up(vec![]),
            Mode::Chips,
            2.,
            Strip {
                bottom: false,
                ..strip(400.)
            },
            &chars,
        );
        assert_eq!(top.image.pixel(799, 0), background);
        assert_ne!(top.image.pixel(799, 59), background);
    }

    #[test]
    fn should_glow_around_the_focused_chip_only_when_rendering_chips() {
        let model = up(vec![
            session("a", "working", true),
            session("b", "working", false),
        ]);
        let frame = on_strip(&model, Mode::Chips);
        let background = opaque(Palette::DEFAULT.background);
        let middle = STRIP_HEIGHT / 2.;
        // a point into the 3 point margin, left of each chip
        let margin = |index: usize| at(&frame, frame.segments[index].x + 2., middle);
        assert_ne!(margin(0), background);
        assert_eq!(margin(1), background);
        let none = on_strip(
            &up(vec![
                session("a", "working", false),
                session("b", "working", false),
            ]),
            Mode::Chips,
        );
        assert_eq!(at(&none, none.segments[0].x + 2., middle), background);
        // the glow fades out within the margin: the strip's edge rows barely change
        for y in [0, 59] {
            for x in 0..frame.image.width {
                let (glowing, plain) = (frame.image.pixel(x, y), none.image.pixel(x, y));
                let most = (0..4).map(|c| glowing[c].abs_diff(plain[c])).max();
                assert!(most <= Some(1), "{x},{y}: {glowing:?} {plain:?}");
            }
        }
    }

    #[test]
    fn should_fill_the_focused_chip_fully_and_rest_the_others_when_rendering_chips() {
        let model = up(vec![
            session("abcdef", "working", true),
            session("abcdef", "working", false),
        ]);
        let frame = on_strip(&model, Mode::Chips);
        let fill = Palette::DEFAULT.working.fill;
        let center = |index: usize| {
            let segment = frame.segments[index];
            at(&frame, segment.x + segment.width / 2., STRIP_HEIGHT / 2.)
        };
        assert_eq!(center(0), opaque(fill));
        assert_eq!(center(1), over(fill, STRIP_CHIP_REST));
        // the focused border is the focus color, the resting one the border color
        let edge = |index: usize| {
            let segment = frame.segments[index];
            at(
                &frame,
                segment.x + segment.width / 2.,
                STRIP_CHIP_MARGIN + 0.25,
            )
        };
        assert_eq!(edge(0)[..3], Palette::DEFAULT.working.focus);
        assert_eq!(edge(1)[..3], Palette::DEFAULT.working.border);
    }

    // An idle or attention chip's edge at rest: its border color over its fill.
    fn resting(shades: crate::bar::palette::Shades) -> [u8; 3] {
        mix(shades.fill, shades.border, STRIP_CHIP_REST_EDGE)
    }

    // The user's Waybar colors.
    fn waybar_palette() -> Palette {
        let mut palette = Palette::DEFAULT;
        for (role, colors) in [
            ("working", &["213f2e", "4d7d5e", "a6e3a1"][..]),
            ("idle", &["734819", "c8863c", "fab387"]),
            ("attention", &["6b1c1a", "c8453e", "e2574c"]),
            ("muted", &["313244", "6c7086", "a6adc8"]),
            ("background", &["11111b"]),
        ] {
            palette.set(role, colors).unwrap();
        }
        palette
    }

    fn luminance(pixel: [u8; 4]) -> f64 {
        0.2126 * f64::from(pixel[0]) + 0.7152 * f64::from(pixel[1]) + 0.0722 * f64::from(pixel[2])
    }

    // A chip's top edge and its middle, at scale 2.
    fn edge_and_fill(frame: &Frame, index: usize) -> ([u8; 4], [u8; 4]) {
        let segment = frame.segments[index];
        let x = segment.x + segment.width / 2.;
        (
            at(frame, x, STRIP_CHIP_MARGIN + 0.25),
            at(frame, x, STRIP_HEIGHT / 2.),
        )
    }

    #[test]
    fn should_make_the_focused_edge_twice_as_strong_when_the_chip_is_idle_or_attention() {
        for palette in [Palette::DEFAULT, waybar_palette()] {
            for status in ["idle", "permission"] {
                let model = up(vec![
                    session("abcdefgh", status, true),
                    session("abcdefgh", status, false),
                ]);
                let frame = render_strip(&palette, &model, Mode::Chips, 2., strip(400.), &chars);
                let contrast = |index: usize| {
                    let (edge, fill) = edge_and_fill(&frame, index);
                    (luminance(edge) - luminance(fill)).abs()
                };
                let (focused, resting) = (contrast(0), contrast(1));
                assert!(focused >= 2. * resting, "{status}: {focused} vs {resting}");
                let (edge, fill) = edge_and_fill(&frame, 0);
                let shades = palette.shades(Status::from_name(status));
                assert_eq!(
                    (edge[..3].to_vec(), fill),
                    (shades.focus.to_vec(), opaque(shades.fill))
                );
            }
        }
    }

    #[test]
    fn should_mute_every_idle_and_attention_edge_when_nothing_is_focused() {
        let palette = waybar_palette();
        let model = up(vec![
            session("abcdef", "idle", false),
            session("abcdef", "permission", false),
        ]);
        let frame = render_strip(&palette, &model, Mode::Chips, 2., strip(400.), &chars);
        assert_eq!(edge_and_fill(&frame, 0).0[..3], resting(palette.idle));
        assert_eq!(edge_and_fill(&frame, 1).0[..3], resting(palette.attention));
        // the labels keep full strength
        assert!(frame.labels.iter().all(|label| label.color[3] == 255));
    }

    #[test]
    fn should_draw_a_two_point_focus_edge_inside_the_box_when_idle_is_focused() {
        let plain = on_strip(&up(vec![session("abc", "idle", false)]), Mode::Chips);
        let focused = on_strip(&up(vec![session("abc", "idle", true)]), Mode::Chips);
        assert_eq!(plain.segments, focused.segments);
        assert_eq!(plain.labels[0].x, focused.labels[0].x);
        let segment = focused.segments[0];
        let x = segment.x + segment.width / 2.;
        let focus = Palette::DEFAULT.idle.focus;
        assert_eq!(at(&focused, x, STRIP_CHIP_MARGIN + 0.25)[..3], focus);
        assert_eq!(at(&focused, x, STRIP_CHIP_MARGIN + 1.25)[..3], focus);
        assert_ne!(at(&focused, x, STRIP_CHIP_MARGIN + 2.25)[..3], focus);
    }

    #[test]
    fn should_draw_working_and_muted_chips_as_before_when_focus_changes() {
        for (status, shades) in [
            ("working", Palette::DEFAULT.working),
            ("unknown", Palette::DEFAULT.muted),
        ] {
            let model = up(vec![
                session("abcdef", status, true),
                session("abcdef", status, false),
            ]);
            let frame = on_strip(&model, Mode::Chips);
            let pixel = |index: usize, y: f64| {
                let segment = frame.segments[index];
                at(&frame, segment.x + segment.width / 2., y)
            };
            let top = STRIP_CHIP_MARGIN;
            // a 1 point edge: the full border at rest, the focus color when focused
            assert_eq!(pixel(1, top + 0.25)[..3], shades.border, "{status}");
            assert_eq!(pixel(0, top + 0.25)[..3], shades.focus, "{status}");
            assert_ne!(pixel(0, top + 1.25)[..3], shades.focus, "{status}");
            assert_eq!(
                pixel(1, STRIP_HEIGHT / 2.),
                over(shades.fill, STRIP_CHIP_REST)
            );
            assert_eq!(pixel(0, STRIP_HEIGHT / 2.), opaque(shades.fill));
            assert!(frame.labels.iter().all(|label| label.color[3] == 255));
        }
    }

    #[test]
    fn should_keep_chip_widths_and_hits_when_focus_or_remote_changes() {
        let plain = on_strip(&up(vec![session("abc", "idle", false)]), Mode::Chips);
        let focused = on_strip(&up(vec![session("abc", "idle", true)]), Mode::Chips);
        let far = on_strip(
            &up(vec![remote(session("abc", "idle", false))]),
            Mode::Chips,
        );
        assert_eq!(plain.segments, focused.segments);
        assert_eq!(plain.segments, far.segments);
        assert_eq!(plain.labels[0].x, far.labels[0].x);
        assert_eq!(
            plain.segments[0].width,
            18. + 2. * STRIP_CHIP_MARGIN + 2. * (STRIP_CHIP_PAD + STRIP_CHIP_EDGE)
        );
        let model = up(vec![
            session("ab", "idle", false),
            session("abcdef", "working", true),
            session("a", "idle", false),
        ]);
        let frame = on_strip(&model, Mode::Chips);
        for (index, segment) in frame.segments.iter().enumerate() {
            assert_eq!(
                hit(&frame.segments, segment.x + segment.width / 2.),
                Some(index)
            );
        }
        let last = frame.segments[2];
        assert_eq!(hit(&frame.segments, last.x + last.width + 1.), None);
    }

    #[test]
    fn should_draw_a_double_border_when_a_chip_is_remote() {
        let frame = on_strip(
            &up(vec![remote(session("abcdef", "idle", false))]),
            Mode::Chips,
        );
        let shades = Palette::DEFAULT.idle;
        let x = frame.segments[0].x + frame.segments[0].width / 2.;
        let top = STRIP_CHIP_MARGIN;
        // both lines in the muted resting edge
        let edge = resting(shades);
        assert_eq!(at(&frame, x, top + 0.25)[..3], edge);
        assert_ne!(at(&frame, x, top + 1.25)[..3], edge);
        assert_eq!(at(&frame, x, top + 2.25)[..3], edge);
        assert_eq!(
            at(&frame, x, top + 4.)[..3],
            over(shades.fill, STRIP_CHIP_REST)[..3]
        );
    }

    #[test]
    fn should_draw_a_suspended_chip_faded_without_glow_when_it_is_focused() {
        let frame = on_strip(&up(vec![session("abcdef", "suspended", true)]), Mode::Chips);
        let background = opaque(Palette::DEFAULT.background);
        let segment = frame.segments[0];
        assert_eq!(at(&frame, segment.x + 2., STRIP_HEIGHT / 2.), background);
        let fill = Palette::DEFAULT.muted.fill;
        assert_eq!(
            at(&frame, segment.x + segment.width / 2., STRIP_HEIGHT / 2.),
            over(fill, STRIP_CHIP_DIM * STRIP_CHIP_REST)
        );
        let [r, g, b] = Palette::DEFAULT.muted.border;
        assert_eq!(frame.labels[0].color, [r, g, b, 102]);
    }

    #[test]
    fn should_rest_unfocused_dots_only_when_one_is_focused() {
        let edge = Palette::DEFAULT.working.border;
        let center = |frame: &Frame, index: usize| {
            let segment = frame.segments[index];
            at(frame, segment.x + segment.width / 2., STRIP_HEIGHT / 2.)
        };
        let focused = on_strip(
            &up(vec![
                session("a", "working", true),
                session("b", "working", false),
            ]),
            Mode::Circles,
        );
        assert_eq!(center(&focused, 0), opaque(edge));
        assert_eq!(center(&focused, 1), over(edge, STRIP_DOT_REST));
        let none = on_strip(
            &up(vec![
                session("a", "working", false),
                session("b", "working", false),
            ]),
            Mode::Circles,
        );
        assert_eq!(center(&none, 0), opaque(edge));
        assert_eq!(center(&none, 1), opaque(edge));
    }

    #[test]
    fn should_glow_around_the_focused_dot_only_when_rendering_circles() {
        let frame = on_strip(
            &up(vec![
                session("a", "idle", true),
                session("b", "idle", false),
            ]),
            Mode::Circles,
        );
        let background = opaque(Palette::DEFAULT.background);
        // 3 points left of each dot, inside its 7 point margin
        let beside = |index: usize| at(&frame, frame.segments[index].x + 4., STRIP_HEIGHT / 2.);
        assert_ne!(beside(0), background);
        assert_eq!(beside(1), background);
        assert_eq!(frame.segments[0].width, STRIP_DOT + 2. * STRIP_DOT_MARGIN);
        for y in [0, 59] {
            assert_eq!(frame.image.pixel(10, y), frame.image.pixel(60, y), "{y}");
        }
    }

    #[test]
    fn should_hollow_the_dot_when_the_session_is_remote() {
        let frame = on_strip(
            &up(vec![remote(session("a", "idle", false))]),
            Mode::Circles,
        );
        let segment = frame.segments[0];
        let middle = STRIP_HEIGHT / 2.;
        let x = segment.x + segment.width / 2.;
        assert_eq!(at(&frame, x, middle), opaque(Palette::DEFAULT.background));
        let ring = at(&frame, segment.x + STRIP_DOT_MARGIN + 1., middle);
        assert_eq!(ring, opaque(Palette::DEFAULT.idle.border));
    }

    #[test]
    fn should_fade_a_suspended_dot_without_glow_when_it_is_focused() {
        let frame = on_strip(&up(vec![session("a", "suspended", true)]), Mode::Circles);
        let segment = frame.segments[0];
        let middle = STRIP_HEIGHT / 2.;
        assert_eq!(
            at(&frame, segment.x + segment.width / 2., middle),
            over(Palette::DEFAULT.muted.border, STRIP_DOT_DIM)
        );
        assert_eq!(
            at(&frame, segment.x + 4., middle),
            opaque(Palette::DEFAULT.background)
        );
    }

    fn labelled(labels: &[&str]) -> Model {
        up(labels
            .iter()
            .map(|label| {
                let mut session = session(label, "idle", false);
                session.short = "x…".into();
                session
            })
            .collect())
    }

    #[test]
    fn should_show_whole_labels_when_the_strip_has_room() {
        let labels = [
            "switchboard Pre Push Email Check History",
            "fathom.nvim Plan the fold",
            "dotfiles",
            "server Deploy",
            "notes",
        ];
        let frame = render_strip(
            &Palette::DEFAULT,
            &labelled(&labels),
            Mode::Chips,
            1.,
            strip(1280.),
            &chars,
        );
        let shown: Vec<&str> = frame.labels.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(shown, labels);
    }

    #[test]
    fn should_elide_evenly_and_fit_the_row_when_ten_long_labels_do_not_fit() {
        let labels: Vec<String> = (0..10)
            .map(|i| format!("project{i} {}", "a long task name ".repeat(1 + i % 3)))
            .collect();
        let names: Vec<&str> = labels.iter().map(String::as_str).collect();
        let frame = render_strip(
            &Palette::DEFAULT,
            &labelled(&names),
            Mode::Chips,
            1.,
            strip(1280.),
            &chars,
        );
        assert!(frame.labels.iter().all(|l| l.text.ends_with('…')));
        let lengths: Vec<usize> = frame
            .labels
            .iter()
            .map(|l| l.text.chars().count())
            .collect();
        let (shortest, longest) = (lengths.iter().min().unwrap(), lengths.iter().max().unwrap());
        // a cut at a space drops the space too
        assert!(longest - shortest <= 2, "{lengths:?}");
        let last = frame.segments[9];
        assert!(last.x + last.width <= 1280., "{}", last.x + last.width);
    }

    #[test]
    fn should_keep_three_characters_when_the_strip_is_too_narrow() {
        let fitted = fit_measured(&["abcdefgh".to_owned(), "ab".to_owned()], 10., 24., &chars);
        assert_eq!(fitted, ["abc…", "ab"]);
        assert_eq!(fit_measured(&[], 0., 24., &chars), Vec::<String>::new());
    }

    #[test]
    fn should_fit_the_chip_font_in_the_bar_height_when_the_font_size_grows() {
        assert_eq!(bar_height(12.), STRIP_HEIGHT);
        assert_eq!(bar_height(16.), 35.);
        assert_eq!(bar_height(20.), 40.);
        assert_eq!(bar_height(8.), STRIP_HEIGHT);
        assert_eq!(chip_height(12.), 24.);
        for size in [8., 12., 15., 16., 20., 32.] {
            let chip = chip_height(size);
            assert!(
                chip >= size + 2. * (STRIP_CHIP_PAD_Y + STRIP_CHIP_EDGE),
                "{size}"
            );
            assert!(bar_height(size) >= chip + 2. * STRIP_CHIP_MARGIN, "{size}");
        }
    }

    fn sized(model: &Model, mode: Mode, font: f64) -> Frame {
        let strip = Strip {
            height: bar_height(font),
            font,
            ..strip(400.)
        };
        render_strip(&Palette::DEFAULT, model, mode, 2., strip, &chars)
    }

    #[test]
    fn should_center_the_taller_chip_in_the_taller_bar_when_the_font_size_is_set() {
        let model = up(vec![session("abcdef", "idle", false)]);
        let frame = sized(&model, Mode::Chips, 20.);
        assert_eq!(frame.image.height, 80);
        let background = opaque(Palette::DEFAULT.background);
        let x = frame.segments[0].x + frame.segments[0].width / 2.;
        // 40 point bar, 34 point chip: 3 points above and below
        assert_eq!(at(&frame, x, 2.5), background);
        let edge = resting(Palette::DEFAULT.idle);
        assert_eq!(at(&frame, x, 3.25)[..3], edge);
        assert_eq!(at(&frame, x, 36.75)[..3], edge);
        assert_eq!(at(&frame, x, 37.5), background);
    }

    #[test]
    fn should_keep_dots_centered_when_the_font_size_grows_the_bar() {
        let model = up(vec![session("a", "idle", false)]);
        let frame = sized(&model, Mode::Circles, 20.);
        assert_eq!(frame.image.height, 80);
        let segment = frame.segments[0];
        assert_eq!(segment.width, STRIP_DOT + 2. * STRIP_DOT_MARGIN);
        let x = segment.x + segment.width / 2.;
        let edge = opaque(Palette::DEFAULT.idle.border);
        let background = opaque(Palette::DEFAULT.background);
        // the 10 point dot spans 15 to 25 of the 40 point bar
        assert_eq!(at(&frame, x, 15.5), edge);
        assert_eq!(at(&frame, x, 24.25), edge);
        assert_eq!(at(&frame, x, 14.5), background);
        assert_eq!(at(&frame, x, 25.5), background);
    }

    #[test]
    fn should_center_the_row_in_the_strip_when_it_fits() {
        let model = up(vec![
            session("ab", "idle", false),
            session("abcdef", "working", true),
        ]);
        let frame = render_strip(
            &Palette::DEFAULT,
            &model,
            Mode::Chips,
            1.,
            strip(1920.),
            &chars,
        );
        // 36 and 60 points of chips, centered in 1920
        let row: f64 = frame.segments.iter().map(|s| s.width).sum();
        assert_eq!(row, 96.);
        assert_eq!(frame.segments[0].x, 912.);
        assert_eq!(frame.segments[1].x, 948.);
        assert_eq!(
            frame.labels[0].x,
            912. + STRIP_CHIP_MARGIN + STRIP_CHIP_EDGE + STRIP_CHIP_PAD
        );
        let second = frame.segments[1];
        assert_eq!(hit(&frame.segments, second.x + second.width / 2.), Some(1));
        for x in [0., 10., 911.] {
            assert_eq!(hit(&frame.segments, x), None, "{x}");
        }
        // the left margin is bare strip, the chip starts at the offset
        let background = opaque(Palette::DEFAULT.background);
        assert_eq!(frame.image.pixel(10, 15), background);
        assert_eq!(
            frame.image.pixel(915, 15)[..3],
            resting(Palette::DEFAULT.idle)
        );
        let dots = render_strip(
            &Palette::DEFAULT,
            &model,
            Mode::Circles,
            1.,
            strip(1920.),
            &chars,
        );
        assert_eq!(dots.segments[0].x, 936.);
    }

    #[test]
    fn should_round_the_offset_to_whole_pixels_and_start_at_zero_when_the_row_is_too_wide() {
        assert_eq!(center_offset(1920., 97., 1.), 912.);
        let fractional = center_offset(1280., 97., 1.5);
        let pixels = fractional * 1.5;
        assert!((pixels - pixels.round()).abs() < 1e-9, "{pixels}");
        assert!((fractional - 591.5).abs() <= 0.5, "{fractional}");
        assert_eq!(center_offset(100., 150., 1.), 0.);
        assert_eq!(center_offset(100., 100., 2.), 0.);
        // ten chips cannot shrink below 100 points, so the row overflows
        let model = up((0..10).map(|_| session("abcdef", "idle", false)).collect());
        let wide = render_strip(
            &Palette::DEFAULT,
            &model,
            Mode::Chips,
            1.,
            strip(100.),
            &chars,
        );
        let row: f64 = wide.segments.iter().map(|s| s.width).sum();
        assert!(row > 100., "{row}");
        assert_eq!(wide.segments[0].x, 0.);
    }

    #[test]
    fn should_give_the_drawn_box_inside_the_segment_when_asked_for_a_strip_box() {
        let segment = Segment {
            x: 100.,
            width: 60.,
        };
        assert_eq!(
            strip_box(Mode::Chips, segment),
            Segment {
                x: 103.,
                width: 54.
            }
        );
        assert_eq!(
            strip_box(
                Mode::Circles,
                Segment {
                    x: 100.,
                    width: 24.
                }
            ),
            Segment {
                x: 107.,
                width: 10.
            }
        );
        assert_eq!(
            strip_box(Mode::Chips, Segment { x: 0., width: 2. }).width,
            0.
        );
    }

    // What `unchanged_tones` drew at 25dbf46, before idle and attention edges changed.
    const FINGERPRINT_25DBF46: u64 = 0xa155_bae7_1096_2dcc;

    // FNV-1a over the frames' pixels.
    fn fingerprint(frames: &[Frame]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for frame in frames {
            for &byte in &frame.image.rgba {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        hash
    }

    // Working and muted chips, local and remote, with each focus state, at three scales.
    fn unchanged_tones() -> Vec<Frame> {
        let mut frames = Vec::new();
        for status in ["working", "unknown"] {
            for focused in [None, Some(0), Some(2)] {
                let model = up(vec![
                    session("switchboard Pre Push", status, focused == Some(0)),
                    session("abc", status, false),
                    remote(session("fathom.nvim", status, focused == Some(2))),
                ]);
                for scale in [1., 1.5, 2.] {
                    frames.push(render_strip(
                        &Palette::DEFAULT,
                        &model,
                        Mode::Chips,
                        scale,
                        strip(400.),
                        &chars,
                    ));
                }
            }
        }
        frames
    }

    #[test]
    fn should_draw_working_and_muted_chips_pixel_for_pixel_as_at_25dbf46() {
        let frames = unchanged_tones();
        assert_eq!(fingerprint(&frames), FINGERPRINT_25DBF46);
    }

    #[test]
    fn should_prefer_wayland_when_both_displays_are_set() {
        assert_eq!(host(Some("wayland-1"), Some(":0")), Some(Host::Wayland));
        assert_eq!(host(Some("wayland-1"), None), Some(Host::Wayland));
    }

    #[test]
    fn should_pick_x11_when_only_display_is_set() {
        assert_eq!(host(None, Some(":0")), Some(Host::X11));
        assert_eq!(host(Some(""), Some(":1")), Some(Host::X11));
    }

    #[test]
    fn should_pick_no_host_when_neither_display_is_set() {
        assert_eq!(host(None, None), None);
        assert_eq!(host(Some(""), Some("")), None);
    }

    fn wired(
        name: &str,
        dashboard: Option<&str>,
    ) -> (Poll, Act, mpsc::Receiver<String>, Rc<RefCell<Vec<String>>>) {
        let path = scratch(name);
        write_view(&path, 1, std::process::id() as i32);
        let board = Board::new(path, None, dashboard.is_some(), Box::new(chars));
        let (commands, sent) = mpsc::sync_channel(1);
        let opened = Rc::new(RefCell::new(Vec::new()));
        let log = opened.clone();
        let (poll, act) = wire(
            board,
            commands,
            dashboard.map(|a| a.parse().unwrap()),
            move |url| {
                log.borrow_mut().push(url.to_string());
                Ok(())
            },
        );
        (poll, act, sent, opened)
    }

    #[test]
    fn should_poll_the_board_when_wired() {
        let (mut poll, ..) = wired("wire-poll", None);
        assert_eq!(poll().expect("first frame").segments.len(), 1);
        assert!(poll().is_none());
    }

    #[test]
    fn should_send_the_command_when_acting_on_focus_or_attention() {
        let (_poll, act, sent, opened) = wired("wire-act", None);
        act(Action::Focus("sel-a".into()));
        assert_eq!(sent.try_recv().unwrap(), "focus sel-a");
        act(Action::Attention);
        assert_eq!(sent.try_recv().unwrap(), "attention");
        assert!(opened.borrow().is_empty());
    }

    #[test]
    fn should_drop_the_command_when_one_is_already_waiting() {
        let (_poll, act, sent, _) = wired("wire-full", None);
        act(Action::Attention);
        act(Action::Focus("sel-a".into()));
        assert_eq!(sent.try_recv().unwrap(), "attention");
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn should_open_the_dashboard_only_when_it_has_an_address() {
        let (_poll, act, sent, opened) = wired("wire-open", Some("127.0.0.1:8787"));
        act(Action::Dashboard);
        assert_eq!(*opened.borrow(), ["http://127.0.0.1:8787"]);
        assert!(sent.try_recv().is_err());
        let (_poll, act, _sent, opened) = wired("wire-closed", None);
        act(Action::Dashboard);
        assert!(opened.borrow().is_empty());
    }
}
