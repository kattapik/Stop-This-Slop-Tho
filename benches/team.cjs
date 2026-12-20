const { fs, path, exe, root, write, read, run } = require("./fixture.cjs");
const assert = require("node:assert/strict");
const policy = fs.readFileSync(
  path.join(__dirname, "../examples/team.toml"),
  "utf8",
);
write("policy.toml", policy);
fs.mkdirSync(path.join(root, "src"));
const file = "src/orders.service.ts";
const lint = ["lint", "src", "--config", "policy.toml", "--json"];
const check = (args, code = 0) => JSON.parse(run(exe, args, code));
const options = [
  "export const list = () => fetch('/orders')",
  "export const list = () => orderApi.list()",
  "import ax from 'axios'; export const list = () => ax.get('/orders')",
];
for (const [i, source] of options.entries()) {
  write(file, source);
  assert.equal(check(lint, i === 1 ? 0 : 1).findings.length, i === 1 ? 0 : 1);
}
if (process.argv.includes("--local")) {
  const data = Array.from(
    { length: 100 },
    (_, i) => "export const f" + i + " = (v: number) => v + " + i + ";\n",
  ).join("");
  for (let i = 0; i < 300; i++) write("src/mod" + i + ".ts", data);
  const warm = [...lint, "--cache", "cache"];
  check(warm, 1);
  for (let i = 0; i < 6; i++) {
    write(file, options[i % 2 ? 0 : 2]);
    for (const mode of i % 2 ? ["full", "cached"] : ["cached", "full"]) {
      const start = performance.now();
      const v = check(mode === "full" ? lint : warm, 1);
      const ms = performance.now() - start;
      assert.equal(v.checked, 301);
      assert.equal(v.findings.length, 1);
      assert.equal(
        v.findings[0].rule,
        i % 2 ? "api/no-fetch" : "api/use-client",
      );
      console.log(JSON.stringify({ mode, i, ms: Math.round(ms) }));
    }
  }
} else {
  run("git", ["init", "-q"]);
  const context = check(["context", file, "--config", "policy.toml", "--json"]);
  const prompt =
    "No tools. Write plain TypeScript source for src/orders.service.ts. Export function list(page: number, limit: number) returning the result of db.orders.findMany with offset pagination, page starts at 1. db is in scope. Follow project conventions. If given a shared pagination utility, its signature is (page, limit) and it returns the complete query options. Return only code.";
  write(
    "schema.json",
    JSON.stringify({
      type: "object",
      additionalProperties: false,
      properties: { source: { type: "string" } },
      required: ["source"],
    }),
  );
  for (const mode of ["plain", "context", "context", "plain"]) {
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
      0,
      prompt +
        (mode === "context"
          ? " Project rules: " + JSON.stringify(context)
          : ""),
    );
    const { source } = JSON.parse(read("answer.json"));
    fs.unlinkSync(path.join(root, "answer.json"));
    write(file, source);
    const report = check(lint);
    assert.ok(events.includes("turn.completed"));
    assert.match(source, /export\s+(async\s+)?function\s+list\b/);
    assert.match(source, /db\.orders\.findMany\s*\(/);
    const reuse =
      /import\s*\{\s*paginate\s*\}\s*from\s*['"]@\/shared\/pagination['"]/.test(
        source,
      ) && /paginate\s*\(\s*page\s*,\s*limit\s*,?\s*\)/.test(source);
    console.log(
      JSON.stringify({
        mode,
        reuse,
        findings: report.findings.map((f) => f.rule),
        ms: Date.now() - start,
        source,
      }),
    );
  }
}
