use serde_json::json;
use std::{collections::HashMap, path::Path};
use switchboard::{
    route::WindowHint,
    terminal::{
        PaneHandle, Terminal,
        herdr_app::{self, AppTerminal},
    },
};

fn ls() -> serde_json::Value {
    json!({"spaces": [
        {"id": "sp1", "machine": null, "tabs": [
            {"id": "tb1", "name": "1", "terminals": [
                {"terminal": "t2", "pane": "pa", "status": "working", "app": "pi", "name": null}
            ]},
            {"id": "tb2", "name": "2", "terminals": [
                {"terminal": "t3", "pane": "pb", "status": "done", "app": null, "name": "logs"},
                {"terminal": "t4", "pane": "pc", "status": "idle", "app": null, "name": null}
            ]}
        ]},
        {"id": "box/sp2", "machine": "box", "tabs": [
            {"id": "box/tb1", "name": "1", "terminals": [
                {"terminal": "box/t1", "pane": "box/pd", "status": "working"}
            ]}
        ]}
    ]})
}

#[test]
fn parse_ls_skips_remote_and_numbers_tabs() {
    let terms = herdr_app::parse_ls(&ls());
    assert_eq!(
        terms,
        vec![
            AppTerminal {
                terminal: "t2".into(),
                pane: "pa".into(),
                tab: 1,
                status: "working".into(),
                title: "pi".into()
            },
            AppTerminal {
                terminal: "t3".into(),
                pane: "pb".into(),
                tab: 2,
                status: "done".into(),
                title: "logs".into()
            },
            AppTerminal {
                terminal: "t4".into(),
                pane: "pc".into(),
                tab: 2,
                status: "idle".into(),
                title: "2".into()
            },
        ]
    );
}

#[test]
fn terminal_id_reads_environ() {
    let env = b"TERM=xterm\0HC_TERMINAL_ID=t7\0HOME=/h\0";
    assert_eq!(herdr_app::terminal_id(env).as_deref(), Some("t7"));
    assert_eq!(herdr_app::terminal_id(b"TERM=xterm\0"), None);
}

#[test]
fn errors_are_errors() {
    assert!(herdr_app::parse_response(br#"{"error":"agent.focus needs terminal"}"#).is_err());
    assert!(herdr_app::parse_response(br#"{"ok":true}"#).is_ok());
}

#[test]
fn build_scan_keeps_terminals_with_a_tty() {
    let ttys = HashMap::from([("t2".to_string(), 34821), ("t3".to_string(), 34822)]);
    let scan = herdr_app::build_scan(
        Path::new("/s.sock"),
        99,
        herdr_app::parse_ls(&ls()),
        herdr_app::focused_pane(&json!({"focused_pane": "pb"})),
        &ttys,
    );
    assert_eq!(scan.panes.len(), 2);
    let pane = &scan.panes[0];
    assert_eq!(pane.tty, 34821);
    assert_eq!(pane.terminal, Terminal::HerdrApp);
    assert_eq!(pane.window, WindowHint::Pid(99));
    assert!(!pane.focused);
    assert!(scan.panes[1].focused);
    assert_eq!(
        pane.handle,
        PaneHandle::HerdrApp {
            socket: "/s.sock".into(),
            terminal: "t2".into(),
            pane: "pa".into()
        }
    );
    assert_eq!(scan.status.get(&34821), Some(&herdr_app::WORKING));
    assert_eq!(scan.status.get(&34822), Some(&herdr_app::IDLE));
}
