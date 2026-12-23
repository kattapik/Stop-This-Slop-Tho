use crate::{Context, Diagnostic};
use oxc_ast::AstKind;
use oxc_semantic::{AstNode, AstNodes};
use oxc_span::GetSpan;
use std::collections::BTreeMap;

/// Decision points of each branching function, keyed by the function's start offset.
pub(crate) fn count_branches(nodes: &AstNodes<'_>) -> BTreeMap<usize, u32> {
    let mut counts = BTreeMap::new();
    for node in nodes.iter() {
        let decides = match node.kind() {
            AstKind::IfStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::CatchClause(_)
            | AstKind::ConditionalExpression(_) => true,
            AstKind::SwitchCase(case) => case.test.is_some(),
            _ => false,
        };
        if decides
            && let Some(function) = nodes.ancestors(node.id()).find(|a| is_function(a.kind()))
        {
            *counts
                .entry(function.kind().span().start as usize)
                .or_default() += 1;
        }
    }
    counts
}

fn is_function(kind: AstKind<'_>) -> bool {
    matches!(
        kind,
        AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
    )
}

fn name<'a>(nodes: &AstNodes<'a>, function: &AstNode<'a>) -> Option<String> {
    if let AstKind::Function(f) = function.kind()
        && let Some(id) = &f.id
    {
        return Some(id.name.as_str().into());
    }
    match nodes.parent_kind(function.id()) {
        AstKind::VariableDeclarator(v) => v.id.get_identifier_name().map(|n| n.as_str().into()),
        AstKind::MethodDefinition(m) => m.key.static_name()?.as_str().map(str::to_owned),
        AstKind::PropertyDefinition(p) => p.key.static_name()?.as_str().map(str::to_owned),
        AstKind::ObjectProperty(p) => p.key.static_name()?.as_str().map(str::to_owned),
        _ => None,
    }
}

/// One finding for every function with more than `max` decision points.
pub(super) fn check(
    ctx: &Context<'_>,
    counts: &BTreeMap<usize, u32>,
    max: u32,
    id: &str,
    reason: &str,
    fix: &str,
    out: &mut Vec<Diagnostic>,
) {
    let nodes = ctx.semantic.nodes();
    for node in nodes.iter().filter(|n| is_function(n.kind())) {
        let start = node.kind().span().start;
        let Some(&count) = counts.get(&(start as usize)).filter(|&&c| c > max) else {
            continue;
        };
        let name = name(nodes, node).unwrap_or_else(|| "anonymous function".into());
        out.push(Diagnostic::new(
            id,
            start,
            &format!("{reason} {name} has {count} branches, limit {max}."),
            fix,
        ));
    }
}
