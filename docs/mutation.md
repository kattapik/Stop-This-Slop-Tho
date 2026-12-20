# Can your tests catch a bug?

A shop offers free shipping from 500. Tests for 100 and 600 pass with
both `amount >= 500` and `amount > 500`. A test for exactly 500 catches
the difference. STST changes one operator at a time in temporary copies
and reports which changes the tests missed.

## Configure a focused check

Put the command and files in a reviewed `stst.toml` in the base commit.
Use a small, self-contained suite. The following example uses Node.js.

```toml
jobs = 2

[checks.shipping]
command = ["node", "probe.cjs"]
inputs = ["shipping.js", "probe.cjs", "cases.json"]
mutate = ["shipping.js"]
```

The command runs once against the original files. It must print one JSON
object on stdout, up to 64 KiB. Write logs to stderr. Use unique, stable
test IDs and include each test exactly once.

```json
{"passed":["amount-100","amount-600"],"failed":["amount-500"]}
```

Exit 0 when all tests pass and 1 for failed assertions. Use another exit
code for infrastructure failures. Report skipped or missing tests as an
incomplete run. A project can translate its own runner's results into this
format. STST trusts the command to execute the tests and report honestly.
Every trial gets only the declared files in a fresh directory. Provide
the runtime and dependencies separately. Use relative imports within
the copy. Only run trusted code. Temporary directories provide no security
isolation.

## Run after editing the implementation or test inputs

```sh
stst mutate shipping --base HEAD --limit 8 --json
```

STST checks integrity first. The original tests must pass. It then tries
`>=` ? `>`, `<=` ? `<`, `===` ? `!==` and `+` ? `-` on changed operator
lines in the configured JavaScript or TypeScript files. An edit to another
declared input expands the search to all target lines. Operators with
intervening comments can be skipped. The command runs up to `jobs` trials
at a time. Regular `verify` never launches mutation trials.

| Exit | Meaning | Next step |
| --- | --- | --- |
| 0 | Every selected fault caused a reported test failure. | Continue normal verification. |
| 1 | Integrity failed or a fault survived. | Read the finding or the surviving operator and add a distinguishing case where possible. |
| 2 | Evidence is incomplete. | Check the original run, test IDs, input changes, timeout and omitted count. Raise the limit if necessary. |

The default limit is eight. An empty selection or an unfinished set cannot
pass. Some replacements have identical behavior for all legal inputs.
Review these cases before changing tests. A pass covers only the operators
tried. Use the project's broader test suite for other behavior.

## Reproduce the example

Build with `cargo build --release --locked`. Run
`node benches/shipping.cjs target/release/stst --local` with Git and Node
installed. On Windows use `target/release/stst.exe`. The script creates
a temporary Git repository, checks the missing field and weak suite, then
adds the boundary case and times both commands. Omitting `--local` sends
a synthetic task to Codex CLI twice and may incur usage charges. Add
`--reverse` to swap the order of the two prompts.

## Stop early during development

Add `--fail-fast` to stop after the first batch with a surviving fault
or invalid evidence. Batch size follows `jobs`. Any omitted work still
makes the result incomplete. Run without the flag for a full report.
