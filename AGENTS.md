# STST project constitution

STST is an open-source Rust CLI that helps people and coding agents keep
code easy to understand, change, and review. Turn recurring review problems
into local checks with concrete fixes. Focus on mistakes such as unsafe
types, broken module boundaries, and new exceptions to team rules.

Keep feedback fast on small edits and reliable on large codebases. Make
the core workflow usable from a terminal without a CI configuration.
Treat Git hooks, hosted runners, and CI parity as optional integrations.

Keep shared instructions here. `CLAUDE.md` imports this file. See `README.md`
for the current Rust CLI and verification commands. Check what the repository
actually provides before running a command.

## Leave touched code cleaner

- Read the affected code, its callers, and nearby tests first. Identify the
  behavior that must change and what must stay the same.
- Fix the cause. Reuse existing helpers and remove duplication in the code you
  touch when you can verify that behavior stays intact. Keep unrelated
  refactors, formatting, and dependency upgrades separate.
- Prefer a direct solution. Add an abstraction or dependency only when you can
  name the problem it solves and explain why the existing code falls short.
- Never weaken a test, disable a check, broaden an exclusion, or change the
  active rules just to make a failure disappear.

For example, when fixing validation, remove a repeated check in the same
function if tests cover both paths. Leave similar code in another module alone
unless the fix depends on changing both. Flag that cleanup separately.

## Design the Rust CLI

- Keep enforcement deterministic and in Rust. People and agents use the same
  CLI. Checks must work without a model, API key, hosted runner, or agent skill.
- Separate file and process access from rule evaluation. Pass explicit inputs
  to rules and render their results at the CLI boundary. Identical inputs and
  rules must produce the same findings in a stable order.
- Keep team, repository, and runner rules configurable. Make the active rules
  and their source visible. Keep project conventions out of the shared engine.
- Give each finding a stable rule ID, a location when available, the reason it
  failed, and a concrete next step. Report a missing tool or incomplete check
  explicitly. A skipped check cannot count as a pass.

## Prevent new violations

For each new rule, show a change it should reject and a similar change it
should accept. Add tests for both. When a recurring review issue becomes a
rule, include the smallest example that reproduces it.

Where existing violations need a baseline, track counts per package and rule.
Lower the baseline as violations are fixed. An increase requires explicit human
approval. Agents must never approve their own exceptions.

For example, renaming a file within a package can leave three exceptions at
three. Fixing one lowers the limit to two. Removing an exception for another
rule gives no credit toward this limit.

## Keep feedback fast and honest

- For staged checks, inspect the staged content. Test partial staging so an
  unstaged fix cannot hide a broken commit.
- Select affected packages for type checks, strict linting, and tests. Widen
  the scope when shared types, configuration, or dependencies change. A change
  to an exported type can break a caller in an untouched file.
- Avoid running the same check twice on identical inputs. Keep image builds
  and slow integration tests off the default commit path. Before adding work
  to a hook or paid CI job, measure the impact on a small edit and explain
  what failure the extra work catches.

## Verify before handing off

1. For a bug fix, reproduce the failure and add a focused regression test
   when possible. Verify the fix and the behavior that must stay unchanged.
2. Run the relevant local checks that exist. For instructions alone, verify
   file references, imports, and examples against the current repository.
3. Review the final diff for unrelated edits and private data. Use synthetic
   examples in public files. Keep internal code, identifiers, and logs out.
4. Report what changed, what passed, what failed, and anything you could not
   verify. State the scope of partial checks so reviewers know what remains.

## Checks for this repository

| Rule | Enforcement |
| --- | --- |
| Include compiled examples and embedded policy fixtures in the Rust check inputs. | `rust_snapshot_covers_compiled_examples_and_policy_fixtures` checks the files hashed by the repository plan. |
| Reuse bundled presets in the team example. | `context_and_staged_levels` checks the origin that the CLI reports for each bundled rule. |
| Format Rust code before submitting changes. | `cargo fmt --check` runs in `.github/workflows/ci.yml` alongside Clippy and the test suite. |
| Keep Rust test cases and match the CI commands locally. | `repository_policy_catches_missing_rust_cases_and_ci_steps` exercises both settings in `stst.toml`. |
