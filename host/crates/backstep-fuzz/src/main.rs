//! `backstep-fuzz <target|all> [--seconds N] [--iterations N] [--seed S] [--out DIR]`:
//! fuzz one target (or all, one after another) and save failing inputs.
//!
//! Exit status: 0 if no input failed, 1 if one did, 2 for bad arguments.

use std::process::ExitCode;
use std::time::Duration;

use backstep_fuzz::{Fuzzer, Target};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut targets = Vec::new();
    let (mut seconds, mut iterations, mut seed, mut out) = (None, u64::MAX, 1u64, None);
    let mut i = 0;
    while i < args.len() {
        let value = args.get(i + 1);
        let number = |v: Option<&String>| v.and_then(|v| v.parse::<u64>().ok());
        match args[i].as_str() {
            "--seconds" => seconds = number(value),
            "--iterations" => iterations = number(value).unwrap_or(0),
            "--seed" => seed = number(value).unwrap_or(1),
            "--out" => out = value.cloned(),
            "all" => {
                targets.extend(Target::ALL);
                i += 1;
                continue;
            }
            name => {
                let Some(t) = Target::ALL.iter().find(|t| t.name() == name) else {
                    eprintln!("backstep-fuzz: unknown target or option {name:?}; targets: parse, replay, text, mkdbg, mcp, all");
                    return ExitCode::from(2);
                };
                targets.push(*t);
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    if targets.is_empty() || (seconds.is_none() && iterations == u64::MAX) {
        eprintln!("usage: backstep-fuzz <parse|replay|text|mkdbg|mcp|all> (--seconds N | --iterations N) [--seed S] [--out DIR]");
        return ExitCode::from(2);
    }
    let mut failed = false;
    for target in targets {
        let report = Fuzzer::new(target, seed).run(iterations, seconds.map(Duration::from_secs));
        println!(
            "{}: {} inputs, {} accepted, {} failed",
            target.name(),
            report.executions,
            report.accepted,
            report.failures.len()
        );
        for (n, f) in report.failures.iter().enumerate() {
            println!("  {}", f.message);
            if let Some(dir) = &out {
                let path = std::path::Path::new(dir).join(format!("{}-{seed}-{n}", target.name()));
                if std::fs::create_dir_all(dir)
                    .and_then(|()| std::fs::write(&path, &f.input))
                    .is_ok()
                {
                    println!("  input saved to {}", path.display());
                }
            }
        }
        failed |= !report.failures.is_empty();
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
