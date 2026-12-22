use super::*;
use crate::integrity::{canonical, member_path};
use oxc_ast::ast::CallExpression;

pub(super) fn violates(source: &str, target: &str, d: &Definition) -> bool {
    let root = d.from.as_deref().unwrap();
    let relative = |p: &str| {
        p.strip_prefix(root)
            .and_then(|s| s.strip_prefix('/'))
            .map(str::to_owned)
    };
    let Some(dest) = relative(target) else {
        return false;
    };
    let (feature, inner) = dest.split_once('/').unwrap_or((&dest, ""));
    let owner = relative(source);
    if owner
        .as_deref()
        .and_then(|p| p.split_once('/'))
        .is_some_and(|(name, _)| name == feature)
    {
        return false;
    }
    if d.kind == Kind::IsolateFeatures {
        return owner.is_some_and(|s| s.contains('/'));
    }
    !(inner.is_empty()
        || inner == "index"
        || inner
            .strip_prefix("index.")
            .is_some_and(|ext| !ext.contains('.') && crate::javascript(Path::new(inner))))
}

fn mock(ctx: &Context, expr: &Expression) -> bool {
    let Some(AstKind::VariableDeclarator(binding)) = patterns::declaration(ctx, expr) else {
        return false;
    };
    let Some(mut init) = binding.init.as_ref() else {
        return false;
    };
    while let Expression::CallExpression(call) = init.without_parentheses() {
        let Some(member) = call.callee.as_member_expression() else {
            return false;
        };
        if matches!(
            member_path(&call.callee).as_deref(),
            Some("vi.fn" | "jest.fn")
        ) {
            return true;
        }
        init = member.object();
    }
    false
}

pub(super) fn weak(ctx: &Context, call: &CallExpression, kind: Kind) -> bool {
    let Some(matcher) = call.callee.as_member_expression() else {
        return false;
    };
    let Some(name) = matcher.static_property_name() else {
        return false;
    };
    if !matches!(name.as_str(), Some("toBe" | "toEqual" | "toStrictEqual")) {
        return false;
    }
    let Expression::CallExpression(expect) = matcher.object().without_parentheses() else {
        return false;
    };
    if !matches!(&expect.callee,Expression::Identifier(i) if i.name=="expect") {
        return false;
    }
    let ([actual], [expected]) = (expect.arguments.as_slice(), call.arguments.as_slice()) else {
        return false;
    };
    let Some(expr) = actual.as_expression() else {
        return false;
    };
    if kind == Kind::MockSubject {
        return matches!(expr.without_parentheses(),Expression::CallExpression(subject) if mock(ctx,&subject.callee));
    }
    expected.as_expression().is_some() && canonical(actual) == canonical(expected)
}
