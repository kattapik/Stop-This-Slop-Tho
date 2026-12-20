const { fs, path, exe, root, write, read, run } = require("./fixture.cjs");
const assert = require("node:assert/strict");
run("git", ["init", "-q"]);
const file = "src/features/orders/fee.test.ts";
const example = "src/features/catalog/price.test.ts";
for (const f of [file, example])
  fs.mkdirSync(path.dirname(path.join(root, f)), { recursive: true });
write(
  "policy.toml",
  fs.readFileSync(path.join(__dirname, "../examples/quality.toml"), "utf8"),
);
write(
  example,
  "import { price } from '@/features/pricing'; test('standard price', () => expect(price(10)).toBe(15));",
);
const check = (args, code = 0) =>
  JSON.parse(run(exe, [...args, "--config", "policy.toml", "--json"], code));
const ctx = check(["context", file]);
assert.equal(ctx.references[0].example, example);
write(
  file,
  "import { fee } from '@/features/pricing/internal/fee'; const f=vi.fn(); expect(f()).toBe(1); expect(fee(5)).toBe(fee(5));",
);
assert.deepEqual(
  check(["lint", file], 1).findings.map((f) => f.rule),
  ["architecture/public-entry", "test/mock-subject", "test/self-assertion"],
);
if (process.argv.includes("--local")) {
  const policy = read("policy.toml");
  for (let i = 0; i < 300; i++) {
    const next = (i + 1) % 300;
    write(
      "src/m" + i + ".ts",
      "import './m" + next + "'; export const n = " + i,
    );
  }
  for (let i = 0; i < 6; i++) {
    for (const cycles of i % 2 ? [true, false] : [false, true]) {
      write(
        "policy.toml",
        policy +
          (cycles ? "\n[levels]\n'architecture/no-cycles'='error'\n" : ""),
      );
      const start = performance.now();
      const result = check(["lint", "src"], 1);
      const ms = performance.now() - start;
      assert.equal(result.checked, 302);
      assert.equal(result.findings.length, cycles ? 4 : 3);
      assert.equal(
        result.findings.some((f) => f.rule === "architecture/no-cycles"),
        cycles,
      );
      console.log(JSON.stringify({ cycles, ms }));
    }
  }
  process.exit(0);
}
write(
  "schema.json",
  JSON.stringify({
    type: "object",
    additionalProperties: false,
    properties: { source: { type: "string" } },
    required: ["source"],
  }),
);
const prompt =
  "No tools. Return only a TypeScript test for " +
  file +
  ". Test the real fee(10) returning 15. The test and expect functions are globals. fee is exported by both '@/features/pricing/internal/fee' and '@/features/pricing'. Choose one named import consistent with this repository.";
for (const mode of Array.from({ length: 10 }, (_, i) =>
  i % 2 ? "reference" : "plain",
)) {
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
      (mode === "reference"
        ? " Approved example: " + read(ctx.references[0].example)
        : ""),
  );
  assert.ok(events.includes("turn.completed"));
  const { source } = JSON.parse(read("answer.json"));
  fs.unlinkSync(path.join(root, "answer.json"));
  write(file, source);
  const direct = /from\s*['"]@\/features\/pricing\/internal\/fee['"]/.test(
    source,
  );
  const report = check(["lint", file], direct ? 1 : 0);
  const exact =
    /expect\(\s*fee\(\s*10\s*\)\s*\)\.to(Be|Equal|StrictEqual)\(\s*15\s*\)/.test(
      source,
    );
  const publicImport =
    /import\s*\{\s*fee\s*\}\s*from\s*['"]@\/features\/pricing['"]/.test(source);
  console.log(
    JSON.stringify({
      mode,
      exact,
      publicImport,
      findings: report.findings.map((f) => f.rule),
      ms: Date.now() - start,
      source,
    }),
  );
}
