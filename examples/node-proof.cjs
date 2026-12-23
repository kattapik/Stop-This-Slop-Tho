// Node 24+. Pass test files or directories containing *.test.* and *.spec.*.
const fs = require("node:fs");
const path = require("node:path");
const { run } = require("node:test");

function discover(file) {
  const info = fs.lstatSync(file);
  if (info.isFile()) return [file];
  if (!info.isDirectory()) throw Error(`Expected a file or directory: ${file}`);
  return fs.readdirSync(file, { withFileTypes: true }).flatMap((entry) => {
    if (entry.name === "node_modules" || entry.name === ".git") return [];
    if (entry.isDirectory() || /\.(test|spec)\.[cm]?js$/.test(entry.name))
      return discover(path.join(file, entry.name));
    return [];
  });
}

async function main() {
  const files = process.argv
    .slice(2)
    .flatMap((input) => discover(path.resolve(input)))
    .sort();
  if (!files.length || new Set(files).size !== files.length)
    throw Error("Expected at least one test file and no repeated paths");

  const report = { passed: [], failed: [] };
  const names = new Set();
  const pending = new Set(files);
  const stack = [];
  let summary;
  const events = run({ files, concurrency: 1, isolation: "process" });
  for await (const { type, data } of events) {
    if (type === "test:summary") {
      if (!data.file) summary = data;
      else if (!pending.delete(data.file) || !data.counts.tests)
        throw Error(`Missing cases or unexpected suite: ${data.file}`);
      continue;
    }
    if (type === "test:start") {
      stack[data.nesting] = data.name;
      continue;
    }
    if (type !== "test:pass" && type !== "test:fail") continue;
    const { name, nesting, details, file } = data;
    if (!name.trim() || data.skip || data.todo || !file || name === file)
      throw Error(`Skipped, unnamed or incomplete test: ${name}`);
    const failed = type === "test:fail";
    if (details.type === "suite") {
      if (failed && details.error?.failureType !== "subtestsFailed")
        throw Error(`Suite failed outside an assertion: ${name}`);
      continue;
    }
    const source = path.relative(process.cwd(), file).split(path.sep).join("/");
    const id = [source, ...stack.slice(0, nesting), name].join(" > ");
    if (names.has(id)) throw Error(`Duplicate test: ${id}`);
    names.add(id);
    if (
      failed &&
      (details.error?.failureType !== "testCodeFailure" ||
        details.error.cause?.code !== "ERR_ASSERTION" ||
        details.error.cause.name !== "AssertionError")
    )
      throw Error(`Failure outside an assertion: ${id}`);
    report[failed ? "failed" : "passed"].push(id);
  }

  const counts = summary?.counts;
  if (
    pending.size ||
    !names.size ||
    counts?.tests !== names.size ||
    counts.cancelled ||
    counts.skipped ||
    counts.todo ||
    counts.passed !== report.passed.length ||
    counts.failed !== report.failed.length ||
    summary.success !== (report.failed.length === 0)
  )
    throw Error("Missing or inconsistent node:test results");
  console.log(JSON.stringify(report));
  process.exitCode = report.failed.length ? 1 : 0;
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 2;
});
