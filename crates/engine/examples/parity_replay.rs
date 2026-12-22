//! `python scripts/parity/oracle.py ... | cargo run --release -p crop-steering-engine --example parity_replay`

use std::io::{BufRead, stdin};

#[path = "../tests/replay/mod.rs"]
mod replay;

fn main() {
    let mut r = replay::Replay::default();
    for line in stdin().lock().lines() {
        r.line(&line.expect("a line of UTF-8"));
    }
    for m in &r.shown {
        println!("{m}\n");
    }
    for (name, cases) in &r.count {
        println!(
            "{cases:9}  {name}: {} wrong",
            r.wrong.get(name).unwrap_or(&0)
        );
    }
    let wrong: usize = r.wrong.values().sum();
    println!(
        "{:9}  in all: {wrong} wrong",
        r.count.values().sum::<usize>()
    );
    if wrong > 0 || r.count.is_empty() {
        std::process::exit(1);
    }
}
