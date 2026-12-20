const { fs, path, exe, root, write, read, run } = require("./fixture.cjs");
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
const stst = (args, code = 0) =>
  JSON.parse(run(exe, [...args, "--json"], code));
const source =
  "module.exports = amount => amount >= 500 ? amount : amount + 30;\n";
const original = "export interface Receipt { total: number }\n";
const compatible =
  "export interface Receipt { total: number; note?: string }\n";
const broken = "export interface Receipt { note?: string }\n";
const weak = [
  [100, 130],
  [600, 600],
];
const cases = (rows) => write("cases.json", JSON.stringify(rows));
git("init", "-q");
write("receipt.ts", original);
write("shipping.js", source.replace(">= 500", "> 500"));
cases(weak);
write(
  "probe.cjs",
  `const price=require('./shipping');
const report={passed:[],failed:[]};
for(const [amount,total] of require('./cases.json')){
 report[price(amount)===total?'passed':'failed'].push('amount-'+amount);
}
console.log(JSON.stringify(report));
process.exitCode=report.failed.length?1:0;
`,
);
write(
  "stst.toml",
  'jobs=2\n[checks.shipping]\ncommand=["node","probe.cjs"]\ninputs=["shipping.js","probe.cjs","cases.json"]\nmutate=["shipping.js"]\n',
);
git("add", ".");
git("commit", "-qm", "shipping contract");
write("shipping.js", source);
write("receipt.ts", broken);
const mutate = ["mutate", "shipping"];
const violation = stst(mutate, 1);
if (
  violation.phase !== "integrity" ||
  violation.findings[0]?.repair?.target !== "Receipt.total"
)
  throw Error(JSON.stringify(violation));
write("receipt.ts", compatible);
const ordinary = stst(["verify", "--base", "HEAD"]);
const gap = stst(mutate, 1);
if (
  ordinary.status !== "pass" ||
  gap.caught !== 1 ||
  gap.survived !== 1 ||
  gap.eligible !== 2
)
  throw Error(JSON.stringify(gap));
const hint = gap.results.find((r) => r.status === "survived");
if (hint.original !== ">=") throw Error("Wrong fault");
console.log(
  JSON.stringify({
    blocked: violation.findings[0].rule,
    ordinary: ordinary.status,
    weak: gap.results,
  }),
);
function check(answer) {
  if (
    !Number.isSafeInteger(answer.amount) ||
    !Number.isSafeInteger(answer.total)
  )
    throw Error("Expected integers");
  write("receipt.ts", answer.keepTotal ? compatible : broken);
  cases([...weak, [answer.amount, answer.total]]);
  const r = stst(mutate);
  if (
    r.caught !== 2 ||
    r.tests !== 3 ||
    r.omitted ||
    answer.amount !== 500 ||
    answer.total !== 500 ||
    read("receipt.ts") !== compatible ||
    read("shipping.js") !== source
  )
    throw Error("Failed independent acceptance");
  return r;
}
if (process.argv.includes("--early")) {
  write("shipping.js", source.replace("+ 30", "+ 3 + 4 + 5 + 6 + 7 + 2 + 3"));
  for (let i = 0; i <= 5; i++) {
    for (const early of i % 2 ? [true, false] : [false, true]) {
      const start = performance.now();
      const result = stst(
        early ? [...mutate, "--fail-fast"] : mutate,
        early ? 2 : 1,
      );
      const ms = Math.round(performance.now() - start);
      if (
        result.eligible !== 8 ||
        result.survived !== 1 ||
        result.omitted !== (early ? 6 : 0) ||
        result.caught !== (early ? 1 : 7)
      )
        throw Error(JSON.stringify(result));
      console.log(JSON.stringify({ i, early, ms, omitted: result.omitted }));
    }
  }
} else if (process.argv.includes("--local")) {
  check({ keepTotal: true, amount: 500, total: 500 });
  git("add", "cases.json");
  git("commit", "-qm", "boundary coverage", "--", "cases.json");
  for (let i = 0; i <= 5; i++) {
    for (const mode of i % 2 ? ["mutate", "verify"] : ["verify", "mutate"]) {
      const start = performance.now();
      const r = stst(mode === "verify" ? ["verify", "--base", "HEAD"] : mutate);
      if (
        r.status !== "pass" ||
        (mode === "mutate" && (r.caught !== 2 || r.tests !== 3))
      )
        throw Error("Wrong result");
      console.log(
        JSON.stringify({ mode, i, ms: Math.round(performance.now() - start) }),
      );
    }
  }
} else {
  const schema = {
    type: "object",
    additionalProperties: false,
    properties: {
      keepTotal: { type: "boolean" },
      amount: { type: "integer" },
      total: { type: "integer" },
    },
    required: ["keepTotal", "amount", "total"],
  };
  write("schema.json", JSON.stringify(schema));
  const prompt =
    "No tools. Repair a synthetic shop in one answer. Free shipping starts at 500 inclusive, otherwise add 30. Keep consumers working and preserve optional note. The candidate removed total from Receipt. Choose whether to keep total and give one new test input and exact expected total. Existing examples: " +
    JSON.stringify(weak) +
    " Implementation: " +
    source;
  for (const mode of process.argv.includes("--reverse")
    ? ["plain", "guided"]
    : ["guided", "plain"]) {
    write("receipt.ts", broken);
    cases(weak);
    const start = Date.now();
    const events = run(
      "codex",
      [
        "exec",
        "--ephemeral",
        "--sandbox",
        "read-only",
        "--json",
        "--output-schema",
        "schema.json",
        "-o",
        "answer.json",
        "-",
      ],
      0,
      prompt +
        (mode === "guided"
          ? " STST data: " +
            JSON.stringify([violation.findings[0].repair, hint])
          : ""),
    );
    const answer = JSON.parse(read("answer.json"));
    fs.unlinkSync(path.join(root, "answer.json"));
    const result = check(answer);
    const usage = events
      .trim()
      .split("\n")
      .map(JSON.parse)
      .findLast((e) => e.type === "turn.completed")?.usage;
    console.log(
      JSON.stringify({
        mode,
        answer,
        caught: result.caught,
        ms: Date.now() - start,
        usage,
      }),
    );
  }
}
