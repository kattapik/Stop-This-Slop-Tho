//! Ask an external program for a patch, judge it with the commands a person
//! would run, and hand the result back for review. Nothing is applied.

use super::{
    Path, PathBuf, Result, execution, fs, proof,
    proof_files::{self, Files},
    snapshot, suite,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{Seek, Write},
    process::{Command, Stdio},
};
use tempfile::TempDir;

const AGENT_LIMIT: u64 = 4 << 20;
const REPORT_LIMIT: u64 = 64 << 20;

struct Options<'a> {
    name: Option<&'a str>,
    base: Option<&'a str>,
    attempts: usize,
    timeout: u64,
    limit: String,
    agent: &'a [String],
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self> {
        let end = args
            .iter()
            .position(|a| a == "--")
            .ok_or("missing -- PROGRAM that proposes a patch")?;
        let agent = &args[end + 1..];
        if agent.first().is_none_or(|p| p.trim().is_empty()) {
            return Err("missing PROGRAM after --".into());
        }
        let (mut name, mut base, mut attempts, mut timeout) = (None, None, None, None);
        let mut limit = None;
        let mut iter = args[..end].iter().map(String::as_str);
        while let Some(arg) = iter.next() {
            match arg {
                "--json" => (),
                "--attempts" if attempts.is_none() => {
                    attempts = Some(
                        iter.next()
                            .and_then(|s| s.parse().ok())
                            .filter(|n| (1..=20).contains(n))
                            .ok_or("--attempts needs a number from 1 to 20")?,
                    );
                }
                "--timeout-ms" if timeout.is_none() => {
                    timeout = Some(
                        iter.next()
                            .and_then(|s| s.parse().ok())
                            .filter(|n| *n > 0)
                            .ok_or("--timeout-ms needs a positive number")?,
                    );
                }
                "--limit" if limit.is_none() => {
                    limit = Some(
                        iter.next()
                            .and_then(|s| s.parse::<usize>().ok())
                            .filter(|n| *n > 0)
                            .ok_or("--limit needs a positive file count")?,
                    );
                }
                "--base" if base.is_none() => {
                    base = Some(
                        iter.next()
                            .filter(|s| !s.starts_with("--"))
                            .ok_or("missing base commit")?,
                    );
                }
                value if !value.starts_with('-') && name.is_none() => name = Some(value),
                _ => return Err(format!("unexpected argument {arg}")),
            }
        }
        Ok(Self {
            name,
            base,
            attempts: attempts.unwrap_or(3),
            timeout: timeout.unwrap_or(600_000),
            limit: limit.unwrap_or(8).to_string(),
            agent,
        })
    }
}

/// Git variables from a hook would point commands in the copy back at the user's index.
fn isolated(mut cmd: Command, dir: &Path) -> Command {
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(key);
    }
    if let Some(parent) = dir.parent() {
        cmd.env("GIT_CEILING_DIRECTORIES", parent);
    }
    cmd.current_dir(dir);
    cmd
}

fn output(mut cmd: Command, input: Option<&[u8]>, label: &str) -> Result<Vec<u8>> {
    if let Some(input) = input {
        cmd.stdin(stdin(input)?);
    }
    let out = cmd.output().map_err(|e| format!("{label}: {e}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{label}: {}", text.trim()));
    }
    Ok(out.stdout)
}

fn stdin(bytes: &[u8]) -> Result<Stdio> {
    let mut file = tempfile::tempfile().map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|_| file.rewind())
        .map_err(|e| e.to_string())?;
    Ok(file.into())
}

fn git(args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.args(args);
    output(cmd, None, &format!("git {}", args[0]))
}

fn git_line(args: &[&str]) -> Result<String> {
    let text = String::from_utf8(git(args)?).map_err(|_| "expected UTF-8 from Git")?;
    Ok(text.trim_end_matches(['\r', '\n']).to_owned())
}

/// Hash the index and every tracked or non-ignored file, optionally copying the files.
fn workspace(copy_to: Option<&Path>) -> Result<String> {
    let mut hash = blake3::Hasher::new();
    let mut add = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    add(&git(&["rev-parse", "HEAD"])?);
    add(&git(&["ls-files", "--stage", "-z"])?);
    let tags = git(&["ls-files", "-t", "-z"])?;
    if tags.split(|b| *b == 0).any(|row| row.starts_with(b"S ")) {
        return Err("repair needs a full checkout. Run git sparse-checkout disable first".into());
    }
    let list = git(&[
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
    ])?;
    let list = std::str::from_utf8(&list).map_err(|_| "expected UTF-8 Git paths")?;
    for name in list.split_terminator('\0').collect::<BTreeSet<_>>() {
        let path = proof_files::normalize(Path::new(name))?;
        add(name.as_bytes());
        let Some(meta) = proof_files::metadata(&path)? else {
            add(b"missing");
            continue;
        };
        if !meta.is_file() {
            return Err(format!("{name}: repair does not support submodules"));
        }
        let bytes = fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
        add(b"file");
        add(&bytes);
        if let Some(root) = copy_to {
            let dest = root.join(&path);
            fs::create_dir_all(dest.parent().unwrap())
                .and_then(|_| fs::write(&dest, &bytes))
                .map_err(|e| format!("{name}: {e}"))?;
            // Keep the executable bit, but let repair rewrite read-only files.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::Permissions::from_mode(meta.permissions().mode() | 0o200);
                fs::set_permissions(&dest, mode).map_err(|e| format!("{name}: {e}"))?;
            }
        }
    }
    Ok(hash.finalize().to_hex().to_string())
}

/// A disposable repository that borrows Git objects from the user's repository
/// and never writes to it.
struct Copy {
    dir: TempDir,
    start: String,
    workspace: String,
}

impl Copy {
    fn create(commit: &str) -> Result<Self> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let format = git_line(&["rev-parse", "--show-object-format"])?;
        let objects = git_line(&["rev-parse", "--git-path", "objects"])?;
        let objects = std::path::absolute(objects).map_err(|e| e.to_string())?;
        let mut copy = Self {
            dir,
            start: String::new(),
            workspace: String::new(),
        };
        copy.git(&[
            "init",
            "-q",
            "--template=",
            &format!("--object-format={format}"),
        ])?;
        let info = copy.root().join(".git/objects/info");
        fs::create_dir_all(&info)
            .and_then(|_| {
                fs::write(
                    info.join("alternates"),
                    format!("{}\n", objects.to_string_lossy().replace('\\', "/")),
                )
            })
            .map_err(|e| e.to_string())?;
        // Line endings must convert exactly as they do in the user's checkout.
        for key in ["core.autocrlf", "core.eol", "core.filemode"] {
            if let Ok(value) = git_line(&["config", "--get", key]) {
                copy.git(&["config", key, &value])?;
            }
        }
        copy.git(&["config", "core.safecrlf", "false"])?;
        copy.git(&["update-ref", "HEAD", commit])?;
        copy.git(&["read-tree", commit])?;
        copy.workspace = workspace(Some(copy.root()))?;
        copy.stage()?;
        let tree = copy.git(&["write-tree"])?;
        copy.start = String::from_utf8_lossy(&tree).trim().to_owned();
        Ok(copy)
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut cmd = isolated(Command::new("git"), self.root());
        cmd.args(args);
        output(cmd, None, &format!("git {}", args[0]))
    }

    // Ignored files the user tracks were copied on purpose, so include them.
    fn stage(&self) -> Result<()> {
        self.git(&["add", "-A", "-f", "."]).map(drop)
    }

    fn write(&self, before: &Files, after: &Files) -> Result<()> {
        for (path, bytes) in after {
            if before.get(path) != Some(bytes) {
                fs::write(self.root().join(path), bytes)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        self.stage()
    }

    fn unchanged(&self) -> bool {
        workspace(None).is_ok_and(|now| now == self.workspace)
    }

    /// The reviewed diff starts from the user's current files, not from the base.
    fn patch(&self) -> Result<String> {
        let diff = self.git(&[
            "diff",
            "--binary",
            "--unified=3",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &self.start,
        ])?;
        if !diff.is_empty() {
            let mut check = Command::new("git");
            check.args(["apply", "--check", "--whitespace=nowarn", "-"]);
            output(check, Some(&diff), "the patch no longer applies")?;
        }
        String::from_utf8(diff).map_err(|_| "the patch is not UTF-8".into())
    }

    fn stst(&self, args: &[String]) -> Result<(u8, Value)> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = isolated(Command::new(exe), self.root());
        cmd.args(args).arg("--json").stdin(Stdio::null());
        // Each project command inside already has its own timeout.
        let (status, bytes) = execution::capture_limited(cmd, u64::MAX, REPORT_LIMIT)
            .map_err(|e| format!("stst {}: {e}", args[0]))?;
        let report = serde_json::from_slice(&bytes)
            .map_err(|e| format!("stst {}: invalid report: {e}", args[0]))?;
        match status.code() {
            Some(code @ 0..=2) => Ok((code as u8, report)),
            _ => Err(format!("stst {} stopped ({status})", args[0])),
        }
    }
}

struct Stage {
    name: String,
    args: Vec<String>,
}

struct Verdict {
    code: u8,
    stage: String,
    report: Value,
    passed: Vec<Value>,
}

/// Stop at the first stage that fails. Policy runs first because it starts no project code.
fn evaluate(copy: &Copy, stages: &[Stage]) -> Result<Verdict> {
    let mut passed = Vec::new();
    for stage in stages {
        let (mut code, report) = copy.stst(&stage.args)?;
        let empty = |key: &str| report[key].as_array().is_some_and(Vec::is_empty);
        // A project without supported sources has no source policy to violate.
        let no_sources = stage.name == "policy"
            && code == 2
            && report["checked"] == 0
            && report["integrity"]["status"] == "clear"
            && empty("findings")
            && empty("errors");
        if no_sources {
            code = 0;
        }
        if code != 0 {
            return Ok(Verdict {
                code,
                stage: stage.name.clone(),
                report,
                passed,
            });
        }
        let status = if no_sources { "no_sources" } else { "pass" };
        let mut row = json!({"stage":stage.name,"status":status,"command":stage.args});
        for key in ["ratchet", "performance", "fixture"] {
            if let Some(value) = report.get(key) {
                row[key] = value.clone();
            }
        }
        passed.push(row);
    }
    Ok(Verdict {
        code: 0,
        stage: String::new(),
        report: Value::Null,
        passed,
    })
}

struct Stop {
    code: u8,
    rule: &'static str,
    reason: String,
    next: &'static str,
    report: Option<Value>,
}

fn incomplete(reason: impl Into<String>) -> Stop {
    Stop {
        code: 2,
        rule: "repair/incomplete",
        reason: reason.into(),
        next: "Resolve the missing evidence, then start repair again.",
        report: None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    patch: String,
}

fn ask(options: &Options, files: &Files, request: &Value) -> std::result::Result<String, Stop> {
    let program = &options.agent[0];
    let failed = |reason: String| incomplete(format!("{program}: {reason}"));
    let dir = suite::materialize(files, None).map_err(incomplete)?;
    let mut cmd = isolated(execution::program(program), dir.path());
    cmd.args(&options.agent[1..])
        .stdin(stdin(request.to_string().as_bytes()).map_err(incomplete)?);
    let (status, bytes) = execution::capture_limited(cmd, options.timeout, AGENT_LIMIT)
        .map_err(|e| failed(e.to_string()))?;
    if !status.success() {
        return Err(failed(format!("stopped without a proposal ({status})")));
    }
    if bytes.len() as u64 > AGENT_LIMIT {
        return Err(failed("the proposal exceeds 4 MiB".into()));
    }
    serde_json::from_slice::<Proposal>(&bytes)
        .map(|p| p.patch)
        .map_err(|e| failed(format!("expected {{\"patch\":\"...\"}} on stdout: {e}")))
}

/// Apply a proposal to a separate copy. Only files that already exist under
/// the trusted sources may change, whatever the patch claims about itself.
fn apply(
    files: &Files,
    allowed: &BTreeSet<PathBuf>,
    patch: &str,
) -> std::result::Result<Files, Stop> {
    let outside = |path: &Path| Stop {
        code: 1,
        rule: "repair/out-of-scope",
        reason: format!(
            "The proposal changes {}. Only edits to existing source files are allowed.",
            path.display()
        ),
        next: "Keep tests, limits, runners and new files for a separate reviewed change.",
        report: None,
    };
    if patch.trim().is_empty() {
        return Ok(files.clone());
    }
    let dir = suite::materialize(files, None).map_err(incomplete)?;
    let git = |args: &[&str]| {
        let mut cmd = isolated(Command::new("git"), dir.path());
        cmd.args(["-c", "core.autocrlf=false", "apply", "--whitespace=nowarn"])
            .args(args)
            .arg("-");
        output(cmd, Some(patch.as_bytes()), "cannot apply the proposal").map_err(incomplete)
    };
    let list = git(&["--numstat", "-z"])?;
    let list = String::from_utf8(list).map_err(|_| incomplete("expected UTF-8 patch paths"))?;
    for row in list.split_terminator('\0') {
        let path = Path::new(row.splitn(3, '\t').nth(2).unwrap_or_default());
        if !allowed.contains(path) {
            return Err(outside(path));
        }
    }
    git(&[])?;
    let mut paths = BTreeSet::new();
    snapshot::collect(dir.path(), &mut paths).map_err(|e| incomplete(e.to_string()))?;
    let mut updated = Files::new();
    for path in paths {
        let bytes = fs::read(&path).map_err(|e| incomplete(e.to_string()))?;
        let path = path.strip_prefix(dir.path()).unwrap().to_owned();
        updated.insert(path, bytes);
    }
    if let Some(path) =
        proof::changed(files, &updated).find(|p| !allowed.contains(*p) || !updated.contains_key(*p))
    {
        return Err(outside(path));
    }
    Ok(updated)
}

fn digest(files: &Files) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    for (path, bytes) in files {
        for part in [path.as_os_str().as_encoded_bytes(), bytes] {
            hash.update(&(part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    hash.finalize()
}

struct Loop<'a> {
    options: &'a Options<'a>,
    check: &'a str,
    copy: &'a Copy,
    stages: &'a [Stage],
    allowed: BTreeSet<PathBuf>,
    files: Files,
    history: Vec<Value>,
}

impl Loop<'_> {
    fn judge(&self) -> std::result::Result<Verdict, Stop> {
        let verdict = evaluate(self.copy, self.stages).map_err(incomplete)?;
        if verdict.code == 2 {
            let text = verdict.report["reason"]
                .as_str()
                .or_else(|| verdict.report["errors"][0].as_str())
                .unwrap_or("evidence is missing");
            let mut stop = incomplete(format!("{}: {text}", verdict.stage));
            stop.report = Some(verdict.report);
            return Err(stop);
        }
        if verdict.stage == "policy" {
            let findings = verdict.report["findings"].as_array();
            let reachable = findings.into_iter().flatten().any(|f| {
                f["path"]
                    .as_str()
                    .is_some_and(|p| self.allowed.contains(Path::new(p)))
            });
            if !reachable {
                return Err(Stop {
                    code: 1,
                    rule: "repair/unreachable",
                    reason: "Policy findings are outside the source files that repair may change."
                        .into(),
                    next: "Fix the findings under report yourself, then start repair again.",
                    report: Some(verdict.report),
                });
            }
        }
        Ok(verdict)
    }

    fn run(&mut self) -> std::result::Result<Verdict, Stop> {
        let mut verdict = self.judge()?;
        let mut seen = BTreeSet::from([*digest(&self.files).as_bytes()]);
        for attempt in 1..=self.options.attempts {
            if verdict.code == 0 {
                return Ok(verdict);
            }
            let request = json!({
                "version":1,"check":self.check,"attempt":attempt,"attempts":self.options.attempts,
                "files":self.allowed.iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect::<Vec<_>>(),
                "stage":verdict.stage,"report":verdict.report,"history":self.history,
            });
            let mut row = json!({"attempt":attempt});
            let outcome = self.attempt(&request, &mut seen, &mut row);
            match &outcome {
                Ok(next) if next.code == 0 => row["status"] = json!("pass"),
                Ok(next) => {
                    row["status"] = json!("fail");
                    row["stage"] = json!(next.stage);
                    row["rule"] = next.report["rule"].clone();
                }
                Err(stop) => {
                    row["status"] = json!("stopped");
                    row["rule"] = json!(stop.rule);
                }
            }
            self.history.push(row);
            verdict = outcome?;
        }
        if verdict.code == 0 {
            return Ok(verdict);
        }
        Err(Stop {
            code: 1,
            rule: "repair/attempts-exhausted",
            reason: format!(
                "No proposal passed in {} attempts. The last one failed at {}.",
                self.options.attempts, verdict.stage
            ),
            next: "Review the history and fix the remaining failure, or narrow the task before retrying.",
            report: Some(verdict.report),
        })
    }

    fn attempt(
        &mut self,
        request: &Value,
        seen: &mut BTreeSet<[u8; 32]>,
        row: &mut Value,
    ) -> std::result::Result<Verdict, Stop> {
        let patch = ask(self.options, &self.files, request)?;
        row["patch"] = json!(patch);
        if !self.copy.unchanged() {
            return Err(moved());
        }
        let updated = apply(&self.files, &self.allowed, &patch)?;
        let stuck = |rule, reason: &str| Stop {
            code: 1,
            rule,
            reason: reason.into(),
            next: "Give the program different evidence or fix the remaining failure by hand.",
            report: None,
        };
        if updated == self.files {
            return Err(stuck("repair/no-change", "The proposal changes nothing."));
        }
        if !seen.insert(*digest(&updated).as_bytes()) {
            return Err(stuck(
                "repair/repeated",
                "The proposal returns to a version that already failed.",
            ));
        }
        self.copy.write(&self.files, &updated).map_err(incomplete)?;
        self.files = updated;
        self.judge()
    }
}

fn moved() -> Stop {
    Stop {
        code: 2,
        rule: "repair/workspace-changed",
        reason: "Files or the Git index changed while repair was running.".into(),
        next: "Finish the other edits, then start repair again.",
        report: None,
    }
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let options = Options::parse(&args[1..])?;
    if !git_line(&["rev-parse", "--show-prefix"])?.is_empty() {
        return Err("run repair from the root of the Git repository".into());
    }
    let (diff, plan) = proof::trusted(options.base, false)?;
    let commit = diff.commit;
    let (id, check) = proof::select(&plan, options.name)?;
    let sources = proof::roots(&check.proof_sources)?;
    let copy = Copy::create(&commit)?;
    let files = proof_files::current(&check.inputs)?;
    let allowed = files
        .keys()
        .filter(|p| proof::inside(p, &sources))
        .cloned()
        .collect();

    let stage = |name: String, args: &[&str]| Stage {
        name,
        args: args.iter().map(|s| (*s).to_owned()).collect(),
    };
    let mut stages = vec![
        stage("policy".into(), &["verify", "--staged"]),
        stage(
            "challenge".into(),
            &[
                "challenge",
                id,
                "--base",
                &commit,
                "--limit",
                &options.limit,
            ],
        ),
    ];
    for (name, replay) in plan.replay.iter().filter(|(_, r)| &r.proof == id) {
        let mut args = vec!["replay", name, "--base", &commit];
        if replay.performance.is_some() {
            args.push("--measure");
        }
        stages.push(stage(format!("replay {name}"), &args));
    }
    // Another suite over the same sources must keep its behavior too.
    for (other, check) in proof::enabled(&plan).filter(|(other, _)| *other != id) {
        let shared = proof::roots(&check.proof_sources)?;
        if shared
            .iter()
            .any(|p| proof::inside(p, &sources) || sources.iter().any(|s| s.starts_with(p)))
        {
            stages.push(stage(
                format!("preserve {other}"),
                &["preserve", other, "--base", &commit],
            ));
        }
    }
    let mut not_checked =
        vec!["Project commands under [checks]. Apply the patch, then run stst verify."];
    if !plan.replay.values().any(|r| &r.proof == id) {
        not_checked.push("Whether the source interferes with its own tests. Without a recording, read the patch for edits to assertions or test globals.");
    }
    let mut work = Loop {
        options: &options,
        check: id,
        copy: &copy,
        stages: &stages,
        allowed,
        files,
        history: Vec::new(),
    };
    let outcome = work.run().and_then(|verdict| {
        let patch = copy.patch().map_err(incomplete)?;
        Ok((verdict, patch))
    });
    let outcome = if copy.unchanged() {
        outcome
    } else {
        Err(moved())
    };
    let mut out = json!({
        "version":1,"action":"repair","check":id,"base":commit,
        "attempts":work.history.len(),"history":work.history,
        "not_checked":not_checked,
    });
    let code = match outcome {
        Ok((verdict, patch)) => {
            out["checks"] = json!(verdict.passed);
            out["next"] = json!(if patch.is_empty() {
                "The current files already pass these stages. Run stst verify."
            } else {
                "Review the patch, apply it with git apply, then run stst verify."
            });
            out["patch"] = json!(patch);
            0
        }
        Err(stop) => {
            out["rule"] = json!(stop.rule);
            out["reason"] = json!(stop.reason);
            out["next"] = json!(stop.next);
            if let Some(report) = stop.report {
                out["report"] = report;
            }
            stop.code
        }
    };
    Ok(proof::finish(out, code))
}

pub(super) fn print(v: &Value) {
    let field = |k: &str| v[k].as_str().unwrap_or("");
    println!(
        "{}  repair {}  {} attempts  {}",
        field("status").to_ascii_uppercase(),
        field("check"),
        v["attempts"].as_u64().unwrap_or(0),
        field("base")
    );
    for row in v["history"].as_array().into_iter().flatten() {
        println!(
            "  Attempt {}: {} {} {}",
            row["attempt"],
            row["status"].as_str().unwrap_or_default(),
            row["stage"].as_str().unwrap_or_default(),
            row["rule"].as_str().unwrap_or_default()
        );
    }
    for row in v["checks"].as_array().into_iter().flatten() {
        println!(
            "  {}  {}",
            row["status"].as_str().unwrap_or_default(),
            row["stage"].as_str().unwrap_or_default()
        );
    }
    proof::explain(v);
    for finding in v["report"]["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .take(5)
    {
        println!(
            "  {} [{}] {}",
            finding["path"], finding["rule"], finding["fix"]
        );
    }
    for text in v["not_checked"].as_array().into_iter().flatten() {
        println!("  Not checked: {}", text.as_str().unwrap_or_default());
    }
    if !field("patch").is_empty() {
        println!("\n{}", field("patch"));
    }
}
