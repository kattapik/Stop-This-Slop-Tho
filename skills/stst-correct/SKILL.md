---
name: stst-correct
description: Use when asked to prevent a recurring code review mistake in an STST project or turn a known failure into a repeatable check. Choose the narrowest safeguard and prove it catches the mistake.
---

1. Find a real occurrence and a similar valid case. State what must remain possible. Run `stst context <file>` before editing each affected source file and inspect `stst explain <file>` for current coverage.
2. Prefer a public API, module boundary or type that prevents the mistake. Check the compiler, existing linter, tests and `stst context --checks` before adding a rule. For duplicate JS/TS helpers, inspect `stst context --utility --for <file>` and compare behavior.
3. If asked to change policy, reuse an existing scoped setting first. For a single syntax pattern, use a scoped TOML rule with a stable ID, reason and concrete replacement. Validate with `stst rules --config <policy>` and `stst lint <path> --config <policy>` on JS/TS fixtures. Use a behavioral test when syntax cannot distinguish the cases.
4. Demonstrate that the bad case fails for the intended reason and the valid case passes under the same settings. Keep regression coverage. A missing tool or invalid configuration proves neither case.
5. Review configured commands before running `stst verify`. If integrity rejects a policy or plan change, report it for separate human review. Never switch the trusted base, weaken a test or approve a baseline increase to get a pass.

Report the original mistake, safeguard, evidence for both cases and any uncovered variants. If the distinction depends on intent, document the ambiguity and avoid a blocking rule.
