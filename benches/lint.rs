use std::{hint::black_box, time::Instant};
use stst::{Policy, lint};

fn main() {
    let policy = Policy::default();
    let source = (0..100)
        .map(|i| format!("export function f{i}(arg: any) {{ debugger; return arg!; }}\n"))
        .collect::<String>();
    let mut samples = Vec::new();
    for round in 0..=30 {
        let now = Instant::now();
        for _ in 0..50 {
            let result = lint("input.ts", black_box(&source), &policy).unwrap();
            assert_eq!(black_box(result).len(), 300);
        }
        if round > 0 {
            samples.push(now.elapsed() / 50);
        }
    }
    samples.sort();
    println!(
        "100 functions, 300 findings, 30 batches x 50 parses. Per-file batch means: min {:?}, median {:?}, p95 {:?}, max {:?}",
        samples[0],
        (samples[14] + samples[15]) / 2,
        samples[28],
        samples[29]
    );
}
