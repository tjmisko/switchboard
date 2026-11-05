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

pub fn dashboard_settings() -> std::io::Result<serde_json::Value> {
    let mut settings = serde_json::json!({"away_after_ms": 300000, "switch_recovery_ms": 90000,
        "switch_flicker_ms": 500, "min_engage_ms": 15000});
    let path = std::env::var_os("SWITCHBOARD_DASHBOARD_SETTINGS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
                })
                .join("switchboard/dashboard.json")
        });
    match std::fs::read(path) {
        Ok(bytes) => {
            let values: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
            if !values.is_object() {
                return Err(std::io::Error::other(
                    "dashboard settings must be an object",
                ));
            }
            for key in [
                "away_after_ms",
                "switch_recovery_ms",
                "switch_flicker_ms",
                "min_engage_ms",
            ] {
                if let Some(value) = values[key].as_u64().filter(|n| *n > 0) {
                    settings[key] = value.into();
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(settings)
}
