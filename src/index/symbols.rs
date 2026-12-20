use super::*;
use crate::Context;
use patterns::{Binding, Trace};
mod graph;
pub(super) use graph::resolve_traces;
use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, BinaryExpression, BindingPattern, Declaration,
        ExportDefaultDeclarationKind, Expression, FormalParameters, Function, ModuleExportName,
        ObjectPropertyKind,
    },
};
use serde_json::{Value, json};

#[derive(Default, Serialize, Deserialize, Clone)]
pub(super) struct Facts {
    exports: Vec<Export>,
    imports: BTreeSet<Binding>,
    named: BTreeMap<String, Binding>,
    stars: Vec<String>,
    traces: Vec<Trace>,
    expressions: Vec<(String, usize, usize)>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Export {
    name: String,
    signature: String,
    pure: bool,
    forwards: Option<Binding>,
    fingerprints: Vec<String>,
}

fn shape(expr: &Expression, names: &mut Vec<String>, depth: u8) -> Option<String> {
    if depth == 0 {
        return None;
    }
    match expr.without_parentheses() {
        Expression::Identifier(i) => {
            let slot = names
                .iter()
                .position(|n| n == i.name.as_str())
                .unwrap_or_else(|| {
                    names.push(i.name.to_string());
                    names.len() - 1
                });
            Some(format!("v{slot}"))
        }
        Expression::NumericLiteral(n) => Some(format!("n{}", n.value)),
        Expression::BinaryExpression(b)
            if matches!(b.operator.as_str(), "+" | "-" | "*" | "/" | "%") =>
        {
            Some(format!(
                "({}{}{})",
                shape(&b.left, names, depth - 1)?,
                b.operator.as_str(),
                shape(&b.right, names, depth - 1)?
            ))
        }
        _ => None,
    }
}
fn fingerprint(expr: &Expression) -> Option<String> {
    let Expression::BinaryExpression(b) = expr.without_parentheses() else {
        return None;
    };
    binary_key(b)
}
fn binary_key(b: &BinaryExpression) -> Option<String> {
    let mut vars = vec![];
    let l = shape(&b.left, &mut vars, 11)?;
    let r = shape(&b.right, &mut vars, 11)?;
    if vars.len() < 2 || !(l.starts_with('(') || r.starts_with('(')) {
        return None;
    }
    let op = b.operator.as_str();
    if vars.len() == 2
        && let Some([constant, x, y, xy]) = coefficients(b, &vars, 12)
        && xy != 0
        && (x != 0 || y != 0)
    {
        return Some(format!("{}:{}:{}:{}", constant, x.min(y), x.max(y), xy));
    }
    Some(format!("({l}{op}{r})"))
}
fn coefficients(b: &BinaryExpression, vars: &[String], depth: u8) -> Option<[i64; 4]> {
    if depth == 0 {
        return None;
    }
    let terms = |expr: &Expression| match expr.without_parentheses() {
        Expression::Identifier(i) if i.name.as_str() == vars[0] => Some([0, 1, 0, 0]),
        Expression::Identifier(_) => Some([0, 0, 1, 0]),
        Expression::NumericLiteral(n)
            if n.value.fract() == 0.0 && n.value.abs() <= i32::MAX as f64 =>
        {
            Some([n.value as i64, 0, 0, 0])
        }
        Expression::BinaryExpression(child) => coefficients(child, vars, depth - 1),
        _ => None,
    };
    let left = terms(&b.left)?;
    let right = terms(&b.right)?;
    let mut out = [0i64; 4];
    for (i, a) in left.into_iter().enumerate() {
        match b.operator.as_str() {
            "+" => out[i] = a.checked_add(right[i])?,
            "-" => out[i] = a.checked_sub(right[i])?,
            "*" => {
                for (j, c) in right.into_iter().enumerate() {
                    if a == 0 || c == 0 {
                        continue;
                    }
                    if i & j != 0 {
                        return None;
                    }
                    out[i | j] = out[i | j].checked_add(a.checked_mul(c)?)?;
                }
            }
            _ => return None,
        }
    }
    Some(out)
}
fn pure(params: &FormalParameters, expr: &Expression) -> bool {
    if params.rest.is_some() {
        return false;
    }
    let mut names = vec![];
    for p in &params.items {
        let BindingPattern::BindingIdentifier(id) = &p.pattern else {
            return false;
        };
        if p.initializer.is_some() {
            return false;
        }
        names.push(id.name.to_string());
    }
    let n = names.len();
    let mut simple = |e: &Expression| shape(e, &mut names, 12).is_some() && names.len() == n;
    match expr.without_parentheses() {
        Expression::ObjectExpression(obj) => obj.properties.iter().all(|p| {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return false;
            };
            p.key.static_name().is_some() && simple(&p.value)
        }),
        e => simple(e),
    }
}
fn export<'a>(
    ctx: &Context<'a>,
    name: &str,
    params: &FormalParameters,
    expr: Option<&'a Expression<'a>>,
    policy: &Policy,
    single: bool,
) -> Export {
    let mut fingerprints = vec![];
    if let Some(e) = expr {
        match e.without_parentheses() {
            Expression::ObjectExpression(obj) => {
                for p in &obj.properties {
                    if let ObjectPropertyKind::ObjectProperty(p) = p {
                        fingerprints.extend(fingerprint(&p.value));
                    }
                }
            }
            e => fingerprints.extend(fingerprint(e)),
        }
    }
    Export {
        name: name.into(),
        pure: single && expr.is_some_and(|e| pure(params, e)),
        forwards: expr
            .and_then(|e| patterns::origin(ctx, e))
            .map(|(m, s)| (patterns::utility_module(ctx.path, m, &policy.aliases), s)),
        signature: params
            .span
            .source_text(ctx.source)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(140)
            .collect(),
        fingerprints,
    }
}

pub(super) fn collect<'a>(ctx: &Context<'a>, policy: &Policy, findings: &[Finding]) -> Facts {
    let function = |name: &str, f: &'a Function<'a>| {
        let body = f.body.as_ref()?;
        let value = if f.r#async || f.generator {
            None
        } else {
            patterns::returned(body)
        };
        Some(export(
            ctx,
            name,
            &f.params,
            value,
            policy,
            body.statements.len() == 1,
        ))
    };
    let arrow = |name: &str, f: &'a ArrowFunctionExpression<'a>| {
        let (value, single) = match &f.body {
            ArrowFunctionBody::FunctionBody(b) => (patterns::returned(b), b.statements.len() == 1),
            b => (b.as_expression(), true),
        };
        export(
            ctx,
            name,
            &f.params,
            if f.r#async { None } else { value },
            policy,
            single,
        )
    };
    let mut facts = Facts {
        traces: patterns::traces(ctx, policy, findings),
        ..Default::default()
    };
    let module = |spec: &str| patterns::utility_module(ctx.path, spec, &policy.aliases);
    let mut locals = BTreeMap::new();
    let mut exported = vec![];
    let mut pos = lint::Position::default();
    for node in ctx.semantic.nodes().iter() {
        match node.kind() {
            AstKind::ExportFromDeclaration(e) if !e.export_kind.is_type() => {
                if let Some(spec) = e.source.value.as_str() {
                    for item in &e.specifiers {
                        if !item.export_kind.is_type() {
                            facts.named.insert(
                                item.exported.name().to_string(),
                                (module(spec), item.local.name().to_string()),
                            );
                        }
                    }
                }
            }
            AstKind::ExportAllDeclaration(e)
                if e.exported.is_none() && !e.export_kind.is_type() =>
            {
                if let Some(spec) = e.source.value.as_str() {
                    facts.stars.push(module(spec));
                }
            }
            AstKind::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
                for item in &e.specifiers {
                    if !item.export_kind.is_type() {
                        let name = item.exported.name().to_string();
                        let ModuleExportName::IdentifierReference(id) = &item.local else {
                            continue;
                        };
                        let Some(reference) = id.reference_id.get() else {
                            continue;
                        };
                        let Some(symbol) =
                            ctx.semantic.scoping().get_reference(reference).symbol_id()
                        else {
                            continue;
                        };
                        match ctx.semantic.symbol_declaration(symbol).kind() {
                            AstKind::Function(f) => facts.exports.extend(function(&name, f)),
                            AstKind::VariableDeclarator(v) => {
                                if let Some(Expression::ArrowFunctionExpression(f)) = &v.init {
                                    facts.exports.push(arrow(&name, f));
                                }
                            }
                            _ => exported.push((name, item.local.name().to_string())),
                        }
                    }
                }
            }
            AstKind::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    facts.exports.extend(function("default", f))
                }
                ExportDefaultDeclarationKind::ArrowFunctionExpression(f) => {
                    facts.exports.push(arrow("default", f))
                }
                _ => {}
            },
            AstKind::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        facts.exports.extend(function(id.name.as_str(), f));
                    }
                }
                Declaration::VariableDeclaration(d) => {
                    for v in &d.declarations {
                        if let (
                            BindingPattern::BindingIdentifier(id),
                            Some(Expression::ArrowFunctionExpression(f)),
                        ) = (&v.id, &v.init)
                        {
                            facts.exports.push(arrow(id.name.as_str(), f));
                        }
                    }
                }
                _ => {}
            },
            AstKind::ImportDefaultSpecifier(s) => {
                if let AstKind::ImportDeclaration(d) = ctx.semantic.nodes().parent_kind(node.id())
                    && !d.import_kind.is_type()
                    && let Some(spec) = d.source.value.as_str()
                {
                    let key = (module(spec), "default".to_owned());
                    locals.insert(s.local.name.to_string(), key.clone());
                    facts.imports.insert(key);
                }
            }
            AstKind::StaticMemberExpression(m) => {
                if let Some((spec, name)) = patterns::imported_binding(ctx, &m.object)
                    && name == "*"
                {
                    facts
                        .imports
                        .insert((module(spec), m.property.name.to_string()));
                }
            }
            AstKind::ImportSpecifier(s) if !s.import_kind.is_type() => {
                if let AstKind::ImportDeclaration(d) = ctx.semantic.nodes().parent_kind(node.id())
                    && !d.import_kind.is_type()
                    && let Some(spec) = d.source.value.as_str()
                    && (spec.starts_with('.') || policy.aliases.keys().any(|a| spec.starts_with(a)))
                {
                    let key = (module(spec), s.imported.name().to_string());
                    locals.insert(s.local.name.to_string(), key.clone());
                    facts.imports.insert(key);
                }
            }
            AstKind::BinaryExpression(b) if policy.suggest_duplicates() => {
                if let Some(key) = binary_key(b) {
                    let (line, column) = pos.advance(ctx.source, b.span.start as usize);
                    facts.expressions.push((key, line, column));
                }
            }
            _ => {}
        }
    }
    for (alias, local) in exported {
        if let Some(binding) = locals.get(&local) {
            facts.named.insert(alias, binding.clone());
        }
    }
    facts
}

pub(super) fn overview(
    index: &Index,
    query: &str,
    hits: usize,
    scope: UtilityScope,
    limit: usize,
) -> Value {
    let users = graph::users(index);
    let empty = graph::Consumers::default();
    let mut rows = vec![];
    let search = query.to_lowercase();
    for (path, e) in index {
        if UtilityScope::for_path(path) != scope {
            continue;
        }
        let file = normalized(path);
        let stem = file.rsplit_once('.').unwrap().0;
        for f in &e.symbols.exports {
            if !f.name.to_lowercase().contains(&search) && !file.to_lowercase().contains(&search) {
                continue;
            }
            let consumers = users
                .get(&(stem.to_owned(), f.name.clone()))
                .unwrap_or(&empty);
            let scoped = match scope {
                UtilityScope::Production => &consumers.production,
                UtilityScope::Tests => &consumers.tests,
            };
            rows.push((
                std::cmp::Reverse(scoped.len()),
                file.clone(),
                f,
                scoped.first().copied(),
                consumers,
            ));
        }
    }
    rows.sort_by(|a, b| {
        (!a.2.pure, &a.0, &a.1, &a.2.name).cmp(&(!b.2.pure, &b.0, &b.1, &b.2.name))
    });
    let total = rows.len();
    let utilities = rows
        .into_iter()
        .take(limit)
        .map(|(count, path, f, example, consumers)| {
            json!({
                "name": f.name,
                "signature": f.signature,
                "path": path,
                "pure_candidate": f.pure,
                "recommended": f.pure && count.0 >= 2,
                "consumers": consumers.production.len(),
                "test_consumers": consumers.tests.len(),
                "example": example.map(normalized),
            })
        })
        .collect::<Vec<_>>();
    json!({"utility":utilities,"index":{"files":index.len(),"reused":hits,"matches":total}})
}

pub(super) fn suggest(index: &mut Index) {
    let mut known = BTreeMap::new();
    let users = graph::users(index);
    for (path, e) in index.iter() {
        if is_test_path(path) {
            continue;
        }
        for f in e.symbols.exports.iter().filter(|f| f.pure) {
            if f.fingerprints.is_empty() {
                continue;
            }
            let file = normalized(path);
            let count = users
                .get(&(file.rsplit_once('.').unwrap().0.to_owned(), f.name.clone()))
                .map_or(0, |users| users.production.len());
            for k in &f.fingerprints {
                if known.get(k).is_none_or(|(n, _, _)| *n < count) {
                    known.insert(k.clone(), (count, path.clone(), f.name.clone()));
                }
            }
        }
    }
    for (path, e) in index.iter_mut() {
        if is_test_path(path) {
            continue;
        }
        for (key, line, column) in &e.symbols.expressions {
            if let Some((_, origin, name)) = known.get(key)
                && origin != path
            {
                e.findings.push(Finding {
                    severity: Some("warn".into()),
                    rule: "reuse/duplicate-logic".into(),
                    path: path.clone(),
                    line: *line,
                    column: *column,
                    reason: "Similar arithmetic in a shared function.".into(),
                    fix: format!("Check {name} in {origin} before duplicating it."),
                    repair: None,
                });
            }
        }
    }
}
