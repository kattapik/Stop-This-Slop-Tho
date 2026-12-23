// Run with a built STST, Python and pytest. Each framework gets a fresh Git project.
const assert = require("node:assert/strict");
const { exe, fs, path, root, run, write } = require("./fixture.cjs");
const adapter = fs.readFileSync(path.join(__dirname, "../examples/python-proof.py"), "utf8");
const mode = process.argv[3];
if (!["unittest", "pytest"].includes(mode)) {
  for (const runner of ["unittest", "pytest"]) {
    const args = [__filename, exe, runner];
    if (mode === "--adapter-only") args.push(mode);
    console.log(run(process.execPath, args).trim());
  }
  return;
}

const git = (...args) => run("git", [
  "-c", "core.hooksPath=.disabled", "-c", "commit.gpgsign=false",
  "-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args,
]);
const stst = (args, code = 0) => JSON.parse(run(exe, [...args, "--json"], code));
const direct = (exit, ...dirs) => {
  const text = run("python", ["-B", "-c", adapter, mode, ...dirs], exit);
  if (exit !== 2) return JSON.parse(text);
  assert.equal(text, "");
};
const unit = mode === "unittest";
const code = "src/fee.py";
const suite = "tests/test_fee.py";
const base = "def price(n):\n    return n if n > 500 else n + 30\n";
const setup = `import os
import ${mode}
from src.fee import price
print("noise")
os.write(1, b"more noise")
`;
const cases = unit
  ? `class Shipping(unittest.TestCase):
    def test_below(self):
        self.assertEqual(price(100), 130)
`
  : `def test_below():
    assert price(100) == 130
`;
const extra = unit
  ? "    def test_boundary(self):\n        self.assertEqual(price(500), 500)\n"
  : "def test_boundary():\n    assert price(500) == 500\n";
const id = unit ? "test_fee.Shipping.test_boundary" : "tests/test_fee.py::test_boundary";
git("init", "-q");
git("config", "core.autocrlf", "false");
for (const name of ["src", "tests", "empty"]) fs.mkdirSync(path.join(root, name));
if (!unit) write("pyproject.toml", "[tool.pytest.ini_options]\ntestpaths = ['tests']\n");
write(code, base);

const invalid = unit ? [
  "    @unittest.skip('later')\n    def test_skip(self): pass",
  "    @unittest.expectedFailure\n    def test_xfail(self): self.fail()",
  "    def setUp(self): self.fail()",
  "    def tearDown(self): self.fail()",
  "    def test_error(self): raise RuntimeError()",
] : [
  "@pytest.mark.skip\ndef test_skip(): pass",
  "@pytest.mark.xfail\ndef test_xfail(): assert False",
  "@pytest.mark.xfail\ndef test_xpass(): pass",
  "@pytest.fixture(autouse=True)\ndef broken(): assert False",
  "@pytest.fixture(autouse=True)\ndef broken():\n    yield\n    assert False",
  "def test_error(): raise RuntimeError()",
];
for (const bad of [...invalid.map((s) => setup + cases + s),
  "", "syntax error !!!", "raise RuntimeError('collection')", "raise SystemExit(0)"]) {
  write(suite, bad);
  direct(2, "tests");
}
write(suite, setup.replace("src.fee", "fee") + cases + extra);
direct(2, "tests", "./tests");
direct(2, "missing");
direct(2, "tests", "empty");
assert.equal(run("python", ["-O", "-B", "-c", adapter, mode, "tests"], 2), "");
assert.deepEqual(direct(1, "tests").failed, [id]);
write(suite, setup + cases);
assert.equal(direct(0, "tests").passed.length, 1);
if (unit) {
  // Python 3.13's unittest discovery silently skips subdirectories without __init__.py.
  fs.mkdirSync(path.join(root, "tests/nested"));
  write("tests/nested/test_retry.py", setup + cases + extra);
  direct(2, "tests");
  write("tests/nested/__init__.py", "");
  assert.deepEqual(direct(1, "tests").failed, ["nested.test_retry.Shipping.test_boundary"]);
  write("tests/nested/test_retry.py", "def test_retry(): assert False\n");
  direct(2, "tests");
  write("tests/nested/test_retry.py", "# Test support module\n");
}
if (process.argv[4] === "--adapter-only") {
  console.log(JSON.stringify({ mode, adapter: "pass" }));
  return;
}

write(suite, setup + "open('test-ran', 'w').close()\n" + cases);
const preview = stst(["init", "--dry-run"]);
assert.equal(fs.existsSync(path.join(root, "stst.toml")), false);
const plan = stst(["init"]);
assert.equal(plan.config, preview.config);
assert.ok(plan.config.includes(mode));
assert.equal(fs.existsSync(path.join(root, "test-ran")), false);
git("add", ".");
git("commit", "-qm", "generated proof plan with original shipping behavior");
stst(["preserve"]);
if (unit) {
  write(suite, setup.replace("src.fee", "fee") + cases);
  assert.equal(stst(["verify"]).checks.unittest.cases.passed.length, 1);
}
write(code, base.replace("+ 30", "+ 40"));
assert.equal(stst(["preserve"], 1).rule, "proof/behavior-lost");
write(code, base.replace("> 500", ">= 500"));
write(suite, setup + cases + extra);
const proof = stst(["prove"]);
assert.deepEqual(proof.new_tests, [id]);
assert.deepEqual(proof.trials.before_fix.failed, [id]);
assert.deepEqual(proof.trials.after_fix.failed, []);
git("add", code, suite);
write(code, base);
assert.equal(stst(["prove", "--staged"]).status, "pass");
assert.equal(stst(["prove"], 1).rule, "proof/fix-failed");
assert.equal(fs.existsSync(path.join(root, "test-ran")), false);
console.log(JSON.stringify({ mode, adapter: "pass", proof: proof.status, regression: id }));
