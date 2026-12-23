mod draft;

use super::{BTreeMap, Path, Result, Value, fs, json};
use crate::{File, Policy, git, index, policy_files};
use draft::Draft;
use std::collections::BTreeSet;

const USAGE: &str = "usage: stst rule discover [name] --for <file> | preview <id> --for <file> (--utility <name> | --kind <kind>) [options] | test <draft.toml> --for <file> --reject <file> --accept <file> | impact <draft.toml> [--json]";

#[derive(Default)]
struct Options<'a> {
    values: BTreeMap<&'a str, &'a str>,
    properties: Vec<&'a str>,
}

impl<'a> Options<'a> {
    fn get(&self, key: &str) -> Option<&'a str> {
        self.values.get(key).copied()
    }

    fn required(&self, key: &str) -> Result<&'a str> {
        self.get(key).ok_or_else(|| format!("missing {key}"))
    }

    fn caller(&self) -> Result<String> {
        let path = self.required("--for")?.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path);
        if path.contains(':')
            || path.split('/').any(|s| matches!(s, "" | "." | ".."))
            || !crate::supported(Path::new(path))
            || Path::new(path).is_dir()
        {
            return Err("--for expects a repository-relative source file".into());
        }
        Ok(path.into())
    }
}

pub(super) fn run(args: &[String]) -> Result<(u8, Value)> {
    let (action, args) = args.split_first().ok_or(USAGE)?;
    let allowed: &[&str] = match action.as_str() {
        "discover" => &["--for"],
        "preview" => &[
            "--for",
            "--utility",
            "--kind",
            "--pattern",
            "--from",
            "--symbol",
            "--include",
            "--reason",
            "--fix",
            "--out",
            "--property",
            "--max",
        ],
        "test" => &["--for", "--reject", "--accept"],
        "impact" => &[],
        _ => return Err(USAGE.into()),
    };
    let mut options = Options::default();
    let mut arg = None;
    let mut iter = args.iter().map(String::as_str);
    while let Some(key) = iter.next() {
        if key == "--json" {
            continue;
        }
        if !key.starts_with('-') && arg.is_none() {
            arg = Some(key);
            continue;
        }
        if !allowed.contains(&key) {
            return Err(format!("unexpected argument {key}\n{USAGE}"));
        }
        let value = iter
            .next()
            .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
            .ok_or_else(|| format!("missing value for {key}"))?;
        if key == "--property" {
            options.properties.push(value);
        } else if options.values.insert(key, value).is_some() {
            return Err(format!("duplicate option {key}"));
        }
    }
    match action.as_str() {
        "discover" => {
            let caller = options.caller()?;
            let name = arg.unwrap_or("");
            let mut result = discover(&caller, name)?;
            if !name.is_empty()
                && let Err(reason) = draft::route(&result, &caller, name)
            {
                result["reason"] = json!(reason);
            }
            Ok((0, result))
        }
        "preview" => draft::preview(arg.ok_or("missing rule ID")?, &options),
        _ => {
            let path = arg.ok_or("missing draft.toml")?;
            let candidate = Draft::load(&read(path)?)?;
            if action == "test" {
                test(&candidate, &options)
            } else {
                impact(&candidate)
            }
        }
    }
}

fn read(path: &str) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

fn discover(caller: &str, name: &str) -> Result<Value> {
    let config = policy_files::default_path()?;
    let (policy, salt, _) = config
        .map(|path| policy_files::load(path, read))
        .transpose()?
        .unwrap_or_default();
    let mut result = policy.explain(caller, config)?;
    result["version"] = json!(1);
    result["status"] = json!("pass");
    result["action"] = json!("discover");
    if crate::javascript(Path::new(caller)) {
        result.as_object_mut().unwrap().remove("utilities");
        let found = index::lookup(
            &policy,
            &salt,
            name,
            index::UtilityScope::Production,
            Some(caller),
        )?;
        for field in ["utility", "declared", "index"] {
            result[field] = found[field].clone();
        }
    } else if !name.is_empty() {
        return Err("caller-specific helper lookup requires a JS/TS file".into());
    }
    Ok(result)
}

fn sources(skip: Option<&str>) -> Result<Vec<File>> {
    git::project_sources()?
        .into_iter()
        .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
        .filter(|p| skip != Some(p.as_str()))
        .map(|path| {
            let bytes = fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
            Ok(File { path, bytes })
        })
        .collect()
}

fn test(draft: &Draft, opts: &Options) -> Result<(u8, Value)> {
    let caller = opts.caller()?;
    draft.check_scope(&caller)?;
    let mut files = if draft.policy.needs_index() {
        sources(Some(&caller))?
    } else {
        vec![]
    };
    let mut cases = vec![];
    let mut code = 0;
    for (flag, reject) in [("--reject", true), ("--accept", false)] {
        let path = opts.required(flag)?;
        let text = read(path)?;
        if text.trim().is_empty() {
            return Err(format!("{path}: empty example"));
        }
        files.push(File {
            path: caller.clone(),
            bytes: text.into_bytes(),
        });
        let mut report = index::staged(&files, &draft.policy);
        files.pop();
        report.findings.retain(|f| f.path == caller);
        let matched = report
            .findings
            .iter()
            .any(|f| f.rule == draft.id && f.severity.is_none());
        let unexpected = report.findings.iter().any(|f| f.rule != draft.id);
        let state = if !report.errors.is_empty() || report.checked != files.len() + 1 {
            2
        } else {
            u8::from(matched != reject || unexpected)
        };
        code = code.max(state);
        cases.push(
            json!({"example":path,"expect":&flag[2..],"matched":matched,"checked":report.checked,
            "status":status(state),"findings":report.findings,"errors":report.errors}),
        );
    }
    Ok((
        code,
        json!({"version":1,"action":"test","status":status(code),"rule":draft.id,"caller":caller,"cases":cases}),
    ))
}

fn impact(draft: &Draft) -> Result<(u8, Value)> {
    let files = sources(None)?;
    if !files.iter().any(|file| draft.in_scope(&file.path)) {
        return Err(
            "no project sources match the draft scope, check the include and exclude patterns"
                .into(),
        );
    }
    let mut report = index::staged(&files, &draft.policy);
    let total = report.findings.len();
    report.findings.retain(|f| f.rule == draft.id);
    let affected = report
        .findings
        .iter()
        .map(|f| &f.path)
        .collect::<BTreeSet<_>>();
    let code = super::project::report_code(&report);
    Ok((
        code,
        json!({"version":1,"action":"impact","status":status(code),"rule":draft.id,
        "checked":report.checked,"affected":affected.len(),"other_findings":total-report.findings.len(),
        "findings":report.findings,"errors":report.errors}),
    ))
}

fn status(code: u8) -> &'static str {
    ["pass", "fail", "incomplete"][code as usize]
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn show(v: &Value) {
    for f in v["findings"].as_array().into_iter().flatten().take(5) {
        println!(
            "{}:{} [{}] {} {}",
            field(f, "path"),
            f["line"],
            field(f, "rule"),
            field(f, "reason"),
            field(f, "fix")
        );
    }
    for e in v["errors"].as_array().into_iter().flatten() {
        eprintln!("{}", e.as_str().unwrap_or_default());
    }
}

pub(super) fn print(v: &Value) {
    match field(v, "action") {
        "discover" => {
            println!("Rules for {}", field(v, "path"));
            for r in v["rules"].as_array().into_iter().flatten() {
                println!(
                    "  {}  {}  {}",
                    field(r, "id"),
                    field(r, "severity"),
                    field(r, "level_source")
                );
            }
            for h in v["utility"].as_array().into_iter().flatten() {
                println!(
                    "  {} from {}  {}  {}",
                    field(&h["route"], "symbol"),
                    field(&h["route"], "from"),
                    field(h, "path"),
                    field(h, "example")
                );
            }
            if let Some(reason) = v["reason"].as_str() {
                println!("{reason}");
            }
        }
        "preview" => print!("{}", field(v, "config")),
        "test" => {
            for row in v["cases"].as_array().into_iter().flatten() {
                println!(
                    "{} {} {}  [{}] matched: {}",
                    field(row, "status"),
                    field(row, "expect"),
                    field(row, "example"),
                    field(v, "rule"),
                    row["matched"]
                );
                if row["status"] != "pass" {
                    show(row);
                }
            }
        }
        "impact" => {
            show(v);
            println!(
                "{} | Files checked: {} | Affected: {} | Findings for {}: {}",
                field(v, "status"),
                v["checked"],
                v["affected"],
                field(v, "rule"),
                v["findings"].as_array().map_or(0, Vec::len)
            );
        }
        _ => eprintln!("INCOMPLETE  {}", field(v, "reason")),
    }
}
