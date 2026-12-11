//! The board on Wayland: one wlr-layer-shell surface whose buffer is the rendered
//! frame, with fontdue for the chip labels.

use super::{
    Act, Action, Board, CHIP_FONT, Entry, Frame, Image, Item, Label, Model, Poll, SCALE, Shape,
    Strip, bar_height, cover,
    glyphs::{blend, draw_labels, load_bold_font, load_font, text_width},
    hit, render_strip, strip_box, wire,
};
use crate::bar::{
    card::{Card, Ink, Part},
    palette::{self as colors, Palette, Style},
};
use crate::{config, keys, model::status::Status};
use fontdue::Font;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_dispatch2, delegate_registry,
    dispatch2::Dispatch2,
    error::GlobalError,
    globals::{GlobalData, ProvidesBoundGlobal},
    output::{OutputHandler, OutputState},
    reexports::{
        client::{
            Connection, QueueHandle,
            backend::WaylandError,
            globals::registry_queue_init,
            protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
        },
        protocols::{
            wp::{
                fractional_scale::v1::client::{
                    wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
                    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
                },
                viewporter::client::{
                    wp_viewport::{self, WpViewport},
                    wp_viewporter::{self, WpViewporter},
                },
            },
            xdg::shell::client::{xdg_positioner, xdg_wm_base::XdgWmBase},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            XdgPositioner,
            popup::{Popup, PopupConfigure, PopupHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::{
    io,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

// From linux/input-event-codes.h.
const BUTTON_LEFT: u32 = 0x110;
const BUTTON_RIGHT: u32 = 0x111;
// One wheel notch in `axis_value120` units.
const NOTCH: i32 = 120;
const REFRESH: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 250_000_000,
};
// Popup sizes, in points.
const ROW: f64 = 22.;
const RULE: f64 = 9.;
const PAD_X: f64 = 10.;
const PAD_Y: f64 = 5.;
const DOT: f64 = 9.;
const POPUP_RADIUS: f64 = 6.;
const MENU_MIN: f64 = 140.;
const POPUP_MAX: f64 = 360.;
const POPUP_GAP: i32 = 4;
// Text alpha of a disabled menu item.
const DISABLED: u8 = 102;
// The hover card, after the Waybar tooltip style.
const CARD_BACKGROUND: [u8; 3] = [0x1e, 0x1e, 0x2e];
const CARD_BORDER: [u8; 3] = [0x45, 0x47, 0x5a];
const CARD_TEXT: [u8; 3] = [0xcd, 0xd6, 0xf4];
const CARD_RADIUS: f64 = 8.;
const CARD_PAD_X: f64 = 14.;
const CARD_PAD_Y: f64 = 10.;
// Font sizes as parts of the chip font.
const CARD_CAPS: f64 = 0.82;
const CARD_PATH: f64 = 0.85;
const CARD_STATUS: f64 = 0.92;
const CARD_TITLE: f64 = 1.08;
const CARD_FACTS: f64 = 0.85;
// Letter spacing of the capitals, in ems of their size.
const CARD_CAPS_SPACING: f64 = 0.06;
// Line height in chip fonts, and the space between the header and the title.
const CARD_LEADING: f64 = 1.4;
const CARD_GROUP_GAP: f64 = 4.;
// The longest directory, and the widest card, in characters of chip text.
const CARD_PATH_CHARS: usize = 36;
const CARD_MAX_CHARS: f64 = 60.;
const CARD_GAP: i32 = 8;
// How long to wait before showing the bar again on an output whose surface the
// compositor closed.
const REOPEN: Duration = Duration::from_secs(2);

// Draw one label centered in the band `(top, height)`, in points.
fn draw_text(
    image: &mut Image,
    label: &Label,
    band: (f64, f64),
    size: f64,
    spacing: f64,
    scale: f64,
    font: &Font,
) {
    let px = (size * scale) as f32;
    let spacing = spacing * scale;
    let Some(line) = font.horizontal_line_metrics(px) else {
        return;
    };
    let center = (band.0 + band.1 / 2.) * scale;
    let baseline = (center + f64::from(line.ascent + line.descent) / 2.).round() as i64;
    let mut pen = label.x * scale;
    for character in label.text.chars() {
        // Many sans fonts lack the status dot; draw one in its place.
        if character == '●' && font.lookup_glyph_index(character) == 0 {
            let [r, g, b, a] = label.color;
            let advance = f64::from(font.metrics(character, px).advance_width);
            let side = (f64::from(px) * 0.6).min(advance * 0.8);
            let rect = [pen + (advance - side) / 2., center - side / 2., side, side];
            let alpha = f64::from(a) / 255.;
            image.shade(rect, side / 2., 0., [r, g, b], |d| alpha * cover(d, 0.));
            pen += advance + spacing;
            continue;
        }
        let (metrics, coverage) = font.rasterize(character, px);
        let left = pen.round() as i64 + i64::from(metrics.xmin);
        let top = baseline - i64::from(metrics.ymin) - metrics.height as i64;
        blend(image, left, top, metrics.width, &coverage, label.color);
        pen += f64::from(metrics.advance_width) + spacing;
    }
}

// The image as `wl_shm` ARGB8888, padded with clear pixels to a multiple of
// `scale` each way, since a buffer must be a whole number of surface units.
fn argb(image: &Image, scale: usize, size: (u32, u32)) -> (usize, usize, Vec<u8>) {
    let width = size.0 as usize * scale;
    let height = size.1 as usize * scale;
    argb_fitted(image, width, height)
}

// The image as ARGB8888 of exactly `width` by `height`, cut or padded with clear pixels.
fn argb_fitted(image: &Image, width: usize, height: usize) -> (usize, usize, Vec<u8>) {
    let mut bytes = vec![0; width * height * 4];
    for y in 0..image.height.min(height) {
        for x in 0..image.width.min(width) {
            let [r, g, b, a] = image.pixel(x, y);
            let at = (y * width + x) * 4;
            bytes[at..at + 4].copy_from_slice(&u32::from_be_bytes([a, r, g, b]).to_ne_bytes());
        }
    }
    (width, height, bytes)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Scale {
    Whole(u32),
    // In 120ths, from wp_fractional_scale_v1.
    Fraction(u32),
}

impl Scale {
    fn factor(self) -> f64 {
        match self {
            Scale::Whole(n) => f64::from(n.max(1)),
            Scale::Fraction(0) => 1.,
            Scale::Fraction(n) => f64::from(n) / 120.,
        }
    }
}

// The buffer for an image drawn at `scale` on a surface `size` units big. A
// fractional buffer is shown through a viewport at `size`.
fn pixels(image: &Image, scale: Scale, size: (u32, u32)) -> (usize, usize, Vec<u8>) {
    match scale {
        Scale::Whole(n) => argb(image, n.max(1) as usize, size),
        Scale::Fraction(_) => {
            let factor = scale.factor();
            let width = (f64::from(size.0) * factor).ceil() as usize;
            let height = (f64::from(size.1) * factor).ceil() as usize;
            argb_fitted(image, width, height)
        }
    }
}

// The surface size of a polled frame, which is drawn at a whole scale.
fn logical(frame: &Frame, zoom: f64) -> (u32, u32) {
    (
        (frame.width_points() * zoom).ceil() as u32,
        (frame.height_points() * zoom).ceil() as u32,
    )
}

// A popup's surface size for its sheet times `zoom`.
fn popup_size(sheet: &Sheet, zoom: f64) -> (u32, u32) {
    (
        (sheet.width * zoom).ceil() as u32,
        (sheet.height * zoom).ceil() as u32,
    )
}

// The configured size, with what was asked or the row's own width for a side left at 0.
fn surface_size(configured: (u32, u32), asked: (u32, u32), row: (u32, u32)) -> (u32, u32) {
    let pick = |given: u32, fallback: u32| if given == 0 { fallback } else { given };
    (
        pick(configured.0, pick(asked.0, row.0)),
        pick(configured.1, asked.1),
    )
}

// A length in surface units times `zoom`, rounded.
fn zoomed(units: i32, zoom: f64) -> i32 {
    (f64::from(units) * zoom).round() as i32
}

// The strip's height in surface units for `font`-point labels.
fn strip_height(zoom: f64, font: f64) -> u32 {
    (bar_height(font) * zoom - 1e-6).ceil() as u32
}

// The board for one surface, drawn at that surface's scale.
fn paint_board(
    frame: &Frame,
    palette: &Palette,
    scale: Scale,
    zoom: f64,
    strip: Strip,
    font: &Font,
) -> Frame {
    let factor = scale.factor() * zoom;
    let mut drawn = render_strip(palette, &frame.model, frame.mode, factor, strip, &|text| {
        text_width(font, text, strip.font)
    });
    draw_labels(&mut drawn.image, &drawn.labels, factor, strip.font, font);
    drawn
}

#[derive(Debug, PartialEq)]
enum Click {
    Act(Action),
    Menu,
}

// What a button press at `x`, in surface units, does.
fn press(frame: &Frame, x: f64, zoom: f64, button: u32) -> Option<Click> {
    match button {
        BUTTON_LEFT => Some(Click::Act(Action::Focus(
            frame.targets.get(hit(&frame.segments, x / zoom)?)?.clone(),
        ))),
        BUTTON_RIGHT => Some(Click::Menu),
        _ => None,
    }
}

// The segment and card of the session under `x`.
fn card_at(frame: &Frame, x: f64, zoom: f64) -> Option<(usize, Card)> {
    let index = hit(&frame.segments, x / zoom)?;
    let selector = frame.targets.get(index)?;
    let session = frame
        .model
        .sessions
        .iter()
        .find(|session| &session.selector == selector)?;
    (!session.card.lines.is_empty()).then(|| (index, session.card.clone()))
}

// Whether the outputs named in the config include this one.
fn wants(chosen: &[String], name: Option<&str>) -> bool {
    chosen
        .iter()
        .any(|choice| choice == "all" || Some(choice.as_str()) == name)
}

// The config's output names that matched none of `found`, as a warning.
fn unmatched(chosen: &[String], found: &[Option<String>]) -> Option<String> {
    if chosen.is_empty() || found.iter().any(|name| wants(chosen, name.as_deref())) {
        return None;
    }
    let names: Vec<&str> = found.iter().flatten().map(String::as_str).collect();
    let here = if names.is_empty() {
        "none with a name".to_owned()
    } else {
        names.join(", ")
    };
    Some(format!(
        "switchboard ui: no output matches board-output {}; outputs here: {here}",
        chosen.join(", ")
    ))
}

#[derive(Debug, PartialEq)]
enum AfterClose {
    ReopenAny,
    Reopen,
    Forget,
}

// Whether to open the compositor's own panel again: a while after it was
// closed, once no panel is open and there is an output to put it on.
fn reopen_any_due(closed_at: Option<Instant>, now: Instant, open: bool, outputs: bool) -> bool {
    closed_at.is_some_and(|at| now.duration_since(at) >= REOPEN) && !open && outputs
}

// What to do when the compositor closes a panel.
fn after_close(chosen: &[String], output_present: bool) -> AfterClose {
    match (chosen.is_empty(), output_present) {
        (true, _) => AfterClose::ReopenAny,
        (false, true) => AfterClose::Reopen,
        (false, false) => AfterClose::Forget,
    }
}

// The menu entries the Board built, with dots in this palette.
fn recolor(entries: &[Entry], model: &Model, palette: &Palette) -> Vec<Entry> {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Item(item @ Item { dot: Some(_), .. }) => {
                let Some(Action::Focus(selector)) = &item.action else {
                    return entry.clone();
                };
                let Some(session) = model.sessions.iter().find(|s| &s.selector == selector) else {
                    return entry.clone();
                };
                Entry::Item(Item {
                    dot: Some(palette.style(session.status, session.focused)),
                    ..item.clone()
                })
            }
            _ => entry.clone(),
        })
        .collect()
}

#[derive(Debug, PartialEq)]
enum MenuChange {
    Keep,
    Swap,
    Close,
}

// What an open menu does when a new frame brings `fresh`. A popup keeps the size
// it opened with, so a menu that changes size closes.
fn menu_change(shown: &Sheet, fresh: &Sheet) -> MenuChange {
    if shown == fresh {
        return MenuChange::Keep;
    }
    if shown.width == fresh.width && shown.height == fresh.height {
        return MenuChange::Swap;
    }
    MenuChange::Close
}

pub(super) fn palette(colors: &[(String, Vec<String>)]) -> io::Result<Palette> {
    let mut palette = Palette::DEFAULT;
    for (role, values) in colors {
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        palette
            .set(role, &values)
            .map_err(|error| io::Error::other(format!("config: board-color {role}: {error}")))?;
    }
    Ok(palette)
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    top: f64,
    height: f64,
    label: Option<Label>,
    dot: Option<Style>,
    action: Option<Action>,
    rule: bool,
    // The font size, and the letter spacing, in points.
    size: f64,
    spacing: f64,
    bold: bool,
}

// A popup's rows, in points.
#[derive(Debug, Clone, PartialEq)]
struct Sheet {
    width: f64,
    height: f64,
    rows: Vec<Row>,
    background: [u8; 3],
    border: [u8; 3],
    radius: f64,
}

// `text` cut with an ellipsis to fit in `max` points.
fn elide(text: &str, max: f64, measure: &dyn Fn(&str) -> f64) -> String {
    if measure(text) <= max {
        return text.to_owned();
    }
    let mut kept: String = text.to_owned();
    while kept.pop().is_some() {
        let cut = format!("{}…", kept.trim_end());
        if measure(&cut) <= max {
            return cut;
        }
    }
    String::new()
}

// `text` cut from the left with an ellipsis to fit in `max` points, at a `/` when
// one fits.
fn elide_left(text: &str, max: f64, measure: &dyn Fn(&str) -> f64) -> String {
    if measure(text) <= max {
        return text.to_owned();
    }
    for (at, _) in text.match_indices('/').filter(|(at, _)| *at > 0) {
        let cut = format!("…{}", &text[at..]);
        if measure(&cut) <= max {
            return cut;
        }
    }
    let chars: Vec<char> = text.chars().collect();
    for start in 1..chars.len() {
        let cut: String = std::iter::once('…')
            .chain(chars[start..].iter().copied())
            .collect();
        if measure(&cut) <= max {
            return cut;
        }
    }
    String::new()
}

// `text` cut from the left to at most `count` characters, at a `/` when one fits.
fn shorten_left(text: &str, count: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= count {
        return text.to_owned();
    }
    let tail: String = chars[chars.len() + 1 - count..].iter().collect();
    let cut = tail.find('/').map_or(tail.as_str(), |at| &tail[at..]);
    format!("…{cut}")
}

// The hover card: the project and directory, the status, the title in front, and the
// facts below. `font` is the chip font and `measure` gives widths at it, bold or not;
// the card is no narrower than `min` and no wider than `max` points.
fn card_sheet(
    card: &Card,
    min: f64,
    max: f64,
    font: f64,
    measure: &dyn Fn(&str, bool) -> f64,
) -> Sheet {
    let average = measure("abcdefghijklmnopqrstuvwxyz", false) / 26.;
    let max = max
        .min(CARD_MAX_CHARS * average + 2. * CARD_PAD_X)
        .floor()
        .max(2. * CARD_PAD_X);
    let room = max - 2. * CARD_PAD_X;
    let muted = colors::hex(colors::colour(Status::Unknown)).unwrap_or(CARD_TEXT);
    let height = CARD_LEADING * font;
    let mut top = CARD_PAD_Y;
    let mut width: f64 = 0.;
    let mut rows = Vec::new();
    let mut header = false;
    for line in &card.lines {
        let grouped = matches!(line.part, Part::Header | Part::Status);
        if header && !grouped {
            top += CARD_GROUP_GAP;
            header = false;
        }
        header |= grouped;
        let mut x = CARD_PAD_X;
        for span in &line.spans {
            let (part, bold) = match line.part {
                Part::Header if span.caps => (CARD_CAPS, false),
                Part::Header => (CARD_PATH, false),
                Part::Status => (CARD_STATUS, false),
                Part::Title => (CARD_TITLE, true),
                Part::Facts => (CARD_FACTS, false),
            };
            let size = font * part;
            let spacing = if span.caps {
                CARD_CAPS_SPACING * size
            } else {
                0.
            };
            let sized =
                |text: &str| measure(text, bold) * part + spacing * text.chars().count() as f64;
            let left = room - (x - CARD_PAD_X);
            let directory = line.part == Part::Header && !span.caps && !span.text.trim().is_empty();
            let text = match (span.caps, directory) {
                (true, _) => elide(&span.text.to_uppercase(), left, &sized),
                (false, true) => {
                    elide_left(&shorten_left(&span.text, CARD_PATH_CHARS), left, &sized)
                }
                (false, false) => elide(&span.text, left, &sized),
            };
            let [r, g, b] = match (line.part, span.ink) {
                (Part::Header, _) => muted,
                (_, Ink::Plain) => CARD_TEXT,
                (_, Ink::Color(hex)) => colors::hex(hex).unwrap_or(CARD_TEXT),
            };
            let advance = sized(&text);
            rows.push(Row {
                top,
                height,
                label: Some(Label {
                    x,
                    text,
                    color: [r, g, b, 255],
                }),
                dot: None,
                action: None,
                rule: false,
                size,
                spacing,
                bold,
            });
            x += advance;
        }
        width = width.max(x - CARD_PAD_X);
        top += height;
    }
    Sheet {
        width: (width + 2. * CARD_PAD_X).ceil().max(min.ceil()).min(max),
        height: (top + CARD_PAD_Y).ceil(),
        rows,
        background: CARD_BACKGROUND,
        border: CARD_BORDER,
        radius: CARD_RADIUS,
    }
}

fn menu_sheet(
    entries: &[Entry],
    palette: &Palette,
    font: f64,
    measure: &dyn Fn(&str) -> f64,
) -> Sheet {
    let [r, g, b] = palette.text;
    let dots = entries
        .iter()
        .any(|entry| matches!(entry, Entry::Item(Item { dot: Some(_), .. })));
    let text_x = if dots { PAD_X + DOT + 7. } else { PAD_X };
    let mut top = PAD_Y;
    let mut width = MENU_MIN;
    let mut rows = Vec::new();
    for entry in entries {
        let row = match entry {
            Entry::Separator => Row {
                top,
                height: RULE,
                label: None,
                dot: None,
                action: None,
                rule: true,
                size: font,
                spacing: 0.,
                bold: false,
            },
            Entry::Item(item) => {
                let title = elide(&item.title, POPUP_MAX - text_x - PAD_X, measure);
                width = width.max(text_x + measure(&title) + PAD_X);
                let alpha = if item.action.is_some() { 255 } else { DISABLED };
                Row {
                    top,
                    height: ROW * font / CHIP_FONT,
                    label: Some(Label {
                        x: text_x,
                        text: title,
                        color: [r, g, b, alpha],
                    }),
                    dot: item.dot,
                    action: item.action.clone(),
                    rule: false,
                    size: font,
                    spacing: 0.,
                    bold: false,
                }
            }
        };
        top += row.height;
        rows.push(row);
    }
    Sheet {
        width: width.ceil(),
        height: (top + PAD_Y).ceil(),
        rows,
        background: palette.background,
        border: palette.muted.border,
        radius: POPUP_RADIUS,
    }
}

// The row with an action at `y`, in points.
fn sheet_hit(sheet: &Sheet, y: f64) -> Option<usize> {
    sheet
        .rows
        .iter()
        .position(|row| row.action.is_some() && y >= row.top && y < row.top + row.height)
}

// The sheet's background, rules, dots and the highlight under the pointer; no text.
fn paint_sheet(sheet: &Sheet, palette: &Palette, scale: f64, hover: Option<usize>) -> Image {
    let mut image = Image::new(
        (sheet.width * scale).ceil() as usize,
        (sheet.height * scale).ceil() as usize,
    );
    let flat = |color: [u8; 3]| Style {
        fill: color,
        border: color,
    };
    image.draw(&Shape {
        x: 0.,
        y: 0.,
        width: sheet.width * scale,
        height: sheet.height * scale,
        radius: sheet.radius * scale,
        border: scale,
        style: Style {
            fill: sheet.background,
            border: sheet.border,
        },
        opacity: 1.,
    });
    for (index, row) in sheet.rows.iter().enumerate() {
        if hover == Some(index) && row.action.is_some() {
            image.draw(&Shape {
                x: 3. * scale,
                y: row.top * scale,
                width: (sheet.width - 6.) * scale,
                height: row.height * scale,
                radius: 4. * scale,
                border: 0.,
                style: flat(palette.muted.fill),
                opacity: 1.,
            });
        }
        if row.rule {
            image.draw(&Shape {
                x: PAD_X * scale,
                y: (row.top + row.height / 2. - 0.5) * scale,
                width: (sheet.width - 2. * PAD_X) * scale,
                height: scale,
                radius: 0.,
                border: 0.,
                style: flat(palette.muted.border),
                opacity: 1.,
            });
        }
        if let Some(style) = row.dot {
            image.draw(&Shape {
                x: PAD_X * scale,
                y: (row.top + (row.height - DOT) / 2.) * scale,
                width: DOT * scale,
                height: DOT * scale,
                radius: DOT / 2. * scale,
                border: 1.5 * scale,
                style,
                opacity: 1.,
            });
        }
    }
    image
}

fn paint_popup(
    sheet: &Sheet,
    palette: &Palette,
    scale: f64,
    hover: Option<usize>,
    font: &Font,
    bold: Option<&Font>,
) -> Image {
    let mut image = paint_sheet(sheet, palette, scale, hover);
    for row in &sheet.rows {
        if let Some(label) = &row.label {
            let face = match (row.bold, bold) {
                (true, Some(bold)) => bold,
                _ => font,
            };
            draw_text(
                &mut image,
                label,
                (row.top, row.height),
                row.size,
                row.spacing,
                scale,
                face,
            );
        }
    }
    image
}

// The positioner's anchor rectangle for a span of the bar, in surface units.
fn anchor_rect(x: f64, width: f64, height: u32) -> (i32, i32, i32, i32) {
    let left = if x.is_finite() { x.floor() as i32 } else { 0 };
    let width = if width.is_finite() {
        width.ceil() as i32
    } else {
        1
    };
    (left, 0, width.max(1), (height as i32).max(1))
}

// Add `moved` to the wheel and take the command for the whole notches in it.
fn scroll(wheel: &mut i32, moved: i32) -> Option<&'static str> {
    *wheel += moved;
    let notches = *wheel / NOTCH;
    *wheel %= NOTCH;
    match notches {
        0 => None,
        1.. => Some("next"),
        _ => Some("prev"),
    }
}

fn anchor() -> Anchor {
    match std::env::var("SWITCHBOARD_BOARD_ANCHOR").as_deref() {
        Ok("bottom") => Anchor::BOTTOM,
        _ => Anchor::TOP,
    }
}

struct Panel {
    layer: LayerSurface,
    output: Option<wl_output::WlOutput>,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    scale: Scale,
    // The surface size last asked for; a buffer waits for its configure.
    asked: (u32, u32),
    waiting: bool,
    // The size the compositor gave, in surface units.
    size: (u32, u32),
    // What the panel shows, for hit-testing.
    shown: Option<Frame>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(fractional) = self.fractional.take() {
            fractional.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Card { index: usize, card: Card },
    Menu,
}

struct Open {
    popup: Popup,
    viewport: Option<WpViewport>,
    parent: wl_surface::WlSurface,
    shown: Shown,
    sheet: Sheet,
    scale: Scale,
    hover: Option<usize>,
    configured: bool,
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
    }
}

// Put the image on the surface as a new buffer; the caller commits.
fn attach(
    pool: &mut SlotPool,
    surface: &wl_surface::WlSurface,
    viewport: Option<&WpViewport>,
    scale: Scale,
    size: (u32, u32),
    image: &Image,
) -> bool {
    let (width, height, bytes) = pixels(image, scale, size);
    let made = pool.create_buffer(
        width as i32,
        height as i32,
        width as i32 * 4,
        wl_shm::Format::Argb8888,
    );
    let Ok((buffer, canvas)) = made else {
        eprintln!("switchboard ui: no buffer for a {width}x{height} frame");
        return false;
    };
    canvas[..bytes.len()].copy_from_slice(&bytes);
    if buffer.attach_to(surface).is_err() {
        return false;
    }
    match (scale, viewport) {
        (Scale::Fraction(_), Some(viewport)) => {
            surface.set_buffer_scale(1);
            viewport.set_destination(size.0 as i32, size.1 as i32);
        }
        (scale, viewport) => {
            if let Some(viewport) = viewport {
                viewport.set_destination(-1, -1);
            }
            surface.set_buffer_scale(scale.factor() as i32);
        }
    }
    surface.damage_buffer(0, 0, width as i32, height as i32);
    true
}

struct Bar {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    compositor: CompositorState,
    shell: LayerShell,
    xdg: Option<WmBase>,
    viewporter: Option<WpViewporter>,
    fractions: Option<WpFractionalScaleManagerV1>,
    edge: Anchor,
    // The configured board-scale.
    zoom: f64,
    // The configured board-font-size.
    font_size: f64,
    // Output names from the config; empty leaves the choice to the compositor.
    chosen: Vec<String>,
    panels: Vec<Panel>,
    // Outputs whose panel the compositor closed, and when.
    reopen: Vec<(wl_output::WlOutput, Instant)>,
    // When the compositor closed the panel it placed itself.
    reopen_any: Option<Instant>,
    pointer: Option<wl_pointer::WlPointer>,
    seat: Option<wl_seat::WlSeat>,
    font: Rc<Font>,
    // A heavier face for the card's title, when the system has one.
    bold: Option<Rc<Font>>,
    palette: Palette,
    poll: Poll,
    act: Act,
    commands: mpsc::SyncSender<String>,
    frame: Option<Frame>,
    open: Option<Open>,
    // The panel under the pointer and the pointer's x there.
    hover: Option<(wl_surface::WlSurface, f64)>,
    wheel: i32,
}

impl Bar {
    fn panel_at(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.panels
            .iter()
            .position(|panel| panel.layer.wl_surface() == surface)
    }

    fn add_panel(&mut self, qh: &QueueHandle<Self>, output: Option<wl_output::WlOutput>) {
        let layer = self.shell.create_layer_surface(
            qh,
            self.compositor.create_surface(qh),
            Layer::Top,
            Some("switchboard"),
            output.as_ref(),
        );
        layer.set_anchor(self.edge | Anchor::LEFT | Anchor::RIGHT);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let (fractional, viewport) = match (&self.fractions, &self.viewporter) {
            (Some(fractions), Some(viewporter)) => (
                Some(fractions.get_fractional_scale(layer.wl_surface(), qh, Global)),
                Some(viewporter.get_viewport(layer.wl_surface(), qh, Global)),
            ),
            _ => (None, None),
        };
        let whole = output
            .as_ref()
            .and_then(|output| self.outputs.info(output))
            .map_or(SCALE as u32, |info| info.scale_factor.max(1) as u32);
        self.panels.push(Panel {
            layer,
            output,
            viewport,
            fractional,
            scale: Scale::Whole(whole),
            asked: (0, 0),
            waiting: false,
            size: (0, 0),
            shown: None,
        });
        self.present(self.panels.len() - 1);
    }

    fn remove_panel(&mut self, index: usize) {
        let panel = self.panels.remove(index);
        let surface = panel.layer.wl_surface();
        if self
            .open
            .as_ref()
            .is_some_and(|open| &open.parent == surface)
        {
            self.open = None;
        }
        if self
            .hover
            .as_ref()
            .is_some_and(|(under, _)| under == surface)
        {
            self.hover = None;
        }
    }

    fn sync_output(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if self.chosen.is_empty()
            || self
                .panels
                .iter()
                .any(|panel| panel.output.as_ref() == Some(&output))
        {
            return;
        }
        let name = self.outputs.info(&output).and_then(|info| info.name);
        if wants(&self.chosen, name.as_deref()) {
            self.add_panel(qh, Some(output));
        }
    }

    fn refresh(&mut self, qh: &QueueHandle<Self>) {
        self.reopen_due(qh);
        let Some(frame) = (self.poll)() else {
            return;
        };
        self.frame = Some(frame);
        for index in 0..self.panels.len() {
            self.present(index);
        }
        self.update_menu();
        self.update_card(qh);
    }

    fn reopen_due(&mut self, qh: &QueueHandle<Self>) {
        let now = Instant::now();
        let (due, waiting) = std::mem::take(&mut self.reopen)
            .into_iter()
            .partition(|(_, at)| now.duration_since(*at) >= REOPEN);
        self.reopen = waiting;
        for (output, _) in due {
            self.sync_output(qh, output);
        }
        let outputs = self.outputs.outputs().next().is_some();
        if reopen_any_due(self.reopen_any, now, !self.panels.is_empty(), outputs) {
            self.reopen_any = None;
            self.add_panel(qh, None);
        }
    }

    fn menu_for(&self, frame: &Frame) -> Sheet {
        let entries = recolor(&frame.menu, &frame.model, &self.palette);
        menu_sheet(&entries, &self.palette, self.font_size, &|title| {
            text_width(&self.font, title, self.font_size)
        })
    }

    // Bring an open menu up to date with the frame, or close it.
    fn update_menu(&mut self) {
        if !self.menu_open() {
            return;
        }
        let Some(frame) = &self.frame else {
            return;
        };
        let fresh = self.menu_for(frame);
        let Some(open) = &mut self.open else {
            return;
        };
        match menu_change(&open.sheet, &fresh) {
            MenuChange::Keep => {}
            MenuChange::Swap => {
                open.sheet = fresh;
                open.hover = None;
                self.present_popup();
            }
            MenuChange::Close => self.open = None,
        }
    }

    fn present(&mut self, index: usize) {
        let Some(frame) = &self.frame else {
            return;
        };
        let panel = &mut self.panels[index];
        let asked = (0, strip_height(self.zoom, self.font_size));
        if asked != panel.asked {
            panel.asked = asked;
            panel.waiting = true;
            panel.layer.set_size(asked.0, asked.1);
            panel.layer.set_exclusive_zone(asked.1 as i32);
            panel.layer.commit();
            return;
        }
        if panel.waiting {
            return;
        }
        let size = surface_size(panel.size, asked, logical(frame, self.zoom));
        let strip = Strip {
            width: f64::from(size.0) / self.zoom,
            height: f64::from(size.1) / self.zoom,
            font: self.font_size,
            bottom: self.edge == Anchor::BOTTOM,
        };
        let drawn = paint_board(
            frame,
            &self.palette,
            panel.scale,
            self.zoom,
            strip,
            &self.font,
        );
        let surface = panel.layer.wl_surface();
        if attach(
            &mut self.pool,
            surface,
            panel.viewport.as_ref(),
            panel.scale,
            size,
            &drawn.image,
        ) {
            panel.layer.commit();
        }
        panel.shown = Some(drawn);
    }

    fn rescale(&mut self, index: usize, scale: Scale) {
        if self.panels[index].scale == scale {
            return;
        }
        self.panels[index].scale = scale;
        self.present(index);
    }

    fn menu_open(&self) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.shown == Shown::Menu)
    }

    // Show the card of the session under the pointer, or none.
    fn update_card(&mut self, qh: &QueueHandle<Self>) {
        if self.menu_open() {
            return;
        }
        let wanted = self.hover.as_ref().and_then(|(surface, x)| {
            let shown = self.panels[self.panel_at(surface)?].shown.as_ref()?;
            let (index, card) = card_at(shown, *x, self.zoom)?;
            Some((surface.clone(), Shown::Card { index, card }))
        });
        let current = self
            .open
            .as_ref()
            .map(|open| (open.parent.clone(), open.shown.clone()));
        if wanted == current {
            return;
        }
        self.open = None;
        let Some((surface, shown)) = wanted else {
            return;
        };
        let Shown::Card { index, card } = &shown else {
            return;
        };
        let Some(panel) = self.panel_at(&surface).map(|at| &self.panels[at]) else {
            return;
        };
        let Some(chip) = panel.shown.as_ref().and_then(|frame| {
            let segment = frame.segments.get(*index)?;
            Some(strip_box(frame.mode, *segment))
        }) else {
            return;
        };
        let max = match panel.size.0 {
            0 => POPUP_MAX,
            width => f64::from(width) / self.zoom - 2. * f64::from(POPUP_GAP),
        };
        let measure = |text: &str, bold: bool| {
            let face = match (bold, &self.bold) {
                (true, Some(bold)) => bold,
                _ => &self.font,
            };
            text_width(face, text, self.font_size)
        };
        let sheet = card_sheet(card, chip.width, max, self.font_size, &measure);
        let span = (chip.x * self.zoom, chip.width * self.zoom);
        self.open_popup(qh, &surface, span, sheet, shown, None);
    }

    fn open_menu(
        &mut self,
        qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        x: f64,
        serial: u32,
    ) {
        self.open = None;
        if self.xdg.is_none() {
            (self.act)(Action::ToggleMode);
            self.refresh(qh);
            return;
        }
        let Some(frame) = &self.frame else {
            return;
        };
        let sheet = self.menu_for(frame);
        self.open_popup(qh, surface, (x, 1.), sheet, Shown::Menu, Some(serial));
    }

    fn open_popup(
        &mut self,
        qh: &QueueHandle<Self>,
        parent: &wl_surface::WlSurface,
        span: (f64, f64),
        sheet: Sheet,
        shown: Shown,
        grab: Option<u32>,
    ) {
        let (Some(xdg), Some(index)) = (&self.xdg, self.panel_at(parent)) else {
            return;
        };
        let panel = &self.panels[index];
        let Ok(positioner) = XdgPositioner::new(xdg) else {
            return;
        };
        let size = popup_size(&sheet, self.zoom);
        positioner.set_size((size.0 as i32).max(1), (size.1 as i32).max(1));
        let (x, y, width, height) = anchor_rect(span.0, span.1, panel.asked.1);
        positioner.set_anchor_rect(x, y, width, height);
        let gap = match shown {
            Shown::Card { .. } => zoomed(CARD_GAP, self.zoom),
            Shown::Menu => zoomed(POPUP_GAP, self.zoom),
        };
        if self.edge == Anchor::BOTTOM {
            positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
            positioner.set_gravity(xdg_positioner::Gravity::TopRight);
            positioner.set_offset(0, -gap);
        } else {
            positioner.set_anchor(xdg_positioner::Anchor::BottomLeft);
            positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
            positioner.set_offset(0, gap);
        }
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::FlipY,
        );
        let surface = self.compositor.create_surface(qh);
        let Ok(popup) = Popup::from_surface(None, &positioner, qh, surface, xdg) else {
            return;
        };
        panel.layer.get_popup(popup.xdg_popup());
        if let (Some(serial), Some(seat)) = (grab, &self.seat) {
            popup.xdg_popup().grab(seat, serial);
        }
        let viewport = match (panel.scale, &self.viewporter) {
            (Scale::Fraction(_), Some(viewporter)) => {
                Some(viewporter.get_viewport(popup.wl_surface(), qh, Global))
            }
            _ => None,
        };
        popup.wl_surface().commit();
        self.open = Some(Open {
            popup,
            viewport,
            parent: parent.clone(),
            shown,
            sheet,
            scale: panel.scale,
            hover: None,
            configured: false,
        });
    }

    fn present_popup(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        if !open.configured {
            return;
        }
        let image = paint_popup(
            &open.sheet,
            &self.palette,
            open.scale.factor() * self.zoom,
            open.hover,
            &self.font,
            self.bold.as_deref(),
        );
        let size = popup_size(&open.sheet, self.zoom);
        let surface = open.popup.wl_surface();
        if attach(
            &mut self.pool,
            surface,
            open.viewport.as_ref(),
            open.scale,
            size,
            &image,
        ) {
            surface.commit();
        }
    }

    fn hover_menu(&mut self, y: Option<f64>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.shown != Shown::Menu {
            return;
        }
        let hover = y.and_then(|y| sheet_hit(&open.sheet, y / self.zoom));
        if hover == open.hover {
            return;
        }
        open.hover = hover;
        self.present_popup();
    }

    fn choose(&mut self, qh: &QueueHandle<Self>, y: f64) {
        let action = self
            .open
            .as_ref()
            .filter(|open| open.shown == Shown::Menu)
            .and_then(|open| {
                open.sheet
                    .rows
                    .get(sheet_hit(&open.sheet, y / self.zoom)?)?
                    .action
                    .clone()
            });
        let Some(action) = action else {
            return;
        };
        self.open = None;
        (self.act)(action);
        self.refresh(qh);
    }

    fn prefer(&mut self, fractional: &WpFractionalScaleV1, scale: u32) {
        let found = self
            .panels
            .iter()
            .position(|panel| panel.fractional.as_ref() == Some(fractional));
        if let Some(index) = found {
            self.rescale(index, Scale::Fraction(scale));
        }
    }
}

impl LayerShellHandler for Bar {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(index) = self.panels.iter().position(|panel| &panel.layer == layer) else {
            return;
        };
        let output = self.panels[index].output.clone();
        self.remove_panel(index);
        let present = output
            .as_ref()
            .is_some_and(|output| self.outputs.outputs().any(|known| &known == output));
        match (after_close(&self.chosen, present), output) {
            (AfterClose::ReopenAny, _) => self.reopen_any = Some(Instant::now()),
            (AfterClose::Reopen, Some(output)) => self.reopen.push((output, Instant::now())),
            _ => {}
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(index) = self.panels.iter().position(|panel| &panel.layer == layer) else {
            return;
        };
        self.panels[index].size = configure.new_size;
        self.panels[index].waiting = false;
        self.present(index);
    }
}

impl PopupHandler for Bar {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        _: PopupConfigure,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        if &open.popup != popup {
            return;
        }
        open.configured = true;
        self.present_popup();
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.open.as_ref().is_some_and(|open| &open.popup == popup) {
            self.open = None;
        }
    }
}

impl PointerHandler for Bar {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            let (x, y) = event.position;
            let on_panel = self.panel_at(&event.surface).is_some();
            let on_popup = self
                .open
                .as_ref()
                .is_some_and(|open| open.popup.wl_surface() == &event.surface);
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    if on_panel {
                        self.hover = Some((event.surface.clone(), x));
                        self.update_card(qh);
                    } else if on_popup {
                        self.hover_menu(Some(y));
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if on_panel {
                        self.hover = None;
                        self.update_card(qh);
                    } else if on_popup {
                        self.hover_menu(None);
                    }
                }
                PointerEventKind::Press { button, serial, .. } => {
                    if on_popup {
                        if button == BUTTON_LEFT {
                            self.choose(qh, y);
                        }
                        continue;
                    }
                    if !on_panel {
                        continue;
                    }
                    if self.menu_open() {
                        self.open = None;
                        continue;
                    }
                    let click = self
                        .panel_at(&event.surface)
                        .and_then(|at| self.panels[at].shown.as_ref())
                        .and_then(|frame| press(frame, x, self.zoom, button));
                    match click {
                        Some(Click::Act(action)) => {
                            (self.act)(action);
                            self.refresh(qh);
                        }
                        Some(Click::Menu) => self.open_menu(qh, &event.surface, x, serial),
                        None => {}
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let moved = vertical.value120 + vertical.discrete * NOTCH;
                    if let Some(command) = scroll(&mut self.wheel, moved) {
                        let _ = self.commands.try_send(command.into());
                    }
                }
                _ => {}
            }
        }
    }
}

impl SeatHandler for Bar {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
            self.seat = Some(seat);
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer
            && let Some(pointer) = self.pointer.take()
        {
            pointer.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl CompositorHandler for Bar {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(index) = self.panel_at(surface) else {
            return;
        };
        // A fractional scale, once given, wins.
        if matches!(self.panels[index].scale, Scale::Fraction(_)) {
            return;
        }
        self.rescale(index, Scale::Whole(factor.max(1) as u32));
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Bar {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.sync_output(qh, output);
    }

    fn update_output(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.sync_output(qh, output);
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let found = self
            .panels
            .iter()
            .position(|panel| panel.output.as_ref() == Some(&output));
        if let Some(index) = found {
            self.remove_panel(index);
        }
        self.reopen.retain(|(waiting, _)| waiting != &output);
    }
}

impl ShmHandler for Bar {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Bar {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(Bar);
delegate_dispatch2!(Bar);

// xdg_wm_base alone, for popups; sctk's `XdgShell` also wants window handlers.
struct WmBase(XdgWmBase);

impl ProvidesBoundGlobal<XdgWmBase, 5> for WmBase {
    fn bound_global(&self) -> Result<XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

impl ProvidesBoundGlobal<XdgWmBase, 6> for WmBase {
    fn bound_global(&self) -> Result<XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

// User data for the viewporter and fractional-scale objects.
struct Global;

impl Dispatch2<WpViewporter, Bar> for Global {
    fn event(
        &self,
        _: &mut Bar,
        _: &WpViewporter,
        _: wp_viewporter::Event,
        _: &Connection,
        _: &QueueHandle<Bar>,
    ) {
    }
}

impl Dispatch2<WpViewport, Bar> for Global {
    fn event(
        &self,
        _: &mut Bar,
        _: &WpViewport,
        _: wp_viewport::Event,
        _: &Connection,
        _: &QueueHandle<Bar>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleManagerV1, Bar> for Global {
    fn event(
        &self,
        _: &mut Bar,
        _: &WpFractionalScaleManagerV1,
        _: wp_fractional_scale_manager_v1::Event,
        _: &Connection,
        _: &QueueHandle<Bar>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleV1, Bar> for Global {
    fn event(
        &self,
        bar: &mut Bar,
        fractional: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Bar>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            bar.prefer(fractional, scale);
        }
    }
}

// Put the board on a layer surface and serve it on the calling thread until the
// compositor closes it. The board is polled four times a second and after each click.
pub fn run() -> io::Result<()> {
    let settings = config::board()?;
    let palette = palette(&settings.colors)?;
    let font = Rc::new(load_font()?);
    let commands = keys::spawn_dispatch("switchboard ui")?;
    let font_size = settings.font_size;
    let measure = {
        let font = font.clone();
        move |text: &str| text_width(&font, text, font_size)
    };
    let board = Board::new(config::feed_path(), None, false, Box::new(measure));
    let (poll_board, act) = wire(board, commands.clone(), None, |_| Ok(()));

    let conn = Connection::connect_to_env().map_err(io::Error::other)?;
    let (globals, mut queue) = registry_queue_init::<Bar>(&conn).map_err(io::Error::other)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).map_err(io::Error::other)?;
    let shell = LayerShell::bind(&globals, &qh)
        .map_err(|_| io::Error::other("the compositor has no wlr-layer-shell; GNOME does not"))?;
    let shm = Shm::bind(&globals, &qh).map_err(io::Error::other)?;
    let mut bar = Bar {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        pool: SlotPool::new(4096, &shm).map_err(io::Error::other)?,
        shm,
        compositor,
        shell,
        xdg: globals.bind(&qh, 1..=6, GlobalData).ok().map(WmBase),
        viewporter: globals.bind(&qh, 1..=1, Global).ok(),
        fractions: globals.bind(&qh, 1..=1, Global).ok(),
        edge: anchor(),
        zoom: settings.scale,
        font_size,
        chosen: settings.outputs,
        panels: Vec::new(),
        reopen: Vec::new(),
        pointer: None,
        seat: None,
        font,
        bold: load_bold_font().map(Rc::new),
        palette,
        poll: poll_board,
        act,
        commands,
        frame: None,
        open: None,
        hover: None,
        wheel: 0,
        reopen_any: None,
    };
    if bar.chosen.is_empty() {
        bar.add_panel(&qh, None);
    }
    // Output names come with wl_output, or with xdg_output one roundtrip later.
    for _ in 0..2 {
        queue.roundtrip(&mut bar).map_err(io::Error::other)?;
    }
    let found: Vec<Option<String>> = bar
        .outputs
        .outputs()
        .map(|output| bar.outputs.info(&output).and_then(|info| info.name))
        .collect();
    if let Some(warning) = unmatched(&bar.chosen, &found) {
        eprintln!("{warning}");
    }
    let notify = super::notify::feed_notify();
    loop {
        bar.refresh(&qh);
        unless_would_block(queue.flush())?;
        if let Some(guard) = queue.prepare_read() {
            let mut fds = vec![PollFd::from_borrowed_fd(
                guard.connection_fd(),
                PollFlags::IN,
            )];
            if let Some(notify) = &notify {
                fds.push(PollFd::from_borrowed_fd(notify.fd(), PollFlags::IN));
            }
            match poll(&mut fds, Some(&REFRESH)) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            };
            let wayland = fds[0].revents().contains(PollFlags::IN);
            let feed = fds.get(1).is_some_and(|fd| !fd.revents().is_empty());
            drop(fds);
            if feed && let Some(notify) = &notify {
                notify.drain()?;
            }
            if wayland {
                unless_would_block(guard.read())?;
            }
        }
        queue.dispatch_pending(&mut bar).map_err(io::Error::other)?;
    }
}

// A non-blocking read or flush that has nothing to do yet is not a failure.
fn unless_would_block<T>(result: Result<T, WaylandError>) -> io::Result<()> {
    match result {
        Ok(_) => Ok(()),
        Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        Err(error) => Err(io::Error::other(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{HEIGHT, Mode, Model, Session, menu_in, render};
    use crate::model::status::Status;

    fn frame(mode: Mode, labels: &[&str]) -> Frame {
        let sessions = labels
            .iter()
            .map(|label| Session {
                selector: format!("sel-{label}"),
                label: label.to_string(),
                short: label.to_string(),
                status: Status::Idle,
                focused: false,
                dim: false,
                remote: false,
                tooltip: String::new(),
                card: crate::bar::card::Card::default(),
            })
            .collect();
        render(&Model { up: true, sessions }, mode, 2., &|text| {
            text.chars().count() as f64 * 6.
        })
    }

    fn down() -> Frame {
        render(
            &Model {
                up: false,
                sessions: vec![],
            },
            Mode::Circles,
            2.,
            &|_| 0.,
        )
    }

    #[test]
    fn should_write_argb_words_when_converting_the_image() {
        let mut image = Image::new(2, 2);
        image.rgba[4..8].copy_from_slice(&[1, 2, 3, 4]);
        let (width, height, bytes) = argb(&image, 2, (1, 1));
        assert_eq!((width, height), (2, 2));
        assert_eq!(
            u32::from_ne_bytes(bytes[4..8].try_into().unwrap()),
            0x0401_0203
        );
        assert_eq!(bytes[..4], [0; 4]);
    }

    #[test]
    fn should_pad_to_whole_surface_units_when_the_image_size_is_odd() {
        let mut image = Image::new(3, 1);
        image.rgba.fill(0xff);
        let (width, height, bytes) = argb(&image, 2, (2, 1));
        assert_eq!((width, height), (4, 2));
        assert_eq!(bytes.len(), 4 * 2 * 4);
        assert_eq!(bytes[..12], [0xff; 12]);
        // the padding column and row stay clear
        assert_eq!(bytes[12..], [0; 20]);
        assert_eq!(argb(&Image::new(5, 3), 1, (5, 3)).0, 5);
    }

    #[test]
    fn should_keep_the_circles_when_converting_a_rendered_frame() {
        let frame = frame(Mode::Circles, &["a", "b"]);
        let (width, _, bytes) = argb(&frame.image, 2, logical(&frame, 1.));
        let [r, g, b, a] = frame.image.pixel(15, 18);
        let at = (18 * width + 15) * 4;
        assert_eq!(
            u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap()),
            u32::from_be_bytes([a, r, g, b])
        );
        assert_eq!((r, g, b, a), (0x60, 0x4a, 0x1c, 255));
    }

    #[test]
    fn should_focus_the_segment_under_the_pointer_when_left_clicked() {
        let frame = frame(Mode::Circles, &["a", "b"]);
        assert_eq!(
            press(&frame, 1., 1., BUTTON_LEFT),
            Some(Click::Act(Action::Focus("sel-a".into())))
        );
        let second = frame.segments[1];
        assert_eq!(
            press(&frame, second.x + 1., 1., BUTTON_LEFT),
            Some(Click::Act(Action::Focus("sel-b".into())))
        );
    }

    #[test]
    fn should_do_nothing_when_a_left_click_misses_every_segment() {
        let frame = frame(Mode::Circles, &["a", "b"]);
        for x in [-1., frame.width_points() + 1., f64::NAN] {
            assert_eq!(press(&frame, x, 1., BUTTON_LEFT), None, "{x}");
        }
        // the placeholder has no target
        assert_eq!(press(&down(), 1., 1., BUTTON_LEFT), None);
    }

    #[test]
    fn should_open_the_menu_when_right_clicked_anywhere() {
        let frame = frame(Mode::Chips, &["a"]);
        assert_eq!(press(&frame, 1., 1., BUTTON_RIGHT), Some(Click::Menu));
        assert_eq!(press(&frame, -50., 1., BUTTON_RIGHT), Some(Click::Menu));
        assert_eq!(press(&down(), 1., 1., BUTTON_RIGHT), Some(Click::Menu));
        // the middle button
        assert_eq!(press(&frame, 1., 1., 0x112), None);
    }

    #[test]
    fn should_move_once_per_notch_when_the_wheel_turns() {
        let mut wheel = 0;
        assert_eq!(scroll(&mut wheel, 120), Some("next"));
        assert_eq!(scroll(&mut wheel, -120), Some("prev"));
        assert_eq!(scroll(&mut wheel, 0), None);
        assert_eq!(wheel, 0);
    }

    #[test]
    fn should_add_up_partial_notches_when_the_wheel_is_high_resolution() {
        let mut wheel = 0;
        assert_eq!(scroll(&mut wheel, 60), None);
        assert_eq!(scroll(&mut wheel, 60), Some("next"));
        assert_eq!(scroll(&mut wheel, -30), None);
        assert_eq!(scroll(&mut wheel, 30), None);
        assert_eq!(wheel, 0);
        assert_eq!(scroll(&mut wheel, -360), Some("prev"));
        assert_eq!(wheel, 0);
    }

    #[test]
    fn should_size_the_buffer_by_the_scale_when_presenting() {
        let image = Image::new(21, 36);
        let (width, height, _) = pixels(&image, Scale::Whole(2), (11, 18));
        assert_eq!((width, height), (22, 36));
        let image = Image::new(17, 27);
        let (width, height, bytes) = pixels(&image, Scale::Fraction(180), (11, 18));
        assert_eq!((width, height), (17, 27));
        assert_eq!(bytes.len(), 17 * 27 * 4);
        // 1.25 of 11 by 18 is 13.75 by 22.5, rounded up
        let (width, height, _) = pixels(&Image::new(14, 23), Scale::Fraction(150), (11, 18));
        assert_eq!((width, height), (14, 23));
    }

    #[test]
    fn should_treat_a_zero_scale_as_one_when_the_compositor_sends_it() {
        assert_eq!(Scale::Whole(0).factor(), 1.);
        assert_eq!(Scale::Fraction(0).factor(), 1.);
        assert_eq!(Scale::Fraction(120).factor(), 1.);
        assert_eq!(Scale::Fraction(150).factor(), 1.25);
    }

    #[test]
    fn should_cut_or_pad_to_the_buffer_when_fitting_an_image() {
        let mut image = Image::new(3, 2);
        image.rgba.fill(0xff);
        let (width, height, bytes) = argb_fitted(&image, 2, 3);
        assert_eq!((width, height), (2, 3));
        assert_eq!(bytes[..16], [0xff; 16]);
        assert_eq!(bytes[16..], [0; 8]);
        assert_eq!(argb_fitted(&image, 0, 0).2, Vec::<u8>::new());
    }

    #[test]
    fn should_fit_the_image_in_the_buffer_when_the_scale_is_fractional() {
        for scale in [120, 125, 144, 150, 168, 180, 210, 240, 300] {
            for labels in [&["a"][..], &["a", "bcdefg"], &["abc"; 7]] {
                for mode in [Mode::Circles, Mode::Chips] {
                    let polled = frame(mode, labels);
                    let size = logical(&polled, 1.);
                    let factor = Scale::Fraction(scale).factor();
                    let drawn = render(&polled.model, mode, factor, &|text| {
                        text.chars().count() as f64 * 6.
                    });
                    let (width, height, _) = pixels(&drawn.image, Scale::Fraction(scale), size);
                    assert!(
                        drawn.image.width <= width && drawn.image.height <= height,
                        "{scale} {labels:?} {mode:?}: {}x{} in {width}x{height}",
                        drawn.image.width,
                        drawn.image.height
                    );
                    assert_eq!(height, (HEIGHT * factor).ceil() as usize);
                }
            }
        }
    }

    #[test]
    fn should_keep_todays_sizes_when_the_board_scale_is_one() {
        let polled = frame(Mode::Circles, &["a", "b"]);
        assert_eq!(logical(&polled, 1.), (34, 21));
        assert_eq!(
            logical(&polled, 1.),
            (polled.width_points() as u32, HEIGHT as u32)
        );
        assert_eq!(zoomed(POPUP_GAP, 1.), POPUP_GAP);
        assert_eq!(strip_height(1., CHIP_FONT), 30);
        let sheet = menu_sheet(&menu(), &Palette::DEFAULT, CHIP_FONT, &six);
        assert_eq!(
            popup_size(&sheet, 1.),
            (sheet.width as u32, sheet.height as u32)
        );
    }

    #[test]
    fn should_scale_the_surface_and_gaps_when_the_board_scale_is_set() {
        let polled = frame(Mode::Circles, &["a", "b"]);
        // 34 by 21 points
        assert_eq!(logical(&polled, 1.5), (51, 32));
        assert_eq!(logical(&polled, 2.), (68, 42));
        assert_eq!(logical(&polled, 1.25), (43, 27));
        assert_eq!((zoomed(POPUP_GAP, 1.5), zoomed(POPUP_GAP, 2.)), (6, 8));
        assert_eq!(
            (strip_height(1.5, CHIP_FONT), strip_height(2., CHIP_FONT)),
            (45, 60)
        );
        assert_eq!(strip_height(1.25, CHIP_FONT), 38);
        let sheet = menu_sheet(&menu(), &Palette::DEFAULT, CHIP_FONT, &six);
        assert_eq!(
            popup_size(&sheet, 2.),
            (2 * sheet.width as u32, 2 * sheet.height as u32)
        );
        let chips = frame(Mode::Chips, &["a", "bcdefg"]);
        let (width, height) = logical(&chips, 1.);
        assert_eq!(logical(&chips, 2.), (2 * width, 2 * height));
    }

    #[test]
    fn should_hit_the_session_under_the_pointer_when_the_board_scale_is_set() {
        let mut polled = frame(Mode::Circles, &["a", "b"]);
        polled.model.sessions[0].card = plain_card(&["a"]);
        polled.model.sessions[1].card = plain_card(&["b"]);
        for zoom in [1., 1.25, 1.5, 2., 4.] {
            for (index, segment) in polled.segments.iter().enumerate() {
                let middle = (segment.x + segment.width / 2.) * zoom;
                let target = format!("sel-{}", ["a", "b"][index]);
                assert_eq!(
                    press(&polled, middle, zoom, BUTTON_LEFT),
                    Some(Click::Act(Action::Focus(target))),
                    "{zoom}"
                );
                assert_eq!(card_at(&polled, middle, zoom).map(|c| c.0), Some(index));
            }
            let past = f64::from(logical(&polled, zoom).0) + 1.;
            assert_eq!(press(&polled, past, zoom, BUTTON_LEFT), None, "{zoom}");
            assert_eq!(card_at(&polled, past, zoom), None, "{zoom}");
        }
        // 20 units is inside b at scale 1 and inside a at scale 2
        let focus = |zoom| press(&polled, 20., zoom, BUTTON_LEFT);
        assert_eq!(focus(1.), Some(Click::Act(Action::Focus("sel-b".into()))));
        assert_eq!(focus(2.), Some(Click::Act(Action::Focus("sel-a".into()))));
    }

    // Whether every pixel past `width` by `height` is clear, so cutting there loses nothing.
    fn clear_outside(image: &Image, width: usize, height: usize) -> bool {
        (0..image.height).all(|y| {
            (0..image.width).all(|x| (x < width && y < height) || image.pixel(x, y)[3] == 0)
        })
    }

    #[test]
    fn should_fit_the_image_in_the_buffer_when_the_board_scale_is_set() {
        let measure = |text: &str| text.chars().count() as f64 * 6.;
        let scales = [120, 125, 144, 150, 168, 180, 210, 240, 300]
            .map(Scale::Fraction)
            .into_iter()
            .chain((1..=3).map(Scale::Whole));
        for scale in scales {
            for zoom in [0.5, 1., 1.1, 1.25, 1.5, 1.75, 2., 3., 4.] {
                for output in [1000, 1280, 1366, 1920, 2560, 3840] {
                    for mode in [Mode::Circles, Mode::Chips] {
                        let polled = frame(mode, &["a", "bcdefg"]);
                        let size = (output, strip_height(zoom, CHIP_FONT));
                        let factor = scale.factor() * zoom;
                        let strip = Strip {
                            width: f64::from(output) / zoom,
                            height: f64::from(size.1) / zoom,
                            font: CHIP_FONT,
                            bottom: true,
                        };
                        let drawn = render_strip(
                            &Palette::DEFAULT,
                            &polled.model,
                            mode,
                            factor,
                            strip,
                            &measure,
                        );
                        let (width, height, _) = pixels(&drawn.image, scale, size);
                        assert!(
                            drawn.image.width <= width && drawn.image.height <= height,
                            "{scale:?} {zoom} {output} {mode:?}: {}x{} in {width}x{height}",
                            drawn.image.width,
                            drawn.image.height
                        );
                        // the strip fills the buffer, but for a pixel of rounding
                        assert!(width - drawn.image.width <= 1 && height - drawn.image.height <= 1);
                        if let Scale::Whole(n) = scale {
                            assert_eq!(
                                (width, height),
                                (size.0 as usize * n as usize, size.1 as usize * n as usize)
                            );
                        }
                    }
                }
                let sheet = menu_sheet(&menu(), &Palette::DEFAULT, CHIP_FONT, &six);
                let size = popup_size(&sheet, zoom);
                let image = paint_sheet(&sheet, &Palette::DEFAULT, scale.factor() * zoom, None);
                let (width, height, _) = pixels(&image, scale, size);
                assert!(
                    clear_outside(&image, width, height),
                    "menu {scale:?} {zoom}: {}x{} in {width}x{height}",
                    image.width,
                    image.height
                );
            }
        }
    }

    #[test]
    fn should_take_the_configured_size_when_the_compositor_gives_one() {
        assert_eq!(surface_size((1920, 45), (0, 45), (100, 21)), (1920, 45));
        assert_eq!(surface_size((0, 0), (0, 45), (100, 21)), (100, 45));
        assert_eq!(surface_size((0, 50), (0, 45), (100, 21)), (100, 50));
    }

    #[test]
    fn should_hit_the_session_on_the_strip_when_the_board_scale_is_set() {
        let polled = frame(Mode::Chips, &["a", "bcdefg", "hi"]);
        for zoom in [1., 1.25, 1.5, 2.] {
            let strip = Strip {
                width: 1920. / zoom,
                height: f64::from(strip_height(zoom, CHIP_FONT)) / zoom,
                font: CHIP_FONT,
                bottom: true,
            };
            let shown = render_strip(
                &Palette::DEFAULT,
                &polled.model,
                Mode::Chips,
                zoom,
                strip,
                &six,
            );
            for (index, segment) in shown.segments.iter().enumerate() {
                let x = (segment.x + segment.width / 2.) * zoom;
                let target = shown.targets[index].clone();
                assert_eq!(
                    press(&shown, x, zoom, BUTTON_LEFT),
                    Some(Click::Act(Action::Focus(target))),
                    "{zoom}"
                );
            }
            let last = shown.segments[2];
            let past = (last.x + last.width) * zoom + 1.;
            assert_eq!(press(&shown, past, zoom, BUTTON_LEFT), None, "{zoom}");
            // the row is centered: the strip's empty left side misses
            assert!(shown.segments[0].x > 0.);
            assert_eq!(press(&shown, 5., zoom, BUTTON_LEFT), None, "{zoom}");
        }
    }

    // The image as an RGBA PNG with stored deflate blocks.
    fn png(image: &Image) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut c = !0u32;
            for &byte in bytes {
                c ^= u32::from(byte);
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        0xedb8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        let mut raw = Vec::new();
        for y in 0..image.height {
            raw.push(0);
            for x in 0..image.width {
                let [r, g, b, a] = image.pixel(x, y);
                let straight = |c: u8| match a {
                    0 => 0,
                    _ => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
                };
                raw.extend([straight(r), straight(g), straight(b), a]);
            }
        }
        let mut zlib = vec![0x78, 0x01];
        let blocks = raw.chunks(65_535).count();
        for (index, block) in raw.chunks(65_535).enumerate() {
            zlib.push(u8::from(index + 1 == blocks));
            let length = block.len() as u16;
            zlib.extend(length.to_le_bytes());
            zlib.extend((!length).to_le_bytes());
            zlib.extend(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in &raw {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        zlib.extend(((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [kind, data].concat();
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        };
        let mut header = Vec::new();
        header.extend((image.width as u32).to_be_bytes());
        header.extend((image.height as u32).to_be_bytes());
        header.extend([8, 6, 0, 0, 0]);
        chunk(b"IHDR", &header);
        chunk(b"IDAT", &zlib);
        chunk(b"IEND", &[]);
        out
    }

    // The user's colors, as their config sets them.
    fn shot_palette() -> Palette {
        let mut palette = Palette::DEFAULT;
        for (role, colors) in [
            ("working", &["213f2e", "4d7d5e", "a6e3a1"][..]),
            ("idle", &["734819", "c8863c", "fab387"]),
            ("attention", &["6b1c1a", "c8453e", "e2574c"]),
            ("muted", &["313244", "6c7086", "a6adc8"]),
            ("text", &["f4f6fb"]),
            ("background", &["11111b"]),
        ] {
            palette.set(role, colors).unwrap();
        }
        palette
    }

    fn shot_session(label: &str, status: Status, focused: bool, remote: bool) -> Session {
        Session {
            selector: format!("sel-{label}"),
            label: label.into(),
            short: label.into(),
            status,
            focused,
            dim: status == Status::Suspended,
            remote,
            tooltip: format!("{label}\n{}", status.name()),
            card: Card::default(),
        }
    }

    fn shots_dir() -> std::path::PathBuf {
        let home = std::env::var_os("HOME").expect("HOME must be set");
        let dir = std::path::PathBuf::from(home).join(".cache/board-shots");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // The strip `width` units wide at board-scale `zoom` on a scale 1 output, with labels.
    fn shot_strip(
        model: &Model,
        mode: Mode,
        zoom: f64,
        width: u32,
        size: f64,
        font: &Font,
    ) -> Frame {
        let strip = Strip {
            width: f64::from(width) / zoom,
            height: f64::from(strip_height(zoom, size)) / zoom,
            font: size,
            bottom: true,
        };
        let polled = Frame {
            model: model.clone(),
            mode,
            ..render(model, mode, 1., &|_| 0.)
        };
        paint_board(&polled, &shot_palette(), Scale::Whole(1), zoom, strip, font)
    }

    #[test]
    #[ignore = "writes PNGs to ~/.cache/board-shots for a person to look at"]
    fn should_write_board_shots_when_asked() {
        let font = load_font().unwrap();
        let model = Model {
            up: true,
            sessions: vec![
                shot_session("switchboard Pre Push", Status::Working, true, false),
                shot_session("fathom.nvim", Status::Idle, false, true),
                shot_session("dotfiles", Status::Suspended, false, false),
                shot_session("server Deploy", Status::Permission, false, false),
            ],
        };
        let dir = shots_dir();
        for mode in [Mode::Chips, Mode::Circles] {
            for zoom in [1., 1.5] {
                let shown = shot_strip(&model, mode, zoom, 800, CHIP_FONT, &font);
                let name = format!(
                    "{}-{zoom}.png",
                    if mode == Mode::Chips {
                        "chips"
                    } else {
                        "circles"
                    }
                );
                std::fs::write(dir.join(name), png(&shown.image)).unwrap();
            }
        }
        let five = Model {
            up: true,
            sessions: vec![
                shot_session(
                    "switchboard Pre Push Email Check History",
                    Status::Working,
                    true,
                    false,
                ),
                shot_session("fathom.nvim Plan the fold", Status::Idle, false, false),
                shot_session("dotfiles Waybar colors", Status::Working, false, true),
                shot_session(
                    "server Deploy the staging box",
                    Status::Permission,
                    false,
                    false,
                ),
                shot_session("notes", Status::Suspended, false, false),
            ],
        };
        let shown = shot_strip(&five, Mode::Chips, 1.5, 1920, CHIP_FONT, &font);
        std::fs::write(dir.join("five-1920-1.5.png"), png(&shown.image)).unwrap();
        // the card of the focused chip, above it as on a bottom bar
        let bold = load_bold_font();
        let mut hovered = five.clone();
        hovered.sessions[0].card = sample_card();
        let strip = shot_strip(&hovered, Mode::Chips, 1.5, 1000, CHIP_FONT, &font);
        let canvas = shot_card(&strip, &hovered, 0, 1.5, CHIP_FONT, &font, bold.as_ref());
        std::fs::write(dir.join("card-1.5.png"), png(&canvas)).unwrap();
        // board-font-size 15 at board-scale 1, the card over the focused chip
        let size = 15.;
        let strip = shot_strip(&hovered, Mode::Chips, 1., 1920, size, &font);
        let canvas = shot_card(&strip, &hovered, 0, 1., size, &font, bold.as_ref());
        std::fs::write(dir.join("font15-chips-1.png"), png(&canvas)).unwrap();
        // a long directory, over the second chip
        let long = crate::present::Cell {
            cwd: "/home/user/Projects/clients/acme/infrastructure/terraform-modules/networking"
                .into(),
            task: "Split the VPC module and pin provider versions".into(),
            full: "networking".into(),
            status: Status::Idle,
            age: 12,
            up: 319,
            pid: Some(206_985),
            ..sample_cell()
        };
        hovered.sessions[1].card = Card::of(&long, crate::bar::card::Missing::Drop);
        let strip = shot_strip(&hovered, Mode::Chips, 1., 1920, size, &font);
        let canvas = shot_card(&strip, &hovered, 1, 1., size, &font, bold.as_ref());
        std::fs::write(dir.join("card-long-cwd-font15-1.png"), png(&canvas)).unwrap();
        let circles = shot_strip(&model, Mode::Circles, 1., 800, size, &font);
        std::fs::write(dir.join("font15-circles-1.png"), png(&circles.image)).unwrap();
        // a focused attention chip between working ones, and a focused idle chip
        let row = |sessions: &[(&str, Status, bool)]| Model {
            up: true,
            sessions: sessions
                .iter()
                .map(|(label, status, focused)| shot_session(label, *status, *focused, false))
                .collect(),
        };
        let attention = row(&[
            ("switchboard Pre Push", Status::Working, false),
            ("server Deploy", Status::Permission, true),
            ("fathom.nvim Plan the fold", Status::Working, false),
            ("dotfiles Waybar colors", Status::Working, false),
        ]);
        let idle = |focused: bool| {
            row(&[
                ("switchboard Pre Push", Status::Working, false),
                ("fathom.nvim Plan the fold", Status::Idle, focused),
                ("server Deploy", Status::Permission, false),
                ("notes Weekly review", Status::Idle, false),
            ])
        };
        for (name, model) in [
            ("focus-attention", attention),
            ("focus-idle", idle(true)),
            ("rest-idle-attention", idle(false)),
        ] {
            let shown = shot_strip(&model, Mode::Chips, 1., 1920, size, &font);
            let file = format!("{name}-font15-1.png");
            std::fs::write(dir.join(file), png(&shown.image)).unwrap();
        }
    }

    // The strip with the card of session `index` above its chip, as on a bottom bar.
    fn shot_card(
        strip: &Frame,
        model: &Model,
        index: usize,
        zoom: f64,
        size: f64,
        font: &Font,
        bold: Option<&Font>,
    ) -> Image {
        let chip = strip_box(Mode::Chips, strip.segments[index]);
        let measure = |text: &str, heavy: bool| {
            let face = match (heavy, bold) {
                (true, Some(bold)) => bold,
                _ => font,
            };
            text_width(face, text, size)
        };
        let max = strip.width_points() - 2. * f64::from(POPUP_GAP);
        let card = card_sheet(&model.sessions[index].card, chip.width, max, size, &measure);
        let popup = paint_popup(&card, &shot_palette(), zoom, None, font, bold);
        let gap = zoomed(CARD_GAP, zoom) as usize;
        let mut canvas = Image::new(strip.image.width, popup.height + gap + strip.image.height);
        blit(&mut canvas, &popup, (chip.x * zoom) as usize, 0);
        blit(&mut canvas, &strip.image, 0, popup.height + gap);
        canvas
    }

    // Copy `image` into `canvas` with its top left at `x`, `y`, cut at the edges.
    fn blit(canvas: &mut Image, image: &Image, x: usize, y: usize) {
        for row in 0..image.height.min(canvas.height.saturating_sub(y)) {
            for column in 0..image.width.min(canvas.width.saturating_sub(x)) {
                let at = ((y + row) * canvas.width + x + column) * 4;
                canvas.rgba[at..at + 4].copy_from_slice(&image.pixel(column, row));
            }
        }
    }

    #[test]
    fn should_grow_the_surface_with_the_font_when_the_font_size_is_set() {
        assert_eq!(strip_height(1., 12.), 30);
        assert_eq!(strip_height(1., 16.), 35);
        assert_eq!(strip_height(1., 20.), 40);
        assert_eq!(strip_height(1.5, 16.), 53);
        assert_eq!(strip_height(1., 8.), 30);
    }

    #[test]
    fn should_size_menu_and_card_text_by_the_font_when_the_font_size_is_set() {
        let menu = menu_sheet(&menu(), &Palette::DEFAULT, 16., &six);
        let first = &menu.rows[0];
        assert_eq!((first.size, first.height), (16., ROW * 16. / CHIP_FONT));
        assert_eq!(menu.rows[2].size, 16.);
        let card = card_sheet(&sample_card(), 0., 1280., 16., &sixes);
        let sizes: Vec<f64> = card.rows.iter().map(|row| row.size).collect();
        assert_eq!(sizes[0], 16. * CARD_CAPS);
        assert_eq!(sizes[2], 16. * CARD_PATH);
        assert_eq!(sizes[4], 16. * CARD_TITLE);
        assert_eq!(card.rows[3].height, CARD_LEADING * 16.);
        let small = card_sheet(&sample_card(), 0., 1280., CHIP_FONT, &sixes);
        assert!(card.height > small.height);
    }

    #[test]
    fn should_hit_the_session_on_the_strip_when_the_font_size_is_set() {
        let polled = frame(Mode::Chips, &["a", "bcdefg", "hi"]);
        for (size, zoom) in [(12., 1.), (16., 1.), (20., 1.5), (32., 2.)] {
            let strip = Strip {
                width: 1920. / zoom,
                height: f64::from(strip_height(zoom, size)) / zoom,
                font: size,
                bottom: true,
            };
            let measure = |text: &str| six(text) * size / CHIP_FONT;
            let shown = render_strip(
                &Palette::DEFAULT,
                &polled.model,
                Mode::Chips,
                zoom,
                strip,
                &measure,
            );
            assert_eq!(
                shown.image.height,
                strip_height(zoom, size) as usize,
                "{size} {zoom}"
            );
            for (index, segment) in shown.segments.iter().enumerate() {
                let x = (segment.x + segment.width / 2.) * zoom;
                let target = shown.targets[index].clone();
                assert_eq!(
                    press(&shown, x, zoom, BUTTON_LEFT),
                    Some(Click::Act(Action::Focus(target))),
                    "{size} {zoom}"
                );
            }
            let last = shown.segments[2];
            let past = (last.x + last.width) * zoom + 1.;
            assert_eq!(press(&shown, past, zoom, BUTTON_LEFT), None, "{size}");
        }
    }

    #[test]
    fn should_measure_labels_at_the_font_size_when_fontconfig_has_a_font() {
        let font = match load_font() {
            Ok(font) => font,
            Err(error) => {
                eprintln!("skipped: {error}");
                return;
            }
        };
        let polled = frame(Mode::Chips, &["switchboard"]);
        let chip = |size: f64| {
            let strip = Strip {
                width: 1000.,
                height: f64::from(strip_height(1., size)),
                font: size,
                bottom: true,
            };
            paint_board(
                &polled,
                &Palette::DEFAULT,
                Scale::Whole(1),
                1.,
                strip,
                &font,
            )
            .segments[0]
                .width
        };
        let text = |size: f64| text_width(&font, "switchboard", size);
        // the chip's text part grows with the font; padding and margins stay
        let (small, large) = (chip(12.), chip(16.));
        assert!(
            (large - small - (text(16.) - text(12.))).abs() < 1e-9,
            "{small} {large}"
        );
        assert!(text(16.) > text(12.) * 1.3);
    }

    #[test]
    fn should_keep_running_when_a_read_or_flush_would_block() {
        let io = |kind| Err::<usize, _>(WaylandError::Io(io::Error::from(kind)));
        assert!(unless_would_block(io(io::ErrorKind::WouldBlock)).is_ok());
        assert!(unless_would_block(Ok::<usize, WaylandError>(3)).is_ok());
        assert!(unless_would_block(io(io::ErrorKind::BrokenPipe)).is_err());
    }

    #[test]
    fn should_give_the_same_surface_size_when_the_whole_scale_changes() {
        let polled = frame(Mode::Chips, &["a", "bcdefg"]);
        let size = logical(&polled, 1.);
        for whole in 1..=4 {
            let drawn = render(&polled.model, Mode::Chips, f64::from(whole), &|text| {
                text.chars().count() as f64 * 6.
            });
            let (width, height, _) = pixels(&drawn.image, Scale::Whole(whole), size);
            assert_eq!(
                (width, height),
                (
                    size.0 as usize * whole as usize,
                    size.1 as usize * whole as usize
                )
            );
        }
    }

    #[test]
    fn should_choose_an_output_when_the_config_names_it_or_all() {
        let chosen = ["DP-1".to_owned(), "HDMI-A-1".to_owned()];
        assert!(wants(&chosen, Some("DP-1")));
        assert!(wants(&chosen, Some("HDMI-A-1")));
        assert!(!wants(&chosen, Some("DP-2")));
        assert!(!wants(&chosen, Some("dp-1")));
        assert!(!wants(&chosen, None));
        assert!(!wants(&[], Some("DP-1")));
        let all = ["all".to_owned()];
        assert!(wants(&all, Some("eDP-1")));
        assert!(wants(&all, None));
    }

    #[test]
    fn should_build_the_palette_when_the_config_colors_are_good() {
        let colors = [
            ("text".to_owned(), vec!["102030".to_owned()]),
            (
                "attention".to_owned(),
                vec![
                    "010101".to_owned(),
                    "020202".to_owned(),
                    "030303".to_owned(),
                ],
            ),
        ];
        let built = palette(&colors).unwrap();
        assert_eq!(built.text, [0x10, 0x20, 0x30]);
        assert_eq!(built.attention.focus, [3; 3]);
        assert_eq!(palette(&[]).unwrap(), Palette::DEFAULT);
        let bad = palette(&[("text".to_owned(), vec!["nothex".to_owned()])]).unwrap_err();
        assert!(bad.to_string().contains("board-color text"), "{bad}");
    }

    fn plain_card(lines: &[&str]) -> Card {
        Card {
            lines: lines
                .iter()
                .map(|text| crate::bar::card::Line {
                    part: Part::Title,
                    spans: vec![crate::bar::card::Span {
                        text: text.to_string(),
                        ink: Ink::Plain,
                        caps: false,
                    }],
                })
                .collect(),
        }
    }

    fn sample_cell() -> crate::present::Cell {
        crate::present::Cell {
            selector: "sel".into(),
            label: "switchboard Pre Push Email Check History".into(),
            project: "switchboard".into(),
            full: "switchboard".into(),
            task: "Pre Push Email Check History".into(),
            status: Status::Working,
            suspended: false,
            stale: false,
            dim: false,
            focused: true,
            remote: false,
            navigable: true,
            pid: Some(1_549_084),
            cwd: "/home/user/Projects/switchboard".into(),
            age: 0,
            up: 42,
            children: 1,
            workspace: None,
            tooltip: String::new(),
        }
    }

    fn sample_card() -> Card {
        Card::of(&sample_cell(), crate::bar::card::Missing::Drop)
    }

    #[test]
    fn should_find_the_card_of_the_session_under_the_pointer_when_hovering() {
        let mut frame = frame(Mode::Circles, &["a", "b"]);
        frame.model.sessions[0].card = plain_card(&["a", "working"]);
        frame.model.sessions[1].card = plain_card(&["b", "idle"]);
        assert_eq!(
            card_at(&frame, 1., 1.),
            Some((0, plain_card(&["a", "working"])))
        );
        let second = frame.segments[1];
        assert_eq!(
            card_at(&frame, second.x + 1., 1.),
            Some((1, plain_card(&["b", "idle"])))
        );
        for x in [-1., frame.width_points() + 1., f64::NAN] {
            assert_eq!(card_at(&frame, x, 1.), None, "{x}");
        }
        assert_eq!(card_at(&down(), 1., 1.), None);
        // a session with no lines has no card
        frame.model.sessions[0].card = Card::default();
        assert_eq!(card_at(&frame, 1., 1.), None);
    }

    fn six(text: &str) -> f64 {
        text.chars().count() as f64 * 6.
    }

    fn texts(sheet: &Sheet) -> Vec<(f64, String)> {
        sheet
            .rows
            .iter()
            .map(|row| (row.top, row.label.as_ref().unwrap().text.clone()))
            .collect()
    }

    fn sixes(text: &str, _: bool) -> f64 {
        six(text)
    }

    #[test]
    fn should_set_the_title_apart_and_shrink_the_rest_when_building_a_card() {
        let sheet = card_sheet(&sample_card(), 0., 1280., CHIP_FONT, &sixes);
        let rows = texts(&sheet);
        let line = CARD_LEADING * CHIP_FONT;
        let (header, status) = (CARD_PAD_Y, CARD_PAD_Y + line);
        let title = status + line + CARD_GROUP_GAP;
        let facts = title + line;
        assert_eq!(
            rows,
            [
                (header, "SWITCHBOARD".to_owned()),
                (header, "  ".to_owned()),
                (header, "/home/user/Projects/switchboard".to_owned()),
                (status, "● working · 0m".to_owned()),
                (title, "Pre Push Email Check History".to_owned()),
                (facts, "up 42m · pid 1549084 · 1 child".to_owned()),
            ]
        );
        let sizes: Vec<f64> = sheet.rows.iter().map(|row| row.size / CHIP_FONT).collect();
        assert_eq!(
            sizes,
            [
                CARD_CAPS,
                CARD_PATH,
                CARD_PATH,
                CARD_STATUS,
                CARD_TITLE,
                CARD_FACTS
            ]
        );
        // only the title is bold, only the capitals are spaced
        let bold: Vec<bool> = sheet.rows.iter().map(|row| row.bold).collect();
        assert_eq!(bold, [false, false, false, false, true, false]);
        assert_eq!(
            sheet.rows[0].spacing,
            CARD_CAPS_SPACING * CHIP_FONT * CARD_CAPS
        );
        assert!(sheet.rows[1..].iter().all(|row| row.spacing == 0.));
        let color = |index: usize| sheet.rows[index].label.as_ref().unwrap().color;
        let muted = [0x93, 0x99, 0xb2, 255];
        assert_eq!((color(0), color(2), color(5)), (muted, muted, muted));
        assert_eq!(color(3), [0xa6, 0xe3, 0xa1, 255]);
        assert_eq!(color(4), [0xcd, 0xd6, 0xf4, 255]);
        assert_eq!(
            (sheet.background, sheet.border, sheet.radius),
            (CARD_BACKGROUND, CARD_BORDER, 8.)
        );
        assert_eq!(sheet.height, (facts + line + CARD_PAD_Y).ceil());
        assert!(sheet.rows.iter().all(|row| row.action.is_none()));
    }

    #[test]
    fn should_size_the_card_to_its_longest_line_when_it_fits() {
        let sheet = card_sheet(&sample_card(), 0., 1280., CHIP_FONT, &sixes);
        // the header: 11 spaced capitals, then two spaces and 31 characters at 0.85
        let caps = 11. * (6. * CARD_CAPS + CARD_CAPS_SPACING * CHIP_FONT * CARD_CAPS);
        let header = caps + 33. * 6. * CARD_PATH;
        assert_eq!(sheet.width, (header + 2. * CARD_PAD_X).ceil());
        for row in &sheet.rows {
            let label = row.label.as_ref().unwrap();
            let chars = label.text.chars().count() as f64;
            let right = label.x + six(&label.text) * row.size / CHIP_FONT + row.spacing * chars;
            assert!(right <= sheet.width - CARD_PAD_X + 1e-9, "{label:?}");
            assert!(row.top + row.height <= sheet.height - CARD_PAD_Y + 1e-9);
        }
    }

    #[test]
    fn should_be_at_least_as_wide_as_the_chip_when_the_lines_are_short() {
        let short = plain_card(&["ok"]);
        assert_eq!(card_sheet(&short, 0., 1280., CHIP_FONT, &sixes).width, 41.);
        assert_eq!(
            card_sheet(&short, 120.4, 1280., CHIP_FONT, &sixes).width,
            121.
        );
        // the output's edge still wins
        assert_eq!(
            card_sheet(&short, 300., 200., CHIP_FONT, &sixes).width,
            200.
        );
    }

    #[test]
    fn should_stop_at_sixty_characters_when_the_title_is_long() {
        let mut card = sample_card();
        card.lines[2].spans[0].text = "word ".repeat(40);
        let sheet = card_sheet(&card, 0., 1280., CHIP_FONT, &sixes);
        let limit = 60. * 6. + 2. * CARD_PAD_X;
        assert!(
            sheet.width <= limit && sheet.width > limit - 10.,
            "{}",
            sheet.width
        );
        assert!(texts(&sheet)[4].1.ends_with('…'));
    }

    #[test]
    fn should_clamp_the_card_and_cut_the_directory_from_the_left_when_it_is_too_wide() {
        let wide = card_sheet(&sample_card(), 0., 1280., CHIP_FONT, &sixes);
        let sheet = card_sheet(&sample_card(), 0., 200., CHIP_FONT, &sixes);
        assert!(sheet.width <= 200., "{}", sheet.width);
        assert!(sheet.width < wide.width);
        let rows = texts(&sheet);
        assert_eq!(rows[0].1, "SWITCHBOARD");
        assert_eq!(rows[2].1, "…/switchboard");
        assert!(rows[4].1.ends_with('…'), "{rows:?}");
        let narrow = card_sheet(&sample_card(), 0., 3., CHIP_FONT, &sixes);
        assert!(narrow.width <= 2. * CARD_PAD_X, "{}", narrow.width);
    }

    #[test]
    fn should_shorten_a_long_directory_to_36_characters_when_building_a_card() {
        let mut card = sample_card();
        let long = "/home/user/Projects/clients/acme/some-long-repository/worktrees/feature";
        card.lines[0].spans[2].text = long.into();
        let shown = texts(&card_sheet(&card, 0., 1280., CHIP_FONT, &sixes))[2]
            .1
            .clone();
        assert!(shown.chars().count() <= CARD_PATH_CHARS, "{shown}");
        assert!(
            shown.starts_with("…/") && long.ends_with(&shown[3..]),
            "{shown}"
        );
    }

    #[test]
    fn should_cut_at_a_slash_when_shortening_a_path_to_a_character_count() {
        let path = "/home/user/Projects/switchboard";
        assert_eq!(shorten_left(path, 36), path);
        assert_eq!(shorten_left(path, 31), path);
        assert_eq!(shorten_left(path, 25), "…/Projects/switchboard");
        assert_eq!(shorten_left(path, 12), "…switchboard");
        assert_eq!(shorten_left("", 5), "");
    }

    #[test]
    fn should_cut_a_path_at_a_slash_when_eliding_from_the_left() {
        let path = "/home/user/Projects/switchboard";
        assert_eq!(elide_left(path, 1000., &six), path);
        assert_eq!(elide_left(path, 23. * 6., &six), "…/Projects/switchboard");
        assert_eq!(elide_left(path, 15. * 6., &six), "…/switchboard");
        assert_eq!(elide_left(path, 6. * 6., &six), "…board");
        assert_eq!(elide_left(path, 5., &six), "");
        assert_eq!(elide_left("", 0., &six), "");
    }

    fn menu() -> Vec<Entry> {
        let model = frame(Mode::Circles, &["a", "b"]).model;
        menu_in(&Palette::DEFAULT, &model, Mode::Circles, None, false)
    }

    #[test]
    fn should_lay_the_board_menu_in_rows_when_building_the_menu() {
        let entries = menu();
        let sheet = menu_sheet(&entries, &Palette::DEFAULT, CHIP_FONT, &six);
        assert_eq!(sheet.rows.len(), entries.len());
        let titles: Vec<_> = sheet
            .rows
            .iter()
            .map(|row| row.label.as_ref().map(|label| label.text.as_str()))
            .collect();
        assert_eq!(
            titles,
            [
                Some("a  ·  idle"),
                Some("b  ·  idle"),
                None,
                Some("Attention"),
                Some("Show chips")
            ]
        );
        assert!(sheet.rows[2].rule && sheet.rows[2].height == RULE);
        assert_eq!(sheet.rows[3].top, PAD_Y + 2. * ROW + RULE);
        assert_eq!(sheet.height, (2. * PAD_Y + 4. * ROW + RULE).ceil());
        assert_eq!(sheet.width, MENU_MIN);
        // dots push every title right by the same amount
        let x = sheet.rows[0].label.as_ref().unwrap().x;
        assert!(x > PAD_X);
        assert_eq!(sheet.rows[4].label.as_ref().unwrap().x, x);
        assert_eq!(sheet.rows[3].action, Some(Action::Attention));
    }

    #[test]
    fn should_widen_the_menu_when_a_title_is_long() {
        let entries = [Entry::Item(Item {
            title: "x".repeat(40),
            action: None,
            checked: false,
            dot: None,
        })];
        let sheet = menu_sheet(&entries, &Palette::DEFAULT, CHIP_FONT, &six);
        assert_eq!(sheet.width, 240. + 2. * PAD_X);
        assert_eq!(sheet.rows[0].label.as_ref().unwrap().x, PAD_X);
        assert_eq!(sheet.rows[0].label.as_ref().unwrap().color[3], DISABLED);
    }

    #[test]
    fn should_pick_the_item_under_the_pointer_when_choosing_from_the_menu() {
        let sheet = menu_sheet(&menu(), &Palette::DEFAULT, CHIP_FONT, &six);
        assert_eq!(sheet_hit(&sheet, PAD_Y), Some(0));
        assert_eq!(sheet_hit(&sheet, PAD_Y + ROW - 0.01), Some(0));
        assert_eq!(sheet_hit(&sheet, PAD_Y + ROW), Some(1));
        let attention = sheet.rows[3].top + 1.;
        assert_eq!(sheet_hit(&sheet, attention), Some(3));
        assert_eq!(
            sheet.rows[sheet_hit(&sheet, attention).unwrap()].action,
            Some(Action::Attention)
        );
    }

    #[test]
    fn should_pick_nothing_when_the_pointer_is_off_an_enabled_item() {
        let sheet = menu_sheet(&menu(), &Palette::DEFAULT, CHIP_FONT, &six);
        let rule = sheet.rows[2].top + 1.;
        for y in [
            0.,
            1.,
            rule,
            sheet.height - 1.,
            sheet.height + 5.,
            -3.,
            f64::NAN,
        ] {
            assert_eq!(sheet_hit(&sheet, y), None, "{y}");
        }
        let down = menu_in(
            &Palette::DEFAULT,
            &Model {
                up: false,
                sessions: vec![],
            },
            Mode::Circles,
            None,
            false,
        );
        let sheet = menu_sheet(&down, &Palette::DEFAULT, CHIP_FONT, &six);
        // "Switchboard down" is a disabled line
        assert_eq!(sheet_hit(&sheet, PAD_Y + 1.), None);
    }

    #[test]
    fn should_paint_the_background_rule_dot_and_highlight_when_painting_a_menu() {
        let palette = Palette::DEFAULT;
        let sheet = menu_sheet(&menu(), &palette, CHIP_FONT, &six);
        let px = |image: &Image, x: f64, y: f64| image.pixel((x * 2.) as usize, (y * 2.) as usize);
        let plain = paint_sheet(&sheet, &palette, 2., None);
        assert_eq!(plain.width, (sheet.width * 2.) as usize);
        assert_eq!(plain.height, (sheet.height * 2.) as usize);
        let [r, g, b] = palette.background;
        let blank = sheet.width - PAD_X - 2.;
        assert_eq!(px(&plain, blank, PAD_Y + ROW / 2.), [r, g, b, 255]);
        // the corners stay clear
        assert_eq!(plain.pixel(0, 0), [0; 4]);
        let rule = &sheet.rows[2];
        let [r, g, b] = palette.muted.border;
        assert_eq!(
            px(&plain, sheet.width / 2., rule.top + rule.height / 2.),
            [r, g, b, 255]
        );
        let dot = palette
            .style(crate::model::status::Status::Idle, false)
            .fill;
        let [r, g, b] = dot;
        assert_eq!(
            px(&plain, PAD_X + DOT / 2., PAD_Y + ROW / 2.),
            [r, g, b, 255]
        );
        let lit = paint_sheet(&sheet, &palette, 2., Some(3));
        let row = &sheet.rows[3];
        let [r, g, b] = palette.muted.fill;
        assert_eq!(px(&lit, blank, row.top + row.height / 2.), [r, g, b, 255]);
        assert_eq!(
            px(&lit, blank, PAD_Y + ROW / 2.),
            px(&plain, blank, PAD_Y + ROW / 2.)
        );
        // a highlight on the rule does nothing
        assert_eq!(paint_sheet(&sheet, &palette, 2., Some(2)), plain);
    }

    #[test]
    fn should_anchor_on_whole_units_when_placing_a_popup() {
        assert_eq!(anchor_rect(10.4, 15., 18), (10, 0, 15, 18));
        assert_eq!(anchor_rect(10.6, 15.2, 18), (10, 0, 16, 18));
        assert_eq!(anchor_rect(0., 0., 0), (0, 0, 1, 1));
        assert_eq!(anchor_rect(f64::NAN, f64::INFINITY, 18), (0, 0, 1, 18));
    }

    #[test]
    fn should_draw_card_text_inside_the_card_when_fontconfig_has_a_font() {
        let font = match load_font() {
            Ok(font) => font,
            Err(error) => {
                eprintln!("skipped: {error}");
                return;
            }
        };
        let measure = |text: &str, _: bool| text_width(&font, text, CHIP_FONT);
        let sheet = card_sheet(&sample_card(), 0., 1280., CHIP_FONT, &measure);
        let plain = paint_sheet(&sheet, &Palette::DEFAULT, 1.5, None);
        let drawn = paint_popup(&sheet, &Palette::DEFAULT, 1.5, None, &font, None);
        assert_ne!(drawn, plain);
        assert_eq!((drawn.width, drawn.height), (plain.width, plain.height));
        // the border row is untouched by text
        let width = drawn.width;
        assert_eq!(drawn.rgba[..width * 4], plain.rgba[..width * 4]);
    }

    #[test]
    fn should_keep_a_line_whole_when_it_fits() {
        assert_eq!(elide("abc", 18., &six), "abc");
        assert_eq!(elide("", 0., &six), "");
    }

    #[test]
    fn should_cut_with_an_ellipsis_when_a_line_is_too_wide() {
        // six points a character, the ellipsis included
        assert_eq!(elide("abcdefgh", 30., &six), "abcd…");
        // trailing spaces before the cut go
        assert_eq!(elide("ab   cdefgh", 24., &six), "ab…");
        assert_eq!(elide("abcdef", 5., &six), "");
        assert_eq!(elide("ééééé", 18., &six), "éé…");
    }

    #[test]
    fn should_stay_within_the_maximum_width_when_a_card_line_is_long() {
        let card = plain_card(&["project", &"y".repeat(500)]);
        let sheet = card_sheet(&card, 0., POPUP_MAX, CHIP_FONT, &sixes);
        assert!(sheet.width <= POPUP_MAX, "{}", sheet.width);
        let long = &sheet.rows[1].label.as_ref().unwrap().text;
        assert!(long.ends_with('…'), "{long}");
        assert_eq!(sheet.rows[0].label.as_ref().unwrap().text, "project");
    }

    #[test]
    fn should_stay_within_the_maximum_width_when_a_menu_title_is_long() {
        let model = frame(Mode::Circles, &[&"z".repeat(300)]).model;
        let entries = menu_in(&Palette::DEFAULT, &model, Mode::Circles, None, false);
        let sheet = menu_sheet(&entries, &Palette::DEFAULT, CHIP_FONT, &six);
        assert!(sheet.width <= POPUP_MAX, "{}", sheet.width);
        assert!(sheet.rows[0].label.as_ref().unwrap().text.ends_with("…"));
        // the action still focuses the whole selector
        assert_eq!(
            sheet.rows[0].action,
            Some(Action::Focus(format!("sel-{}", "z".repeat(300))))
        );
    }

    #[test]
    fn should_warn_when_no_output_matches_the_config() {
        let chosen = ["DP-9".to_owned(), "HDMI-A-9".to_owned()];
        let found = [Some("eDP-1".to_owned()), None, Some("DP-1".to_owned())];
        let warning = unmatched(&chosen, &found).unwrap();
        assert!(warning.contains("board-output DP-9, HDMI-A-9"), "{warning}");
        assert!(warning.contains("outputs here: eDP-1, DP-1"), "{warning}");
        let nameless = unmatched(&chosen, &[None, None]).unwrap();
        assert!(nameless.contains("none with a name"), "{nameless}");
        assert!(unmatched(&chosen, &[]).is_some());
    }

    #[test]
    fn should_not_warn_when_an_output_matches_or_the_config_names_none() {
        let found = [Some("eDP-1".to_owned()), Some("DP-1".to_owned())];
        assert_eq!(unmatched(&["DP-1".to_owned()], &found), None);
        assert_eq!(unmatched(&["all".to_owned()], &[None]), None);
        assert_eq!(unmatched(&[], &found), None);
        assert_eq!(unmatched(&[], &[]), None);
    }

    #[test]
    fn should_wait_to_reopen_when_the_compositor_closes_the_bar_it_placed() {
        assert_eq!(after_close(&[], false), AfterClose::ReopenAny);
        assert_eq!(after_close(&[], true), AfterClose::ReopenAny);
    }

    #[test]
    fn should_reopen_the_placed_bar_only_when_due_with_no_panel_and_an_output() {
        let now = Instant::now();
        let closed = now - REOPEN;
        assert!(reopen_any_due(Some(closed), now, false, true));
        assert!(!reopen_any_due(None, now, false, true));
        assert!(!reopen_any_due(Some(now), now, false, true));
        assert!(!reopen_any_due(Some(closed), now, true, true));
        assert!(!reopen_any_due(Some(closed), now, false, false));
    }

    #[test]
    fn should_reopen_when_a_chosen_output_is_still_there_after_a_close() {
        let chosen = ["all".to_owned()];
        assert_eq!(after_close(&chosen, true), AfterClose::Reopen);
        assert_eq!(after_close(&chosen, false), AfterClose::Forget);
    }

    #[test]
    fn should_use_the_palette_and_keep_the_board_items_when_recoloring_the_menu() {
        let mut model = frame(Mode::Circles, &["a", "b"]).model;
        model.sessions[1].status = Status::Working;
        model.sessions[1].focused = true;
        let built = crate::board::menu(&model, Mode::Circles, Some("super+a"), true);
        let mut palette = Palette::DEFAULT;
        palette
            .set("idle", &["010101", "020202", "030303"])
            .unwrap();
        palette
            .set("working", &["040404", "050505", "060606"])
            .unwrap();
        let recolored = recolor(&built, &model, &palette);
        assert_eq!(
            recolored,
            menu_in(&palette, &model, Mode::Circles, Some("super+a"), true)
        );
        let dot = |entry: &Entry| match entry {
            Entry::Item(item) => item.dot,
            Entry::Separator => None,
        };
        assert_eq!(dot(&recolored[0]).unwrap().fill, [1; 3]);
        assert_eq!(dot(&recolored[1]).unwrap().border, [6; 3]);
        let titles: Vec<_> = recolored
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) => Some(item.title.as_str()),
                Entry::Separator => None,
            })
            .collect();
        assert!(titles.contains(&"Attention  (super+a)"), "{titles:?}");
        assert!(titles.contains(&"Open dashboard"), "{titles:?}");
    }

    #[test]
    fn should_leave_an_entry_alone_when_its_session_is_gone() {
        let model = frame(Mode::Circles, &["a"]).model;
        let built = crate::board::menu(&model, Mode::Circles, None, false);
        let mut palette = Palette::DEFAULT;
        palette
            .set("idle", &["010101", "020202", "030303"])
            .unwrap();
        let empty = Model {
            up: true,
            sessions: vec![],
        };
        assert_eq!(recolor(&built, &empty, &palette), built);
        assert_eq!(recolor(&[], &model, &palette), Vec::<Entry>::new());
    }

    #[test]
    fn should_keep_swap_or_close_the_menu_when_a_new_frame_arrives() {
        let sheet = |labels: &[&str]| {
            let model = frame(Mode::Circles, labels).model;
            menu_sheet(
                &menu_in(&Palette::DEFAULT, &model, Mode::Circles, None, false),
                &Palette::DEFAULT,
                CHIP_FONT,
                &six,
            )
        };
        let shown = sheet(&["a", "b"]);
        assert_eq!(menu_change(&shown, &sheet(&["a", "b"])), MenuChange::Keep);
        // same rows, other sessions: the popup keeps its size
        assert_eq!(menu_change(&shown, &sheet(&["c", "d"])), MenuChange::Swap);
        // a session came or went: the popup would change size
        assert_eq!(menu_change(&shown, &sheet(&["a"])), MenuChange::Close);
        assert_eq!(
            menu_change(&shown, &sheet(&["a", "b", "c"])),
            MenuChange::Close
        );
        let mut working = frame(Mode::Circles, &["a", "b"]).model;
        working.sessions[0].status = Status::Working;
        let recolored = menu_sheet(
            &menu_in(&Palette::DEFAULT, &working, Mode::Circles, None, false),
            &Palette::DEFAULT,
            CHIP_FONT,
            &six,
        );
        assert_eq!(menu_change(&shown, &recolored), MenuChange::Swap);
    }
}
