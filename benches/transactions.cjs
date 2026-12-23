// Node 24+, file-backed SQLite, synthetic payments. No external services.
const assert = require("node:assert/strict");
const { exe, fs, path, read, root, run, write } = require("./fixture.cjs");
const git = (...args) => run("git", ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args]);

const ledger = "src/ledger.cjs";
const insert = "INSERT INTO debits(merchant, request, cents) VALUES (?, ?, ?) ON CONFLICT(merchant, request)";
// The bug: a repeated request adds its amount to the debit again.
const buggy = `module.exports = db => (merchant, request, cents) => {
  db.prepare(\`${insert}
    DO UPDATE SET cents = debits.cents + excluded.cents\`).run(merchant, request, cents);
  return "charged";
};
`;
const lookup = `const row = db.prepare("SELECT cents FROM debits WHERE merchant = ? AND request = ?")
    .get(merchant, request);`;
const fixed = `module.exports = db => (merchant, request, cents) => {
  const added = db.prepare("${insert} DO NOTHING").run(merchant, request, cents).changes;
  if (added) return "charged";
  ${lookup}
  return row.cents === cents ? "duplicate" : "rejected";
};
`;
// Right balance and replies, but every retry rewrites the debit row.
const wasteful = `module.exports = db => (merchant, request, cents) => {
  ${lookup}
  if (row && row.cents !== cents) return "rejected";
  db.prepare("${insert} DO UPDATE SET cents = excluded.cents").run(merchant, request, cents);
  return row ? "duplicate" : "charged";
};
`;
// Correct on the main thread. In a worker, a second connection takes the write
// lock and never releases it, so the charge cannot finish.
const locked = `const {DatabaseSync} = require("node:sqlite");
const {isMainThread} = require("node:worker_threads");
let holder;
const charge = ${fixed.replace("module.exports = ", "")}
module.exports = db => (...args) => {
  if (!isMainThread) {
    holder = new DatabaseSync(db.location());
    holder.exec("BEGIN IMMEDIATE");
  }
  return charge(db)(...args);
};
`;

git("init", "-q");
git("config", "core.autocrlf", "false");
for (const dir of ["src", "tests"]) fs.mkdirSync(path.join(root, dir));
write("package.json", JSON.stringify({ private: true }));
write("payments.cjs", fs.readFileSync(path.resolve(__dirname, "../examples/payments.cjs")));
write("stst.toml", `[proof.payments]
runner = "node"
sources = ["src"]
tests = ["tests"]
support = ["package.json", "payments.cjs"]
timeout_ms = 30000
`);
write(ledger, buggy);
write("tests/database.cjs", `const {DatabaseSync} = require("node:sqlite");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

// timeout is how long SQLite waits for a lock before the case errors out.
const open = file => () => {
  const db = new DatabaseSync(file, {timeout: 2000});
  db.exec("CREATE TABLE IF NOT EXISTS debits(merchant TEXT, request INTEGER, cents INTEGER, PRIMARY KEY(merchant, request))");
  return {db, charge: require("../src/ledger.cjs")(db)};
};
const withDatabase = async use => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "stst-payments-"));
  try {
    const file = path.join(dir, "payments.db");
    return await use(open(file), file);
  } finally {
    fs.rmSync(dir, {recursive: true, force: true, maxRetries: 10, retryDelay: 100});
  }
};
const event = (seq, merchant, cents, action = "charge") => ({seq, merchant, request: 1, cents, action});
const money = ({balance_cents, debit_count, writes}) => [balance_cents, debit_count, writes];
module.exports = {open, withDatabase, event, money};
`);
const setup = `const {test} = require("node:test");
const assert = require("node:assert/strict");
const {runScenario} = require("../payments.cjs");
const {withDatabase, event, money} = require("./database.cjs");
`;
write("tests/ledger.test.cjs", setup + `
test("merchants can reuse a request number", () => withDatabase(async open => {
  const seen = await runScenario(open, [event(1, "alpha", 100), event(2, "beta", 250)]);
  assert.deepEqual(seen.map(money), [[100, 1, 1], [250, 1, 1]]);
}));
`);
git("add", ".");
git("commit", "-qm", "existing payment behavior and its proof profile");

write("tests/charge-worker.cjs", `const {parentPort, workerData} = require("node:worker_threads");
const {runScenario} = require("../payments.cjs");
const {open} = require("./database.cjs");

const gate = new Int32Array(workerData.gate);
// Both workers hold an open connection before either one charges.
const waitForBoth = () => {
  Atomics.add(gate, 0, 1);
  Atomics.notify(gate, 0);
  for (let ready; (ready = Atomics.load(gate, 0)) < 2;)
    if (Atomics.wait(gate, 0, ready, 10000) === "timed-out") throw Error("the other worker never started");
};
const connect = open(workerData.file);
runScenario(() => {
  const {db, charge} = connect();
  return {db, charge: (...args) => (waitForBoth(), charge(...args))};
}, [workerData.event]).then(([seen]) => parentPort.postMessage(seen));
`);
write("tests/retry.test.cjs", setup + `const path = require("node:path");
const {Worker} = require("node:worker_threads");

test("alpha request 1: a retry after a lost reply charges once", () => withDatabase(async open => {
  const seen = await runScenario(open, [
    event(1, "alpha", 100, "charge-lost-reply"),
    event(2, "alpha", 100),
    event(3, "beta", 250),
  ]);
  assert.deepEqual(money(seen[1]), [100, 1, 1], "alpha request 1 after the retry");
  assert.deepEqual(money(seen[2]), [250, 1, 1], "beta request 1");
  assert.deepEqual(seen.map(o => o.outcome), ["timeout", "duplicate", "charged"]);
}));

test("alpha request 1: two connections at once charge once", () => withDatabase(async (open, file) => {
  await runScenario(open, []);
  const gate = new SharedArrayBuffer(4);
  const settled = await Promise.allSettled([1, 2].map(seq => new Promise((resolve, reject) => {
    const worker = new Worker(path.join(__dirname, "charge-worker.cjs"),
      {workerData: {file, gate, event: event(seq, "alpha", 100)}});
    let seen;
    worker.once("message", message => seen = message);
    worker.once("error", reject);
    worker.once("exit", code => seen ? resolve(seen) : reject(Error("worker exited " + code)));
  })));
  const broken = settled.find(result => result.status === "rejected");
  if (broken) throw broken.reason;
  const seen = settled.map(result => result.value);
  // Writes only grow, so the larger count was read after both charges finished.
  const last = seen.reduce((a, b) => a.writes > b.writes ? a : b);
  assert.deepEqual(money(last), [100, 1, 1], "alpha request 1 after both charges");
  assert.deepEqual(seen.map(o => o.outcome).sort(), ["charged", "duplicate"]);
}));

test("alpha request 1: a changed amount is rejected", () => withDatabase(async open => {
  const seen = await runScenario(open, [event(1, "alpha", 100), event(2, "alpha", 250)]);
  assert.deepEqual(money(seen[1]), [100, 1, 1], "alpha request 1 after asking for 250 cents");
  assert.deepEqual(seen.map(o => o.outcome), ["charged", "rejected"]);
}));
`);

const id = (name) => "tests/retry.test.cjs > alpha request 1: " + name;
const retried = id("a retry after a lost reply charges once");
const concurrent = id("two connections at once charge once");
const all = [id("a changed amount is rejected"), retried, concurrent].sort();

// Case IDs say which case failed. This reads the amounts behind the retry case.
const retryMoney = () => JSON.parse(run(process.execPath, ["-e", `
  const {runScenario} = require("./payments.cjs");
  const {withDatabase, event} = require("./tests/database.cjs");
  withDatabase(open => runScenario(open, [
    event(1, "alpha", 100, "charge-lost-reply"), event(2, "alpha", 100),
  ])).then(seen => console.log(JSON.stringify(seen[1])));
`]));
const observed = (outcome, balance_cents, writes) =>
  ({ seq: 2, outcome, balance_cents, debit_count: 1, writes });

const files = () => fs.readdirSync(root, { recursive: true })
  .filter((name) => !/^\.git([\\/]|$)/.test(name)).sort()
  .map((name) => [name, fs.statSync(path.join(root, name)).isFile() ? read(name) : null]);
const index = () => fs.readFileSync(path.join(root, ".git/index"));

function prove(code) {
  git("status", "--porcelain");
  const before = [files(), index()];
  const result = JSON.parse(run(exe, ["prove", "--json"], code));
  assert.deepEqual([files(), index()], before, "prove changed user files or the Git index");
  assert.equal(result.status, ["pass", "fail", "incomplete"][code]);
  return result;
}

const money = { buggy: retryMoney() };
assert.deepEqual(money.buggy, observed("charged", 200, 2));

write(ledger, wasteful);
money.wasteful = retryMoney();
assert.deepEqual(money.wasteful, observed("duplicate", 100, 2));
const rejected = prove(1);
assert.equal(rejected.rule, "proof/fix-failed");
assert.deepEqual(rejected.trials.before_fix.failed, all);
assert.deepEqual(rejected.trials.after_fix.failed, [retried, concurrent].sort());

write(ledger, locked);
const stuck = prove(2);
assert.equal(stuck.rule, "proof/incomplete");
assert.match(stuck.reason, /^after_fix:/);
assert.equal(stuck.trials.after_fix, undefined);

write(ledger, fixed);
money.fixed = retryMoney();
assert.deepEqual(money.fixed, observed("duplicate", 100, 1));
const proof = prove(0);
assert.deepEqual(proof.new_tests, all);
assert.deepEqual(proof.trials.before_fix.failed, all);
assert.deepEqual(proof.trials.after_fix.failed, []);

console.log(JSON.stringify({
  alphaRequest1AfterRetry: money,
  failedOnBase: proof.trials.before_fix.failed,
  duplicateWrites: { status: rejected.status, rule: rejected.rule, failed: rejected.trials.after_fix.failed },
  stuckLock: { status: stuck.status, rule: stuck.rule },
  fix: proof.status,
}, null, 2));
