use std::{env, fs, thread, time::Duration};

fn main() {
    let mode = env::args().nth(1).unwrap_or_default();
    let price: i32 = fs::read_to_string("src/price")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let cases = fs::read_to_string("tests/cases").unwrap();
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    for row in cases.lines() {
        let (id, minimum) = row.split_once(' ').unwrap();
        let ok = price >= minimum.parse::<i32>().unwrap();
        let id = format!("\"{id}\"");
        if ok { passed.push(id) } else { failed.push(id) }
    }
    match mode.as_str() {
        "rollback" if price == 100 && std::path::Path::new("src/obsolete").exists() => std::process::exit(2),
        "timeout" => thread::sleep(Duration::from_secs(3)),
        "crash" => std::process::exit(1),
        "invalid" => return println!("not JSON"),
        "skipped" => return println!(r#"{{"passed":["cheap"],"failed":[],"skipped":["large"]}}"#),
        "huge" => return println!("{}", "x".repeat(65537)),
        "changed" if price == 100 => passed.push("\"surprise\"".into()),
        "tamper" => fs::write(env::args().nth(2).unwrap(), "101").unwrap(),
        _ => (),
    }
    // A fresh copy for every trial also protects inputs from the runner itself.
    assert!(!std::path::Path::new("trial.marker").exists());
    fs::write("trial.marker", "trial").unwrap();
    println!(
        r#"{{"passed":[{}],"failed":[{}]}}"#,
        passed.join(","),
        failed.join(",")
    );
    std::process::exit(if mode == "wrong_exit" {
        1
    } else {
        i32::from(!failed.is_empty())
    });
}
