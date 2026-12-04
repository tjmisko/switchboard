//! The board on Wayland: one wlr-layer-shell surface whose buffer is the rendered
//! frame, with fontdue for the chip labels.

use super::{Act, Action, Board, CHIP_FONT, Frame, Image, Label, Poll, hit, wire};
use crate::{config, keys};
use fontdue::{Font, FontSettings};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::client::{
        Connection, QueueHandle,
        globals::registry_queue_init,
        protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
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
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::{io, process::Command, rc::Rc, sync::mpsc};

// From linux/input-event-codes.h.
const BUTTON_LEFT: u32 = 0x110;
const BUTTON_RIGHT: u32 = 0x111;
// One wheel notch in `axis_value120` units.
const NOTCH: i32 = 120;
// Space between the surface and the screen edge, in surface units.
const MARGIN: i32 = 4;
const REFRESH: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 250_000_000,
};

// The sans-serif font fontconfig picks, from one `fc-match` call.
fn load_font() -> io::Result<Font> {
    let output = Command::new("fc-match")
        .args(["--format", "%{file}\n%{index}", "sans-serif"])
        .output()
        .map_err(|error| io::Error::other(format!("fc-match: {error}")))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (file, index) = text.split_once('\n').unwrap_or((text.as_ref(), "0"));
    let bytes =
        std::fs::read(file).map_err(|error| io::Error::other(format!("font {file:?}: {error}")))?;
    // The high bits of a fontconfig index name a variable font instance.
    let settings = FontSettings {
        collection_index: index.trim().parse::<u32>().unwrap_or(0) & 0xffff,
        ..FontSettings::default()
    };
    Font::from_bytes(bytes, settings)
        .map_err(|error| io::Error::other(format!("font {file:?}: {error}")))
}

// Width in points of `text` in the chip font. No shaping: one glyph per character.
fn text_width(font: &Font, text: &str) -> f64 {
    text.chars()
        .map(|c| f64::from(font.metrics(c, CHIP_FONT as f32).advance_width))
        .sum()
}

// Blend glyph `coverage`, `width` pixels a row, over the image in `color`.
fn blend(image: &mut Image, left: i64, top: i64, width: usize, coverage: &[u8], color: [u8; 4]) {
    if width == 0 {
        return;
    }
    for (row, line) in coverage.chunks(width).enumerate() {
        for (column, &cover) in line.iter().enumerate() {
            let (x, y) = (left + column as i64, top + row as i64);
            if cover == 0 || x < 0 || y < 0 || x >= image.width as i64 || y >= image.height as i64 {
                continue;
            }
            let alpha = f64::from(cover) / 255. * f64::from(color[3]) / 255.;
            let at = (y as usize * image.width + x as usize) * 4;
            // The color has straight alpha; the image is premultiplied.
            let over = [color[0], color[1], color[2], 255];
            for (pixel, over) in image.rgba[at..at + 4].iter_mut().zip(over) {
                *pixel = (f64::from(over) * alpha + f64::from(*pixel) * (1. - alpha)).round() as u8;
            }
        }
    }
}

// Draw the labels over the image, vertically centered.
fn draw_labels(image: &mut Image, labels: &[Label], scale: f64, font: &Font) {
    let px = (CHIP_FONT * scale) as f32;
    let Some(line) = font.horizontal_line_metrics(px) else {
        return;
    };
    let baseline = ((image.height as f32 + line.ascent + line.descent) / 2.).round() as i64;
    for label in labels {
        let mut pen = label.x * scale;
        for character in label.text.chars() {
            let (metrics, coverage) = font.rasterize(character, px);
            let left = pen.round() as i64 + i64::from(metrics.xmin);
            let top = baseline - i64::from(metrics.ymin) - metrics.height as i64;
            blend(image, left, top, metrics.width, &coverage, label.color);
            pen += f64::from(metrics.advance_width);
        }
    }
}

// The image as `wl_shm` ARGB8888, padded with clear pixels to a multiple of
// `scale` each way, since a buffer must be a whole number of surface units.
fn argb(image: &Image, scale: usize) -> (usize, usize, Vec<u8>) {
    let width = image.width.next_multiple_of(scale);
    let height = image.height.next_multiple_of(scale);
    let mut bytes = vec![0; width * height * 4];
    for y in 0..image.height {
        for x in 0..image.width {
            let [r, g, b, a] = image.pixel(x, y);
            let at = (y * width + x) * 4;
            bytes[at..at + 4].copy_from_slice(&u32::from_be_bytes([a, r, g, b]).to_ne_bytes());
        }
    }
    (width, height, bytes)
}

// What a button press at `x`, in surface units, does.
fn press(frame: &Frame, x: f64, button: u32) -> Option<Action> {
    match button {
        BUTTON_LEFT => Some(Action::Focus(
            frame.targets.get(hit(&frame.segments, x)?)?.clone(),
        )),
        BUTTON_RIGHT => Some(Action::ToggleMode),
        _ => None,
    }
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

struct Bar {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    pointer: Option<wl_pointer::WlPointer>,
    font: Rc<Font>,
    poll: Poll,
    act: Act,
    commands: mpsc::SyncSender<String>,
    frame: Option<Frame>,
    // The surface size last asked for; a buffer waits for its configure.
    asked: (u32, u32),
    waiting: bool,
    wheel: i32,
    closed: bool,
}

impl Bar {
    fn refresh(&mut self) {
        let Some(mut frame) = (self.poll)() else {
            return;
        };
        draw_labels(&mut frame.image, &frame.labels, frame.scale, &self.font);
        self.frame = Some(frame);
        self.present();
    }

    fn present(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let scale = (frame.scale as usize).max(1);
        let (width, height, bytes) = argb(&frame.image, scale);
        let size = ((width / scale) as u32, (height / scale) as u32);
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        if size != self.asked {
            self.asked = size;
            self.waiting = true;
            self.layer.set_size(size.0, size.1);
            self.layer.set_exclusive_zone(size.1 as i32);
            self.layer.commit();
            return;
        }
        if self.waiting {
            return;
        }
        let made = self.pool.create_buffer(
            width as i32,
            height as i32,
            width as i32 * 4,
            wl_shm::Format::Argb8888,
        );
        let Ok((buffer, canvas)) = made else {
            eprintln!("switchboard ui: no buffer for a {width}x{height} frame");
            return;
        };
        canvas[..bytes.len()].copy_from_slice(&bytes);
        let surface = self.layer.wl_surface();
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.set_buffer_scale(scale as i32);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        self.layer.commit();
    }
}

impl LayerShellHandler for Bar {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.closed = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        self.waiting = false;
        self.present();
    }
}

impl PointerHandler for Bar {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Press { button, .. } => {
                    let action = self
                        .frame
                        .as_ref()
                        .and_then(|frame| press(frame, event.position.0, button));
                    if let Some(action) = action {
                        (self.act)(action);
                        self.refresh();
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
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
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

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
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

// Put the board on a layer surface and serve it on the calling thread until the
// compositor closes it. The board is polled four times a second and after each click.
pub fn run() -> io::Result<()> {
    let font = Rc::new(load_font()?);
    let commands = keys::spawn_dispatch("switchboard ui")?;
    let measure = {
        let font = font.clone();
        move |text: &str| text_width(&font, text)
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
    let layer = shell.create_layer_surface(
        &qh,
        compositor.create_surface(&qh),
        Layer::Top,
        Some("switchboard"),
        None,
    );
    layer.set_anchor(anchor());
    layer.set_margin(MARGIN, 0, MARGIN, 0);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    let mut bar = Bar {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        pool: SlotPool::new(4096, &shm).map_err(io::Error::other)?,
        shm,
        layer,
        pointer: None,
        font,
        poll: poll_board,
        act,
        commands,
        frame: None,
        asked: (0, 0),
        waiting: false,
        wheel: 0,
        closed: false,
    };
    while !bar.closed {
        bar.refresh();
        queue.flush().map_err(io::Error::other)?;
        if let Some(guard) = queue.prepare_read() {
            let ready = match poll(
                &mut [PollFd::from_borrowed_fd(
                    guard.connection_fd(),
                    PollFlags::IN,
                )],
                Some(&REFRESH),
            ) {
                Ok(ready) => ready,
                Err(rustix::io::Errno::INTR) => 0,
                Err(error) => return Err(error.into()),
            };
            if ready > 0 {
                guard.read().map_err(io::Error::other)?;
            }
        }
        queue.dispatch_pending(&mut bar).map_err(io::Error::other)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Mode, Model, Session, render};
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
                tooltip: String::new(),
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
        let (width, height, bytes) = argb(&image, 2);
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
        let (width, height, bytes) = argb(&image, 2);
        assert_eq!((width, height), (4, 2));
        assert_eq!(bytes.len(), 4 * 2 * 4);
        assert_eq!(bytes[..12], [0xff; 12]);
        // the padding column and row stay clear
        assert_eq!(bytes[12..], [0; 20]);
        assert_eq!(argb(&Image::new(5, 3), 1).0, 5);
    }

    #[test]
    fn should_keep_the_circles_when_converting_a_rendered_frame() {
        let frame = frame(Mode::Circles, &["a", "b"]);
        let (width, _, bytes) = argb(&frame.image, 2);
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
            press(&frame, 1., BUTTON_LEFT),
            Some(Action::Focus("sel-a".into()))
        );
        let second = frame.segments[1];
        assert_eq!(
            press(&frame, second.x + 1., BUTTON_LEFT),
            Some(Action::Focus("sel-b".into()))
        );
    }

    #[test]
    fn should_do_nothing_when_a_left_click_misses_every_segment() {
        let frame = frame(Mode::Circles, &["a", "b"]);
        for x in [-1., frame.width_points() + 1., f64::NAN] {
            assert_eq!(press(&frame, x, BUTTON_LEFT), None, "{x}");
        }
        // the placeholder has no target
        assert_eq!(press(&down(), 1., BUTTON_LEFT), None);
    }

    #[test]
    fn should_toggle_the_mode_when_right_clicked_anywhere() {
        let frame = frame(Mode::Chips, &["a"]);
        assert_eq!(press(&frame, 1., BUTTON_RIGHT), Some(Action::ToggleMode));
        assert_eq!(press(&frame, -50., BUTTON_RIGHT), Some(Action::ToggleMode));
        assert_eq!(press(&down(), 1., BUTTON_RIGHT), Some(Action::ToggleMode));
        // the middle button
        assert_eq!(press(&frame, 1., 0x112), None);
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
    fn should_blend_the_color_by_coverage_when_drawing_a_glyph() {
        let mut image = Image::new(2, 1);
        image.rgba.copy_from_slice(&[10, 20, 30, 255, 0, 0, 0, 0]);
        blend(&mut image, 0, 0, 2, &[255, 255], [200, 100, 50, 255]);
        assert_eq!(image.pixel(0, 0), [200, 100, 50, 255]);
        assert_eq!(image.pixel(1, 0), [200, 100, 50, 255]);
        let mut image = Image::new(1, 1);
        image.rgba.copy_from_slice(&[0, 0, 0, 255]);
        // 40% text over black is 40% of the color and stays opaque
        blend(&mut image, 0, 0, 1, &[255], [200, 100, 50, 102]);
        assert_eq!(image.pixel(0, 0), [80, 40, 20, 255]);
    }

    #[test]
    fn should_clip_when_a_glyph_hangs_off_the_image() {
        let mut image = Image::new(2, 2);
        blend(&mut image, -1, -1, 2, &[255; 4], [255, 255, 255, 255]);
        assert_eq!(image.pixel(0, 0), [255; 4]);
        assert_eq!(image.pixel(1, 0), [0; 4]);
        blend(&mut image, 1, 1, 2, &[255; 4], [255, 255, 255, 255]);
        assert_eq!(image.pixel(1, 1), [255; 4]);
        blend(&mut image, 5, 5, 0, &[], [255; 4]);
        blend(&mut image, 5, -9, 2, &[255; 4], [255; 4]);
        assert_eq!(image.pixel(0, 1), [0; 4]);
    }

    #[test]
    fn should_measure_and_draw_labels_when_fontconfig_has_a_font() {
        let font = match load_font() {
            Ok(font) => font,
            Err(error) => {
                eprintln!("skipped: {error}");
                return;
            }
        };
        let (short, long) = (text_width(&font, "ab"), text_width(&font, "abcdefghij"));
        assert!(short > 0. && long > short * 3., "{short} {long}");
        assert_eq!(text_width(&font, ""), 0.);
        let mut frame = render(
            &Model {
                up: false,
                sessions: vec![],
            },
            Mode::Chips,
            2.,
            &|text| text_width(&font, text),
        );
        let plain = frame.image.clone();
        draw_labels(&mut frame.image, &frame.labels, frame.scale, &font);
        assert_ne!(frame.image, plain);
        // the text stays inside the chip: the corner and the border rows are untouched
        assert_eq!(frame.image.pixel(0, 0), [0, 0, 0, 0]);
        let width = frame.image.width;
        assert_eq!(frame.image.rgba[..width * 4], plain.rgba[..width * 4]);
    }
}
