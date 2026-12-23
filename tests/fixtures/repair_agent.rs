// `suite` reports cases for src/ledger. `agent COUNTER USER_FILE STEP...`
// answers each request with the next step as a patch.
use std::{env, fs, io::Read};

fn suite() {
    let ledger = fs::read_to_string("src/ledger").unwrap();
    let (balance, writes) = match ledger.trim() {
        "double" => ("200", "2"),
        "rewrite" => ("100", "2"),
        "broken" => std::process::exit(2),
        _ => ("100", "1"),
    };
    let (mut passed, mut failed) = (Vec::new(), Vec::new());
    for row in fs::read_to_string("tests/cases").unwrap().lines() {
        let fields: Vec<_> = row.split(' ').collect();
        let ok = fields.len() == 1 || fields[1..] == [balance, writes];
        let ids = if ok { &mut passed } else { &mut failed };
        ids.push(format!("\"{}\"", fields[0]));
    }
    println!(
        r#"{{"passed":[{}],"failed":[{}]}}"#,
        passed.join(","),
        failed.join(",")
    );
    std::process::exit(i32::from(!failed.is_empty()));
}

fn replace(path: &str, old: &str, new: &str) -> String {
    format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-{old}\n+{new}\n")
}

fn create(path: &str) -> String {
    format!("--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+new\n")
}

fn main() {
    let args: Vec<_> = env::args().collect();
    if args[1] == "legacy" {
        // Depends on the behavior that a fix for the other suite removes.
        let old = fs::read_to_string("src/ledger").unwrap().trim() == "double";
        let (passed, failed) = if old { ("\"old\"", "") } else { ("", "\"old\"") };
        println!(r#"{{"passed":[{passed}],"failed":[{failed}]}}"#);
        std::process::exit(i32::from(!old));
    }
    if args[1] == "suite" {
        return suite();
    }
    let mut request = String::new();
    std::io::stdin().read_to_string(&mut request).unwrap();
    assert!(request.contains("\"report\"") && request.contains("src/ledger"));
    let turn = fs::read_to_string(&args[2]).unwrap_or_default().len();
    fs::write(&args[2], "x".repeat(turn + 1)).unwrap();
    let ledger = fs::read_to_string("src/ledger").unwrap();
    let ledger = ledger.trim_end();
    // Edits to the agent's own copy count for nothing.
    fs::write("src/ledger", "dedupe\n").unwrap();
    fs::write("tests/cases", "ordinary\n").unwrap();
    let patch = match args[4 + turn].as_str() {
        "empty" => String::new(),
        "weaken-test" => replace("tests/cases", "ordinary", "other"),
        "raise-limit" => replace("stst.toml", "[ratchet.'.']", "[ratchet.x]"),
        "change-runner" => replace("fixtures/load.json", "{}", "[]"),
        "new-file" => create("src/extra"),
        "escape" => create("../escaped"),
        "delete" => format!("--- a/src/ledger\n+++ /dev/null\n@@ -1 +0,0 @@\n-{ledger}\n"),
        "rename" => "diff --git a/src/ledger b/src/moved\nsimilarity index 100%\nrename from src/ledger\nrename to src/moved\n".into(),
        "any" => replace("src/page.ts", "export const page = 1;", "export const page: any = 1;"),
        "no-any" => replace("src/page.ts", "export const page: any = 1;", "export const page = 1;")
            + &replace("src/ledger", ledger, "dedupe"),
        "crash" => std::process::exit(3),
        "prose" => return println!("I fixed it"),
        "edit-user-file" => {
            fs::write(&args[3], "edited meanwhile\n").unwrap();
            replace("src/ledger", ledger, "dedupe")
        }
        text => replace("src/ledger", ledger, text),
    };
    println!(r#"{{"patch":"{}"}}"#, patch.replace('\n', "\\n"));
}
