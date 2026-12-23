# Compare a fix with the original behavior

A change can make the current test suite pass by changing an expected value
along with the implementation. `stst preserve` runs the original cases
against the new code. `stst prove` also checks that each new case catches
a failure on the base and passes on the candidate.

## Try it in a disposable repository

From the STST checkout, use Rust, Git and Node.js 24 or later. On Windows
append `.exe` to the binary path.

```sh
cargo build --release --locked
node benches/auto-proof.cjs target/release/stst
node benches/challenge.cjs target/release/stst
node benches/proof.cjs target/release/stst
node benches/review-to-rule.cjs target/release/stst
```

Run `node benches/python-proof.cjs target/release/stst` with Python and
pytest installed. Run `cargo test --locked --test cargo_proof` for the
Rust integration test example.

The [shipping example](../benches/proof.cjs) starts with free shipping
above 500. A new case expects free shipping **at** 500. The example changes
`>` to `>=`, then tries broken fixes, a rewritten expected fee, a partial
commit and a skipped test. It asserts the status and evidence returned by
the CLI. The [policy example](../benches/review-to-rule.cjs) discovers
a shared helper, tests a draft rule and measures its impact. Then it
runs STST as the subject of the tests. Replacing the original rule loses
an existing guarantee. Adding the draft alongside it preserves two old
cases and fixes one new case. Both examples use temporary Git repositories.

## Configure a check

Start with a passing suite. In a new project, run `stst init --dry-run`
and then `stst init` with the checks section selected. For a project
that already has `stst.toml`, use the following commands.

```sh
stst init --proof --dry-run
stst init --proof
stst context --checks
```

The upgrade appends missing profiles and leaves existing settings and
comments intact. Repeating it does not replace an existing profile.
Review the paths and commit the plan separately before the bug fix.
STST embeds the adapters. Setup never downloads packages, runs project
commands or commits changes. A `configured` entry in the JSON `runners`
array means discovery found a matching layout. Run `stst preserve` on
the committed baseline to confirm that the dependencies and cases work.

| Runner | What discovery looks for | What runs during proof |
| --- | --- | --- |
| `node` | JS files ending in `.test` or `.spec` before `.js`, `.mjs` or `.cjs`, with a `node:test` import or require | Node.js 24+ with the [bundled adapter](../examples/node-proof.cjs) |
| `unittest` | Python test modules using `unittest.TestCase` | The [Python adapter](../examples/python-proof.py) with `src/` on the import path |
| `pytest` | Python tests with an explicit pytest import or project declaration | The same adapter with pytest installed in the active Python environment |
| `cargo` | A root package with Rust source in `src/` and integration targets in `tests/` | Cargo integration targets in offline mode. Local dependencies must be available. Inline unit tests and doctests remain part of ordinary Cargo verification. |

For Node and Python, place the suite under `test/`, `tests/`, `__tests__/`
or `spec/`. STST first looks for `src/`, `lib/` or `app/`. It can also
identify simple flat layouts, Python packages and scripts. Node workspace
profiles use names such as `packages/shop.node`. Select a specific suite
with `stst challenge packages/shop.node` when several profiles exist.
Review each package's declared inputs, especially for cross-package imports.
The comparison copies only those inputs. It does not install dependencies
or copy `node_modules`. The adapters reject skipped cases and incomplete
discovery. A build failure or a panic without a recognized assertion cannot
serve as proof of the original bug.

For instance, a standalone Node suite can use this profile.

```toml
[proof.node]
runner = "node"
sources = ["src"]
tests = ["tests"]
support = ["package.json"]
```

Paths in a profile are relative to its optional `cwd`, which defaults
to the repository root. List only existing support files. Existing
command-based proof checks continue to work. For example, to use your own
copy of the Node adapter with a check named `shipping`, configure it directly.

```toml
[checks.shipping]
command = ["node", "node-proof.cjs", "tests"]
inputs = ["src", "tests", "node-proof.cjs"]
proof_sources = ["src"]
proof_tests = ["tests"]
```

* Use explicit repository-relative files or directories under `inputs`.
  Keep source and test roots separate. Each group needs original files.
  Test-only fixtures that must follow the suite belong under `proof_tests`.
* Keep the runner, its dependencies and fixed fixtures outside both groups.
  STST compares support files byte for byte, in the form that Git stores
  them, so a CRLF checkout of an LF file counts as unchanged. It also pins local files named directly in the command relative to `cwd`.
  Pass a test directory when adding or changing test files.
* Use a blocking check with the default severity, `error`. Run
  `stst context --checks` to see the local commands. The comparison uses
  the plan from the specified commit. If that plan has only one eligible
  check, you can omit its name. A missing or ambiguous selection exits 2.

After the change, run the command that fits the work from the Git root.

```sh
stst preserve shipping
stst prove shipping --base HEAD --json
stst prove shipping --staged --base HEAD
```

The default base is `HEAD`. To check an already committed fix, specify the
commit from before the fix. The default candidate contains tracked and
non-ignored untracked files in the working tree. `--staged` uses the Git
index, excluding intent-to-add placeholders. Both proof commands execute
the test command, including in staged mode. Use `stst verify --staged`
for static verification without running project commands.

## Read the results

The first two rows apply to both commands. The last two apply to `prove`.
STST stops when it lacks the evidence needed to continue. Identical
inputs can reuse the result of an earlier trial in the same request.

| JSON trial | Implementation | Tests | Required result |
| --- | --- | --- | --- |
| `original` | Base | Base | At least one case, all passing |
| `preserved` | Candidate | Base | Same IDs, all passing |
| `before_fix` | Base | Candidate | All original IDs still pass, every new ID fails |
| `after_fix` | Candidate | Candidate | Same IDs as `before_fix`, all passing |

Exit **0** covers only the selected suite and its declared inputs. Run
`stst verify` for the full project. Exit **1** indicates a violation such
as a lost behavior, a new case that already passed, a failing fix, a
changed runner or a blocked integrity check. Exit **2** indicates incomplete
evidence, including a failing baseline, missing case IDs, a missing tool,
a timeout or inputs that changed during execution. Inspect `rule`,
`reason`, `next` and the failed IDs under `trials` before retrying.
An integrity finding can stop the request before any trial starts.

## Challenge a multi-file fix

```sh
stst challenge --base HEAD
stst challenge --staged --limit 12 --json
```

This command includes the four `prove` trials. After they pass, STST
restores one changed source file at a time in a temporary copy of the
candidate and runs the updated tests. It removes a file that was added
and restores a file that was deleted. For a single changed source file
it can reuse `before_fix`. It never edits the checkout or the Git index.

| Per-file result | What the reviewer learns |
| --- | --- |
| `witnessed` | At least one new regression case failed when this file was rolled back. `witnesses` lists those cases. |
| `unproven` | All new cases still passed. Inspect the edit and decide whether to split it out or add a case. Exit 1. |
| `incomplete` | The rollback broke the build, the runner failed, case IDs changed or the file limit was reached. Exit 2. |

The default limit is eight files. A partial comparison never passes.
Check `outside_inputs` for changes beyond this suite. Evidence applies
to each file as a whole. It cannot show that every line was necessary,
that a refactor is useless, or that the tests cover every requirement.

The [SQLite example](../benches/challenge.cjs) submits 2,048 distinct
payments four times each. One attempted fix preserves the total while
still updating the row on every retry. The test checks both the total
and SQLite's row change count. Once that fix passes, rolling back
`ledger.cjs` brings back the bug. Rolling back `receipt.cjs` leaves the
new case green. The example measures logical writes, without making
claims about latency or throughput.

## Check payment money under retries and concurrency

```sh
node benches/transactions.cjs target/release/stst
```

The [payment example](../benches/transactions.cjs) creates a temporary
Git repository. Its ledger adds the amount again when a request repeats.
[`runScenario`](../examples/payments.cjs) replays events and reports, per
merchant and after each event, the outcome, the balance in integer cents,
the debit count and the writes. The balance is the sum of that merchant's
debits. A write is any insert, update or delete of a debit row.

The base suite already checks that two merchants can reuse request number
1. Each new case uses its own SQLite file and names the merchant and
request in its ID.

| New case | What it requires |
| --- | --- |
| A retry after a lost reply | The first request committed and the caller saw `timeout`. The retry leaves 100 cents, one debit and one write. A second merchant is still charged. |
| Two connections at once | Two worker threads send the same request after both have connected. The result is one charge and one `duplicate`. |
| A changed amount | The same request number with 250 cents is `rejected` and the balance stays 100. |

`stst prove` fails all three on the base. It rejects a fix whose balance is
right but which rewrites the debit row on each retry (exit 1). A charge
that cannot get a database lock ends as incomplete (exit 2), and the
correct fix passes (exit 0). The bench output shows the merchant alpha,
request 1 amounts behind the retry case. The `prove` report itself lists
case IDs, not amounts.

The concurrent case releases both workers together, but the operating
system decides how their statements interleave. A pass does not rule out
every race, such as code that reads and then writes without a transaction.
The case also says nothing about crashes in the middle of a charge, several
database servers, network calls to a payment provider or load. These money
rules belong to the example. Define your team's own rules and cases.

## Connect another runner

For an unsupported framework such as Jest, Vitest or Go, keep the
ordinary project command. To register a case-reporting adapter for any
language, provide its command and input groups. This example assumes
you have already written `tools/report.py` for your project's tests.

```sh
stst init --proof --check api --source src --tests tests --input tools/report.py -- python -B tools/report.py
```

Repeat `--source`, `--tests` and `--input` for additional paths. Place
`--dry-run` and `--json` before the `--` separator. In a new plan this also
creates a normal check. In an existing plan it appends only the profile.

Use a trusted executable that reports every executed case exactly once.
Write one UTF-8 JSON object to stdout, at most 64 KiB. Send diagnostics
to stderr. A report with a failed case looks like this.

```json
{"passed":["shipping > below","shipping > above"],"failed":["shipping > threshold"]}
```

Use stable, unique, nonblank names. Exit 0 when all pass, 1 for a
reported assertion failure and 2 for incomplete execution. Do not report
an infrastructure error, skipped test or crash as an assertion failure.
The Node adapter discovers `*.test.*` and `*.spec.*` files with `.js`,
`.cjs` or `.mjs` extensions. It uses the relative path, suite names and
case name as the ID, and accepts only assertion failures as evidence.

Each trial receives regular files in a fresh temporary directory. Only
declared inputs are copied. Git metadata, executable bits and installed
dependencies are not supplied automatically. Use an installed interpreter
and a self-contained suite. The temporary directory **is not a sandbox**.
Project code inherits your environment and privileges. Review the runner,
the candidate and external dependencies before executing them. STST trusts
the runner's report and cannot guarantee behavior outside the cases it ran.
