use std::{
    ffi::OsString,
    io,
    net::SocketAddr,
    path::PathBuf,
};

pub const NAME: &str = "switchboard";

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("SWITCHBOARD_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .expect("XDG_RUNTIME_DIR or SWITCHBOARD_RUNTIME_DIR must be set")
                .join(NAME)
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
                .join(NAME)
        })
}

pub fn commands_socket() -> PathBuf {
    runtime_dir().join("commands.sock")
}

pub fn hooks_socket() -> PathBuf {
    runtime_dir().join("hooks.sock")
}

pub fn feed_path() -> PathBuf {
    runtime_dir().join("live.json")
}

pub fn config_home_from(xdg: Option<OsString>, home: Option<OsString>) -> PathBuf {
    xdg.map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(home.unwrap_or_default()).join(".config"))
}

pub fn config_home() -> PathBuf {
    config_home_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

pub fn config_dir() -> PathBuf {
    config_home().join(NAME)
}

pub fn hosts_path() -> PathBuf {
    std::env::var_os("SWITCHBOARD_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("hosts"))
}

pub fn history_path() -> PathBuf {
    state_dir().join("history.sqlite")
}

pub fn log_dir() -> PathBuf {
    state_dir().join("log")
}

pub fn listen_address() -> io::Result<Option<SocketAddr>> {
    let address = std::env::var("SWITCHBOARD_LISTEN").unwrap_or_else(|_| "127.0.0.1:8788".into());
    if address == "off" {
        return Ok(None);
    }
    let address: SocketAddr = address
        .parse()
        .map_err(|_| io::Error::other("SWITCHBOARD_LISTEN must be a socket address or off"))?;
    if !address.ip().is_loopback() {
        return Err(io::Error::other("HTTP listens on loopback only"));
    }
    Ok(Some(address))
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
