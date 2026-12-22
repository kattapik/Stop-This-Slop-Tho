use super::{Finding, Policy};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;

pub struct Context<'a> {
    pub path: &'a str,
    pub source: &'a str,
    pub semantic: Semantic<'a>,
}

pub struct Diagnostic {
    pub(crate) rule: String,
    offset: usize,
    reason: String,
    fix: String,
    repair: Option<crate::Repair>,
}

impl Diagnostic {
    pub(crate) fn suggest_example(&mut self, path: &str) {
        self.fix.push_str(&format!(" See {path}."));
    }
    pub(crate) fn with_repair(
        mut self,
        action: &'static str,
        target: &str,
        expected: &str,
        observed: Option<&str>,
    ) -> Self {
        self.repair = Some(crate::Repair {
            action: action.into(),
            target: target.to_owned(),
            expected: expected.to_owned(),
            observed: observed.map(str::to_owned),
        });
        self
    }
    pub fn new(rule: &str, offset: u32, reason: &str, fix: &str) -> Self {
        Self {
            rule: rule.into(),
            offset: offset as usize,
            reason: reason.into(),
            fix: fix.into(),
            repair: None,
        }
    }
}

pub fn lint(path: &str, source: &str, policy: &Policy) -> Result<Vec<Finding>, String> {
    if !crate::javascript(std::path::Path::new(path)) {
        let facts = crate::languages::parse(path, source)?;
        return policy.evaluate_facts(path, &facts);
    }
    analyze(path, source, |ctx| evaluate(ctx, path, policy))
}
pub(crate) fn evaluate(ctx: &Context, path: &str, policy: &Policy) -> Result<Vec<Finding>, String> {
    let mut matches = Vec::new();
    policy.evaluate(ctx, &mut matches)?;
    let mut findings = render(path, ctx.source, matches)?;
    policy.apply_levels(&mut findings);
    Ok(findings)
}

pub(crate) fn analyze<T>(
    path: &str,
    source: &str,
    run: impl FnOnce(&Context) -> Result<T, String>,
) -> Result<T, String> {
    let source_type = SourceType::from_path(path).map_err(|error| format!("{path}: {error}"))?;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if let Some(error) = parsed.diagnostics.errors().next() {
        return Err(format!("{path}: parse error: {error}"));
    }
    let checked = SemanticBuilder::new_compiler()
        .with_build_nodes(true)
        .build(&parsed.program);
    if let Some(error) = checked.diagnostics.errors().next() {
        return Err(format!("{path}: syntax error: {error}"));
    }
    let normalized = path.replace(std::path::MAIN_SEPARATOR, "/");
    let ctx = Context {
        path: normalized.trim_start_matches("./"),
        source,
        semantic: checked.semantic,
    };
    run(&ctx)
}

#[derive(Default)]
pub(crate) struct Position {
    offset: usize,
    line: usize,
    column: usize,
    previous_was_cr: bool,
}
impl Position {
    pub(crate) fn advance(&mut self, source: &str, end: usize) -> (usize, usize) {
        if end < self.offset {
            *self = Self::default();
        }
        for character in source[self.offset..end].chars() {
            match character {
                '\n' if self.previous_was_cr => {}
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                    self.line += 1;
                    self.column = 0;
                }
                _ => self.column += character.len_utf16(),
            }
            self.previous_was_cr = character == '\r';
        }
        self.offset = end;

        (self.line + 1, self.column + 1)
    }
}

pub(crate) fn render(
    path: &str,
    source: &str,
    mut matches: Vec<Diagnostic>,
) -> Result<Vec<Finding>, String> {
    for item in &matches {
        if !source.is_char_boundary(item.offset)
            || item.rule.trim().is_empty()
            || item.reason.trim().is_empty()
            || item.fix.trim().is_empty()
        {
            return Err(format!(
                "{path}: invalid diagnostic from rule {:?}",
                item.rule
            ));
        }
    }
    matches.sort_by(|a, b| (a.offset, &a.rule).cmp(&(b.offset, &b.rule)));
    let mut position = Position::default();
    let findings = matches
        .into_iter()
        .map(|m| {
            let (line, column) = position.advance(source, m.offset);
            Finding {
                severity: None,
                rule: m.rule,
                path: path.to_owned(),
                line,
                column,
                reason: m.reason,
                fix: m.fix,
                repair: m.repair,
            }
        })
        .collect();
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_control_flow_and_duplicate_bindings_are_incomplete() {
        for source in ["break;", "const duplicate=1; const duplicate=2;"] {
            assert!(
                lint("invalid.js", source, &Policy::default()).is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn explicit_any_is_a_type_keyword() {
        let policy = Policy::default();
        let rejected = lint("example.ts", "type Value = Promise<any>;", &policy).unwrap();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].rule, "no-explicit-any");

        let accepted = "type Value = Promise<unknown>; const any = 'any'; // type X = any;";
        assert!(lint("example.ts", accepted, &policy).unwrap().is_empty());
    }

    #[test]
    fn debugger_is_a_statement() {
        let policy = Policy::default();
        let rejected = lint("example.js", "if (active) { debugger; }", &policy).unwrap();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].rule, "no-debugger");

        let accepted = "const controls = { debugger: 'debugger' }; // debugger;";
        assert!(lint("example.js", accepted, &policy).unwrap().is_empty());
    }

    #[test]
    fn non_null_assertion_reports_the_postfix_operator() {
        let policy = Policy::default();
        let rejected = lint("example.ts", "const x = value!;", &policy).unwrap();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].rule, "no-non-null-assertion");
        assert_eq!((rejected[0].line, rejected[0].column), (1, 16));

        let accepted = "const x = !value; const y = value?.field; class C { value!: number; }";
        assert!(lint("example.ts", accepted, &policy).unwrap().is_empty());
    }

    #[test]
    fn forbidden_literal_matches_the_whole_decoded_value() {
        let mut policy = Policy::default();
        policy.forbidden_literals.insert("disallowed".to_owned());
        let rejected = r"const x = 'disallowed'; const y = 'dis\u0061llowed';";
        let findings = lint("example.ts", rejected, &policy).unwrap();
        assert_eq!(findings.len(), 2);
        assert!(findings.iter().all(|m| m.rule == "forbidden-literal"));

        let accepted = "const disallowed = 'not disallowed'; // 'disallowed'";
        assert!(lint("example.ts", accepted, &policy).unwrap().is_empty());
    }

    #[test]
    fn source_locations_are_in_order_with_utf16_columns() {
        let source = "/* 😀 */ debugger;\r\nvalue!;\rconst x = (value as any)!;\u{2028}debugger;\u{2029}debugger;";
        let findings = lint("example.ts", source, &Policy::default()).unwrap();
        let locations: Vec<_> = findings.iter().map(|m| (m.line, m.column)).collect();
        assert_eq!(
            locations,
            [(1, 10), (2, 6), (3, 21), (3, 25), (4, 1), (5, 1)]
        );
    }

    #[test]
    fn parser_errors_include_the_path() {
        let error = lint("broken.ts", "const = ;", &Policy::default()).unwrap_err();
        assert!(error.starts_with("broken.ts: parse error:"));
    }
}
