use std::{path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn watch(args: &[&str]) {
    let Some(path) = git(args) else { return };
    if Path::new(&path).exists() {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=BUILD_REVISION");
    let revision = match std::env::var("BUILD_REVISION") {
        Ok(value) if !value.is_empty() => value,
        _ => {
            watch(&["rev-parse", "--git-path", "HEAD"]);
            if let Some(head) = git(&["rev-parse", "--symbolic-full-name", "HEAD"]) {
                watch(&["rev-parse", "--git-path", &head]);
            }
            git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_string())
        }
    };
    if !revision
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        panic!("BUILD_REVISION has characters outside [0-9A-Za-z.-]: {revision}");
    }
    println!("cargo:rustc-env=BUILD_REVISION={revision}");
}
