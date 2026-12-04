use switchboard::cli::USAGE;

#[cfg(target_os = "linux")]
#[test]
fn should_not_offer_keys_or_ui_when_built_for_linux() {
    assert!(!USAGE.contains("keys"));
    assert!(!USAGE.contains(" ui"));
}

#[cfg(target_os = "macos")]
#[test]
fn should_offer_keys_and_ui_when_built_for_macos() {
    assert!(USAGE.contains("keys | ui"));
}

#[test]
fn should_offer_no_waybar_verb_when_help_is_printed() {
    assert!(!USAGE.contains("| waybar "));
}

// The leading literal words of each match arm in `cli.rs`, such as "display mode".
fn verbs(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    let mut verbs = Vec::new();
    for pair in lines.windows(2) {
        let (above, line) = (pair[0], pair[1]);
        if !line.starts_with("[\"") {
            continue;
        }
        if above.starts_with("#[cfg(target_os") && !above.contains(std::env::consts::OS) {
            continue;
        }
        let pattern = line.split(" => ").next().unwrap_or(line);
        for alternative in pattern.split("] | [") {
            let words: Vec<&str> = alternative
                .split(',')
                .map(|word| word.trim().trim_matches(['[', ']']))
                .take_while(|word| word.starts_with('"'))
                .map(|word| word.trim_matches('"'))
                .collect();
            let verb = words.join(" ");
            if !verb.starts_with('-') && !verbs.contains(&verb) {
                verbs.push(verb);
            }
        }
    }
    verbs
}

#[test]
fn should_list_every_cli_verb_in_help_when_help_is_printed() {
    let verbs = verbs(include_str!("../src/cli.rs"));
    for expected in [
        "display mode",
        "rebuild operator --since",
        "focus-reader",
        "setup",
    ] {
        assert!(
            verbs.iter().any(|verb| verb == expected),
            "{expected} not parsed from cli.rs"
        );
    }
    let help = USAGE.replace(['[', ']'], "");
    let missing: Vec<&String> = verbs
        .iter()
        .filter(|verb| !help.contains(verb.as_str()))
        .collect();
    assert!(missing.is_empty(), "verbs missing from --help: {missing:?}");
    assert!(USAGE.contains(switchboard::setup::USAGE));
}
