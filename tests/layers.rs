use stst::{Policy, lint};

const CONFIG: &str = r#"
[[architecture]]
scope = "src/features/*"
[architecture.layers]
domain = "domain/**"
application = "application/**"
infrastructure = "infrastructure/**"
[architecture.dependencies]
domain = []
application = ["domain"]
infrastructure = ["domain", "application"]
"#;

#[test]
fn architecture_rejects_forbidden_imports_and_allows_permitted_and_same_layer_imports() {
    let policy: Policy = toml::from_str(CONFIG).unwrap();
    let path = "src/features/order/domain/model.ts";
    let rejected = lint(path, "import { db } from '../infrastructure/db';", &policy).unwrap();
    assert_eq!(rejected.len(), 1);
    assert!(rejected[0].rule.starts_with("architecture/"));
    assert!(
        lint(path, "import { x } from './other';", &policy)
            .unwrap()
            .is_empty()
    );
    assert!(
        lint(
            "src/features/order/application/service.ts",
            "import { x } from '../domain/model';",
            &policy
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        lint(
            "src/other/domain/model.ts",
            "import { x } from '../infrastructure/db';",
            &policy
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn invalid_architecture_configuration_is_rejected() {
    for invalid in [
        CONFIG.replace("application = [\"domain\"]", "application = [\"missing\"]"),
        CONFIG.replace("domain = []", "missing = []"),
        CONFIG.replace("domain/**", "domain/*.ts"),
        CONFIG.replace("src/features/*", "../src"),
        CONFIG.replace("application/**", "domain/nested/**"),
    ] {
        assert!(toml::from_str::<Policy>(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn every_directory_obeys_one_layer_rule() {
    let config = include_str!("../examples/stst.toml");
    let policy: Policy =
        toml::from_str(&config[config.find("[[architecture]]").unwrap()..]).unwrap();
    for dir in ["domain", "entities", "value-objects"] {
        let path = format!("src/payment/{dir}/order.ts");
        for target in ["data", "storage"] {
            let items = lint(&path, &format!("import '../{target}/db'"), &policy).unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].rule, "architecture/src/payment/domain/data");
            assert!(
                lint(
                    &format!("src/payment/{target}/db.ts"),
                    &format!("import '../{dir}/order'"),
                    &policy
                )
                .unwrap()
                .is_empty()
            );
        }
        assert!(
            lint(
                &path,
                "import '../entities/item'; import '../storage-extra/db'",
                &policy
            )
            .unwrap()
            .is_empty()
        );
    }
}

#[test]
fn directory_lists_validate_every_entry() {
    for value in [
        r#"[]"#,
        r#"["one/**","one/**"]"#,
        r#"["one/**","one/deeper/**"]"#,
        r#"["one/**","application/sub/**"]"#,
        r#"["one/**","../bad/**"]"#,
        r#"["one/**","bad"]"#,
    ] {
        assert!(
            toml::from_str::<Policy>(&CONFIG.replace("\"domain/**\"", value)).is_err(),
            "{value}"
        );
    }
    let p: Policy =
        toml::from_str(&CONFIG.replace("\"domain/**\"", r#"["domain/**","core/types/**"]"#))
            .unwrap();
    assert_eq!(
        lint(
            "src/features/orders/core/types/a.ts",
            "export * from '../../infrastructure/db'",
            &p
        )
        .unwrap()
        .len(),
        1
    );
}
