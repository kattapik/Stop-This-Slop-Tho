const { fs, path, exe, root, write, run } = require("./fixture.cjs");
const assert = require("node:assert/strict");
const eslint = path.join(__dirname, "eslint/node_modules/eslint/bin/eslint.js");
const oxlint = path.resolve(process.argv[3]);
const config = path.join(__dirname, "eslint/eslint.config.mjs");
fs.mkdirSync(path.join(root, "src"));
write(
  "policy.toml",
  fs.readFileSync(path.join(__dirname, "../examples/team.toml"), "utf8"),
);
write("src/items.service.ts", "export const list = () => fetch('/items');");
write("other.ts", "export const id = 1;");
const tools = {
  eslint: [process.execPath, eslint, "--config", config],
  oxlint: [process.execPath, oxlint, "-D", "no-debugger"],
};
const command = (id, argv, inputs) =>
  "[checks." +
  id +
  "]\ncommand=" +
  JSON.stringify(argv) +
  "\ninputs=" +
  JSON.stringify(inputs) +
  "\n";
const plan = (tool) =>
  "jobs=2\n" +
  command(
    "team",
    [exe, "lint", "src", "--config", "policy.toml"],
    ["src", "policy.toml"],
  ) +
  command("standard", [...tools[tool], "src"], ["src"]) +
  command("other", [...tools[tool], "other.ts"], ["other.ts"]);
const verify = (focus, code) =>
  JSON.parse(
    run(
      exe,
      [
        "verify",
        "--json",
        ...(focus ? ["--changed", "src/items.service.ts"] : []),
      ],
      code,
    ),
  );
for (const tool of Object.keys(tools)) {
  write("stst.toml", plan(tool));
  write("src/items.service.ts", "export const list = () => fetch('/items');");
  let r = verify(true, 1);
  assert.equal(r.checks.standard.status, "pass");
  assert.equal(r.checks.team.status, "fail");
  write("src/items.service.ts", "export const list = () => orderApi.list();");
  write("other.ts", "debugger;");
  assert.equal(verify(false, 1).checks.other.status, "fail");
  write("other.ts", "export const id = 1;");
  for (let i = 0; i <= 5; i++)
    for (const focus of i % 2 ? [true, false] : [false, true]) {
      const start = performance.now();
      r = verify(focus, 0);
      const ms = Math.round(performance.now() - start);
      assert.equal(r.checks.standard.status, "pass");
      assert.equal(r.checks.team.status, "pass");
      assert.equal(r.checks.other.status, focus ? "out_of_scope" : "pass");
      console.log(JSON.stringify({ tool, focus, i, ms }));
    }
}
