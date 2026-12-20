use super::{ci::Ci, *};
use std::io::Write;

#[derive(Serialize)]
struct Starter {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    test_inventory: Vec<&'static str>,
    ci: Option<Ci>,
    defaults: Defaults,
    checks: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize)]
struct Defaults {
    inputs: Vec<String>,
    timeout_ms: u64,
}

pub(super) const LOCKFILES: [(&str, &str); 6] = [
    ("package-lock.json", "npm"),
    ("npm-shrinkwrap.json", "npm"),
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
];

fn package_manager(manifest: &Value) -> Result<&str> {
    let mut manager = match manifest.get("packageManager") {
        None => None,
        Some(value) => match value.as_str().and_then(|s| s.split('@').next()) {
            Some(name @ ("npm" | "pnpm" | "yarn" | "bun")) => Some(name),
            _ => {
                return Err(
                    "unsupported packageManager in package.json, define [checks] explicitly".into(),
                );
            }
        },
    };
    for (file, name) in LOCKFILES {
        if Path::new(file).is_file() {
            if manager.is_some_and(|previous| previous != name) {
                return Err(format!(
                    "conflicting package managers at {file}, review package.json and lockfiles"
                ));
            }
            manager = Some(name);
        }
    }
    Ok(manager.unwrap_or("npm"))
}

fn local_commands(cargo: bool, node: bool) -> Result<Vec<Vec<String>>> {
    let mut commands = Vec::new();
    if cargo {
        let locked = Path::new("Cargo.lock").is_file();
        for args in ["fmt --check", "clippy --all-targets", "test"] {
            let mut command = vec!["cargo".to_owned()];
            command.extend(args.split_whitespace().map(str::to_owned));
            if locked && !args.starts_with("fmt") {
                command.push("--locked".into());
            }
            if args.starts_with("clippy") {
                command.extend(["--".into(), "-D".into(), "warnings".into()]);
            }
            commands.push(command);
        }
    }
    if node {
        let manifest: Value =
            serde_json::from_str(&fs::read_to_string("package.json").map_err(|e| e.to_string())?)
                .map_err(|e| format!("package.json: {e}"))?;
        let manager = package_manager(&manifest)?;
        for name in ["lint", "typecheck", "test"] {
            if manifest["scripts"][name]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
            {
                commands.push(vec![manager.into(), "run".into(), name.into()]);
            }
        }
    }
    Ok(commands)
}

fn generate(job: Option<&str>) -> Result<String> {
    let cargo = Path::new("Cargo.toml").is_file();
    let node = Path::new("package.json").is_file();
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
    .filter(|p| Path::new(p).exists())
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
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path.file_name().unwrap().to_string_lossy();
        if path.is_file()
            && (crate::supported(&path)
                || path.extension().is_some_and(|ext| ext == "rs")
                || (name.starts_with("tsconfig.") && name.ends_with(".json")))
            && !inputs.contains(&name.to_string())
        {
            sources.push(name.into_owned());
        }
    }
    sources.sort();
    inputs.extend(sources);
    if inputs.is_empty() {
        return Err("no project inputs detected, define [checks] in stst.toml".into());
    }
    let workflows: Vec<_> = [".github/workflows/ci.yml", ".github/workflows/ci.yaml"]
        .into_iter()
        .filter(|p| Path::new(p).is_file())
        .collect();
    let (ci, commands) = match workflows.as_slice() {
        [path] => {
            let (ci, commands) = Ci::discover(PathBuf::from(path), job)?;
            inputs.push(path.to_string());
            (Some(ci), commands)
        }
        [] if job.is_some() => {
            return Err("--job requires .github/workflows/ci.yml or ci.yaml".into());
        }
        [] => (None, local_commands(cargo, node)?),
        _ => return Err("multiple CI workflows found, select one manually in [ci]".into()),
    };
    if commands.is_empty() {
        return Err("no checks detected, define [checks] in stst.toml for this project".into());
    }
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
        checks.insert(id, command);
    }
    let plan = Starter {
        test_inventory: if cargo { vec!["rust"] } else { vec![] },
        ci,
        defaults: Defaults {
            inputs,
            timeout_ms: 180000,
        },
        checks,
    };
    let text = toml::to_string(&plan).map_err(|e| e.to_string())?;
    validate(&parse_plan(&text)?)?;
    Ok(text)
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let mut args = args.iter();
    let mut job = None;
    let mut preview = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => {}
            "--dry-run" => preview = true,
            "--job" if job.is_none() => job = Some(args.next().ok_or("missing job name")?.as_str()),
            _ => return Err("usage: stst init [--job NAME] [--dry-run] [--json]".into()),
        }
    }
    let path = Path::new("stst.toml");
    if !preview && path.is_dir() {
        return Err("stst.toml is a directory, expected a file".into());
    }
    if !preview && path.try_exists().map_err(|e| e.to_string())? {
        return Ok((
            0,
            json!({"version":1,"status":"exists","path":path,"next":"Existing stst.toml left unchanged. Use stst init --dry-run to preview."}),
        ));
    }
    let config = generate(job)?;
    if !preview {
        let mut file = fs::File::create_new(path).map_err(|e| format!("stst.toml: {e}"))?;
        file.write_all(config.as_bytes())
            .map_err(|e| format!("stst.toml: {e}"))?;
    }
    Ok((
        0,
        json!({"version":1,"status":if preview {"preview"} else {"created"},"path":path,"config":config,"next":"Review the commands and inputs before running stst verify."}),
    ))
}
