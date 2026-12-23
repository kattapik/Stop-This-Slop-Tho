// Each scenario gets a new Git repository and a fresh CLI process.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { exe, fs, path, read, root, run, write } = require("./fixture.cjs");

const git = (...args) => run("git", [
  "-c", "core.hooksPath=.disabled", "-c", "commit.gpgsign=false",
  "-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args,
]);
const stst = (args, code = 0) => JSON.parse(run(exe, [...args, "--json"], code));
const exists = (file) => fs.existsSync(path.join(root, file));
const source = "src/limit.cjs";
const tests = "tests/limit.test.cjs";
const original = "module.exports = count => count < 10;\n";
const fixed = original.replace("< 10", "<= 10");
const setup = `const {test} = require("node:test");
const assert = require("node:assert/strict");
const allowed = require("../src/limit.cjs");
`;
const baseline = setup + 'test("below", () => assert.equal(allowed(9), true));\n';
const regression = setup + 'test("boundary", () => assert.equal(allowed(10), true));\n';

function seed(prefix = "", suite = tests, contents = baseline) {
  for (const dir of ["src", "tests"])
    fs.mkdirSync(path.join(root, prefix, dir), { recursive: true });
  write(prefix + source, original);
  write(prefix + suite, contents);
}

function commit() {
  git("add", ".");
  git("commit", "-qm", "trusted plan and suite");
}

function configure(id = "node") {
  const before = git("status", "--porcelain", "-uall");
  const preview = stst(["init", "--dry-run"]);
  assert.equal(preview.status, "preview");
  assert.equal(git("status", "--porcelain", "-uall"), before);
  assert.ok(Array.isArray(preview.runners), "expected init runner discovery");
  assert.ok(preview.runners.some((r) =>
    r.id === id && r.runner === "node" && r.status === "configured"
  ), JSON.stringify(preview.runners));
  const created = stst(["init"]);
  assert.equal(created.status, "created");
  assert.equal(created.config, preview.config);
  assert.equal(read("stst.toml"), preview.config);
  const generated = git("status", "--porcelain", "-uall")
    .split("\n").filter((line) => line && !before.split("\n").includes(line));
  assert.deepEqual(generated, ["?? stst.toml"]);
  assert.equal(stst(["init"]).status, "exists");
  assert.equal(read("stst.toml"), preview.config);
  return preview.config;
}

function checkFix(prefix = "", id = "node") {
  write(prefix + source, fixed);
  write(prefix + "tests/boundary.test.cjs", regression);
  const proof = stst(["prove", id]);
  assert.equal(proof.check, id);
  assert.equal(proof.status, "pass");
  assert.equal(proof.new_tests.length, 1);
  assert.match(proof.new_tests[0], /boundary\.test\.cjs > boundary$/);
  assert.deepEqual(proof.trials.before_fix.failed, proof.new_tests);
  assert.deepEqual(proof.trials.after_fix.failed, []);
  assert.equal(proof.trials.after_fix.passed.length, 2);
}

const scenarios = {
  npm() {
    seed();
    const manifest = JSON.stringify({
      scripts: { pretest: "node hook.cjs", test: "node --test" },
    });
    write("package.json", manifest);
    write("hook.cjs", 'require("node:fs").writeFileSync("pretest-ran", "yes");');
    write(tests, 'require("node:fs").writeFileSync("test-ran", "yes");\n' + baseline);
    const plan = configure();
    assert.match(plan, /\[proof\.node\]/);
    const test = stst(["context", "--checks"]).checks.test;
    assert.deepEqual(test.command ?? test, ["npm", "run", "test"]);
    assert.equal(read("package.json"), manifest);
    assert.ok(!exists("pretest-ran") && !exists("test-ran"));
    commit();
    assert.equal(stst(["preserve"]).trials.preserved.passed.length, 1);
    checkFix();
    git("add", "src", "tests");
    write(source, "module.exports = () => false;\n");
    assert.equal(stst(["preserve"], 1).rule, "proof/behavior-lost");
    assert.equal(stst(["prove", "--staged"]).status, "pass");
    assert.equal(git("show", ":" + source), fixed);
    assert.ok(!exists("pretest-ran") && !exists("test-ran"));
    write("stst.toml", plan.replace(/runner\s*=\s*"node"/, 'runner = "pytest"'));
    assert.equal(stst(["prove"], 1).phase, "integrity");
    assert.equal(stst(["prove", "--staged"]).status, "pass");
  },

  standalone() {
    seed();
    configure();
    assert.ok(!exists("package.json"));
    commit();
    assert.equal(stst(["verify"]).checks.node.cases.passed.length, 1);
    checkFix();
  },

  specOnly() {
    const file = "tests/limit.spec.js";
    seed("", file, baseline);
    configure();
    assert.equal(stst(["verify"]).checks.node.cases.passed.length, 1);
    write(source, "module.exports = () => false;\n");
    const failed = stst(["verify"], 1);
    assert.deepEqual(failed.checks.node.cases.failed, [file + " > below"]);
    write(file, "");
    assert.equal(stst(["verify"], 2).checks.node.status, "incomplete");
  },

  upgrade() {
    seed();
    const existing = "# preserve team settings\n[checks.unit]\ncommand = ['node','--test']\ninputs = ['src','tests']\n";
    write("stst.toml", existing);
    commit();
    assert.equal(stst(["init"]).status, "exists");
    const preview = stst(["init", "--proof", "--dry-run"]);
    assert.equal(read("stst.toml"), existing);
    assert.equal(stst(["init", "--proof"]).status, "updated");
    const upgraded = read("stst.toml");
    assert.equal(upgraded, preview.config);
    assert.ok(upgraded.startsWith(existing));
    assert.match(upgraded, /\[proof\.node\]/);
    assert.equal(stst(["init", "--proof"]).status, "exists");
    assert.equal(read("stst.toml"), upgraded);
    assert.equal(stst(["integrity"], 1).findings[0].rule, "policy/protected-change");
    commit();
    checkFix();
  },

  workspace() {
    write("package.json", JSON.stringify({ private: true, workspaces: ["packages/*"] }));
    for (const name of ["shop", "inventory"]) {
      const prefix = "packages/" + name + "/";
      seed(prefix);
      write(prefix + "package.json", JSON.stringify({ name, scripts: { test: "node --test" } }));
      write(prefix + "tsconfig.json", "{}");
    }
    const plan = configure("packages/shop.node");
    assert.match(plan, /\[proof\."packages\/shop\.node"\]/);
    assert.match(plan, /cwd\s*=\s*"packages\/shop"/);
    commit();
    assert.equal(stst(["prove"], 2).status, "incomplete");
    checkFix("packages/shop/", "packages/shop.node");
    assert.equal(stst(["preserve", "packages/inventory.node"]).status, "pass");
  },

  ambiguous() {
    seed("", "tests/ambiguous.test.js", '// migration from "node:test"\ntest("ambiguous", () => expect(1).toBe(1));\n');
    for (const script of ["jest", "vitest run", null]) {
      write("package.json", JSON.stringify({ scripts: script ? { test: script } : {} }));
      const preview = stst(["init", "--dry-run"]);
      assert.ok(!preview.runners.some((r) => r.runner === "node" && r.status === "configured"));
      assert.doesNotMatch(preview.config, /\[proof\.node\]/);
      assert.ok(!exists("stst.toml"));
    }
  },
};

const selected = process.argv[3];
if (selected) {
  git("init", "-q");
  git("config", "core.autocrlf", "false");
  scenarios[selected]();
} else {
  for (const name of Object.keys(scenarios)) {
    const child = spawnSync(process.execPath, [__filename, exe, name], {
      stdio: "inherit", windowsHide: true,
    });
    if (child.error) throw child.error;
    assert.equal(child.status, 0, name);
  }
  console.log(JSON.stringify({ status: "pass", scenarios: Object.keys(scenarios) }));
}
