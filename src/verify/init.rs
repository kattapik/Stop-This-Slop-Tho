mod runners;
mod selection;
use super::{ci::Ci, *};
use std::{collections::BTreeSet, io::Write};

const USAGE: &str = "usage: stst init [--proof] [--base checks,architecture,utility,convention,ratchet | all] [--job NAME] [--dry-run] [--json] [--check NAME --input PATH [--input PATH ...] -- PROGRAM [ARG ...]]";

struct ExplicitCheck {
    name: String,
    command: Vec<String>,
    inputs: Vec<String>,
}

#[derive(Serialize)]
struct Starter {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    test_inventory: Vec<&'static str>,
    ci: Option<Ci>,
    defaults: Defaults,
    checks: BTreeMap<String, StarterCheck>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum StarterCheck {
    Root(Vec<String>),
    Suite {
        suite: String,
    },
    Package {
        command: Vec<String>,
        cwd: String,
        inputs: Vec<String>,
    },
}

#[derive(Serialize)]
struct Defaults {
    inputs: Vec<String>,
    timeout_ms: u64,
}

impl Defaults {
    fn new(inputs: Vec<String>) -> Self {
        Self {
            inputs,
            timeout_ms: 180000,
        }
    }
}

pub(super) const LOCKFILES: [(&str, &str); 6] = [
    ("package-lock.json", "npm"),
    ("npm-shrinkwrap.json", "npm"),
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
];

fn read_manifest(dir: &Path) -> Result<Value> {
    let path = dir.join("package.json");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn package_manager(dir: &Path, manifest: &Value) -> Result<Option<&'static str>> {
    let mut manager = match manifest.get("packageManager") {
        None => None,
        Some(value) => match value.as_str().and_then(|s| s.split('@').next()) {
            Some("npm") => Some("npm"),
            Some("pnpm") => Some("pnpm"),
            Some("yarn") => Some("yarn"),
            Some("bun") => Some("bun"),
            _ => {
                return Err(format!(
                    "unsupported packageManager in {}, define [checks] explicitly",
                    dir.join("package.json").display()
                ));
            }
        },
    };
    for (file, name) in LOCKFILES {
        let path = dir.join(file);
        if path.is_file() {
            if manager.is_some_and(|previous| previous != name) {
                return Err(format!(
                    "conflicting package managers at {}, review package.json and lockfiles",
                    path.display()
                ));
            }
            manager = Some(name);
        }
    }
    Ok(manager)
}

fn cargo_commands() -> Vec<Vec<String>> {
    let locked = Path::new("Cargo.lock").is_file();
    ["fmt --check", "clippy --all-targets", "test"]
        .map(|args| {
            let mut command = vec!["cargo".to_owned()];
            command.extend(args.split_whitespace().map(str::to_owned));
            if locked && !args.starts_with("fmt") {
                command.push("--locked".into());
            }
            if args.starts_with("clippy") {
                command.extend(["--".into(), "-D".into(), "warnings".into()]);
            }
            command
        })
        .into()
}

const SCRIPT_NAMES: [(&str, &[&str]); 3] = [
    ("lint", &["lint", "lint:check", "lint-check", "check:lint"]),
    (
        "typecheck",
        &[
            "typecheck",
            "type-check",
            "type:check",
            "check:types",
            "check-types",
        ],
    ),
    (
        "test",
        &["test", "test:unit", "test:ci", "test-unit", "test-ci"],
    ),
];

fn script_commands(manifest: &Value, manager: &str) -> Vec<(&'static str, Vec<String>)> {
    let scripts = &manifest["scripts"];
    SCRIPT_NAMES
        .into_iter()
        .filter_map(|(id, names)| {
            let (name, script) = names.iter().find_map(|&name| {
                let script = scripts[name].as_str()?.trim();
                let unsuitable = script
                    .split(|c: char| c.is_whitespace() || matches!(c, '&' | '|' | ';'))
                    .any(|word| {
                        matches!(
                            word,
                            "--fix"
                                | "--fix=true"
                                | "--write"
                                | "--watch"
                                | "--watch=true"
                                | "--watchAll"
                                | "--watchAll=true"
                                | "--watch-all"
                                | "--watch-all=true"
                                | "lint:fix"
                                | "test:watch"
                        )
                    });
                (!script.is_empty() && !unsuitable).then_some((name, script))
            })?;
            let mut command = vec![manager.into(), "run".into(), name.into()];
            if id == "test" && script == "ng test" {
                if manager == "npm" {
                    command.push("--".into());
                }
                command.push("--watch=false".into());
            }
            Some((id, command))
        })
        .collect()
}

fn relative_name(path: &Path) -> Result<String> {
    path.to_str()
        .map(|p| p.replace('\\', "/"))
        .ok_or_else(|| format!("expected UTF-8 path at {}", path.display()))
}

fn generated_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "node_modules"
                | "dist"
                | "build"
                | "target"
                | "coverage"
                | "test-results"
                | "playwright-report"
                | "reports"
                | "out"
        )
}

fn discover_children(parent: &Path, dirs: &mut BTreeSet<PathBuf>) -> Result<()> {
    if !parent.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(parent).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir()
            || generated_dir(&entry.file_name().to_string_lossy())
        {
            continue;
        }
        let path = entry.path();
        if path.join("package.json").is_file() {
            let relative = path.strip_prefix(".").unwrap_or(&path);
            dirs.insert(relative.to_owned());
        }
    }
    Ok(())
}

pub(super) fn package_dirs() -> Result<Vec<String>> {
    let mut dirs = super::graph::workspace_roots()?;
    for parent in [".", "apps", "packages"] {
        discover_children(Path::new(parent), &mut dirs)?;
    }
    dirs.into_iter()
        .filter(|dir| {
            !dir.components()
                .any(|part| generated_dir(&part.as_os_str().to_string_lossy()))
        })
        .map(|dir| relative_name(&dir))
        .collect()
}

fn tool_config(name: &str) -> bool {
    name.starts_with("tsconfig.")
        || name.starts_with("jsconfig.")
        || name.contains(".config.")
        || name.starts_with(".eslintrc")
        || name.starts_with(".prettier")
        || name.starts_with(".babelrc")
        || matches!(
            name,
            "angular.json" | "nest-cli.json" | "eslint-suppressions.json"
        )
}

fn package_inputs(dir: &Path, shared: &[String]) -> Result<Vec<String>> {
    let mut inputs = shared.to_vec();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_file() && (tool_config(&name) || !name.starts_with('.')) {
            inputs.push(relative_name(&path)?);
        } else if kind.is_dir() && !generated_dir(&name) {
            collect_input_dir(&path, &mut inputs, &|_, name| !generated_dir(name))?;
        }
    }
    inputs.sort_unstable();
    inputs.dedup();
    Ok(inputs)
}

// Keep directory inputs so files added later are covered. Split around excluded subtrees.
fn collect_input_dir(
    dir: &Path,
    inputs: &mut Vec<String>,
    include_dir: &impl Fn(&Path, &str) -> bool,
) -> Result<bool> {
    let start = inputs.len();
    let mut complete = true;
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() && include_dir(&entry.path(), &name) {
            complete &= collect_input_dir(&entry.path(), inputs, include_dir)?;
        } else if kind.is_file() && (!name.starts_with('.') || tool_config(&name)) {
            inputs.push(relative_name(&entry.path())?);
        } else {
            complete = false;
        }
    }
    if complete {
        inputs.truncate(start);
        inputs.push(relative_name(dir)?);
    }
    Ok(complete)
}

fn pytest_configured() -> Result<bool> {
    if Path::new("pytest.ini").is_file() {
        return Ok(true);
    }
    let text = fs::read_to_string("pyproject.toml").map_err(|e| format!("pyproject.toml: {e}"))?;
    let doc: toml::Value = toml::from_str(&text).map_err(|e| format!("pyproject.toml: {e}"))?;
    let at = |keys: &[&str]| keys.iter().try_fold(&doc, |value, key| value.get(*key));
    let has_dependency = |dependencies: &toml::Value| {
        dependencies.as_array().is_some_and(|dependencies| {
            dependencies
                .iter()
                .filter_map(toml::Value::as_str)
                .any(|requirement| {
                    requirement
                        .trim_start()
                        .split(|ch: char| {
                            !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_' | '.')
                        })
                        .next()
                        .is_some_and(|name| name.eq_ignore_ascii_case("pytest"))
                })
        })
    };
    let has_poetry_dependency = |parent: &toml::Value| {
        ["dependencies", "dev-dependencies"].into_iter().any(|key| {
            parent
                .get(key)
                .and_then(toml::Value::as_table)
                .is_some_and(|deps| deps.keys().any(|name| name.eq_ignore_ascii_case("pytest")))
        })
    };
    Ok(at(&["tool", "pytest"]).is_some_and(toml::Value::is_table)
        || at(&["project", "dependencies"]).is_some_and(has_dependency)
        || [
            &["project", "optional-dependencies"][..],
            &["dependency-groups"][..],
        ]
        .into_iter()
        .filter_map(|keys| at(keys).and_then(toml::Value::as_table))
        .any(|groups| groups.values().any(has_dependency))
        || at(&["tool", "poetry"]).is_some_and(has_poetry_dependency)
        || at(&["tool", "poetry", "group"])
            .and_then(toml::Value::as_table)
            .is_some_and(|groups| groups.values().any(has_poetry_dependency)))
}

fn native_dir(path: &Path, name: &str) -> bool {
    (!generated_dir(name) || name == "build")
        && name != "__pycache__"
        && !path.join("pyvenv.cfg").is_file()
}

fn native_root_file(path: &Path, name: &str, go: bool, python: bool) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str());
    go && (matches!(name, "go.mod" | "go.sum" | "go.work" | "go.work.sum")
        || matches!(
            ext,
            Some("go" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "s" | "S" | "syso")
        ))
        || python
            && (matches!(
                name,
                "pyproject.toml"
                    | "pytest.ini"
                    | "setup.cfg"
                    | "tox.ini"
                    | "uv.lock"
                    | "poetry.lock"
                    | "Pipfile"
                    | "Pipfile.lock"
            ) || (name.starts_with("requirements") && name.ends_with(".txt"))
                || matches!(ext, Some("py" | "pyi")))
}

fn render(plan: Starter) -> Result<String> {
    // Validate the assembled plan once, after attaching its proof profiles.
    toml::to_string(&plan).map_err(|e| e.to_string())
}

fn generate(
    job: Option<&str>,
    dirs: &[String],
    explicit: Option<ExplicitCheck>,
    discovered: &runners::Discovery,
) -> Result<String> {
    if let Some(ExplicitCheck {
        name,
        command,
        inputs,
    }) = explicit
    {
        return render(Starter {
            test_inventory: Vec::new(),
            ci: None,
            defaults: Defaults::new(inputs),
            checks: BTreeMap::from([(name, StarterCheck::Root(command))]),
        });
    }
    let cargo = Path::new("Cargo.toml").is_file();
    let node = Path::new("package.json").is_file();
    let go = Path::new("go.mod").is_file();
    let python = Path::new("pyproject.toml").is_file() || Path::new("pytest.ini").is_file();
    let mut inputs: Vec<_> = [
        "src",
        "tests",
        "test",
        "__tests__",
        "spec",
        "specs",
        "e2e",
        "integration",
        "playwright",
        "cypress",
        "examples",
        "lib",
        "app",
        "packages",
        "apps",
        "crates",
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "rust-toolchain.toml",
        "package.json",
        "pnpm-workspace.yaml",
    ]
    .into_iter()
    .chain(node.then_some("scripts"))
    .chain(LOCKFILES.map(|(file, _)| file))
    .filter(|p| {
        let path = Path::new(p);
        if go || python {
            path.is_file()
        } else {
            path.exists()
        }
    })
    .map(str::to_owned)
    .collect();
    if cargo && Path::new("benches").is_dir() {
        for file in glob::glob("benches/*.rs").map_err(|e| e.to_string())? {
            inputs.push(
                file.map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    let mut sources = Vec::new();
    for entry in fs::read_dir(".").map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let path = Path::new(&name);
        let name = name.to_string_lossy();
        if kind.is_dir() && (go || python) && native_dir(path, &name) {
            collect_input_dir(path, &mut sources, &native_dir)?;
        } else if path.is_file()
            && (crate::supported(path)
                || (name.starts_with("tsconfig.") && name.ends_with(".json"))
                || native_root_file(path, &name, go, python))
            && !inputs.iter().any(|input| input == &name)
        {
            sources.push(name.into_owned());
        }
    }
    sources.sort();
    inputs.extend(sources);
    let workflows: Vec<_> = [".github/workflows/ci.yml", ".github/workflows/ci.yaml"]
        .into_iter()
        .filter(|p| Path::new(p).is_file())
        .collect();
    let (ci, commands) = match workflows.as_slice() {
        [_] if inputs.is_empty() => {
            return Err("no project inputs detected, define [checks] in stst.toml".into());
        }
        [path] => {
            let (ci, commands) = Ci::discover(PathBuf::from(path), job)?;
            inputs.push(path.to_string());
            (Some(ci), commands)
        }
        [] if job.is_some() => {
            return Err("--job requires .github/workflows/ci.yml or ci.yaml".into());
        }
        [] => (None, if cargo { cargo_commands() } else { Vec::new() }),
        _ => return Err("multiple CI workflows found, select one manually in [ci]".into()),
    };
    let mut checks = BTreeMap::new();
    for (i, command) in commands.into_iter().enumerate() {
        let name = match command
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            ["cargo", "test", ..] => "rust",
            ["cargo", "fmt", ..] => "format",
            ["cargo", "clippy", ..] => "clippy",
            [_, "run", name] if matches!(*name, "lint" | "typecheck" | "test") => name,
            _ => "step",
        }
        .to_owned();
        let id = if name == "step" || checks.contains_key(&name) {
            format!("{name}_{}", i + 1)
        } else {
            name
        };
        checks.insert(id, StarterCheck::Root(command));
    }
    if ci.is_none() {
        if go {
            checks.insert(
                "go".into(),
                StarterCheck::Root(["go", "test", "./..."].map(str::to_owned).into()),
            );
        }
        if python && pytest_configured()? {
            checks.insert(
                "python".into(),
                StarterCheck::Root(["python", "-B", "-m", "pytest"].map(str::to_owned).into()),
            );
        }
        let root = Path::new(".");
        let manifest = if node {
            read_manifest(root)?
        } else {
            Value::Null
        };
        let manager = if node || !dirs.is_empty() {
            package_manager(root, &manifest)?.unwrap_or("npm")
        } else {
            "npm"
        };
        for (id, command) in script_commands(&manifest, manager) {
            checks.insert(id.to_owned(), StarterCheck::Root(command));
        }
        let mut shared = Vec::new();
        if !dirs.is_empty() {
            for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if entry.file_type().map_err(|e| e.to_string())?.is_file()
                    && (tool_config(&name)
                        || matches!(&*name, "package.json" | "pnpm-workspace.yaml")
                        || LOCKFILES.iter().any(|(file, _)| file == &name))
                {
                    shared.push(name.into_owned());
                }
            }
        }
        for cwd in dirs {
            let dir = Path::new(cwd);
            let manifest = read_manifest(dir)?;
            let manager = package_manager(dir, &manifest)?.unwrap_or(manager);
            let commands = script_commands(&manifest, manager);
            if commands.is_empty() {
                continue;
            }
            let inputs = package_inputs(dir, &shared)?;
            for (id, command) in commands {
                checks.insert(
                    format!("{cwd}.{id}"),
                    StarterCheck::Package {
                        command,
                        cwd: cwd.clone(),
                        inputs: inputs.clone(),
                    },
                );
            }
        }
    }
    if ci.is_none() {
        discovered.ordinary_checks(&mut checks);
    }
    if checks.is_empty() {
        return Ok(String::new());
    }
    render(Starter {
        test_inventory: if cargo { vec!["rust"] } else { vec![] },
        ci,
        defaults: Defaults::new(inputs),
        checks,
    })
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let mut parts = args.splitn(2, |arg| arg == "--");
    let mut args = parts.next().unwrap().iter();
    let command = parts.next();
    let mut json = false;
    let mut base = None;
    let mut job = None;
    let mut preview = false;
    let mut proof = false;
    let mut name = None;
    let mut inputs = Vec::new();
    let mut sources = Vec::new();
    let mut tests = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--dry-run" => preview = true,
            "--proof" if !proof => proof = true,
            "--base" if base.is_none() => {
                base = Some(args.next().ok_or("missing base sections")?.as_str())
            }
            "--job" if job.is_none() => job = Some(args.next().ok_or("missing job name")?.as_str()),
            "--check" if name.is_none() => name = Some(args.next().ok_or("missing check name")?),
            "--source" | "--tests" => {
                let path = args
                    .next()
                    .filter(|p| !p.starts_with("--"))
                    .ok_or("missing proof path")?;
                let list = if arg == "--source" {
                    &mut sources
                } else {
                    &mut tests
                };
                list.push(relative_name(Path::new(path))?);
            }
            "--input" => inputs.push(relative_name(Path::new(
                args.next().ok_or("missing input path")?,
            ))?),
            _ => return Err(USAGE.into()),
        }
    }
    if !sources.is_empty() || !tests.is_empty() {
        if !proof || job.is_some() || base.is_some() || sources.is_empty() || tests.is_empty() {
            return Err("use --proof --check NAME --source PATH --tests PATH [--input SUPPORT] -- PROGRAM [ARG ...]".into());
        }
        let id = name.ok_or("missing --check NAME")?;
        let argv = command.ok_or("missing -- PROGRAM for the proof runner")?;
        return runners::custom(id, argv, sources, tests, inputs, preview);
    }
    let explicit = match (name, command) {
        (Some(name), Some(command)) if !command.is_empty() && !inputs.is_empty() => {
            if job.is_some() {
                return Err("--check cannot be combined with --job".into());
            }
            if base
                .is_some_and(|base| base != "all" && !base.split(',').any(|v| v.trim() == "checks"))
            {
                return Err("--check requires checks in --base".into());
            }
            base = base.or(Some("checks"));
            Some(ExplicitCheck {
                name: name.clone(),
                command: command.to_vec(),
                inputs,
            })
        }
        (None, None) if inputs.is_empty() => None,
        _ => {
            return Err(
                "expected --check NAME --input PATH [--input PATH ...] -- PROGRAM [ARG ...]".into(),
            );
        }
    };
    let path = Path::new("stst.toml");
    if proof {
        if explicit.is_some() || base.is_some() || job.is_some() {
            return Err("use --proof alone with optional --dry-run or --json".into());
        }
        if let Some(prior) = setup::read("stst.toml")? {
            return runners::upgrade(prior, preview);
        }
    }
    if !preview && path.is_dir() {
        return Err("stst.toml is a directory, expected a file".into());
    }
    if !preview && path.try_exists().map_err(|e| e.to_string())? {
        return Ok((
            0,
            json!({"version":1,"status":"exists","path":path,"next":"Existing stst.toml left unchanged. Use stst init --proof --dry-run to preview adding proof runners."}),
        ));
    }
    let mut result = selection::prepare(
        job,
        base,
        !proof && !preview && !json && base.is_none(),
        explicit,
    )?;
    if result["status"] == "cancelled" {
        return Ok((0, result));
    }
    if proof
        && !result["runners"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| r["status"] == "configured")
    {
        result["status"] = json!("incomplete");
        result["reason"] = json!(
            "No compatible suite found. Configure a custom proof runner with separate source and test paths."
        );
        return Ok((2, result));
    }
    save(result, preview)
}

fn save(mut result: Value, preview: bool) -> Result<(u8, Value)> {
    let config = result["config"].as_str().ok_or("missing generated plan")?;
    let path = Path::new("stst.toml");
    if !preview {
        let mut file = tempfile::NamedTempFile::new_in(".").map_err(|e| e.to_string())?;
        file.write_all(config.as_bytes())
            .map_err(|e| e.to_string())?;
        file.persist_noclobber(path)
            .map_err(|e| format!("stst.toml: {e}"))?;
    }
    result["status"] = json!(if preview { "preview" } else { "created" });
    result["next"] =
        json!("Review stst.toml and commit it separately before running protected checks.");
    Ok((0, result))
}
