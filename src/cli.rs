use crate::{NativeRule, Policy, Report};
use std::{env, fs, path::Path, process::ExitCode};

const HELP: &str = "stst init [--dry-run] [--json] --check NAME --input PATH ... -- PROGRAM [ARG ...]\nstst init --proof [--dry-run] [--json]\nstst init --proof --check NAME --source PATH --tests PATH [--input SUPPORT] [--dry-run] [--json] -- PROGRAM [ARG ...]\nstst init [--base checks,architecture,utility,convention,ratchet | all] [--job NAME] [--dry-run] [--json]\nstst explain <file> [--config policy.toml] [--json]\nstst context [<path> | --architecture --utility [name] [--for <file>] [--tests] --convention --checks] [--config policy.toml] [--json]\nstst preserve [check] [--base <commit>] [--staged] [--json]\nstst challenge [check] [--base <commit>] [--staged] [--limit <files>] [--json]\nstst prove [check] [--base <commit>] [--staged] [--json]\nstst replay [name] [--base <commit>] [--staged] [--measure] [--json]\nstst repair [check] [--attempts <n>] [--limit <files>] [--base <commit>] [--timeout-ms <n>] [--json] -- PROGRAM [ARG ...]\nstst rule discover [name] --for <file> [--json]\nstst rule preview <id> --for <file> (--utility <name> | --kind <kind>) [--pattern <regex>] [--property <key>]... [--max <count>] [--from <module>] [--symbol <name>] [--include <glob>] [--reason <text>] [--fix <text>] [--out <new.toml>] [--json]\nstst rule test <draft.toml> --for <file> --reject <file> --accept <file> [--json]\nstst rule impact <draft.toml> [--json]\nstst mutate <check> [--base <commit>] [--limit <n>] [--fail-fast] [--json]\nstst integrity [--staged] [--base <commit>] [--json]\nstst typecheck [--project tsconfig.json] [--compiler tsgo|tsc] [--timeout-ms N] [--staged] [--json]\nstst baseline [--staged | --lower] [--json]\nstst verify [--impact] [--staged | --quick] [--config stst.toml | --base <commit>] [--changed <path>]... [--json]\nstst session <check> [--config stst.toml]\nstst lint <file-or-directory>... [--cache <dir>] [--changed <file>]... [--config <policy.toml>] [--json]
stst setup agents [--all] [--dry-run] [--remove] [--json]
stst setup skills [--all] [--dry-run] [--remove] [--json]
stst check --staged [--config <policy.toml>] [--json]
stst rules [--config <policy.toml>]

Built-in rules: no-explicit-any, no-debugger, no-non-null-assertion.
Use [[rule]] in TOML for custom rules. Exit 0 clean, 1 violations, 2 incomplete.";

fn run(
    args: &[String],
    packs: &[(&str, NativeRule)],
    json: bool,
) -> Result<Option<Report>, String> {
    let mut args = args.iter();
    let command = args.next().ok_or(HELP)?;
    let mut sections = Vec::new();
    let mut caller = None;
    let mut scope = crate::index::UtilityScope::Production;
    let mut paths = Vec::new();
    let mut config = None;
    let mut staged = false;
    let mut base = None;
    let mut cache = None;
    let mut changed = vec![];
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => {}
            "--for" if command == "context" && caller.is_none() => {
                let file = args
                    .next()
                    .ok_or("--for requires a caller file")?
                    .replace('\\', "/");
                let file = file.strip_prefix("./").unwrap_or(&file);
                if file.starts_with('-')
                    || file.contains(':')
                    || file.split('/').any(|s| matches!(s, "" | "." | ".."))
                    || !crate::javascript(Path::new(file))
                    || Path::new(file).is_dir()
                {
                    return Err("--for expects a repository-relative JS/TS file".into());
                }
                caller = Some(file.to_owned());
            }
            "--architecture" | "--utility" | "--convention" | "--checks"
                if command == "context" =>
            {
                sections.push(&arg[2..])
            }
            "--tests"
                if command == "context" && scope == crate::index::UtilityScope::Production =>
            {
                scope = crate::index::UtilityScope::Tests;
            }
            "--cache" if command == "lint" && cache.is_none() => {
                cache = Some(Path::new(args.next().ok_or("missing cache directory")?))
            }
            "--changed" if command == "lint" => {
                changed.push(args.next().ok_or("missing changed file")?.clone())
            }
            "--base" if command == "integrity" && base.is_none() => {
                base = Some(args.next().ok_or("missing base commit")?.as_str())
            }
            "--staged" if !staged => staged = true,
            "--config" if config.is_none() => {
                config = Some(args.next().ok_or("missing config path")?)
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unexpected option {flag}\n{HELP}"));
            }
            _ => paths.push(arg.clone()),
        }
    }
    if let Some(file) = &caller {
        if !sections.contains(&"utility") {
            return Err("--for requires --utility".into());
        }
        if scope == crate::index::UtilityScope::Tests && !crate::index::is_test_path(file) {
            return Err("--tests requires a test caller with --for".into());
        }
    }
    if scope == crate::index::UtilityScope::Tests && !sections.contains(&"utility") {
        return Err("--tests requires --utility".into());
    }
    if command == "integrity" && paths.is_empty() && config.is_none() {
        return crate::integrity::check(base.unwrap_or("HEAD"), staged)
            .map(|(_, report)| Some(report));
    }
    let auto;
    if matches!(command.as_str(), "context" | "explain") && config.is_none() {
        auto = crate::policy_files::default_path()?.map(str::to_owned);
        config = auto.as_ref();
    }
    let list = match command.as_str() {
        "check" if staged && paths.is_empty() => {
            return crate::staged_with_rules(Path::new("."), config.map(String::as_str), packs)
                .map(Some);
        }
        "context"
            if !staged
                && (paths.is_empty() || (paths.len() == 1 && sections.contains(&"utility"))) =>
        {
            false
        }
        "context" | "explain" if !sections.is_empty() => return Err(HELP.into()),
        "context" | "explain" if !staged && paths.len() == 1 => false,
        "rules" if !staged && paths.is_empty() && !json => true,
        "lint" if !staged && !paths.is_empty() => false,
        _ => return Err(HELP.into()),
    };
    let mut policy_text = String::new();
    let mut policy = match config {
        Some(path) => {
            let (loaded, salt, _) = crate::policy_files::load(path, |p| {
                fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
            })?;
            policy_text = salt;
            loaded
        }
        None => Policy::default(),
    };
    for &(name, check) in packs {
        policy.add_rule(name, check)?;
        if list {
            println!("native  {name}");
        }
    }
    if command == "explain" {
        let v = policy.explain(&paths[0], config.map(String::as_str))?;
        if json {
            println!("{v}")
        } else {
            println!("{}  |  level  |  source", paths[0]);
            for row in v["rules"].as_array().unwrap() {
                println!(
                    "{}  {}  {}",
                    row["id"].as_str().unwrap(),
                    row["severity"].as_str().unwrap(),
                    row["level_source"]
                        .as_str()
                        .or_else(|| row["override"]["origin"].as_str())
                        .or_else(|| row["source"].as_str())
                        .unwrap()
                );
            }
        }
        return Ok(None);
    }
    if command == "context" && (paths.is_empty() || !sections.is_empty()) {
        crate::overview::show(
            &policy,
            &policy_text,
            config.map(String::as_str),
            &sections,
            crate::overview::Search {
                query: paths.first().map_or("", String::as_str),
                scope,
                caller: caller.as_deref(),
            },
            json,
        )?;
        return Ok(None);
    }
    if command == "context" {
        let v = if Path::new(&paths[0]).is_dir() {
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let files = crate::source_paths(&paths)?;
            let mut grouped = std::collections::BTreeMap::<Vec<String>, serde_json::Value>::new();
            for file in files {
                let path = Path::new(&file)
                    .strip_prefix(&cwd)
                    .unwrap_or(Path::new(&file));
                let context = policy.describe(
                    path.to_str().ok_or("expected UTF-8 path")?,
                    config.map(String::as_str),
                )?;
                let mut ids: Vec<_> = context["rules"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.to_string())
                    .collect();
                ids.push(context["references"].to_string());
                grouped.entry(ids).or_insert(context);
            }
            serde_json::json!({"scope":paths[0],"representative_files":grouped.into_values().collect::<Vec<_>>()})
        } else {
            policy.describe(&paths[0], config.map(String::as_str))?
        };
        if json {
            println!("{v}")
        } else {
            crate::overview::show_paths(&policy, &v)
        };
        return Ok(None);
    }
    if list {
        for row in policy.listing(config.map(String::as_str)) {
            println!("{row}")
        }
        return Ok(None);
    }
    if cache.is_some() || !changed.is_empty() {
        if !packs.is_empty() {
            return Err("indexed lint requires declarative rules".into());
        }
        return crate::index::check(&paths, &policy, &policy_text, cache, &changed).map(Some);
    }
    crate::check_paths(&paths, &policy).map(Some)
}

pub fn run_cli(packs: &[(&str, NativeRule)]) -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [s] if s=="--help" || s=="-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if matches!(
        args.first().map(String::as_str),
        Some(
            "setup"
                | "init"
                | "typecheck"
                | "baseline"
                | "verify"
                | "session"
                | "mutate"
                | "rule"
                | "preserve"
                | "challenge"
                | "prove"
                | "replay"
                | "repair"
        )
    ) {
        return crate::verify::cli(&args);
    }
    let json = args.iter().any(|arg| arg == "--json");
    let report = match run(&args, packs, json) {
        Ok(Some(report)) => report,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) => Report {
            checked: 0,
            languages: Default::default(),
            findings: vec![],
            errors: vec![error],
        },
    };
    let (status, code) = if !report.errors.is_empty() {
        ("incomplete", 2)
    } else if report.findings.iter().any(|f| f.severity.is_none()) {
        ("fail", 1)
    } else if report.checked == 0 {
        (
            if args[0] == "integrity" {
                "no_changes"
            } else {
                "no_sources"
            },
            0,
        )
    } else {
        ("pass", 0)
    };
    if json {
        println!(
            "{}",
            serde_json::json!({
                "version": 1,
                "status": status,
                "checked": report.checked,
                "findings": report.findings,
                "errors": report.errors
            })
        );
    } else {
        for f in &report.findings {
            println!(
                "{}:{}:{} [{}] {} {} {}",
                f.path,
                f.line,
                f.column,
                f.rule,
                f.severity.as_deref().unwrap_or("error"),
                f.reason,
                f.fix
            );
        }
        for error in &report.errors {
            eprintln!("{error}");
        }
        println!(
            "{status} | {} files checked | {} findings",
            report.checked,
            report.findings.len()
        );
    }
    ExitCode::from(code)
}
