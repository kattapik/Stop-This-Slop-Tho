use super::*;
use crate::{
    Finding,
    languages::{self, Fact, Kind as Syntax},
};

impl Rule {
    pub(super) fn matches_text(&self, kind: Kind, text: &str) -> bool {
        self.definition.kind == kind && self.pattern.is_match(text)
    }
}

impl Policy {
    pub(crate) fn evaluate_facts(
        &self,
        path: &str,
        facts: &[Fact],
    ) -> Result<Vec<Finding>, String> {
        let normalized = path.replace('\\', "/");
        let file = normalized.trim_start_matches("./");
        let unsupported = |id: &str| {
            format!(
                "{path}: {id} requires JS/TS analysis. Scope the rule to supported files or configure an external check."
            )
        };
        if let Some((ids, _)) = self.native.first() {
            return Err(unsupported(&ids[0]));
        }
        if self.suggest_duplicates() {
            return Err(unsupported("reuse/duplicate-logic"));
        }
        if self.cycles() {
            return Err(unsupported("architecture/no-cycles"));
        }
        let active: Vec<_> = self
            .scoped(file)
            .filter(|r| self.effective(&r.definition.id, file).0 != Level::Off)
            .collect();
        for r in &active {
            if !matches!(
                r.definition.kind,
                Kind::Comment
                    | Kind::Call
                    | Kind::Import
                    | Kind::Literal
                    | Kind::Boundary
                    | Kind::ForbidImport
                    | Kind::PublicEntrypoint
                    | Kind::IsolateFeatures
            ) {
                return Err(unsupported(&r.definition.id));
            }
        }
        if active.is_empty() && self.forbidden_literals.is_empty() {
            return Ok(Vec::new());
        }
        let mut findings = Vec::new();
        for fact in facts {
            let kind = match fact.kind {
                Syntax::Comment => Kind::Comment,
                Syntax::Call => Kind::Call,
                Syntax::Import => Kind::Import,
                Syntax::Literal => Kind::Literal,
                Syntax::Function => continue,
            };
            let mut emit = |id: &str, reason: &str, fix: &str| {
                let mut fix = fix.to_owned();
                if let Some(reference) = self.references_for(file).next() {
                    fix.push_str(&format!(" See {}.", reference.example));
                }
                findings.push(Finding {
                    path: path.to_owned(),
                    rule: id.into(),
                    line: fact.line,
                    column: fact.column,
                    severity: None,
                    reason: reason.into(),
                    fix,
                    repair: None,
                });
            };
            if kind == Kind::Literal && self.forbidden_literals.contains(&fact.text) {
                emit(
                    "forbidden-literal",
                    "The policy forbids this string literal.",
                    "Replace it with an allowed value.",
                );
            }
            let target = (kind == Kind::Import && !active.is_empty())
                .then(|| languages::module(file, &fact.text, self));
            for r in &active {
                let d = &r.definition;
                if r.matches_text(kind, &fact.text)
                    || target
                        .as_ref()
                        .is_some_and(|target| patterns::blocks_target(r, file, &fact.text, target))
                {
                    emit(&d.id, &d.reason, &self.scoped_fix(d, file));
                }
            }
        }
        self.apply_levels(&mut findings);
        Ok(findings)
    }
}
