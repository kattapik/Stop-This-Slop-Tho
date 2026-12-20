<p align="center">
  <img src="docs/banner.svg" width="100%" alt="STST — Stop This Slop Tho">
</p>

<h1 align="center">STST — Static Triage &amp; Slop Terminator</h1>

<p align="center">
  <strong>Keep your codebase consistent as it grows.</strong><br>
  One Rust CLI for people and coding agents. Native lint runs without Node.js.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#staged-checks">Staged checks</a> ·
  <a href="#rules">Rules</a> ·
  <a href="#ci-reports">CI reports</a> ·
  <a href="#contributing">Contributing</a>
</p>

---

Start with the [TOML walkthrough](docs/configuration.md) or try
`stst explain src/legacy/cart.service.ts --config examples/stst.toml`
to see which rule applies and where it comes from.

Give people and coding agents the same [project rules](docs/team-policy.md).
Keep Oxlint or ESLint for general linting. Use STST to protect module
boundaries, require a DTO pattern and point contributors to shared utilities.
Try the [example policy](examples/team.toml) before editing a service.

```sh
stst context src/orders.service.ts --config examples/team.toml --json
```

Run `stst verify --base HEAD --json` to [check tests, TypeScript contracts and policy](docs/integrity.md)
before running the plan. Fix the findings in the same task, then repeat the command.
For a new repository without a base commit, run `stst verify --json` in a trusted workspace with a [verification plan](docs/verification.md).
STST records which commands ran, which inputs they checked and whether those
inputs changed. Your project installs and upgrades its own tools. See the
[verification contract](docs/verification.md) for the limits of local evidence.

Use [mutation testing](docs/mutation.md) to check whether a passing test
suite can catch a boundary bug. Run it separately on selected logic with
`stst mutate shipping --base HEAD --json` after configuring the check.

STST reads staged files directly from Git. If you stage `type T = any` and
then change it to `type T = unknown` in your editor, STST still flags the
`any` that would land in the commit.

Read [STST for coding agents](docs/agent-workflow.md) for the proposed
merge policy, code readability rules, and strategy for shorter test runs.

| Command | What it checks |
| --- | --- |
| `stst lint <path>...` | Files and directories on disk |
| `stst check --staged` | Changed sources in the Git index, including the first commit |

Both commands accept `--config <policy.toml>` and `--json`. STST uses Oxc to
parse each file once. Built-in and TOML rules share one pass over the nodes.

## Installation

Prebuilt releases support Windows x64, macOS Intel and Apple Silicon, and
Linux x64 and ARM64 (glibc). The npm package requires Node.js 18 or newer.
These commands become available after the first release is published.

```sh
npm install --global @kattapik/stst
stst --help
```

On macOS, you can instead install with Homebrew:

```sh
brew install kattapik/tap/stst
stst --help
```

You can also download an archive and `SHA256SUMS` from [GitHub Releases](https://github.com/kattapik/Stop-This-Slop-Tho/releases),
check its SHA-256 hash against the corresponding entry in `SHA256SUMS`, and
put the extracted binary on your `PATH`. On macOS or Linux, run
`sha256sum -c SHA256SUMS --ignore-missing` in the directory containing the
downloaded archive and checksum file (macOS users can use `shasum -a 256` to
calculate the archive hash). On Windows, use `Get-FileHash <archive> -Algorithm SHA256`
in PowerShell and compare the result with the checksum file.

Remove an installation with `npm uninstall --global @kattapik/stst` or
`brew uninstall stst`, as appropriate. See the [release guide](docs/releasing.md)
for maintainer setup and publishing.

## Quick start

### Build from source

With Rust and Cargo installed, run these commands from the repository root.

```sh
cargo build --release --locked
cargo run --release --locked -- lint examples
```

```text
pass | 1 files checked | 0 findings
```

Now try the [example policy](examples/policy.toml). It forbids one value.

```toml
forbidden_literals = ["legacy"]
```

```sh
cargo run --release --locked -- lint examples --config examples/policy.toml
```

**Expect exit code 1.** The `forbidden-literal` finding points to
[mode.ts](examples/mode.ts#L1) at line 1, column 21.

```ts
export const mode = "legacy";
```

The remaining examples use `stst` for the release binary at
`./target/release/stst` on macOS and Linux or `.\target\release\stst.exe`
on Windows. Add the release directory to your `PATH` to use the short form.

## Staged checks

Run this from the Git repository you want to check before committing.

```sh
stst check --staged
```

To enforce a team policy, stage the policy file and pass its repository-relative
path using forward slashes. STST loads a policy only when you specify one.

```sh
stst check --staged --config policy.toml
```

> [!IMPORTANT]
> When the selected policy changes in the index, STST checks **every supported
> source in the index**. A stricter policy can flag code in untouched files.

<details>
<summary>Supported files and Git behavior</summary>

- STST accepts `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts` and `.cts`.
- Directory scans skip `.git` and `node_modules` and reject symlinks.
- Staged checks read regular source blobs in one Git batch and buffer it in
  memory. Conflicts and unsupported entry modes make the check incomplete.
- Avoid editing the index during a run. STST reads the policy and diff
  separately and does not revalidate the index.

</details>

## Rules

Add a [custom rule](docs/custom-rules.md) in TOML or register a Rust function
for checks that need the full syntax tree. Run
`stst rules --config examples/rules.toml` to list rule IDs and their sources.

The first three rules default to error. Set their levels in the policy. The last uses the policy's `forbidden_literals` list.

| Rule | Flagged | Allowed |
| --- | --- | --- |
| `no-explicit-any` | `type T = any` | `type T = unknown` |
| `no-debugger` | `debugger;` | `const label = "debugger"` |
| `no-non-null-assertion` | `user!.name` | `user?.name` |
| `forbidden-literal` with the example policy | `"legacy"` | `"legacy-v2"` |

Literal matching compares the entire decoded string, including import paths
and quoted property keys. Template literals are outside this rule.

Lint checks syntax and ignores ESLint disable comments. It does not load
ESLint plugins. Use [type checking and suppression budgets](docs/typescript.md)
for project-wide compiler diagnostics and per-package limits.

```sh
stst typecheck --project tsconfig.json
stst baseline --staged
```

## CI reports

```sh
stst check --staged --json
```

**Check the status as well as the exit code.** An empty staged selection and
a clean run both exit successfully. An empty selection produces this report.

```json
{"checked":0,"errors":[],"findings":[],"status":"no_sources","version":1}
```

| Exit | Status | Meaning |
| --- | --- | --- |
| `0` | `pass` | Every selected source passed |
| `0` | `no_sources` | No staged sources to check |
| `1` | `fail` | At least one rule violation |
| `2` | `incomplete` | Invalid input, unavailable Git data, read failure or parse error |

Version 1 counts successfully checked files in `checked`. Each finding includes
a path, rule ID, reason and suggested fix. Lines and UTF-16 columns start at
one. A parse error preserves findings from other files.

## Contributing

Start with the [project guidelines](AGENTS.md) and the
[verification contract](docs/verification.md). For a new rule, include a failing
example and a similar example that should pass.

| To work on | Start here |
| --- | --- |
| Arguments and report rendering | [src/cli.rs](src/cli.rs) |
| File selection, scheduling and results | [src/lib.rs](src/lib.rs) |
| Rule definitions and matching | [src/rules.rs](src/rules.rs) · [tests/custom_rules.rs](tests/custom_rules.rs) |
| Parsing and source locations | [src/lint.rs](src/lint.rs) |
| Git index access and partial staging | [src/git.rs](src/git.rs) · [tests/e2e.rs](tests/e2e.rs) |

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Run a single suite with `cargo test --lib`, `cargo test --test integration`,
`cargo test --test contract` or `cargo test --test e2e`. The end-to-end suite
runs the compiled CLI against a temporary Git repository.

<details>
<summary>Benchmarks and optional ESLint comparison</summary>

The Rust benchmark measures parsing, early syntax validation, rule evaluation
and finding creation.

```sh
cargo bench --bench lint --locked
```

The optional ESLint comparison uses Node.js and npm. The [verification benchmark](docs/verification.md#acceptance) uses Node.js.

```sh
cargo build --release --locked
npm ci --prefix benches/eslint --ignore-scripts
node benches/eslint/compare.mjs 7
```

After warm-up, the comparison alternates fresh CLI processes on fixtures of
one and 100 synthetic TypeScript files. Timings include startup, plugin loading,
file reads, parsing and JSON output.

The harness verifies file names, rule IDs and locations. ESLint reports the
whole non-null expression, so the harness uses its last character to locate
the operator. Results cover the three built-in rules on these fixtures only.
They do not predict editor performance, type-aware analysis or CI time.

</details>
