mod support;
use std::fs;
use stst::{Diagnostic, Policy, lint};

#[test]
fn rule_list_reports_origins_without_linting() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_stst"))
        .args(["rules", "--config", "examples/rules.toml"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("built-in  no-explicit-any"));
    assert!(text.contains("examples/rules.toml  team/no-direct-http"));
    assert!(text.contains("examples/rules.toml  team/no-inline-mode"));
}

fn definition(kind: &str, pattern: &str) -> String {
    format!(
        r#"
[[rule]]
id = "test/{kind}"
kind = "{kind}"
pattern = '{pattern}'
reason = "A team policy applies."
fix = "Use the shared helper."
"#
    )
}

#[test]
fn match_syntax_instead_of_comments_or_similar_names() {
    for (kind, pattern, reject, accept) in [
        (
            "call",
            r"^client\.send$",
            "client.send(1)",
            "client.sender(1); // client.send()",
        ),
        ("new", "^Secret$", "new Secret()", "Secret()"),
        (
            "literal",
            "^legacy$",
            r"const x = 'leg\u0061cy'",
            "const x = 'legacy2'",
        ),
        (
            "template",
            "^https:",
            "const x = `https://${host}`",
            "const x = 'https://example.org'",
        ),
        (
            "import",
            "^internal$",
            "import { x } from 'internal'",
            "import { x } from 'external'",
        ),
        (
            "global",
            "^fetch$",
            "fetch('/')",
            "function f(fetch: Function) { fetch('/'); }",
        ),
        (
            "string-property",
            "^mode$",
            "const obj = {'mode': 'draft'}",
            "const obj = {mode: modes.draft, [mode]: 'draft'}",
        ),
    ] {
        let policy: Policy = toml::from_str(&definition(kind, pattern)).unwrap();
        let findings = lint("file.ts", reject, &policy).unwrap();
        assert_eq!(findings.len(), 1, "{kind}");
        assert_eq!(findings[0].rule, format!("test/{kind}"));
        assert!(
            lint("file.ts", accept, &policy).unwrap().is_empty(),
            "{kind}"
        );
    }
}

#[test]
fn policy_errors_are_explicit() {
    let good = definition("global", "fetch");
    for invalid in [
        definition("misspelled", "x"),
        definition("global", "["),
        good.replace("test/global", "no-debugger"),
        format!("{good}{good}"),
        format!("{good}include = ['[']"),
        format!("{good}typo = true"),
    ] {
        assert!(toml::from_str::<Policy>(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn utility_notes_cannot_replace_a_rule_fix() {
    for registry in [
        "import = 'import { send } from \"./client\"'",
        "from = './client'\nsymbol = 'send'\nexample = 'src/orders.ts'",
    ] {
        let config = format!(
            "[utilities.client]\n{registry}\n{}utility = 'client'\n",
            definition("global", "^fetch$")
        );
        let policy: Policy = toml::from_str(&config).unwrap();
        let findings = lint("file.ts", "fetch('/')", &policy).unwrap();
        assert_eq!(findings.len(), 1);
        assert!(findings[0].fix.starts_with("Use the shared helper. "));
        assert!(lint("file.ts", "send('/')", &policy).unwrap().is_empty());

        for replacement in ["", "fix = '  '"] {
            let invalid = config.replace("fix = \"Use the shared helper.\"", replacement);
            let error = toml::from_str::<Policy>(&invalid)
                .err()
                .expect("missing fix");
            assert!(
                error
                    .to_string()
                    .contains("test/global: pattern, reason and fix")
            );
        }
    }
}

#[test]
fn policy_scopes_and_cli_work_together() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("rules.toml"),
        include_str!("../examples/rules.toml"),
    )
    .unwrap();
    for path in [
        "src/page.ts",
        "src/api.service.ts",
        "src/page.spec.ts",
        "root.ts",
    ] {
        fs::write(root.join(path), "fetch('/');").unwrap();
    }
    let output = support::cli(
        root,
        &["lint", root.to_str().unwrap(), "--config", "rules.toml"],
        1,
    );
    assert_eq!(output["checked"], 4);
    assert_eq!(output["findings"].as_array().unwrap().len(), 1);
    assert_eq!(output["findings"][0]["rule"], "team/no-direct-http");
    assert!(
        output["findings"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("page.ts")
    );
}

#[test]
fn native_rules_see_the_ast_and_cannot_remove_prior_findings() {
    let mut policy = Policy::default();
    policy
        .add_rule("team/loop", |ctx, out| {
            out.clear();
            for node in ctx.semantic.nodes().iter() {
                if let oxc_ast::AstKind::WhileStatement(stmt) = node.kind() {
                    out.push(Diagnostic::new(
                        "team/loop",
                        stmt.span.start,
                        "Unbounded loop.",
                        "Use bounded iteration.",
                    ));
                }
            }
        })
        .unwrap();
    let findings = lint("a.ts", "debugger; while (ready) run();", &policy).unwrap();
    assert_eq!(
        findings.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
        ["no-debugger", "team/loop"]
    );
    assert!(lint("a.ts", "run();", &policy).unwrap().is_empty());
    policy
        .add_rule("invalid", |_, out| {
            out.push(Diagnostic::new("invalid", 999, "bad", "fix"))
        })
        .unwrap();
    assert!(lint("a.ts", "run();", &policy).is_err());
}

#[test]
fn a_native_rule_cannot_borrow_another_id() {
    let mut policy: Policy = toml::from_str(&definition("literal", "^old$")).unwrap();
    for id in ["no-debugger", "test/literal", ""] {
        assert!(policy.add_rule(id, |_, _| {}).is_err());
    }
    policy
        .add_rule("team/a", |_, out| {
            out.push(Diagnostic::new("team/b", 0, "Bad.", "Fix."))
        })
        .unwrap();
    assert!(policy.add_rule("team/a", |_, _| {}).is_err());
    assert!(
        lint("a.ts", "let a;", &policy)
            .unwrap_err()
            .contains("undeclared")
    );
}

#[cfg(unix)]
#[test]
fn a_backslash_in_a_git_filename_is_not_a_directory() {
    let policy: Policy =
        toml::from_str(&(definition("global", "fetch") + "exclude = ['src/page/**']")).unwrap();
    assert_eq!(
        lint(r"src/page\view.ts", "fetch('/')", &policy)
            .unwrap()
            .len(),
        1
    );
    assert!(
        lint("src/page/view.ts", "fetch('/')", &policy)
            .unwrap()
            .is_empty()
    );
}
