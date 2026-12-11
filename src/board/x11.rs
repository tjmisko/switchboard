// The board on X11: a dock window that reserves its strip with a strut and shows
// the rendered frame through PutImage.

use super::{
    Act, Action, Board, Frame, Image, Poll, Strip, bar_height,
    glyphs::{draw_labels, load_font, text_width},
    hit, render_strip, wire,
};
use crate::bar::palette::Palette;
use crate::{config, keys};
use fontdue::Font;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{io, rc::Rc, sync::mpsc};
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        xproto::{
            AtomEnum, ConnectionExt, CreateGCAux, CreateWindowAux, EventMask, Gcontext,
            ImageFormat, ImageOrder, PropMode, Screen, VisualClass, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const BUTTON_LEFT: u8 = 1;
const BUTTON_RIGHT: u8 = 3;
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;
// The dock is opaque; this is the base of the bar palette.
const BACKGROUND: [u8; 3] = [0x1e, 0x1e, 0x2e];
const REFRESH: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 250_000_000,
};
// PutImage's fixed request size, in bytes.
const PUT_IMAGE_HEADER: usize = 24;

#[derive(Debug, Clone, PartialEq)]
enum Press {
    Act(Action),
    Command(&'static str),
}

// What a button press at `x`, in points from the frame's left edge, does.
fn press(frame: &Frame, x: f64, button: u8) -> Option<Press> {
    match button {
        BUTTON_LEFT => Some(Press::Act(Action::Focus(
            frame.targets.get(hit(&frame.segments, x)?)?.clone(),
        ))),
        BUTTON_RIGHT => Some(Press::Act(Action::ToggleMode)),
        WHEEL_UP => Some(Press::Command("prev")),
        WHEEL_DOWN => Some(Press::Command("next")),
        _ => None,
    }
}

// A pointer x in window pixels, in points from the frame's left edge.
fn frame_x(event_x: i16, margin: u16, scale: f64) -> f64 {
    (f64::from(event_x) - f64::from(margin)) / scale
}

// Whole pixels per point; `GDK_SCALE` is the one X11 setting toolkits share.
fn scale(gdk_scale: Option<&str>) -> f64 {
    gdk_scale
        .and_then(|value| value.trim().parse::<u8>().ok())
        .filter(|scale| (1..=8).contains(scale))
        .map_or(1., f64::from)
}

// The polled frame as the strip, at the polled frame's scale, with its labels.
fn strip_frame(polled: &Frame, palette: &Palette, strip: Strip, font: &Font) -> Frame {
    let mut frame = render_strip(
        palette,
        &polled.model,
        polled.mode,
        polled.scale,
        strip,
        &|text| text_width(font, text, strip.font),
    );
    draw_labels(
        &mut frame.image,
        &frame.labels,
        frame.scale,
        strip.font,
        font,
    );
    frame
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dock {
    y: i16,
    width: u16,
    height: u16,
    // _NET_WM_STRUT_PARTIAL; its first four words are _NET_WM_STRUT.
    strut: [u32; 12],
}

fn dock(screen: (u16, u16), frame_height: u16, margin: u16, bottom: bool) -> Dock {
    let (width, screen_height) = screen;
    let height = frame_height.saturating_add(margin.saturating_mul(2));
    let end = u32::from(width.saturating_sub(1));
    let mut strut = [0; 12];
    if bottom {
        strut[3] = u32::from(height);
        strut[10] = 0;
        strut[11] = end;
    } else {
        strut[2] = u32::from(height);
        strut[8] = 0;
        strut[9] = end;
    }
    Dock {
        y: if bottom {
            coordinate(screen_height.saturating_sub(height).into())
        } else {
            0
        },
        width,
        height,
        strut,
    }
}

// The premultiplied image over the background, as 32-bit 0x00RRGGBB words in
// the server's byte order.
fn pixels(image: &Image, background: [u8; 3], msb_first: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(image.width * image.height * 4);
    for pixel in image.rgba.as_chunks::<4>().0 {
        let below = 255 - u16::from(pixel[3]);
        let [r, g, b] = [0, 1, 2].map(|channel| {
            let over = u16::from(pixel[channel]);
            (over + (u16::from(background[channel]) * below + 127) / 255).min(255) as u8
        });
        let word = u32::from_be_bytes([0, r, g, b]);
        match msb_first {
            true => bytes.extend_from_slice(&word.to_be_bytes()),
            false => bytes.extend_from_slice(&word.to_le_bytes()),
        }
    }
    bytes
}

fn coordinate(value: usize) -> i16 {
    i16::try_from(value).unwrap_or(i16::MAX)
}

// Rows of a `width`-pixel image that fit in one PutImage request; 0 when not
// even one row fits.
fn rows_per_request(width: usize, maximum_request_bytes: usize) -> usize {
    let row = (width * 4).max(1);
    maximum_request_bytes.saturating_sub(PUT_IMAGE_HEADER) / row
}

// The root depth must be a 24-bit TrueColor visual stored in 32-bit pixels.
fn check_visual(conn: &RustConnection, screen: &Screen) -> io::Result<()> {
    let stored = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|format| format.depth == screen.root_depth)
        .is_some_and(|format| format.bits_per_pixel == 32);
    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals)
        .find(|visual| visual.visual_id == screen.root_visual);
    let true_color = visual.is_some_and(|visual| {
        visual.class == VisualClass::TRUE_COLOR
            && (visual.red_mask, visual.green_mask, visual.blue_mask)
                == (0xff_0000, 0x00_ff00, 0x00_00ff)
    });
    if stored && true_color {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "the X screen's {}-bit visual is not 24-bit TrueColor",
        screen.root_depth
    )))
}

fn atom(conn: &RustConnection, name: &str) -> io::Result<u32> {
    Ok(conn
        .intern_atom(false, name.as_bytes())
        .map_err(io::Error::other)?
        .reply()
        .map_err(io::Error::other)?
        .atom)
}

fn open_dock(
    conn: &RustConnection,
    screen: &Screen,
    dock: Dock,
) -> Result<Window, Box<dyn std::error::Error + Send + Sync>> {
    let window = conn.generate_id()?;
    let background = u32::from_be_bytes([0, BACKGROUND[0], BACKGROUND[1], BACKGROUND[2]]);
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        screen.root,
        0,
        dock.y,
        dock.width,
        dock.height,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .background_pixel(background)
            .event_mask(
                EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::STRUCTURE_NOTIFY,
            ),
    )?;
    let set32 = |property: &str, kind: AtomEnum, values: &[u32]| -> io::Result<()> {
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atom(conn, property)?,
            kind,
            values,
        )
        .map_err(io::Error::other)?;
        Ok(())
    };
    let dock_type = atom(conn, "_NET_WM_WINDOW_TYPE_DOCK")?;
    set32("_NET_WM_WINDOW_TYPE", AtomEnum::ATOM, &[dock_type])?;
    set32("_NET_WM_STRUT", AtomEnum::CARDINAL, &dock.strut[..4])?;
    set32("_NET_WM_STRUT_PARTIAL", AtomEnum::CARDINAL, &dock.strut)?;
    set32("_NET_WM_DESKTOP", AtomEnum::CARDINAL, &[0xFFFF_FFFF])?;
    let sticky = atom(conn, "_NET_WM_STATE_STICKY")?;
    let above = atom(conn, "_NET_WM_STATE_ABOVE")?;
    set32("_NET_WM_STATE", AtomEnum::ATOM, &[sticky, above])?;
    // WM_HINTS with only InputHint set, and input false: the dock never takes focus.
    conn.change_property32(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_HINTS,
        AtomEnum::WM_HINTS,
        &[1, 0, 0, 0, 0, 0, 0, 0, 0],
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"switchboard\0switchboard\0",
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"switchboard",
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        window,
        atom(conn, "_NET_WM_NAME")?,
        atom(conn, "UTF8_STRING")?,
        b"switchboard",
    )?;
    conn.map_window(window)?;
    Ok(window)
}

struct Bar {
    conn: RustConnection,
    window: Window,
    gc: Gcontext,
    depth: u8,
    msb_first: bool,
    // The frame's offset in the window, in pixels.
    margin: u16,
    font: Rc<Font>,
    palette: Palette,
    strip: Strip,
    poll: Poll,
    act: Act,
    commands: mpsc::SyncSender<String>,
    frame: Frame,
    closed: bool,
}

impl Bar {
    fn refresh(&mut self) -> io::Result<()> {
        let Some(polled) = (self.poll)() else {
            return Ok(());
        };
        self.frame = strip_frame(&polled, &self.palette, self.strip, &self.font);
        self.draw()
    }

    fn draw(&self) -> io::Result<()> {
        let image = &self.frame.image;
        let (Ok(width), Ok(height)) = (u16::try_from(image.width), u16::try_from(image.height))
        else {
            return Err(io::Error::other(format!(
                "a {}x{} frame is too large for X11",
                image.width, image.height
            )));
        };
        let margin = coordinate(self.margin.into());
        self.conn
            .clear_area(
                false,
                self.window,
                margin.saturating_add(coordinate(image.width)),
                0,
                0,
                0,
            )
            .map_err(io::Error::other)?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let rows = rows_per_request(image.width, self.conn.maximum_request_bytes());
        if rows == 0 {
            return Err(io::Error::other(format!(
                "one row of a {}-pixel-wide frame is larger than an X request",
                image.width
            )));
        }
        let bytes = pixels(image, BACKGROUND, self.msb_first);
        let row_bytes = image.width * 4;
        for (index, chunk) in bytes.chunks(rows * row_bytes).enumerate() {
            self.conn
                .put_image(
                    ImageFormat::Z_PIXMAP,
                    self.window,
                    self.gc,
                    width,
                    (chunk.len() / row_bytes) as u16,
                    margin,
                    margin.saturating_add(coordinate(index * rows)),
                    0,
                    self.depth,
                    chunk,
                )
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    fn handle(&mut self, event: Event) -> io::Result<()> {
        match event {
            Event::Expose(expose) if expose.count == 0 => self.draw()?,
            Event::ButtonPress(button) => {
                let x = frame_x(button.event_x, self.margin, self.frame.scale);
                match press(&self.frame, x, button.detail) {
                    Some(Press::Act(action)) => {
                        (self.act)(action);
                        self.refresh()?;
                    }
                    Some(Press::Command(command)) => {
                        let _ = self.commands.try_send(command.into());
                    }
                    None => {}
                }
            }
            Event::DestroyNotify(destroyed) if destroyed.window == self.window => {
                self.closed = true;
            }
            Event::Error(error) => eprintln!("switchboard ui: X11 error: {error:?}"),
            _ => {}
        }
        Ok(())
    }
}

// Put the board in a dock window and serve it on the calling thread until the
// window is destroyed. The board is polled four times a second and after each click.
pub fn run() -> io::Result<()> {
    let settings = config::board()?;
    let palette = super::wayland::palette(&settings.colors)?;
    let font = Rc::new(load_font()?);
    let commands = keys::spawn_dispatch("switchboard ui")?;
    let size = settings.font_size;
    let measure = {
        let font = font.clone();
        move |text: &str| text_width(&font, text, size)
    };
    let scale = scale(std::env::var("GDK_SCALE").ok().as_deref()) * settings.scale;
    let board = Board::new(config::feed_path(), None, false, Box::new(measure)).at_scale(scale);
    let (mut poll_board, act) = wire(board, commands.clone(), None, |_| Ok(()));
    let Some(polled) = poll_board() else {
        return Err(io::Error::other("the board drew no first frame"));
    };

    let (conn, screen_number) = RustConnection::connect(None).map_err(io::Error::other)?;
    let screen = conn.setup().roots[screen_number].clone();
    check_visual(&conn, &screen)?;
    let msb_first = conn.setup().image_byte_order == ImageOrder::MSB_FIRST;
    let margin = 0;
    let bottom = std::env::var("SWITCHBOARD_BOARD_ANCHOR").as_deref() == Ok("bottom");
    let strip = Strip {
        width: f64::from(screen.width_in_pixels) / scale,
        height: bar_height(size),
        font: size,
        bottom,
    };
    let frame = strip_frame(&polled, &palette, strip, &font);
    let dock = dock(
        (screen.width_in_pixels, screen.height_in_pixels),
        frame.image.height as u16,
        margin,
        bottom,
    );
    let window = open_dock(&conn, &screen, dock).map_err(io::Error::other)?;
    let gc = conn.generate_id().map_err(io::Error::other)?;
    conn.create_gc(gc, window, &CreateGCAux::new())
        .map_err(io::Error::other)?;
    let mut bar = Bar {
        conn,
        window,
        gc,
        depth: screen.root_depth,
        msb_first,
        margin,
        font,
        palette,
        strip,
        poll: poll_board,
        act,
        commands,
        frame,
        closed: false,
    };
    let notify = super::notify::feed_notify();
    while !bar.closed {
        while let Some(event) = bar.conn.poll_for_event().map_err(io::Error::other)? {
            bar.handle(event)?;
        }
        bar.refresh()?;
        bar.conn.flush().map_err(io::Error::other)?;
        let mut fds = vec![PollFd::new(bar.conn.stream(), PollFlags::IN)];
        if let Some(notify) = &notify {
            fds.push(PollFd::from_borrowed_fd(notify.fd(), PollFlags::IN));
        }
        match poll(&mut fds, Some(&REFRESH)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let feed = fds.get(1).is_some_and(|fd| !fd.revents().is_empty());
        drop(fds);
        if feed && let Some(notify) = &notify {
            notify.drain()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{CHIP_FONT, Mode, Model, STRIP_HEIGHT, Session, render};
    use crate::model::status::Status;

    fn frame(labels: &[&str]) -> Frame {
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
        render(&Model { up: true, sessions }, Mode::Circles, 1., &|_| 0.)
    }

    fn down() -> Frame {
        render(
            &Model {
                up: false,
                sessions: vec![],
            },
            Mode::Circles,
            1.,
            &|_| 0.,
        )
    }

    #[test]
    fn should_focus_the_segment_under_the_pointer_when_left_clicked() {
        let frame = frame(&["a", "b"]);
        assert_eq!(
            press(&frame, 1., BUTTON_LEFT),
            Some(Press::Act(Action::Focus("sel-a".into())))
        );
        let second = frame.segments[1];
        assert_eq!(
            press(&frame, second.x + 1., BUTTON_LEFT),
            Some(Press::Act(Action::Focus("sel-b".into())))
        );
    }

    #[test]
    fn should_do_nothing_when_a_left_click_misses_every_segment() {
        let frame = frame(&["a", "b"]);
        for x in [-1., frame.width_points() + 1., f64::NAN] {
            assert_eq!(press(&frame, x, BUTTON_LEFT), None, "{x}");
        }
        assert_eq!(press(&down(), 1., BUTTON_LEFT), None);
    }

    #[test]
    fn should_toggle_the_mode_when_right_clicked_anywhere() {
        assert_eq!(
            press(&frame(&["a"]), -50., BUTTON_RIGHT),
            Some(Press::Act(Action::ToggleMode))
        );
        assert_eq!(
            press(&down(), 1., BUTTON_RIGHT),
            Some(Press::Act(Action::ToggleMode))
        );
    }

    #[test]
    fn should_move_between_sessions_when_the_wheel_turns() {
        let frame = frame(&["a"]);
        assert_eq!(press(&frame, 1., WHEEL_UP), Some(Press::Command("prev")));
        assert_eq!(press(&frame, 1., WHEEL_DOWN), Some(Press::Command("next")));
        // the middle button and the horizontal wheel
        for button in [2, 6, 7, 0] {
            assert_eq!(press(&frame, 1., button), None, "{button}");
        }
    }

    #[test]
    fn should_reserve_the_top_strip_when_anchored_at_the_top() {
        let dock = dock((1920, 1080), 18, 4, false);
        assert_eq!((dock.y, dock.width, dock.height), (0, 1920, 26));
        assert_eq!(dock.strut, [0, 0, 26, 0, 0, 0, 0, 0, 0, 1919, 0, 0]);
    }

    #[test]
    fn should_reserve_the_bottom_strip_when_anchored_at_the_bottom() {
        let dock = dock((1920, 1080), 36, 8, true);
        assert_eq!((dock.y, dock.width, dock.height), (1028, 1920, 52));
        assert_eq!(dock.strut, [0, 0, 0, 52, 0, 0, 0, 0, 0, 0, 0, 1919]);
    }

    #[test]
    fn should_not_overflow_when_the_screen_is_smaller_than_the_dock() {
        let tiny = dock((0, 10), 36, 8, true);
        assert_eq!((tiny.y, tiny.width), (0, 0));
        assert_eq!(tiny.strut[11], 0);
        assert_eq!(dock((100, 100), u16::MAX, 4, false).height, u16::MAX);
    }

    #[test]
    fn should_composite_over_the_background_when_a_pixel_is_clear_or_partial() {
        let mut image = Image::new(3, 1);
        image.rgba[4..8].copy_from_slice(&[0x60, 0x4a, 0x1c, 255]);
        // half covered white, premultiplied
        image.rgba[8..12].copy_from_slice(&[128, 128, 128, 128]);
        let bytes = pixels(&image, [0x10, 0x20, 0x30], false);
        assert_eq!(bytes[..4], [0x30, 0x20, 0x10, 0]);
        assert_eq!(bytes[4..8], [0x1c, 0x4a, 0x60, 0]);
        assert_eq!(bytes[8..12], [128 + 24, 128 + 16, 128 + 8, 0]);
    }

    #[test]
    fn should_write_big_endian_words_when_the_server_is_msb_first() {
        let mut image = Image::new(1, 1);
        image.rgba.copy_from_slice(&[1, 2, 3, 255]);
        assert_eq!(pixels(&image, [0; 3], true), [0, 1, 2, 3]);
        assert_eq!(pixels(&image, [0; 3], false), [3, 2, 1, 0]);
        assert!(pixels(&Image::new(0, 0), [0; 3], false).is_empty());
    }

    #[test]
    fn should_split_the_image_when_it_exceeds_one_request() {
        assert_eq!(rows_per_request(100, 262_140), 655);
        assert_eq!(rows_per_request(100, 424), 1);
        assert_eq!(rows_per_request(0, 4_096), 4_072);
    }

    #[test]
    fn should_fit_no_rows_when_one_row_exceeds_a_request() {
        assert_eq!(rows_per_request(100, 423), 0);
        assert_eq!(rows_per_request(100_000, 4_096), 0);
        assert_eq!(rows_per_request(100, 0), 0);
    }

    #[test]
    fn should_clamp_coordinates_when_they_exceed_the_x11_range() {
        assert_eq!(coordinate(0), 0);
        assert_eq!(coordinate(32_767), i16::MAX);
        assert_eq!(coordinate(40_000), i16::MAX);
        assert_eq!(coordinate(usize::MAX), i16::MAX);
        assert_eq!(dock((100, u16::MAX), 10, 0, true).y, i16::MAX);
    }

    fn scaled(labels: &[&str], scale: f64) -> Frame {
        let polled = frame(labels);
        let strip = Strip {
            width: 1920. / scale,
            height: STRIP_HEIGHT,
            font: CHIP_FONT,
            bottom: true,
        };
        let model = Model {
            up: true,
            sessions: polled.model.sessions,
        };
        render_strip(
            &Palette::DEFAULT,
            &model,
            Mode::Circles,
            scale,
            strip,
            &|_| 0.,
        )
    }

    #[test]
    fn should_span_the_screen_when_the_board_scale_is_one() {
        let frame = scaled(&["a", "b"], 1.);
        assert_eq!((frame.image.width, frame.image.height), (1920, 30));
        let dock = dock((1920, 1080), frame.image.height as u16, 0, true);
        assert_eq!((dock.y, dock.height), (1050, 30));
        assert_eq!(frame_x(14, 0, 1.), 14.);
    }

    #[test]
    fn should_scale_the_dock_and_hits_when_the_board_scale_is_set() {
        for (scale, height) in [(1.5, 45), (2., 60), (3., 90)] {
            let frame = scaled(&["a", "b"], scale);
            assert_eq!((frame.image.width, frame.image.height), (1920, height));
            let dock = dock((1920, 1080), height as u16, 0, true);
            assert_eq!(dock.strut[3], u32::from(dock.height));
            assert_eq!(dock.height as usize, height);
            for (index, segment) in frame.segments.iter().enumerate() {
                let middle = (segment.x + segment.width / 2.) * scale;
                let x = frame_x(middle as i16, 0, scale);
                let target = format!("sel-{}", ["a", "b"][index]);
                assert_eq!(
                    press(&frame, x, BUTTON_LEFT),
                    Some(Press::Act(Action::Focus(target))),
                    "{scale}"
                );
            }
            let last = frame.segments[1];
            let past = ((last.x + last.width) * scale) as i16 + 1;
            assert_eq!(press(&frame, frame_x(past, 0, scale), BUTTON_LEFT), None);
        }
        // 30 pixels into the row is session b at scale 1 and session a at scale 2
        let at = |scale: f64| {
            let frame = scaled(&["a", "b"], scale);
            let start = (frame.segments[0].x * scale) as i16;
            press(&frame, frame_x(start + 30, 0, scale), BUTTON_LEFT)
        };
        // the row is centered, so the screen's left edge misses
        let frame = scaled(&["a", "b"], 1.);
        assert_eq!(frame.segments[0].x, 936.);
        assert_eq!(press(&frame, frame_x(10, 0, 1.), BUTTON_LEFT), None);
        assert_eq!(at(1.), Some(Press::Act(Action::Focus("sel-b".into()))));
        assert_eq!(at(2.), Some(Press::Act(Action::Focus("sel-a".into()))));
    }

    #[test]
    fn should_use_whole_gdk_scales_when_choosing_the_pixel_scale() {
        assert_eq!(scale(None), 1.);
        assert_eq!(scale(Some("2")), 2.);
        assert_eq!(scale(Some(" 3\n")), 3.);
        for bad in ["", "0", "1.5", "-2", "abc", "99"] {
            assert_eq!(scale(Some(bad)), 1., "{bad}");
        }
    }
}
