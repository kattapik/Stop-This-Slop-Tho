# STST

Turn recurring review mistakes into fast local Rust checks with concrete
fixes. Keep the CLI usable without CI, hooks, hosted services or a model.
Keep project conventions in configuration and rule evaluation independent
of file access, process execution and presentation.

- Read callers and nearby tests before editing. Fix the cause, reuse existing
  helpers and keep unrelated cleanup separate. Justify new dependencies.
- Reproduce bugs. Cover the smallest failing example and a similar valid
  case for each new rule. Check partial staging when changing Git behavior.
- Never weaken tests, rules or coverage to pass. Ratchet down fixed debt.
  Only a human may approve an exception or a baseline increase.
- Keep heavy work off the default commit path. Before adding a hook or paid
  CI step, measure a small edit and identify the failure it catches.
- Run the relevant checks in [README.md](README.md#contributing). Verify
  changed instructions, imports and examples. Review the diff for unrelated
  edits and private data. Use synthetic public examples.
- Report what changed, what passed, what failed and what remains unverified.
  Distinguish focused results from a full run.
