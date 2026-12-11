//! The board in the menu bar: an `NSStatusItem` whose image is the rendered frame,
//! CoreText for the chip labels, and an `NSMenu` built from the frame's entries.
//! Objective-C dispatch and Core Foundation ownership come from `sys::macos`.

use super::{
    Act, Action, Board, CHIP_FONT, Entry, Frame, Image, Label, Poll, SCALE, dot, ease_out, hit,
    wire,
};
use crate::sys::macos::appkit::{
    self, Id, class, class_addMethod, ns_string, objc_allocateClassPair, objc_registerClassPair,
    release, sel_registerName, send, shared_application, with_pool,
};
use crate::sys::macos::cf::{self, CfRef};
use crate::sys::macos::hotkeys::install_hotkeys;
use crate::sys::macos::open_url;
use crate::{config, keys};
use std::cell::RefCell;
use std::ffi::c_void;
use std::io;

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Size {
    width: f64,
    height: f64,
}

#[link(name = "CoreText", kind = "framework")]
// SAFETY: these match the CoreText headers; the statics are constants the framework sets before main.
unsafe extern "C" {
    fn CTFontCreateUIFontForLanguage(kind: u32, size: f64, language: CfRef) -> CfRef;
    fn CTLineCreateWithAttributedString(text: CfRef) -> CfRef;
    fn CTLineGetTypographicBounds(
        line: CfRef,
        ascent: *mut f64,
        descent: *mut f64,
        leading: *mut f64,
    ) -> f64;
    fn CTLineDraw(line: CfRef, context: CfRef);
    static kCTFontAttributeName: CfRef;
    static kCTForegroundColorFromContextAttributeName: CfRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
// SAFETY: these match the CoreGraphics headers; the static is a constant the framework sets before main.
unsafe extern "C" {
    fn CGColorSpaceCreateWithName(name: CfRef) -> CfRef;
    fn CGColorSpaceRelease(space: CfRef);
    fn CGDataProviderCreateWithCFData(data: CfRef) -> CfRef;
    fn CGDataProviderRelease(provider: CfRef);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: CfRef,
        bitmap_info: u32,
        provider: CfRef,
        decode: *const f64,
        interpolate: u8,
        intent: i32,
    ) -> CfRef;
    fn CGImageRelease(image: CfRef);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CfRef,
        bitmap_info: u32,
    ) -> CfRef;
    fn CGContextScaleCTM(context: CfRef, sx: f64, sy: f64);
    fn CGContextSetRGBFillColor(context: CfRef, r: f64, g: f64, b: f64, a: f64);
    fn CGContextSetTextPosition(context: CfRef, x: f64, y: f64);
    fn CGContextRelease(context: CfRef);
    #[cfg(test)]
    fn CGSessionCopyCurrentDictionary() -> CfRef;
    static kCGColorSpaceSRGB: CfRef;
}

const FONT_SYSTEM: u32 = 2;
/// `kCGImageAlphaPremultipliedLast` with the default byte order: R, G, B, A in memory.
const PREMULTIPLIED_LAST: u32 = 1;
const VARIABLE_LENGTH: f64 = -1.;
const LEFT_MOUSE_UP_MASK: u64 = 1 << 2;
const RIGHT_MOUSE_UP_MASK: u64 = 1 << 4;
const RIGHT_MOUSE_DOWN: usize = 3;
const RIGHT_MOUSE_UP: usize = 4;
const CONTROL_KEY: usize = 1 << 18;
/// Space on each side of the image inside the status button.
const BUTTON_PAD: f64 = 4.;
const REFRESH_SECONDS: f64 = 0.25;
/// How long the status item eases between widths, and how often it steps meanwhile.
const TRANSITION_SECONDS: f64 = 0.15;
const TRANSITION_STEP_SECONDS: f64 = 1. / 60.;
/// Width changes smaller than this, in points, apply at once.
const TRANSITION_MIN_POINTS: f64 = 0.5;

/// A CTLine of `text` in the chip font, drawn in the context's fill color.
unsafe fn text_line(text: &str) -> CfRef {
    // SAFETY: created objects are held in `Owned` or retained by the dictionary and attributed string; the
    // returned line follows the Create rule, so the caller must release it.
    unsafe {
        let font = cf::Owned(CTFontCreateUIFontForLanguage(
            FONT_SYSTEM,
            CHIP_FONT,
            std::ptr::null(),
        ));
        let attributes = cf::dictionary(
            &[
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
            ],
            &[font.0, cf::kCFBooleanTrue],
        );
        let string = cf::string(text);
        let attributed = cf::Owned(cf::CFAttributedStringCreate(
            std::ptr::null(),
            string.0,
            attributes.0,
        ));
        CTLineCreateWithAttributedString(attributed.0)
    }
}

/// Width in points of `text` in the chip font.
pub fn text_width(text: &str) -> f64 {
    // SAFETY: the line is created and released here.
    unsafe {
        let line = text_line(text);
        let width = CTLineGetTypographicBounds(
            line,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        cf::CFRelease(line);
        width
    }
}

/// Draw the labels over the image, vertically centered, with CoreText.
fn draw_labels(image: &mut Image, labels: &[Label], scale: f64) {
    if labels.is_empty() {
        return;
    }
    // SAFETY: the context draws into `image.rgba` and is released before it is used again.
    unsafe {
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let context = CGBitmapContextCreate(
            image.rgba.as_mut_ptr().cast(),
            image.width,
            image.height,
            8,
            image.width * 4,
            space,
            PREMULTIPLIED_LAST,
        );
        CGColorSpaceRelease(space);
        if context.is_null() {
            return;
        }
        CGContextScaleCTM(context, scale, scale);
        let height = image.height as f64 / scale;
        for label in labels {
            let line = text_line(&label.text);
            let (mut ascent, mut descent) = (0., 0.);
            CTLineGetTypographicBounds(line, &mut ascent, &mut descent, std::ptr::null_mut());
            let [r, g, b, a] = label.color.map(|c| f64::from(c) / 255.);
            CGContextSetRGBFillColor(context, r, g, b, a);
            CGContextSetTextPosition(context, label.x, (height - ascent - descent) / 2. + descent);
            CTLineDraw(line, context);
            cf::CFRelease(line);
        }
        CGContextRelease(context);
    }
}

/// An owned NSImage of `image`, `scale` pixels per point; null when it is empty.
unsafe fn ns_image(image: &Image, scale: f64) -> Id {
    if image.width == 0 || image.height == 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: CFDataCreate copies `image.rgba`; each CG object is released once after the next one retains it,
    // and the returned NSImage is owned by the caller.
    unsafe {
        let data = cf::Owned(cf::CFDataCreate(
            std::ptr::null(),
            image.rgba.as_ptr(),
            image.rgba.len() as isize,
        ));
        let provider = CGDataProviderCreateWithCFData(data.0);
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let picture = CGImageCreate(
            image.width,
            image.height,
            8,
            32,
            image.width * 4,
            space,
            PREMULTIPLIED_LAST,
            provider,
            std::ptr::null(),
            0,
            0,
        );
        CGColorSpaceRelease(space);
        CGDataProviderRelease(provider);
        if picture.is_null() {
            return std::ptr::null_mut();
        }
        let size = Size {
            width: image.width as f64 / scale,
            height: image.height as f64 / scale,
        };
        let allocated = send!(Id; class(c"NSImage"), "alloc");
        let made = send!(Id; allocated, "initWithCGImage:size:", picture => CfRef, size => Size);
        CGImageRelease(picture);
        made
    }
}

/// Everything the status item callbacks reach; touched only on the main thread.
struct Ui {
    poll: Poll,
    act: std::rc::Rc<dyn Fn(Action)>,
    /// Set while the menu is on screen; the item keeps its length then.
    menu_open: bool,
    item: Id,
    button: Id,
    target: Id,
    frame: Option<Frame>,
    /// The actions of the menu on screen, by item tag.
    menu: Vec<Option<Action>>,
    /// Width in points the item shows now, between frames while a transition runs.
    shown_width: f64,
    transition: Option<Transition>,
    /// The timer stepping `transition`; null when none runs.
    transition_timer: CfRef,
}

/// An eased change of the item's width, started at a `CFAbsoluteTime`.
#[derive(Clone, Copy)]
struct Transition {
    from: f64,
    to: f64,
    started: f64,
}

impl Transition {
    /// The width at `now`, and whether the transition has finished.
    fn width_at(&self, now: f64) -> (f64, bool) {
        let progress = (now - self.started) / TRANSITION_SECONDS;
        if progress >= 1. {
            return (self.to, true);
        }
        (
            self.from + (self.to - self.from) * ease_out(progress),
            false,
        )
    }
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<T>(body: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    UI.with_borrow_mut(|ui| ui.as_mut().map(body))
}

/// Poll for a new frame and put it on the status item. State is read and written
/// inside `with_ui`; AppKit is called outside it, since a call can re-enter a callback.
fn refresh() {
    with_pool(|| {
        let Some((button, mut frame, menu_open)) =
            with_ui(|ui| Some((ui.button, (ui.poll)()?, ui.menu_open))).flatten()
        else {
            return;
        };
        draw_labels(&mut frame.image, &frame.labels, frame.scale);
        // SAFETY: AppKit call on the main thread with the button `show` retained.
        unsafe { send!((); button, "setToolTip:", ns_string(&frame.tooltip) => Id) };
        with_ui(|ui| ui.frame = Some(frame));
        // The item keeps its length while the menu is open; `show_menu` eases it
        // when the menu closes, since a choice such as switching to chips redraws
        // during the menu and no later poll brings that frame back.
        if menu_open {
            show_width(None);
        } else {
            ease_to_frame();
        }
    });
}

/// Start easing the item toward the current frame's width, from the width it shows now.
fn ease_to_frame() {
    // SAFETY: reads the clock.
    let now = unsafe { cf::CFAbsoluteTimeGetCurrent() };
    let Some(timer_needed) = with_ui(|ui| {
        let to = ui.frame.as_ref()?.width_points();
        if (to - ui.shown_width).abs() < TRANSITION_MIN_POINTS {
            ui.transition = None;
            return Some(None);
        }
        ui.transition = Some(Transition {
            from: ui.shown_width,
            to,
            started: now,
        });
        Some(Some(ui.transition_timer.is_null()))
    })
    .flatten() else {
        return;
    };
    let Some(timer_needed) = timer_needed else {
        stop_transition_timer();
        show_width(None);
        return;
    };
    if timer_needed {
        start_transition_timer();
    }
    step_transition();
}

/// Show the frame `width` points wide, cropped or padded on the right; None means the
/// frame's own width, or the width already shown while the menu is open.
fn show_width(width: Option<f64>) {
    let Some((item, button, image, scale)) = with_ui(|ui| {
        let frame = ui.frame.as_ref()?;
        let width = match (width, ui.menu_open) {
            (Some(width), _) => width,
            (None, true) => ui.shown_width,
            (None, false) => frame.width_points(),
        };
        ui.shown_width = width;
        let pixels = (width * frame.scale).round().max(0.) as usize;
        Some((
            ui.item,
            ui.button,
            frame.image.fit_width(pixels),
            frame.scale,
        ))
    })
    .flatten() else {
        return;
    };
    // SAFETY: AppKit calls on the main thread with objects `show` retained. The image is
    // exactly the item's content width, so the button draws it from the left padding,
    // where the frame's segments put the click targets.
    unsafe {
        let made = ns_image(&image, scale);
        send!((); button, "setImage:", made => Id);
        if !made.is_null() {
            release(made);
        }
        let length = image.width as f64 / scale + 2. * BUTTON_PAD;
        send!((); item, "setLength:", length => f64);
    }
}

fn step_transition() {
    // SAFETY: reads the clock.
    let now = unsafe { cf::CFAbsoluteTimeGetCurrent() };
    let Some(step) = with_ui(|ui| {
        let transition = ui.transition?;
        let (width, done) = transition.width_at(now);
        if done {
            ui.transition = None;
        }
        Some((width, done))
    })
    .flatten() else {
        stop_transition_timer();
        return;
    };
    let (width, done) = step;
    show_width(Some(width));
    if done {
        stop_transition_timer();
    }
}

extern "C" fn transition_fired(_timer: CfRef, _info: *mut c_void) {
    with_pool(step_transition);
}

fn start_transition_timer() {
    // SAFETY: the timer is created, added to the main run loop, and kept in `Ui` until
    // `stop_transition_timer` invalidates and releases it.
    let timer = unsafe {
        let timer = cf::CFRunLoopTimerCreate(
            std::ptr::null(),
            cf::CFAbsoluteTimeGetCurrent() + TRANSITION_STEP_SECONDS,
            TRANSITION_STEP_SECONDS,
            0,
            0,
            transition_fired,
            std::ptr::null_mut(),
        );
        cf::CFRunLoopAddTimer(cf::CFRunLoopGetMain(), timer, cf::kCFRunLoopCommonModes);
        timer
    };
    with_ui(|ui| ui.transition_timer = timer);
}

fn stop_transition_timer() {
    let timer = with_ui(|ui| std::mem::replace(&mut ui.transition_timer, std::ptr::null()));
    let Some(timer) = timer.filter(|t| !t.is_null()) else {
        return;
    };
    // SAFETY: the timer came from `start_transition_timer` and is released once here.
    unsafe {
        cf::CFRunLoopTimerInvalidate(timer);
        cf::CFRelease(timer);
    }
}

fn act(action: Action) {
    if let Some(act) = with_ui(|ui| ui.act.clone()) {
        act(action);
    }
    refresh();
}

extern "C" fn refresh_fired(_timer: CfRef, _info: *mut c_void) {
    refresh();
}

extern "C" fn status_clicked(_this: Id, _selector: Id, button: Id) {
    with_pool(|| {
        // SAFETY: AppKit calls on the main thread; the event is the one being delivered.
        let (menu_wanted, x) = unsafe {
            let event = send!(Id; shared_application(), "currentEvent");
            if event.is_null() {
                return;
            }
            let kind = send!(usize; event, "type");
            let flags = send!(usize; event, "modifierFlags");
            // The event delivered to a status item action carries no usable location, so
            // convert the pointer from screen to button coordinates. Only 16-byte
            // `Point`s cross `objc_msgSend`; a `Rect` return needs `_stret` on x86_64.
            let pointer = send!(Point; class(c"NSEvent"), "mouseLocation");
            let window = send!(Id; button, "window");
            let in_window = send!(Point; window, "convertPointFromScreen:", pointer => Point);
            let in_button = send!(Point; button, "convertPoint:fromView:", in_window => Point, std::ptr::null_mut() => Id);
            (
                matches!(kind, RIGHT_MOUSE_DOWN | RIGHT_MOUSE_UP) || flags & CONTROL_KEY != 0,
                in_button.x - BUTTON_PAD,
            )
        };
        let target = with_ui(|ui| {
            let frame = ui.frame.as_ref()?;
            let index = hit(&frame.segments, x)?;
            frame.targets.get(index).cloned()
        })
        .flatten();
        match target {
            Some(selector) if !menu_wanted => act(Action::Focus(selector)),
            _ => show_menu(),
        }
    });
}

extern "C" fn menu_chosen(_this: Id, _selector: Id, sender: Id) {
    // SAFETY: `sender` is the NSMenuItem that was chosen.
    let tag = unsafe { send!(isize; sender, "tag") };
    let chosen = with_ui(|ui| {
        usize::try_from(tag)
            .ok()
            .and_then(|tag| ui.menu.get(tag).cloned())
    })
    .flatten()
    .flatten();
    if let Some(action) = chosen {
        act(action);
    }
}

/// Pop up the menu from the status item; returns when it closes.
fn show_menu() {
    let Some((entries, item, button, target)) = with_ui(|ui| {
        Some((
            ui.frame.as_ref()?.menu.clone(),
            ui.item,
            ui.button,
            ui.target,
        ))
    })
    .flatten() else {
        return;
    };
    // SAFETY: AppKit calls on the main thread; every object made here is released.
    unsafe {
        let menu = send!(Id; send!(Id; class(c"NSMenu"), "alloc"), "init");
        send!((); menu, "setAutoenablesItems:", 0 => i8);
        let mut actions = Vec::new();
        for (tag, entry) in entries.iter().enumerate() {
            match entry {
                Entry::Separator => {
                    send!((); menu, "addItem:", send!(Id; class(c"NSMenuItem"), "separatorItem") => Id);
                    actions.push(None);
                }
                Entry::Item(entry) => {
                    let made = send!(Id; class(c"NSMenuItem"), "alloc");
                    let chosen = sel_registerName(c"menuChosen:".as_ptr());
                    let made = send!(Id; made, "initWithTitle:action:keyEquivalent:",
                        ns_string(&entry.title) => Id, chosen => Id, ns_string("") => Id);
                    send!((); made, "setTag:", tag as isize => isize);
                    send!((); made, "setTarget:", target => Id);
                    send!((); made, "setEnabled:", entry.action.is_some() as i8 => i8);
                    send!((); made, "setState:", entry.checked as isize => isize);
                    if let Some(style) = entry.dot {
                        let dot = ns_image(&dot(style, SCALE), SCALE);
                        if !dot.is_null() {
                            send!((); made, "setImage:", dot => Id);
                            release(dot);
                        }
                    }
                    send!((); menu, "addItem:", made => Id);
                    release(made);
                    actions.push(entry.action.clone());
                }
            }
        }
        with_ui(|ui| {
            ui.menu = actions;
            ui.transition = None;
        });
        // The item holds still under the menu; `ease_to_frame` resumes from where it stopped.
        stop_transition_timer();
        // A status item shows its menu when clicked; the action does not run while one is set.
        send!((); item, "setMenu:", menu => Id);
        with_ui(|ui| ui.menu_open = true);
        send!((); button, "performClick:", std::ptr::null_mut() => Id);
        with_ui(|ui| ui.menu_open = false);
        send!((); item, "setMenu:", std::ptr::null_mut() => Id);
        release(menu);
        ease_to_frame();
    }
}

/// The Objective-C class that receives clicks and menu choices, made once.
unsafe fn make_target() -> io::Result<Id> {
    // SAFETY: the class is checked for null before methods are added, and the `v@:@` encoding matches the
    // `extern "C" fn(Id, Id, Id)` handlers.
    unsafe {
        let name = c"SwitchboardBoardTarget";
        let mut class = appkit::class(name);
        if class.is_null() {
            class = objc_allocateClassPair(appkit::class(c"NSObject"), name.as_ptr(), 0);
            if class.is_null() {
                return Err(io::Error::other("cannot create the click target class"));
            }
            let clicked: extern "C" fn(Id, Id, Id) = status_clicked;
            let chosen: extern "C" fn(Id, Id, Id) = menu_chosen;
            class_addMethod(
                class,
                sel_registerName(c"statusClicked:".as_ptr()),
                clicked as *const c_void,
                c"v@:@".as_ptr(),
            );
            class_addMethod(
                class,
                sel_registerName(c"menuChosen:".as_ptr()),
                chosen as *const c_void,
                c"v@:@".as_ptr(),
            );
            objc_registerClassPair(class);
        }
        Ok(send!(Id; send!(Id; class, "alloc"), "init"))
    }
}

/// Run the menu-bar board and hotkeys on the main thread until AppKit exits.
pub fn show(
    hotkeys: &[(u32, u32)],
    on_press: impl Fn(usize) + 'static,
    poll: Poll,
    act: Act,
) -> io::Result<()> {
    if !hotkeys.is_empty() {
        match install_hotkeys("switchboard ui", hotkeys, on_press) {
            Ok(0) => {
                eprintln!("switchboard ui: no hotkey registered; another process may hold them")
            }
            Ok(_) => {}
            Err(error) => eprintln!("switchboard ui: hotkeys: {error}"),
        }
    }
    // SAFETY: AppKit calls on the main thread; the retained objects live for the process.
    unsafe {
        let target = make_target()?;
        let bar = send!(Id; class(c"NSStatusBar"), "systemStatusBar");
        let item = send!(Id; bar, "statusItemWithLength:", VARIABLE_LENGTH => f64);
        let button = if item.is_null() {
            item
        } else {
            send!(Id; item, "button")
        };
        if button.is_null() {
            return Err(io::Error::other(
                "no menu bar status item; is there a GUI session?",
            ));
        }
        send!(Id; item, "retain");
        send!((); button, "setTarget:", target => Id);
        send!((); button, "setAction:", sel_registerName(c"statusClicked:".as_ptr()) => Id);
        send!(isize; button, "sendActionOn:", LEFT_MOUSE_UP_MASK | RIGHT_MOUSE_UP_MASK => u64);
        UI.set(Some(Ui {
            poll,
            act: act.into(),
            menu_open: false,
            item,
            button,
            target,
            frame: None,
            menu: Vec::new(),
            shown_width: 0.,
            transition: None,
            transition_timer: std::ptr::null(),
        }));
        refresh();
        let timer = cf::CFRunLoopTimerCreate(
            std::ptr::null(),
            cf::CFAbsoluteTimeGetCurrent() + REFRESH_SECONDS,
            REFRESH_SECONDS,
            0,
            0,
            refresh_fired,
            std::ptr::null_mut(),
        );
        cf::CFRunLoopAddTimer(cf::CFRunLoopGetMain(), timer, cf::kCFRunLoopCommonModes);
        appkit::run_application(appkit::ACTIVATION_POLICY_ACCESSORY);
    }
    Ok(())
}

/// Run the hotkeys and the menu-bar board in this process, on the main thread.
pub fn run() -> io::Result<()> {
    let bindings = keys::load().unwrap_or_else(|error| {
        eprintln!("switchboard ui: hotkeys disabled: {error}");
        Vec::new()
    });
    let commands = keys::spawn_dispatch("switchboard ui")?;
    let attention = bindings
        .iter()
        .find(|b| b.command == "attention")
        .map(keys::Binding::combo);
    let dashboard = config::listen_address()?;
    let board = Board::new(
        config::feed_path(),
        attention,
        dashboard.is_some(),
        Box::new(text_width),
    );
    let (poll, act) = wire(
        board,
        commands.clone(),
        dashboard,
        |url| match crate::app_window::open(url) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => open_url(url),
            other => other,
        },
    );
    let hotkeys: Vec<(u32, u32)> = bindings.iter().map(|b| (b.modifiers, b.keycode)).collect();
    let on_press = move |index: usize| {
        if let Some(binding) = bindings.get(index) {
            let _ = commands.try_send(binding.command.clone());
        }
    };
    show(&hotkeys, on_press, poll, act)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Mode, Model, Session, render};

    #[test]
    fn should_ease_between_widths_and_finish_when_the_duration_passes() {
        let transition = Transition {
            from: 20.,
            to: 120.,
            started: 100.,
        };
        assert_eq!(transition.width_at(100.), (20., false));
        let (midway, done) = transition.width_at(100. + TRANSITION_SECONDS / 2.);
        assert!(!done && midway > 70. && midway < 120., "{midway}");
        assert_eq!(transition.width_at(100. + TRANSITION_SECONDS), (120., true));
        assert_eq!(transition.width_at(500.), (120., true));
    }

    #[test]
    fn should_shrink_and_hold_the_start_when_the_clock_is_before_the_start() {
        let shrink = Transition {
            from: 120.,
            to: 20.,
            started: 100.,
        };
        let (midway, _) = shrink.width_at(100. + TRANSITION_SECONDS / 2.);
        assert!(midway < 70. && midway > 20., "{midway}");
        assert_eq!(shrink.width_at(50.), (120., false));
    }

    #[test]
    fn should_measure_text_when_drawing_chips() {
        let (short, long) = (text_width("ab"), text_width("abcdefghij"));
        assert!(short > 0. && long > short * 3., "{short} {long}");
        assert_eq!(text_width(""), 0.);
    }

    #[test]
    fn should_draw_labels_over_the_shapes_when_chips_have_text() {
        let mut model_frame = render(
            &Model {
                up: true,
                sessions: vec![Session {
                    selector: "s".into(),
                    label: "mm".into(),
                    short: "mm".into(),
                    status: crate::model::status::Status::Idle,
                    focused: false,
                    dim: false,
                    remote: false,
                    tooltip: String::new(),
                    card: crate::bar::card::Card::default(),
                }],
            },
            Mode::Chips,
            SCALE,
            &text_width,
        );
        let plain = model_frame.image.clone();
        draw_labels(
            &mut model_frame.image,
            &model_frame.labels,
            model_frame.scale,
        );
        assert_ne!(model_frame.image, plain);
        // the corner stays transparent
        assert_eq!(model_frame.image.pixel(0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn should_make_a_status_image_when_in_gui_session() {
        // SAFETY: only asks whether a window server session exists.
        let session = unsafe { CGSessionCopyCurrentDictionary() };
        if std::env::var_os("SSH_CONNECTION").is_some() || session.is_null() {
            return;
        }
        let frame = render(
            &Model {
                up: false,
                sessions: vec![],
            },
            Mode::Circles,
            SCALE,
            &text_width,
        );
        // SAFETY: AppKit objects made and released here; the image is thread-safe to create.
        unsafe {
            let image = ns_image(&frame.image, frame.scale);
            assert!(!image.is_null());
            let size = send!(Size; image, "size");
            assert_eq!(size.height, frame.height_points());
            assert!(size.height > 20.);
            release(image);
        }
    }
}
