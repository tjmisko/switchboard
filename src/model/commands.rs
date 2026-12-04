//! Classifies a shell command: its category, and whether it is a server or a timer.

const SKIPPED: [&str; 11] = [
    "cd", "echo", "export", "set", "source", "true", "for", "done", "fi", "[", "[[",
];
// Each wrapper or shell keyword, with its short options that take a value.
const WRAPPERS: [(&str, &str); 19] = [
    ("timeout", "sk"),
    ("nice", "n"),
    ("env", "uC"),
    ("time", ""),
    ("nohup", ""),
    ("sudo", "ugCp"),
    ("exec", "a"),
    ("xargs", "InPLdasE"),
    ("watch", "n"),
    ("stdbuf", "ioe"),
    ("ionice", "cn"),
    ("until", ""),
    ("while", ""),
    ("if", ""),
    ("elif", ""),
    ("then", ""),
    ("else", ""),
    ("do", ""),
    ("!", ""),
];
const SHELLS: [&str; 3] = ["sh", "bash", "zsh"];
const SUBCOMMANDS: [&str; 8] = ["cargo", "npm", "npx", "pnpm", "git", "gh", "uv", "go"];

const CATEGORY_CHARS: usize = 64;

const SERVERS: [&str; 28] = [
    "npm run dev",
    "npm run start",
    "npm start",
    "npm run serve",
    "pnpm dev",
    "pnpm run dev",
    "pnpm start",
    "yarn dev",
    "yarn start",
    "bun dev",
    "bun run dev",
    "astro dev",
    "astro preview",
    "remix dev",
    "vite",
    "next dev",
    "webpack serve",
    "nodemon",
    "flask run",
    "hugo server",
    "jekyll serve",
    "bundle exec jekyll serve",
    "python -m http.server",
    "python3 -m http.server",
    "rails server",
    "rails s",
    "cargo watch",
    "tail -f",
];
const NOT_SERVERS: [&str; 1] = ["vite build"];

pub fn category(command: &str, wrappers: &[String]) -> String {
    let found = segments(command)
        .into_iter()
        .find_map(|words| classify(&words, wrappers));
    found.map_or_else(
        || "?".into(),
        |name| name.chars().take(CATEGORY_CHARS).collect(),
    )
}

pub fn server(command: &str, added: &[String], never: &[String]) -> bool {
    segments(command).iter().any(|words| {
        let words = launched(words);
        let mut listed = SERVERS
            .iter()
            .copied()
            .chain(added.iter().map(String::as_str));
        let mut blocked = NOT_SERVERS
            .iter()
            .copied()
            .chain(never.iter().map(String::as_str));
        listed.any(|pattern| matches(&words, pattern))
            && !blocked.any(|pattern| matches(&words, pattern))
    })
}

pub fn pattern(command: &str) -> Option<String> {
    let words = segments(command)
        .into_iter()
        .map(|words| launched(&words))
        .find(|words| {
            words
                .first()
                .is_some_and(|word| !SKIPPED.contains(&basename(word)))
        })?;
    Some(words.into_iter().take(3).collect::<Vec<_>>().join(" "))
}

pub fn listed(command: &str, patterns: &[String]) -> bool {
    segments(command).iter().any(|words| {
        let words = launched(words);
        patterns.iter().any(|pattern| matches(&words, pattern))
    })
}

pub fn timer(command: &str) -> bool {
    let Some(rest) = command.trim().strip_prefix("sleep ") else {
        return false;
    };
    let rest = rest.trim();
    let number = rest.trim_end_matches(['s', 'm', 'h']);
    !number.is_empty() && number.parse::<f64>().is_ok() && rest.len() - number.len() <= 1
}

fn matches(words: &[String], pattern: &str) -> bool {
    let pattern: Vec<&str> = pattern.split_whitespace().collect();
    if pattern.is_empty() || words.len() < pattern.len() {
        return false;
    }
    let wanted_first = pattern[0].strip_prefix("./").unwrap_or(pattern[0]);
    let first = words[0].strip_prefix("./").unwrap_or(&words[0]);
    (first == wanted_first || basename(first) == wanted_first)
        && words[1..]
            .iter()
            .zip(&pattern[1..])
            .all(|(word, wanted)| word == wanted)
}

fn launched(words: &[String]) -> Vec<String> {
    let mut at = skip_wrappers(words);
    loop {
        let rest = &words[at..];
        let step = match rest.first().map(|word| basename(word)) {
            Some("npx" | "bunx") => {
                1 + rest[1..]
                    .iter()
                    .take_while(|word| word.starts_with('-'))
                    .count()
            }
            Some("pnpm") if rest.get(1).is_some_and(|word| word == "exec") => 2,
            Some("uv") if rest.get(1).is_some_and(|word| word == "run") => 2,
            _ => break,
        };
        at += step;
    }
    words[at..]
        .iter()
        .map(|word| word.trim_matches(['"', '\'', '(', ')']).to_owned())
        .collect()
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
                let feeds = c == '|'
                    && chars.get(at) != Some(&'|')
                    && words.first().is_some_and(|word| word == "cat");
                if feeds {
                    words.clear();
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
    let unwrap = |words: Vec<String>| match script(&words) {
        Some(script) => segments(script),
        None => vec![words],
    };
    out.into_iter().flat_map(unwrap).collect()
}

fn script(words: &[String]) -> Option<&str> {
    let rest = &words[skip_wrappers(words)..];
    if !SHELLS.contains(&basename(rest.first()?)) {
        return None;
    }
    let flag = rest
        .iter()
        .position(|word| word.starts_with('-') && !word.starts_with("--") && word.ends_with('c'))?;
    Some(rest.get(flag + 1)?.trim_matches(['"', '\'']))
}

fn assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn basename(word: &str) -> &str {
    let word = word.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | '{' | '`' | '$'));
    word.rsplit('/').next().unwrap_or(word)
}

fn skip_wrappers(words: &[String]) -> usize {
    let mut at = 0;
    let mut valued: Option<&str> = None;
    while let Some(word) = words.get(at) {
        let wrapper = WRAPPERS.iter().find(|(name, _)| *name == basename(word));
        let option = valued.is_some()
            && (word.starts_with('-') || word.starts_with(|c: char| c.is_ascii_digit()));
        if !(assignment(word) || wrapper.is_some() || option) {
            break;
        }
        at += 1;
        if option && word.len() == 2 && valued.is_some_and(|flags| flags.contains(&word[1..])) {
            at += 1;
        }
        valued = match wrapper {
            Some((_, flags)) => Some(flags),
            None => valued.filter(|_| !assignment(word)),
        };
    }
    at.min(words.len())
}

fn classify(words: &[String], wrappers: &[String]) -> Option<String> {
    let at = skip_wrappers(words);
    let program = basename(words.get(at)?);
    if program.is_empty() || SKIPPED.contains(&program) {
        return None;
    }
    let rest = &words[at + 1..];
    if let Some(wrapper) = wrappers
        .iter()
        .find(|wrapper| matches(&words[at..], wrapper))
    {
        let wrapped = rest.iter().position(|word| word == "--");
        return match wrapped {
            Some(split) => classify(&rest[split + 1..], wrappers),
            None => Some(wrapper.clone()),
        };
    }
    if program.starts_with("python") && rest.first().is_some_and(|word| word == "-m") {
        return classify(&rest[1..], wrappers);
    }
    if !SUBCOMMANDS.contains(&program) {
        return Some(program.into());
    }
    let sub = rest
        .iter()
        .find(|word| !word.starts_with('-') && !word.starts_with('+'));
    Some(match sub {
        Some(sub) => format!("{program} {sub}"),
        None => program.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::{category, listed, server, timer};

    fn is_server(command: &str) -> bool {
        server(command, &[], &[])
    }

    #[test]
    fn should_map_commands_to_categories_when_given_real_looking_commands() {
        let table = [
            (
                "cd /home/x/proj && cargo nextest run -p foo",
                "cargo nextest",
            ),
            ("RUSTFLAGS=x cargo build", "cargo build"),
            (
                "RUSTFLAGS='-D warnings' cargo clippy --all-targets",
                "cargo clippy",
            ),
            ("timeout 600 cargo test", "cargo test"),
            ("timeout -k 5 600 cargo test --release", "cargo test"),
            ("nice -n 10 cargo build", "cargo build"),
            ("env FOO=1 BAR=2 npm run build", "npm run"),
            ("time nohup pnpm install", "pnpm install"),
            (
                "python3 <<'EOF'\nimport os\nprint(os.getcwd())\nEOF",
                "python3",
            ),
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
            (
                "export A=1; set -e; source env/bin/activate; pytest tests/",
                "pytest",
            ),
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
            assert_eq!(category(command, &[]), expected, "{command:?}");
        }
    }

    #[test]
    fn should_name_the_working_program_when_the_command_is_wrapped_looped_or_piped() {
        let table = [
            ("until curl -s localhost:8080; do sleep 1; done", "curl"),
            ("while ! nc -z localhost 80; do sleep 1; done", "nc"),
            ("while true; do cargo test; done", "cargo test"),
            (
                "if [ -f Makefile ]; then make -j8; else echo none; fi",
                "make",
            ),
            ("if ! cargo check; then echo bad; fi", "cargo check"),
            ("for f in *.rs; do wc -l $f; done", "wc"),
            ("for f in *.rs\ndo\n  wc -l $f\ndone | sort", "wc"),
            ("sh -c \"cargo test\"", "cargo test"),
            ("bash -lc 'cd x && npm run build'", "npm run"),
            ("zsh -c \"sh -c 'make -j8'\"", "make"),
            ("timeout 60 /bin/sh -c 'cargo test'", "cargo test"),
            ("sh -c", "sh"),
            ("bash scripts/setup.sh", "bash"),
            ("timeout -s KILL 60 cargo test", "cargo test"),
            ("env -u HOME cargo test", "cargo test"),
            ("nice -n 10 ionice -c 3 make", "make"),
            ("sudo -u user cargo test", "cargo test"),
            ("sudo -n cargo test", "cargo test"),
            ("exec cargo run", "cargo run"),
            ("xargs -n 1 -I {} rm {}", "rm"),
            ("watch -n 1 cargo test", "cargo test"),
            ("stdbuf -oL -e L cargo test", "cargo test"),
            ("env A=1 7z x", "7z"),
            ("python3 -m pytest", "pytest"),
            ("python -m http.server 8000", "http.server"),
            ("python3 script.py -m x", "python3"),
            ("cat log | rg x", "rg"),
            ("cat log || rg x", "cat"),
            ("cat log", "cat"),
            ("cat > f <<EOF\nimport os\nEOF", "cat"),
            ("cargo test 2>&1 | tail -20", "cargo test"),
        ];
        for (command, expected) in table {
            assert_eq!(category(command, &[]), expected, "{command:?}");
        }
        assert!(is_server("sh -c 'npm run dev'"));
        assert!(is_server("sudo npm run dev"));
        assert!(!is_server("sh -c 'npm run build'"));
    }

    #[test]
    fn should_unwrap_a_command_when_the_config_names_its_wrapper() {
        let wrappers = vec!["queue run".to_owned(), "./scripts/remote".to_owned()];
        let table = [
            ("queue run -- cargo clippy --all-targets", "cargo clippy"),
            ("queue run --mem 4G --name x -- go test ./...", "go test"),
            (
                "cd /home/user/project && timeout 600 /usr/bin/queue run -- cargo test",
                "cargo test",
            ),
            ("queue run -- queue run -- make -j8", "make"),
            ("scripts/remote --host server -- npm run build", "npm run"),
            ("queue run", "queue run"),
            ("queue run --mem 4G cargo test", "queue run"),
            ("queue run --", "?"),
            ("queue run -- echo hi; rg foo", "rg"),
            ("queue status", "queue"),
            ("queue runner -- cargo test", "queue"),
            ("queue", "queue"),
        ];
        for (command, expected) in table {
            assert_eq!(category(command, &wrappers), expected, "{command:?}");
        }
    }

    #[test]
    fn should_not_unwrap_a_command_when_no_wrapper_is_configured() {
        assert_eq!(category("queue run -- cargo clippy", &[]), "queue");
        assert_eq!(
            category("queue run -- cargo clippy", &[String::new(), "  ".into()]),
            "queue"
        );
        assert_eq!(
            category("queue run -- cargo clippy", &["other run".to_owned()]),
            "queue"
        );
    }

    #[test]
    fn should_clip_the_category_when_the_command_begins_with_a_very_long_word() {
        let long = "x".repeat(100_000);
        for command in [
            long.clone(),
            format!("git {long}"),
            format!("cargo {long}"),
            format!("é{long}"),
        ] {
            assert!(
                category(&command, &[]).chars().count() <= 64,
                "{}",
                &command[..10]
            );
        }
    }

    #[test]
    fn should_not_panic_when_given_odd_input() {
        for command in [
            "'",
            "\"unterminated && x",
            "=",
            "A=",
            "timeout",
            "timeout 5",
            "queue run --",
            "\u{1F600} && \u{0}",
        ] {
            let _ = category(command, &["queue run".to_owned()]);
        }
        let nested = "sh -c \"sh -c '".repeat(20_000);
        for command in [
            "timeout -s",
            "env -u",
            "sh -c '",
            "bash -c \"\"",
            "python3 -m",
            "cat |",
            "do",
            "until",
            nested.as_str(),
        ] {
            let _ = category(command, &[]);
        }
    }

    #[test]
    fn should_detect_a_server_when_the_command_starts_a_default_dev_server() {
        for command in [
            "npm run dev",
            "npm run dev -- --port 3000",
            "npm run start",
            "npm start",
            "npm run serve",
            "pnpm dev",
            "pnpm run dev",
            "pnpm start",
            "yarn dev",
            "yarn start",
            "bun dev",
            "bun run dev",
            "astro dev",
            "astro dev --host",
            "vite",
            "vite dev",
            "vite serve",
            "vite --port 3000",
            "next dev",
            "flask run",
            "hugo server",
            "jekyll serve",
            "bundle exec jekyll serve",
            "python -m http.server 8000",
            "python3 -m http.server",
            "rails server",
            "rails s",
            "cargo watch -x test",
            "tail -f log.txt",
            "astro preview",
            "vite preview",
            "webpack serve --mode development",
            "nodemon server.js",
            "nodemon",
            "remix dev",
        ] {
            assert!(is_server(command), "{command:?}");
        }
    }

    #[test]
    fn should_detect_a_server_when_launchers_wrappers_or_assignments_come_first() {
        for command in [
            "npx astro dev",
            "npx -y astro dev",
            "bunx vite",
            "pnpm exec astro dev",
            "uv run flask run",
            "PORT=3000 npm run dev",
            "FOO=1 BAR='a b' npx astro dev",
            "nohup npm run dev",
            "timeout 600 npm run dev",
            "env A=1 npm start",
            "nohup npx astro dev > log 2>&1 &",
            "/usr/bin/npm run dev",
            "\"npm\" run dev",
            "npm run dev | tee log",
            "cd site && npm run dev",
            "(cd site && npm run dev)",
        ] {
            assert!(is_server(command), "{command:?}");
        }
    }

    #[test]
    fn should_not_detect_a_server_when_the_command_builds_or_tests() {
        for command in [
            "vite build",
            "vite build --mode x",
            "npm run build",
            "cargo test",
            "cargo build",
            "npm test",
            "npm run",
            "npm",
            "astro build",
            "next build",
            "flask --version",
            "tail log.txt",
            "cargo watching",
            "npm run development",
            "pnpm exec vitest",
            "npx playwright test",
            "echo npm run dev",
            "echo \"npm run dev\"",
            "git commit -m 'npm run dev'",
            "grep -r \"astro dev\" .",
            "webpack",
            "webpack --mode production",
            "remix build",
            "astro check",
        ] {
            assert!(!is_server(command), "{command:?}");
        }
    }

    #[test]
    fn should_detect_a_server_when_any_segment_of_a_compound_command_matches() {
        assert!(is_server("npm run build && npm run dev"));
        assert!(is_server("cargo build; flask run"));
        assert!(is_server("sleep 1 & vite"));
        assert!(!is_server("npm run dev-check && npm test"));
    }

    #[test]
    fn should_not_detect_a_server_when_a_work_prefix_matches_the_segment() {
        let never = vec!["npm run start".to_owned(), "tail -f".to_owned()];
        assert!(!server("npm run start", &[], &never));
        assert!(!server("npx tail -f x", &[], &never));
        assert!(server("npm run dev", &[], &never));
        assert!(!server(
            "astro dev",
            &["astro dev --x".to_owned()],
            &["astro dev".to_owned()]
        ));
    }

    #[test]
    fn should_override_a_user_server_when_a_work_prefix_also_matches() {
        let added = vec!["make serve".to_owned()];
        assert!(server("make serve", &added, &[]));
        assert!(!server("make serve", &added, &["make serve".to_owned()]));
        assert!(server(
            "make serve && cargo test",
            &added,
            &["cargo test".to_owned()]
        ));
    }

    #[test]
    fn should_detect_a_server_when_the_user_adds_a_prefix() {
        let added = vec!["zola serve".to_owned(), "  make   watch ".to_owned()];
        assert!(server("zola serve --port 1", &added, &[]));
        assert!(server("make watch", &added, &[]));
        assert!(!server("zola build", &added, &[]));
        assert!(!is_server("zola serve"));
    }

    #[test]
    fn should_detect_a_script_server_when_the_leading_dot_slash_differs() {
        let added = vec!["./scripts/run.sh".to_owned()];
        for command in [
            "./scripts/run.sh",
            "scripts/run.sh",
            "./scripts/run.sh --port 3000",
            "cd ~/Projects/app && ./scripts/run.sh",
            "nohup ./scripts/run.sh &",
            "PORT=1 ./scripts/run.sh",
        ] {
            assert!(server(command, &added, &[]), "{command:?}");
        }
        let plain = vec!["scripts/run.sh".to_owned()];
        assert!(server("./scripts/run.sh", &plain, &[]));
    }

    #[test]
    fn should_not_detect_a_script_server_when_the_path_only_shares_a_string_prefix() {
        let added = vec!["./scripts/run.sh".to_owned()];
        for command in [
            "./scripts/run.sh.bak",
            "./scripts/runner.sh",
            "./scripts/run.sh2 --x",
            "./other/scripts/run.sh",
            "./run.sh",
            "echo ./scripts/run.sh",
        ] {
            assert!(!server(command, &added, &[]), "{command:?}");
        }
    }

    #[test]
    fn should_not_detect_a_server_when_input_is_empty_or_odd() {
        for command in [
            "",
            "   ",
            "'",
            "\"unterminated && npm",
            "&& ; |",
            "=",
            "A=",
            "timeout",
            "npx",
            "uv run",
            "pnpm exec",
            "\u{1F600} && \u{0}",
        ] {
            assert!(!is_server(command), "{command:?}");
        }
        assert!(server("npm run dev", &[String::new(), "   ".into()], &[]));
        assert!(!server("npm test", &[String::new(), "   ".into()], &[]));
        assert!(server("npm run dev", &[], &[String::new(), "  ".into()]));
    }

    #[test]
    fn should_match_only_the_given_patterns_when_checking_a_listed_command() {
        let patterns = vec!["make serve".to_owned(), "./scripts/run.sh".to_owned()];
        assert!(listed("make serve --port 1", &patterns));
        assert!(listed("cd x && scripts/run.sh", &patterns));
        assert!(!listed("npm run dev", &patterns));
        assert!(!listed("vite", &[]));
        assert!(!listed("make serve", &[String::new(), "  ".into()]));
    }

    #[test]
    fn should_detect_a_timer_when_the_command_is_a_plain_sleep() {
        for command in ["sleep 5", " sleep 1.5 ", "sleep 10m", "sleep 2h"] {
            assert!(timer(command), "{command:?}");
        }
        for command in [
            "sleep",
            "sleep x",
            "sleep 5 && ls",
            "sleep 5ms",
            "sleep -5x",
            "ls",
        ] {
            assert!(!timer(command), "{command:?}");
        }
    }
}
