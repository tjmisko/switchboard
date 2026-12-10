#![cfg(unix)]
mod common;

use std::os::unix::fs::PermissionsExt;

#[test]
fn should_keep_one_token_and_rewrite_the_file_when_it_goes_missing_or_changes() {
    let dir = common::scratch(format!("switchboard-focus-token-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Safe: this is the only test in the binary.
    unsafe { std::env::set_var("SWITCHBOARD_RUNTIME_DIR", &dir) };
    let file = dir.join("focus-token");
    let token = switchboard::announce::focus_token().unwrap();
    assert_eq!(token.len(), 32);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), token);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::remove_file(&file).unwrap();
    assert_eq!(switchboard::announce::focus_token().unwrap(), token);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), token);
    std::fs::write(&file, "partial").unwrap();
    assert_eq!(switchboard::announce::focus_token().unwrap(), token);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), token);
    let threads: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(|| switchboard::announce::focus_token().unwrap()))
        .collect();
    assert!(threads.into_iter().all(|t| t.join().unwrap() == token));
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "no temp file is left behind"
    );
    std::fs::remove_dir_all(dir).unwrap();
}
