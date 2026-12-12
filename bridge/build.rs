// Embarque dans le pont la version du depot (fichier VERSION), le commit et la branche, pour les logs.
use std::process::Command;

fn git(args: &[&str]) -> String {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "inconnu".into())
}

fn main() {
    let version = std::fs::read_to_string("../VERSION")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap_or_default());
    let sha = std::env::var("WAFL_GIT_SHA")
        .map(|s| s.chars().take(7).collect::<String>())
        .unwrap_or_else(|_| git(&["rev-parse", "--short", "HEAD"]));
    let branch = std::env::var("WAFL_GIT_BRANCH").unwrap_or_else(|_| git(&["rev-parse", "--abbrev-ref", "HEAD"]));
    println!("cargo:rustc-env=WAFL_VERSION={version}");
    println!("cargo:rustc-env=WAFL_GIT_SHA={sha}");
    println!("cargo:rustc-env=WAFL_GIT_BRANCH={branch}");
    println!("cargo:rerun-if-changed=../VERSION");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-env-changed=WAFL_GIT_SHA");
    println!("cargo:rerun-if-env-changed=WAFL_GIT_BRANCH");
}
