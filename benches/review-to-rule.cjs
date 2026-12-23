// Exercise STST as both the tool under test and the proof runner in a disposable repo.
const assert = require("node:assert/strict");
const { exe, fs, path, read, root, run, write } = require("./fixture.cjs");
const git = (...args) => run("git", [
  "-c", "core.hooksPath=.disabled", "-c", "commit.gpgsign=false",
  "-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args,
]);
const stst = (args, code = 0) => JSON.parse(run(exe, [...args, "--json"], code));
const example = (file) => fs.readFileSync(path.join(__dirname, "../examples", file), "utf8");
process.env.STST_TEST_CLI = exe;
git("init", "-q");
git("config", "core.autocrlf", "false");
for (const dir of ["src/orders", "rules", "tests"])
  fs.mkdirSync(path.join(root, dir), { recursive: true });

const caller = "src/orders/list.ts";
const allowed = "src/orders/history.ts";
const original = example("presets/clean.toml");
const plan = `[checks.policy]
command = ["node", "node-proof.cjs", "tests"]
inputs = ["rules", "tests", "src", "node-proof.cjs", "probe.cjs"]
proof_sources = ["rules"]
proof_tests = ["tests"]
`;
write("node-proof.cjs", example("node-proof.cjs"));
write("stst.toml", plan);
write("rules/review.toml", original);
write(caller, "db.findMany({skip:(page-1)*size,take:size});");
write(allowed, "import {paginate as page} from './page'; db.findMany(page(n,size));");
write("src/orders/page.ts", "export function paginate(p:number,n:number){return {skip:(p-1)*n,take:n}}");
write("src/orders/comment.ts", "// This comment triggers the original rule.\nconst n = 1;");
write("probe.cjs", `const {spawnSync} = require("node:child_process");
module.exports = file => {
  const run = spawnSync(process.env.STST_TEST_CLI,
    ["lint",file,"src/orders/page.ts","--config","rules/review.toml","--json"],
    {encoding:"utf8",windowsHide:true});
  const row = JSON.parse(run.stdout);
  if (![0,1].includes(run.status) || row.checked !== 2 || row.errors.length)
    throw Error("incomplete lint");
  return row.findings.map(f=>f.rule);
};
`);
const setup = `const {test} = require("node:test");
const assert = require("node:assert/strict");
const lint = require("../probe.cjs");
`;
write("tests/original.test.cjs", setup + `
test("preserve comment policy", () => assert.deepEqual(lint("src/orders/comment.ts"), ["clean/comment"]));
test("accept shared helper", () => assert.deepEqual(lint("${allowed}"), []));
`);
git("add", ".");
git("commit", "-qm", "trusted rule tests and existing callers");

const discovery = stst(["rule","discover","paginate","--for",caller]);
assert.equal(discovery.utility[0].route.from, "./page");
stst(["rule","preview","reuse/page","--for",caller,"--utility","paginate",
  "--pattern","^db\\.findMany$","--property","skip","--property","take",
  "--include","src/orders/*.ts","--out","draft.toml"]);
const pair = stst(["rule","test","draft.toml","--for",caller,"--reject",caller,"--accept",allowed]);
assert.deepEqual(pair.cases.map(c=>c.matched), [true,false]);
const impact = stst(["rule","impact","draft.toml"], 1);
assert.deepEqual(impact.findings.map(f=>f.path),[caller]);
assert.equal(read("rules/review.toml"),original);
assert.equal(read("stst.toml"),plan);

// This file is a rule under test, loaded by probe.cjs only. It is not the active policy.
write("rules/review.toml", read("draft.toml"));
const lost = stst(["preserve","policy"],1);
assert.equal(lost.rule,"proof/behavior-lost");
write("rules/review.toml", original + "\n" + read("draft.toml"));
write("tests/offset.test.cjs", setup + `
test("reject inline pagination", () => assert.deepEqual(lint("${caller}"), ["reuse/page"]));
`);
const proof = stst(["prove","--base","HEAD"]);
assert.deepEqual(proof.trials.before_fix.failed, ["tests/offset.test.cjs > reject inline pagination"]);
assert.deepEqual(proof.trials.after_fix.failed, []);
assert.equal(proof.trials.preserved.passed.length,2);
assert.equal(read("stst.toml"),plan);
console.log(JSON.stringify({
  helper: discovery.utility[0].route.from,
  affected: impact.findings[0].path,
  overwritingOriginal: lost.rule,
  preserved: proof.trials.preserved.passed.length,
  regression: proof.new_tests,
  result: proof.status
}));
