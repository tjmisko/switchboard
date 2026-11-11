use std::{ffi::OsString, io, net::SocketAddr, path::PathBuf};

pub fn runtime_dir() -> PathBuf {
    resolve_runtime_dir(
        std::env::var_os("SWITCHBOARD_RUNTIME_DIR"),
        std::env::var_os("XDG_RUNTIME_DIR"),
        crate::sys::runtime_base,
    )
    .expect("SWITCHBOARD_RUNTIME_DIR, XDG_RUNTIME_DIR, or a system runtime directory must be available")
}

/// `SWITCHBOARD_RUNTIME_DIR`, else `XDG_RUNTIME_DIR/switchboard`, else the system base `/switchboard`.
pub fn resolve_runtime_dir(
    explicit: Option<OsString>,
    xdg: Option<OsString>,
    system_base: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        return Some(PathBuf::from(dir));
    }
    let base = xdg.map(PathBuf::from).or_else(system_base)?;
    Some(base.join("switchboard"))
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

pub fn commands_socket() -> PathBuf {
    runtime_dir().join("commands.sock")
}

pub fn hooks_socket() -> PathBuf {
    runtime_dir().join("hooks.sock")
}

pub fn feed_path() -> PathBuf {
    runtime_dir().join("live.json")
}

pub fn hosts_path() -> PathBuf {
    std::env::var_os("SWITCHBOARD_HOSTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
                })
                .join("switchboard/hosts")
        })
}

pub fn keys_path() -> PathBuf {
    resolve_keys_path(
        std::env::var_os("SWITCHBOARD_KEYS"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

/// `SWITCHBOARD_KEYS`, else `XDG_CONFIG_HOME/switchboard/keys`, else `~/.config/switchboard/keys`.
pub fn resolve_keys_path(
    explicit: Option<OsString>,
    xdg_config: Option<OsString>,
    home: Option<OsString>,
) -> PathBuf {
    if let Some(path) = explicit {
        return PathBuf::from(path);
    }
    xdg_config
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home.unwrap_or_default()).join(".config"))
        .join("switchboard/keys")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn path(explicit: Option<&str>, xdg: Option<&str>, home: Option<&str>) -> PathBuf {
        resolve_keys_path(explicit.map(Into::into), xdg.map(Into::into), home.map(Into::into))
    }

    #[test]
    fn should_prefer_switchboard_keys_when_all_variables_are_set() {
        assert_eq!(path(Some("/k"), Some("/x"), Some("/h")), PathBuf::from("/k"));
    }

    #[test]
    fn should_use_xdg_config_home_when_switchboard_keys_is_unset() {
        assert_eq!(path(None, Some("/x"), Some("/h")), PathBuf::from("/x/switchboard/keys"));
    }

    #[test]
    fn should_use_home_config_when_no_override_is_set() {
        assert_eq!(path(None, None, Some("/h")), PathBuf::from("/h/.config/switchboard/keys"));
    }
}
