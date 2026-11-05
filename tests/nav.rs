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
