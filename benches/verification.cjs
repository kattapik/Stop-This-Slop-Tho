const { execFile } = require("node:child_process");
const { promisify } = require("node:util");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const run = promisify(execFile);
const binary = path.resolve(process.argv[2] || "target/release/stst");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "stst-pair-"));
const counter = path.join(root, "runs");
const plan = path.join(root, "stst.toml");

async function pair(round, share) {
  fs.writeFileSync(counter, "");
  fs.writeFileSync(plan, `[checks.probe]
command = [${JSON.stringify(process.execPath)}, "probe.cjs"]
inputs = ["probe.cjs"]
share = ${share}
`);
  const start = performance.now();
  const request = () => run(binary, ["verify", "--json"], { cwd: root });
  const reports = await Promise.all([request(), request()]);
  const elapsed = Math.round(performance.now() - start);
  const rows = reports.map(r => JSON.parse(r.stdout).checks.probe);
  const executions = fs.statSync(counter).size;
  const joined = rows.filter(row => row.shared).length;
  if (executions !== (share ? 1 : 2) || joined !== Number(share) ||
      rows.some(row => row.status !== "pass" || row.snapshot !== rows[0].snapshot)) {
    throw new Error("Unexpected execution count or evidence");
  }
  console.log(JSON.stringify({ round, share, elapsed, executions, joined }));
}

async function main() {
  fs.writeFileSync(path.join(root, "probe.cjs"),
    'require("node:fs").appendFileSync("runs", "x"); setTimeout(() => {}, 800);');
  for (let round = 0; round <= 5; round++) {
    for (const share of round % 2 ? [true, false] : [false, true]) {
      await pair(round, share);
    }
  }
  for (const name of ["probe.cjs", "runs", "stst.toml"]) fs.unlinkSync(path.join(root, name));
  fs.rmdirSync(root);
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
