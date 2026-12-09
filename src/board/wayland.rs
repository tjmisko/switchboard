//! The board on Wayland: one wlr-layer-shell surface whose buffer is the rendered
//! frame, with fontdue for the chip labels.

use super::{
    Act, Action, Board, Frame, Image, Poll,
    glyphs::{draw_labels, load_font, text_width},
    hit, wire,
};
use crate::{config, keys};
use fontdue::Font;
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
use std::{io, rc::Rc, sync::mpsc};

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
}
