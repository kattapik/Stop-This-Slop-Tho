use crate::{Context, Diagnostic};
use oxc_ast::{
    AstKind,
    ast::{Declaration, PropertyKey, TSSignature, TSType},
};
use oxc_codegen::{Codegen, Gen};
use std::collections::BTreeMap;

struct Field {
    offset: u32,
    optional: bool,
    signature: String,
}

#[derive(Default)]
struct Shape {
    offset: u32,
    fields: BTreeMap<String, Field>,
}

#[derive(Default)]
pub(super) struct Contracts(BTreeMap<String, Shape>);

impl Contracts {
    pub fn collect(ctx: &Context) -> Self {
        let mut contracts = Self::default();
        if !ctx.path.ends_with(".ts")
            && !ctx.path.ends_with(".tsx")
            && !ctx.path.ends_with(".mts")
            && !ctx.path.ends_with(".cts")
        {
            return contracts;
        }
        for node in ctx.semantic.nodes().iter() {
            let AstKind::ExportDeclaration(export) = node.kind() else {
                continue;
            };
            let (name, fields) = match &export.declaration {
                Declaration::TSInterfaceDeclaration(d) => (d.id.name.as_str(), &d.body.body),
                Declaration::TSTypeAliasDeclaration(d) => {
                    let TSType::TSTypeLiteral(lit) = &d.type_annotation else {
                        continue;
                    };
                    (d.id.name.as_str(), &lit.members)
                }
                _ => continue,
            };
            let shape = contracts.0.entry(name.into()).or_default();
            shape.offset = export.span.start;
            for field in fields {
                let TSSignature::TSPropertySignature(p) = field else {
                    continue;
                };
                let key = match &p.key {
                    PropertyKey::StaticIdentifier(k) => k.name.as_str(),
                    PropertyKey::StaticStringLiteral(k) => match k.value.as_str() {
                        Some(s) => s,
                        None => continue,
                    },
                    _ => continue,
                };
                let mut printer = Codegen::new();
                if let Some(t) = &p.type_annotation {
                    t.print(&mut printer, oxc_codegen::Context::empty())
                }
                let signature = format!(
                    "{}{}{}{}{}",
                    if p.readonly { "readonly " } else { "" },
                    key,
                    if p.optional { "?" } else { "" },
                    if p.type_annotation.is_some() {
                        ": "
                    } else {
                        ""
                    },
                    printer.into_source_text()
                );
                shape.fields.insert(
                    key.into(),
                    Field {
                        offset: p.span.start,
                        optional: p.optional,
                        signature,
                    },
                );
            }
        }
        contracts
    }

    pub fn compare(&self, next: &Self, out: &mut Vec<Diagnostic>) {
        for (name, old) in &self.0 {
            let Some(new) = next.0.get(name) else {
                out.push(
                    Diagnostic::new(
                        "contract/export-removed",
                        0,
                        &format!("Consumers can no longer import the original {name} shape."),
                        "Keep the previous export available while migrating callers.",
                    )
                    .with_repair(
                        "restore-export",
                        name,
                        "exported object type",
                        None,
                    ),
                );
                continue;
            };
            for (key, field) in &old.fields {
                let current = new.fields.get(key);
                if current.is_some_and(|n| n.signature == field.signature) {
                    continue;
                }
                let target = format!("{name}.{key}");
                let rule = if current.is_none() {
                    "contract/field-removed"
                } else {
                    "contract/field-changed"
                };
                out.push(
                    Diagnostic::new(
                        rule,
                        current.map_or(new.offset, |v| v.offset),
                        &format!("Callers depend on {target} as {}.", field.signature),
                        &format!(
                            "Keep {} available while migrating callers.",
                            field.signature
                        ),
                    )
                    .with_repair(
                        "restore-field",
                        &target,
                        &field.signature,
                        current.map(|v| v.signature.as_str()),
                    ),
                );
            }
            for (key, field) in &new.fields {
                if !old.fields.contains_key(key) && !field.optional {
                    let target = format!("{name}.{key}");
                    let reason = format!("Existing callers may omit {target}.");
                    let fix = "Make the new field optional or introduce a separate version.";
                    out.push(
                        Diagnostic::new("contract/new-required-field", field.offset, &reason, fix)
                            .with_repair(
                                "accept-previous-input",
                                &target,
                                "optional or absent",
                                Some(&field.signature),
                            ),
                    );
                }
            }
        }
    }
}
