// Node 24+, file-backed SQLite, synthetic payments. Limits are for this demo only.
const assert = require("node:assert/strict");
const { exe, fs, path, root, run, write } = require("./fixture.cjs");
const git = (...args) => run("git", ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args]);

const insert = "INSERT INTO debits(merchant, request, cents) VALUES (?, ?, ?) ON CONFLICT(merchant, request)";
const buggy = `module.exports = db => (merchant, request, cents) => {
  db.prepare("${insert} DO UPDATE SET cents = debits.cents + excluded.cents").run(merchant, request, cents);
  return "charged";
};
`;
const fixed = `module.exports = db => (merchant, request, cents) => {
  if (db.prepare("${insert} DO NOTHING").run(merchant, request, cents).changes) return "charged";
  const row = db.prepare("SELECT cents FROM debits WHERE merchant = ? AND request = ?").get(merchant, request);
  return row.cents === cents ? "duplicate" : "rejected";
};
`;
const charge = fixed.replace("module.exports = ", "const charge = ");
// Correct, with a pause on 3 of 120 requests. P99 must see it.
const slow = `${charge}let count = 0;
module.exports = db => (...args) => {
  if (++count % 40 === 0) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 400);
  return charge(db)(...args);
};
`;
// The fastest charge is one that never happens.
const idle = 'module.exports = () => () => "charged";\n';

// Independent model of the rules, written without the ledger's SQL.
function recording(events) {
  const paid = new Map();
  const expected = events.map(({ seq, merchant, request, cents, action }) => {
    const mine = paid.get(merchant) ?? paid.set(merchant, new Map()).get(merchant);
    const known = mine.get(request);
    if (known === undefined) mine.set(request, cents);
    const reply = known === undefined ? "charged" : known === cents ? "duplicate" : "rejected";
    const balance_cents = [...mine.values()].reduce((a, b) => a + b, 0);
    return { seq, state: {
      outcome: action === "charge" ? reply : "timeout",
      balance_cents, debit_count: mine.size, writes: mine.size,
    } };
  });
  return JSON.stringify({ version: 1, initial: { debits: [] }, events, expected }, null, 1);
}
const event = (seq, merchant, request, cents, action = "charge") => ({ seq, merchant, request, cents, action });
const recordings = {
  ordinary: [event(1, "alpha", 1, 100), event(2, "beta", 1, 250), event(3, "alpha", 2, 100)],
  retry: [event(1, "alpha", 1, 100, "charge-lost-reply"), event(2, "alpha", 1, 100), event(3, "beta", 1, 250), event(4, "alpha", 1, 900)],
  unordered: [event(1, "alpha", 3, 100), event(2, "alpha", 1, 100), event(3, "alpha", 3, 100), event(4, "alpha", 2, 100)],
  load: Array.from({ length: 120 }, (_, i) => event(i + 1, i % 2 ? "beta" : "alpha", i % 30, 100)),
};

git("init", "-q");
git("config", "core.autocrlf", "false");
for (const dir of ["src", "tests", "replays"]) fs.mkdirSync(path.join(root, dir));
write("package.json", JSON.stringify({ private: true }));
for (const file of ["payments.cjs", "replay-payments.cjs"])
  write(file, fs.readFileSync(path.resolve(__dirname, "../examples", file)));
write("tests/ledger.test.cjs", `const {test} = require("node:test");
test("the ledger exports a charge factory", t => t.assert.equal(typeof require("../src/ledger.cjs"), "function"));
`);
let plan = `[proof.payments]
runner = "node"
sources = ["src"]
tests = ["tests"]
support = ["package.json", "payments.cjs", "replay-payments.cjs", "replays"]
`;
for (const [name, events] of Object.entries(recordings)) {
  write(`replays/${name}.json`, recording(events));
  plan += `
[replay.${name}]
proof = "payments"
command = ["node", "replay-payments.cjs"]
fixture = "replays/${name}.json"
`;
}
write("stst.toml", plan + `
[replay.load.performance]
warmup_runs = 1
measured_runs = 3
max_p99_ns = 250_000_000
max_peak_rss_bytes = 536_870_912
`);
write("src/ledger.cjs", buggy);
git("add", ".");
git("commit", "-qm", "recorded payment events and limits");

const replay = (name, code, ...flags) => JSON.parse(run(exe, ["replay", name, ...flags, "--json"], code));
write("src/ledger.cjs", fixed);
const first = {};
for (const name of ["ordinary", "retry", "unordered"]) {
  const out = replay(name, 0);
  assert.deepEqual(replay(name, 0), out, "the same recording must give the same report");
  first[name] = out.base_result.first_mismatch;
}
assert.deepEqual(first, { ordinary: null, retry: 2, unordered: 3 });

const normal = replay("load", 0, "--measure");
write("src/ledger.cjs", slow);
const delayed = replay("load", 1, "--measure");
assert.equal(delayed.rule, "performance/p99");
assert.equal(delayed.candidate_result.status, "pass");
write("src/ledger.cjs", idle);
const skipped = replay("load", 1, "--measure");
assert.equal(skipped.rule, "replay/mismatch", "speed without the work must not pass");
assert.equal(skipped.candidate_result.first_mismatch, 1);

const rows = (out) => out.performance.runs.filter((r) => r.side === "candidate" && r.phase === "measured")
  .map(({ p99_ns, peak_rss_bytes, correct, requests }) => ({ p99_ns, peak_rss_bytes, correct, requests }));
console.log(JSON.stringify({
  firstMismatchOnBase: first,
  machine: { os: normal.performance.os, arch: normal.performance.arch, runtime: normal.performance.runs[0].runtime },
  budget: normal.performance.budget,
  normal: rows(normal), delayed: rows(delayed),
  skippedWork: { rule: skipped.rule, p99_ns: rows(skipped).map((r) => r.p99_ns) },
}, null, 2));
