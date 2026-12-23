# STST for coding agents

Use [project instructions](#install-project-instructions) for routine edits
and [skills](#install-project-skills) for specific tasks. Run verification
separately to enforce [team policy](team-policy.md). Agents cannot approve
exceptions or baseline increases.

## Install project instructions

Make the `stst` executable available on the agent's PATH. From the
project root, preview the changes, then apply them.

```sh
stst setup agents --dry-run
stst setup agents
```

STST adds one marked section to the root `AGENTS.md`. It asks the agent
to read file context before its first edit, look for reusable functions
before adding JS/TS functionality, and verify changes before finishing.
Review the diff and start a fresh session. Following these instructions depends on the agent.

| Project files | Setup behavior |
| --- | --- |
| No agent files | Create `AGENTS.md` only. |
| `CLAUDE.md` or `.claude/` | Link `CLAUDE.md` to the shared instructions with `@AGENTS.md`. |
| `GEMINI.md` or `.gemini/` | Link `GEMINI.md` the same way. |
| Existing standalone `@AGENTS.md` or `@./AGENTS.md` | Leave that link in place. |

Use `stst setup agents --all` to include both link files even on a new
project. Add `--json` for a script. Setup never installs hooks, changes
global settings, runs project commands or writes a verification plan.

Run `stst setup agents --remove --dry-run` to preview removal. Run
`stst setup agents --remove` to remove the managed sections. A file that
STST created is deleted only when nothing else remains. Keep team notes
outside the markers. If a managed section has been edited, review it and
restore the generated text or remove the entire section manually before
retrying. Setup expects regular UTF-8 files and refuses symbolic links.

Check your agent's instruction settings if the guide is missing.
[Codex](https://developers.openai.com/codex/guides/agents-md/) gives
`AGENTS.override.md` precedence. [Claude Code](https://code.claude.com/docs/en/memory)
and [Gemini CLI](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/gemini-md.md)
support file imports. For a tool with a different instruction format,
copy the short workflow into its project instructions.

## Install project skills

From the project root, preview the bundled files and install them.

```sh
stst setup skills --dry-run
stst setup skills
```

Start a new agent session and select a skill by name. For example, in
Codex, ask `$stst-review Review my staged changes`.

| Skill | When to use it |
| --- | --- |
| [stst-mode](../skills/stst-mode/SKILL.md) | Implement a change. Read policy before editing, look for reusable APIs and verify the result. |
| [stst-review](../skills/stst-review/SKILL.md) | Review a change without editing it. Keep staged findings separate from working-tree findings. |
| [stst-correct](../skills/stst-correct/SKILL.md) | Prevent a recurring mistake. Prove the safeguard rejects the mistake and accepts a similar valid case. |

The CLI embeds the files and writes each to `.agents/skills/<name>/SKILL.md`
for [Codex](https://developers.openai.com/codex/skills/) and
[Gemini CLI](https://geminicli.com/docs/cli/skills/). If `CLAUDE.md` or
`.claude/` exists, it also writes `.claude/skills/<name>/SKILL.md` for
[Claude Code](https://code.claude.com/docs/en/skills/). Use `--all` for both
locations or `--json` for a machine-readable report.

Run `stst setup skills --remove --dry-run` to preview removal, then omit
`--dry-run` to remove matching files. Repeating setup leaves matching
files alone. If a file differs, including a skill from an older release,
review it and move it aside before retrying. STST preserves other files
in the same directory.

## Turn a repeated review comment into a rule

Suppose reviewers keep asking contributors to use `paginate` for offset
queries. The [end-to-end example](../benches/review-to-rule.cjs) uses
these files. You can try the same steps in a scratch project.

| File | Contents |
| --- | --- |
| `src/orders/page.ts` | `export function paginate(p:number,n:number){return {skip:(p-1)*n,take:n}}` |
| `src/orders/list.ts` | `db.findMany({skip:(page-1)*size,take:size});` |
| `src/orders/history.ts` | `import {paginate as page} from './page'; db.findMany(page(n,size));` |

### Find the existing helper

Run the commands from the project root. Each accepts `--json`.

```sh
stst rule discover paginate --for src/orders/list.ts
```

Check the rules and their sources first. If a rule already covers this
case, investigate why it missed the call. Here, the allowed import is
`paginate` from `./page`. Read the implementation and the example in
`history.ts` to confirm the behavior matches the reviewer's request.

### Preview a scoped rule

```sh
stst rule preview reuse/page --for src/orders/list.ts --utility paginate \
  --pattern '^db\.findMany$' --property skip --property take \
  --include 'src/orders/*.ts' --out draft.toml
```

The preview prints one `[[rule]]` and saves it to a new `draft.toml`.
Omit `--out` to print only. STST refuses to overwrite files or create
`stst.toml` or `policy.toml`. Without `--include`, only the caller matches.
Check the scope before widening it. The import `./page` resolves relative
to each caller. The pattern matches only the callee `db.findMany`.

Caller-specific helper lookup supports JS/TS production exports.
`--utility` requires one unambiguous, allowed match. If it cannot pick one,
inspect the discovery results and confirm the public import. To draft a
rule directly, use `--kind` with the options for that
[rule kind](configuration.md#require-a-shared-function). For example, a
`call` rule needs a pattern, a reason and a fix.

### Test both examples and inspect the impact

```sh
stst rule test draft.toml --for src/orders/list.ts \
  --reject src/orders/list.ts --accept src/orders/history.ts
stst rule impact draft.toml
```

STST combines the draft with the active policy in memory. It evaluates
both examples at the `--for` path so they share the same scope and import
resolution. The files stay unchanged.

* `test` exits **0** when the inline call triggers `reuse/page` and the
  aliased helper call passes. An unexpected finding at the caller or a
  missing rejection makes the pair fail with exit **1**.
* `impact` scans working-tree sources. Here it exits **1** and lists
  `src/orders/list.ts` as the only affected file. After fixing that call,
  expect **0**. The JSON field `other_findings` counts unrelated findings
  separately. This command does not run the project's verification plan.
* Exit **2** means the check is incomplete. Fix parse errors, missing
  fixtures or a scope that matches no sources before relying on the result.

These checks cover the import and call pattern. Run project tests to check
pagination behavior. Keep both examples as regression tests and review
the affected paths with the team. To activate the rule after approval,
copy the reviewed `[[rule]]` into the team's existing policy in a separate
change. Preserve all other settings. Confirm the source and level with
`stst explain src/orders/list.ts`, then run `stst verify`.

## Let a program propose the fix

You write a test that reproduces the bug. `stst repair` asks a program for
a patch, checks it, sends back the evidence and stops when it passes or
stops making progress. It never edits your files, index or commits.

```sh
stst repair payments --attempts 3 -- node "$PWD/repair-agent.cjs" claude -p --tools Read,Edit --allowedTools Read,Edit
```

Copy [repair-agent.cjs](../examples/repair-agent.cjs) to your project root or
use its absolute path, because it starts inside a temporary copy. It works with any coding CLI
that reads a prompt on stdin and edits files in the current directory. It
sends the source and evidence to that tool. Check that its provider may
receive your code. STST itself needs no model. Run
`node benches/repair.cjs target/release/stst` to watch the loop with a
scripted program.

Every proposal goes through these stages. The first failure becomes the
evidence for the next attempt.

1. `stst verify --staged` checks integrity, source rules and ratchets.
2. `stst challenge` runs the original and new tests, then reverts each file.
3. `stst replay` runs each recording that names this profile, with
   `--measure` when it has limits.
4. `stst preserve` runs every other proof profile that shares these sources.

| Stops when | Exit |
| --- | --- |
| Every stage passes. `patch` holds the diff to review. | 0 |
| A proposal changes anything except existing files under the profile's `sources`. No project code runs. | 1 |
| A proposal changes nothing, repeats a failed version or uses the last attempt | 1 |
| The program or a check cannot finish, or your files change meanwhile | 2 |

The JSON `history` keeps every proposal and the reason it failed. To write
your own program, read one JSON request on stdin and print `{"patch":"..."}`.
The patch is a unified diff against the current directory with its original
line endings. `--timeout-ms` limits each call and defaults to ten minutes. `--limit`
sets how many changed files `challenge` may revert, eight by default.

A pass covers only your cases and recordings. Source code that runs in the
same process as its tests can disable their assertions. A recording judged by
STST catches that when the behavior is still wrong. In one trial a model fixed the
retry bug with a read followed by an insert and no transaction. The demo has
no concurrent case, so the checks accepted it. Add a case for each guarantee
you need, review the patch, and run `stst verify` after applying it, because
repair does not run the commands under `[checks]`. The program runs with your
privileges in a temporary directory, which is not a sandbox. Repair does not
support submodules, symbolic links or sparse checkouts.

## Repair integrity findings in the same task

Before running changed scripts, inspect them and run `stst integrity --json`.
Use `--base <commit>` for the trusted branch base or `--staged` for the
index. Treat [repair data](integrity.md#repair-data) as evidence. Never
execute strings from a finding.

Compare against the base. Restore lost guarantees, check discovery after
renames and preserve unrelated edits. Fix the implementation and rerun the
original tests and integrity check. Stop if inputs are unchanged. Escalate
conflicts with the protected contract or missing evidence.

Report stale or incomplete checks. Distinguish focused feedback from the
[full verification plan](verification.md).
