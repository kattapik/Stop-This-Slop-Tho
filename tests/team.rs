#[path = "support/repository.rs"]
mod repository;
mod support;
use std::fs;
use stst::{Policy, lint};
use support::cli;
const TEAM: &str = include_str!("../examples/team.toml");

#[test]
fn bindings_scopes_and_boundaries() {
    let p: Policy = toml::from_str(TEAM).unwrap();
    for (path, bad, good, id) in [
        (
            "src/app.tsx",
            "import {useEffect as effect} from 'react'; effect(fn);",
            "import {useEffect as effect} from 'react'; function run(effect){effect(fn)}",
            "react/imported-call",
        ),
        (
            "src/app.tsx",
            "import * as R from 'react'; R.useEffect(fn);",
            "import * as R from 'other'; R.useEffect(fn);",
            "react/imported-call",
        ),
        (
            "src/payment/domain/a.ts",
            "export * from '../adapters/db'",
            "import {port} from './port'",
            "architecture/payment",
        ),
        (
            "src/payment/domain/a.ts",
            "import '@/payment/infrastructure/db'",
            "import '@/payment/application/ports'",
            "architecture/payment",
        ),
        (
            "src/features/orders/x.ts",
            "export {x} from '../../features/catalog/internal/x'",
            "export {x} from '../catalog'",
            "architecture/features",
        ),
        (
            "src/user.ts",
            "class UserDto extends createZodDto(fake) {}",
            "import {z as validator} from 'zod'; import {createZodDto as dto} from 'nestjs-zod'; const schema=validator.object({}); class UserDto extends dto(schema){}",
            "nestjs/zod-dto",
        ),
        (
            "src/app.service.ts",
            "import http from 'axios'; http.get('/')",
            "orderApi.list()",
            "api/use-client",
        ),
        (
            "src/app.service.ts",
            "fetch('/')",
            "function run(fetch){fetch('/')}",
            "api/no-fetch",
        ),
        (
            "src/app.ts",
            "// note",
            "const text='// note'",
            "clean/comment",
        ),
        (
            "src/app.ts",
            "query({take, skip})",
            "paginate(query)",
            "reuse/pagination",
        ),
        (
            "src/shared/pure/time.ts",
            "Date.now()",
            "const clock = (time) => time",
            "utilities/no-clock",
        ),
    ] {
        let items = lint(path, bad, &p).unwrap();
        assert_eq!(items.len(), 1, "{bad}");
        assert_eq!(items[0].rule, id);
        assert!(lint(path, good, &p).unwrap().is_empty(), "{good}");
    }
}
#[test]
fn context_and_staged_levels() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let git = |args: &[&str]| repository::git(root, args);
    git(&["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("policy.toml"), TEAM).unwrap();
    fs::write(root.join("src/item.ts"), "query({skip,take})").unwrap();
    let v = cli(
        root,
        &["context", "src/item.ts", "--config", "policy.toml"],
        0,
    );
    assert!(
        v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "reuse/pagination"
                && r["fix"].as_str().unwrap().contains("src/products/list.ts"))
    );
    for (id, preset) in [
        ("clean/comment", "clean"),
        ("nestjs/zod-dto", "nestjs"),
        ("react/imported-call", "react"),
    ] {
        let rule = v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap();
        assert_eq!(
            rule["source"], preset,
            "use the {preset} preset for {id} in examples/team.toml"
        );
    }
    let dir = cli(root, &["context", "src", "--config", "policy.toml"], 0);
    assert_eq!(dir["representative_files"][0]["path"], "src/item.ts");
    let args = ["lint", "src", "--config", "policy.toml"];
    assert_eq!(cli(root, &args, 0)["findings"][0]["severity"], "warn");
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    fs::write(
        root.join("policy.toml"),
        TEAM.replace("\"warn\"", "\"error\""),
    )
    .unwrap();
    git(&["add", "policy.toml"]);
    fs::write(
        root.join("policy.toml"),
        TEAM.replace("\"warn\"", "\"off\""),
    )
    .unwrap();
    assert_eq!(cli(root, &args, 0)["findings"], serde_json::json!([]));
    assert_eq!(
        cli(root, &["check", "--staged", "--config", "policy.toml"], 1)["findings"][0]["rule"],
        "reuse/pagination"
    );
}

#[test]
fn cache_invalidation_and_transitive_impact() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::create_dir_all(root.join("src/core")).unwrap();
    let write = |p: &str, s: &str| fs::write(root.join(p), s).unwrap();
    write("policy.toml", TEAM);
    write("src/core/index.ts", "export const n=1");
    write("src/api.ts", "export * from '@/core'");
    write("src/view.ts", "import {n} from './api.js';debugger;");
    write("src/other.ts", "let x:any");
    let full = ["lint", "src", "--config", "policy.toml"];
    let cached = ["lint", "src", "--config", "policy.toml", "--cache", "store"];
    let mut focus = cached.to_vec();
    focus.extend(["--changed", "src/core/index.ts"]);
    let v = cli(root, &full, 1);
    for _ in 0..2 {
        assert_eq!(cli(root, &cached, 1), v)
    }
    let r = cli(root, &focus, 1);
    assert_eq!(r["checked"], 3);
    assert_eq!(r["findings"].as_array().unwrap().len(), 1);
    write("src/api.ts", "export const n=2");
    assert_eq!(cli(root, &focus, 0)["checked"], 1);
    write(
        "policy.toml",
        "[levels]\nno-debugger='off'\nno-explicit-any='warn'",
    );
    assert_eq!(cli(root, &cached, 0), cli(root, &full, 0));
    write("store/stst-index-v1.json", "corrupt");
    assert_eq!(cli(root, &cached, 0), cli(root, &full, 0));
    write("src/other.ts", "const = ;");
    assert_eq!(cli(root, &focus, 2)["status"], "incomplete");
}

#[test]
fn preset_scopes_are_local_and_invalid_settings_are_rejected() {
    let config = "presets=['react']\n[scopes]\n'react/imported-call'=['web/**']";
    let p: Policy = toml::from_str(config).unwrap();
    let source = "import {useEffect} from 'react'; useEffect(fn)";
    assert_eq!(lint("web/a.ts", source, &p).unwrap().len(), 1);
    assert!(lint("server/a.ts", source, &p).unwrap().is_empty());
    for invalid in [
        "presets=['missing']",
        "[levels]\nmissing='off'",
        "presets=['clean','clean']",
        "[scopes]\nmissing=['src/**']",
    ] {
        assert!(toml::from_str::<Policy>(invalid).is_err());
    }
}
