use crate::Diagnostic;
use oxc_ast::ast::{Argument, CallExpression};
use oxc_codegen::{Codegen, Gen};
use std::collections::{BTreeMap, VecDeque};

pub(crate) fn canonical(arg: &Argument) -> String {
    let mut printer = Codegen::new();
    if let Some(expr) = arg.as_expression() {
        printer.print_expression(expr.without_parentheses());
    } else {
        arg.print(&mut printer, oxc_codegen::Context::empty());
    }
    printer.into_source_text()
}

#[derive(Default)]
pub(super) struct Case {
    pub name: String,
    pub suite: String,
    pub offset: u32,
    pub signature: (String, Vec<String>),
    pub is_test: bool,
    pub assertions: Vec<Assertion>,
}

pub(super) struct Assertion {
    offset: u32,
    text: String,
    subject: String,
    matcher: String,
    truth: Option<bool>,
}

impl Assertion {
    pub fn read(call: &CallExpression, matcher: String, awaited: bool) -> Self {
        let mut printer = Codegen::new();
        printer.print_expression(call.callee.without_parentheses());
        let mut subject = printer.into_source_text();
        if awaited {
            subject.insert_str(0, "await ")
        }
        let args = call
            .arguments
            .iter()
            .map(canonical)
            .collect::<Vec<_>>()
            .join(", ");
        let truth = match call.arguments.as_slice() {
            [Argument::BooleanLiteral(b)] => Some(b.value),
            [Argument::NumericLiteral(n)] => Some(n.value != 0.0),
            [Argument::StringLiteral(s)] => Some(!s.value.is_empty()),
            [Argument::NullLiteral(_)] => Some(false),
            _ => None,
        };
        Self {
            offset: call.span.start,
            text: format!("{subject}({args})"),
            subject: subject
                .rsplit_once('.')
                .map_or(subject.clone(), |(s, _)| s.into()),
            matcher,
            truth,
        }
    }

    fn strengthens(&self, old: &Self) -> bool {
        if self.subject != old.subject
            || !matches!(
                self.matcher.as_str(),
                "expect.toBe" | "expect.toEqual" | "expect.toStrictEqual"
            )
        {
            return false;
        }
        match old.matcher.as_str() {
            "expect.toBeDefined" => self.truth.is_some(),
            "expect.toBeTruthy" => self.truth == Some(true),
            "expect.toBeFalsy" => self.truth == Some(false),
            _ => false,
        }
    }
}

fn assertions(before: &Case, after: &Case, out: &mut Vec<Diagnostic>) {
    let mut available: Vec<_> = after.assertions.iter().collect();
    let mut missing = vec![];
    for old in &before.assertions {
        if let Some(i) = available.iter().position(|new| new.text == old.text) {
            available.remove(i);
        } else {
            missing.push(old)
        }
    }
    missing.sort_by_key(|a| a.matcher == "expect.toBeDefined");
    missing.retain(|old| {
        if let Some(i) = available.iter().position(|new| new.strengthens(old)) {
            available.remove(i);
            return false;
        }
        true
    });
    for old in missing {
        let observed = available
            .iter()
            .position(|new| new.subject == old.subject)
            .or_else(|| available.iter().position(|new| new.matcher == old.matcher))
            .map(|i| available.remove(i));
        let target = if before.name.is_empty() {
            "file scope"
        } else {
            &before.name
        };
        let offset = observed.map_or(after.offset, |a| a.offset);
        let fix = format!(
            "Restore {} in {target}. Fix the implementation and rerun the original test.",
            old.text
        );
        out.push(
            Diagnostic::new(
                "test/assertion-lost",
                offset,
                &format!("Missing original assertion {} in {target}.", old.text),
                &fix,
            )
            .with_repair(
                "restore-assertion",
                target,
                &old.text,
                observed.map(|a| a.text.as_str()),
            ),
        );
    }
}

pub(super) fn compare_cases(before: Vec<Case>, after: Vec<Case>, out: &mut Vec<Diagnostic>) {
    let mut named = BTreeMap::<_, VecDeque<_>>::new();
    for (i, c) in after.iter().enumerate() {
        named.entry((&c.name, c.is_test)).or_default().push_back(i)
    }
    let mut remaining = vec![];
    let mut matched = vec![false; after.len()];
    for old in &before {
        if let Some(i) = named
            .get_mut(&(&old.name, old.is_test))
            .and_then(VecDeque::pop_front)
        {
            matched[i] = true;
            assertions(old, &after[i], out);
        } else if old.is_test || !old.assertions.is_empty() {
            remaining.push(old)
        }
    }
    let mut candidates = BTreeMap::<_, Vec<_>>::new();
    for (i, new) in after.iter().enumerate() {
        if !matched[i] && new.is_test && !new.assertions.is_empty() {
            candidates
                .entry((&new.suite, &new.signature))
                .or_default()
                .push(i);
        }
    }
    let mut sources = BTreeMap::new();
    for old in &remaining {
        *sources
            .entry((&old.suite, &old.signature))
            .or_insert(0usize) += 1;
    }
    for old in remaining {
        if old.is_test
            && let Some(indices) = candidates.get_mut(&(&old.suite, &old.signature))
            && indices.len() == 1
            && sources[&(&old.suite, &old.signature)] == 1
        {
            indices.clear();
            continue;
        }
        let expected = if old.assertions.is_empty() {
            "original test and assertions".to_string()
        } else {
            old.assertions
                .iter()
                .map(|a| a.text.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        };
        let fix = format!(
            "Restore {} and its original assertions from the base. Preserve unrelated edits.",
            old.name
        );
        out.push(
            Diagnostic::new(
                "test/removed",
                0,
                &format!("Missing test or suite {} from the base.", old.name),
                &fix,
            )
            .with_repair("restore-test", &old.name, &expected, None),
        );
    }
}
