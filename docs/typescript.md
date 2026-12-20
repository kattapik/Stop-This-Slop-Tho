# Type checking and suppression budgets

Run from the repository root. Both commands are opt-in. Neither changes
`stst lint` or `stst check --staged`. Rust-only users need no compiler package.

## Choose a compiler

Install and lock Microsoft's [native preview](https://github.com/microsoft/typescript-go)
in the consuming project, or select an existing TypeScript installation.

```sh
npm install --save-dev --save-exact @typescript/native-preview
stst typecheck --project packages/api/tsconfig.json --json
stst typecheck --compiler tsc --project packages/web/tsconfig.json
stst typecheck --staged --project packages/api/tsconfig.json
```

If your repository already pins TypeScript 7, try `--compiler tsc` first.
Its native executable needs no separate preview package. The default is
`tsgo`. Set `--timeout-ms 300000` for a slow project (default 120000).
When wrapping this in verify, allow extra time in the outer check timeout.

STST runs the selected local npm entry with Node, otherwise it looks for
the named executable on PATH. It never installs tools or switches compilers.
Use a compiler supporting `--noCheck false` (TypeScript 5.6 or newer).
The command forces checking and disables JS emission. JSON carries compiler
diagnostics up to 64 KiB and a truncation flag. Exit 1 indicates compiler
diagnostics. Missing tools, timeouts and unreadable inputs exit 2.

## Persistent staged cache

Run `stst typecheck --staged --json` from the repository root. A normal
checkout keeps one private copy of the index under `.git/stst-index-v1/`.
The first run materializes tracked blobs. Subsequent runs compare Git object
IDs, verify cached bytes with BLAKE3, repair missing or damaged copies, and
remove deleted files. The JSON cache object reports persistent, reused and
written. Reuse still reads the cached files, so large binary assets cost I/O.

The compiler runs every time with incremental build info separated by
compiler and project. A lock serializes staged type checks on this copy.
If the index changes during the check the result is incomplete. After a
check finishes, removing this cache directory forces a cold rebuild. It
contains source copies, so keep it private. Linked worktrees with a .git
file use a temporary copy instead.

Staged checking requires regular tracked files and root-level installed
dependencies. It reads raw Git blobs without checkout filters. Workspace
symlinks in node_modules, absolute paths and references outside the checkout
can still resolve working-tree files. Use an isolated checkout with matching
dependencies for those layouts.

## Automatic package graph

Declare one check per project and list its own source inputs. Put
`stst` on PATH. For example, suppose the root package.json declares
`"workspaces": ["packages/*"]`. Both api and web depend on a local package
named `@example/shared` in their respective package.json files.

```toml
[checks.api_types]
command = ["stst", "typecheck", "--project", "packages/api/tsconfig.json"]
inputs = ["packages/api/src"]
share = true

[checks.web_types]
command = ["stst", "typecheck", "--project", "packages/web/tsconfig.json"]
inputs = ["packages/web/src"]
share = true
```

The verify command discovers package roots from check inputs, npm workspace
globs, pnpm-workspace.yaml and tsconfig.json project references. It follows
local dependencies, devDependencies, peerDependencies and optionalDependencies
transitively, including cycles. Each dependent check also hashes the inferred
inputs. A referenced project without its own check contributes its src folder
or its directory when src is absent. Shared root manifests, common lockfiles
and root tsconfig files participate in package checks. Inspect the direct
edges in `dependencies` and expanded check inputs with `stst verify --json`.

This package graph uses working-tree metadata. Keep explicit inputs for
cross-package imports without manifest edges, compiler aliases, nonstandard
configuration, generated declarations and sources outside inferred roots.
The graph applies to verify, including lint and test commands in its plan.
Direct staged type checking still runs the project you select.

Pass every changed path to `stst verify --changed packages/api/src/a.ts`.
A shared edit runs both consumers. Unknown paths widen the run. Run full
`stst verify` before merging. Use compiler incremental mode in tsconfig
where supported, with a distinct tsBuildInfoFile outside tracked inputs for
each project. Sharing coalesces concurrent runs only. Measure on your own
projects before adding compiler checks to a hook.

## Ratchet existing violations

Declare non-overlapping source roots in stst.toml. Start with empty tables
and inspect `stst baseline --json` for counts. A human reviews initial
limits and any later increase. For example, a reviewed plan might contain

```toml
[suppressions."packages/api/src"]
no-explicit-any = 2
"@ts-ignore" = 1

[suppressions."packages/web/src"]
"eslint-disable-next-line/no-console" = 1

[checks.debt]
command = ["stst", "baseline"]
inputs = ["packages/api/src", "packages/web/src", "stst.toml"]
```

Counts include active file-local STST findings and recognized suppression
comments. Multiple ESLint or Oxlint targets count separately. Unlisted rules
have zero allowance. Graph checks and compiler diagnostics are separate.
A change in either direction fails the read-only check. Run
`stst baseline --lower` to update only reduced numbers in the working plan.
Any increase prevents writing. Review and stage the result. The staged
command reads both policy and source from the index.

Run `stst integrity --staged --base HEAD` alongside `stst baseline --staged`
to reject new directives and unapproved policy changes. Use
`stst verify --base <trusted-commit>` in CI with a trusted plan.
Baseline alone trusts the selected configuration. It does not authenticate
reviewers or silence ordinary lint findings.
