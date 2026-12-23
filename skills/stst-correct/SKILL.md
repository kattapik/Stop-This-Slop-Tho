---
name: stst-correct
description: Use when asked to prevent a recurring code review mistake in an STST project or turn a known failure into a repeatable check. Choose the narrowest safeguard and prove it catches the mistake.
---

Work from the project root. Before editing, read `stst context <file>`, `stst explain <file>` and `stst context --checks`. Use `stst rule discover [helper] --for <file>` to find existing coverage. If a rule missed the case, report its ID, source and level and investigate the gap.

Prefer a type, API boundary or scoped setting. For JS/TS reuse, confirm the public import and behavior against a real caller. Resolve ambiguous matches before proceeding. Use a behavioral check when syntax cannot distinguish the cases. Leave intent-dependent decisions to reviewers.

For a requested policy change, keep the active policy intact. Start with one caller and confirm imports in each directory before widening scope.

```sh
stst rule preview reuse/page --for src/orders/list.ts --utility paginate --pattern '^db\.findMany$' --property skip --property take --out draft.toml
stst rule test draft.toml --for src/orders/list.ts --reject bad.txt --accept good.txt --json
stst rule impact draft.toml --json
```

Save minimal synthetic examples of the mistake and a valid alternative for regression coverage. Present the draft, evidence for both cases, affected paths, fixes and uncovered variants for human review. Leave activation to a separate human decision.

Review configured commands before running `stst verify`. Report integrity blocks and incomplete checks separately. Never switch the trusted base, weaken a check or approve a baseline increase to pass.
