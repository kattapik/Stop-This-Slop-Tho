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
Repeat the architecture block for another
module. A scope such as `src/features/*` applies across matching features.
It does not isolate one feature from another. Only direct imports between
declared layers are checked. Other packages require explicit rules.

## Combine checks and rules

The same root `stst.toml` can also hold `[checks.team]` and other
verification commands. Use `command = ["stst", "lint", "src", "--config",
"stst.toml"]` in a team check with all policy and source files in its
inputs. The verification command runs declared checks only. Passing
`--config` explicitly selects the lint policy. Existing split setups
with a separate `policy.toml` continue to work.
