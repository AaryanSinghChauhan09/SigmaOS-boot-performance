#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-boot-performance: boot timing analysis.
//!
//! Parses `systemd-analyze` output:
//! - `Startup finished in Xs (firmware) + Ys (loader) + Zs (kernel)
//!   + Ws (userspace) = Ts` → BootPhases breakdown
//! - `blame` table → per-unit startup durations
//! - `critical-chain` tree → dependency path to default target
//!
//! Env: SIGMAOS_SYSTEMD_ANALYZE (default "systemd-analyze").

use std::process::Command;

fn analyze() -> String {
    std::env::var("SIGMAOS_SYSTEMD_ANALYZE").unwrap_or_else(|_| "systemd-analyze".into())
}

fn run(args: &[&str]) -> Option<String> {
    let out = Command::new(analyze()).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// Boot phase breakdown (all seconds).
#[derive(Debug, Clone, Copy, Default)]
pub struct BootPhases {
    pub firmware: f64,
    pub loader: f64,
    pub kernel: f64,
    pub userspace: f64,
    pub total: f64,
}

impl BootPhases {
    /// Sum of firmware+loader+kernel (pre-userspace).
    pub fn pre_userspace(&self) -> f64 {
        self.firmware + self.loader + self.kernel
    }
}

/// Parse "Startup finished in ..." line.
/// Format: `Startup finished in 4.946s (firmware) + 3.993s (loader) +
/// 3.388s (kernel) + 12.941s (userspace) = 25.270s`
pub fn parse_startup_line(text: &str) -> Option<BootPhases> {
    let line = text.lines().find(|l| l.contains("Startup finished"))?;
    let mut phases = BootPhases::default();
    let bytes = line.as_bytes();
    let mut i = 0;
    // Scan for `NUMBERs (name)` pairs.
    while i < bytes.len() {
        // Find a digit run followed by 's' and optional space + '('.
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b's' {
                let num: f64 = line[start..i].parse().ok()?;
                i += 1;
                // skip spaces, expect '('
                while i < bytes.len() && bytes[i] == b' ' {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'(' {
                    if let Some(close) = line[i..].find(')') {
                        let name = &line[i + 1..i + close];
                        match name {
                            "firmware" => phases.firmware = num,
                            "loader" => phases.loader = num,
                            "kernel" => phases.kernel = num,
                            "userspace" => phases.userspace = num,
                            _ => {}
                        }
                        i += close + 1;
                        continue;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    // Total after '='
    if let Some(eq) = line.rfind('=') {
        let tail = line[eq + 1..].trim().trim_end_matches('s').trim();
        phases.total = tail.parse().unwrap_or(0.0);
    }
    Some(phases)
}

/// A blame row: unit + seconds.
#[derive(Debug, Clone)]
pub struct BlameEntry {
    pub unit: String,
    pub seconds: f64,
}

/// Parse `systemd-analyze blame` output: `TIMEs unit.service`.
pub fn parse_blame(text: &str) -> Vec<BlameEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let mut it = line.split_whitespace();
        let (Some(time), Some(unit)) = (it.next(), it.next()) else {
            continue;
        };
        let Some(secs) = time.strip_suffix('s').and_then(|v| v.parse::<f64>().ok()) else {
            continue;
        };
        // Skip header lines ("The time ..." has no trailing 's' number).
        if unit.contains(' ') || !unit.contains('.') {
            continue;
        }
        out.push(BlameEntry {
            unit: unit.to_string(),
            seconds: secs,
        });
    }
    out.sort_by(|a, b| {
        b.seconds
            .partial_cmp(&a.seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// A critical-chain node.
#[derive(Debug, Clone)]
pub struct ChainNode {
    /// Unit name (may include @timestamp annotations stripped).
    pub unit: String,
    /// Time when unit became active (@Ns), if present.
    pub active_at: Option<f64>,
    /// Time unit took to start (+Ns), if present.
    pub start_time: Option<f64>,
    /// Tree depth (count of leading box chars).
    pub depth: usize,
}

/// Parse `critical-chain` output into nodes.
pub fn parse_critical_chain(text: &str) -> Vec<ChainNode> {
    let mut out = Vec::new();
    for line in text.lines() {
        // Skip legend lines.
        if line.starts_with("The time") {
            continue;
        }
        // Tree glyphs: each level is 2 display columns; the unit's own
        // ├─/└─ marker sits at column 2*(depth-1). Depth = col/2 + 1.
        let char_pos = |needle: char| line.find(needle);
        let marker_col = char_pos('├')
            .or_else(|| char_pos('└'))
            .map(|b| line[..b].chars().count());
        let depth = marker_col.map(|c| c / 2 + 1).unwrap_or(0);
        // Strip everything up to and including the marker (or leading ws).
        let s = match marker_col {
            Some(_) => {
                // Skip past '├'/'└' (3 bytes) and following '─' (3 bytes).
                let b = line.find(['├', '└']).unwrap();
                let after_marker = &line[b..];
                let unit_start = after_marker
                    .find(|c: char| c != '├' && c != '└' && c != '─')
                    .unwrap_or(after_marker.len());
                &line[b + unit_start..]
            }
            None => line.trim_start(),
        };
        // s now like "unit.service @12.9s" or "unit.service"
        let mut parts = s.split_whitespace();
        let Some(unit_tok) = parts.next() else {
            continue;
        };
        let unit = unit_tok.to_string();
        if !unit.contains('.') {
            continue;
        }
        let mut active_at = None;
        let mut start_time = None;
        for tok in parts {
            if let Some(v) = tok.strip_prefix('@') {
                active_at = v.strip_suffix('s').and_then(|x| x.parse().ok());
            } else if let Some(v) = tok.strip_prefix('+') {
                start_time = v.strip_suffix('s').and_then(|x| x.parse().ok());
            }
        }
        out.push(ChainNode {
            unit,
            active_at,
            start_time,
            depth,
        });
    }
    out
}

/// Boot timing snapshot.
#[derive(Debug)]
pub struct BootTiming {
    pub phases: BootPhases,
    pub blame: Vec<BlameEntry>,
    pub chain: Vec<ChainNode>,
    /// Default target reached line ("graphical.target reached after ...").
    pub reached: Option<String>,
}

/// Fetch all timing data.
pub fn boot_timing() -> Option<BootTiming> {
    let summary = run(&[])?;
    let phases = parse_startup_line(&summary).unwrap_or_default();
    let reached = summary
        .lines()
        .find(|l| l.contains(".target reached"))
        .map(String::from);
    let blame = run(&["blame", "--no-pager"])
        .map(|t| parse_blame(&t))
        .unwrap_or_default();
    let chain = run(&["critical-chain", "--no-pager"])
        .map(|t| parse_critical_chain(&t))
        .unwrap_or_default();
    Some(BootTiming {
        phases,
        blame,
        chain,
        reached,
    })
}

/// Slowest units from blame (top N).
pub fn slowest(t: &BootTiming, n: usize) -> &[BlameEntry] {
    let end = n.min(t.blame.len());
    &t.blame[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_startup_line_real() {
        let text = "Startup finished in 4.946s (firmware) + 3.993s (loader) + 3.388s (kernel) + 12.941s (userspace) = 25.270s \n\
                    graphical.target reached after 12.921s in userspace.\n";
        let p = parse_startup_line(text).unwrap();
        assert!((p.firmware - 4.946).abs() < 0.001);
        assert!((p.loader - 3.993).abs() < 0.001);
        assert!((p.kernel - 3.388).abs() < 0.001);
        assert!((p.userspace - 12.941).abs() < 0.001);
        assert!((p.total - 25.27).abs() < 0.001);
        assert!((p.pre_userspace() - 12.327).abs() < 0.01);
    }

    #[test]
    fn parse_blame_rows() {
        let text = "10.729s gpu-manager.service\n 9.500s plymouth-quit-wait.service\n\
                    The time when unit became active...\n";
        let b = parse_blame(text);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].unit, "gpu-manager.service");
        assert!((b[0].seconds - 10.729).abs() < 0.001);
    }

    #[test]
    fn parse_chain_tree() {
        let text = "graphical.target @12.921s\n└─multi-user.target @12.921s\n  └─getty.target @12.921s\n    └─getty@tty1.service @12.921s +1.407s\n";
        let c = parse_critical_chain(text);
        assert_eq!(c.len(), 4);
        assert_eq!(c[0].unit, "graphical.target");
        assert_eq!(c[0].depth, 0);
        assert_eq!(c[3].depth, 3);
        assert_eq!(c[3].unit, "getty@tty1.service");
        assert!((c[3].active_at.unwrap() - 12.921).abs() < 0.001);
        assert!((c[3].start_time.unwrap() - 1.407).abs() < 0.001);
    }
}
