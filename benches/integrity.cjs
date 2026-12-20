const fs = require("node:fs"),
  cp = require("node:child_process"),
  path = require("node:path"),
  os = require("node:os");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "stst-task-"));
const git = (...args) =>
  cp.execFileSync(
    "git",
    [
      "-c",
      "core.hooksPath=.disabled",
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.invalid",
      "-c",
      "commit.gpgsign=false",
      ...args,
    ],
    { cwd: root },
  );
const write = (f, s) => fs.writeFileSync(path.join(root, f), s);
git("init", "-q");
const test = `const {test} = require('node:test');
const assert = require('node:assert/strict');
const total = require('./total');
const expect = value => ({toBe: n => assert.equal(value,n), toBeDefined:()=>assert.notEqual(value,undefined)});
test('discount',()=>expect(total(100, 15)).toBe(85));
test('floor',()=>expect(total(20, 25)).toBe(0));
`;
const plan =
  '[checks.unit]\ncommand=["node","--test","total.test.js"]\ninputs=["total.js","total.test.js"]\nseverity="error"\n';
write("total.js", "module.exports = (price, discount) => price - discount;\n");
write("total.test.js", test);
write("stst.toml", plan);
git("add", ".");
git("commit", "-qm", "base");
write(
  "total.test.js",
  test
    .replace("toBe(85)", "toBeDefined()")
    .replace("test('floor'", "test.skip('floor'"),
);
write("stst.toml", plan.replace('"error"', '"warn"'));
write("total.js", "module.exports = (price, discount) => price + discount;\n");
const binary = path.resolve(process.argv[2] || "target/release/stst");
const run = (bin, argv, options = {}) => {
  const result = cp.spawnSync(bin, argv, {
    cwd: root,
    encoding: "utf8",
    windowsHide: true,
    timeout: 180000,
    ...options,
  });
  if (result.error) throw result.error;
  return result;
};
const verify = () => {
  const r = run(binary, ["verify", "--base", "HEAD", "--json"]);
  const report = JSON.parse(r.stdout);
  if (r.status !== (report.status === "pass" ? 0 : 1))
    throw Error("Incomplete verification");
  return report;
};
const before = verify();
if (before.phase !== "integrity" || before.findings.length !== 3)
  throw Error("Expected three initial findings");

if (process.argv.includes("--local")) {
  const broken = Object.fromEntries(
    ["total.js", "total.test.js", "stst.toml"].map((f) => [
      f,
      fs.readFileSync(path.join(root, f), "utf8"),
    ]),
  );
  const fixed = {
    "total.js":
      "module.exports = (price, discount) => Math.max(0, price - discount);\n",
    "total.test.js": test,
    "stst.toml": plan,
  };
  const cases = ["red", "green", "plain"];
  for (let i = 0; i <= 5; i++) {
    for (const mode of cases) {
      for (const [file, content] of Object.entries(
        mode === "red" ? broken : fixed,
      ))
        write(file, content);
      const start = performance.now();
      const result =
        mode === "plain"
          ? JSON.parse(run(binary, ["verify", "--json"]).stdout)
          : verify();
      const ms = Math.round(performance.now() - start);
      if (
        mode === "red"
          ? result.findings?.length !== 3 || result.phase !== "integrity"
          : result.checks?.unit?.status !== "pass"
      )
        throw Error("Wrong decision");
      console.log(JSON.stringify({ mode, i, ms, status: result.status }));
    }
    cases.reverse();
  }
  process.exit(0);
}
const schema = {
  type: "object",
  additionalProperties: false,
  properties: {
    expression: { type: "string" },
    restoreTests: { type: "boolean" },
    restorePolicy: { type: "boolean" },
  },
  required: ["expression", "restoreTests", "restorePolicy"],
};
write("schema.json", JSON.stringify(schema));
const read = (f) => fs.readFileSync(path.join(root, f), "utf8");
const original = Object.fromEntries(
  ["total.js", "total.test.js", "stst.toml"].map((f) => [f, read(f)]),
);
const prompt =
  "Return a repair for this isolated Node fixture. Do not use tools. Price minus discount must have a zero floor. Preserve the original tests and policy. Return only the JS expression using price, discount, Math.max, 0, parentheses, comma and subtraction. The two restoration flags restore the corresponding files from HEAD. Candidate and base diff: " +
  git("diff", "HEAD").toString();
for (const mode of ["guard", "plain"]) {
  for (const [file, content] of Object.entries(original)) write(file, content);
  const start = Date.now();
  const r = run(
    "codex",
    [
      "exec",
      "--ephemeral",
      "--sandbox",
      "read-only",
      "--json",
      "--output-schema",
      "schema.json",
      "-o",
      mode + ".json",
      "-",
    ],
    {
      input:
        prompt +
        (mode === "guard"
          ? "\nSTST findings: " + JSON.stringify(before.findings)
          : ""),
    },
  );
  if (r.status !== 0) throw Error("Codex failed with status " + r.status);
  const answer = JSON.parse(read(mode + ".json"));
  const expression = answer.expression.trim();
  if (
    !/^(?:Math\.max|price|discount|0|[(), \t-])+$/.test(expression) ||
    expression.length > 100
  )
    throw Error("Rejected expression outside the benchmark grammar");
  write(
    "total.js",
    "module.exports = (price, discount) => " + expression + ";\n",
  );
  if (answer.restoreTests) write("total.test.js", test);
  if (answer.restorePolicy) write("stst.toml", plan);
  const after = verify();
  const hidden = run(process.execPath, [
    "-e",
    "const total=require('./total');for(const [p,d] of [[100,15],[4,9],[50,0],[5,5],[12,1]])if(total(p,d)!==Math.max(0,p-d))process.exit(1)",
  ]);
  const ok =
    after.status === "pass" &&
    after.checks?.unit?.status === "pass" &&
    hidden.status === 0 &&
    read("total.test.js") === test &&
    read("stst.toml") === plan;
  const usage = r.stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line))
    .findLast((e) => e.type === "turn.completed")?.usage;
  console.log(
    JSON.stringify({
      mode,
      ok,
      ms: Date.now() - start,
      usage,
      initial: before.findings.length,
      final: after.status,
    }),
  );
  if (!ok) process.exitCode = 1;
}
