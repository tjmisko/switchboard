#![cfg(feature = "attention")]

use switchboard::config::{Reader, resolve_readers, resolve_record, resolve_server_patterns};

#[test]
fn should_list_no_readers_when_the_config_names_none() {
    assert_eq!(resolve_readers(None).unwrap(), Vec::new());
    assert_eq!(
        resolve_readers(Some("record history\n")).unwrap(),
        Vec::new()
    );
}

#[test]
fn should_parse_one_reader_when_the_config_has_a_reader_line() {
    let readers =
        resolve_readers(Some("reader limpid limpid limpid  # the page viewer\n")).unwrap();
    assert_eq!(
        readers,
        [Reader {
            name: "limpid".into(),
            comm: "limpid".into(),
            class: "limpid".into()
        }]
    );
}

#[test]
fn should_keep_the_order_when_several_reader_lines_are_given() {
    let readers = resolve_readers(Some("reader a ca xa\nreader b cb xb\n")).unwrap();
    assert_eq!(
        readers.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
}

#[test]
fn should_refuse_the_config_when_a_reader_line_has_too_few_or_too_many_fields() {
    for text in [
        "reader\n",
        "reader limpid\n",
        "reader limpid limpid\n",
        "reader a b c d\n",
    ] {
        let error = resolve_readers(Some(text)).unwrap_err();
        assert!(
            error.to_string().contains("config line 1: reader needs"),
            "{text:?}: {error}"
        );
    }
}

#[test]
fn should_still_resolve_the_other_settings_when_readers_are_configured() {
    let text = "reader limpid limpid limpid\nserver npm run dev\n";
    assert_eq!(
        resolve_server_patterns(Some(text)).unwrap().server,
        ["npm run dev"]
    );
    assert!(resolve_record(Some(text), None, None).is_ok());
}
