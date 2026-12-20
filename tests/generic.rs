use stst::{Policy, lint};

#[test]
fn extends_checks_factory_and_first_argument_imports() {
    let policy: Policy = toml::from_str(
        r#"
[[rule]]
id = "team/model-factory"
kind = "require-extends"
pattern = 'Model$'
from = "app-models"
symbol = "createModel"
argument_from = "app-schema"
argument_symbols = ["schema.record", "record"]
reason = "Models share the same schema pipeline."
fix = "Extend createModel using a local record schema."
"#,
    )
    .unwrap();
    let imports = "import {createModel as model} from 'app-models'; import {schema as s} from 'app-schema'; import * as namespace from 'app-schema'; ";
    for source in [
        "const fields = s.record({}); class UserModel extends model(fields) {}",
        "class UserModel extends model(namespace.record({})) {}",
        "class UserModel extends model((s.record({}))) {}",
        "class Repository {}",
    ] {
        assert!(
            lint("models.ts", &format!("{imports}{source}"), &policy)
                .unwrap()
                .is_empty(),
            "{source}"
        );
    }
    for source in [
        "class UserModel extends model {}",
        "class UserModel extends model() {}",
        "class UserModel extends model(s.list({})) {}",
        "class UserModel extends model(other.record({})) {}",
        "function build(model: Function) { class UserModel extends model(s.record({})) {} }",
        "function build(s: typeof namespace) { class UserModel extends model(s.record({})) {} }",
    ] {
        let findings = lint("models.ts", &format!("{imports}{source}"), &policy).unwrap();
        assert_eq!(findings.len(), 1, "{source}");
        assert_eq!(findings[0].rule, "team/model-factory", "{source}");
    }
}

#[test]
fn decorators_are_required_on_each_matching_property() {
    let policy: Policy = toml::from_str(
        r#"
[[rule]]
id = "team/field-decorator"
kind = "require-decorator"
pattern = 'Input$'
from = "app-validation"
symbol = "field"
reason = "Input fields need validation."
fix = "Decorate the property with field."
"#,
    )
    .unwrap();
    let source = concat!(
        "import {field as checked, method} from 'app-validation';\n",
        "import * as validation from 'app-validation';\n",
        "import {field} from 'another-package';\n",
        "@method() class SearchInput {\n",
        "  @checked() text = '';\n",
        "  @validation.field kind = '';\n",
        "  limit = 0;\n",
        "  @field() offset = 0;\n",
        "  @method() total = 0;\n",
        "  ready() {}\n",
        "}\n",
        "class SearchResult { total = 0; }\n",
        "function build(checked: Function) {\n",
        "  class NestedInput { @checked() total = 0; }\n",
        "}\n",
    );
    let findings = lint("inputs.ts", source, &policy).unwrap();
    assert!(findings.iter().all(|f| f.rule == "team/field-decorator"));
    assert_eq!(
        findings.iter().map(|f| f.line).collect::<Vec<_>>(),
        [7, 8, 9, 14]
    );
}

#[test]
fn object_shapes_match_static_keys() {
    let policy: Policy = toml::from_str(
        r#"
[[rule]]
id = "team/object-shape"
kind = "object-shape"
properties = ["cursor", "maximum"]
reason = "Search bounds use the shared helper."
fix = "Use the search options helper."

[[rule]]
id = "team/exact-object-shape"
kind = "object-shape"
pattern = '^cursor,maximum$'
reason = "Search bounds use the shared helper."
fix = "Use the search options helper."
"#,
    )
    .unwrap();
    let source = concat!(
        "query({maximum: 10, cursor});\n",
        "query({['cursor']: next, maximum: 10, extra: true});\n",
        "query({[cursor]: next, maximum: 10});\n",
        "query({...page, maximum: 10});\n",
    );
    let findings = lint("search.ts", source, &policy).unwrap();
    let matches: Vec<_> = findings.iter().map(|f| (f.line, f.rule.as_str())).collect();
    assert_eq!(
        matches,
        [
            (1, "team/exact-object-shape"),
            (1, "team/object-shape"),
            (2, "team/object-shape"),
        ]
    );
}

#[test]
fn forbid_call_uses_import_identity_and_scope() {
    let p: Policy = toml::from_str(
        r#"
[[rule]]
id="team/effect"
kind="forbid-call"
from="view"
symbol="effect"
exclude=["src/hooks/**"]
"#,
    )
    .unwrap();
    let code = "import {effect as run} from 'view'; run(fn)";
    assert_eq!(lint("src/app.ts", code, &p).unwrap().len(), 1);
    assert!(lint("src/hooks/app.ts", code, &p).unwrap().is_empty());
    assert!(
        lint("src/app.ts", "function f(run){run(fn)}", &p)
            .unwrap()
            .is_empty()
    );
}
