<p align="center">
  <img src="docs/banner.svg" width="100%" alt="STST — Stop This Slop Tho">
</p>

<h1 align="center">STST — Static Triage &amp; Slop Terminator</h1>

<p align="center">
  <strong>Catch unsafe types, broken module boundaries, and weakened tests early.</strong><br>
  A Rust CLI for local code quality checks. People and coding agents use the same rules.
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#staged-checks">Staged checks</a> ·
  <a href="#rules">Rules</a> ·
  <a href="#local-workflows">Local workflows</a> ·
  <a href="#json-reports">JSON reports</a> ·
  <a href="#contributing">Contributing</a>
</p>

---

STST turns recurring code review comments into checks you can run while
you work. For example, a team can require a shared pagination helper and
show contributors exactly where to import it. Each finding explains what
went wrong and suggests a fix.

From the project root, inspect the rules before you edit. Review any
commands in `stst.toml` before you run them.

```sh
stst context
stst verify
```

To set up a project, run `stst init --dry-run` to preview the settings.
Run `stst init` in a terminal to choose which sections to save. For scripts,
use [`stst init --base`](docs/verification.md#create-a-plan). Review and
commit the plan separately before running protected checks.

Run `stst setup agents --dry-run` to preview [shared agent instructions](docs/agent-workflow.md#install-project-instructions).
Run `stst setup agents` to add them to `AGENTS.md`. This step is optional
and independent of `stst init`.

Run `stst setup skills --dry-run` to preview the [three bundled skills](docs/agent-workflow.md#install-project-skills).
Run `stst setup skills` to install them in this project.

Use `stst context --architecture --convention` for team rules or
`stst context --utility --for src/orders/new.ts` to find functions a new
file can import under the project's rules. [Declare a preferred helper](docs/configuration.md#find-a-helper-for-a-file)
when the team has a specific API in mind.
Run `stst context --checks` to see configured commands. Only the utility
section needs to scan source files.

`stst verify` runs the [project checks](docs/verification.md#run-a-plan).
It prints up to five issues with fixes and separates passed checks from
warnings, incomplete checks and work outside the requested scope.
Use `--json` for every finding.

**Which files actually fix the bug?** Run [`stst challenge`](docs/proof.md#challenge-a-multi-file-fix)
to see which new tests break when STST rolls back each changed source file
in a temporary copy. In the [payment retry example](benches/challenge.cjs),
the test catches duplicate database writes even when the balance is right.
It also shows that the test cannot explain a receipt formatting edit.

`stst init` recognizes separate Node, Python and Cargo test suites.
Use `stst init --proof --dry-run` to preview additions to an existing plan.
After reviewing and committing the setup, run [`stst prove`](docs/proof.md)
to check the original behavior and reproduce the bug on the base.
For a recurring review finding, [try a rule on two examples](docs/agent-workflow.md#turn-a-repeated-review-comment-into-a-rule)
and see which files it would flag before changing the team policy.

If a shared TypeScript field changes, run `stst verify --staged --impact`
to see [possible callers and their checks](docs/verification.md#trace-consumers).
This reads the Git index and runs no project commands. Use
`stst verify --quick --impact` to run affected checks in the working tree.

STST parses JS/TS, Rust, Python and Go locally. Run
`stst init --dry-run --json` to inspect the detected languages and checks.
For other languages, [register a command](docs/verification.md#language-support)
with explicit inputs. A successful syntax check does not establish type safety.
See [Require a shared function](docs/configuration.md#require-a-shared-function)
to block a second implementation of pagination.

Use STST alongside ESLint or Oxlint for [team-specific rules](docs/team-policy.md).
Start with the [TOML walkthrough](docs/configuration.md) or inspect the
[example policy](examples/team.toml) before editing a service.

```sh
stst context src/orders.service.ts --config examples/team.toml --json
stst explain src/legacy/cart.service.ts --config examples/stst.toml
```

## Installation

Prebuilt releases support Windows x64, macOS Intel and Apple Silicon, and
Linux x64 and ARM64 (glibc). The npm package requires Node.js 18 or newer.
These commands become available after the first release is published.

```sh
npm install --global @yoklnwza555123/stst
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

Remove an installation with `npm uninstall --global @yoklnwza555123/stst` or
`brew uninstall stst`, as appropriate. See the [release guide](docs/releasing.md)
for maintainer setup and publishing.

## Quick start

### Build from source

With Rust and Cargo installed, run these commands from the repository root.

```sh
cargo build --release --locked
cargo run --release --locked -- lint examples/mode.ts
```

```text
pass | 1 files checked | 0 findings
```

Now try the [example policy](examples/policy.toml). It forbids one value.

```toml
forbidden_literals = ["legacy"]
```

```sh
cargo run --release --locked -- lint examples/mode.ts --config examples/policy.toml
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

STST checks what you staged. If you stage `type T = any` and then change
it to `type T = unknown` in your editor, STST still flags the staged `any`.
Run this from the repository root before committing.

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

- STST accepts `.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`, `.tsx`, `.mts`, `.cts`, `.rs`, `.py`, `.pyi` and `.go`.
- Directory scans skip `.git`, `node_modules`, marked Python virtual environments
  and Cargo target directories with `CACHEDIR.TAG`. They reject symlinks.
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

STST uses Oxc to parse each file once. Built-in and TOML rules share one
pass over the syntax tree. Lint ignores ESLint disable comments and does
not load ESLint plugins. Both `lint` and `check --staged` accept `--config` and
`--json`.

## Local workflows

| Goal | Command | What you need |
| --- | --- | --- |
| Check types across a project | `stst typecheck --project tsconfig.json` | [tsgo or tsc](docs/typescript.md#choose-a-compiler) |
| Check staged types and reuse previous work | `stst typecheck --staged` | A compiler and the [Git index](docs/typescript.md#persistent-staged-cache) |
| Keep existing violations from growing | `stst baseline --staged` | [Per-package limits](docs/typescript.md#ratchet-existing-violations) in the staged `stst.toml` |
| Find removed tests, new suppressions, and changed contracts | `stst integrity --staged --base HEAD` | A [base commit](docs/integrity.md) to compare against |
| Run the original tests on the changed code | `stst preserve shipping` | A [committed test plan](docs/proof.md#configure-a-check) |
| Show that a new test reproduces a bug and the fix resolves it | `stst prove shipping --base HEAD` | A [named regression case](docs/proof.md#read-the-results) |
| Find changed files that lack a regression case | `stst challenge --staged` | A [trusted proof runner](docs/proof.md#configure-a-check) and a staged fix |
| Find the first recorded event that goes wrong | `stst replay retry` | A [recording and runner](docs/replay.md#configure-a-recording) |
| Reject code that is slow, large or skips work | `stst replay load --measure` | [Latency and memory limits](docs/replay.md#add-latency-and-memory-limits) |
| Let a coding CLI propose a fix and get a checked patch | `stst repair shipping -- PROGRAM` | A [failing new case](docs/agent-workflow.md#let-a-program-propose-the-fix) |
| Cap branchy functions per package | `stst verify` | A [`max-branches` rule](docs/custom-rules.md#cap-branches-per-function) |
| Try a review rule before adopting it | `stst rule impact draft.toml` | A [tested rule draft](docs/agent-workflow.md#turn-a-repeated-review-comment-into-a-rule) |
| Trace a change to untouched callers | `stst verify --staged --impact` | A [workspace graph or direct TypeScript references](docs/verification.md#trace-consumers) |
| Run checks for a change and its consumers | `stst verify --changed packages/api/src/a.ts` | A [local plan](docs/verification.md) with package inputs |
| See whether tests catch a boundary bug | `stst mutate shipping --base HEAD` | A [mutation check](docs/mutation.md) named `shipping` |

For a small edit, pass every changed path to `verify` with a separate
`--changed` flag. The [package graph](docs/typescript.md#automatic-package-graph)
includes dependent projects. Run `stst verify` for the full plan.
Review the plan before running it because it can execute local commands.

See [STST for coding agents](docs/agent-workflow.md) for guidance on
readability, review, and choosing tests.

## JSON reports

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

## Optional CI integration

If your team uses GitHub Actions, add an optional `[ci]` section to
[compare local commands with a workflow job](docs/verification.md#match-a-github-actions-job).
Leave it out to run the local plan independently.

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
