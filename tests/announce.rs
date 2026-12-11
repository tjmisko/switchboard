mod common;

use switchboard::{announce, process::ProcessKey};

#[test]
fn should_detect_an_ssh_session_when_the_environment_has_a_connection() {
    assert!(announce::ssh_session(
        b"HOME=/x\0SSH_CONNECTION=1.2.3.4 5 6.7.8.9 22\0TERM=xterm\0"
    ));
    assert!(announce::ssh_session(b"SSH_CLIENT=1.2.3.4 5 22"));
}

#[test]
fn should_not_detect_an_ssh_session_when_the_variable_is_empty_or_absent() {
    assert!(!announce::ssh_session(b"HOME=/x\0TERM=xterm\0"));
    assert!(!announce::ssh_session(b"SSH_CONNECTION=\0"));
    assert!(!announce::ssh_session(b"NOT_SSH_CONNECTION=1\0"));
    assert!(!announce::ssh_session(b""));
}

#[test]
fn should_wrap_the_value_in_an_osc_1337_user_var_when_it_is_valid() {
    let bytes = announce::user_var("foo").unwrap();
    assert_eq!(bytes, b"\x1b]1337;SetUserVar=SWITCHBOARD_SESSION=Zm9v\x07");
}

#[test]
fn should_pad_the_base64_when_the_value_length_is_not_a_multiple_of_three() {
    assert!(announce::user_var("f").unwrap().ends_with(b"Zg==\x07"));
    assert!(announce::user_var("fo").unwrap().ends_with(b"Zm8=\x07"));
}

#[test]
fn should_refuse_the_value_when_it_is_empty_oversized_or_has_control_characters() {
    assert_eq!(announce::user_var(""), None);
    assert_eq!(announce::user_var(&"a".repeat(513)), None);
    assert_eq!(announce::user_var("a\x07b"), None);
    assert_eq!(announce::user_var("a\nb"), None);
    assert!(announce::user_var(&"a".repeat(512)).is_some());
}

#[test]
fn should_name_the_host_and_lifetime_when_building_the_session_value() {
    let key = ProcessKey {
        pid: 42,
        starttime: 100,
        boot: 1,
    };
    assert_eq!(
        announce::session_value("box", key),
        "box:boot:00000000000000000000000000000001:pid:42:start:100"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn should_decode_pts_numbers_when_the_tty_is_a_unix98_slave() {
    assert_eq!(
        announce::tty_path(34819).unwrap().to_str(),
        Some("/dev/pts/3")
    );
    assert_eq!(
        announce::tty_path(35116).unwrap().to_str(),
        Some("/dev/pts/300")
    );
}

#[test]
fn should_refuse_a_tty_path_when_the_device_is_not_a_pts() {
    assert_eq!(announce::tty_path(0), None);
    assert_eq!(announce::tty_path(1024 + 1), None);
}

#[test]
fn should_write_the_sequence_when_the_target_is_our_own_file() {
    let dir = common::scratch(format!("switchboard-announce-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tty");
    std::fs::write(&path, b"").unwrap();
    announce::write_to(&path, b"\x1b]1337;x\x07").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"\x1b]1337;x\x07");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_fail_without_hanging_when_the_tty_does_not_exist() {
    assert!(announce::write_to(std::path::Path::new("/nonexistent/pts/9"), b"x").is_err());
}

const PLAIN_FOO: &[u8] = b"\x1b]1337;SetUserVar=SWITCHBOARD_SESSION=Zm9v\x07";
const WRAPPED_FOO: &[u8] = b"\x1bPtmux;\x1b\x1b]1337;SetUserVar=SWITCHBOARD_SESSION=Zm9v\x07\x1b\\";

#[test]
fn should_detect_tmux_when_the_environment_has_a_tmux_socket() {
    assert!(announce::tmux_session(
        b"HOME=/x\0TMUX=/tmp/tmux-1000/default,123,0\0"
    ));
    assert!(announce::tmux_session(b"TMUX=x"));
}

#[test]
fn should_not_detect_tmux_when_the_variable_is_empty_absent_or_only_a_prefix() {
    for environ in [
        &b"TMUX=\0"[..],
        b"TMUX\0",
        b"TMUX_PANE=%1\0",
        b"XTMUX=1\0",
        b"NOT_TMUX=1\0",
        b"",
        b"\0\0\0",
    ] {
        assert!(!announce::tmux_session(environ));
    }
}

#[test]
fn should_wrap_a_sequence_in_tmux_passthrough_when_asked() {
    assert_eq!(announce::tmux_passthrough(PLAIN_FOO), WRAPPED_FOO);
}

#[test]
fn should_double_every_escape_when_wrapping_for_tmux() {
    assert_eq!(
        announce::tmux_passthrough(b"\x1ba\x1b\x1bb"),
        b"\x1bPtmux;\x1b\x1ba\x1b\x1b\x1b\x1bb\x1b\\"
    );
    assert_eq!(announce::tmux_passthrough(b""), b"\x1bPtmux;\x1b\\");
}

#[test]
fn should_announce_the_plain_sequence_when_the_ssh_session_is_not_in_tmux() {
    let bytes = announce::announcement(b"SSH_CONNECTION=1 2 3 4\0", "foo").unwrap();
    assert_eq!(bytes, PLAIN_FOO);
    assert_eq!(bytes, announce::user_var("foo").unwrap());
}

#[test]
fn should_announce_the_wrapped_sequence_when_the_ssh_session_is_in_tmux() {
    assert_eq!(
        announce::announcement(b"SSH_CLIENT=1 2 22\0TMUX=/tmp/t,1,0\0", "foo").unwrap(),
        WRAPPED_FOO
    );
}

#[test]
fn should_not_announce_when_a_tmux_session_has_no_ssh_variables() {
    assert_eq!(
        announce::announcement(b"TMUX=/tmp/t,1,0\0HOME=/x\0", "foo"),
        None
    );
}

#[test]
fn should_not_announce_when_the_value_is_invalid_even_in_tmux() {
    let environ = b"SSH_CONNECTION=1\0TMUX=/tmp/t,1,0\0";
    assert_eq!(announce::announcement(environ, ""), None);
    assert_eq!(announce::announcement(environ, "a\x1bb"), None);
    assert_eq!(announce::announcement(environ, &"a".repeat(513)), None);
}

#[test]
fn should_not_announce_when_the_environ_is_malformed() {
    for environ in [
        &b""[..],
        b"\0",
        b"\xff\xfe\0TMUX\0SSH_CONNECTION\0",
        b"SSH_CONNECTION=\0TMUX=x\0",
    ] {
        assert_eq!(announce::announcement(environ, "foo"), None);
    }
}

#[test]
fn should_announce_when_the_environ_has_non_utf8_bytes_and_valid_variables() {
    assert_eq!(
        announce::announcement(b"\xff=\xfe\0SSH_CONNECTION=a\0TMUX=b", "foo").unwrap(),
        WRAPPED_FOO
    );
}

#[test]
fn should_wrap_once_with_four_escapes_when_the_value_is_the_maximum_length() {
    let bytes = announce::announcement(b"SSH_CONNECTION=a\0TMUX=b\0", &"a".repeat(512)).unwrap();
    assert!(bytes.starts_with(b"\x1bPtmux;\x1b\x1b]"));
    assert!(bytes.ends_with(b"\x07\x1b\\"));
    assert_eq!(bytes.iter().filter(|b| **b == 0x1b).count(), 4);
}
