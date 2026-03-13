use std::collections::{HashMap, HashSet};
use crate::graphql::Block;

/// Everything derived from a single poll that gets persisted and displayed.
#[derive(Debug, Default)]
pub struct PollResult {
    /// Blocks that replaced previously-seen blocks at the same height.
    pub fork_events: Vec<ForkEvent>,
    /// Heights we had not seen before this poll.
    pub new_block_count: usize,
    /// Slot gaps for newly-seen blocks only (gap = this_slot - prev_slot).
    /// Minimum meaningful value is 1 (no missed slot).  Values > 1 mean
    /// (value - 1) slots were missed between consecutive blocks.
    /// Counted once per block, not once per poll, so there is no double-
    /// counting across overlapping 24-block windows.
    pub new_slot_gaps: Vec<u64>,
    /// Average ms between consecutive blocks in this poll's window.
    pub avg_interval_ms: Option<f64>,
}

#[derive(Debug)]
pub struct ForkEvent {
    pub height: u64,
    /// How far below the new tip the orphaned block sits.
    pub depth_from_tip: u64,
    pub orphaned_hash: String,
    pub surviving_hash: String,
    pub orphaned_tx_count: u64,
    pub orphaned_creator: String,
    pub epoch: u64,
}

/// Compare current poll's chain against the previous one and return all
/// derived metrics.  `current` must be sorted oldest → newest.
pub fn analyze(
    current: &[Block],
    prev: &Option<HashMap<u64, Block>>,
) -> PollResult {
    let mut result = PollResult::default();

    if current.is_empty() {
        return result;
    }

    let tip_height = current.last().unwrap().height();

    let prev_heights: HashSet<u64> = prev
        .iter()
        .flat_map(|m| m.keys().copied())
        .collect();

    // ── Fork detection ───────────────────────────────────────────────────────
    // For every height the previous poll knew about, check whether the current
    // poll shows a different state hash at that height.
    if let Some(prev_map) = prev {
        let current_by_height: HashMap<u64, &Block> =
            current.iter().map(|b| (b.height(), b)).collect();

        for (height, old_block) in prev_map {
            if let Some(new_block) = current_by_height.get(height) {
                if new_block.state_hash != old_block.state_hash {
                    result.fork_events.push(ForkEvent {
                        height: *height,
                        depth_from_tip: tip_height.saturating_sub(*height),
                        orphaned_hash: old_block.state_hash.clone(),
                        surviving_hash: new_block.state_hash.clone(),
                        orphaned_tx_count: old_block.command_transaction_count,
                        orphaned_creator: old_block.creator().to_string(),
                        epoch: old_block.epoch(),
                    });
                }
            }
        }
    }

    // ── New block count ──────────────────────────────────────────────────────
    result.new_block_count = current
        .iter()
        .filter(|b| !prev_heights.contains(&b.height()))
        .count();

    // ── Slot gaps (new blocks only) ──────────────────────────────────────────
    // Use consecutive pairs in the sorted chain; only record the gap when the
    // *right* block (the newer one) is new to this poll.  This ensures each
    // producer→successor transition is counted exactly once over the lifetime
    // of the monitor, even though the 24-block window overlaps between polls.
    for w in current.windows(2) {
        let newer = &w[1];
        if !prev_heights.contains(&newer.height()) {
            let gap = newer.slot().saturating_sub(w[0].slot());
            if gap > 0 {
                result.new_slot_gaps.push(gap);
            }
        }
    }

    // ── Block-to-block interval (wall clock) ─────────────────────────────────
    let deltas: Vec<f64> = current
        .windows(2)
        .filter_map(|w| {
            let d = w[1].utc_ms().saturating_sub(w[0].utc_ms()) as f64;
            if d > 0.0 { Some(d) } else { None }
        })
        .collect();
    if !deltas.is_empty() {
        result.avg_interval_ms = Some(deltas.iter().sum::<f64>() / deltas.len() as f64);
    }

    result
}
