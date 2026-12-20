import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

process.chdir(import.meta.dirname);
const binary = resolve("../../target/release", process.platform === "win32" ? "stst.exe" : "stst");
const rounds = Number(process.argv[2] ?? 10);
assert(Number.isInteger(rounds) && rounds >= 1);
const folder = mkdtempSync("sample-");
const paths = Array.from({length: 100}, (_, i) => join(folder, `file${i}.ts`));
const clean = Array.from({length: 50}, (_, i) =>
  `export function read${i}(x: string | null): string { return x ?? ""; }`
).join("\n");
const source = "let value: any;\ndebugger;\nvalue!;\n" + clean;

function run(tool, inputs) {
  const command = tool === "stst" ? [binary, "lint", "--json", ...inputs]
    : [process.execPath, "node_modules/eslint/bin/eslint.js", "--format", "json", ...inputs];
  const start = performance.now();
  const out = spawnSync(command[0], command.slice(1), {encoding:"utf8", maxBuffer: 16 * 1024 * 1024});
  const elapsed = performance.now() - start;
  assert.equal(out.status, 1, out.error?.message ?? out.stderr);
  const data = JSON.parse(out.stdout);
  const actual = tool === "stst"
    ? data.findings.map(f => [basename(f.path), f.rule, f.line, f.column])
    : data.flatMap(f => f.messages.map(m => [
        basename(f.filePath), m.ruleId.replace("@typescript-eslint/", ""), m.line,
        m.ruleId.endsWith("no-non-null-assertion") ? m.endColumn - 1 : m.column
      ]));
  assert.equal(tool === "stst" ? data.checked : data.length, inputs.length);
  const expected = inputs.flatMap(path => [
    [basename(path), "no-explicit-any", 1, 12],
    [basename(path), "no-debugger", 2, 1],
    [basename(path), "no-non-null-assertion", 3, 6],
  ]);
  assert.deepEqual(actual.sort(), expected.sort());
  return elapsed;
}

try {
  for (const path of paths) writeFileSync(path, source);
  for (const inputs of [paths.slice(0, 1), paths]) {
    const samples = {stst: [], eslint: []};
    for (let i = 0; i <= rounds; i++) {
      const order = Object.keys(samples);
      if (i % 2) order.reverse();
      for (const tool of order) {
        const ms = run(tool, inputs);
        if (i) samples[tool].push(ms);
      }
    }
    for (const [tool, times] of Object.entries(samples)) {
      times.sort((a,b) => a-b);
      const median = (times[Math.floor((rounds-1)/2)] + times[Math.floor(rounds/2)]) / 2;
      console.log({tool, files:inputs.length, rounds, median, min:times[0], max:times.at(-1), unit:"ms"});
    }
  }
} finally {
  rmSync(folder, {recursive:true, force:true});
}
