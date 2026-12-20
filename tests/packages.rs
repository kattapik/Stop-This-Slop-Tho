mod support;
use std::{fs, path::Path};
use support::cli;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn preview(root: &Path) -> toml::Table {
    toml::from_str(
        cli(root, &["init", "--dry-run"], 0)["config"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn discovers_independent_packages_and_uses_one_shot_scripts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        &[
            (
                "package.json",
                r#"{"scripts":{"verify":"node scripts/verify.mjs"}}"#,
            ),
            ("package-lock.json", "{}"),
            ("tsconfig.base.json", "{}"),
            ("eslint.config.mjs", "export default []"),
            (
                "client/package.json",
                r#"{"scripts":{"lint":"eslint .","test":"ng test","lint:fix":"eslint . --fix"}}"#,
            ),
            ("client/angular.json", "{}"),
            ("client/src/main.ts", ""),
            ("client/src/node_modules/dependency/package.json", "{}"),
            ("client/dist/output.js", ""),
            (
                "server/package.json",
                r#"{"scripts":{"lint":"eslint . --fix","lint:check":"eslint .","type-check":"tsc --noEmit","test":"jest --watchAll","test:unit":"jest --ci","test:watch":"jest --watch"}}"#,
            ),
            ("server/test/fee.test.ts", ""),
            ("server/coverage/result.json", "{}"),
            (
                "node_modules/unused/package.json",
                r#"{"scripts":{"test":"node test.js"}}"#,
            ),
            (
                "dist/package.json",
                r#"{"scripts":{"test":"node test.js"}}"#,
            ),
        ],
    );

    let config = preview(root);
    let checks = config["checks"].as_table().unwrap();
    let expected = [
        ("client.lint", "client", &["npm", "run", "lint"][..]),
        (
            "client.test",
            "client",
            &["npm", "run", "test", "--", "--watch=false"][..],
        ),
        ("server.lint", "server", &["npm", "run", "lint:check"][..]),
        ("server.test", "server", &["npm", "run", "test:unit"][..]),
        (
            "server.typecheck",
            "server",
            &["npm", "run", "type-check"][..],
        ),
    ];
    assert_eq!(checks.len(), expected.len());
    for (id, cwd, command) in expected {
        assert_eq!(checks[id]["cwd"].as_str(), Some(cwd));
        assert_eq!(
            checks[id]["command"],
            toml::Value::try_from(command).unwrap()
        );
        let inputs = checks[id]["inputs"].as_array().unwrap();
        let inputs: Vec<_> = inputs.iter().map(|p| p.as_str().unwrap()).collect();
        for path in [
            "package.json",
            "package-lock.json",
            "tsconfig.base.json",
            "eslint.config.mjs",
        ] {
            assert!(inputs.contains(&path), "{id} is missing {path}");
        }
        let own_file = if cwd == "client" {
            "client/src/main.ts"
        } else {
            "server/test/fee.test.ts"
        };
        assert!(inputs.iter().any(|p| Path::new(own_file).starts_with(p)));
        for path in [
            "client/src/node_modules/dependency/package.json",
            "client/dist/output.js",
            "server/coverage/result.json",
        ] {
            assert!(
                !inputs.iter().any(|p| Path::new(path).starts_with(p)),
                "{id} includes {path}"
            );
        }
        let other = if cwd == "client" { "server" } else { "client" };
        assert!(!inputs.iter().any(|p| Path::new(p).starts_with(other)));
    }
    assert!(!root.join("stst.toml").exists());
}

#[test]
fn package_checks_support_container_dirs_and_inherit_the_root_manager() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        &[
            (
                "package.json",
                r#"{"packageManager":"pnpm@10.0.0","workspaces":["tools/workspace/*"],"scripts":{"type-check":"tsc --noEmit"}}"#,
            ),
            ("pnpm-lock.yaml", ""),
            (
                "tools/workspace/types/package.json",
                r#"{"scripts":{"test:unit":"node --test"}}"#,
            ),
            (
                "apps/dashboard/package.json",
                r#"{"scripts":{"test":"vitest run"}}"#,
            ),
            (
                "packages/dashboard/package.json",
                r#"{"scripts":{"test:ci":"node --test"}}"#,
            ),
            (
                "packages/standalone/package.json",
                r#"{"scripts":{"lint":"eslint . --fix","test":"vitest --watch","test:watch":"vitest"}}"#,
            ),
        ],
    );
    let config = preview(root);
    let checks = config["checks"].as_table().unwrap();
    assert_eq!(checks.len(), 4);
    assert_eq!(checks["typecheck"][0].as_str(), Some("pnpm"));
    for (id, cwd, script) in [
        ("apps/dashboard.test", "apps/dashboard", "test"),
        ("packages/dashboard.test", "packages/dashboard", "test:ci"),
        (
            "tools/workspace/types.test",
            "tools/workspace/types",
            "test:unit",
        ),
    ] {
        assert_eq!(checks[id]["cwd"].as_str(), Some(cwd));
        assert_eq!(
            checks[id]["command"],
            toml::Value::try_from(["pnpm", "run", script]).unwrap()
        );
    }
}

#[test]
fn reports_conflicting_package_manager_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        &[
            (
                "client/package.json",
                r#"{"packageManager":"npm@10.0.0","scripts":{"lint":"eslint . "}}"#,
            ),
            ("client/pnpm-lock.yaml", ""),
        ],
    );
    let result = cli(root, &["init", "--dry-run"], 2);
    let reason = result["reason"].as_str().unwrap();
    assert!(reason.contains("conflicting package managers"), "{reason}");
    assert!(reason.contains("client"), "{reason}");
}
