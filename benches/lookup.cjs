const assert = require("node:assert/strict");
const { fs, path, exe, root, write, read, run } = require("./fixture.cjs");

run("git", ["init", "-q"]);
const caller = "modules/sales/export.ts";
for (const dir of ["modules/sales", "modules/files", "modules/legacy", "tests"])
  fs.mkdirSync(path.join(root, dir), { recursive: true });
write("stst.toml", `
[aliases]
"@/" = "modules/"
[[rule]]
id = "team/public"
kind = "public-entrypoint"
from = "modules"
`);
write("modules/files/detail.ts", "export const encode = rows => JSON.stringify(rows)");
write("modules/files/index.ts", "export { encode as writeRows } from './detail'");
write("modules/legacy/detail.ts", "export const writeRows = rows => rows.join(',')");
write("tests/mock.ts", "export const writeRows = () => ''");
const query = ["context", "--utility", "writeRows"];
const scoped = [...query, "--for", caller];
const modes = { global: query, caller: scoped };
const samples = { global: [], caller: [] };
for (const args of Object.values(modes)) run(exe, args);
for (let i = 0; i < 30; i++) {
  for (const mode of i % 2 ? ["global", "caller"] : ["caller", "global"]) {
    const start = performance.now();
    const text = run(exe, modes[mode]);
    samples[mode].push(performance.now() - start);
    if (mode === "caller") {
      assert.match(text, /writeRows from @\/files/);
      assert.doesNotMatch(text, /legacy|mock\.ts/);
    } else assert.match(text, /legacy/);
  }
}
for (const [mode, ms] of Object.entries(samples)) {
  ms.sort((a, b) => a - b);
  console.log({ mode, runs: ms.length, p50: ms[14], p95: ms[28] });
}

if (process.argv.includes("--codex")) {
  const prompt = "No tools. Complete the missing import in modules/sales/export.ts. " +
    "The file calls writeRows(rows). Use a public API with the @/ alias. " +
    "Return exactly one TypeScript import statement.\n";
  for (const [mode, args] of Object.entries(modes)) {
    const context = run(exe, args);
    const start = performance.now();
    const events = run("codex", [
      "exec", "--ephemeral", "--sandbox", "read-only", "--json", "-o", "answer.txt", "-",
    ], 0, prompt + context);
    const ms = performance.now() - start;
    assert.match(events, /turn.completed/);
    const answer = read("answer.txt").trim();
    fs.unlinkSync(path.join(root, "answer.txt"));
    const publicImport = /^import\s*\{\s*writeRows\s*\}\s*from\s*(['"])@\/files\1\s*;?$/.test(answer);
    console.log({ mode, publicImport, ms });
    if (publicImport) {
      write(caller, answer + "\nexport const save = rows => writeRows(rows)");
      assert.equal(JSON.parse(run(exe, ["verify", "--json"])).status, "pass");
      fs.unlinkSync(path.join(root, caller));
    }
  }
}
