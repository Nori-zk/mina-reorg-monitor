use chrono::{DateTime, Utc};
use std::time::SystemTime;

use crate::analysis::PollResult;
use crate::db::Stats;
use crate::graphql::Block;

const HR: &str =
    "──────────────────────────────────────────────────────────────────────";

pub fn render(
    blocks: &[Block],
    result: &PollResult,
    stats: &Stats,
    poll_id: u64,
    start: SystemTime,
    depth: u32,
    finality_depth: u32,
    endpoint: &str,
) {
    // Move to top-left then clear from cursor to end of screen.
    // In the alternate screen buffer this redraws in-place with no scroll or flash.
    print!("\x1b[H\x1b[J");

    let uptime = fmt_duration(start.elapsed().unwrap_or_default().as_secs());
    let now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC");

    // ── Header ───────────────────────────────────────────────────────────────
    println!("┌{HR}┐");
    println!(
        "│  Mina Reorg Monitor                              {now}  │"
    );
    println!(
        "│  {:<68}│",
        truncate(endpoint, 68)
    );
    println!(
        "│  poll #{:<6}  depth: {:<4}  finality line: {:<4}  uptime: {:<15}│",
        poll_id, depth, finality_depth, uptime
    );
    println!("└{HR}┘");

    // ── Chain snapshot (tip / finality line / oldest — 3 key rows) ───────────
    if blocks.is_empty() {
        println!("\n  (no blocks returned this poll)\n");
    } else {
        let tip_height = blocks.last().unwrap().height();
        println!();
        println!(
            "  {:>5}  {:>8}  {:>12}  {:>5}  {:<20}  {:>4}",
            "depth", "height", "slot", "epoch", "producer", "txs"
        );
        println!(
            "  {}  {}  {}  {}  {}  {}",
            "─".repeat(5),
            "─".repeat(8),
            "─".repeat(12),
            "─".repeat(5),
            "─".repeat(20),
            "─".repeat(4)
        );

        // Collect indexed depths we want to show: tip (0), finality_depth, oldest.
        let rev: Vec<&Block> = blocks.iter().rev().collect();
        let mut shown_depths: Vec<u64> = vec![0];
        let fd = finality_depth as u64;
        if fd > 0 && fd < rev.len() as u64 {
            shown_depths.push(fd);
        }
        let oldest_d = tip_height.saturating_sub(blocks[0].height());
        if oldest_d > 0 && oldest_d != fd {
            shown_depths.push(oldest_d);
        }
        shown_depths.sort_unstable();
        shown_depths.dedup();

        let mut prev_d: Option<u64> = None;
        for &d in &shown_depths {
            if let Some(p) = prev_d {
                if d > p + 1 {
                    println!("  {:>5}  …", d - p - 1);
                }
            }
            if let Some(block) = rev.get(d as usize) {
                let marker = match d {
                    0 => " ◄ tip",
                    d if d == fd => " ◄ finality line",
                    _ => "",
                };
                println!(
                    "  {:>5}  {:>8}  {:>12}  {:>5}  {:<20}  {:>4}{}",
                    d,
                    block.height(),
                    block.slot(),
                    block.epoch(),
                    truncate(block.creator(), 20),
                    block.command_transaction_count,
                    marker,
                );
            }
            prev_d = Some(d);
        }
    }

    // ── Orphan rate by depth ─────────────────────────────────────────────────
    // Finality INCREASES with depth. Orphan rate should DECREASE toward 0.
    // Denominator: total_polls (each poll observes ~one block at each depth).
    // At depth 16 the theoretical max orphan rate is 0.0769% (= 100% − 99.9231%).
    println!();
    println!(
        "  ORPHAN RATE BY DEPTH  ({} polls  |  {} unique blocks  |  {} orphaned  |  {} orphaned txs)",
        stats.total_polls, stats.total_blocks, stats.total_orphaned, stats.total_orphaned_txs,
    );
    println!();
    println!(
        "  {:>5}  {:>7}  {:>12}",
        "depth", "forks", "orphan rate"
    );
    println!(
        "  {}  {}  {}",
        "─".repeat(5),
        "─".repeat(7),
        "─".repeat(12),
    );

    // Show only depths with forks > 0, always show the finality depth,
    // and summarise all-zero depths in a single line to keep output compact.
    let denom = stats.total_polls.max(1) as f64;
    let mut zero_depths: Vec<u32> = Vec::new();

    for d in 0..=depth {
        let forks = *stats.depth_dist.get(&(d as u64)).unwrap_or(&0);
        let orphan_rate = forks as f64 / denom * 100.0;
        let is_finality = d == finality_depth;

        if forks == 0 && !is_finality {
            zero_depths.push(d);
            continue;
        }

        // Flush any accumulated zero-depth summary before printing this row.
        if !zero_depths.is_empty() {
            println!("  depths {:?}: 0 forks", fmt_depth_list(&zero_depths));
            zero_depths.clear();
        }

        let note = if is_finality {
            "  ◄ theo. max orphan rate: 0.0769%  (99.9231% finality)"
        } else {
            ""
        };
        println!("  {:>5}  {:>7}  {:>11.5}%{}", d, forks, orphan_rate, note);
    }
    if !zero_depths.is_empty() {
        println!("  depths {:?}: 0 forks", fmt_depth_list(&zero_depths));
    }

    // ── Slot gap distribution ────────────────────────────────────────────────
    println!();
    let total_transitions: u64 = stats.slot_gap_hist.values().sum();
    if total_transitions > 0 {
        let mut gaps: Vec<(u64, u64)> = stats
            .slot_gap_hist
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect();
        gaps.sort_by_key(|(g, _)| *g);

        println!(
            "  SLOT GAPS  ({} new-block transitions counted once each)",
            total_transitions
        );
        println!();
        println!(
            "  {:>10}  {:>8}  {:>7}  {}",
            "gap", "count", "freq", "bar"
        );
        println!(
            "  {}  {}  {}  {}",
            "─".repeat(10),
            "─".repeat(8),
            "─".repeat(7),
            "─".repeat(30)
        );
        for (gap, count) in &gaps {
            let missed = gap - 1;
            let label = match missed {
                0 => "0 missed".to_string(),
                1 => "1 missed".to_string(),
                n => format!("{n} missed"),
            };
            let pct = *count as f64 / total_transitions as f64 * 100.0;
            println!(
                "  {:<8}  {:>8}  {:>6.2}%  {}",
                label,
                count,
                pct,
                bar(pct, 28)
            );
        }
        if let Some(ms) = stats.avg_interval_ms {
            println!("  avg block interval: {}", fmt_duration_ms(ms));
        }
    } else {
        println!("  SLOT GAPS  (no data yet)");
    }

    // ── Fork events ──────────────────────────────────────────────────────────
    println!();
    println!(
        "  FORK EVENTS  total: {}  rate: {:.4}% of polls",
        stats.total_forks,
        stats.total_forks as f64 / stats.total_polls.max(1) as f64 * 100.0,
    );
    println!();
    if stats.recent_forks.is_empty() {
        println!("  (none detected yet)");
    } else {
        println!(
            "  {:<19}  {:>5}  {:>8}  {:>6}  {:>8}  {:<20}  orphaned → surviving",
            "time (UTC)", "depth", "height", "epoch", "txs lost", "orphaned producer"
        );
        println!(
            "  {}  {}  {}  {}  {}  {}  {}",
            "─".repeat(19),
            "─".repeat(5),
            "─".repeat(8),
            "─".repeat(6),
            "─".repeat(8),
            "─".repeat(20),
            "─".repeat(20),
        );
        for f in &stats.recent_forks {
            let dt = DateTime::from_timestamp_millis(f.ts_ms)
                .unwrap_or_default()
                .format("%Y-%m-%d %H:%M:%S");
            println!(
                "  {}  {:>5}  {:>8}  {:>6}  {:>8}  {:<20}  {}…→{}…",
                dt,
                f.depth,
                f.height,
                f.epoch,
                f.orphaned_tx_count,
                truncate(&f.orphaned_creator, 20),
                &f.orphaned_hash[..8.min(f.orphaned_hash.len())],
                &f.surviving_hash[..8.min(f.surviving_hash.len())],
            );
        }
    }

    // ── Alert for forks detected in this specific poll ───────────────────────
    if !result.fork_events.is_empty() {
        println!();
        println!("  ╔══ FORK DETECTED THIS POLL ══╗");
        for fe in &result.fork_events {
            println!(
                "  ║  depth={:<2}  h={:<8}  txs_lost={:<4}  {}…",
                fe.depth_from_tip,
                fe.height,
                fe.orphaned_tx_count,
                &fe.orphaned_hash[..8.min(fe.orphaned_hash.len())],
            );
        }
        println!("  ╚════════════════════════════╝");
    }

    println!();
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Compact representation: [0, 2, 3, 4, 17] → "0,2–4,17"
fn fmt_depth_list(depths: &[u32]) -> String {
    if depths.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut start = depths[0];
    let mut end = depths[0];
    for &d in &depths[1..] {
        if d == end + 1 {
            end = d;
        } else {
            parts.push(if start == end {
                format!("{start}")
            } else if end == start + 1 {
                format!("{start},{end}")
            } else {
                format!("{start}–{end}")
            });
            start = d;
            end = d;
        }
    }
    parts.push(if start == end {
        format!("{start}")
    } else if end == start + 1 {
        format!("{start},{end}")
    } else {
        format!("{start}–{end}")
    });
    parts.join(",")
}

fn truncate(s: &str, n: usize) -> String {
    // Safe char-boundary aware truncation.
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let end = s
            .char_indices()
            .nth(n.saturating_sub(1))
            .map(|(i, _)| i)
            .unwrap_or(s.len());
        format!("{}…", &s[..end])
    }
}

fn bar(pct: f64, width: usize) -> String {
    let filled = ((pct / 100.0) * width as f64).round() as usize;
    let filled = filled.min(width);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

pub fn fmt_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h{m:02}m{s:02}s")
    } else if m > 0 {
        format!("{m}m{s:02}s")
    } else {
        format!("{s}s")
    }
}

fn fmt_duration_ms(ms: f64) -> String {
    fmt_duration((ms / 1000.0) as u64)
}
