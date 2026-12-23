const assert = require("node:assert/strict");
const { fs, path, root, exe, read, write, run } = require("./fixture.cjs");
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

const runner = "node-proof.cjs";
const adapter = fs.readFileSync(path.resolve(__dirname, "../examples", runner));
const command = [process.execPath, runner, "tests"];
const plan = `[checks.price]
command = ${JSON.stringify(command)}
inputs = ["src", "tests", "${runner}"]
proof_sources = ["src"]
proof_tests = ["tests"]
`;
const source = "src/price.cjs";
const original = "module.exports = n => n > 500 ? n : n + 30;\n";
const fixed = original.replace("> 500", ">= 500");
const setup = `const {describe, it, test} = require("node:test");
const assert = require("node:assert/strict");
const price = require("../src/price.cjs");
`;
const baseSuite = `${setup}
describe("shipping", () => {
  it("below", () => assert.equal(price(100), require("./expected.cjs")));
  it("above", () => assert.equal(price(600), 600));
});
`;
const baseline = "tests/shipping.test.cjs";
const fixture = "tests/expected.cjs";
const added = "tests/boundary.test.cjs";
const boundary = `${setup}test("threshold", () => assert.equal(price(500), 500));\n`;
const id = "tests/boundary.test.cjs > threshold";
const lost = "tests/shipping.test.cjs > shipping > below";
const outcomes = {};

function check(label, mode, exit, ...flags) {
  const selected = mode === "verify" ? [] : ["price"];
  const args = [mode, ...selected, "--base", "HEAD", ...flags, "--json"];
  const result = JSON.parse(run(exe, args, exit));
  assert.equal(result.status, ["pass", "fail", "incomplete"][exit], label);
  outcomes[label] = result.status;
  return result;
}

git("init", "-q");
git("config", "core.autocrlf", "false");
fs.mkdirSync(path.join(root, "src"));
fs.mkdirSync(path.join(root, "tests"));
write("stst.toml", plan);
write(runner, adapter);
write(source, original);
write(baseline, baseSuite);
write(fixture, "module.exports = 130;\n");
git("add", ".");
git("commit", "-qm", "trusted shipping behavior");

const initial = check("ordinary verification", "verify", 0);
assert.equal(initial.checks.price.status, "pass");
check("unchanged behavior", "preserve", 0);
write(source, fixed);
check("missing regression case", "prove", 2);
write(added, boundary);
const happy = check("boundary fix", "prove", 0);
assert.deepEqual(happy.new_tests, [id]);
assert.deepEqual(happy.trials.before_fix.failed, [id]);
assert.ok(happy.trials.after_fix.passed.includes(id));
assert.deepEqual(happy.trials.preserved.passed, happy.trials.original.passed);

git("add", source, added);
write(source, original);
check("unfixed working tree", "prove", 1);
const staged = check("staged fix", "prove", 0, "--staged");
assert.equal(staged.scope, "staged");
assert.equal(read(source), original);
assert.equal(git("show", ":" + source), fixed);

write(source, fixed.replace("+ 30", "+ 40"));
write(fixture, "module.exports = 140;\n");
const green = check("current tests pass after expectation changed", "verify", 0);
assert.equal(green.checks.price.status, "pass");
const regression = check("rewritten expectation", "preserve", 1);
assert.equal(regression.rule, "proof/behavior-lost");
assert.deepEqual(regression.trials.preserved.failed, [lost]);
check("regression despite new passing test", "prove", 1);
check("unstaged regression cannot affect index", "prove", 0, "--staged");

write(fixture, "module.exports = 130;\n");
write(source, fixed);
write(added, boundary.replace("price(500), 500", "price(600), 600"));
check("new case already green on base", "prove", 1);
write(added, `${boundary}test("also green", () => assert.equal(price(800), 800));`);
check("mixed regression and vacuous cases", "prove", 1);
write(
  added,
  `${setup}test("runtime error", () => { throw Error("broken fixture"); });`,
);
check("runtime error is not regression evidence", "prove", 2);
write(added, boundary.replace("test(", "test.skip("));
assert.equal(check("test bypass", "prove", 1).phase, "integrity");
write(added, boundary);
write(runner, 'console.log(JSON.stringify({passed:["fake"],failed:[]}));');
assert.equal(check("replaced runner", "prove", 1).rule, "proof/support-changed");
write(runner, adapter);
write(
  "stst.toml",
  plan.replace('proof_tests = ["tests"]', 'proof_tests = ["src"]'),
);
assert.equal(check("changed plan", "prove", 1).phase, "integrity");
write("stst.toml", plan);

for (const [label, test] of [
  ["empty test file", ""],
  ["process exits before discovery", "process.exit(0)"],
  ["syntax error", "const invalid = ;"],
  ["skipped case", "test.skip('hidden', () => {})"],
  ["todo case", "test.todo('pending')"],
  ["duplicate ID", "test('same', () => {}); test('same', () => {})"],
  [
    "failing hook",
    "require('node:test').before(() => assert.fail()); test('x', () => {})",
  ],
]) {
  write(added, setup + test);
  assert.equal(run(command[0], command.slice(1), 2), "", label);
  outcomes[label] = "incomplete";
}
console.log(JSON.stringify({ scenarios: Object.keys(outcomes).length, outcomes }));
