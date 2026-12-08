#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-boot-performance — boot timing report tool.

use boot_performance as lib;
use std::process::ExitCode;

fn usage() -> ! {
    eprintln!("usage: sigmaos-boot-performance <cmd> [args]");
    eprintln!("  phases               firmware/loader/kernel/userspace breakdown");
    eprintln!("  blame [N]            slowest units (default 10)");
    eprintln!("  chain                critical-chain to default target");
    eprintln!("  all                  full report");
    std::process::exit(2);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        usage();
    }
    let Some(t) = lib::boot_timing() else {
        eprintln!("error: systemd-analyze unavailable or failed");
        return ExitCode::FAILURE;
    };
    match args[1].as_str() {
        "phases" => {
            let p = &t.phases;
            println!("firmware:   {:>8.3}s", p.firmware);
            println!("loader:     {:>8.3}s", p.loader);
            println!("kernel:     {:>8.3}s", p.kernel);
            println!("userspace:  {:>8.3}s", p.userspace);
            println!("pre-userspace: {:>6.3}s", p.pre_userspace());
            println!("total:      {:>8.3}s", p.total);
            if let Some(r) = &t.reached {
                println!("{r}");
            }
            ExitCode::SUCCESS
        }
        "blame" => {
            let n: usize = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(10);
            for b in lib::slowest(&t, n) {
                println!("{:>8.3}s  {}", b.seconds, b.unit);
            }
            ExitCode::SUCCESS
        }
        "chain" => {
            for n in &t.chain {
                let indent = "  ".repeat(n.depth);
                let at = n
                    .active_at
                    .map(|v| format!(" @{v:.3}s"))
                    .unwrap_or_default();
                let st = n
                    .start_time
                    .map(|v| format!(" +{v:.3}s"))
                    .unwrap_or_default();
                println!("{indent}{}{}{}", n.unit, at, st);
            }
            ExitCode::SUCCESS
        }
        "all" => {
            let p = &t.phases;
            println!("=== boot phases ===");
            println!("firmware {fw:.3}s  loader {ld:.3}s  kernel {ke:.3}s  userspace {us:.3}s  total {tot:.3}s",
                fw = p.firmware, ld = p.loader, ke = p.kernel, us = p.userspace, tot = p.total);
            if let Some(r) = &t.reached {
                println!("{r}");
            }
            println!("=== slowest units ===");
            for b in lib::slowest(&t, 10) {
                println!("{:>8.3}s  {}", b.seconds, b.unit);
            }
            println!("=== critical chain ===");
            for n in &t.chain {
                let indent = "  ".repeat(n.depth);
                println!("{indent}{}", n.unit);
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
