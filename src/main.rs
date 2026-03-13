mod analysis;
mod db;
mod display;
mod graphql;
mod log;

use std::collections::HashMap;
use std::io::Write as _;
use std::time::{ Duration, Instant, SystemTime };

use anyhow::Context;
use clap::Parser;
use tokio::time::sleep;

#[derive(Parser, Debug)]
#[command(
    name = "mina-reorg-monitor",
    about = "Long-running monitor for Mina chain forks and reorg depth statistics.\n\
             Polls bestChain, persists data to SQLite, renders a live terminal view,\n\
             and appends a human-readable log file."
)]
struct Args {
    /// Mina node GraphQL endpoint.
    #[arg(long, default_value = "https://api.minascan.io/node/devnet/v1/graphql")]
    endpoint: String,

    /// Number of blocks to request via bestChain(maxLength).
    /// Use 24 to observe beyond the theoretical 16-block finality threshold.
    #[arg(long, default_value_t = 24)]
    depth: u32,

    /// Depth at which a block is considered finalized (display marker only).
    #[arg(long, default_value_t = 16)]
    finality_depth: u32,

    /// Seconds between polls.
    #[arg(long, default_value_t = 60)]
    interval: u64,

    /// Path to the SQLite database file.
    /// Created on first run; existing data is preserved on restart.
    #[arg(long, default_value = "reorg_monitor.db")]
    db: String,

    /// Path to the append-only human-readable log file.
    /// Tail this file for a live text feed: tail -f reorg_monitor.log
    #[arg(long, default_value = "reorg_monitor.log")]
    log: String,
}

// Enter the terminal's alternate screen buffer and hide the cursor.
// This makes the display refresh in-place rather than scrolling.
fn enter_alternate_screen() {
    print!("\x1b[?1049h\x1b[?25l");
    let _ = std::io::stdout().flush();
}

// Return to the normal screen buffer and restore the cursor.
fn exit_alternate_screen() {
    print!("\x1b[?1049l\x1b[?25h");
    let _ = std::io::stdout().flush();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    let mut db = db::Db::open(&args.db).context("open database")?;
    db.init().context("initialise schema")?;

    let mut poll_id: u64 = db.max_poll_id();

    let logger = log::Logger::new(&args.log);
    logger.startup(&args.endpoint, args.depth, args.interval, &args.db);

    let client = reqwest::Client
        ::builder()
        .user_agent("mina-reorg-monitor/0.1")
        .build()
        .context("build HTTP client")?;

    let start = SystemTime::now();
    let mut prev_chain: Option<HashMap<u64, graphql::Block>> = None;

    enter_alternate_screen();

    // Use select! so Ctrl+C triggers a clean exit that restores the terminal.
    let run = async {
        loop {
            let poll_start = Instant::now();
            poll_id += 1;

            let ts_ms = chrono::Utc::now().timestamp_millis();

            match graphql::fetch_chain(&client, &args.endpoint, args.depth).await {
                Ok(blocks) => {
                    let result = analysis::analyze(&blocks, &prev_chain);

                    if let Err(e) = db.record(poll_id, &blocks, &result, ts_ms) {
                        eprintln!("DB write error on poll #{poll_id}: {e:#}");
                    }

                    logger.poll(poll_id, &blocks, &result);

                    match db.load_stats() {
                        Ok(stats) =>
                            display::render(
                                &blocks,
                                &result,
                                &stats,
                                poll_id,
                                start,
                                args.depth,
                                args.finality_depth,
                                &args.endpoint
                            ),
                        Err(e) => eprintln!("Stats load error: {e:#}"),
                    }

                    prev_chain = Some(
                        blocks
                            .into_iter()
                            .map(|b| (b.height(), b))
                            .collect()
                    );
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    logger.error(poll_id, &msg);
                    // Still render so the terminal stays up-to-date, then wait.
                }
            }

            let elapsed = poll_start.elapsed();
            let wait = Duration::from_secs(args.interval).saturating_sub(elapsed);
            if !wait.is_zero() {
                sleep(wait).await;
            }
        }
    };

    tokio::select! {
        _ = run => {}
        _ = tokio::signal::ctrl_c() => {}
    }

    exit_alternate_screen();
    println!("mina-reorg-monitor stopped. data in: {}  log: {}", args.db, args.log);
    Ok(())
}
