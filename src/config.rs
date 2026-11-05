use std::path::PathBuf;

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("SWITCHBOARD_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .expect("XDG_RUNTIME_DIR or SWITCHBOARD_RUNTIME_DIR must be set")
                .join("switchboard")
        })
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("SWITCHBOARD_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").expect("HOME must be set"))
                        .join(".local/state")
                })
                .join("switchboard")
        })
}
