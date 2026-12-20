use super::*;
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::time::Duration;

pub(super) fn serve(path: &str, text: &str, id: &str, c: &Check) -> Result<(u8, Value)> {
    let argv = c.adapter.as_ref().ok_or("missing adapter")?;
    if c.severity == Severity::Off {
        return Err("check is off".into());
    }
    let mut child = execution::command(argv, c)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut sink = child.stdin.take().unwrap();
    let source = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in BufReader::new(source).lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let result = (|| {
        let mut exit = 0;
        let mut seen = false;
        for (index, line) in std::io::stdin().lock().lines().enumerate() {
            let line = line.map_err(|e| e.to_string())?;
            if line != "run" {
                return Err("expected run".into());
            }
            seen = true;
            let key = snapshot::digest(path, text, id, c)?;
            let req = json!({"id":index,"check":id,"snapshot":key,"command":c.command});
            writeln!(sink, "{req}").map_err(|e| e.to_string())?;
            let reply = rx
                .recv_timeout(Duration::from_millis(c.timeout()))
                .map_err(|_| "adapter timeout or disconnect")?
                .map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
            if v["id"] != req["id"] || v["snapshot"] != req["snapshot"] {
                return Err("adapter reply does not match request".into());
            }
            let count = v["count"].as_u64();
            let status = if snapshot::digest(path, text, id, c)? != key {
                "stale"
            } else {
                c.decide(v["status"].as_str().unwrap_or(""), count)
            };
            exit = match status {
                "pass" | "warning" => 0,
                "fail" => 1,
                _ => 2,
            };
            println!(
                "{}",
                json!({"version":1,"id":index,"check":id,"snapshot":key,"status":status,"count":count,"severity":c.severity})
            );
            std::io::stdout().flush().map_err(|e| e.to_string())?;
        }
        if !seen {
            return Err("empty session".into());
        }
        Ok((exit, Value::Null))
    })();
    drop(sink);
    let _ = child.kill();
    let _ = child.wait();
    result
}
