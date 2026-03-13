use anyhow::{bail, Context};
use reqwest::Client;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

// slotSinceGenesis: global slot across all hard-forks (type Globalslot in schema).
// commandTransactionCount and creatorAccount let us measure orphaned-tx impact and
// which producers tend to lose blocks.
const QUERY: &str = r#"
query BestChain($maxLength: Int!) {
    bestChain(maxLength: $maxLength) {
        stateHash
        commandTransactionCount
        creatorAccount { publicKey }
        protocolState {
            consensusState {
                blockHeight
                slotSinceGenesis
                epochCount
            }
            blockchainState {
                utcDate
            }
        }
    }
}
"#;

// Mina GraphQL scalars (Length, Globalslot, BlockTime, etc.) may come back as
// either JSON numbers or quoted strings depending on node version. Handle both.
fn de_u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    match Value::deserialize(d)? {
        Value::Number(n) => n
            .as_u64()
            .ok_or_else(|| serde::de::Error::custom("expected u64")),
        Value::String(s) => s.parse().map_err(serde::de::Error::custom),
        other => Err(serde::de::Error::custom(format!(
            "expected number or string, got {other}"
        ))),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub state_hash: String,
    pub command_transaction_count: u64,
    pub creator_account: CreatorAccount,
    pub protocol_state: ProtocolState,
}

impl Block {
    pub fn height(&self) -> u64 {
        self.protocol_state.consensus_state.block_height
    }
    pub fn slot(&self) -> u64 {
        self.protocol_state.consensus_state.slot_since_genesis
    }
    pub fn epoch(&self) -> u64 {
        self.protocol_state.consensus_state.epoch_count
    }
    /// Wall-clock timestamp in milliseconds (UTC).
    pub fn utc_ms(&self) -> u64 {
        self.protocol_state
            .blockchain_state
            .utc_date
            .parse()
            .unwrap_or(0)
    }
    pub fn creator(&self) -> &str {
        &self.creator_account.public_key
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorAccount {
    pub public_key: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolState {
    pub consensus_state: ConsensusState,
    pub blockchain_state: BlockchainState,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsensusState {
    #[serde(deserialize_with = "de_u64")]
    pub block_height: u64,
    #[serde(deserialize_with = "de_u64")]
    pub slot_since_genesis: u64,
    #[serde(deserialize_with = "de_u64")]
    pub epoch_count: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockchainState {
    /// Milliseconds since Unix epoch, returned as a string by Mina nodes.
    pub utc_date: String,
}

// ── Response envelope ────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct GqlResponse {
    data: Option<GqlData>,
    errors: Option<Vec<GqlError>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlData {
    best_chain: Vec<Block>,
}

#[derive(Debug, Deserialize)]
struct GqlError {
    message: String,
}

// ── Public API ───────────────────────────────────────────────────────────────

/// Fetch up to `max_length` blocks from the transition frontier.
/// Returns them sorted oldest → newest (by block height).
pub async fn fetch_chain(
    client: &Client,
    url: &str,
    max_length: u32,
) -> anyhow::Result<Vec<Block>> {
    let body = serde_json::json!({
        "query": QUERY,
        "variables": { "maxLength": max_length }
    });

    let resp: GqlResponse = client
        .post(url)
        .json(&body)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .context("HTTP request failed")?
        .json()
        .await
        .context("JSON parse failed")?;

    if let Some(errors) = resp.errors {
        let msgs = errors
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        bail!("GraphQL errors: {msgs}");
    }

    let mut blocks = resp
        .data
        .context("no data field in GraphQL response")?
        .best_chain;

    // Guarantee oldest-first regardless of what the node returns.
    blocks.sort_by_key(|b| b.height());

    Ok(blocks)
}
