use std::process::Command;

fn main() {
    // Build id shown next to the version: CLANKY_BUILD (set by CI) or the
    // short git commit, so every dev build is traceable to a commit.
    println!("cargo:rerun-if-env-changed=CLANKY_BUILD");
    println!("cargo:rerun-if-env-changed=CLANKY_RELEASE");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/refs/heads");

    let build = std::env::var("CLANKY_BUILD")
        .ok()
        .filter(|b| !b.is_empty())
        .or_else(git_short_sha)
        .unwrap_or_else(|| "local".into());
    println!("cargo:rustc-env=CLANKY_BUILD={build}");

    // Release builds show the plain version; everything else is a dev build.
    let release = std::env::var("CLANKY_RELEASE").is_ok_and(|v| v == "1");
    println!(
        "cargo:rustc-env=CLANKY_CHANNEL={}",
        if release { "release" } else { "dev" }
    );

    tauri_build::build()
}

fn git_short_sha() -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}
