---
name: stst-mode
description: Use when implementing a feature, fixing a bug or refactoring code in a project that uses STST. Check file policy, reuse existing APIs and verify the change. For review-only requests use stst-review.
---

Work from the project root. Use the project's STST executable and read its text output.

1. Before the first edit to each source file, run `stst context <file>` with its repository-relative path. Read the referenced example, callers and nearby tests. Use `stst explain <file>` if the effective rule is unclear.
2. Before adding JS/TS behavior, run `stst context --utility --for <file>`. Narrow a long list with `stst context --utility <name> --for <file>`. Add `--tests` for test helpers. Check the candidate's signature, behavior and public import path. If none fits, search nearby code before writing a new helper.
3. Make the smallest change that satisfies the request. Cover the failure and a nearby valid case. Preserve unrelated edits.
4. Inspect `stst context --checks` and the scripts it references before running trusted commands. Run focused tests, then `stst verify`. For a branch with a supplied trusted base, use `stst verify --base <commit>`.
5. Fix the cause of a finding and rerun the affected check. Never weaken tests, add suppressions or raise baselines to pass. If a tool is missing, a command is untrusted or verification is incomplete, report the gap. Stop retrying identical inputs.

Report the behavior changed, checks run and remaining failures. Distinguish a focused run from full verification.
