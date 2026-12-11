use switchboard::nav::{
    PaneState,
    commands::{Command, UNKNOWN, Verb, parse},
};

#[test]
fn should_parse_every_documented_verb_into_a_command() {
    assert_eq!(parse("metrics"), Ok(Command::Metrics));
    assert_eq!(parse("list"), Ok(Command::List));
    assert_eq!(
        parse("mode all"),
        Ok(Command::Mode {
            attention_only: false
        })
    );
    assert_eq!(
        parse("mode attention"),
        Ok(Command::Mode {
            attention_only: true
        })
    );
    assert_eq!(parse("next"), Ok(Command::Navigate(Verb::Next)));
    assert_eq!(parse("prev"), Ok(Command::Navigate(Verb::Prev)));
    assert_eq!(parse("cycle"), Ok(Command::Navigate(Verb::Cycle)));
    assert_eq!(parse("attention"), Ok(Command::Navigate(Verb::Attention)));
    assert_eq!(
        parse("focus 7:1"),
        Ok(Command::Navigate(Verb::Focus("7:1".into())))
    );
    assert_eq!(
        parse("pane-state 1 2 3 true"),
        Ok(Command::PaneState(PaneState {
            gui: 1,
            window: 2,
            pane: 3,
            focused: true,
            seen_ms: None,
        }))
    );
    assert_eq!(
        parse("pane-bind host:a 1 2 3"),
        Ok(Command::PaneBind {
            value: "host:a".into(),
            pane: (1, 2, 3)
        })
    );
}

#[test]
fn should_reject_pane_state_when_a_field_is_missing() {
    for text in [
        "pane-state 1 2 3",
        "pane-state 1 2 3 maybe",
        "pane-state 1 2 3 true x",
        "pane-state ",
    ] {
        assert_eq!(
            parse(text),
            Err("usage: pane-state GUI WINDOW PANE true|false [SEEN_MS]"),
            "{text:?}"
        );
    }
}

#[test]
fn should_reject_pane_bind_when_a_field_is_missing() {
    for text in [
        "pane-bind host:a 1 2",
        "pane-bind ",
        "pane-bind host:a 1 2 x",
    ] {
        assert_eq!(
            parse(text),
            Err("usage: pane-bind VALUE GUI WINDOW PANE"),
            "{text:?}"
        );
    }
}

#[test]
fn should_answer_unknown_when_the_text_is_not_a_verb() {
    for text in [
        "bar",
        "",
        "focus",
        "NEXT",
        "mode",
        "mode  all",
        "pane-state",
        "next ",
    ] {
        assert_eq!(parse(text), Err(UNKNOWN), "{text:?}");
    }
}

#[test]
fn should_round_trip_a_verb_to_its_wire_text_when_choosing_a_target() {
    for text in [
        "next",
        "prev",
        "cycle",
        "attention",
        "focus host:x",
        "focus ",
    ] {
        let Ok(Command::Navigate(verb)) = parse(text) else {
            panic!("{text:?}");
        };
        assert_eq!(verb.text(), text);
    }
}
