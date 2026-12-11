use switchboard::{
    bar::palette::Palette,
    board::{self, Entry, Mode, Model, Session},
    model::status::Status,
};

fn chars(text: &str) -> f64 {
    text.chars().count() as f64 * 6.
}

fn model() -> Model {
    Model {
        up: true,
        sessions: vec![Session {
            selector: "sel-a".into(),
            label: "a".into(),
            short: "a".into(),
            status: Status::Working,
            focused: false,
            dim: false,
            remote: false,
            tooltip: "a\nworking".into(),
            card: Default::default(),
        }],
    }
}

fn custom() -> Palette {
    let mut palette = Palette::DEFAULT;
    palette
        .set("working", &["102030", "405060", "708090"])
        .unwrap();
    palette.set("text", &["aabbcc"]).unwrap();
    palette
}

#[test]
fn should_draw_in_the_given_palette_when_rendering_with_one() {
    let frame = board::render_in(&custom(), &model(), Mode::Circles, 2., &chars);
    // the circle's center is its fill
    assert_eq!(frame.image.pixel(15, 18), [0x10, 0x20, 0x30, 255]);
    let chips = board::render_in(&custom(), &model(), Mode::Chips, 2., &chars);
    assert_eq!(chips.labels[0].color, [0xaa, 0xbb, 0xcc, 255]);
}

#[test]
fn should_match_the_default_palette_when_rendering_without_one() {
    let plain = board::render(&model(), Mode::Chips, 2., &chars);
    let default = board::render_in(&Palette::DEFAULT, &model(), Mode::Chips, 2., &chars);
    assert_eq!(plain, default);
}

#[test]
fn should_keep_the_model_and_mode_when_rendering() {
    let frame = board::render(&model(), Mode::Chips, 2., &chars);
    assert_eq!(frame.model, model());
    assert_eq!(frame.mode, Mode::Chips);
}

#[test]
fn should_color_the_menu_dots_from_the_palette_when_building_the_menu() {
    let entries = board::menu_in(&custom(), &model(), Mode::Circles, None, false);
    let Entry::Item(first) = &entries[0] else {
        panic!("{entries:?}")
    };
    assert_eq!(first.dot.unwrap().fill, [0x10, 0x20, 0x30]);
    assert_eq!(first.dot.unwrap().border, [0x40, 0x50, 0x60]);
}
