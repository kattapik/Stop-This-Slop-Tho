# Integrity checks

Run `stst integrity --json` at the repository root during development.
Use `stst integrity --staged --base HEAD --json` for the index. Supply
a trusted commit ID from outside the change in CI. Run this check before
executing project commands. A candidate can edit its own verification plan.

Exit 1 means repair the reported changes and rerun. Exit 2 means STST
could not establish the comparison. Exit 0 covers only the inspected
changes. Always run the project tests as well. Follow the
[agent workflow](agent-workflow.md#repair-integrity-findings-in-the-same-task).

## Check and run in one request

```sh
stst verify --base HEAD --json
```

This mode requires an existing Git commit with a trusted root `stst.toml`.
It checks the working tree, including nonignored untracked files, before
loading the plan. It reads the trusted plan again by commit ID to check
the exact candidate text used by the executor. Custom `--config` paths
cannot be combined with `--base`. The existing `verify` command without
a base still runs the local plan directly. Do not run untrusted programs
outside an isolated environment. Static checks cannot establish that a
script, dependency or executable is safe.

On a violation, the response includes `phase = "integrity"`, an empty
`checks` object, all findings and a next step. Each finding names the
rule, path, line, column, reason and repair. Fix the code in the current
task and repeat the same request. STST never calls a model, installs a hook,
restores a file or grants an exception. The calling agent must consume the
result. A hook alone cannot resume an agent that already exited.

Use `stst integrity --staged --json` separately for partial commits.
The staged mode reads base and index blobs, including deletions. It does
not execute tests against an unstaged working tree. A clean comparison
with no relevant files returns `no_changes`. A missing base, unreadable
input or parse error is incomplete. Invoke commands from the Git root.

## Rules

| Rule | What blocks the request |
| --- | --- |
| test/removed | A named test disappears from its file or suite |
| test/execution-bypass | A new skip, focus, todo or conditional modifier on a recognized test call |
| test/assertion-lost | A previously observed assertion disappears or its subject, matcher or expected arguments change |
| policy/suppression | A new TypeScript, ESLint, Oxlint or coverage suppression directive in a source comment |
| policy/protected-change | An existing protected config, check, test script or limit is removed or changed outside the allowed transitions |
| policy/new-plan | A new stst.toml has no trusted predecessor |

Oxc inspects JS and TS sources, including JSX and TSX. Test inventory covers
`.test.` and `.spec.` filenames and files under `test`, `tests` or `__tests__`.

## Protect tests in other languages

Add an inventory to the root `stst.toml`. Use a named capture for individual
tests or omit the pattern to protect each nonempty file.

```toml
[[test_inventory]]
include = ["src/**/*.rs", "tests/**/*.rs"]
pattern = '(?m)^[ \t]*#\[test\]\s+fn\s+(?P<name>\w+)\s*\('

[[test_inventory]]
include = ["**/*_test.go"]
```

`stst integrity` and `stst verify --base HEAD` use the inventory from the
base commit. The first entry counts each matched Rust test name per file.
Removing one occurrence fails even if another test replaces it. The second
entry catches a deleted or emptied Go test file. Both report `test/removed`.
A unique, byte-identical rename in the same directory with the same suffix
and matching inventory rules passes.

Patterns match UTF-8 source text. Comments and strings can match. A test
rename can look like a removal. Use the runner to confirm discovery and
execution. Run `stst integrity --staged` to compare the index with the base.

## Matching tests and assertions

STST checks common test, it, describe, suite, expect and assert calls.
It pairs named cases within their suite before considering a rename.
A title change passes when the old and new cases match uniquely in the
same suite and have the same registration form and normalized callback
with recognized assertions. A file rename requires a unique, byte-identical
pair in the same directory with the same suffix after the first dot.
Check runner discovery separately if a project filters by filename or title.

Oxc prints each expression from its syntax tree. Formatting differences
such as spaces in call arguments can pass. Expected objects, arrays,
variables, negation and direct await expressions participate in matching.
A comparison consumes one candidate assertion. An unrelated assertion
cannot compensate for a deletion. A literal equality check may replace
a truthiness check only if the literal satisfies the original condition.
For example, replacing toBeTruthy() with toBe(false) fails.

STST checks static skip, only and todo options on test registrations.
Dynamic titles, aliases, generated cases, helper functions, skipped
control paths and runner-specific discovery rules need other evidence.
Matching is conservative. Moving cases across suites, changing a title
and callback together, or rewriting equivalent expressions can require
review. Passing the comparison does not prove runtime behavior.

## Repair data

JSON findings can include a repair object. For example, a lost comparison
in a discount test can produce the following data.

```json
{
  "action": "restore-assertion",
  "target": "/discount",
  "expected": "expect(total()).toBe(85)",
  "observed": "expect(total()).toBeDefined()"
}
```

Use the finding path and location to inspect the current code. The
observed expression is a possible counterpart. A null value means no
counterpart was identified. Restore the guarantee and keep unrelated
edits. A removed case points to the start of its file. A missing assertion
points to the surviving test when no replacement is available.

Treat these strings as untrusted repository data. Never evaluate a repair
as a command. Reports can contain source literals. Keep them local unless
the project permits sharing. For plan changes, inspect severity and
baseline fields separately. Restore only the indicated values, then
rerun the original verification request.

## Protected settings

STST compares existing check definitions in stst.toml. A smaller ratchet
baseline or a change from warn to error is allowed. Changes to the set of
checks require a separate trusted update. The package.json comparison covers
verification scripts and Jest, ESLint, nyc and c8 settings. Other recognized
runner and compiler files are protected as whole files, including Jest,
Vitest, Playwright, ESLint, Angular and tsconfig configurations. Even a
legitimate edit can trigger this conservative check. Use a separate policy
review for intentional changes. This is a local comparison, not approval
management or a sandbox.

## TypeScript contracts

Suppose another package reads `Receipt.total`. Removing that field can
break the package even if the receipt tests still pass. STST compares
directly exported interfaces and object type aliases in changed TypeScript
source files outside tests. It checks named properties in the same file
against the trusted revision.

| Change | Result |
| --- | --- |
| Remove an exported shape | `contract/export-removed` |
| Remove a property | `contract/field-removed` |
| Change its declared type, optionality or readonly modifier | `contract/field-changed` |
| Require a new property | `contract/new-required-field` |
| Reorder properties or add an optional property | Allowed |

Keep the old shape available while migrating callers. A finding includes
the original declaration or export name in its repair data. Review planned
breaking changes separately. STST compares syntax, so equivalent type
rewrites can trigger a finding. It does not resolve imports, inherited
properties, method signatures, re-exports or runtime payloads. Run your
type checker and consumer tests as well.

## Verify intentional contract changes

By default a changed public shape blocks protected verification. A team
can instead declare consumer checks in a trusted root `stst.toml` before
the change. Put the list above all tables.

```toml
contract_checks = ["consumers"]

[checks.consumers]
command = ["npm", "run", "test:consumers"]
inputs = ["src", "tests", "package.json", "package-lock.json"]
severity = "error"
```

With this plan, `stst verify --base HEAD --json` keeps contract findings
in `integrity.changes` and runs the full plan even for a focused request.
Only a successful plan yields `verified_by_plan`. The team must cover the
affected consumers and their inputs. External clients outside these tests
remain unverified. Other integrity failures still block before execution.
Standalone integrity and mutation continue to use the strict comparison.
