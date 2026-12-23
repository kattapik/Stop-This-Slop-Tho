# Start with one rule

Suppose the team wants services to call its API client. The client itself
may use Axios. Put this in a root `stst.toml`.

```toml
[[rule]]
id = "team/http"
kind = "forbid-import"
from = "axios"
include = ["src/**/*.service.ts"]
severity = "error"
fix = "Call the feature API client."
```

`[[rule]]` starts a new entry. Repeat it for another rule. Each line assigns
a value to one setting. Quotes mark text. Square brackets around values
make a list. `**` matches zero or more directories. A single `*` stays in
one directory. Use forward slashes.

Run `stst lint src --config stst.toml`. An import from `axios` in
`src/orders.service.ts` fails. The same import in `src/orders.client.ts`
is outside the rule. Changing `error` to `warn` keeps the message and
lets the command succeed if there are no other errors.

## Share a rule and change it locally

Move the rule into `presets/services.toml`. Replace the root file with
the following text. The path in `extends` is relative to the file that
declares it. Rule globs still refer to the repository root.

```toml
extends = ["presets/services.toml"]

[[override]]
include = ["src/legacy/**"]
[override.levels]
"team/http" = "warn"

[[override]]
include = ["src/legacy/mock.service.ts"]
[override.levels]
"team/http" = "off"
```

`[override.levels]` groups settings under the latest override. It lasts
until the next header. Put root settings such as `extends` before any
headers. A project-wide `[levels]` table overrides rule severity.
Overrides apply after that table. The last matching override for a rule
wins. Put broad paths first and individual files last. Excluded files
stay excluded. Context omits disabled rules. Explain shows them.

Try the [complete example](../examples/stst.toml) from this repository.
These commands also work before the source files exist.

```sh
stst explain src/cart.service.ts --config examples/stst.toml
stst explain src/legacy/cart.service.ts --config examples/stst.toml
stst explain src/legacy/mock.service.ts --config examples/stst.toml
```

| File | team/http | Effect of importing Axios |
| --- | --- | --- |
| src/cart.service.ts | error | Blocks |
| src/legacy/cart.service.ts | warn | Reports a finding |
| src/legacy/mock.service.ts | off | No finding |

The loader visits parents in order, then the child. It reads a shared
ancestor once and rejects cycles and duplicate rule IDs. Later entries
replace earlier values with the same map key. `explain --json` includes
the defining file and the matching path override. Changes to an inherited
file invalidate lint results. Staged checks read every parent from the
index and recheck all sources when any parent changes. Keep shared files
inside the repository for staged checks. Put reviewed presets under
`.stst/` for protected verification. Arbitrarily named TOML files outside
that directory do not automatically get integrity protection.

## Describe a project without a framework preset

```toml
[[rule]]
id = "team/model"
kind = "require-extends"
include = ["src/**/*.dto.ts"]
from = "@/shared/validation"
symbol = "createValidatedDto"
```

A named class in scope must extend the result of the imported factory.
The optional `pattern` selects class names by regular expression. To check
the first argument's origin, add both `argument_from` and `argument_symbols`
as in the [schema example](../examples/presets/nestjs.toml). The matcher
follows a direct call or a local variable initializer. It does not prove
runtime validation or follow reassignments. A team that uses decorators
instead can replace that rule with the following.

```toml
[[rule]]
id = "team/field"
kind = "require-decorator"
target = "class-property"
include = ["src/**/*.dto.ts"]
from = "@/shared/validation"
symbol = "field"
```

See [team policy](team-policy.md) for other matchers. New policies can
use any local TOML filename. The old named presets remain bundled for
compatibility. Migrate a handwritten `zod-dto` kind to the schema example.

## Declare allowed dependencies

```toml
[[architecture]]
scope = "src/payment"

[architecture.layers]
domain = ["domain/**", "entities/**", "value-objects/**"]
data = ["data/**", "storage/**"]

[architecture.dependencies]
domain = []
data = ["domain"]
```

Each path starts under the scope. A single directory can still use
`domain = "domain/**"`. Use a nonempty list for several directories.
You can mix the two forms. Each directory must end in `/**`. Avoid
duplicates and nested roots, even within the same layer.

| Import inside `src/payment` | Result | Reason |
| --- | --- | --- |
| `entities/order.ts` imports `value-objects/money.ts` | Allowed | Both belong to domain |
| `entities/order.ts` imports `storage/db.ts` | Blocked | Domain cannot depend on data |
| `storage/db.ts` imports `domain/order.ts` | Allowed | Data can depend on domain |

Run `stst explain src/payment/entities/order.ts --config examples/stst.toml`
to see `architecture/src/payment/domain/data`. Adding more directories to
either layer keeps this rule ID. Name every layer in the dependency table.
Layouts inferred by `stst init` set `severity = "warn"` and
`production_only = true`. Handwritten layouts default to errors and include
tests. Review the inferred dependencies before enforcing them as errors.

Repeat the architecture block for another
module. A scope such as `src/features/*` applies across matching features.
It does not isolate one feature from another. Only direct imports between
declared layers are checked. Other packages require explicit rules.

## Protect feature boundaries

Start with [quality.toml](../examples/quality.toml). Replace `src/features`
with the directory whose immediate children represent features. The rule
works independently of layer names. Choose one policy for a given caller.

| Import from `src/features/orders/list.ts` | `public-entrypoint` | `isolate-features` |
| --- | --- | --- |
| `./internal/query` | Allow | Allow |
| `../billing` or `../billing/index.ts` | Allow | Block |
| `../billing/internal/query` | Block | Block |
| `../../shared/http` | Allow | Allow |

The public entry rule also protects private files from callers outside
the tree. Isolation applies only between siblings. To keep all sibling
features independent, replace the public entry rule with this one.

```toml
[[rule]]
id = "architecture/independent"
kind = "isolate-features"
from = "src/features"
severity = "error"
```

To detect circular dependencies, add this key to the root levels table.

```toml
[levels]
"architecture/no-cycles" = "warn"
```

Run `stst lint src --config policy.toml` with all participating directories.
A finding shows the import chain and points to the edge that closes it.
Use `error` to block. The default is off. This level applies to the entire
graph and cannot appear in a path override. A staged source edit with the
rule enabled scans the full Git index, including unchanged sources. For a
large project, consider a separate full lint check in CI.

The graph follows relative paths and configured aliases within the input.
It recognizes exact filenames, extensionless paths and directory indexes.
Imports, re-exports and literal dynamic imports count, including type-only
dependencies. Computed paths, CommonJS calls, package resolution and
TypeScript extension remapping are outside this check.

## Give an agent a working example

```toml
[[reference]]
scope = "src/features/**/*.test.ts"
example = "src/features/catalog/price.test.ts"
description = "Import the public API and check the real return value."
```

Run `stst context src/features/orders/fee.test.ts --config examples/quality.toml --json`.
Read the files named in `references` before editing. STST returns paths,
descriptions and policy origins. The team maintains the example files.
STST validates the path syntax without opening the file or enforcing its
contents. The example never points to itself. The first matching example
appears in lint fixes.

## Flag weak tests

The example enables two warnings for `.test.` and `.spec.` filenames and
files under `test`, `tests` or `__tests__`. Both rules inspect direct
`expect(value)` calls with `toBe`, `toEqual` or `toStrictEqual`.

| Kind | Warning | Better check |
| --- | --- | --- |
| `self-assertion` | `expect(fee(10)).toBe(fee(10))` | `expect(fee(10)).toBe(15)` |
| `mock-subject` | `const f = vi.fn(); expect(f()).toBe(15)` | Call the real subject with a mock dependency |

The first rule compares expression syntax after formatting. Repeated calls
can intentionally check stability. The second tracks local variables
initialized with `vi.fn()` or `jest.fn()`, including chained setup.
Interaction checks such as `expect(f).toHaveBeenCalled()` remain valid.
These checks do not execute the test or determine whether it covers every case.


## Combine checks and rules

The same root `stst.toml` can also hold `[checks.team]` and other
verification commands. Use `command = ["stst", "lint", "src", "--config",
"stst.toml"]` in a team check with all policy and source files in its
inputs. The verification command runs declared checks only. Passing
`--config` explicitly selects the lint policy. Existing split setups
with a separate `policy.toml` continue to work.

## Find a helper for a file

Run `stst context --utility --for src/reports/export.ts` from the project
root. Add a name or path after `--utility` to narrow the search. The caller
can be a new file. Add `--tests` for test helpers with a test caller.
Without `--for`, the search covers the project without checking access
from a particular file.

To name a preferred export, add a registry entry. Only the rule below
blocks an import. Removing the rule leaves the helper available for lookup.

```toml
[aliases]
"@/" = "src/"

[utilities.writer]
from = "@/files"
symbol = "writeRows"
description = "Write tabular exports with the team's escaping rules."
example = "src/orders/export.ts"

[[rule]]
id = "reports/use-writer"
kind = "forbid-import"
from = "raw-writer"
include = ["src/reports/**"]
utility = "writer"
severity = "error"
fix = "Use the shared writer for report exports."
```

If `src/files/index.ts` re-exports `encode` as `writeRows`, use the
public name shown by `stst context --utility writeRows --for src/reports/export.ts`.
The definition path may be private. The search checks local function
exports, configured aliases and applicable import restrictions. It cannot
verify external packages or every TypeScript resolution mode. An empty
result means STST found no verified route in the indexed sources.

The older `import` field holds free text. Keep it for documentation or
replace it with `from` and `symbol` for lookup. A registry entry alone
never requires a call. Use [custom checks](custom-rules.md) when the
decision needs more context than a declarative rule can inspect.

## Require a shared function

Put this policy in `stst.toml` to require a pagination helper in the same
directory as each caller. For a shared module across directories, use
the project's import alias in `from`.

```toml
[policy.pagination]
title = "Shared pagination"
description = "Keep page offsets consistent across list queries."
rules = { "reuse/page" = "error", "reuse/duplicate-logic" = "warn" }

[[rule]]
id = "reuse/page"
kind = "require-utility"
from = "./page"
symbol = "paginate"
pattern = '(^|\.)findMany$'
properties = ["skip", "take"]
```

Run `stst context --convention` to see the title, description, and levels.
Choose one place for each level. Repeating an ID in another group or
in `[levels]` is an error.

Run `stst verify` on a caller that builds its own options.

```ts
db.findMany({ skip: page * size - size, take: size })
```

```text
ERROR query.ts:1 [reuse/page]  Expected paginate at this call.
  Fix: Use paginate from ./page.
```

Use the approved import. A local alias is valid.

```ts
import { paginate as buildPage } from './page'
const options = buildPage(page, size)
db.findMany(options)
```

The rule checks the first argument at matching calls. It follows local
`const` bindings and checks the imported symbol and module. During
verification, STST follows simple synchronous wrappers across indexed
files. A wrapper may declare constants before its single return.
Branches, arbitrary mutations, and dynamic calls are outside this analysis.
The search stops after 16 wrapper steps or 128 module and symbol pairs
per export lookup. An unresolved wrapper cannot satisfy the rule. An object
with only `where` or `cursor` and `take` falls outside this example's
property set. Unknown factories and ambiguous spreads can fail the rule.
Omit `properties` to require the helper at every matching call.

The optional `reuse/duplicate-logic` warning compares arithmetic structure
with simple returns from exported functions in other files. Renamed
variables can match. For two variables and integer constants, STST also
compares the coefficients of `1`, `x`, `y`, and `x*y`. For example,
`(page - 1) * size` matches `page * size - size`. This heuristic cannot
prove equivalent behavior under JavaScript coercion or rounding.
Only an explicit policy can block verification for utility reuse.

### Find a function before you edit

Run `stst context --utility paginate` to search by name or path.
Use `stst context --utility function` to list up to 12 production functions.
Use `stst context --utility --tests` for test helpers and fixtures. The JSON
fields `consumers` and `test_consumers` count distinct production and test
importers separately. Test callers do not raise a production recommendation.
STST lists likely pure functions first, then ranks each group by
distinct importing files. Each row includes parameters, the definition
path, and one example importer when available. STST follows named
re-exports and `export *` through local barrels. It counts named and
default imports and static namespace member accesses. Type-only imports
and ambiguous star exports receive no credit.

`[likely pure]` indicates a single return built from parameters and numeric
literals, including simple object results. Calls, captured variables,
and writes disqualify a candidate. `[reuse]` marks a candidate imported
by at least two production files. The JSON fields are `pure_candidate` and
`recommended`. These are suggestions, not team policy.

STST reads source contents to invalidate changed entries. Utility lookup
caches the index in `.git/stst-context`, or in `.stst-cache` when there is
no Git directory. If the cache cannot be written, lookup uses the in-memory
index for that run. An explicit `lint --cache` still reports write failures.
Verification reads fresh sources. To repeat the scale test, run these
commands from this repository.

```sh
cargo test --locked --test workflow five_thousand_consumers -- --ignored
cargo build --release --locked
node benches/reuse.cjs target/release/stst
```

The benchmark times seven CLI runs per case on 5,005 generated TypeScript
files. It checks the import counts, cache hits, exit codes, and exact
findings. The empty-index case clears the STST index only. The operating
system may still cache source files.

Run `node benches/lookup.cjs target/release/stst` to compare global and
caller-specific searches on a small fixture. On Windows, append `.exe`
to the binary path. The script alternates the order of 30 warm runs per
mode and reports p50 and p95 wall time in milliseconds, including CLI
startup. Add `--codex` to send the synthetic text output to two read-only
Codex CLI sessions. Each session returns one import. The script checks
for the expected public name and alias. This is a smoke test of import
selection, not an estimate of completion rates on real tasks.
