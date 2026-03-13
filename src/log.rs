//! Append-only human-readable log file.
//!
//! Produces two kinds of lines:
//!   - a brief poll summary every cycle  (always)
//!   - a detailed FORK entry             (only when a fork is detected)
//!
//! The file can be tailed live:  tail -f reorg_monitor.log
//! or grepped for forks only:    grep FORK reorg_monitor.log

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use chrono::Utc;

use crate::analysis::PollResult;
use crate::graphql::Block;

pub struct Logger {
    path: String,
}

impl Logger {
    pub fn new(path: &str) -> Self {
        Self { path: path.to_string() }
    }

    /// One-time startup banner written when the process starts.
    pub fn startup(&self, endpoint: &str, depth: u32, interval: u64, db: &str) {
        let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC");
        self.append(&format!(
            "[{ts}] === mina-reorg-monitor started | endpoint: {endpoint} | depth: {depth} | interval: {interval}s | db: {db} ==="
        ));
    }

    /// Brief one-line summary written after every successful poll.
    pub fn poll(&self, poll_id: u64, blocks: &[Block], result: &PollResult) {
        let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC");

        let tip = match blocks.last() {
            Some(b) => format!(
                "h={} slot={} epoch={}",
                b.height(), b.slot(), b.epoch()
            ),
            None => "no blocks".to_string(),
        };

        let fork_note = if result.fork_events.is_empty() {
            "no forks".to_string()
        } else {
            format!("*** {} FORK(S) ***", result.fork_events.len())
        };

        let avg_gap = result.avg_interval_ms
            .map(|ms| format!(" | avg_interval={}", fmt_duration_ms(ms)))
            .unwrap_or_default();

        self.append(&format!(
            "[{ts}] poll #{poll_id} | tip {tip} | new_blocks={} | {fork_note}{avg_gap}",
            result.new_block_count,
        ));

        // Detailed fork lines immediately follow the poll summary.
        for fe in &result.fork_events {
            self.append(&format!(
                "[{ts}] FORK depth={} h={} epoch={} | orphaned {}…/txs={} → surviving {}…",
                fe.depth_from_tip,
                fe.height,
                fe.epoch,
                &fe.orphaned_hash[..8.min(fe.orphaned_hash.len())],
                fe.orphaned_tx_count,
                &fe.surviving_hash[..8.min(fe.surviving_hash.len())],
            ));
        }
    }

    /// Error line when a poll fetch fails.
    pub fn error(&self, poll_id: u64, err: &str) {
        let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC");
        self.append(&format!("[{ts}] poll #{poll_id} ERROR: {err}"));
    }

    // ── internal ─────────────────────────────────────────────────────────────

    fn append(&self, line: &str) {
        // Open-append-close on every write so the file is always flushed and
        // another process can read it without buffering surprises.
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(Path::new(&self.path))
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{line}");
            }
            Err(e) => eprintln!("log write error: {e}"),
        }
    }
}

fn fmt_duration_ms(ms: f64) -> String {
    let secs = (ms / 1000.0) as u64;
    let m = secs / 60;
    let s = secs % 60;
    if m > 0 { format!("{m}m{s:02}s") } else { format!("{s}s") }
}
