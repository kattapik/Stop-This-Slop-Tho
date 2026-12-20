const { fs, path, exe, root, write, run } = require("./fixture.cjs");
const assert = require("node:assert/strict");
const { performance } = require("node:perf_hooks");

const size = 5000;
const rounds = 7;
const samples = new Map();
const context = ["context", "--utility", "paginate"];
const clean = "import {build} from './shared'; db.findMany(build(p,n))";
const manual = "db.findMany({skip:page*size-size,take:size})";
write("stst.toml", `
[levels]
"reuse/duplicate-logic" = "warn"
[[rule]]
id = "reuse/page"
kind = "require-utility"
from = "./page"
symbol = "paginate"
pattern = "findMany$"
properties = ["skip", "take"]
`);
write("page.ts", "export const paginate=(p,n)=>({skip:(p-1)*n,take:n})");
write("bridge.ts", "export {paginate as build} from './page'");
fs.mkdirSync(path.join(root, "shared"));
write("shared/index.ts", "export * from '../bridge'");
write("service.ts", "import {build} from './shared';export const opts=(p,n)=>build(p,n)");
write("caller.ts", "import {opts} from './service';function local(){return opts(p,n)} db.findMany(local())");
for (let i = 0; i < size; i++) write("query" + i + ".ts", clean);

function measure(label, args, code = 0) {
  const start = performance.now();
  const data = JSON.parse(run(exe, [...args, "--json"], code));
  const ms = performance.now() - start;
  if (!samples.has(label)) samples.set(label, []);
  samples.get(label).push(Math.round(ms));
  return data;
}
function checkIndex(label, reused, consumers) {
  const result = measure(label, context);
  assert.equal(result.index.files, size + 5);
  assert.equal(result.index.reused, reused);
  assert.equal(result.utility[0].name, "paginate");
  assert.equal(result.utility[0].consumers, consumers);
  assert.equal(result.utility[0].recommended, true);
}
for (let i = 0; i < rounds; i++) {
  write("query42.ts", clean);
  fs.rmSync(path.join(root, ".stst-cache", "stst-index-v1.json"), {force:true});
  checkIndex("context-empty", 0, size + 1);
  checkIndex("context-warm", size + 5, size + 1);
  const ok = measure("verify-clean", ["verify"]);
  assert.equal(ok.checked, size + 5);
  assert.deepEqual(ok.findings, []);
  write("query42.ts", manual);
  checkIndex("context-one-edit", size + 4, size);
  const fail = measure("verify-manual", ["verify"], 1);
  assert.equal(fail.checked, size + 5);
  assert.deepEqual(fail.findings.map(f => [f.path, f.rule, f.severity]), [
    ["query42.ts", "reuse/page", undefined],
    ["query42.ts", "reuse/duplicate-logic", "warn"],
  ]);
}
for (const [label, timings] of samples) {
  const sorted = [...timings].sort((a,b) => a-b);
  console.log(JSON.stringify({label, rounds, median_ms: sorted[Math.floor(rounds/2)], timings}));
}
