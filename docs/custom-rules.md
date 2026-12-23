# Write a custom STST rule

See [team policy](team-policy.md) for presets, scoped severity, dependency
boundaries, imported calls, factory calls and decorators, comments and shared utilities.
Use TOML when a rule can match a single syntax node. Use a Rust function
when a decision depends on several nodes, their parents, or resolved names.

## Add a policy without rebuilding

Save the following in `policy.toml` at the repository root.

```toml
[[rule]]
id = "team/no-direct-http"
kind = "global"
pattern = '^fetch$'
include = ["src/**/*.ts"]
exclude = ["**/*.service.ts", "**/*.spec.ts"]
reason = "Direct requests skip the shared HTTP client."
fix = "Call the service that owns this request."
```

From that root, run `stst rules --config policy.toml` to check the policy,
then `stst lint src --config policy.toml`. A call to the global `fetch` in
`src/view.ts` fails. A parameter named `fetch` in the same file passes.
A service file is outside this rule's scope. After staging the policy,
run `stst check --staged --config policy.toml`.

Each additional rule starts with `[[rule]]`. Use a unique ID and provide a
reason and a concrete fix. Unknown fields, duplicate or built-in IDs and
invalid patterns make the check incomplete. See [two rules together](../examples/rules.toml).

| Kind | Text tested by the regular expression |
| --- | --- |
| `global` | Name of an unresolved identifier reference, respecting local bindings |
| `call` | Written callee of a call, such as `client.send` |
| `new` | Written constructor name or expression |
| `import` | Module path in a static import declaration |
| `literal` | Decoded string literal, including module paths |
| `template` | Each raw text segment of a template literal |
| `string-property` | Static object key whose value is a string literal |

Patterns use Rust regex syntax. Use single-quoted TOML strings for regular
expressions and anchor exact matches with `^` and `$`. For example,
`'^client\.send$'` matches the written callee. A computed member or alias
has different source text. A call rule alone cannot prove which module
owns that function.

The optional path globs use forward slashes. A single star stays within one
directory. A double star can cross directories. An empty include list covers
all inputs. An exclude wins over an include. Paths are relative to the
working directory for inputs beneath it and relative to the Git root for
staged checks. Run from the repository root for consistent scopes.

## Cap branches per function

`max-branches` is an opt-in JS/TS rule. You choose the ID and the limit.

```toml
[[rule]]
id = "maintainability/branches"
kind = "max-branches"
max = 10
include = ["src/**/*.ts"]
```

A function fails when its count is above `max`. The finding gives the
function's name, location and count. A function without a name is reported
as `anonymous function`. `max` must be a whole number, zero or higher. No
other kind accepts it, and this kind takes no `pattern`, `from` or `symbol`.

Each `if`, loop, `catch`, `case` and `?:` adds one. `default` adds nothing.
`&&`, `||`, `??` and `?.` are not counted. A nested function has its own
count, and code outside any function is not counted.

To keep existing functions while blocking new ones, set a per-package limit
in `stst.toml`. The ratchet counts functions over `max`, not branches. A
function that is already over the limit can grow without raising the count.

```toml
[ratchet."packages/payments"]
"maintainability/branches" = 1
```

Python, Go and Rust sources are out of scope. If the rule applies to one of
those files, the check is incomplete. Set `include` to JS/TS paths in a
mixed repository. To draft the rule, run `stst rule preview
maintainability/branches --for src/orders/list.ts --kind max-branches --max 10`.

## Share a native rule with the CLI

[examples/native.rs](../examples/native.rs) is a complete CLI with one extra
rule. Its callback receives a parsed file and emits diagnostics. Use byte
offsets at UTF-8 character boundaries. STST converts offsets to one-based
lines and UTF-16 columns. The callback can inspect parents, scopes and
symbols through `ctx.semantic`. The semantic model covers a single file.

```sh
cargo run --example native -- rules
cargo run --example native -- lint examples
cargo run --example native -- check --staged
```

To ship the same checks in a team binary, register functions with
`stst::run_cli(&[("team/loops", check_loops)])`. For an embedded caller,
use `policy.add_rule("team/loops", check_loops)?` before `stst::lint` or
`stst::check_paths`. A callback that reports several rules can register
them together with `policy.add_pack(&["team/a", "team/b"], check_both)?`.
Undeclared IDs produce an incomplete check.
Rust callbacks are compiled, trusted code. TOML policies cannot execute code.
Keep organization-specific logic and fixtures in the team's repository.

Before enabling a rule, add a rejected case and a similar accepted case.
Run `cargo test --test custom_rules`. Compare real findings by rule, path,
line and column, including any suppressed results in the previous linter.
