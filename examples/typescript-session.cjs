const { createRequire } = require("node:module");
const { resolve } = require("node:path");
const { createInterface } = require("node:readline");
const ts = createRequire(resolve("package.json"))("typescript");
const config = resolve(process.argv[2]);
let previous;

function check() {
  const host = {
    ...ts.sys,
    onUnRecoverableConfigFileDiagnostic(error) {
      throw new Error(ts.flattenDiagnosticMessageText(error.messageText, "\n"));
    },
  };
  const parsed = ts.getParsedCommandLineOfConfigFile(config, { noEmit: true }, host);
  if (parsed.errors.length || !parsed.fileNames.length || parsed.projectReferences?.length) {
    throw new Error("Expected a valid, nonempty leaf project");
  }
  previous = ts.createProgram(parsed.fileNames, parsed.options, undefined, previous);
  const diagnostics = ts.getPreEmitDiagnostics(previous);
  if (diagnostics.length) {
    console.error(ts.formatDiagnostics(diagnostics, {
      getCanonicalFileName: name => name,
      getCurrentDirectory: process.cwd,
      getNewLine: () => "\n",
    }));
    return "fail";
  }
  return "pass";
}

createInterface({ input: process.stdin }).on("line", line => {
  const { id, snapshot } = JSON.parse(line);
  let status = "incomplete";
  try {
    status = check();
  } catch (error) {
    console.error(error.message);
    previous = undefined;
  }
  console.log(JSON.stringify({ id, snapshot, status }));
});
