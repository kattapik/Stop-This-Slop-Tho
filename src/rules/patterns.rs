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

pub(crate) fn imported_binding<'a>(
    ctx: &Context<'a>,
    expr: &Expression<'a>,
) -> Option<(&'a str, String)> {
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

pub(crate) fn returned<'a>(body: &'a oxc_ast::ast::FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    let (last, prior) = body.statements.split_last()?;
    for stmt in prior {
        let oxc_ast::ast::Statement::VariableDeclaration(d) = stmt else {
            return None;
        };
        if d.kind != oxc_ast::ast::VariableDeclarationKind::Const {
            return None;
        }
    }
    let oxc_ast::ast::Statement::ReturnStatement(ret) = last else {
        return None;
    };
    ret.argument.as_ref()
}
fn local_const<'a>(ctx: &Context<'a>, expr: &Expression<'a>) -> Option<&'a Expression<'a>> {
    let AstKind::VariableDeclarator(v) = declaration(ctx, expr)? else {
        return None;
    };
    let AstKind::VariableDeclaration(d) = ctx.semantic.nodes().parent_kind(v.node_id.get()) else {
        return None;
    };
    if d.kind != oxc_ast::ast::VariableDeclarationKind::Const
        || !matches!(v.id, oxc_ast::ast::BindingPattern::BindingIdentifier(_))
    {
        return None;
    }
    v.init.as_ref()
}
pub(crate) fn origin<'a>(
    ctx: &Context<'a>,
    mut expr: &'a Expression<'a>,
) -> Option<(&'a str, String)> {
    for _ in 0..16 {
        expr = expr.without_parentheses();
        if let Expression::CallExpression(c) = expr {
            if let Some(binding) = imported_binding(ctx, &c.callee) {
                return Some(binding);
            }
            expr = match declaration(ctx, &c.callee)? {
                AstKind::Function(f) if !f.r#async && !f.generator => returned(f.body.as_ref()?)?,
                AstKind::VariableDeclarator(_) => {
                    let Expression::ArrowFunctionExpression(f) = local_const(ctx, &c.callee)?
                    else {
                        return None;
                    };
                    if f.r#async {
                        return None;
                    }
                    match &f.body {
                        oxc_ast::ast::ArrowFunctionBody::FunctionBody(b) => returned(b)?,
                        b => b.as_expression()?,
                    }
                }
                _ => return None,
            };
        } else {
            expr = local_const(ctx, expr)?;
        }
    }
    None
}

pub(crate) fn utility_module(path: &str, spec: &str, aliases: &BTreeMap<String, String>) -> String {
    if spec.starts_with('.') || aliases.keys().any(|a| spec.starts_with(a)) {
        module_path(path, spec, aliases)
    } else {
        format!("package:{spec}")
    }
}
pub(crate) type Binding = (String, String);
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub(crate) struct Trace {
    pub rule: String,
    pub line: usize,
    pub column: usize,
    pub actual: Binding,
    pub expected: Binding,
}
pub(crate) fn traces(ctx: &Context, policy: &Policy, findings: &[crate::Finding]) -> Vec<Trace> {
    let rules: Vec<_> = policy
        .scoped(ctx.path)
        .filter(|r| {
            r.definition.kind == Kind::RequireUtility
                && findings.iter().any(|f| f.rule == r.definition.id)
        })
        .collect();
    if rules.is_empty() {
        return vec![];
    }
    let mut pos = crate::lint::Position::default();
    let mut out = vec![];
    for node in ctx.semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        for rule in &rules {
            let mut link = None;
            if bypasses_utility(ctx, rule, call, &policy.aliases, &mut link)
                && let Some((actual, expected)) = link
            {
                let (line, column) = pos.advance(ctx.source, call.span.start as usize);
                out.push(Trace {
                    rule: rule.definition.id.clone(),
                    line,
                    column,
                    actual,
                    expected,
                });
            }
        }
    }
    out
}
fn bypasses_utility<'a>(
    ctx: &Context<'a>,
    rule: &Rule,
    call: &CallExpression<'a>,
    aliases: &BTreeMap<String, String>,
    link: &mut Option<(Binding, Binding)>,
) -> bool {
    let d = &rule.definition;
    if !crate::integrity::member_path(&call.callee).is_some_and(|name| rule.pattern.is_match(&name))
    {
        return false;
    }
    let Some(mut arg) = call.arguments.first().and_then(|a| a.as_expression()) else {
        return d.properties.is_empty();
    };
    for _ in 0..16 {
        match arg.without_parentheses() {
            Expression::CallExpression(_) => {
                let Some((module, symbol)) = origin(ctx, arg) else {
                    return true;
                };
                let actual = (utility_module(ctx.path, module, aliases), symbol);
                let expected = (
                    utility_module(ctx.path, d.from.as_deref().unwrap(), aliases),
                    d.symbol.clone().unwrap(),
                );
                if actual == expected {
                    return false;
                }
                *link = Some((actual, expected));
                return true;
            }
            Expression::ObjectExpression(obj) => {
                if d.properties.is_empty() || matches_object_shape(rule, &obj.properties) {
                    return true;
                }
                let mut spread = None;
                let mut partial = false;
                for property in &obj.properties {
                    match property {
                        ObjectPropertyKind::MethodProperty(_) => return true,
                        ObjectPropertyKind::SpreadProperty(p) => {
                            if spread.replace(&p.argument).is_some() {
                                return true;
                            }
                        }
                        ObjectPropertyKind::ObjectProperty(p) => {
                            let Some(key) = p.key.static_name() else {
                                return true;
                            };
                            partial |= d
                                .properties
                                .iter()
                                .any(|k| Some(k.as_str()) == key.as_str());
                        }
                    }
                }
                let Some(value) = spread else { return false };
                if partial {
                    return true;
                }
                arg = value;
            }
            Expression::Identifier(_) => {
                let Some(value) = local_const(ctx, arg) else {
                    return true;
                };
                arg = value;
            }
            _ => return true,
        }
    }
    true
}

pub(super) fn blocks_dependency(
    r: &Rule,
    caller: &str,
    spec: &str,
    aliases: &BTreeMap<String, String>,
) -> bool {
    blocks_target(r, caller, spec, &module_path(caller, spec, aliases))
}

pub(super) fn blocks_target(r: &Rule, caller: &str, spec: &str, target: &str) -> bool {
    match r.definition.kind {
        Kind::PublicEntrypoint | Kind::IsolateFeatures => {
            super::checks::violates(caller, target, &r.definition)
        }
        Kind::ForbidImport => Some(spec) == r.definition.from.as_deref(),
        Kind::Boundary => r.pattern.is_match(target),
        _ => false,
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
        (
            Kind::PublicEntrypoint | Kind::IsolateFeatures | Kind::ForbidImport | Kind::Boundary,
            k,
        ) => dependency(k).is_some_and(|spec| blocks_dependency(r, ctx.path, spec, aliases)),
        (Kind::SelfAssertion | Kind::MockSubject, AstKind::CallExpression(call)) => {
            super::checks::weak(ctx, call, d.kind)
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
        (Kind::RequireUtility, AstKind::CallExpression(call)) => {
            bypasses_utility(ctx, r, call, aliases, &mut None)
        }
        (Kind::ObjectShape, AstKind::ObjectExpression(obj)) => {
            matches_object_shape(r, &obj.properties)
        }
        _ => false,
    }
}
