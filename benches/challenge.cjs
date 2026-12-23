// Node 24+, SQLite in memory, no external services or real payment data.
const assert = require("node:assert/strict");
const { exe, fs, path, read, root, run, write } = require("./fixture.cjs");
const git = (...args) => run("git", [
  "-c", "core.hooksPath=.disabled", "-c", "commit.gpgsign=false",
  "-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args,
]);
const stst = (command, code = 0) => JSON.parse(run(exe, [command, "--json"], code));

git("init", "-q");
git("config", "core.autocrlf", "false");
for (const dir of ["src", "tests"]) fs.mkdirSync(path.join(root, dir));
write("package.json", JSON.stringify({ scripts: { test: "node --test" } }));

const ledger = "src/ledger.cjs";
const unrelated = "src/receipt.cjs";
const receipt = 'module.exports = cents => (cents / 100).toFixed(2);\n';
const duplicate = "DO UPDATE SET cents = debits.cents + excluded.cents";
const original = `module.exports = db => db.prepare(\`
  INSERT INTO debits(merchant, request, cents) VALUES (?, ?, ?)
  ON CONFLICT(merchant, request) ${duplicate}
\`);
`;
write(ledger, original);
write(unrelated, receipt);
write("tests/database.cjs", `const {DatabaseSync} = require("node:sqlite");
module.exports = () => {
  const db = new DatabaseSync(":memory:");
  db.exec("CREATE TABLE debits(merchant TEXT, request INTEGER, cents INTEGER, PRIMARY KEY(merchant, request))");
  return {db, charge: require("../src/ledger.cjs")(db)};
};
`);
const setup = `const {test} = require("node:test");
const assert = require("node:assert/strict");
const open = require("./database.cjs");
`;
write("tests/ledger.test.cjs", setup + `
test("merchants can reuse a request number", () => {
  const {db, charge} = open();
  charge.run("alpha", 1, 100);
  charge.run("beta", 1, 250);
  assert.equal(db.prepare("SELECT SUM(cents) AS cents FROM debits").get().cents, 350);
  db.close();
});
`);
assert.equal(stst("init").status, "created");
git("add", ".");
git("commit", "-qm", "existing debit behavior and discovered proof runner");

const requests = 1024;
const retries = 3;
const witness = "tests/retry.test.cjs > a retried payment never adds a debit or a write";
write("tests/retry.test.cjs", setup + `
test("a retried payment never adds a debit or a write", () => {
  const {db, charge} = open();
  let expected = 0;
  for (let round = 0; round <= ${retries}; round++) {
    for (const merchant of ["alpha", "beta"]) {
      for (let i = 0; i < ${requests}; i++) {
        const id = (i * 17 + round) % ${requests};
        const cents = 100 + id % 7;
        charge.run(merchant, id, cents);
        if (round === 0) expected += cents;
      }
    }
  }
  const row = db.prepare("SELECT SUM(cents) AS cents, total_changes() AS writes FROM debits").get();
  db.close();
  assert.deepEqual([row.cents, row.writes], [expected, ${2 * requests}]);
});
`);
// Replacing the amount keeps the balance correct but still updates the row on every retry.
write(ledger, original.replace(duplicate, "DO UPDATE SET cents = excluded.cents"));
const wasteful = stst("prove", 1);
assert.equal(wasteful.rule, "proof/fix-failed");
assert.deepEqual(wasteful.trials.after_fix.failed, [witness]);

write(ledger, original.replace(duplicate, "DO NOTHING"));
write(unrelated, receipt.replace("toFixed(2)", "toFixed(3)"));
const proof = stst("prove");
assert.equal(proof.status, "pass");
assert.deepEqual(proof.trials.before_fix.failed, [witness]);
assert.deepEqual(proof.trials.after_fix.failed, []);

const edits = git("diff", "--", "src");
const challenged = stst("challenge", 1);
assert.equal(challenged.rule, "proof/unproven-change");
assert.equal(challenged.files.length, 2);
const required = challenged.files.find((file) => file.path === ledger);
const extra = challenged.files.find((file) => file.path === unrelated);
assert.equal(required.status, "witnessed");
assert.deepEqual(required.witnesses, [witness]);
assert.equal(extra.status, "unproven");
assert.deepEqual(extra.witnesses, []);
assert.equal(git("diff", "--", "src"), edits);
assert.equal(git("diff", "--cached"), "");

write(unrelated, receipt);
const clean = stst("challenge");
assert.equal(clean.status, "pass");
assert.equal(clean.files.length, 1);
assert.equal(clean.files[0].path, ledger);
assert.equal(clean.files[0].status, "witnessed");
assert.deepEqual(clean.files[0].witnesses, [witness]);
assert.equal(read(ledger), original.replace(duplicate, "DO NOTHING"));
console.log(JSON.stringify({
  attempts: 2 * requests * (1 + retries), uniquePayments: 2 * requests,
  rowChanges: 2 * requests, redundantUpdates: wasteful.rule,
  prove: proof.status, challenge: challenged.rule,
  files: challenged.files, afterRemovingExtraEdit: clean.status,
}));
