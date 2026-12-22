const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const { existsSync } = require("node:fs");
const path = require("node:path");

const exe = path.resolve("target/release", process.platform === "win32" ? "stst.exe" : "stst");
const files = execFileSync("git", ["ls-files", "-co", "--exclude-standard", "-z"], { encoding: "utf8" })
  .split("\0")
  .filter(file => /\.(?:[cm]?[jt]s|[jt]sx|rs|pyi?|go)$/.test(file) && !file.split("/").includes("node_modules") && existsSync(file));
const rust = files.filter(file => file.endsWith(".rs"));
assert(rust.includes("src/languages.rs"));
const cases = [
  ["rust", ["lint", ...rust], result => assert.equal(result.checked, rust.length)],
  ["all", ["lint", ...files], result => assert.equal(result.checked, files.length)],
  ["init", ["init", "--dry-run", "--base", "all"], result => {
    assert.equal(result.status, "preview");
    assert.equal(result.languages.rust, rust.length);
    assert.equal(Object.values(result.languages).reduce((a, b) => a + b, 0), files.length);
  }],
  ["context", ["context", "--utility", "evaluate_facts"], result => {
    assert.equal(result.index.files, files.length);
    assert(result.utility.some(row => row.name === "evaluate_facts" && row.path === "src/rules/portable.rs"));
  }],
];
const samples = new Map(cases.map(([name]) => [name, []]));
for (let i = 0; i <= 7; i++) {
  for (const [name, args, validate] of i % 2 ? cases : [...cases].reverse()) {
    const start = performance.now();
    const output = execFileSync(exe, [...args, "--json"], { encoding: "utf8" });
    const elapsed = performance.now() - start;
    const result = JSON.parse(output);
    validate(result);
    if (i) samples.get(name).push(elapsed);
    else if (name === "init") console.log(result.languages);
  }
}
for (const [name, times] of samples) {
  times.sort((a, b) => a - b);
  console.log(name, "ms", { median: times[3], min: times[0], max: times[6], runs: times.length });
}
