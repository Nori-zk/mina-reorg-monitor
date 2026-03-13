# mina-reorg-monitor

Long-running monitor for Mina chain fork and reorg statistics.

Polls `bestChain` from a Mina node's GraphQL endpoint, detects block replacements
(orphans/reorgs), and accumulates data across restarts into a local SQLite database.
The primary goal is to empirically verify the theoretical 99.9231% finality confidence
at depth 16 — and to understand at what depths (if any) forks actually occur.

---

## What it measures

| Metric                   | Description                                                                                                                                                                     |
| ------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Fork events**          | Any time a block previously seen at height H is replaced by a different block at the same height                                                                                |
| **Fork depth**           | How far below the tip the replaced block was when the fork was detected                                                                                                         |
| **Orphan rate by depth** | Per-depth fork rate (forks / total polls). Should decrease toward 0 as depth increases. Only one theoretical anchor exists: depth 16 → max 0.0769% (= 100% − 99.9231% finality) |
| **Slot gaps**            | Distribution of `slot[i+1] - slot[i]` between consecutive blocks (gap > 1 = missed slot)                                                                                        |
| **Block interval**       | Average wall-clock time between blocks (from `utcDate`)                                                                                                                         |
| **Orphaned txs**         | Transaction count in each orphaned block                                                                                                                                        |
| **Orphaned producers**   | Which validator produced each orphaned block                                                                                                                                    |

All data is written to a SQLite database and survives restarts. The terminal view
is reprinted every poll cycle.

---

## Building

Requires Rust (stable). The SQLite library is bundled — no system dependency needed.

```bash
cd tools/mina-reorg-monitor
cargo build --release
```

The binary is at `target/release/mina-reorg-monitor`.

To cross-compile for a Linux server from macOS:

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
# binary: target/x86_64-unknown-linux-musl/release/mina-reorg-monitor
```

---

## Running

```bash
./target/release/mina-reorg-monitor [OPTIONS]
```

### Options

| Flag                   | Default                                          | Description                                                |
| ---------------------- | ------------------------------------------------ | ---------------------------------------------------------- |
| `--endpoint <URL>`     | `https://api.minascan.io/node/devnet/v1/graphql` | Mina node GraphQL URL                                      |
| `--depth <N>`          | `24`                                             | `bestChain(maxLength)` — how many blocks to fetch per poll |
| `--finality-depth <N>` | `16`                                             | Depth marked as finality line in the display               |
| `--interval <secs>`    | `60`                                             | Seconds between polls                                      |
| `--db <path>`          | `reorg_monitor.db`                               | SQLite database file (created if absent)                   |
| `--log <path>`         | `reorg_monitor.log`                              | Append-only human-readable log file                        |

### Examples

Default — devnet, 24 blocks, 60s poll:

```bash
./target/release/mina-reorg-monitor
```

Custom endpoint, faster polling for testing:

```bash
./target/release/mina-reorg-monitor \
  --endpoint https://your-node.example.com/graphql \
  --interval 30
```

Follow the log file live (no SQLite needed):

```bash
tail -f reorg_monitor.log
```

Grep for fork events only:

```bash
grep FORK reorg_monitor.log
```

Run in the background (terminal display goes to alternate screen; log file persists):

```bash
nohup ./target/release/mina-reorg-monitor \
  --db /var/data/reorg_monitor.db \
  --log /var/data/reorg_monitor.log \
  > /dev/null 2>&1 &
```

Keep running across reboots with systemd (example unit file):

```ini
[Unit]
Description=Mina Reorg Monitor
After=network.target

[Service]
ExecStart=/opt/mina-reorg-monitor \
  --db /var/data/reorg_monitor.db \
  --interval 60
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
```

---

## Terminal output

```
┌──────────────────────────────────────────────────────────────────────┐
│  Mina Reorg Monitor                              2026-03-04 12:07:39 UTC  │
│  https://api.minascan.io/node/devnet/v1/graphql                        │
│  poll #136     depth: 24    finality line: 16    uptime: 2h15m30s    │
└──────────────────────────────────────────────────────────────────────┘

  depth    height          slot  epoch  producer               txs
  ─────  ────────  ────────────  ─────  ────────────────────  ────
      0    501500        779100     46  B62qjC91sRWBqABxgX8…     2 ◄ tip
      1    501499        779098     46  B62qpfgnUm7zVqi8MJH…     0
     ...
     16    501484        779062     46  B62qjSaiEMhN9RyJSvw…     5 ◄ finality line
     ...
     23    501477        779041     46  B62qmM4HnDHDwVXqBdC…     1

  ORPHAN RATE BY DEPTH  (136 polls  |  387 unique blocks  |  2 orphaned  |  3 orphaned txs)

  depth    forks   orphan rate
  ─────  ───────  ────────────
      0        0      0.00000%
      1        2      1.47059%
      2        0      0.00000%
     ...
     16        0      0.00000%  ◄ theo. max orphan rate: 0.0769%  (99.9231% finality)
     ...
     23        0      0.00000%
     24        0      0.00000%

  SLOT GAPS  (363 new-block transitions counted once each)

           gap     count     freq  bar
  ──────────  ────────  ───────  ──────────────────────────────
  0 missed       221   60.88%  █████████████████░░░░░░░░░░░░░
  1 missed        63   17.36%  █████░░░░░░░░░░░░░░░░░░░░░░░░░
  2 missed        47   12.95%  ████░░░░░░░░░░░░░░░░░░░░░░░░░░
  3 missed        18    4.96%  █░░░░░░░░░░░░░░░░░░░░░░░░░░░░░
  4 missed        14    3.86%  █░░░░░░░░░░░░░░░░░░░░░░░░░░░░░
  avg block interval: 3m45s

  FORK EVENTS  total: 2  rate: 1.4706% of polls

  time (UTC)           depth   height  epoch  txs lost  orphaned producer      orphaned → surviving
  ───────────────────  ─────  ────────  ──────  ────────  ────────────────────  ────────────────────
  2026-03-04 10:12:33      1    501210      46         2  B62qjC91sRWBqABxgX8…  3NKabc12…→3NKdef34…
  2026-03-04 08:45:11      1    501088      46         1  B62qpfgnUm7zVqi8MJH…  3NK99900…→3NKaaa11…
```

---

## Database schema

The SQLite file can be queried directly with any SQLite client (`sqlite3`, DBeaver, etc.).

```sql
-- All polls (one row per cycle)
SELECT * FROM polls ORDER BY id DESC LIMIT 10;

-- All detected fork events
SELECT datetime(ts_ms/1000, 'unixepoch') as time, depth_from_tip, height,
       orphaned_hash, surviving_hash, orphaned_tx_count, orphaned_creator
FROM fork_events ORDER BY id DESC;

-- Empirical finality curve
SELECT depth_from_tip as depth,
       COUNT(*) as forks,
       ROUND(COUNT(*) * 100.0 / (SELECT COUNT(*) FROM polls), 5) || '%' as fork_rate
FROM fork_events
GROUP BY depth_from_tip ORDER BY depth_from_tip;

-- Slot gap distribution
SELECT gap_size,
       count,
       ROUND(count * 100.0 / (SELECT SUM(count) FROM slot_gap_hist), 2) || '%' as freq
FROM slot_gap_hist ORDER BY gap_size;

-- Producers with the most orphaned blocks
SELECT orphaned_creator, COUNT(*) as orphans, SUM(orphaned_tx_count) as total_txs_lost
FROM fork_events GROUP BY orphaned_creator ORDER BY orphans DESC;
```

---

## Design notes

**Slot gap counting** — each block-to-block slot gap is recorded exactly once, when the
newer block first appears in a poll. The 24-block window overlaps between consecutive
polls, so only newly-seen blocks contribute to the histogram. This prevents inflating
counts over a long run.

**Terminal display** — the monitor uses the terminal's alternate screen buffer
(`\x1b[?1049h`) so the view refreshes in-place on every poll without scrolling.
Pressing Ctrl+C restores the normal screen and prints the database/log paths.
The alternate screen is widely supported (xterm, iTerm2, Terminal.app, most SSH clients).

**Log file** — every poll appends one summary line. Every fork appends an additional
`FORK` line immediately after. The log file is plain text, always flushed, and safe to
`tail -f` from another terminal or forward to a log aggregator. Fork lines are easily
grep-able: `grep FORK reorg_monitor.log`.

**Fork detection** — on each poll, the height→stateHash map is compared against the
previous poll. Any height where the hash differs is a fork. The depth recorded is
`new_tip_height - orphaned_block_height`.

**Restart behaviour** — the poll counter resumes from `MAX(id)` in the database.
The first poll after a restart has no previous chain to diff against, so no fork
detection occurs for that one poll. All historical counts continue accumulating.

**Orphan rate direction** — finality _increases_ with depth; orphan rate _decreases_.
Depth 0 (tip) is the most volatile — a 1-deep reorg replaces the tip block. Depth 16
is the theoretical finality threshold. The only published anchor point is depth 16:
Mina's Ouroboros analysis gives a maximum orphan rate of 0.0769% (= 100% − 99.9231%).
No per-depth theoretical values exist for intermediate depths, so none are shown.

**Orphan rate denominator** — `total_polls`. Each poll observes approximately one block
at each depth, so `forks_at_depth_D / total_polls` is the probability of observing a
replacement at that depth in any given poll. An empirical rate of 0.000% at depth 16
after thousands of polls is strong evidence consistent with the 99.9231% guarantee.
