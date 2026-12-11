//! Opens the dashboard in a Chromium-family browser's app mode: its own window,
//! with no tabs or address bar, and its own profile.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const LINUX_NAMES: [&str; 7] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "microsoft-edge-stable",
    "microsoft-edge",
    "brave-browser",
];

const MACOS_APPS: [&str; 4] = [
    "Google Chrome",
    "Chromium",
    "Microsoft Edge",
    "Brave Browser",
];

const WINDOWS_PATHS: [(&str, &str); 6] = [
    ("ProgramFiles", r"Google\Chrome\Application\chrome.exe"),
    ("ProgramFiles(x86)", r"Google\Chrome\Application\chrome.exe"),
    ("LocalAppData", r"Google\Chrome\Application\chrome.exe"),
    (
        "ProgramFiles(x86)",
        r"Microsoft\Edge\Application\msedge.exe",
    ),
    ("ProgramFiles", r"Microsoft\Edge\Application\msedge.exe"),
    ("LocalAppData", r"Chromium\Application\chrome.exe"),
];

/// Where to look for a browser on `os`, best first. `SWITCHBOARD_BROWSER` comes first.
pub fn candidates(os: &str, env: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = env("SWITCHBOARD_BROWSER")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect();
    match os {
        "macos" => {
            let home = env("HOME").map(PathBuf::from);
            for app in MACOS_APPS {
                let binary = format!("{app}.app/Contents/MacOS/{app}");
                out.push(Path::new("/Applications").join(&binary));
                if let Some(home) = &home {
                    out.push(home.join("Applications").join(&binary));
                }
            }
        }
        "windows" => {
            for (var, tail) in WINDOWS_PATHS {
                if let Some(base) = env(var) {
                    out.push(PathBuf::from(format!(r"{base}\{tail}")));
                }
            }
        }
        _ => {
            let path = env("PATH").unwrap_or_default();
            for name in LINUX_NAMES {
                for dir in path.split(':').filter(|dir| !dir.is_empty()) {
                    out.push(Path::new(dir).join(name));
                }
            }
        }
    }
    out
}

pub fn args(url: &str, profile: &Path) -> Vec<String> {
    vec![
        format!("--app={url}"),
        format!("--user-data-dir={}", profile.display()),
        // X11 takes the window class from --class; Wayland builds its app id from the
        // profile name, as chrome-127.0.0.1__-Switchboard.
        "--profile-directory=Switchboard".into(),
        "--class=switchboard".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--hide-scrollbars".into(),
    ]
}

pub fn find() -> Option<PathBuf> {
    candidates(std::env::consts::OS, |name| std::env::var(name).ok())
        .into_iter()
        .find(|path| path.is_file())
}

/// Opens `url` in an app window. Fails with `NotFound` when no browser is installed.
pub fn open(url: &str) -> io::Result<()> {
    let browser = find().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no Chromium-family browser found; set SWITCHBOARD_BROWSER",
        )
    })?;
    let profile = crate::config::state_dir().join("app-window");
    std::fs::create_dir_all(&profile)?;
    let mut child = Command::new(browser)
        .args(args(url, &profile))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens `url` in an app window, or in the default browser when there is none.
pub fn open_or_default(url: &str) -> io::Result<()> {
    match open(url) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("switchboard: {error}; using the default browser");
            default_browser(url)
        }
        other => other,
    }
}

fn default_browser(url: &str) -> io::Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let status = Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("{opener} exited with {status}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn should_try_the_override_first_when_switchboard_browser_is_set() {
        let found = candidates(
            "linux",
            env(&[
                ("SWITCHBOARD_BROWSER", "/opt/x/chrome"),
                ("PATH", "/usr/bin"),
            ]),
        );
        assert_eq!(found[0], PathBuf::from("/opt/x/chrome"));
        assert_eq!(found[1], PathBuf::from("/usr/bin/chromium"));
    }

    #[test]
    fn should_ignore_the_override_when_it_is_empty() {
        let found = candidates("linux", env(&[("SWITCHBOARD_BROWSER", ""), ("PATH", "/b")]));
        assert_eq!(found[0], PathBuf::from("/b/chromium"));
    }

    #[test]
    fn should_search_every_path_entry_for_each_name_when_on_linux() {
        let found = candidates("linux", env(&[("PATH", "/a::/b")]));
        assert_eq!(found.len(), LINUX_NAMES.len() * 2);
        assert_eq!(found[0], PathBuf::from("/a/chromium"));
        assert_eq!(found[1], PathBuf::from("/b/chromium"));
    }

    #[test]
    fn should_find_nothing_when_linux_has_no_path() {
        assert!(candidates("linux", env(&[])).is_empty());
    }

    #[test]
    fn should_look_in_both_application_folders_when_on_macos() {
        let found = candidates("macos", env(&[("HOME", "/Users/user")]));
        assert_eq!(
            found[0],
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
        );
        assert_eq!(
            found[1],
            PathBuf::from(
                "/Users/user/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
            )
        );
    }

    #[test]
    fn should_skip_unset_folders_when_on_windows() {
        let found = candidates(
            "windows",
            env(&[("ProgramFiles(x86)", r"C:\Program Files (x86)")]),
        );
        assert_eq!(
            found,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
                PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            ]
        );
    }

    #[test]
    fn should_open_the_url_as_an_app_with_its_own_profile() {
        let args = args("http://127.0.0.1:8788", Path::new("/state/app-window"));
        assert!(args.contains(&"--app=http://127.0.0.1:8788".into()));
        assert!(args.contains(&"--user-data-dir=/state/app-window".into()));
        assert!(args.contains(&"--profile-directory=Switchboard".into()));
        assert!(args.contains(&"--hide-scrollbars".into()));
    }
}
