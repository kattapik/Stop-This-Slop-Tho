---
name: stst-mode
description: Use when implementing a feature, fixing a bug or refactoring code in a project that uses STST. Check file policy, reuse existing APIs and verify the change. For review-only requests use stst-review.
---

Use the project's STST executable from the repository root.

1. Before editing each source file, read `stst context <file>`, its examples, callers and nearby tests. Use `stst explain <file>` for unclear levels.
2. Before adding JS/TS behavior, run `stst context --utility --for <file>`. Narrow by name or add `--tests` for test helpers. Verify the public import, signature and behavior at a real caller. Search nearby code if no match fits.
3. Preserve unrelated edits. Cover the failure and a similar valid case. For recurring mistakes, use `stst-correct` and leave policy activation to human review.
4. Inspect `stst context --checks` and referenced scripts before executing project code, including staged proof runs. Pin the agreed base with `--base <commit>` when supplied. Run focused tests, then `stst verify`.
5. With a proof profile, use `stst preserve <check>` for refactors, `stst prove <check>` for new regression cases or `stst challenge <check>` for multi-file fixes. Report uncovered edits and paths outside the suite. Lack of evidence alone is no reason to delete an edit.

Fix the cause and rerun affected checks when inputs change. Never weaken tests, suppress findings or raise baselines to pass. Report behavior changes, focused and full results separately, failures, missing tools and untrusted or incomplete checks.
