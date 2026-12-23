// Node 24+. Trusted runner for `stst replay`. Prints every observed state and
// one latency sample per charge. Keep it with payments.cjs in the proof support.
// Usage: node replay-payments.cjs FIXTURE
// STST pins files named in the command, so the code under test is named here.
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const { runScenario } = require("./payments.cjs");

const ledger = path.resolve("src/ledger.cjs");
const { initial, events } = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "stst-replay-"));
const samples = [];

function open() {
  const db = new DatabaseSync(path.join(dir, "payments.db"), { timeout: 2000 });
  const charge = require(ledger)(db);
  // Time the request alone, without opening the database or reading the state.
  const timed = async (...args) => {
    const start = process.hrtime.bigint();
    try {
      return await charge(...args);
    } finally {
      samples.push(Number(process.hrtime.bigint() - start));
    }
  };
  return { db, charge: timed };
}

async function main() {
  const db = new DatabaseSync(path.join(dir, "payments.db"));
  db.exec("CREATE TABLE debits(merchant TEXT, request INTEGER, cents INTEGER, PRIMARY KEY(merchant, request))");
  const insert = db.prepare("INSERT INTO debits VALUES (?, ?, ?)");
  for (const { merchant, request, cents } of initial.debits) insert.run(merchant, request, cents);
  db.close();
  const observed = (await runScenario(open, events)).map(({ seq, ...state }) => ({ seq, state }));
  console.log(JSON.stringify({
    observed,
    measurement: {
      samples_ns: samples,
      peak_rss_bytes: process.resourceUsage().maxRSS * 1024,
      runtime: `node ${process.version}`,
    },
  }));
}

main()
  .catch((error) => {
    console.error(error);
    process.exitCode = 2;
  })
  .finally(() => fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }));
