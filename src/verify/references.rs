use crate::{Context, File, Finding, lint, rules::patterns};
use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, TSType, TSTypeName},
};
use oxc_semantic::NodeId;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Usage {
    pub(super) provider: String,
    pub(super) target: String,
    pub(super) path: String,
    pub(super) line: usize,
    pub(super) column: usize,
    pub(super) function: Option<String>,
}

// A package import identifies a possible consumer, not a resolved package export.
// If multiple changed providers match that import, don't attribute it to either.
type Targets<'a> = BTreeMap<(String, String), Option<&'a str>>;

fn targets<'a>(findings: &'a [Finding], packages: &BTreeMap<PathBuf, String>) -> Targets<'a> {
    let mut targets = Targets::new();
    for finding in findings {
        let Some(repair) = &finding.repair else {
            continue;
        };
        if !finding.rule.starts_with("contract/") || !repair.target.contains('.') {
            continue;
        }
        let path = finding.path.as_str();
        let mut register = |module: &str| {
            targets
                .entry((module.to_owned(), repair.target.clone()))
                .and_modify(|v| {
                    if *v != Some(path) {
                        *v = None;
                    }
                })
                .or_insert(Some(path));
        };
        register(path);
        if let Some((stem, _)) = path.rsplit_once('.') {
            register(stem);
            if let Some(dir) = stem.strip_suffix("/index") {
                register(dir);
            }
        }
        if let Some(name) = Path::new(path).ancestors().find_map(|p| packages.get(p)) {
            register(&format!("package:{name}"));
        }
    }
    targets
}

fn imported_type(ctx: &Context, object: &Expression) -> Option<(String, String)> {
    let Expression::Identifier(id) = object.without_parentheses() else {
        return None;
    };
    let scope = ctx.semantic.scoping();
    let symbol = scope.get_reference(id.reference_id.get()?).symbol_id()?;
    let (pattern, annotation) = match ctx.semantic.symbol_declaration(symbol).kind() {
        AstKind::FormalParameter(p) => (&p.pattern, p.type_annotation.as_ref()?),
        AstKind::VariableDeclarator(v) => (&v.id, v.type_annotation.as_ref()?),
        _ => return None,
    };
    let BindingPattern::BindingIdentifier(_) = pattern else {
        return None;
    };
    let TSType::TSTypeReference(ty) = &annotation.type_annotation else {
        return None;
    };
    let TSTypeName::IdentifierReference(name) = &ty.type_name else {
        return None;
    };
    let symbol = scope.get_reference(name.reference_id.get()?).symbol_id()?;
    let declaration = ctx.semantic.symbol_declaration(symbol);
    let AstKind::ImportSpecifier(import) = declaration.kind() else {
        return None;
    };
    let AstKind::ImportDeclaration(module) = ctx.semantic.nodes().parent_kind(declaration.id())
    else {
        return None;
    };
    Some((
        patterns::utility_module(ctx.path, module.source.value.as_str()?, &BTreeMap::new()),
        import.imported.name().to_string(),
    ))
}

fn enclosing_function(ctx: &Context, id: NodeId) -> Option<String> {
    let nodes = ctx.semantic.nodes();
    for parent in nodes.ancestors(id) {
        match parent.kind() {
            AstKind::Function(f) if f.id.is_some() => {
                return f.id.as_ref().map(|i| i.name.to_string());
            }
            AstKind::ArrowFunctionExpression(_) | AstKind::Function(_) => {
                return match nodes.parent_kind(parent.id()) {
                    AstKind::VariableDeclarator(v) => {
                        v.id.get_binding_identifier().map(|i| i.name.to_string())
                    }
                    AstKind::MethodDefinition(m) => {
                        m.key.static_name()?.as_str().map(str::to_owned)
                    }
                    _ => None,
                };
            }
            _ => {}
        }
    }
    None
}

pub(super) fn collect(
    findings: &[Finding],
    packages: &BTreeMap<PathBuf, String>,
    files: &[File],
) -> Result<Vec<Usage>, String> {
    let targets = targets(findings, packages);
    let mut usages = Vec::new();
    if targets.is_empty() {
        return Ok(usages);
    }
    for file in files {
        if ![".ts", ".tsx", ".mts", ".cts"]
            .iter()
            .any(|suffix| file.path.ends_with(suffix))
        {
            continue;
        }
        let text = std::str::from_utf8(&file.bytes)
            .map_err(|_| format!("{}: expected UTF-8", file.path))?;
        if !text.contains("import") {
            continue;
        }
        lint::analyze(&file.path, text, |ctx| {
            let mut pos = lint::Position::default();
            for node in ctx.semantic.nodes().iter() {
                let AstKind::StaticMemberExpression(member) = node.kind() else {
                    continue;
                };
                let Some((module, name)) = imported_type(ctx, &member.object) else {
                    continue;
                };
                let key = (module, format!("{name}.{}", member.property.name));
                let Some(&Some(provider)) = targets.get(&key) else {
                    continue;
                };
                let (line, column) = pos.advance(text, member.property.span.start as usize);
                usages.push(Usage {
                    provider: provider.into(),
                    target: key.1,
                    path: ctx.path.into(),
                    line,
                    column,
                    function: enclosing_function(ctx, node.id()),
                });
            }
            Ok(())
        })?;
    }
    usages.sort();
    Ok(usages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(path: &str) -> Finding {
        let diagnostic = crate::Diagnostic::new("contract/field-removed", 0, "Removed", "Restore")
            .with_repair("restore-field", "Receipt.total", "total:number", None);
        lint::render(path, "", vec![diagnostic]).unwrap().remove(0)
    }

    fn read(providers: &[Finding], source: &str) -> Vec<Usage> {
        let packages = BTreeMap::from([("packages/api".into(), "@team/api".into())]);
        let caller = File {
            path: "packages/shop/pay.ts".into(),
            bytes: source.as_bytes().to_vec(),
        };
        collect(providers, &packages, &[caller]).unwrap()
    }

    #[test]
    fn follows_type_and_value_bindings_including_aliases() {
        let result = read(
            &[changed("packages/api/src/index.ts")],
            r#"
            import type { Receipt as R } from '@team/api';
            function calculateTotal(r: R) { return r.total }
            const display = (r: R) => r?.total;
            const receipt: R = load(); receipt.total;
            function unrelated(r: { total: number }) { return r.total }
            function shadow<R>(r: R) { return r.total }
            function nested(r: R) { { const r = load(); return r.total } }
            function destructured({ value }: R) { return value.total }
        "#,
        );
        assert_eq!(result.len(), 3, "{result:?}");
        assert_eq!(result[0].function.as_deref(), Some("calculateTotal"));
        assert_eq!((result[0].line, result[0].column), (3, 54));
        assert_eq!(result[1].function.as_deref(), Some("display"));
        assert_eq!(result[2].function, None);
    }

    #[test]
    fn disambiguates_by_relative_path_and_rejects_ambiguous_package_matches() {
        let result = read(
            &[
                changed("packages/api/src/index.ts"),
                changed("packages/api/old.ts"),
            ],
            r#"
            import { Receipt } from '../api/src';
            import { Receipt as Other } from '@other/api';
            import { Receipt as Unknown } from '@team/api';
            function pay(a: Receipt, b: Other, c: Unknown) {
                return a.total + b.total + c.total + a.tax;
            }
        "#,
        );
        assert_eq!(result.len(), 1, "{result:?}");
        assert_eq!(result[0].provider, "packages/api/src/index.ts");
        assert_eq!(result[0].target, "Receipt.total");
    }
}
