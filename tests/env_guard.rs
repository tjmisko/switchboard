mod common;

#[test]
fn should_restore_the_first_saved_value_when_the_guard_drops_after_repeated_changes() {
    let mut env = common::env::lock();
    let path = std::env::var_os("PATH");
    assert!(path.is_some());
    // SAFETY: nothing in this binary reads the environment outside std, and `env` holds the lock.
    unsafe {
        env.set("PATH", "first");
        env.remove("PATH");
        env.set("PATH", "second");
        env.set("SWITCHBOARD_ENV_GUARD_UNSET", "first");
        env.set("SWITCHBOARD_ENV_GUARD_UNSET", "second");
    }
    assert_eq!(std::env::var("PATH").unwrap(), "second");
    drop(env);
    assert_eq!(std::env::var_os("PATH"), path);
    assert_eq!(std::env::var_os("SWITCHBOARD_ENV_GUARD_UNSET"), None);
}

#[test]
fn should_release_the_lock_when_a_test_holding_it_panics() {
    let result = std::thread::spawn(|| {
        let _env = common::env::lock();
        panic!("poison the lock");
    })
    .join();
    assert!(result.is_err());
    let mut env = common::env::lock();
    // SAFETY: as in the test above.
    unsafe { env.set("SWITCHBOARD_ENV_GUARD_POISON", "ok") };
    assert_eq!(std::env::var("SWITCHBOARD_ENV_GUARD_POISON").unwrap(), "ok");
}
