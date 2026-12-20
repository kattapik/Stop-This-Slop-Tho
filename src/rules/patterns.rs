use super::*;
use oxc_ast::ast::{CallExpression, Class, Decorator, ObjectPropertyKind};
use oxc_semantic::NodeId;

pub(crate) fn module_path(path: &str, spec: &str, aliases: &BTreeMap<String, String>) -> String {
    let raw = if spec.starts_with("./") || spec.starts_with("../") {
        format!("{}/{}", path.rsplit_once('/').map_or("", |v| v.0), spec)
    } else if let Some((key, target)) = aliases
        .iter()
        .filter(|(k, _)| spec.starts_with(k.as_str()))
        .max_by_key(|(k, _)| k.len())
    {
        format!("{}{}", target, &spec[key.len()..])
    } else {
        return spec.into();
    };
    let mut parts = vec![];
    for part in raw.split('/') {
        match part {
            "." | "" => (),
            ".." if parts.last().is_some_and(|v| *v != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

pub(crate) fn dependency(kind: AstKind<'_>) -> Option<&str> {
    match kind {
        AstKind::ImportDeclaration(n) => n.source.value.as_str(),
        AstKind::ExportFromDeclaration(n) => n.source.value.as_str(),
        AstKind::ExportAllDeclaration(n) => n.source.value.as_str(),
        AstKind::ImportExpression(n) => match &n.source {
            Expression::StringLiteral(s) => s.value.as_str(),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn declaration<'a>(ctx: &Context<'a>, expr: &Expression<'a>) -> Option<AstKind<'a>> {
    let Expression::Identifier(id) = expr.without_parentheses() else {
        return None;
    };
    let symbol = ctx
        .semantic
        .scoping()
        .get_reference(id.reference_id.get()?)
        .symbol_id()?;
    Some(ctx.semantic.symbol_declaration(symbol).kind())
}

fn imported(ctx: &Context, expr: &Expression) -> Option<String> {
    let (module, symbol) = imported_binding(ctx, expr)?;
    Some(format!("{module}#{symbol}"))
}

fn imported_binding<'a>(ctx: &Context<'a>, expr: &Expression<'a>) -> Option<(&'a str, String)> {
    let (base, member) = match expr.without_parentheses() {
        Expression::StaticMemberExpression(m) => (&m.object, Some(m.property.name.as_str())),
        e => (e, None),
    };
    let binding = declaration(ctx, base)?;
    let name = match binding {
        AstKind::ImportSpecifier(s) if !s.import_kind.is_type() => {
            s.imported.name().as_str().to_owned()
        }
        AstKind::ImportDefaultSpecifier(_) => "default".into(),
        AstKind::ImportNamespaceSpecifier(_) => "*".into(),
        _ => return None,
    };
    let AstKind::ImportDeclaration(d) = ctx.semantic.nodes().parent_kind(binding.node_id()) else {
        return None;
    };
    if d.import_kind.is_type() {
        return None;
    }
    let key = match member {
        Some(m) if name == "*" || name == "default" => m.into(),
        Some(m) => format!("{name}.{m}"),
        None => name,
    };
    Some((d.source.value.as_str()?, key))
}

fn imported_from(ctx: &Context, expr: &Expression, d: &Definition) -> bool {
    imported_binding(ctx, expr).is_some_and(|(module, symbol)| {
        d.from.as_deref() == Some(module) && d.symbol.as_ref().is_none_or(|s| s == &symbol)
    })
}

fn valid_extends(ctx: &Context, class: &Class, d: &Definition) -> bool {
    let Some(Expression::CallExpression(call)) = class
        .heritage
        .as_ref()
        .map(|h| h.expression.without_parentheses())
    else {
        return false;
    };
    imported_from(ctx, &call.callee, d)
        && d.argument_from
            .as_deref()
            .is_none_or(|module| valid_first_argument(ctx, call, module, &d.argument_symbols))
}

fn valid_first_argument(
    ctx: &Context,
    call: &CallExpression,
    from: &str,
    symbols: &[String],
) -> bool {
    let Some(expr) = call.arguments.first().and_then(|a| a.as_expression()) else {
        return false;
    };
    let initializer = match declaration(ctx, expr) {
        Some(AstKind::VariableDeclarator(d)) => d.init.as_ref(),
        _ => Some(expr),
    };
    let Some(Expression::CallExpression(call)) = initializer.map(Expression::without_parentheses)
    else {
        return false;
    };
    imported_binding(ctx, &call.callee).is_some_and(|(module, symbol)| {
        module == from && (symbols.is_empty() || symbols.contains(&symbol))
    })
}

fn missing_decorator(ctx: &Context, r: &Rule, node: NodeId, decorators: &[Decorator<'_>]) -> bool {
    let nodes = ctx.semantic.nodes();
    let AstKind::Class(class) = nodes.parent_kind(nodes.parent_id(node)) else {
        return false;
    };
    let name = class.id.as_ref().map_or("", |id| id.name.as_str());
    r.pattern.is_match(name)
        && !decorators.iter().any(|decorator| {
            let expr = decorator.expression.without_parentheses();
            let target = match expr {
                Expression::CallExpression(call) => &call.callee,
                other => other,
            };
            imported_from(ctx, target, &r.definition)
        })
}

fn matches_object_shape(r: &Rule, properties: &[ObjectPropertyKind<'_>]) -> bool {
    let keys: BTreeSet<_> = properties
        .iter()
        .filter_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(p) => p.key.static_name(),
            _ => None,
        })
        .map(|key| key.display().to_string())
        .collect();
    if r.definition.properties.is_empty() {
        r.pattern
            .is_match(&keys.into_iter().collect::<Vec<_>>().join(","))
    } else {
        r.definition.properties.iter().all(|key| keys.contains(key))
    }
}

pub(super) fn matches(
    ctx: &Context,
    r: &Rule,
    aliases: &BTreeMap<String, String>,
    kind: AstKind,
) -> bool {
    let d = &r.definition;
    match (d.kind, kind) {
        (Kind::PublicEntrypoint | Kind::IsolateFeatures, k) => dependency(k).is_some_and(|spec| {
            super::checks::violates(ctx.path, &module_path(ctx.path, spec, aliases), d)
        }),
        (Kind::SelfAssertion | Kind::MockSubject, AstKind::CallExpression(call)) => {
            crate::integrity::is_test_file(ctx.path) && super::checks::weak(ctx, call, d.kind)
        }
        (Kind::ForbidImport, k) => dependency(k).is_some_and(|s| Some(s) == d.from.as_deref()),
        (Kind::Boundary, k) => {
            dependency(k).is_some_and(|s| r.pattern.is_match(&module_path(ctx.path, s, aliases)))
        }
        (Kind::ImportedCall | Kind::ForbidCall, AstKind::CallExpression(c)) => {
            imported(ctx, &c.callee).is_some_and(|s| r.pattern.is_match(&s))
        }
        (Kind::RequireExtends, AstKind::Class(c)) => {
            c.id.as_ref()
                .is_some_and(|id| r.pattern.is_match(id.name.as_str()))
                && !valid_extends(ctx, c, d)
        }
        (Kind::RequireDecorator, AstKind::PropertyDefinition(p)) => {
            missing_decorator(ctx, r, p.node_id.get(), &p.decorators)
        }
        (Kind::RequireDecorator, AstKind::AccessorProperty(p)) => {
            missing_decorator(ctx, r, p.node_id.get(), &p.decorators)
        }
        (Kind::ObjectShape, AstKind::ObjectExpression(obj)) => {
            matches_object_shape(r, &obj.properties)
        }
        _ => false,
    }
}
