//! Global hotkey bindings: parsing is portable, registration is `sys::macos::run_hotkeys`.

use crate::{config, nav};
use std::{io, sync::mpsc};

/// Carbon modifier masks, which are also the values `RegisterEventHotKey` takes.
pub const CMD: u32 = 1 << 8;
pub const SHIFT: u32 = 1 << 9;
pub const OPTION: u32 = 1 << 11;
pub const CONTROL: u32 = 1 << 12;

pub const DEFAULTS: &str = "ctrl+alt+right next\nctrl+alt+left prev\nctrl+alt+a attention\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub modifiers: u32,
    /// ANSI-layout `kVK_*` virtual keycode.
    pub keycode: u32,
    /// The key as written, lowercased.
    pub key: String,
    pub command: String,
}

impl Binding {
    /// The canonical `ctrl+alt+shift+cmd+KEY` spelling.
    pub fn combo(&self) -> String {
        let mut parts: Vec<&str> = [
            (CONTROL, "ctrl"),
            (OPTION, "alt"),
            (SHIFT, "shift"),
            (CMD, "cmd"),
        ]
        .iter()
        .filter(|(mask, _)| self.modifiers & mask != 0)
        .map(|(_, name)| *name)
        .collect();
        parts.push(&self.key);
        parts.join("+")
    }
}

/// One binding per line, `MODS+KEY COMMAND...`; `#` starts a comment.
/// A second binding of the same combination is an error, since only one could register.
pub fn parse(text: &str) -> Result<Vec<Binding>, String> {
    let mut bindings: Vec<Binding> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let binding = parse_line(line).map_err(|error| format!("line {}: {error}", index + 1))?;
        if bindings
            .iter()
            .any(|b| (b.modifiers, b.keycode) == (binding.modifiers, binding.keycode))
        {
            return Err(format!("line {}: duplicate binding", index + 1));
        }
        bindings.push(binding);
    }
    Ok(bindings)
}

fn parse_line(line: &str) -> Result<Binding, String> {
    let (combo, command) = line
        .split_once(char::is_whitespace)
        .ok_or("missing command")?;
    let command = command.trim();
    let mut parts: Vec<&str> = combo.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let key = key.to_lowercase();
    let keycode = keycode(&key).ok_or_else(|| format!("unknown key {key:?}"))?;
    let mut modifiers = 0;
    for part in parts {
        modifiers |= match part.to_lowercase().as_str() {
            "cmd" => CMD,
            "ctrl" => CONTROL,
            "alt" | "opt" | "option" => OPTION,
            "shift" => SHIFT,
            _ => return Err(format!("unknown modifier {part:?}")),
        };
    }
    if modifiers == 0 {
        return Err("binding needs a modifier".into());
    }
    Ok(Binding {
        modifiers,
        keycode,
        key,
        command: command.into(),
    })
}

fn keycode(key: &str) -> Option<u32> {
    const LETTERS: [u32; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16,
        6,
    ];
    const DIGITS: [u32; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    const FUNCTION: [u32; 20] = [
        122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
    ];
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        match c {
            'a'..='z' => return Some(LETTERS[c as usize - 'a' as usize]),
            '0'..='9' => return Some(DIGITS[c as usize - '0' as usize]),
            _ => {}
        }
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()) {
        return (1..=20).contains(&n).then(|| FUNCTION[n - 1]);
    }
    Some(match key {
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "space" => 49,
        "return" | "enter" => 36,
        "tab" => 48,
        "escape" => 53,
        "-" => 27,
        "=" => 24,
        "[" => 33,
        "]" => 30,
        ";" => 41,
        "'" => 39,
        "," => 43,
        "." => 47,
        "/" => 44,
        "\\" => 42,
        "`" => 50,
        _ => return None,
    })
}

pub fn load() -> io::Result<Vec<Binding>> {
    let text = match std::fs::read_to_string(config::keys_path()) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => DEFAULTS.into(),
        Err(error) => return Err(error),
    };
    parse(&text)
        .map_err(|error| io::Error::other(format!("{}: {error}", config::keys_path().display())))
}

// WINDOWS-TODO(W3): RegisterHotKey on a message-loop thread, and a `keys` arm in main.rs.
/// Register every binding and serve presses on the main thread until killed.
#[cfg(target_os = "macos")]
pub fn run() -> io::Result<()> {
    let bindings = load()?;
    let presses = spawn_dispatch("switchboard keys")?;
    let hotkeys: Vec<(u32, u32)> = bindings.iter().map(|b| (b.modifiers, b.keycode)).collect();
    crate::sys::macos::run_hotkeys(&hotkeys, move |index| {
        if let Some(binding) = bindings.get(index) {
            let _ = presses.try_send(binding.command.clone());
        }
    })
}

/// Start the worker that sends commands to the daemon; one may wait, later ones are dropped.
pub fn spawn_dispatch(who: &'static str) -> io::Result<mpsc::SyncSender<String>> {
    let socket = config::commands_socket();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (commands, worker) = mpsc::sync_channel::<String>(1);
    std::thread::spawn(move || dispatch(who, runtime, socket, worker));
    Ok(commands)
}

fn dispatch(
    who: &str,
    runtime: tokio::runtime::Runtime,
    socket: std::path::PathBuf,
    commands: mpsc::Receiver<String>,
) {
    for command in commands {
        match runtime.block_on(nav::client(&socket, &command)) {
            Ok(reply) if reply.starts_with("error:") => {
                eprintln!("{who}: {command}: {}", reply.trim_end())
            }
            Ok(_) => {}
            Err(error) => eprintln!("{who}: {command}: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Binding {
        parse(line).unwrap().remove(0)
    }

    #[test]
    fn should_parse_binding_when_line_is_valid() {
        let b = one("ctrl+alt+right next");
        assert_eq!(b.modifiers, CONTROL | OPTION);
        assert_eq!(b.keycode, 124);
        assert_eq!(b.command, "next");
    }

    #[test]
    fn should_keep_command_arguments_when_command_has_several_words() {
        assert_eq!(
            one("cmd+shift+m \t mode attention").command,
            "mode attention"
        );
    }

    #[test]
    fn should_treat_alt_opt_option_alike_when_parsing_modifiers() {
        for alias in ["alt", "opt", "option"] {
            assert_eq!(one(&format!("{alias}+a next")).modifiers, OPTION);
        }
    }

    #[test]
    fn should_ignore_case_when_parsing() {
        assert_eq!(one("Ctrl+ALT+Right next"), one("ctrl+alt+right next"));
    }

    #[test]
    fn should_skip_comments_and_blank_lines_when_parsing() {
        let text = "# keys\n\n  \nctrl+a next # trailing\n";
        assert_eq!(parse(text).unwrap().len(), 1);
    }

    #[test]
    fn should_match_kvk_constants_when_mapping_keys() {
        assert_eq!(keycode("a"), Some(0));
        assert_eq!(keycode("s"), Some(1));
        assert_eq!(keycode("z"), Some(6));
        assert_eq!(keycode("m"), Some(46));
        assert_eq!(keycode("0"), Some(29));
        assert_eq!(keycode("1"), Some(18));
        assert_eq!(keycode("5"), Some(23));
        assert_eq!(keycode("f1"), Some(122));
        assert_eq!(keycode("f12"), Some(111));
        assert_eq!(keycode("f20"), Some(90));
        assert_eq!(keycode("space"), Some(49));
        assert_eq!(keycode("enter"), keycode("return"));
        assert_eq!(keycode("`"), Some(50));
        assert_eq!(keycode("\\"), Some(42));
    }

    #[test]
    fn should_map_every_letter_to_a_distinct_keycode_when_mapping_keys() {
        let mut codes: Vec<u32> = ('a'..='z')
            .map(|c| keycode(&c.to_string()).unwrap())
            .collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), 26);
    }

    #[test]
    fn should_reject_key_when_unknown() {
        for key in ["f0", "f21", "banana", "", "ff"] {
            let error = parse(&format!("ctrl+{key} next")).unwrap_err();
            assert!(error.contains("unknown key"), "{key}: {error}");
        }
    }

    #[test]
    fn should_reject_modifier_when_unknown() {
        assert!(
            parse("hyper+a next")
                .unwrap_err()
                .contains("unknown modifier")
        );
        assert!(
            parse("ctrl++a next")
                .unwrap_err()
                .contains("unknown modifier")
        );
    }

    #[test]
    fn should_reject_binding_when_command_is_missing() {
        assert!(parse("ctrl+a").unwrap_err().contains("missing command"));
        assert!(parse("ctrl+a   ").unwrap_err().contains("missing command"));
    }

    #[test]
    fn should_reject_binding_when_it_has_no_modifier() {
        assert!(parse("a next").unwrap_err().contains("modifier"));
        assert!(parse("right next").unwrap_err().contains("modifier"));
    }

    #[test]
    fn should_reject_duplicate_when_combination_repeats() {
        let error = parse("ctrl+alt+a next\n\nopt+ctrl+A prev").unwrap_err();
        assert_eq!(error, "line 3: duplicate binding");
    }

    #[test]
    fn should_name_the_line_when_a_line_is_bad() {
        assert!(
            parse("# c\nctrl+a next\nctrl+nope next")
                .unwrap_err()
                .starts_with("line 3:")
        );
    }

    #[test]
    fn should_spell_the_combo_canonically_when_modifiers_are_written_in_any_order() {
        assert_eq!(
            one("Shift+CMD+alt+ctrl+F13 next").combo(),
            "ctrl+alt+shift+cmd+f13"
        );
        assert_eq!(one("alt+ctrl+a attention").combo(), "ctrl+alt+a");
    }

    #[test]
    fn should_parse_defaults() {
        assert_eq!(parse(DEFAULTS).unwrap().len(), 3);
    }
}
