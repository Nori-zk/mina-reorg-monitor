use anyhow::Context;
use rusqlite::{params, Connection};
use std::collections::HashMap;

use crate::analysis::PollResult;
use crate::graphql::Block;

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &str) -> anyhow::Result<Self> {
        let conn = Connection::open(path).context("open SQLite database")?;
        // WAL mode for better write concurrency and crash safety.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        Ok(Self { conn })
    }

    pub fn init(&self) -> anyhow::Result<()> {
        self.conn.execute_batch(r#"
            -- One row per poll cycle.
            CREATE TABLE IF NOT EXISTS polls (
                id          INTEGER PRIMARY KEY,   -- restored across restarts
                ts_ms       INTEGER NOT NULL,      -- wall-clock UTC ms
                tip_hash    TEXT    NOT NULL,
                tip_height  INTEGER NOT NULL,
                tip_slot    INTEGER NOT NULL,
                tip_epoch   INTEGER NOT NULL,
                blocks_ret  INTEGER NOT NULL,      -- how many blocks the node returned
                new_blocks  INTEGER NOT NULL,      -- heights we had not seen before
                avg_gap_ms  REAL                   -- avg ms between consecutive blocks
            );

            -- One row per unique state hash ever seen in any bestChain response.
            CREATE TABLE IF NOT EXISTS observed_blocks (
                state_hash       TEXT    PRIMARY KEY,
                height           INTEGER NOT NULL,
                slot             INTEGER NOT NULL,
                epoch            INTEGER NOT NULL,
                creator          TEXT    NOT NULL,
                tx_count         INTEGER NOT NULL,
                utc_ms           INTEGER NOT NULL,
                first_poll_id    INTEGER NOT NULL,
                last_poll_id     INTEGER NOT NULL,
                was_orphaned     INTEGER NOT NULL DEFAULT 0,  -- boolean
                orphaned_at_depth INTEGER           -- NULL until orphaned
            );

            CREATE INDEX IF NOT EXISTS idx_ob_height ON observed_blocks(height);

            -- One row per detected fork (a block replaced at a given height).
            CREATE TABLE IF NOT EXISTS fork_events (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                poll_id           INTEGER NOT NULL,
                ts_ms             INTEGER NOT NULL,
                height            INTEGER NOT NULL,
                depth_from_tip    INTEGER NOT NULL,
                orphaned_hash     TEXT    NOT NULL,
                surviving_hash    TEXT    NOT NULL,
                orphaned_tx_count INTEGER NOT NULL,
                orphaned_creator  TEXT    NOT NULL,
                epoch             INTEGER NOT NULL
            );

            -- Running histogram of slot gaps between consecutive blocks.
            -- gap_size = surviving_slot - predecessor_slot  (minimum 1, no miss).
            -- Updated once per new block (not once per poll), so values here
            -- accumulate at the same rate as observed_blocks rows.
            CREATE TABLE IF NOT EXISTS slot_gap_hist (
                gap_size INTEGER PRIMARY KEY,
                count    INTEGER NOT NULL DEFAULT 0
            );
        "#)?;
        Ok(())
    }

    /// Highest poll id already stored (0 if none).  Used to resume cleanly
    /// after a restart without resetting the sequential poll counter.
    pub fn max_poll_id(&self) -> u64 {
        self.conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM polls", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as u64
    }

    /// Persist one poll's worth of data inside a single transaction.
    pub fn record(
        &mut self,
        poll_id: u64,
        blocks: &[Block],
        result: &PollResult,
        ts_ms: i64,
    ) -> anyhow::Result<()> {
        let tip = match blocks.last() {
            Some(b) => b,
            None => return Ok(()),
        };

        let tx = self.conn.transaction()?;

        // ── polls ────────────────────────────────────────────────────────────
        tx.execute(
            "INSERT INTO polls
                (id, ts_ms, tip_hash, tip_height, tip_slot, tip_epoch,
                 blocks_ret, new_blocks, avg_gap_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                poll_id as i64,
                ts_ms,
                tip.state_hash,
                tip.height() as i64,
                tip.slot() as i64,
                tip.epoch() as i64,
                blocks.len() as i64,
                result.new_block_count as i64,
                result.avg_interval_ms,
            ],
        )?;

        // ── observed_blocks ──────────────────────────────────────────────────
        for b in blocks {
            tx.execute(
                "INSERT INTO observed_blocks
                    (state_hash, height, slot, epoch, creator, tx_count,
                     utc_ms, first_poll_id, last_poll_id)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8)
                 ON CONFLICT(state_hash)
                     DO UPDATE SET last_poll_id = excluded.last_poll_id",
                params![
                    b.state_hash,
                    b.height() as i64,
                    b.slot() as i64,
                    b.epoch() as i64,
                    b.creator(),
                    b.command_transaction_count as i64,
                    b.utc_ms() as i64,
                    poll_id as i64,
                ],
            )?;
        }

        // ── fork_events + mark orphaned blocks ───────────────────────────────
        for fe in &result.fork_events {
            tx.execute(
                "INSERT INTO fork_events
                    (poll_id, ts_ms, height, depth_from_tip, orphaned_hash,
                     surviving_hash, orphaned_tx_count, orphaned_creator, epoch)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    poll_id as i64,
                    ts_ms,
                    fe.height as i64,
                    fe.depth_from_tip as i64,
                    fe.orphaned_hash,
                    fe.surviving_hash,
                    fe.orphaned_tx_count as i64,
                    fe.orphaned_creator,
                    fe.epoch as i64,
                ],
            )?;
            tx.execute(
                "UPDATE observed_blocks
                 SET was_orphaned = 1, orphaned_at_depth = ?1
                 WHERE state_hash = ?2",
                params![fe.depth_from_tip as i64, fe.orphaned_hash],
            )?;
        }

        // ── slot_gap_hist (aggregate new-block slot gaps) ────────────────────
        let mut gap_counts: HashMap<u64, u64> = HashMap::new();
        for &gap in &result.new_slot_gaps {
            *gap_counts.entry(gap).or_insert(0) += 1;
        }
        for (gap, cnt) in &gap_counts {
            tx.execute(
                "INSERT INTO slot_gap_hist (gap_size, count) VALUES (?1, ?2)
                 ON CONFLICT(gap_size)
                     DO UPDATE SET count = count + excluded.count",
                params![*gap as i64, *cnt as i64],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Load everything the display layer needs in one pass.
    pub fn load_stats(&self) -> anyhow::Result<Stats> {
        let total_polls: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM polls", [], |r| r.get(0))?;

        let total_blocks: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM observed_blocks", [], |r| r.get(0))?;

        let total_forks: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM fork_events", [], |r| r.get(0))?;

        let total_orphaned: u64 = self.conn.query_row(
            "SELECT COUNT(*) FROM observed_blocks WHERE was_orphaned = 1",
            [],
            |r| r.get(0),
        )?;

        let total_orphaned_txs: u64 = self.conn.query_row(
            "SELECT COALESCE(SUM(orphaned_tx_count), 0) FROM fork_events",
            [],
            |r| r.get(0),
        )?;

        // Forks per depth ────────────────────────────────────────────────────
        let mut depth_dist: HashMap<u64, u64> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT depth_from_tip, COUNT(*) FROM fork_events GROUP BY depth_from_tip",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
            })?;
            for row in rows {
                let (d, c) = row?;
                depth_dist.insert(d, c);
            }
        }

        // Slot gap histogram ─────────────────────────────────────────────────
        let mut slot_gap_hist: HashMap<u64, u64> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT gap_size, count FROM slot_gap_hist")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
            })?;
            for row in rows {
                let (g, c) = row?;
                slot_gap_hist.insert(g, c);
            }
        }

        // Recent fork events ─────────────────────────────────────────────────
        let mut recent_forks: Vec<RecentFork> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT ts_ms, height, depth_from_tip,
                        orphaned_hash, surviving_hash,
                        orphaned_tx_count, orphaned_creator, epoch
                 FROM fork_events ORDER BY id DESC LIMIT 10",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(RecentFork {
                    ts_ms: r.get(0)?,
                    height: r.get::<_, i64>(1)? as u64,
                    depth: r.get::<_, i64>(2)? as u64,
                    orphaned_hash: r.get(3)?,
                    surviving_hash: r.get(4)?,
                    orphaned_tx_count: r.get::<_, i64>(5)? as u64,
                    orphaned_creator: r.get(6)?,
                    epoch: r.get::<_, i64>(7)? as u64,
                })
            })?;
            for row in rows {
                recent_forks.push(row?);
            }
        }

        // Average block interval across all polls ────────────────────────────
        let avg_interval_ms: Option<f64> = self
            .conn
            .query_row(
                "SELECT AVG(avg_gap_ms) FROM polls WHERE avg_gap_ms IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .ok()
            .flatten();

        Ok(Stats {
            total_polls,
            total_blocks,
            total_forks,
            total_orphaned,
            total_orphaned_txs,
            depth_dist,
            slot_gap_hist,
            recent_forks,
            avg_interval_ms,
        })
    }
}

// ── Public types returned by load_stats ──────────────────────────────────────

#[derive(Debug)]
pub struct Stats {
    pub total_polls: u64,
    pub total_blocks: u64,
    pub total_forks: u64,
    pub total_orphaned: u64,
    pub total_orphaned_txs: u64,
    pub depth_dist: HashMap<u64, u64>,
    pub slot_gap_hist: HashMap<u64, u64>,
    pub recent_forks: Vec<RecentFork>,
    pub avg_interval_ms: Option<f64>,
}

#[derive(Debug)]
pub struct RecentFork {
    pub ts_ms: i64,
    pub height: u64,
    pub depth: u64,
    pub orphaned_hash: String,
    pub surviving_hash: String,
    pub orphaned_tx_count: u64,
    pub orphaned_creator: String,
    pub epoch: u64,
}
