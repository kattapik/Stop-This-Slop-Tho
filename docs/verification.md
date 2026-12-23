# Verification contract

Run these commands from the project root. Review the plan before executing
it. A plan can run arbitrary programs with your privileges.

## Create a plan

Run `stst init --dry-run` to preview the TOML. Run `stst init` in a terminal
to choose sections by name, press Enter for the defaults, or type `q` to
cancel. Neither command runs project scripts or overwrites an existing
`stst.toml`. Review and commit the new plan separately before verification.

| Section | What STST proposes |
| --- | --- |
| `checks` | Commands from a CI job or local manifests, with package working directories |
| `architecture` | Existing production imports between sibling folders under `src/app`, `src`, `lib` or `app`. New dependencies between known layers warn by default. |
| `utility` | Optional snapshot of up to 12 named functions imported by at least two production files, with an example caller |
| `convention` | Syntax checks for detected languages, plus JS/TS rules for explicit `any`, debugger statements and non-null assertions |
| `ratchet` | Current error counts per package and rule. Requires explicit selection. |

For automation, preview all detected sections and save just the ones you want.

```sh
stst init --dry-run --base all --json
stst init --base architecture,utility,convention
```

The JSON preview includes `languages`, `packages`, `detected`, `selected`, `counts`,
`runners` and `config`. An unavailable selection stops setup. Use `--base checks`
to skip policy inference. Without a prompt, the default includes every detected
section except `utility` and `ratchet`. Use `--base utility` as a selection
or include it in a comma-separated list to save the snapshot. Live
discovery works without it. Review saved examples when files move.
Built-in checks and an existing `policy.toml`
still apply when you omit `convention`.

Selecting checks also discovers [proof runners](proof.md#configure-a-check).
STST reads test files and manifests without executing them. Existing project
scripts and CI steps stay in the plan. When a standalone suite needs a
command, STST can reference the built-in runner with `suite = "node"`
under `[checks.node]`. Running `verify` then collects named results from that
suite. With an existing plan, preview `stst init --proof --dry-run`, then
use `stst init --proof` to append missing profiles only.

**Review the counts before choosing `all` or `ratchet`.** The closest
configured package owns each finding. A missing limit means zero. A fix
in one package cannot offset another package's increase. Within the same
package and rule, only the total matters. Run `stst baseline --lower`
after fixing violations to save tighter limits. Verification reports
possible reductions without editing the plan. Staged verification counts
the entire index when a ratchet is active.

STST looks for `.github/workflows/ci.yml` or `ci.yaml`. If the workflow
has several jobs, select one with `stst init --job build`. Choose a job
that contains only local checks. STST copies its simple root-level
`run` commands into the plan once. Review every command before running
it, including any setup or publishing steps. Later workflow changes
trigger the [parity check](#match-a-github-actions-job).

Without a matching workflow, STST detects Cargo and common lint, type
check and test scripts in root and package manifests. It checks direct
children, `apps/*`, `packages/*` and declared workspace directories.
It checks `packageManager`
and lockfiles for npm, pnpm, Yarn or Bun. Conflicting choices stop
generation. With no preference, STST uses npm. Review the suggested
inputs for custom source directories, shared files and generated outputs.
If detection fails, write the plan explicitly.

## Language support

Run `stst init --dry-run --json` to see how many files each parser found.
Use `stst verify --json` to see the counts and the result of each command.
Native syntax checks run without installing a compiler. They do not prove
that a program compiles or passes its tests.

| Language | Native analysis | Suggested command without a CI job |
| --- | --- | --- |
| JS/TS | Oxc syntax, bindings, built-in rules and project policies | Detected package scripts |
| Rust | Tree-sitter syntax, functions and direct source patterns | Cargo checks when Cargo.toml exists |
| Python | Tree-sitter syntax, functions and direct source patterns | `python -B -m pytest` when pytest is declared in pyproject.toml or pytest.ini exists |
| Go | Tree-sitter syntax, functions and direct source patterns | `go test ./...` for a root go.mod |
| Other languages | External checks with explicit inputs | Supply the command at setup |

For example, register a project test command and include its manifest
and source directory in the verification inputs.

```sh
stst init --check unit --input pom.xml --input src -- mvn test
```

Repeat `--input` for each file or directory. Everything after `--` is
the program and its arguments. This form selects only the supplied check
by default. It never runs the command during setup. Review the command
and commit the plan before running `stst verify`. A missing tool produces
`incomplete`. An external check does not add a parser for that language.

One rule can cover multiple languages. For example, restrict direct calls
to a function with the exact name `unsafeWrite`.

```toml
[[rule]]
id = "storage/no-direct-write"
kind = "call"
pattern = "^unsafeWrite$"
reason = "Direct writes skip validation."
fix = "Use the validated storage client."
```

Rust, Python and Go support `call`, `comment`, `literal`, `import`,
`forbid-import`, `boundary`, `public-entrypoint` and `isolate-features`.
String matches preserve escape spelling. Calls match the written callee.
Import checks use direct syntax, including Rust `crate::` paths under
`src` and dotted Python modules. Map a Go module prefix with `[aliases]`.
STST does not resolve transitive bindings, Rust macro expansions, package
visibility or compiler types in these languages.

Scope JS/TS-specific rules with `include`. An active unsupported custom
rule on a parsed source reports `incomplete`. Cycle and duplicate detection
currently require a JS/TS-only scan. In mixed projects, indexed lint widens
changed-file checks to all indexed sources. `stst context --utility NAME`
shows definition locations for Rust, Python and Go. Import counts, purity
estimates and caller-specific routes remain JS/TS features.

To benchmark the STST checkout, run `cargo build --release --locked` and
`node benches/languages.cjs`. The script checks file counts and a real
Rust symbol, warms each command once, then times seven CLI runs per case.

## Share settings across checks

```toml
test_inventory = ["rust"]

[defaults]
inputs = ["src", "tests", "Cargo.toml", "Cargo.lock"]
timeout_ms = 180000

[checks]
format = ["cargo", "fmt", "--check"]
rust = ["cargo", "test", "--locked"]
```

`[defaults]` accepts `inputs`, `timeout_ms` and `share`. A command array
inherits these values. To override a value, replace the corresponding
array with a full check table such as `[checks.rust]` below. An explicit
input list replaces the shared list. The optional Rust inventory matches
ordinary `#[test]` functions in `src` and `tests`. Use
[custom inventory rules](integrity.md#protect-tests-in-other-languages)
for other layouts.

## Run a plan

```sh
stst verify
stst verify --quick
stst verify --staged
stst verify --json
stst verify --config checks.toml --changed client/src/main.ts --json
```

At a Git root with a commit, the default command checks changes against
`HEAD` first. Integrity failures stop execution. Review and commit a new
`stst.toml` separately before protected verification. Without a Git base,
STST can still check local sources and run a plan.

STST checks tracked and unignored supported source files, applies configured
suppression limits, and runs enabled commands. Put rules in `stst.toml`
or use `policy.toml` alongside a command-only plan. If both files define
rules, add `extends = "policy.toml"` at the top of `stst.toml`.

- `--quick` selects commands from Git changes and keeps the full source
  scan. Unknown paths or an empty change list select the full plan.
- `--staged` checks the index, including its policy. It never runs
  working-tree commands. Run plain `verify` for the full plan.
- `--config` runs the named command plan alone. Use `--base` for an
  explicit trusted commit with the default plan.

For a test command that emits individual case IDs, declare `proof_sources`
and `proof_tests` to [compare behavior across revisions](proof.md).
These comparisons run only when requested. Both `stst preserve --staged`
and `stst prove --staged` execute the trusted command in temporary
directories using index contents. `stst verify --staged` remains a static
check and never starts the configured commands.

The default file is [stst.toml](../stst.toml). This shorter example runs
only the Rust test suite.

```toml
jobs = 2

[checks.rust]
command = ["cargo", "test", "--locked"]
inputs = ["src", "tests", "examples", "Cargo.toml", "Cargo.lock", ".github/workflows/ci.yml"]
severity = "error"
timeout_ms = 180000
share = true
```

Each input is an existing file or directory under the workspace. Directories
include every descendant. Keep generated outputs outside the input set.
Include shared code, scripts, lockfiles and configuration for every consumer.
Use `cwd` for the command directory. Input paths stay relative to the root.
Use explicit executables and arguments. STST supplies no shell or package
manager. Runner output can contain private information.

For JavaScript and TypeScript workspaces, verify expands inputs using the
[package graph](typescript.md#automatic-package-graph).

The default run checks every enabled entry. Repeat `--changed` with the
complete set of edited paths for local feedback. Unknown paths widen the
run. A focused result never authorizes a merge. Use one job by default.
Set jobs to one for shared mutable services. Only opt into sharing when
installed tools and external state stay fixed. Keep sharing off for mutable
fixtures. No result survives as a reusable cache across sequential runs.

Exit 0 permits the requested scope. Exit 1 blocks on a check failure.
Exit 2 means incomplete, including stale input, missing tools, invalid
evidence or no enabled work. A warning stays visible. Off entries never
count as passed. An ordinary command must return 0 for success, 1 for
failure or another code for incomplete work. Wrap tools with other exit
conventions in a project script. A zero exit only proves command success.

## Trace consumers

```sh
stst verify --staged --impact
stst verify --quick --impact --json
stst verify --base HEAD --impact
```

Suppose `packages/core` removes `Receipt.total`. An unchanged caller in
`packages/ui` still reads `row.total` in `summary(row: Receipt)`. An
integrity block can include these lines before any project commands run.

```text
  Receipt.total in packages/ui/src/summary.ts:2 summary() (unchanged) | ui not run
  packages/core -> packages/middle (unchanged) | no declared check
  packages/core -> packages/middle -> packages/ui (unchanged) | ui not run
```

`--impact` explains the existing selection. It adds no commands or
exceptions. For staged runs the plan, manifests, project references and
TypeScript callers all come from the index. With no first commit, every
indexed path counts as new and there is no trusted contract comparison.
Review the original interface and call sites, then restore compatibility
or follow the [reviewed consumer plan](integrity.md#verify-intentional-contract-changes).

Every `verify --json` report includes `summary`. `summary.checks` counts
reported command rows by status. `incomplete` includes stale results.
`summary.project_commands` distinguishes a reported result from a staged
or blocked run. `summary.integrity` identifies the comparison and its base
when available. An empty `checks` object does not mean tests passed.

With `--impact`, inspect these additional fields.

| Field | Meaning |
| --- | --- |
| `impact.inputs` | Git changes plus paths supplied with `--changed`. With `--config`, only the supplied paths are available. `unmapped` lists inputs outside discovered packages. |
| `impact.selection` | Explains focused execution, widening for unknown inputs or contract checks, and stops before execution. |
| `impact.consumers` | One shortest path from each changed package to each reachable dependent. `via` labels workspace dependencies and TypeScript references. |
| `impact.usages` | Possible references to a changed field with path, location, function when known and the exact `discovery` arguments to look up helpers in the working tree. |
| `changed` | Whether Git reported changes to the consumer package or file. `null` means no comparison was available. |
| `checks` on each row | Outcomes for original declared inputs associated with the package or covering the file. An empty map means no matching declaration. A command can pass without exercising the code. |

Field tracing uses direct named imports, including aliases, and explicit
parameter or variable types. It matches relative paths and workspace names.
Package exports, re-exports, inferred types, dynamic keys, destructuring and
external consumers can hide uses. An empty result cannot establish safety.
`field_scan` distinguishes a search with zero matches from a run with no
field finding to trace. The optional search reads TypeScript sources when
there is a field finding. Unreadable evidence makes the run incomplete.

## Match a GitHub Actions job

Add this section to a plan that declares a blocking check for each
`run` step in the selected job. See the [complete plan](../stst.toml)
and [Rust workflow](../.github/workflows/ci.yml).

```toml
[ci]
workflow = ".github/workflows/ci.yml"
job = "rust"
```

Before starting any command, STST compares the job's argument lists and
working directories with checks at `error` severity. Each command must
match once on both sides. Order can differ. A warning, ratchet or disabled
check cannot satisfy a required step. A mismatch returns `incomplete`
with exit code 2. STST never executes commands from the YAML file.

Use one simple, unconditional command per step. Shell expressions,
quoted arguments, multiline scripts, defaults and conditional checks
are outside this comparison and block verification. STST skips `uses`
steps. It does not compare runners, environment variables or tool versions.
Run without `--changed` to execute the full local plan.

## Policies and evidence

| severity | Decision |
| --- | --- |
| error (default) | Exit 1 blocks the run |
| warn | Exit 1 records a warning and permits the run |
| off | Record off without starting the command |
| ratchet | Require a nonnegative integer baseline and a measured count |

For ratchet, use a separate ID for each package and rule. Exit 0 with
`{"count":2}` on stdout to report two violations. Keep the JSON within
64 KiB. A count above baseline fails. A smaller count produces a lower
`next_baseline` for review. A maintainer must commit the reduction.
This local comparison cannot authorize increases or enforce historical
minima. Protect the plan in review. Agents must never raise their limits.

Inspect `checks` by ID. A check includes its severity, input roots, program,
working directory, snapshot digest and status. Completed commands also
report exit code, elapsed milliseconds and whether the caller joined
another process. On failure, STST selects a short diagnostic from the
command output. Run the command directly for its full log. Use `--json`
for every finding and check result. Default timeout is 120000 ms.
Timeout stops the direct child.
Commands that start services must arrange their own cleanup.

The BLAKE3 digest covers the working directory, executable path and STST
version, check ID, plan path and contents, inherited environment, input
paths and bytes. Installed tool binaries, remote services and Git metadata
only participate if you declare their files. Directory traversal rejects
symbolic links. Keep the user home directory private. STST keeps lock
files and small receipts under `~/.stst/active`. Remove them only while
all instances are idle. Each new owner truncates the previous receipt.
Jobs limits apply per invocation, from 1 through 64.

## Persistent feedback

For a TypeScript leaf project with TypeScript installed locally, copy
[the example adapter](../examples/typescript-session.cjs) to your root.
Adjust the list of inputs to include every config and dependency source.

```toml
[checks.types]
command = ["node", "node_modules/typescript/bin/tsc", "--noEmit", "-p", "tsconfig.app.json"]
adapter = ["node", "typescript-session.cjs", "tsconfig.app.json"]
inputs = ["src", "tsconfig.json", "tsconfig.app.json", "package-lock.json", "typescript-session.cjs"]
```

Start `stst session types`. Send `run` followed by a newline after each edit.
Read one JSON line before sending the next request. EOF ends the session.
The exit code reflects the last response. Preserve each response during
TDD. Run `stst verify` separately for the final decision.

STST starts the adapter once in the configured directory. It sends JSON
lines with `id`, `check`, `snapshot` and `command`. Echo the numeric ID and
snapshot with `status` set to pass, fail or incomplete. Include count for
ratchet. Log to stderr. Missing or mismatched replies block verification.
A session requires explicit requests. Raw watch output cannot serve as a
reply. Validate the adapter against the normal command on your own fixtures.

## Acceptance

Run `cargo test --locked` and `cargo build --release --locked`.
Run `target/release/stst verify --json` in this checkout. Expect a full
pass for the Rust suite. [CLI tests](../tests/verification.rs) cover policy,
timeouts, stale inputs, scheduling, selection, sharing and session replies.

With Node installed, run `node benches/verification.cjs target/release/stst`
(use `target/release/stst.exe` on Windows). The benchmark starts two CLI
processes per pair. Round zero warms up. Five rounds reverse the order on
alternate runs. Each pair must execute the synthetic command twice with
sharing disabled and once with sharing enabled. The command waits 800 ms.
This benchmark measures duplicate work. It cannot predict test suite latency.

For a repository with a trusted root plan, prefer
`stst verify --base HEAD --json` to [check integrity](integrity.md) before
starting the configured commands. Use a pinned base commit in CI.

## Team policy and focused work

See [team policy](team-policy.md) for an ESLint or Oxlint plan alongside
STST. A focused request skips checks with unrelated inputs. Protect
intentional public shape changes with [consumer checks](integrity.md#verify-intentional-contract-changes).
