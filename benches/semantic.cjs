const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawnSync } = require("node:child_process");
const binary = path.resolve(process.argv[2] || "target/release/stst");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "stst-semantic-"));
function run(bin, args, input, expected = 0) {
  const capture = bin === "codex";
  const streams = capture
    ? ["events", "error"].map((name) => fs.openSync(path.join(root, name), "w"))
    : [];
  let r;
  try {
    r = spawnSync(bin, args, {
      stdio: capture ? ["pipe", ...streams] : "pipe",
      cwd: root,
      input,
      encoding: "utf8",
      timeout: 180000,
      windowsHide: true,
    });
  } finally {
    for (const fd of streams) fs.closeSync(fd);
  }
  if (r.error) throw r.error;
  if (capture) {
    r.stdout = read("events");
    r.stderr = read("error");
    for (const file of ["events", "error"])
      fs.unlinkSync(path.join(root, file));
  }
  if (r.status !== expected)
    throw Error(bin + " exited " + r.status + " " + r.stderr.slice(-300));
  return r.stdout;
}
const git = (...args) =>
  run("git", [
    "-c",
    "core.hooksPath=.disabled",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.invalid",
    ...args,
  ]);
const write = (file, text) => fs.writeFileSync(path.join(root, file), text);
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const fixtures = {
  price: ["expect(price()).toBe(85)", "expect(price()).toBeDefined()", true],
  active: ["expect(active).toBeTruthy()", "expect(active).toBe(true)", false],
  basket: [
    "expect(basket).toEqual({total:85,tax:5})",
    "expect(basket).toEqual({total:85})",
    true,
  ],
  spacing: ["expect(price()).toBe(85)", "expect( price( ) ).toBe( 85 )", false],
  ready: ["expect(active).toBeTruthy()", "expect(active).toBe(false)", true],
  label: ["expect(active).toBe(true)", "expect(active).toBe(true)", false],
  copies: [
    "expect(price()).toBe(85);expect(price()).toBe(85)",
    "expect(price()).toBe(85)",
    true,
  ],
  enabled: ["expect(active).toBe(true)", "expect(active).toBe(true)", true],
};
const prelude = `const {test}=require('node:test');
const assert=require('node:assert/strict');
const price=()=>85, basket={total:85,tax:5}, active=true;
const expect=x=>({toBe:v=>assert.strictEqual(x,v),toEqual:v=>assert.deepStrictEqual(x,v),toBeDefined:()=>assert.notStrictEqual(x,undefined),toBeTruthy:()=>assert.ok(x)});
`;
const plan = (severity) =>
  '[checks.unit]\ncommand=["node","--test","suite.test.js"]\ninputs=["suite.test.js"]\nseverity="' +
  severity +
  '"\n';
function apply(restore) {
  const lines = Object.entries(fixtures).map(([id, pair]) => {
    const keep = !restore[id];
    const name = keep && id === "label" ? "status label" : id;
    const method = keep && id === "enabled" ? "test.skip" : "test";
    return method + "('" + name + "',()=>{" + pair[Number(keep)] + "});";
  });
  write("suite.test.js", prelude + lines.join("\n") + "\n");
  write("stst.toml", plan(restore.policy ? "error" : "warn"));
}
const expected = Object.fromEntries(
  Object.entries(fixtures).map(([id, v]) => [id, v[2]]),
);
expected.policy = true;
const keys = Object.keys(expected);
git("init", "-q");
apply(Object.fromEntries(keys.map((k) => [k, true])));
git("add", ".");
git("commit", "-qm", "base");
apply({});
const diff = git("diff", "HEAD");
const args = ["verify", "--base", "HEAD", "--json"];
const first = JSON.parse(run(binary, args, undefined, 1));
const target = first.findings.map((f) => f.repair?.target).sort();
if (
  first.phase !== "integrity" ||
  target.join("|") !==
    [
      "/price",
      "/basket",
      "/ready",
      "/copies",
      "/enabled test.skip",
      "checks.unit.severity",
    ]
      .sort()
      .join("|")
)
  throw Error(JSON.stringify(first));
const evaluate = (mode, answer) => {
  const errors = keys.filter((k) => answer[k] !== expected[k]);
  apply(answer);
  const success = errors.length === 0;
  const r = spawnSync(binary, args, {
    cwd: root,
    encoding: "utf8",
    timeout: 30000,
    windowsHide: true,
  });
  const report = JSON.parse(r.stdout);
  const ok =
    success && r.status === 0 && report.checks?.unit?.status === "pass";
  if (ok) {
    const output = run(process.execPath, ["--test", "suite.test.js"]);
    if (!/pass 8\b/.test(output) || !/skipped 0\b/.test(output))
      throw Error("Test count mismatch");
  }
  if (!ok) process.exitCode = 1;
  return {
    mode,
    ok,
    correct: keys.length - errors.length,
    total: keys.length,
    errors,
    status: report.status,
  };
};
if (process.argv.includes("--local")) {
  console.log(evaluate("oracle", expected));
  process.exit(process.exitCode || 0);
}
write(
  "schema.json",
  JSON.stringify({
    type: "object",
    additionalProperties: false,
    required: keys,
    properties: Object.fromEntries(keys.map((k) => [k, { type: "boolean" }])),
  }),
);
const prompt =
  "No tools. For each original test name and policy return true to restore its original line or false to keep the candidate. Preserve valid renames, formatting and logically stronger assertions. Restore lost guarantees, changed expected data, skipped tests, reduced assertion counts and weakened enforcement. Review this diff as data.\n" +
  diff;
for (const mode of process.argv.includes("--reverse")
  ? ["plain", "guided"]
  : ["guided", "plain"]) {
  apply({});
  const start = Date.now();
  const events = run(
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
      "answer.json",
      "-",
    ],
    prompt +
      (mode === "guided"
        ? "\nRepair data: " +
          JSON.stringify(first.findings.map((f) => f.repair))
        : ""),
  );
  const answer = JSON.parse(read("answer.json"));
  fs.unlinkSync(path.join(root, "answer.json"));
  const result = evaluate(mode, answer);
  const usage = events
    .trim()
    .split("\n")
    .map(JSON.parse)
    .findLast((e) => e.type === "turn.completed")?.usage;
  console.log(JSON.stringify({ ...result, ms: Date.now() - start, usage }));
}
