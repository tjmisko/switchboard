use std::path::Path;

fn rust_files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

fn offenders(root: &Path, allowed: &[&str]) -> Vec<String> {
    let mut files = Vec::new();
    rust_files(root, &mut files);
    let mut offenders = Vec::new();
    for file in files {
        let name = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if allowed.contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (number, line) in text.lines().enumerate() {
            if line.contains("env::temp_dir") {
                offenders.push(format!("{name}:{}", number + 1));
            }
        }
    }
    offenders
}

#[test]
fn should_find_no_direct_temp_dir_call_when_scanning_test_files() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let found = offenders(&tests, &["common/scratch.rs", "scratch_hygiene.rs"]);
    assert!(
        found.is_empty(),
        "use common::scratch instead of temp_dir: {found:?}"
    );
}

#[test]
fn should_flag_a_direct_temp_dir_call_when_a_test_file_makes_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("scratch-hygiene-probe");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("bad.rs"), "let d = std::env::temp_dir();\n").unwrap();
    std::fs::write(root.join("good.rs"), "let d = common::scratch(\"x\");\n").unwrap();
    let found = offenders(&root, &[]);
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, ["bad.rs:1"]);
}
