const { path, exe, write, run } = require("./fixture.cjs");
const assert = require("node:assert/strict");
const tsc = path.join(__dirname, "eslint/node_modules/typescript/bin/tsc");
const command = [
  process.execPath,
  tsc,
  "--noEmit",
  "--skipLibCheck",
  "consumer.ts",
];
write(
  "stst.toml",
  "contract_checks=['consumer']\n[checks.consumer]\ninputs=['consumer.ts','receipt.ts']\ncommand=" +
    JSON.stringify(command) +
    "\n",
);
write("receipt.ts", "export interface Receipt {total:number}");
write(
  "consumer.ts",
  "import type {Receipt} from './receipt'; export function read(r:Receipt){return r.total}",
);
run("git", ["init", "-q"]);
run("git", ["add", "."]);
run("git", [
  "-c",
  "user.name=Test",
  "-c",
  "user.email=test@example.invalid",
  "-c",
  "core.hooksPath=.disabled",
  "-c",
  "commit.gpgsign=false",
  "commit",
  "-qm",
  "base",
]);
write("receipt.ts", "export interface Receipt {amount:number}");
const verify = (code) =>
  JSON.parse(run(exe, ["verify", "--base", "HEAD", "--impact", "--json"], code));
const broken = verify(2);
assert.equal(broken.checks.consumer.exit, 2);
assert.equal(broken.integrity.status, "unverified");
const site = broken.impact.usages.find((row) => row.target === "Receipt.total");
assert.equal(site.path, "consumer.ts");
assert.equal(site.function, "read");
assert.equal(site.changed, false);
assert.equal(site.checks.consumer, "incomplete");
write(
  "consumer.ts",
  "import type {Receipt} from './receipt'; export function read(r:Receipt){return r.amount}",
);
const fixed = verify(0);
assert.equal(fixed.integrity.status, "verified_by_plan");
assert.equal(fixed.checks.consumer.exit, 0);
assert.equal(fixed.impact.usages.some((row) => row.target === "Receipt.total"), false);
console.log(
  JSON.stringify({
    broken: broken.integrity.status,
    fixed: fixed.integrity.status,
  }),
);
