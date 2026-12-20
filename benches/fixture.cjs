const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawnSync } = require("node:child_process");
const exe = path.resolve(process.argv[2] || "target/release/stst");
const root = fs.mkdtempSync(path.join(os.tmpdir(), "stst-bench-"));
process.on("exit", () =>
  fs.rmSync(root, {
    recursive: true,
    force: true,
    maxRetries: 10,
    retryDelay: 200,
  }),
);
const write = (name, data) => fs.writeFileSync(path.join(root, name), data);
const read = (name) => fs.readFileSync(path.join(root, name), "utf8");
function run(bin, args, code = 0, input) {
  if (bin === "codex")
    args = [...args.slice(0, 1), "--ignore-user-config", ...args.slice(1)];
  const files =
    bin === "codex"
      ? ["events", "errors"].map((f) => fs.openSync(path.join(root, f), "w"))
      : [];
  let result;
  try {
    result = spawnSync(bin, args, {
      cwd: root,
      encoding: "utf8",
      input,
      timeout: 180000,
      windowsHide: true,
      stdio: files.length ? ["pipe", ...files] : "pipe",
    });
  } finally {
    files.forEach((fd) => fs.closeSync(fd));
  }
  if (result.error) throw result.error;
  if (result.status !== code)
    throw Error(
      bin + " exit " + result.status + " " + String(result.stdout).slice(-900),
    );
  return files.length ? read("events") : result.stdout;
}

module.exports = { fs, path, exe, root, write, read, run };
