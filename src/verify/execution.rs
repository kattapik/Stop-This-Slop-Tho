use super::*;
use std::{
    fs::File,
    io::{Read, Seek, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) fn program(name: &str) -> Command {
    #[cfg(windows)]
    if matches!(name, "npm" | "npx" | "pnpm" | "yarn" | "tsc" | "tsgo")
        && let Some(paths) = std::env::var_os("PATH")
    {
        for dir in std::env::split_paths(&paths).filter(|dir| dir.is_absolute()) {
            for extension in ["exe", "cmd"] {
                let file = dir.join(format!("{name}.{extension}"));
                if file.is_file() {
                    return Command::new(file);
                }
            }
        }
    }
    Command::new(name)
}

pub(super) fn command(argv: &[String], c: &Check) -> Command {
    let mut cmd = program(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(c.cwd())
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    cmd
}
pub(super) fn capture(
    cmd: Command,
    timeout: u64,
) -> std::io::Result<(std::process::ExitStatus, Vec<u8>)> {
    capture_limited(cmd, timeout, 65536)
}

/// Return at most `limit + 1` bytes, so that callers can detect an oversized report.
pub(super) fn capture_limited(
    mut cmd: Command,
    timeout: u64,
    limit: u64,
) -> std::io::Result<(std::process::ExitStatus, Vec<u8>)> {
    let mut output = tempfile::tempfile()?;
    let mut child = cmd.stdout(output.try_clone()?).spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() >= Duration::from_millis(timeout) {
            let _ = child.kill();
            child.wait()?;
            return Err(std::io::Error::other(
                "timeout, check service availability and rerun",
            ));
        }
        std::thread::sleep(Duration::from_millis(10))
    };
    output.rewind()?;
    let mut bytes = vec![];
    output.take(limit + 1).read_to_end(&mut bytes)?;
    Ok((status, bytes))
}
fn invoke(c: &Check) -> std::io::Result<Value> {
    let start = Instant::now();
    if c.bundled.is_some() {
        let results = suite::run_in(Path::new("."), c).map_err(std::io::Error::other)?;
        let pass = results.failed.is_empty();
        let mut row = json!({"status":if pass {"pass"} else {"fail"}, "exit":u8::from(!pass),
            "elapsed_ms":start.elapsed().as_millis(),"cases":results});
        if !pass {
            row["reason"] = json!(format!("Failed test: {}", results.failed[0]));
        }
        return Ok(row);
    }
    let mut cmd = command(&c.command, c);
    let mut log = tempfile::tempfile()?;
    cmd.stderr(log.try_clone()?);
    let (status, bytes) = capture(cmd, c.timeout())?;
    let count = if c.baseline.is_some() && bytes.len() <= 65536 {
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v["count"].as_u64())
    } else {
        None
    };
    let raw = match status.code() {
        Some(0) => "pass",
        Some(1) => "fail",
        _ => "incomplete",
    };
    let verdict = c.decide(raw, count);
    let mut row = json!({"status":verdict,"exit":status.code(),"count":count,"baseline":c.baseline,"elapsed_ms":start.elapsed().as_millis()});
    if verdict != "pass" {
        row["reason"] = json!(match verdict {
            "incomplete" => "check exit or evidence invalid, inspect the command contract",
            _ => "check failed or exceeded baseline, fix the reported violations",
        });
        log.rewind()?;
        let mut diagnostic = Vec::new();
        log.take(65536).read_to_end(&mut diagnostic)?;
        diagnostic.push(b'\n');
        diagnostic.extend(bytes);
        let text = String::from_utf8_lossy(&diagnostic);
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        if let Some(line) = lines
            .clone()
            .find(|l| {
                ["error", "failed", "panicked"]
                    .iter()
                    .any(|key| l.to_ascii_lowercase().contains(key))
            })
            .or_else(|| lines.next_back())
        {
            row["detail"] = json!(line.chars().take(180).collect::<String>());
        }
    }
    Ok(row)
}

fn open(path: PathBuf) -> std::io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}
fn shared(c: &Check, key: &str) -> std::io::Result<Value> {
    let dir = std::env::home_dir()
        .ok_or_else(|| std::io::Error::other("no home directory"))?
        .join(".stst/active");
    fs::create_dir_all(&dir)?;
    let gate = open(dir.join(format!("{key}.gate")))?;
    gate.lock()?;
    let mut file = open(dir.join(key))?;
    match file.try_lock() {
        Ok(()) => {
            file.set_len(0)?;
            drop(gate);
            let row = invoke(c)?;
            file.write_all(row.to_string().as_bytes())?;
            Ok(row)
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            drop(gate);
            file.lock()?;
            let mut row: Value = serde_json::from_reader(file)?;
            row["shared"] = json!(true);
            Ok(row)
        }
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

pub(super) fn execute(id: &str, c: &Check, key: &str) -> Result<Value> {
    let mut row = if c.share { shared(c, key) } else { invoke(c) }.map_err(|e| {
        format!(
            "{id}: cannot complete {}, check command and inputs: {e}",
            c.command[0]
        )
    })?;
    if row.get("shared").is_none() {
        row["shared"] = json!(false)
    }
    Ok(row)
}
