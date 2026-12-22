use super::{Fact, Kind, Language};
use crate::lint::Position;
use tree_sitter::{Node, Parser};

type LocatedFact = (usize, Kind, String);

pub(super) fn extract(language: Language, source: &str) -> Result<Vec<Fact>, String> {
    let grammar = match language {
        Language::Rust => tree_sitter_rust::LANGUAGE,
        Language::Python => tree_sitter_python::LANGUAGE,
        Language::Go => tree_sitter_go::LANGUAGE,
        Language::JavaScript => return Err("JavaScript uses the Oxc parser".into()),
    };
    let mut parser = Parser::new();
    parser
        .set_language(&grammar.into())
        .map_err(|error| error.to_string())?;
    let tree = parser
        .parse(source, None)
        .ok_or("parser did not return a syntax tree")?;
    let root = tree.root_node();
    if root.has_error() {
        let error = nodes(root)
            .find(|node| node.is_error() || node.is_missing())
            .unwrap_or(root);
        return Err(syntax_error(source, error));
    }

    let mut facts = Vec::new();
    for node in nodes(root).filter(Node::is_named) {
        match node.kind() {
            "block" if language == Language::Python && node.start_byte() == node.end_byte() => {
                return Err(syntax_error(source, node));
            }
            "comment" | "line_comment" | "block_comment" => {
                record(&mut facts, Kind::Comment, node, text(node, source));
            }
            "function_item"
            | "function_signature_item"
            | "function_definition"
            | "function_declaration"
            | "method_declaration"
            | "method_elem" => {
                record_field(&mut facts, Kind::Function, node, "name", source);
            }
            "call" | "call_expression" => {
                record_field(&mut facts, Kind::Call, node, "function", source);
            }
            "use_declaration" => {
                if let Some(argument) = node.child_by_field_name("argument") {
                    rust_imports(argument, source, &mut String::new(), &mut facts);
                }
            }
            "extern_crate_declaration" => {
                record_field(&mut facts, Kind::Import, node, "name", source);
            }
            "import_statement" => {
                let mut cursor = node.walk();
                for name in node.children_by_field_name("name", &mut cursor) {
                    let path = name.child_by_field_name("name").unwrap_or(name);
                    record_path(&mut facts, path, source);
                }
            }
            "import_from_statement" => {
                if let Some(path) = node.child_by_field_name("module_name") {
                    record_path(&mut facts, path, source);
                }
            }
            "future_import_statement" => {
                let mut cursor = node.walk();
                if let Some(module) = node
                    .children(&mut cursor)
                    .find(|n| n.kind() == "__future__")
                {
                    record(&mut facts, Kind::Import, module, "__future__");
                }
            }
            "import_spec" => {
                if let Some(path) = node.child_by_field_name("path") {
                    record(&mut facts, Kind::Import, path, quoted_inner(path, source));
                }
            }
            "string_literal" | "raw_string_literal" | "interpreted_string_literal" => {
                record(&mut facts, Kind::Literal, node, quoted_inner(node, source));
            }
            "string" => {
                if let Some(inner) = python_string(node, source) {
                    record(&mut facts, Kind::Literal, node, inner);
                }
            }
            _ => {}
        }
    }

    facts.sort_by_key(|(offset, _, _)| *offset);
    let mut position = Position::default();
    Ok(facts
        .into_iter()
        .map(|(offset, kind, text)| {
            let (line, column) = position.advance(source, offset);
            Fact {
                kind,
                text,
                line,
                column,
            }
        })
        .collect())
}

fn nodes(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut cursor = root.walk();
    let mut next = Some(root);
    std::iter::from_fn(move || {
        let node = next.take()?;
        if cursor.goto_first_child() {
            next = Some(cursor.node());
        } else {
            loop {
                if cursor.goto_next_sibling() {
                    next = Some(cursor.node());
                    break;
                }
                if !cursor.goto_parent() {
                    break;
                }
            }
        }
        Some(node)
    })
}

fn syntax_error(source: &str, node: Node<'_>) -> String {
    let (line, column) = Position::default().advance(source, node.start_byte());
    format!("syntax error at {line}:{column}")
}

fn text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}

fn record(facts: &mut Vec<LocatedFact>, kind: Kind, node: Node<'_>, value: impl Into<String>) {
    facts.push((node.start_byte(), kind, value.into()));
}

fn record_field(
    facts: &mut Vec<LocatedFact>,
    kind: Kind,
    node: Node<'_>,
    field: &str,
    source: &str,
) {
    if let Some(value) = node.child_by_field_name(field) {
        record(facts, kind, value, text(value, source));
    }
}

fn record_path(facts: &mut Vec<LocatedFact>, node: Node<'_>, source: &str) {
    let mut path = String::new();
    append_path(&mut path, node, source);
    record(facts, Kind::Import, node, path);
}

fn append_path(path: &mut String, node: Node<'_>, source: &str) {
    if node.child_count() == 0 {
        path.push_str(text(node, source));
    } else {
        let mut cursor = node.walk();
        for part in node.children(&mut cursor).filter(|part| !part.is_extra()) {
            append_path(path, part, source);
        }
    }
}

fn rust_imports(node: Node<'_>, source: &str, prefix: &mut String, facts: &mut Vec<LocatedFact>) {
    let prefix_len = prefix.len();
    match node.kind() {
        "scoped_use_list" => {
            if let Some(path) = node.child_by_field_name("path") {
                append_path(prefix, path, source);
            }
            prefix.push_str("::");
            if let Some(list) = node.child_by_field_name("list") {
                rust_imports(list, source, prefix, facts);
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for part in node
                .named_children(&mut cursor)
                .filter(|part| !part.is_extra())
            {
                rust_imports(part, source, prefix, facts);
            }
        }
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                rust_imports(path, source, prefix, facts);
            }
        }
        "self" if prefix_len > 2 => {
            record(facts, Kind::Import, node, &prefix[..prefix_len - 2]);
        }
        _ => {
            append_path(prefix, node, source);
            record(facts, Kind::Import, node, prefix.clone());
        }
    }
    prefix.truncate(prefix_len);
}

fn quoted_inner<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    let raw = text(node, source);
    if let Some(inner) = raw.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
        return inner;
    }
    raw.split_once('"')
        .and_then(|(_, rest)| rest.rsplit_once('"'))
        .map_or("", |(inner, _)| inner)
}

fn python_string<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    let mut cursor = node.walk();
    if node
        .named_children(&mut cursor)
        .any(|n| n.kind() == "interpolation")
    {
        return None;
    }
    let start = node.named_child(0)?;
    let end = node.named_child(node.named_child_count().checked_sub(1)? as u32)?;
    Some(&source[start.end_byte()..end.start_byte()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(facts: &[Fact], kind: Kind) -> Vec<&str> {
        facts
            .iter()
            .filter(|fact| fact.kind == kind)
            .map(|fact| fact.text.as_str())
            .collect()
    }

    #[test]
    fn extracts_rust_use_leaves_and_syntax() {
        let facts = extract(
            Language::Rust,
            r###"
use crate::{api as renamed, nested::{self, call as invoke, *}};
use ::outside::endpoint;
extern crate legacy as old;
// local comment
pub fn wrapper() {
    client.send("message");
    let _ = r##"// inside the string"##;
    let _ = b"escaped\nvalue";
}
"###,
        )
        .unwrap();

        assert_eq!(
            selected(&facts, Kind::Import),
            [
                "crate::api",
                "crate::nested",
                "crate::nested::call",
                "crate::nested::*",
                "::outside::endpoint",
                "legacy",
            ]
        );
        assert_eq!(selected(&facts, Kind::Function), ["wrapper"]);
        assert_eq!(selected(&facts, Kind::Call), ["client.send"]);
        assert_eq!(selected(&facts, Kind::Comment), ["// local comment"]);
        assert_eq!(
            selected(&facts, Kind::Literal),
            ["message", "// inside the string", r"escaped\nvalue"]
        );
    }

    #[test]
    fn extracts_python_imports_and_static_strings() {
        let facts = extract(
            Language::Python,
            r#"
from __future__ import annotations
from ..pkg import handler
import other as aliased, pkg . sub
# local comment
async def wrapper():
    await handler.send(r"message")
    return f"{handler.reply('nested')}", '''# inside
the string'''
"#,
        )
        .unwrap();

        assert_eq!(
            selected(&facts, Kind::Import),
            ["__future__", "..pkg", "other", "pkg.sub"]
        );
        assert_eq!(selected(&facts, Kind::Function), ["wrapper"]);
        assert_eq!(
            selected(&facts, Kind::Call),
            ["handler.send", "handler.reply"]
        );
        assert_eq!(selected(&facts, Kind::Comment), ["# local comment"]);
        assert_eq!(
            selected(&facts, Kind::Literal),
            ["message", "nested", "# inside\nthe string"]
        );
    }

    #[test]
    fn extracts_go_grouped_imports_and_methods() {
        let facts = extract(
            Language::Go,
            r#"
package test
import (
    net "example.net/client"
    _ `example.net/driver`
)
/* local comment */
func (runner Runner) Run() {
    net.Send("message", `// inside the string`)
}
"#,
        )
        .unwrap();

        assert_eq!(
            selected(&facts, Kind::Import),
            ["example.net/client", "example.net/driver"]
        );
        assert_eq!(selected(&facts, Kind::Function), ["Run"]);
        assert_eq!(selected(&facts, Kind::Call), ["net.Send"]);
        assert_eq!(selected(&facts, Kind::Comment), ["/* local comment */"]);
        assert_eq!(
            selected(&facts, Kind::Literal),
            [
                "example.net/client",
                "example.net/driver",
                "message",
                "// inside the string",
            ]
        );
    }

    #[test]
    fn returns_incomplete_on_invalid_syntax() {
        for (language, source) in [
            (Language::Rust, "fn missing( {"),
            (Language::Python, "def missing("),
            (Language::Python, "def missing():\n"),
            (Language::Go, "package main\nfunc missing("),
        ] {
            assert!(extract(language, source).is_err(), "{source}");
        }
    }

    #[test]
    fn reports_one_based_utf16_locations() {
        let facts = extract(Language::Python, "\r\na = \"😀\"; sink(\"x\")\r\n").unwrap();
        assert!(facts.iter().any(|fact| {
            (fact.kind, fact.text.as_str(), fact.line, fact.column) == (Kind::Call, "sink", 2, 11)
        }));
    }
}
