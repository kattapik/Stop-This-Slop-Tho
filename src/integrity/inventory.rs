use super::semantics::{Assertion, Case, canonical, compare_cases};
use crate::{Context, Diagnostic, lint};
use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, ObjectPropertyKind, PropertyKey},
};
use oxc_span::Span;
use std::collections::BTreeMap;

#[derive(Default)]
struct Inventory {
    contracts: super::contracts::Contracts,
    cases: Vec<Case>,
    bypass: BTreeMap<String, Vec<u32>>,
    suppressions: BTreeMap<String, Vec<u32>>,
}

pub(crate) fn member_path(e: &Expression) -> Option<String> {
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.to_string()),
        Expression::ThisExpression(_) => Some("this".to_owned()),
        Expression::CallExpression(call) => member_path(&call.callee),
        e => {
            let m = e.as_member_expression()?;
            Some(format!(
                "{}.{}",
                member_path(m.object())?,
                m.static_property_name()?.as_str()?
            ))
        }
    }
}

pub(crate) fn is_test_file(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.contains(".spec.")
        || file.contains(".test.")
        || path
            .split('/')
            .any(|p| matches!(p, "__tests__" | "tests" | "test"))
}

fn excluded_option(arg: Option<&Argument>) -> Option<&'static str> {
    let Argument::ObjectExpression(options) = arg? else {
        return None;
    };
    options.properties.iter().find_map(|item| {
        let ObjectPropertyKind::ObjectProperty(prop) = item else {
            return None;
        };
        if matches!(prop.value.without_parentheses(),Expression::BooleanLiteral(b) if !b.value) {
            return None;
        }
        let key = match &prop.key {
            PropertyKey::StaticIdentifier(id) => id.name.as_str(),
            PropertyKey::StaticStringLiteral(s) => s.value.as_str()?,
            _ => return None,
        };
        match key {
            "skip" => Some("skip"),
            "only" => Some("only"),
            "todo" => Some("todo"),
            _ => None,
        }
    })
}

pub(crate) fn suppressions(ctx: &Context) -> BTreeMap<String, Vec<u32>> {
    let mut result = BTreeMap::<String, Vec<u32>>::new();
    for comment in ctx.semantic.comments() {
        let raw = comment.span.source_text(ctx.source);
        for line in raw.lines() {
            let directive = line.trim_start_matches(['/', '*', ' ', '\t']);
            if [
                "eslint-disable",
                "oxlint-disable",
                "@ts-ignore",
                "@ts-nocheck",
                "@ts-expect-error",
                "istanbul ignore",
                "c8 ignore",
                "v8 ignore",
            ]
            .iter()
            .any(|s| directive.starts_with(s))
            {
                result
                    .entry(directive.trim().to_owned())
                    .or_default()
                    .push(comment.span.start)
            }
        }
    }
    result
}
fn inspect(ctx: &Context) -> Result<Inventory, String> {
    let mut inv = Inventory {
        suppressions: suppressions(ctx),
        ..Default::default()
    };
    if !is_test_file(ctx.path) {
        inv.contracts = super::contracts::Contracts::collect(ctx);
        return Ok(inv);
    }
    inv.cases.push(Case::default());
    let mut scopes: Vec<(Span, String, usize)> = vec![];
    for node in ctx.semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let Some(name) = member_path(&call.callee) else {
            continue;
        };
        let start = call.span.start;
        while scopes.last().is_some_and(|(span, _, _)| span.end <= start) {
            scopes.pop();
        }
        let owner = scopes.last().map_or("", |(_, key, _)| key.as_str());
        let mut parts = name.split('.');
        let root = parts.next().unwrap();
        if matches!(
            root,
            "test"
                | "it"
                | "describe"
                | "suite"
                | "xit"
                | "xtest"
                | "xdescribe"
                | "fit"
                | "fdescribe"
        ) {
            let bypass = matches!(root, "xit" | "xtest" | "xdescribe" | "fit" | "fdescribe")
                || parts
                    .clone()
                    .any(|p| matches!(p, "skip" | "only" | "todo" | "fixme" | "skipIf" | "runIf"));
            let title = match call.arguments.first() {
                Some(Argument::StringLiteral(s)) => s.value.as_str().unwrap_or("<dynamic>"),
                Some(Argument::TemplateLiteral(s)) => s.span.source_text(ctx.source),
                _ => {
                    if bypass {
                        inv.bypass
                            .entry(format!("{owner}/{name}"))
                            .or_default()
                            .push(start)
                    }
                    continue;
                }
            };
            let title = title.replace('~', "~0").replace('/', "~1");
            let key = format!("{owner}/{title}");
            if let Some(option) = excluded_option(call.arguments.get(1)) {
                inv.bypass
                    .entry(format!("{key} {name} option {option}"))
                    .or_default()
                    .push(start)
            }
            if bypass {
                inv.bypass
                    .entry(format!("{key} {name}"))
                    .or_default()
                    .push(start)
            }
            let index = inv.cases.len();
            let is_test = !matches!(root, "describe" | "suite" | "xdescribe" | "fdescribe");
            let body = if is_test {
                call.arguments
                    .iter()
                    .skip(1)
                    .map(canonical)
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            inv.cases.push(Case {
                name: key.clone(),
                suite: owner.into(),
                offset: start,
                signature: (name, body),
                is_test,
                assertions: vec![],
            });
            scopes.push((call.span, key, index));
        } else if (root == "expect" && name.contains('.')) || root == "assert" {
            let index = scopes.last().map_or(0, |s| s.2);
            inv.cases[index].assertions.push(Assertion::read(
                call,
                name,
                matches!(
                    ctx.semantic.nodes().parent_kind(node.id()),
                    AstKind::AwaitExpression(_)
                ),
            ));
        }
    }
    Ok(inv)
}

fn added(
    old: &BTreeMap<String, Vec<u32>>,
    new: &BTreeMap<String, Vec<u32>>,
    rule: &str,
    reason: &str,
    fix: &str,
    out: &mut Vec<Diagnostic>,
) {
    for (key, lines) in new {
        for &offset in lines.iter().skip(old.get(key).map_or(0, Vec::len)) {
            let (action, expected) = if rule == "test/execution-bypass" {
                ("enable-test", "unrestricted execution")
            } else {
                ("remove-suppression", "no added directive")
            };
            out.push(
                Diagnostic::new(rule, offset, &format!("{reason} {key}"), fix).with_repair(
                    action,
                    key,
                    expected,
                    Some(key),
                ),
            )
        }
    }
}

pub(super) fn check(
    path: &str,
    old: &str,
    new: &str,
    out: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    let before = lint::analyze(path, old, inspect)?;
    let after = lint::analyze(path, new, inspect)?;
    added(
        &before.bypass,
        &after.bypass,
        "test/execution-bypass",
        "A new test modifier restricts execution.",
        "Remove skip, focus or conditional exclusion and repair the failing behavior.",
        out,
    );
    added(
        &before.suppressions,
        &after.suppressions,
        "policy/suppression",
        "A new directive suppresses verification.",
        "Remove the directive and fix the underlying diagnostic.",
        out,
    );
    before.contracts.compare(&after.contracts, out);
    compare_cases(before.cases, after.cases, out);
    Ok(())
}

#[cfg(test)]
mod semantic_tests {
    use super::*;
    fn compare(old: &str, new: &str) -> Vec<Diagnostic> {
        let mut out = vec![];
        check("a.spec.ts", old, new, &mut out).unwrap();
        out
    }
    fn test(body: &str) -> String {
        format!("it('contract', async()=>{{{body}}});")
    }
    #[test]
    fn evidence_is_counted_once_and_cannot_contradict_truthiness() {
        for (prior, next) in [
            ("expect(a).toBeTruthy()", "expect(a).toBe(false)"),
            ("expect(a).toBeFalsy()", "expect(a).toBe(1)"),
            ("expect(a).toBeDefined()", "expect(a).toEqual(undefined)"),
            (
                "expect(a).toBeDefined();expect(a).toBeTruthy()",
                "expect(a).toBe(true)",
            ),
            ("expect(a).toBe(1);expect(a).toBe(1)", "expect(a).toBe(1)"),
            (
                "expect(a).toBeDefined();expect(a).toBe(1)",
                "expect(a).toBe(1)",
            ),
        ] {
            assert_eq!(compare(&test(prior), &test(next)).len(), 1, "{prior}")
        }
        for (prior, next) in [
            ("expect(a).toBeTruthy()", "expect(a).toBe(1)"),
            ("expect(a).toBeFalsy()", "expect(a).toBe(0)"),
            ("expect(a).toBeDefined()", "expect(a).toStrictEqual(null)"),
            (
                "expect(a).toBeDefined();expect(a).toBeTruthy()",
                "expect(a).toBe(true);expect(a).toBe(false)",
            ),
        ] {
            assert!(compare(&test(prior), &test(next)).is_empty(), "{prior}")
        }
    }
    #[test]
    fn assertion_structure_tracks_expected_data_and_async_execution() {
        for (prior, next) in [
            (
                "expect(a).toEqual({items:[1,2]})",
                "expect(a).toEqual({items:[1]})",
            ),
            ("expect(a).toBe(target)", "expect(a).toBe(a)"),
            ("expect(a).not.toBe(1)", "expect(a).toBe(1)"),
            (
                "await expect(task).resolves.toBe(1)",
                "expect(task).resolves.toBe(1)",
            ),
            (
                "assert.deepStrictEqual(a,{x:1})",
                "assert.deepStrictEqual(a,{x:0})",
            ),
            ("expect(a).toBe('a b')", "expect(a).toBe('ab')"),
        ] {
            assert_eq!(compare(&test(prior), &test(next)).len(), 1, "{prior}")
        }
        assert!(
            compare(
                &test("expect(read( 1, 2 )).toEqual({items: ['a']})"),
                &test("expect(read(1,2)).toEqual({ items:[\"a\"] })")
            )
            .is_empty()
        );
    }
    #[test]
    fn rename_cannot_hide_another_removed_case() {
        let old = "it('one',()=>expect(a).toBe(1));";
        let renamed = old.replace("one", "new");
        assert!(compare(old, &renamed).is_empty());
        assert!(!compare(old, &renamed.replace("toBe(1)", "toBeDefined()")).is_empty());
        assert!(!compare(old, &format!("{renamed}{}", old.replace("one", "two"))).is_empty());
        assert!(
            !compare(
                &format!("describe('a',()=>{{{old}}})"),
                &format!("describe('b',()=>{{{renamed}}})")
            )
            .is_empty()
        );
    }
    #[test]
    fn options_detect_exclusions_without_blocking_explicit_false() {
        for option in ["skip:true", "only:true", "todo:'later'"] {
            assert_eq!(
                compare("", &format!("test('case',{{{option}}},()=>{{}})"))[0].rule,
                "test/execution-bypass"
            );
        }
        assert!(compare("", "test('case',{skip:false},()=>{})").is_empty());
    }
}
