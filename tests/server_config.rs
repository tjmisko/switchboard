use switchboard::config::{resolve_record, resolve_server_patterns, resolve_summarize};

fn parsed(text: &str) -> switchboard::config::ServerPatterns {
    resolve_server_patterns(Some(text)).unwrap()
}

fn rejected(text: &str) -> String {
    resolve_server_patterns(Some(text)).unwrap_err().to_string()
}

#[test]
fn should_give_no_patterns_when_there_is_no_config_file() {
    let none = resolve_server_patterns(None).unwrap();
    assert!(none.server.is_empty() && none.work.is_empty());
}

#[test]
fn should_collect_every_server_and_work_line_when_the_keys_repeat() {
    let got = parsed(
        "server zola serve\nwork npm run start  # keep\nserver  make   watch\nwork tail -f\nserver zola serve\n",
    );
    assert_eq!(got.server, ["zola serve", "make watch", "zola serve"]);
    assert_eq!(got.work, ["npm run start", "tail -f"]);
}

#[test]
fn should_reject_a_server_or_work_line_when_its_value_is_empty() {
    assert!(rejected("server\n").contains("line 1: server needs a command prefix"));
    assert!(rejected("record nothing\nwork   \n").contains("line 2: work needs a command prefix"));
    assert!(rejected("server # only a comment\n").contains("server needs"));
}

#[test]
fn should_collect_every_wrapper_line_when_the_key_repeats() {
    let got =
        parsed("wrapper queue   run  # unwrap\nserver zola serve\nwrapper ./scripts/remote\n");
    assert_eq!(got.wrapper, ["queue run", "./scripts/remote"]);
    assert_eq!(got.server, ["zola serve"]);
    assert!(got.work.is_empty());
    assert!(resolve_server_patterns(None).unwrap().wrapper.is_empty());
}

#[test]
fn should_reject_a_wrapper_line_when_its_value_is_empty() {
    assert!(rejected("server a\nwrapper\n").contains("line 2: wrapper needs a command prefix"));
    assert!(rejected("wrapper # only a comment\n").contains("wrapper needs"));
    assert!(rejected("wrappers queue run\n").contains("unknown key wrappers"));
}

#[test]
fn should_still_reject_other_keys_when_they_repeat_or_are_unknown() {
    assert!(rejected("server a\nlisten off\nlisten off\n").contains("line 3: listen is set twice"));
    assert!(rejected("summarize x\nsummarize y\n").contains("summarize is set twice"));
    assert!(rejected("servers a\n").contains("unknown key servers"));
    assert!(rejected("record nothing\nrecord nothing\n").contains("record is set twice"));
    assert!(rejected("record bogus\n").contains("record must be"));
}

#[test]
fn should_leave_other_settings_alone_when_the_file_has_server_lines() {
    let text = "server zola serve\nwork npm start\nsummarize off\nrecord nothing\nlisten off\n";
    assert_eq!(resolve_summarize(Some(text), None).unwrap(), None);
    assert!(resolve_record(Some(text), None, None).is_ok());
}
