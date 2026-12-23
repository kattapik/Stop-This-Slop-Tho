# Replay recorded events and measure them

`stst replay` runs one recorded sequence of events against the base and the
candidate. It reports the first event whose state is wrong. With `--measure`
it also checks latency and memory, but only for runs that did all the work.

## Try it

Use Rust, Git and Node.js 24 or later. On Windows append `.exe` to the
binary path.

```sh
cargo build --release --locked
node benches/replay-performance.cjs target/release/stst
```

The [demo](../benches/replay-performance.cjs) charges synthetic payments in
temporary SQLite files. The base adds the amount again on a retry.

| Ledger | Result |
| --- | --- |
| Base | First mismatch at event 2 of the retry recording and event 3 of the out-of-order recording |
| Fix | All events match, within the demo limits |
| Fix that pauses on 3 of 120 requests | Exit 1, `performance/p99` |
| Ledger that replies without charging | Exit 1, `replay/mismatch`, although it is the fastest |

## Configure a recording

A replay uses an existing [proof profile](proof.md#configure-a-check) for its
source paths. Put the runner and the recording under that profile's `support`.
Review and commit these settings separately from the fix.

```toml
[proof.payments]
runner = "node"
sources = ["src"]
tests = ["tests"]
support = ["package.json", "payments.cjs", "replay-payments.cjs", "replays"]

[replay.retry]
proof = "payments"
command = ["node", "replay-payments.cjs"]
fixture = "replays/retry.json"
```

Paths are relative to the profile's `cwd`. STST passes `fixture` as the last
argument. Files named in `command` are pinned, so do not name the code under
test there. Load it from the runner instead.

```json
{
  "version": 1,
  "initial": {"debits": []},
  "events": [
    {"seq": 1, "merchant": "alpha", "request": 1, "cents": 100, "action": "charge-lost-reply"},
    {"seq": 2, "merchant": "alpha", "request": 1, "cents": 100, "action": "charge"}
  ],
  "expected": [
    {"seq": 1, "state": {"outcome": "timeout", "balance_cents": 100}},
    {"seq": 2, "state": {"outcome": "duplicate", "balance_cents": 100}}
  ]
}
```

`events` hold the order to replay, with increasing `seq` values. The other
event fields belong to your project. `expected` needs one state per event.
STST removes `expected` from the copy that the runner reads. Use synthetic
data. A recording from production can contain personal information.

The runner prints one JSON object of at most 8 MiB and exits 0.

```json
{"observed":[{"seq":1,"state":{"outcome":"timeout","balance_cents":100}}]}
```

The [payment runner](../examples/replay-payments.cjs) is a complete example.

## Run it

```sh
stst replay retry
stst replay retry --staged --base HEAD --json
```

You can omit the name when the plan has one recording. `--staged` reads the
Git index, so an unstaged fix cannot hide a staged bug.

| Exit | Meaning |
| --- | --- |
| 0 | The candidate matches every expected state. The base may still show the old bug. |
| 1 | The candidate differs (`replay/mismatch`), exceeds a limit, or the change edits the runner or recording (`proof/support-changed`, before any run). |
| 2 | Evidence is missing. Examples are a skipped, repeated or reordered event, a crash, a timeout or files that changed during the run. |

`fixture.id` in the JSON is a hash of the recording. Two people with the same
ID replayed the same events.

## Add latency and memory limits

```toml
[replay.load.performance]
warmup_runs = 1
measured_runs = 3
max_p99_ns = 250_000_000
max_peak_rss_bytes = 536_870_912
```

```sh
stst replay load --measure --json
```

The recording needs at least 100 events and `measured_runs` at least 3. The
runner adds a `measurement` with one latency per event, in any order.

```json
{"observed":[],"measurement":{"samples_ns":[],"peak_rss_bytes":45000000,"runtime":"node v24"}}
```

- Each run is a new process on a new copy. The base and candidate take turns
  going first.
- Every run must match `expected`, including warmup. A fast wrong answer fails.
- Each measured run of the candidate must meet both limits. P99 is the
  nearest-rank value, so it is always a latency that occurred.
- Base numbers are for comparison and never fail the check.

The runner reports its own numbers, so review it like any other trusted file.
Results apply to one machine, one recording and one process. The demo limits
are loose on purpose. They say nothing about 0.01 ms latency or billions of
transactions. Those claims need their own experiment on the target system.
Keep measurement out of commit hooks, because other work on the machine
changes the result.
