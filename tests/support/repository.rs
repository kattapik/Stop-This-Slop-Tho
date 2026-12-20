use std::{path::Path, process::Command};

pub fn git(dir: &Path, args: &[&str]) {
    let p = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "core.hooksPath=.disabled",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(p.status.success(), "{p:?}");
}
