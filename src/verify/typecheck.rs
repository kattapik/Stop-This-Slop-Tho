use super::*;
use std::process::Command;

fn compiler(name: &str) -> Result<Command> {
    let script = match name {
        "tsgo" => "node_modules/@typescript/native-preview/bin/tsgo",
        "tsc" => "node_modules/typescript/bin/tsc",
        _ => return Err("choose tsgo or tsc".into()),
    };
    if Path::new(script).is_file() {
        let mut cmd = Command::new("node");
        cmd.arg(std::path::absolute(script).map_err(|e| e.to_string())?);
        return Ok(cmd);
    }
    Ok(execution::program(name))
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let mut iter = args.iter();
    let mut project = None;
    let mut name = None;
    let mut timeout = None;
    let mut staged = false;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => (),
            "--staged" if !staged => staged = true,
            "--project" if project.is_none() => {
                project = Some(iter.next().ok_or("missing project")?.as_str())
            }
            "--timeout-ms" if timeout.is_none() => {
                timeout = Some(
                    iter.next()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|v| *v > 0)
                        .ok_or("expected a positive timeout in milliseconds")?,
                );
            }
            "--compiler" if name.is_none() => {
                name = Some(iter.next().ok_or("missing compiler")?.as_str())
            }
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    let project = project.unwrap_or("tsconfig.json");
    let name = name.unwrap_or("tsgo");
    if !valid(Path::new(project)) {
        return Err("expected a repository-relative tsconfig path".into());
    }
    let mut cmd = compiler(name)?;
    let dir = staged.then(staged_cache::prepare).transpose()?;
    let root = dir.as_ref().map_or(Path::new("."), |d| d.root.as_path());
    if !root.join(project).is_file() {
        return Err(format!("missing project {project}"));
    }
    cmd.current_dir(root).args([
        "--project",
        project,
        "--noEmit",
        "--pretty",
        "false",
        "--noCheck",
        "false",
    ]);
    if staged {
        let key = blake3::hash(project.as_bytes()).to_hex();
        cmd.args([
            "--incremental",
            "--tsBuildInfoFile",
            &format!("../{name}-{key}.tsbuildinfo"),
        ]);
    }
    let (status, bytes) = execution::capture(cmd, timeout.unwrap_or(120000))
        .map_err(|e| format!("cannot complete {name}: {e}"))?;
    if let Some(cache) = &dir {
        cache.validate()?;
    }
    let diagnostics = String::from_utf8_lossy(&bytes);
    let code = match status.code() {
        Some(0) => 0,
        Some(1 | 2) if diagnostics.contains("error TS") => 1,
        _ => 2,
    };
    Ok((
        code,
        json!({
            "version": 1,
            "compiler": name,
            "project": project,
            "staged": staged,
            "cache":dir.as_ref().map(|d| &d.stats),
            "status": (["pass", "fail", "incomplete"][code as usize]),
            "rule": "typescript/typecheck",
            "diagnostics": diagnostics,
            "truncated": bytes.len()>65536,
            "next": "Fix compiler diagnostics or check the compiler installation and project configuration."
        }),
    ))
}
