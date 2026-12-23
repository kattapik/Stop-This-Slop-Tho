use super::*;
use crate::verify::profile::{Profile, Runner};

#[derive(Default)]
pub(super) struct Discovery {
    pub profiles: BTreeMap<String, Profile>,
    pub reports: Vec<Value>,
}

fn name(dir: &str, runner: &str) -> String {
    if dir.is_empty() {
        runner.into()
    } else {
        format!("{dir}.{runner}")
    }
}

impl Discovery {
    fn unsupported(&mut self, dir: &str, runner: &str, reason: &str) {
        self.reports.push(
            json!({"id":name(dir, runner),"runner":runner,"status":"unconfigured","reason":reason}),
        );
    }
    fn add(
        &mut self,
        dir: &str,
        runner: Runner,
        sources: Vec<String>,
        tests: BTreeSet<String>,
        support: &[&str],
    ) -> Result<()> {
        let label = serde_json::to_value(runner).unwrap();
        let label = label.as_str().unwrap();
        if sources.is_empty() {
            self.unsupported(
                dir,
                label,
                "No separate source root. Declare sources and tests explicitly.",
            );
            return Ok(());
        }
        let cwd = (!dir.is_empty()).then(|| dir.to_string());
        let id = name(dir, label);
        let support = support
            .iter()
            .filter(|p| Path::new(dir).join(p).exists())
            .map(|s| s.to_string())
            .collect();
        let profile = Profile {
            runner,
            cwd,
            sources,
            tests: tests.into_iter().collect(),
            support,
            command: vec![],
            timeout_ms: None,
        };
        profile.check()?;
        self.reports.push(json!({"id":id,"runner":runner,"status":"configured","sources":profile.sources,
            "tests":profile.tests,"support":profile.support,"cwd":profile.cwd.as_deref().unwrap_or(".")}));
        self.profiles.insert(id, profile);
        Ok(())
    }

    pub fn section(&self) -> Result<String> {
        if self.profiles.is_empty() {
            return Ok(String::new());
        }
        toml::to_string(&json!({"proof":self.profiles})).map_err(|e| e.to_string())
    }

    pub fn ordinary_checks(&self, checks: &mut BTreeMap<String, StarterCheck>) {
        for (id, profile) in &self.profiles {
            let dir = profile.cwd.as_deref().unwrap_or("");
            match profile.runner {
                Runner::Node if !checks.contains_key(&name(dir, "test")) => (),
                Runner::Unittest | Runner::Pytest if !checks.contains_key("python") => (),
                _ => continue,
            }
            checks
                .entry(id.clone())
                .or_insert(StarterCheck::Suite { suite: id.clone() });
        }
    }
}

fn imports_node_test(path: &str, source: &str) -> bool {
    use oxc_ast::{
        AstKind,
        ast::{Argument, Expression},
    };
    crate::lint::analyze(path, source, |ctx| Ok(ctx.semantic.nodes().iter().any(|node| {
        match node.kind() {
            AstKind::CallExpression(call) if matches!(&call.callee, Expression::Identifier(id) if id.name == "require") =>
                matches!(call.arguments.as_slice(), [Argument::StringLiteral(s)] if s.value.as_str() == Some("node:test")),
            kind => crate::rules::patterns::dependency(kind) == Some("node:test"),
        }
    }))).unwrap_or(false)
}

const TESTS: [&str; 4] = ["tests", "test", "__tests__", "spec"];

fn inputs(files: &[&str], ext: &[&str]) -> Vec<String> {
    let matched = |path: &str| ext.iter().any(|e| path.ends_with(e));
    let roots: Vec<_> = ["src", "lib", "app"]
        .into_iter()
        .filter(|dir| {
            files
                .iter()
                .any(|p| p.starts_with(&format!("{dir}/")) && matched(p))
        })
        .map(str::to_owned)
        .collect();
    if !roots.is_empty() {
        return roots;
    }
    let packages: BTreeSet<_> = files
        .iter()
        .filter_map(|p| {
            let (dir, name) = p.split_once('/')?;
            if TESTS.contains(&dir) || !matched(p) {
                return None;
            }
            (matches!(dir, "bin" | "scripts") || name == "__init__.py").then(|| dir.to_owned())
        })
        .collect();
    if !packages.is_empty() {
        return packages.into_iter().collect();
    }
    files
        .iter()
        .filter(|p| {
            !p.contains('/')
                && matched(p)
                && !p.contains(".test.")
                && !p.contains(".spec.")
                && !p.starts_with("test_")
                && !p.ends_with("_test.py")
                && **p != "conftest.py"
        })
        .map(|p| p.to_string())
        .collect()
}

fn scan(out: &mut Discovery, dir: &str, files: &[&str]) -> Result<()> {
    let base = Path::new(dir);
    let mut node = BTreeSet::new();
    let mut unknown_js = false;
    let mut python = BTreeSet::new();
    let mut has_pytest = false;
    let mut unit = false;
    let mut rust = false;
    for path in files {
        let Some((first, rest)) = path.split_once('/') else {
            continue;
        };
        if !TESTS.contains(&first) {
            continue;
        }
        let file = rest.rsplit('/').next().unwrap();
        if first == "tests"
            && (rest.ends_with(".rs") && !rest.contains('/') || rest.ends_with("/main.rs"))
        {
            rust = true;
        } else if (file.starts_with("test") || file.ends_with("_test.py")) && file.ends_with(".py")
        {
            let body = fs::read_to_string(base.join(path)).map_err(|e| format!("{path}: {e}"))?;
            unit |= body.contains("unittest") && body.contains("TestCase");
            has_pytest |= body.contains("import pytest") || body.contains("from pytest ");
            python.insert(first.to_owned());
        } else if crate::javascript(Path::new(path))
            && (file.contains(".test.") || file.contains(".spec."))
        {
            let body = fs::read_to_string(base.join(path)).map_err(|e| format!("{path}: {e}"))?;
            if (file.ends_with(".js") || file.ends_with(".mjs") || file.ends_with(".cjs"))
                && imports_node_test(path, &body)
            {
                node.insert(first.to_owned());
            } else {
                unknown_js = true;
            }
        }
    }
    if !node.is_empty() && !unknown_js {
        out.add(
            dir,
            Runner::Node,
            inputs(files, &[".js", ".mjs", ".cjs", ".ts", ".mts", ".cts"]),
            node,
            &[
                "package.json",
                "package-lock.json",
                "npm-shrinkwrap.json",
                "pnpm-lock.yaml",
                "yarn.lock",
                "bun.lock",
                "bun.lockb",
            ],
        )?;
    } else if unknown_js
        || base.join("package.json").is_file()
            && read_manifest(base)?["scripts"]["test"].is_string()
    {
        out.unsupported(dir,"javascript","No unambiguous node:test suite in a separate test directory. Keep the project check or supply a custom proof runner.");
    }
    if !dir.is_empty() {
        return Ok(());
    }
    if !python.is_empty() {
        let configured = (base.join("pyproject.toml").is_file()
            || base.join("pytest.ini").is_file())
            && pytest_configured()?;
        let runner = if configured || has_pytest {
            Some(Runner::Pytest)
        } else if unit {
            Some(Runner::Unittest)
        } else {
            None
        };
        if let Some(runner) = runner {
            out.add(
                dir,
                runner,
                inputs(files, &[".py", ".pyi"]),
                python,
                &[
                    "pyproject.toml",
                    "pytest.ini",
                    "setup.cfg",
                    "tox.ini",
                    "conftest.py",
                    "uv.lock",
                    "poetry.lock",
                    "requirements.txt",
                ],
            )?;
        } else {
            out.unsupported(
                dir,
                "python",
                "Declare pytest or use unittest.TestCase in a separate test directory.",
            );
        }
    }
    if base.join("Cargo.toml").is_file() {
        if rust
            && files
                .iter()
                .any(|p| p.starts_with("src/") && p.ends_with(".rs"))
        {
            out.add(
                dir,
                Runner::Cargo,
                vec!["src".into()],
                BTreeSet::from(["tests".into()]),
                &[
                    "Cargo.toml",
                    "Cargo.lock",
                    "build.rs",
                    "rust-toolchain.toml",
                    ".cargo/config.toml",
                    "examples",
                    "skills",
                    "benches",
                    "fixtures",
                    ".github/workflows/ci.yml",
                ],
            )?;
        } else {
            out.unsupported(
                dir,
                "cargo",
                "Cargo proof needs src/ and a separate tests/ integration target.",
            );
        }
    }
    if base.join("go.mod").is_file() {
        out.unsupported(dir,"go","Run go test ./... through verify. For proof, configure a runner that emits stable case IDs.");
    }
    Ok(())
}

pub(super) fn discover(dirs: &[String]) -> Result<Discovery> {
    let mut out = Discovery::default();
    let roots: BTreeSet<_> = dirs.iter().map(String::as_str).collect();
    let files = crate::git::project_sources()?
        .into_iter()
        .map(|s| s.replace('\\', "/"))
        .collect::<Vec<_>>();
    let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for path in &files {
        let (dir, file) = path
            .match_indices('/')
            .rev()
            .find_map(|(i, _)| {
                let parent = &path[..i];
                roots.contains(parent).then_some((parent, &path[i + 1..]))
            })
            .unwrap_or(("", path));
        if !file.split('/').any(generated_dir) {
            groups.entry(dir).or_default().push(file);
        }
    }
    for dir in std::iter::once("").chain(dirs.iter().map(String::as_str)) {
        scan(&mut out, dir, groups.get(dir).map_or(&[], Vec::as_slice))?;
    }
    Ok(out)
}

pub(super) fn upgrade(prior: String, preview: bool) -> Result<(u8, Value)> {
    append(prior, discover(&package_dirs()?)?, preview)
}

pub(super) fn custom(
    id: &str,
    argv: &[String],
    sources: Vec<String>,
    tests: Vec<String>,
    support: Vec<String>,
    preview: bool,
) -> Result<(u8, Value)> {
    let profile = Profile {
        runner: Runner::Custom,
        cwd: None,
        sources,
        tests,
        support,
        command: argv.to_vec(),
        timeout_ms: None,
    };
    let check = profile.check()?;
    let reports = vec![json!({"id":id, "runner":"custom", "status":"configured",
        "sources":profile.sources, "tests":profile.tests,"support":profile.support})];
    let found = Discovery {
        profiles: BTreeMap::from([(id.to_owned(), profile)]),
        reports,
    };
    if let Some(prior) = setup::read("stst.toml")? {
        return append(prior, found, preview);
    }
    let inputs = check
        .inputs
        .iter()
        .map(|p| relative_name(p))
        .collect::<Result<_>>()?;
    let mut config = render(Starter {
        test_inventory: vec![],
        ci: None,
        defaults: Defaults::new(inputs),
        checks: BTreeMap::from([(id.to_owned(), StarterCheck::Root(argv.to_vec()))]),
    })?;
    config.push_str(&found.section()?);
    validate_checks(&parse_plan(&config)?)?;
    let result = json!({"version":1,"path":"stst.toml","config":config,"runners":found.reports});
    super::save(result, preview)
}

fn append(prior: String, mut found: Discovery, preview: bool) -> Result<(u8, Value)> {
    let doc: toml::Table = toml::from_str(&prior).map_err(|e| e.to_string())?;
    if let Some(existing) = doc.get("proof") {
        let profiles = existing.as_table().ok_or("expected [proof] table")?;
        for (id, p) in &found.profiles {
            if p.runner == Runner::Custom
                && let Some(old) = profiles.get(id)
                && &toml::Value::try_from(p).map_err(|e| e.to_string())? != old
            {
                return Err(format!(
                    "proof.{id} exists with different settings. Choose a new ID or review the existing profile."
                ));
            }
        }
        found.profiles.retain(|id, _| !profiles.contains_key(id));
        for row in &mut found.reports {
            if profiles.contains_key(row["id"].as_str().unwrap()) {
                row["status"] = json!("existing");
            }
        }
    }
    let section = found.section()?;
    let config = if section.is_empty() {
        prior.clone()
    } else {
        format!("{prior}\n{section}")
    };
    let already = doc
        .get("proof")
        .and_then(toml::Value::as_table)
        .is_some_and(|t| !t.is_empty())
        || doc
            .get("checks")
            .and_then(toml::Value::as_table)
            .is_some_and(|t| {
                t.values().any(|c| {
                    c.get("proof_tests")
                        .and_then(toml::Value::as_array)
                        .is_some_and(|v| !v.is_empty())
                })
            });
    if !already && section.is_empty() {
        return Ok((
            2,
            json!({"version":1,"status":"incomplete","runners":found.reports,
            "reason":"No compatible suite found. Configure a custom proof runner with separate source and test paths."}),
        ));
    }
    validate_checks(&parse_plan(&config)?)?;
    let status = if preview {
        "preview"
    } else if section.is_empty() {
        "exists"
    } else {
        setup::append_plan(&prior, &config)?;
        "updated"
    };
    Ok((
        0,
        json!({"version":1,"status":status,"path":"stst.toml","config":config,"runners":found.reports,
        "next":"Review and commit the proof settings separately before comparing changes."}),
    ))
}
