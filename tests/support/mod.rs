use std::{path::Path, process::Command};

pub fn cli(root: &Path, args: &[&str], code: i32) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_stst"))
        .current_dir(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}
