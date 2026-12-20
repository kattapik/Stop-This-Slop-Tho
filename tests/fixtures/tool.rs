use std::{
    fs,
    io::{self, BufRead, Write},
    thread,
    time::Duration,
};
fn main() {
    match std::env::args().nth(1).unwrap().as_str() {
        "--project" => {
            let args: Vec<_> = std::env::args().skip(2).collect();
            let mut expected = vec!["tsconfig.json","--noEmit","--pretty","false","--noCheck","false"];
            if std::env::current_dir().unwrap().ends_with("tree") {
                expected.extend(["--incremental", "--tsBuildInfoFile"]);
                assert!(args.last().unwrap().ends_with(".tsbuildinfo"));
                expected.push(args.last().unwrap());
            }
            assert_eq!(args, expected);
            if fs::read_to_string("value.ts").unwrap().contains("bad") {
                println!("value.ts(1,1): error TS2322: incompatible type");
                std::process::exit(2);
            }
        }
        "boundary" => {
            let code = fs::read_to_string("math.js")
                .unwrap()
                .split_whitespace()
                .collect::<String>();
            let mode = fs::read_to_string("mode.json").unwrap();
            fs::write("marker", "run").unwrap();
            if code.contains("n>5") {
                match mode.as_str() {
                    "crash" => std::process::exit(1),
                    "missing" => {
                        println!(r#"{{"passed":[],"failed":["different"]}}"#);
                        std::process::exit(1);
                    }
                    "strong" => {
                        println!(r#"{{"passed":[],"failed":["eq"]}}"#);
                        std::process::exit(1);
                    }
                    _ => (),
                }
            }
            println!(r#"{{"passed":["eq"],"failed":[]}}"#);
        }
        "fail" => std::process::exit(1),
        "count" => println!(r#"{{"count":2}}"#),
        "edit" => fs::write("a", "new").unwrap(),
        name @ ("left" | "right") => {
            fs::write(name, "ready").unwrap();
            for _ in 0..200 {
                if std::path::Path::new(if name == "left" { "right" } else { "left" }).exists() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            std::process::exit(1);
        }
        "slow" => {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("runs")
                .unwrap()
                .write_all(b"x")
                .unwrap();
            thread::sleep(Duration::from_millis(800))
        }
        "adapter" => {
            for line in io::stdin().lock().lines() {
                let line = line.unwrap();
                let status = if line.contains("\"id\":0") {
                    "fail"
                } else {
                    "pass"
                };
                println!("{{\"status\":\"{status}\",{}", &line[1..])
            }
        }
        "wrong" => println!("{{}}"),
        "ok" => (),
        _ => std::process::exit(2),
    }
}
