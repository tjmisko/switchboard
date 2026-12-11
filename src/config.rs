//! Config files, paths, and environment variables
//! Environment variables override configured settings.

use std::{
    ffi::OsString,
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
};

pub const NAME: &str = "switchboard";

pub fn runtime_dir() -> PathBuf {
    resolve_runtime_dir(
        std::env::var_os("SWITCHBOARD_RUNTIME_DIR"),
        std::env::var_os("XDG_RUNTIME_DIR"),
        crate::sys::runtime_base,
    )
    .expect(
        "SWITCHBOARD_RUNTIME_DIR, XDG_RUNTIME_DIR, or a system runtime directory must be available",
    )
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
    Some(base.join(NAME))
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("SWITCHBOARD_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    crate::sys::home_dir()
                        .expect("HOME must be set")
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

pub fn events_socket() -> PathBuf {
    runtime_dir().join("events.sock")
}

/// Create `dir` and its parents; the ones created here are private to this user.
pub fn create_private_dirs(dir: &Path) -> io::Result<()> {
    crate::sys::private_dirs_create(dir)
}

pub fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("next");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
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
        crate::sys::home_dir().map(OsString::from),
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

pub fn harnesses_path() -> PathBuf {
    std::env::var_os("SWITCHBOARD_HARNESSES")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("harnesses"))
}

pub fn keys_path() -> PathBuf {
    resolve_keys_path(
        std::env::var_os("SWITCHBOARD_KEYS"),
        std::env::var_os("XDG_CONFIG_HOME"),
        crate::sys::home_dir().map(OsString::from),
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

#[cfg(feature = "dashboard")]
const DEFAULT_RECORD: &str = "dashboard";
#[cfg(all(feature = "history", not(feature = "dashboard")))]
const DEFAULT_RECORD: &str = "history";
#[cfg(not(feature = "history"))]
const DEFAULT_RECORD: &str = "nothing";
const DEFAULT_LISTEN: &str = "127.0.0.1:8788";
const RECORD_VALUES: &str = "nothing, history or dashboard";

/// Record: what the daemon keeps beyond the live board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    Nothing,
    #[cfg(feature = "history")]
    History,
    #[cfg(feature = "dashboard")]
    Dashboard(SocketAddr),
}

pub fn config_path() -> PathBuf {
    std::env::var_os("SWITCHBOARD_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("config"))
}

#[derive(Default)]
struct Lines {
    record: Option<String>,
    listen: Option<String>,
    summarize: Option<String>,
    terminal: Option<String>,
    plan: Option<String>,
    prices: Option<String>,
    pricing: Option<String>,
    billing: Vec<crate::pricing::Billing>,
    server: Vec<String>,
    work: Vec<String>,
    wrapper: Vec<String>,
    tasks: Vec<(String, PathBuf)>,
    #[cfg(feature = "attention")]
    readers: Vec<Reader>,
    board_outputs: Vec<String>,
    board_colors: Vec<(String, Vec<String>)>,
    board_scale: Option<f64>,
    board_font_size: Option<f64>,
}

#[cfg(feature = "attention")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    pub name: String,
    pub comm: String,
    pub class: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ServerPatterns {
    pub server: Vec<String>,
    pub work: Vec<String>,
    pub wrapper: Vec<String>,
}

fn parse_lines(text: &str) -> io::Result<Lines> {
    let mut lines = Lines::default();
    for (index, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let number = index + 1;
        let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let value = value.trim();
        if matches!(key, "server" | "work" | "wrapper") {
            if value.is_empty() {
                return Err(io::Error::other(format!(
                    "config line {number}: {key} needs a command prefix"
                )));
            }
            let list = match key {
                "server" => &mut lines.server,
                "work" => &mut lines.work,
                _ => &mut lines.wrapper,
            };
            list.push(value.split_whitespace().collect::<Vec<_>>().join(" "));
            continue;
        }
        if key == "tasks" {
            let (name, path) = value.split_once(char::is_whitespace).unwrap_or((value, ""));
            let path = Path::new(path.trim());
            if crate::harness::Source::parse(name).is_none() || !path.is_absolute() {
                return Err(io::Error::other(format!(
                    "config line {number}: tasks needs a source name and an absolute path"
                )));
            }
            if lines.tasks.iter().any(|(other, _)| other == name) {
                return Err(io::Error::other(format!(
                    "config line {number}: tasks {name} is set twice"
                )));
            }
            lines.tasks.push((name.to_owned(), path.to_owned()));
            continue;
        }
        if key == "billing" {
            let billing = billing_line(value)
                .map_err(|e| io::Error::other(format!("config line {number}: {e}")))?;
            if lines
                .billing
                .iter()
                .any(|other| other.harness == billing.harness && other.dir == billing.dir)
            {
                let dir = billing.dir.as_deref().map(Path::display);
                let place = dir.map(|dir| format!(" in {dir}")).unwrap_or_default();
                return Err(io::Error::other(format!(
                    "config line {number}: billing for {}{place} is set twice",
                    billing.harness.name()
                )));
            }
            lines.billing.push(billing);
            continue;
        }
        if key == "board-output" {
            if value.is_empty() || value.contains(char::is_whitespace) {
                return Err(io::Error::other(format!(
                    "config line {number}: board-output needs one output name, or all"
                )));
            }
            if !lines.board_outputs.iter().any(|name| name == value) {
                lines.board_outputs.push(value.to_owned());
            }
            continue;
        }
        if key == "board-color" {
            let mut words = value.split_whitespace().map(str::to_owned);
            let Some(role) = words.next() else {
                return Err(io::Error::other(format!(
                    "config line {number}: board-color needs a role and its colors"
                )));
            };
            if lines.board_colors.iter().any(|(other, _)| *other == role) {
                return Err(io::Error::other(format!(
                    "config line {number}: board-color {role} is set twice"
                )));
            }
            lines.board_colors.push((role, words.collect()));
            continue;
        }
        if key == "board-scale" {
            if lines.board_scale.is_some() {
                return Err(io::Error::other(format!(
                    "config line {number}: board-scale is set twice"
                )));
            }
            let scale = board_scale(value)
                .map_err(|e| io::Error::other(format!("config line {number}: {e}")))?;
            lines.board_scale = Some(scale);
            continue;
        }
        if key == "board-font-size" {
            if lines.board_font_size.is_some() {
                return Err(io::Error::other(format!(
                    "config line {number}: board-font-size is set twice"
                )));
            }
            let size = board_font_size(value)
                .map_err(|e| io::Error::other(format!("config line {number}: {e}")))?;
            lines.board_font_size = Some(size);
            continue;
        }
        if key == "reader" {
            let [name, comm, class] = value.split_whitespace().collect::<Vec<_>>()[..] else {
                return Err(io::Error::other(format!(
                    "config line {number}: reader needs a name, a comm and a class"
                )));
            };
            #[cfg(feature = "attention")]
            lines.readers.push(Reader {
                name: name.to_owned(),
                comm: comm.to_owned(),
                class: class.to_owned(),
            });
            #[cfg(not(feature = "attention"))]
            let _ = (name, comm, class);
            continue;
        }
        let slot = match key {
            "record" => &mut lines.record,
            "listen" => &mut lines.listen,
            "summarize" => &mut lines.summarize,
            "terminal" => &mut lines.terminal,
            "plan" => &mut lines.plan,
            "prices" => &mut lines.prices,
            "pricing" => &mut lines.pricing,
            _ => {
                return Err(io::Error::other(format!(
                    "config line {number}: unknown key {key}"
                )));
            }
        };
        if slot.is_some() {
            return Err(io::Error::other(format!(
                "config line {number}: {key} is set twice"
            )));
        }
        if key == "record" {
            record_name(value)
                .map_err(|e| io::Error::other(format!("config line {number}: {e}")))?;
        }
        if key == "pricing" && !matches!(value, "on" | "off") {
            return Err(io::Error::other(format!(
                "config line {number}: pricing must be on or off, not {value:?}"
            )));
        }
        *slot = Some(value.to_owned());
    }
    Ok(lines)
}

fn billing_line(value: &str) -> Result<crate::pricing::Billing, String> {
    let words: Vec<&str> = value.split_whitespace().collect();
    let (route, harness, dir) = match words[..] {
        [route, harness] => (route, harness, None),
        [route, harness, dir] => (route, harness, Some(dir)),
        _ => return Err("billing needs a route, a harness and an optional directory".into()),
    };
    let route = crate::pricing::Route::parse(route)
        .ok_or_else(|| format!("billing route must be plan or metered, not {route:?}"))?;
    let harness = crate::Harness::from_name(harness)
        .ok_or_else(|| format!("billing names an unknown harness {harness:?}"))?;
    let dir = dir.map(PathBuf::from);
    if dir.as_ref().is_some_and(|dir| !dir.is_absolute()) {
        return Err("billing needs an absolute directory".into());
    }
    Ok(crate::pricing::Billing {
        route,
        harness,
        dir,
    })
}

const BOARD_SCALE_MAX: f64 = 4.;

fn board_scale(value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(scale) if scale > 0. && scale <= BOARD_SCALE_MAX => Ok(scale),
        _ => Err(format!(
            "board-scale must be a number above 0 and at most {BOARD_SCALE_MAX}, not {value:?}"
        )),
    }
}

const BOARD_FONT_SIZES: std::ops::RangeInclusive<f64> = 8.0..=32.0;

fn board_font_size(value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(size) if BOARD_FONT_SIZES.contains(&size) => Ok(size),
        _ => Err(format!(
            "board-font-size must be a number from {} to {} points, not {value:?}",
            BOARD_FONT_SIZES.start(),
            BOARD_FONT_SIZES.end()
        )),
    }
}

fn record_name(value: &str) -> Result<&str, String> {
    match value {
        "nothing" | "history" | "dashboard" => Ok(value),
        _ => Err(format!("record must be {RECORD_VALUES}, not {value:?}")),
    }
}

pub fn resolve_record(
    file: Option<&str>,
    env_record: Option<&str>,
    env_listen: Option<&str>,
) -> io::Result<Record> {
    let lines = parse_lines(file.unwrap_or_default())?;
    let name = match env_record {
        Some(value) => {
            record_name(value).map_err(|e| io::Error::other(format!("SWITCHBOARD_RECORD: {e}")))?
        }
        None => lines.record.as_deref().unwrap_or(DEFAULT_RECORD),
    };
    let listen = env_listen
        .or(lines.listen.as_deref())
        .unwrap_or(DEFAULT_LISTEN);
    let address = match listen {
        "off" => None,
        text => {
            let address: SocketAddr = text
                .parse()
                .map_err(|_| io::Error::other("listen must be a socket address or off"))?;
            if !address.ip().is_loopback() {
                return Err(io::Error::other("HTTP listens on loopback only"));
            }
            Some(address)
        }
    };
    match (name, address) {
        ("dashboard", _) if !cfg!(feature = "dashboard") => Err(missing_feature("dashboard")),
        ("nothing", _) => Ok(Record::Nothing),
        ("history", _) | ("dashboard", None) => history_record(),
        (_, Some(address)) => dashboard_record(address),
        _ => unreachable!("record_name admits three values"),
    }
}

#[cfg(feature = "history")]
fn history_record() -> io::Result<Record> {
    Ok(Record::History)
}

#[cfg(not(feature = "history"))]
fn history_record() -> io::Result<Record> {
    Err(missing_feature("history"))
}

#[cfg(feature = "dashboard")]
fn dashboard_record(address: SocketAddr) -> io::Result<Record> {
    Ok(Record::Dashboard(address))
}

#[cfg(not(feature = "dashboard"))]
fn dashboard_record(_: SocketAddr) -> io::Result<Record> {
    Err(missing_feature("dashboard"))
}

pub fn missing_feature(feature: &str) -> io::Error {
    io::Error::other(format!(
        "this build of Switchboard lacks the {feature} feature; rebuild with --features {feature} or choose a smaller record value"
    ))
}

/// The command that writes session summaries. The environment wins over the file; an empty
/// value or `off` means none.
pub fn resolve_summarize(file: Option<&str>, env: Option<&str>) -> io::Result<Option<String>> {
    let lines = parse_lines(file.unwrap_or_default())?;
    let command = env
        .map(str::to_owned)
        .or(lines.summarize)
        .unwrap_or_default();
    let command = command.trim();
    Ok((!command.is_empty() && command != "off").then(|| command.to_owned()))
}

pub const DEFAULT_TERMINAL: &str = "wezterm cli spawn --new-window --";

pub fn resolve_terminal(file: Option<&str>) -> io::Result<Vec<String>> {
    let lines = parse_lines(file.unwrap_or_default())?;
    let command = lines
        .terminal
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| DEFAULT_TERMINAL.to_owned());
    Ok(command.split_whitespace().map(str::to_owned).collect())
}

pub fn terminal() -> io::Result<Vec<String>> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_terminal(file.as_deref())
}

pub fn resolve_plan(file: Option<&str>) -> io::Result<Option<PathBuf>> {
    let lines = parse_lines(file.unwrap_or_default())?;
    Ok(lines
        .plan
        .filter(|path| !path.is_empty())
        .map(PathBuf::from))
}

pub fn plan() -> io::Result<Option<PathBuf>> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_plan(file.as_deref())
}

pub fn resolve_prices(file: Option<&str>) -> io::Result<Option<String>> {
    let lines = parse_lines(file.unwrap_or_default())?;
    Ok(lines.prices.filter(|source| !source.is_empty()))
}

pub fn prices() -> io::Result<Option<String>> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_prices(file.as_deref())
}

pub fn resolve_pricing(file: Option<&str>) -> io::Result<crate::pricing::Settings> {
    let lines = parse_lines(file.unwrap_or_default())?;
    Ok(crate::pricing::Settings {
        off: lines.pricing.as_deref() == Some("off"),
        billing: lines.billing,
    })
}

pub fn pricing() -> io::Result<crate::pricing::Settings> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_pricing(file.as_deref())
}

pub fn resolve_server_patterns(file: Option<&str>) -> io::Result<ServerPatterns> {
    let lines = parse_lines(file.unwrap_or_default())?;
    Ok(ServerPatterns {
        server: lines.server,
        work: lines.work,
        wrapper: lines.wrapper,
    })
}

#[cfg(feature = "attention")]
pub fn resolve_readers(file: Option<&str>) -> io::Result<Vec<Reader>> {
    Ok(parse_lines(file.unwrap_or_default())?.readers)
}

#[cfg(feature = "attention")]
pub fn readers() -> io::Result<Vec<Reader>> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_readers(file.as_deref())
}

pub fn server_patterns() -> io::Result<ServerPatterns> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_server_patterns(file.as_deref())
}

#[derive(Debug, PartialEq)]
pub struct BoardSettings {
    pub outputs: Vec<String>,
    pub colors: Vec<(String, Vec<String>)>,
    pub scale: f64,
    // Points; 12 unless set.
    pub font_size: f64,
}

pub fn resolve_board(file: Option<&str>) -> io::Result<BoardSettings> {
    let lines = parse_lines(file.unwrap_or_default())?;
    Ok(BoardSettings {
        outputs: lines.board_outputs,
        colors: lines.board_colors,
        scale: lines.board_scale.unwrap_or(1.),
        font_size: lines.board_font_size.unwrap_or(12.),
    })
}

pub fn board() -> io::Result<BoardSettings> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_board(file.as_deref())
}

pub fn resolve_task_sources(file: Option<&str>) -> io::Result<Vec<(String, PathBuf)>> {
    Ok(parse_lines(file.unwrap_or_default())?.tasks)
}

pub fn task_sources() -> io::Result<Vec<(String, PathBuf)>> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_task_sources(file.as_deref())
}

pub fn summarize() -> io::Result<Option<String>> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_summarize(
        file.as_deref(),
        std::env::var("SWITCHBOARD_SUMMARIZE").ok().as_deref(),
    )
}

pub fn record() -> io::Result<Record> {
    let file = match std::fs::read_to_string(config_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    resolve_record(
        file.as_deref(),
        std::env::var("SWITCHBOARD_RECORD").ok().as_deref(),
        std::env::var("SWITCHBOARD_LISTEN").ok().as_deref(),
    )
}

pub fn listen_address() -> io::Result<Option<SocketAddr>> {
    Ok(match record()? {
        #[cfg(feature = "dashboard")]
        Record::Dashboard(address) => Some(address),
        _ => None,
    })
}

pub fn rewrite_record(text: &str, value: &str) -> String {
    let mut out = String::new();
    let mut written = false;
    for line in text.lines() {
        let (body, comment) = match line.split_once('#') {
            Some((body, comment)) => (body, Some(comment)),
            None => (line, None),
        };
        if body.split_whitespace().next() != Some("record") {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if written {
            continue;
        }
        written = true;
        out.push_str("record ");
        out.push_str(value);
        if let Some(comment) = comment {
            out.push_str(" #");
            out.push_str(comment);
        }
        out.push('\n');
    }
    if !written {
        out.push_str(&format!("record {value}\n"));
    }
    out
}

pub fn rewrite_pattern(text: &str, key: &str, pattern: &str) -> String {
    let mut out = String::new();
    let mut present = false;
    for line in text.lines() {
        let body = line.split('#').next().unwrap_or_default();
        let (first, rest) = body
            .trim()
            .split_once(char::is_whitespace)
            .unwrap_or((body.trim(), ""));
        let same = rest.split_whitespace().collect::<Vec<_>>().join(" ") == pattern;
        if matches!(first, "server" | "work") && same {
            if first != key {
                continue;
            }
            present = true;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !present {
        out.push_str(&format!("{key} {pattern}\n"));
    }
    out
}

pub fn set_pattern(key: &str, pattern: &str) -> io::Result<PathBuf> {
    if !matches!(key, "server" | "work")
        || pattern.trim().is_empty()
        || pattern.contains(['#', '\n'])
    {
        return Err(io::Error::other(
            "a pattern is server or work with a command prefix",
        ));
    }
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let text = rewrite_pattern(&text, key, pattern);
    resolve_server_patterns(Some(&text))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn set_record(value: &str) -> io::Result<PathBuf> {
    record_name(value).map_err(io::Error::other)?;
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let text = rewrite_record(&text, value);
    resolve_record(Some(&text), None, None)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn dashboard_settings() -> std::io::Result<serde_json::Value> {
    let mut settings = serde_json::json!({"away_after_ms": 120000, "switch_recovery_ms": 60000,
        "switch_flicker_ms": 500, "min_engage_ms": 15000, "switch_engage_ms": 2000,
        "excursion_limit_ms": 600000});
    let path = std::env::var_os("SWITCHBOARD_DASHBOARD_SETTINGS")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir().join("dashboard.json"));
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
                "switch_engage_ms",
                "excursion_limit_ms",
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
        resolve_keys_path(
            explicit.map(Into::into),
            xdg.map(Into::into),
            home.map(Into::into),
        )
    }

    #[test]
    fn should_prefer_switchboard_keys_when_all_variables_are_set() {
        assert_eq!(
            path(Some("/k"), Some("/x"), Some("/h")),
            PathBuf::from("/k")
        );
    }

    #[test]
    fn should_use_xdg_config_home_when_switchboard_keys_is_unset() {
        assert_eq!(
            path(None, Some("/x"), Some("/h")),
            PathBuf::from("/x/switchboard/keys")
        );
    }

    #[test]
    fn should_use_home_config_when_no_override_is_set() {
        assert_eq!(
            path(None, None, Some("/h")),
            PathBuf::from("/h/.config/switchboard/keys")
        );
    }
}
