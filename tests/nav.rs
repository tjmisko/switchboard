use switchboard::nav::{join, join_for_gui};
use serde_json::json;

#[test]
fn duplicate_window_numbers_require_the_gui_identity() {
    let panes = json!([{"tty_name":"/dev/null", "pane_id":0, "window_id":0}]);
    let clients = json!([
        {"pid":100, "mapped":true, "title":"terminal [sbw:100:0]", "address":"0x100"},
        {"pid":200, "mapped":true, "title":"terminal [sbw:200:0]", "address":"0x200"}
    ]);
    assert!(join(&panes, &clients).is_empty());
    let routes = join_for_gui(
        &panes,
        &clients,
        Some(100),
        Some(std::path::Path::new("/tmp/gui-sock-100")),
    );
    assert_eq!(routes.len(), 1);
    let route = routes.values().next().unwrap();
    assert_eq!(route.address, "0x100");
    assert_eq!(
        route.socket.as_deref(),
        Some(std::path::Path::new("/tmp/gui-sock-100"))
    );
}

#[test]
fn waybar_selectors_reject_a_different_boot() {
    use switchboard::{
        Harness, Process, Switchboard,
        events::{Event, EventKind},
        live::LiveView,
        nav::choose,
    };
    let mut board = Switchboard::new();
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: procfs::process::ProcState::Sleeping,
        starttime: 100,
        boot: 1,
    };
    let key = process.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    let view = LiveView::new(&board, 1, 1);
    assert_eq!(
        choose(
            &view,
            None,
            "focus boot:00000000000000000000000000000001:pid:42:start:100"
        ),
        Some(key)
    );
    assert_eq!(
        choose(
            &view,
            None,
            "focus boot:00000000000000000000000000000002:pid:42:start:100"
        ),
        None
    );
}
