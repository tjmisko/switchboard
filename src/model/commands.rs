const SKIPPED: [&str; 6] = ["cd", "echo", "export", "set", "source", "true"];
const WRAPPERS: [&str; 5] = ["timeout", "nice", "env", "time", "nohup"];
const SUBCOMMANDS: [&str; 9] = ["cargo", "npm", "npx", "pnpm", "git", "gh", "commodore", "uv", "go"];

const CATEGORY_CHARS: usize = 64;

pub fn category(command: &str) -> String {
    let found = segments(command).into_iter().find_map(|words| classify(&words));
    found.map_or_else(|| "?".into(), |name| name.chars().take(CATEGORY_CHARS).collect())
}

fn segments(command: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let chars: Vec<char> = command.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        if let Some(open) = quote {
            word.push(c);
            if c == open {
                quote = None;
            }
            continue;
        }
        if depth > 0 || (c == '(' && word.ends_with('$')) {
            word.push(c);
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            continue;
        }
        let redirect = c == '&' && (word.ends_with('>') || chars.get(at) == Some(&'>'));
        match c {
            '\'' | '"' => {
                quote = Some(c);
                word.push(c);
            }
            c if c.is_whitespace() && c != '\n' => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            '&' if redirect => word.push(c),
            '&' | '|' | ';' | '\n' => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                if !words.is_empty() {
                    out.push(std::mem::take(&mut words));
                }
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    if !words.is_empty() {
        out.push(words);
    }
    out
}

fn assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn basename(word: &str) -> &str {
    let word = word.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | '{' | '`' | '$'));
    word.rsplit('/').next().unwrap_or(word)
}

fn classify(words: &[String]) -> Option<String> {
    let mut at = 0;
    let mut after_wrapper = false;
    while let Some(word) = words.get(at) {
        let skip = assignment(word)
            || WRAPPERS.contains(&basename(word))
            || (after_wrapper && (word.starts_with('-') || word.starts_with(|c: char| c.is_ascii_digit())));
        if !skip {
            break;
        }
        after_wrapper = WRAPPERS.contains(&basename(word)) || (after_wrapper && !assignment(word));
        at += 1;
    }
    let program = basename(words.get(at)?);
    if program.is_empty() || SKIPPED.contains(&program) {
        return None;
    }
    let rest = &words[at + 1..];
    if program == "commodore" && rest.first().is_some_and(|word| word == "run") {
        let wrapped = rest.iter().position(|word| word == "--");
        return match wrapped {
            Some(split) => classify(&rest[split + 1..]),
            None => Some("commodore run".into()),
        };
    }
    if !SUBCOMMANDS.contains(&program) {
        return Some(program.into());
    }
    let sub = rest.iter().find(|word| !word.starts_with('-') && !word.starts_with('+'));
    Some(match sub {
        Some(sub) => format!("{program} {sub}"),
        None => program.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::category;

    #[test]
    fn should_map_commands_to_categories_when_given_real_looking_commands() {
        let table = [
            ("cd /home/x/proj && cargo nextest run -p foo", "cargo nextest"),
            ("RUSTFLAGS=x cargo build", "cargo build"),
            ("RUSTFLAGS='-D warnings' cargo clippy --all-targets", "cargo clippy"),
            ("timeout 600 cargo test", "cargo test"),
            ("timeout -k 5 600 cargo test --release", "cargo test"),
            ("nice -n 10 cargo build", "cargo build"),
            ("env FOO=1 BAR=2 npm run build", "npm run"),
            ("time nohup pnpm install", "pnpm install"),
            ("commodore run -- cargo clippy --all-targets", "cargo clippy"),
            ("commodore run --mem 4G --name x -- go test ./...", "go test"),
            ("commodore run", "commodore run"),
            ("commodore status", "commodore status"),
            ("until curl -s localhost:8080; do sleep 1; done", "until"),
            ("for f in *.rs; do wc -l $f; done", "for"),
            ("python3 <<'EOF'\nimport os\nprint(os.getcwd())\nEOF", "python3"),
            ("cd x && echo hi && true; ./scripts/setup", "setup"),
            ("echo done", "?"),
            ("", "?"),
            ("   ", "?"),
            ("cd /tmp", "?"),
            ("/usr/bin/git --no-pager log --oneline", "git log"),
            ("git --no-pager diff | head", "git diff"),
            ("gh pr create -d", "gh pr"),
            ("uv run pytest", "uv run"),
            ("npx playwright test", "npx playwright"),
            ("cargo +nightly fmt", "cargo fmt"),
            ("cargo", "cargo"),
            ("export A=1; set -e; source env/bin/activate; pytest tests/", "pytest"),
            ("cd x 2>&1 && make -j8", "make"),
            ("sleep 5 & cargo test", "sleep"),
            ("echo \"a && b\"; rg foo", "rg"),
            ("BAR=$(cat key | head -1) cargo build", "cargo build"),
            ("(cd x && make) && ls", "make"),
            ("FOO=bar", "?"),
            ("&& ; |", "?"),
            ("\"cargo\" build", "cargo build"),
        ];
        for (command, expected) in table {
            assert_eq!(category(command), expected, "{command:?}");
        }
    }

    #[test]
    fn should_clip_the_category_when_the_command_begins_with_a_very_long_word() {
        let long = "x".repeat(100_000);
        for command in [long.clone(), format!("git {long}"), format!("cargo {long}"), format!("é{long}")] {
            assert!(category(&command).chars().count() <= 64, "{}", &command[..10]);
        }
    }

    #[test]
    fn should_not_panic_when_given_odd_input() {
        for command in ["'", "\"unterminated && x", "=", "A=", "timeout", "timeout 5", "commodore run --", "\u{1F600} && \u{0}"] {
            let _ = category(command);
        }
    }
}
