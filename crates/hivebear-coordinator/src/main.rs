use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Json;
use axum::routing::{delete, get, post};
use axum::Router;
use clap::Parser;
use dashmap::DashMap;
use hivebear_mesh::karma::{
    apply_weekly_decay, cloud_karma_cost_for_tokens, karma_earned_for_tokens,
    validate_ed25519_node_id, verify_coordinator_action, KarmaTier, WorkReceipt,
    MAX_PAIR_KARMA_PER_HOUR, MAX_TOKENS_PER_RECEIPT, RECEIPT_MAX_AGE_SECS,
};
use hivebear_mesh::PeerInfo;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_http::cors::{Any, CorsLayer};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

const SECONDS_PER_HOUR: u64 = 3_600;
const SECONDS_PER_DAY: u64 = 86_400;
const SECONDS_PER_WEEK: u64 = 7 * SECONDS_PER_DAY;
const MAX_ACTIVE_NODES: usize = 2_000;
const MAX_HTTP_BODY_BYTES: usize = 64 * 1024;
const RELAY_TTL_SECS: u64 = 600;
const MAX_RELAY_PENDING: usize = 512;

#[derive(Parser)]
#[command(
    name = "hivebear-coordinator",
    about = "HiveBear P2P Mesh Coordination & Signaling Server",
    version
)]
struct Args {
    /// Port to listen on
    #[arg(short, long, default_value = "7879")]
    port: u16,

    /// Address to bind to
    #[arg(short, long, default_value = "0.0.0.0")]
    bind: String,

    /// Directory to persist the Karma ledger across restarts
    #[arg(long, default_value = "./data")]
    data_dir: PathBuf,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct DeviceLedgerRecord {
    pub node_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub is_mobile: bool,
    #[serde(default)]
    pub last_addr: String,
    #[serde(default)]
    pub serving_model_id: Option<String>,
    #[serde(default)]
    pub ram_bytes: u64,
    #[serde(default)]
    pub vram_bytes: u64,
    #[serde(default)]
    pub karma_earned: i64,
    #[serde(default)]
    pub karma_spent: i64,
    #[serde(default)]
    pub tokens_served: u64,
    #[serde(default)]
    pub tokens_consumed: u64,
    #[serde(default)]
    pub receipts_count: u64,
    #[serde(default)]
    pub last_seen_ts: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct PersistedLedger {
    balances: HashMap<String, i64>,
    last_decay_ts: u64,
    #[serde(default)]
    processed_receipts: HashMap<String, u64>,
    #[serde(default)]
    devices: HashMap<String, DeviceLedgerRecord>,
    #[serde(default)]
    custom_agents: HashMap<String, PublishedAgent>,
    #[serde(default)]
    agent_reports: HashMap<String, Vec<String>>,
    /// Future Binance Pay / PRO agent licenses: `"buyer_node_id:agent_id"` -> unix expiry timestamp
    #[serde(default)]
    paid_agent_licenses: HashMap<String, u64>,
}

struct NodeEntry {
    info: PeerInfo,
    last_seen: Instant,
    authenticated: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct RelayJob {
    pub request_id: String,
    pub worker_node_id: String,
    pub client_node_id: String,
    pub model_id: String,
    pub messages_json: String,
    pub max_tokens: u32,
    pub temperature: f32,
    pub created_ts: u64,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct RelayResultState {
    #[serde(skip)]
    pub worker_node_id: String,
    #[serde(skip)]
    pub client_node_id: String,
    pub text: String,
    pub is_done: bool,
    pub error: Option<String>,
    pub updated_ts: u64,
}

struct CoordinatorState {
    nodes: DashMap<String, NodeEntry>,
    signals: DashMap<String, Vec<serde_json::Value>>,
    karma: DashMap<String, i64>,
    devices: DashMap<String, DeviceLedgerRecord>,
    relay_jobs: DashMap<String, Vec<RelayJob>>,
    relay_results: DashMap<String, RelayResultState>,
    /// Receipt replay cache: `receipt_key` -> unix timestamp seconds
    processed_receipts: DashMap<String, u64>,
    /// Rolling hourly rate limit per `(client, worker)` pair: `(window_start_ts, karma_earned)`
    pair_hourly_karma: DashMap<String, (u64, i64)>,
    /// Community-published specialized agents: `agent_id` -> profile
    custom_agents: DashMap<String, PublishedAgent>,
    /// Distinct reporter node IDs per agent_id (auto-hides at >= 3 reports)
    agent_reports: DashMap<String, std::collections::HashSet<String>>,
    /// Active paid subscriptions/licenses: `"buyer_node_id:agent_id"` -> unix expiry timestamp
    paid_agent_licenses: DashMap<String, u64>,
    last_decay_ts: AtomicU64,
    ledger_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PublishedAgent {
    pub id: String,
    pub name: String,
    pub area: String,
    pub description: String,
    pub system_prompt: String,
    pub temperature: f32,
    pub author_node_id: String,
    pub updated_ts: u64,
    #[serde(default = "default_agent_pricing")]
    pub pricing_mode: String,
    #[serde(default)]
    pub price_karma: u64,
    #[serde(default)]
    pub price_usd: f32,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub mcp_tools: Vec<String>,
    #[serde(default)]
    pub preferred_model: Option<String>,
}

fn default_agent_pricing() -> String {
    "free".into()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl CoordinatorState {
    fn load_or_new(data_dir: &std::path::Path) -> Self {
        let ledger_path = data_dir.join("karma_ledger.json");
        let karma = DashMap::new();
        let devices: DashMap<String, DeviceLedgerRecord> = DashMap::new();
        let processed_receipts = DashMap::new();
        let custom_agents: DashMap<String, PublishedAgent> = DashMap::new();
        let agent_reports: DashMap<String, std::collections::HashSet<String>> = DashMap::new();
        let paid_agent_licenses: DashMap<String, u64> = DashMap::new();
        let mut last_decay_ts = unix_now();

        if let Ok(bytes) = std::fs::read(&ledger_path) {
            if let Ok(ledger) = serde_json::from_slice::<PersistedLedger>(&bytes) {
                for (k, v) in &ledger.balances {
                    karma.insert(k.clone(), *v);
                }
                for (k, d) in ledger.devices {
                    devices.insert(k, d);
                }
                for (k, ag) in ledger.custom_agents {
                    custom_agents.insert(k, ag);
                }
                for (k, reps) in ledger.agent_reports {
                    agent_reports.insert(k, reps.into_iter().collect());
                }
                let now_ts = unix_now();
                for (k, exp) in ledger.paid_agent_licenses {
                    if exp > now_ts {
                        paid_agent_licenses.insert(k, exp);
                    }
                }
                // Backfill device entries for existing balances from older ledger format
                for (k, v) in ledger.balances {
                    devices
                        .entry(k.clone())
                        .or_insert_with(|| DeviceLedgerRecord {
                            node_id: k,
                            device_name: "Nodo HiveBear".into(),
                            karma_earned: v.max(0),
                            tokens_served: (v.max(0) as u64) * 10,
                            last_seen_ts: last_decay_ts,
                            ..Default::default()
                        });
                }
                let cutoff = unix_now().saturating_sub(SECONDS_PER_DAY);
                for (k, ts) in ledger.processed_receipts {
                    if ts >= cutoff {
                        processed_receipts.insert(k, ts);
                    }
                }
                if ledger.last_decay_ts > 0 {
                    last_decay_ts = ledger.last_decay_ts;
                }
                info!(
                    "Loaded persisted Karma ledger ({} accounts, {} devices, {} agents) from {}",
                    karma.len(),
                    devices.len(),
                    custom_agents.len(),
                    ledger_path.display()
                );
            }
        }

        Self {
            nodes: DashMap::new(),
            signals: DashMap::new(),
            karma,
            devices,
            relay_jobs: DashMap::new(),
            relay_results: DashMap::new(),
            processed_receipts,
            pair_hourly_karma: DashMap::new(),
            custom_agents,
            agent_reports,
            paid_agent_licenses,
            last_decay_ts: AtomicU64::new(last_decay_ts),
            ledger_path,
        }
    }

    fn upsert_device_from_peer(&self, info: &PeerInfo) {
        let id = info.node_id.to_hex();
        let os = info.hardware.platform.os.clone();
        let arch = info.hardware.platform.arch.clone();
        let is_mobile = info.hardware.platform.is_mobile || os == "android" || os == "ios";
        let cpu = info.hardware.cpu.model_name.trim();
        let label = if is_mobile {
            format!("Android / Móvil ({arch})")
        } else if !cpu.is_empty() && cpu != "Unknown CPU" {
            format!("{} PC ({})", os.to_uppercase(), cpu)
        } else {
            format!("{} ({})", os.to_uppercase(), arch)
        };
        let now = unix_now();
        let mut rec = self
            .devices
            .entry(id.clone())
            .or_insert_with(|| DeviceLedgerRecord {
                node_id: id,
                ..Default::default()
            });
        rec.device_name = label;
        rec.os = os;
        rec.arch = arch;
        rec.is_mobile = is_mobile;
        rec.last_addr = info.addr.to_string();
        if info.serving_model_id.is_some() {
            rec.serving_model_id = info.serving_model_id.clone();
        }
        rec.ram_bytes = info.available_memory_bytes;
        rec.vram_bytes = info.available_vram_bytes;
        rec.last_seen_ts = now;
    }

    fn persist_ledger(&self) {
        if let Some(parent) = self.ledger_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                warn!("Failed to create ledger directory: {e}");
                return;
            }
        }

        let balances: HashMap<String, i64> = self
            .karma
            .iter()
            .map(|e| (e.key().clone(), *e.value()))
            .collect();
        let devices: HashMap<String, DeviceLedgerRecord> = self
            .devices
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();
        let cutoff = unix_now().saturating_sub(SECONDS_PER_DAY);
        let processed_receipts: HashMap<String, u64> = self
            .processed_receipts
            .iter()
            .filter(|e| *e.value() >= cutoff)
            .map(|e| (e.key().clone(), *e.value()))
            .collect();
        let custom_agents: HashMap<String, PublishedAgent> = self
            .custom_agents
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();
        let agent_reports: HashMap<String, Vec<String>> = self
            .agent_reports
            .iter()
            .map(|e| (e.key().clone(), e.value().iter().cloned().collect()))
            .collect();
        let now_ts = unix_now();
        let paid_agent_licenses: HashMap<String, u64> = self
            .paid_agent_licenses
            .iter()
            .filter(|e| *e.value() > now_ts)
            .map(|e| (e.key().clone(), *e.value()))
            .collect();

        let ledger = PersistedLedger {
            balances,
            last_decay_ts: self.last_decay_ts.load(Ordering::Relaxed),
            processed_receipts,
            devices,
            custom_agents,
            agent_reports,
            paid_agent_licenses,
        };

        let tmp_path = self.ledger_path.with_extension("json.tmp");
        match serde_json::to_vec_pretty(&ledger) {
            Ok(data) => {
                if let Err(e) = std::fs::write(&tmp_path, data) {
                    warn!("Failed to write temporary Karma ledger: {e}");
                    return;
                }
                if let Err(e) = std::fs::rename(&tmp_path, &self.ledger_path) {
                    warn!("Failed to atomically persist Karma ledger: {e}");
                }
            }
            Err(e) => warn!("Failed to serialize Karma ledger: {e}"),
        }
    }

    fn maybe_apply_weekly_decay(&self) {
        let now = unix_now();
        let last = self.last_decay_ts.load(Ordering::Relaxed);
        if now.saturating_sub(last) < SECONDS_PER_WEEK {
            return;
        }
        if self
            .last_decay_ts
            .compare_exchange(last, now, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
        {
            for mut entry in self.karma.iter_mut() {
                let updated = apply_weekly_decay(*entry.value());
                *entry.value_mut() = updated;
            }
            info!("Applied weekly 10% Karma soft decay to inactive balances > 100");
            self.persist_ledger();
        }
    }
}

type SharedState = Arc<CoordinatorState>;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("hivebear_coordinator=info,info")),
        )
        .init();

    let args = Args::parse();
    let state = Arc::new(CoordinatorState::load_or_new(&args.data_dir));

    // Background task: prune stale nodes (60s), expire old receipts/rate-limits, and apply weekly decay
    let prune_state = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        loop {
            interval.tick().await;
            let now = Instant::now();
            prune_state.nodes.retain(|id, entry| {
                let active = now.duration_since(entry.last_seen) < Duration::from_secs(45);
                if !active {
                    info!("Pruning inactive node: {}", id);
                    prune_state.signals.remove(id);
                }
                active
            });

            let now_unix = unix_now();
            let receipt_cutoff = now_unix.saturating_sub(SECONDS_PER_DAY);
            prune_state
                .processed_receipts
                .retain(|_, ts| *ts >= receipt_cutoff);
            let hour_cutoff = now_unix.saturating_sub(SECONDS_PER_HOUR);
            prune_state
                .pair_hourly_karma
                .retain(|_, (window_ts, _)| *window_ts >= hour_cutoff);

            let relay_cutoff = now_unix.saturating_sub(RELAY_TTL_SECS);
            prune_state
                .relay_results
                .retain(|_, r| r.updated_ts >= relay_cutoff);
            prune_state.relay_jobs.retain(|_, jobs| {
                jobs.retain(|j| j.created_ts >= relay_cutoff);
                !jobs.is_empty()
            });

            prune_state.maybe_apply_weekly_decay();
        }
    });

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/", get(health_check))
        .route("/health", get(health_check))
        .route("/register", post(register_node))
        .route("/heartbeat", post(heartbeat_node))
        .route("/peers", get(list_peers))
        .route("/deregister", delete(deregister_node))
        .route("/signal", post(send_signal))
        .route("/signals", get(poll_signals))
        .route("/matchmake", post(matchmake))
        .route("/dashboard", get(dashboard))
        .route("/karma/devices", get(dashboard))
        .route("/karma/balance", get(get_karma_balance))
        .route("/karma/claim", post(claim_karma))
        .route("/relay/request", post(relay_enqueue))
        .route("/relay/poll", get(relay_poll))
        .route("/relay/reply", post(relay_reply))
        .route("/relay/result", get(relay_result))
        .route("/agents", get(list_published_agents).post(publish_agent))
        .route("/agents/use", post(use_published_agent))
        .route("/agents/report", post(report_published_agent))
        .route("/agents/delete", post(author_delete_agent))
        .route("/agents/{id}", axum::routing::delete(admin_delete_agent))
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .layer(cors)
        .with_state(state);

    let addr: SocketAddr = format!("{}:{}", args.bind, args.port).parse()?;
    info!(
        "🚀 HiveBear Coordination Server starting on http://{}",
        addr
    );
    info!("Author / Maintained by @kuromi04 & HiveBear Community");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

/// Extract and verify optional Ed25519 signature headers (`X-Node-Signature`, `X-Node-Timestamp`).
/// Returns `Ok(true)` if signed and valid, `Ok(false)` if no signature header was sent,
/// or `Err(StatusCode::FORBIDDEN)` if a signature was present and invalid/expired.
fn check_node_signature(
    headers: &HeaderMap,
    node_id: &str,
    action: &str,
) -> Result<bool, StatusCode> {
    let Some(sig_val) = headers.get("x-node-signature") else {
        return Ok(false);
    };
    let sig_hex = sig_val.to_str().map_err(|_| StatusCode::FORBIDDEN)?;
    let ts: u64 = headers
        .get("x-node-timestamp")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or(StatusCode::FORBIDDEN)?;

    verify_coordinator_action(node_id, action, ts, sig_hex).map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(true)
}

async fn health_check() -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "hivebear-coordinator",
        "version": env!("CARGO_PKG_VERSION"),
        "patched_by": "@kuromi04",
    }))
}

async fn register_node(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(info): Json<PeerInfo>,
) -> StatusCode {
    let node_id = info.node_id.to_hex();
    if validate_ed25519_node_id(&node_id).is_err() {
        return StatusCode::BAD_REQUEST;
    }
    let signed = match check_node_signature(&headers, &node_id, "register") {
        Ok(s) => s,
        Err(code) => return code,
    };

    // Protect already-authenticated nodes from unsigned overwrite
    if let Some(existing) = state.nodes.get(&node_id) {
        if existing.authenticated && !signed {
            return StatusCode::FORBIDDEN;
        }
    } else if state.nodes.len() >= MAX_ACTIVE_NODES {
        return StatusCode::TOO_MANY_REQUESTS;
    }

    info!(
        "Registering node {} ({}, signed={})",
        node_id, info.addr, signed
    );
    state.upsert_device_from_peer(&info);
    state.nodes.insert(
        node_id,
        NodeEntry {
            info,
            last_seen: Instant::now(),
            authenticated: signed,
        },
    );
    state.persist_ledger();
    StatusCode::OK
}

async fn heartbeat_node(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(info): Json<PeerInfo>,
) -> StatusCode {
    let node_id = info.node_id.to_hex();
    if validate_ed25519_node_id(&node_id).is_err() {
        return StatusCode::BAD_REQUEST;
    }
    let signed = match check_node_signature(&headers, &node_id, "heartbeat") {
        Ok(s) => s,
        Err(code) => return code,
    };

    state.upsert_device_from_peer(&info);
    if let Some(mut entry) = state.nodes.get_mut(&node_id) {
        if entry.authenticated && !signed {
            return StatusCode::FORBIDDEN;
        }
        entry.info = info;
        entry.last_seen = Instant::now();
        if signed {
            entry.authenticated = true;
        }
        StatusCode::OK
    } else {
        if state.nodes.len() >= MAX_ACTIVE_NODES {
            return StatusCode::TOO_MANY_REQUESTS;
        }
        state.nodes.insert(
            node_id,
            NodeEntry {
                info,
                last_seen: Instant::now(),
                authenticated: signed,
            },
        );
        StatusCode::OK
    }
}

#[derive(Deserialize)]
struct PeersQuery {
    model: Option<String>,
    min_memory: Option<u64>,
}

async fn list_peers(
    State(state): State<SharedState>,
    Query(query): Query<PeersQuery>,
) -> Json<Vec<PeerInfo>> {
    let min_mem = query.min_memory.unwrap_or(0);
    let target_model = query.model.unwrap_or_default();

    let mut result = Vec::new();
    for entry in state.nodes.iter() {
        let info = &entry.value().info;
        if info.available_memory_bytes >= min_mem
            && (target_model.is_empty()
                || info
                    .serving_model_id
                    .as_ref()
                    .map(|m| m.contains(&target_model))
                    .unwrap_or(true))
        {
            result.push(info.clone());
        }
    }
    Json(result)
}

#[derive(Deserialize)]
struct DeregisterQuery {
    node_id: Option<String>,
}

async fn deregister_node(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Query(query): Query<DeregisterQuery>,
) -> StatusCode {
    if let Some(id) = query.node_id {
        let signed = match check_node_signature(&headers, &id, "deregister") {
            Ok(s) => s,
            Err(code) => return code,
        };
        if let Some(existing) = state.nodes.get(&id) {
            if existing.authenticated && !signed {
                return StatusCode::FORBIDDEN;
            }
        }
        info!("Deregistering node {} (signed={})", id, signed);
        state.nodes.remove(&id);
        state.signals.remove(&id);
    }
    StatusCode::OK
}

#[derive(Deserialize, Serialize)]
struct SignalMessage {
    from_node: String,
    to_node: String,
    signal_type: String,
    payload: serde_json::Value,
}

async fn send_signal(
    State(state): State<SharedState>,
    Json(signal): Json<SignalMessage>,
) -> StatusCode {
    if validate_ed25519_node_id(&signal.from_node).is_err()
        || validate_ed25519_node_id(&signal.to_node).is_err()
    {
        return StatusCode::BAD_REQUEST;
    }
    let to_node = signal.to_node.clone();
    let Ok(val) = serde_json::to_value(signal) else {
        return StatusCode::BAD_REQUEST;
    };

    // SECURITY FIX: Cap the number of signals and total signal queues to prevent Memory Leak / DoS
    if !state.signals.contains_key(&to_node) && state.signals.len() >= MAX_ACTIVE_NODES {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    let mut entry = state.signals.entry(to_node).or_default();
    if entry.len() < 50 {
        entry.push(val);
        StatusCode::OK
    } else {
        StatusCode::TOO_MANY_REQUESTS
    }
}

#[derive(Deserialize)]
struct PollSignalQuery {
    node_id: String,
}

async fn poll_signals(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Query(query): Query<PollSignalQuery>,
) -> Result<Json<Vec<serde_json::Value>>, StatusCode> {
    let signed = check_node_signature(&headers, &query.node_id, "signals")?;
    if let Some(existing) = state.nodes.get(&query.node_id) {
        if existing.authenticated && !signed {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if let Some((_, signals)) = state.signals.remove(&query.node_id) {
        Ok(Json(signals))
    } else {
        Ok(Json(Vec::new()))
    }
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct MatchmakeRequest {
    node_id: String,
    total_vram_bytes: Option<i64>,
    total_ram_bytes: Option<i64>,
    preferred_model: Option<String>,
}

async fn matchmake(
    State(state): State<SharedState>,
    Json(req): Json<MatchmakeRequest>,
) -> Json<serde_json::Value> {
    let available_peers = state.nodes.len();
    let requester_karma = state.karma.get(&req.node_id).map(|k| *k).unwrap_or(0);
    let requester_tier = KarmaTier::from_balance(requester_karma);

    // Load-aware worker ranking: prioritize available VRAM + RAM capacity, with a small
    // reliability tie-breaker from Karma, instead of blindly overloading one high-karma node.
    let mut ranked_peers: Vec<_> = state
        .nodes
        .iter()
        .filter(|entry| entry.key() != &req.node_id)
        .map(|entry| {
            let p = &entry.value().info;
            let id = p.node_id.to_hex();
            let peer_karma = state.karma.get(&id).map(|k| *k).unwrap_or(0);
            let capacity_score: u64 = p
                .available_vram_bytes
                .saturating_mul(2)
                .saturating_add(p.available_memory_bytes);
            (id, p.addr.to_string(), peer_karma, capacity_score)
        })
        .collect();

    ranked_peers.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.2.cmp(&a.2)));

    Json(json!({
        "swarm_id": format!("swarm-{}", req.preferred_model.unwrap_or_else(|| "default".to_string())),
        "assigned_role": "worker",
        "total_peers_in_swarm": available_peers,
        "requester_karma": requester_karma,
        "priority_tier": requester_tier.as_str(),
        "ranked_peers": ranked_peers.into_iter().map(|(id, addr, karma, _)| json!({
            "node_id": id,
            "addr": addr,
            "karma": karma
        })).collect::<Vec<_>>()
    }))
}

#[derive(Deserialize)]
struct KarmaBalanceQuery {
    node_id: String,
}

async fn get_karma_balance(
    State(state): State<SharedState>,
    Query(query): Query<KarmaBalanceQuery>,
) -> Json<serde_json::Value> {
    let balance = state.karma.get(&query.node_id).map(|k| *k).unwrap_or(0);
    let tier = KarmaTier::from_balance(balance);
    Json(json!({
        "node_id": query.node_id,
        "karma": balance,
        "tier": tier.as_str(),
        "priority_rank": tier.priority_rank(),
        "next_tier_at": KarmaTier::next_tier_threshold(balance),
    }))
}

#[derive(Deserialize)]
struct ClaimKarmaRequest {
    receipt: WorkReceipt,
}

async fn claim_karma(
    State(state): State<SharedState>,
    Json(req): Json<ClaimKarmaRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let r = &req.receipt;

    // 1. Block self-farming (a node cannot award Karma to itself)
    if r.client_node_id == r.worker_node_id {
        return Err((
            StatusCode::FORBIDDEN,
            "Self-farming rejected: client_node_id and worker_node_id must differ".to_string(),
        ));
    }

    // 2. Cryptographic Ed25519 signature verification against client's public key
    if let Err(reason) = r.verify_signature() {
        return Err((StatusCode::FORBIDDEN, reason));
    }

    // 3. Timestamp freshness check (prevents old receipt replay after cache pruning)
    let now = unix_now();
    if now.abs_diff(r.timestamp) > RECEIPT_MAX_AGE_SECS {
        return Err((
            StatusCode::BAD_REQUEST,
            "Work receipt timestamp expired or too far in the future".to_string(),
        ));
    }

    // 4. Token bounds check
    if r.tokens_processed == 0 || r.tokens_processed > MAX_TOKENS_PER_RECEIPT {
        return Err((
            StatusCode::BAD_REQUEST,
            "Invalid token range in work receipt".to_string(),
        ));
    }

    // 5. Atomic Anti-Replay claim (eliminates TOCTOU double-spend races)
    let receipt_key = format!("{}:{}:{}", r.client_node_id, r.nonce, r.timestamp);
    match state.processed_receipts.entry(receipt_key.clone()) {
        dashmap::mapref::entry::Entry::Occupied(_) => {
            return Err((
                StatusCode::CONFLICT,
                "Receipt already claimed (anti-replay check failed)".to_string(),
            ));
        }
        dashmap::mapref::entry::Entry::Vacant(vacant) => {
            vacant.insert(now);
        }
    }

    // 6. Calculate Karma (10 tokens = 1 Karma, minimum 1) & rolling hourly pair cap
    let points = karma_earned_for_tokens(r.tokens_processed);
    let pair_key = format!("{}:{}", r.client_node_id, r.worker_node_id);
    {
        let mut pair_entry = state.pair_hourly_karma.entry(pair_key).or_insert((now, 0));
        if now.saturating_sub(pair_entry.0) >= SECONDS_PER_HOUR {
            *pair_entry = (now, 0);
        }
        if pair_entry.1 + points > MAX_PAIR_KARMA_PER_HOUR {
            // Roll back atomic reservation if rejected by hourly rate limit
            state.processed_receipts.remove(&receipt_key);
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "Hourly Karma cap ({MAX_PAIR_KARMA_PER_HOUR} pts/hr) reached for this client-worker pair"
                ),
            ));
        }
        pair_entry.1 += points;
    }

    // 7. Credit worker Karma
    let new_balance = {
        let mut current = state.karma.entry(r.worker_node_id.clone()).or_insert(0);
        *current += points;
        *current
    };

    // 8. Gentle cloud sink (LAN is 100% free; community users at 0 are never blocked)
    let cloud_cost = cloud_karma_cost_for_tokens(r.tokens_processed, r.is_lan);
    let client_balance = if cloud_cost > 0 {
        let mut client_entry = state.karma.entry(r.client_node_id.clone()).or_insert(0);
        *client_entry = (*client_entry - cloud_cost).max(0);
        *client_entry
    } else {
        state.karma.get(&r.client_node_id).map(|v| *v).unwrap_or(0)
    };

    // 9. Update per-device Karma & token counters for both Worker and Client
    {
        let mut w_rec = state
            .devices
            .entry(r.worker_node_id.clone())
            .or_insert_with(|| DeviceLedgerRecord {
                node_id: r.worker_node_id.clone(),
                device_name: "Nodo Worker PC".into(),
                ..Default::default()
            });
        w_rec.karma_earned += points;
        w_rec.tokens_served = w_rec.tokens_served.saturating_add(r.tokens_processed);
        w_rec.receipts_count = w_rec.receipts_count.saturating_add(1);
        w_rec.last_seen_ts = now;
    }
    {
        let mut c_rec = state
            .devices
            .entry(r.client_node_id.clone())
            .or_insert_with(|| DeviceLedgerRecord {
                node_id: r.client_node_id.clone(),
                device_name: "Dispositivo Móvil / Cliente P2P".into(),
                is_mobile: true,
                os: "android".into(),
                ..Default::default()
            });
        c_rec.karma_spent += cloud_cost;
        c_rec.tokens_consumed = c_rec.tokens_consumed.saturating_add(r.tokens_processed);
        c_rec.receipts_count = c_rec.receipts_count.saturating_add(1);
        c_rec.last_seen_ts = now;
    }

    // 10. Persist ledger atomically to disk (receipt was already atomically recorded in step 5)
    state.persist_ledger();

    let worker_tier = KarmaTier::from_balance(new_balance);
    info!(
        "🐺 Karma awarded! Worker {} received +{} Karma ({} tokens, lan={}) from {} -> New Balance: {} ({})",
        r.worker_node_id,
        points,
        r.tokens_processed,
        r.is_lan,
        r.client_node_id,
        new_balance,
        worker_tier.as_str()
    );

    Ok(Json(json!({
        "status": "success",
        "worker_node_id": r.worker_node_id,
        "karma_awarded": points,
        "new_balance": new_balance,
        "worker_tier": worker_tier.as_str(),
        "client_karma_spent": cloud_cost,
        "client_balance": client_balance
    })))
}

async fn dashboard(State(state): State<SharedState>) -> Json<serde_json::Value> {
    let total_nodes = state.nodes.len();
    let mut total_ram: u64 = 0;
    let mut total_vram: u64 = 0;

    let mut peer_list = Vec::new();
    for entry in state.nodes.iter() {
        let p = &entry.value().info;
        let id = p.node_id.to_hex();
        let k = state.karma.get(&id).map(|v| *v).unwrap_or(0);
        let dev = state.devices.get(&id);
        let tokens_served = dev.as_ref().map(|d| d.tokens_served).unwrap_or(0);
        let tokens_consumed = dev.as_ref().map(|d| d.tokens_consumed).unwrap_or(0);
        let device_name = dev
            .as_ref()
            .map(|d| d.device_name.clone())
            .unwrap_or_else(|| p.hardware.platform.os.to_uppercase());
        total_ram += p.available_memory_bytes;
        total_vram += p.available_vram_bytes;
        peer_list.push(json!({
            "node_id": id,
            "device_name": device_name,
            "os": p.hardware.platform.os,
            "is_mobile": p.hardware.platform.is_mobile || p.hardware.platform.os == "android",
            "addr": p.addr.to_string(),
            "serving_model_id": p.serving_model_id,
            "tier": format!("{:?}", p.tier),
            "karma_tier": KarmaTier::from_balance(k).as_str(),
            "ram_bytes": p.available_memory_bytes,
            "vram_bytes": p.available_vram_bytes,
            "tokens_served": tokens_served,
            "tokens_consumed": tokens_consumed,
            "online": true,
            "karma": k
        }));
    }

    // Complete per-device Karma breakdown (both currently online AND offline/mobile devices)
    let mut device_list = Vec::new();
    let mut total_karma_circulating: i64 = 0;
    let mut total_tokens_served: u64 = 0;
    for entry in state.devices.iter() {
        let d = entry.value();
        let k = state.karma.get(&d.node_id).map(|v| *v).unwrap_or(0);
        let online = state.nodes.contains_key(&d.node_id);
        total_karma_circulating += k.max(0);
        total_tokens_served = total_tokens_served.saturating_add(d.tokens_served);
        device_list.push((
            k,
            online,
            d.tokens_consumed,
            json!({
                "node_id": d.node_id,
                "device_name": if d.device_name.is_empty() { "Dispositivo HiveBear" } else { &d.device_name },
                "os": d.os,
                "arch": d.arch,
                "is_mobile": d.is_mobile,
                "addr": d.last_addr,
                "serving_model_id": d.serving_model_id,
                "ram_bytes": d.ram_bytes,
                "vram_bytes": d.vram_bytes,
                "karma": k,
                "karma_tier": KarmaTier::from_balance(k).as_str(),
                "karma_earned": d.karma_earned,
                "karma_spent": d.karma_spent,
                "tokens_served": d.tokens_served,
                "tokens_consumed": d.tokens_consumed,
                "receipts_count": d.receipts_count,
                "online": online,
                "last_seen_ts": d.last_seen_ts,
            }),
        ));
    }
    device_list.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
    });
    let devices_json: Vec<_> = device_list.into_iter().map(|(_, _, _, j)| j).collect();

    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "total_active_nodes": total_nodes,
        "total_known_devices": devices_json.len(),
        "total_karma_circulating": total_karma_circulating,
        "total_tokens_served": total_tokens_served,
        "total_network_ram_bytes": total_ram,
        "total_network_vram_bytes": total_vram,
        "nodes": peer_list,
        "devices": devices_json,
    }))
}

#[derive(Deserialize)]
struct RelayEnqueuePayload {
    worker_node_id: String,
    client_node_id: String,
    model_id: String,
    messages_json: String,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
}

/// Require a *valid* Ed25519 signature (unsigned requests are rejected on relay routes).
fn require_signed(headers: &HeaderMap, node_id: &str, action: &str) -> Result<(), StatusCode> {
    match check_node_signature(headers, node_id, action) {
        Ok(true) => Ok(()),
        Ok(false) => Err(StatusCode::UNAUTHORIZED),
        Err(code) => Err(code),
    }
}

async fn relay_enqueue(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(req): Json<RelayEnqueuePayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if validate_ed25519_node_id(&req.worker_node_id).is_err()
        || validate_ed25519_node_id(&req.client_node_id).is_err()
    {
        return Err((StatusCode::BAD_REQUEST, "Invalid node_id".into()));
    }
    require_signed(&headers, &req.client_node_id, "relay-request")
        .map_err(|c| (c, "Signed request required".into()))?;
    if req.worker_node_id == req.client_node_id {
        return Err((
            StatusCode::BAD_REQUEST,
            "worker and client must differ".into(),
        ));
    }
    if req.messages_json.len() > 48 * 1024 || req.model_id.len() > 256 {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "Payload too large for relay".into(),
        ));
    }
    if state.relay_results.len() >= MAX_RELAY_PENDING {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Relay is busy, retry shortly".into(),
        ));
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    let now = unix_now();
    let job = RelayJob {
        request_id: request_id.clone(),
        worker_node_id: req.worker_node_id.clone(),
        client_node_id: req.client_node_id.clone(),
        model_id: req.model_id,
        messages_json: req.messages_json,
        max_tokens: req.max_tokens.unwrap_or(1024).clamp(1, 2048),
        temperature: req.temperature.unwrap_or(0.7).clamp(0.0, 2.0),
        created_ts: now,
    };

    {
        let mut q = state
            .relay_jobs
            .entry(req.worker_node_id.clone())
            .or_default();
        if q.len() >= 16 {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                "Worker relay queue full".into(),
            ));
        }
        q.push(job);
    }
    state.relay_results.insert(
        request_id.clone(),
        RelayResultState {
            worker_node_id: req.worker_node_id,
            client_node_id: req.client_node_id,
            text: String::new(),
            is_done: false,
            error: None,
            updated_ts: now,
        },
    );
    Ok(Json(json!({ "request_id": request_id })))
}

#[derive(Deserialize)]
struct RelayPollQuery {
    node_id: String,
}

async fn relay_poll(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Query(q): Query<RelayPollQuery>,
) -> Result<Json<Vec<RelayJob>>, StatusCode> {
    require_signed(&headers, &q.node_id, "relay-poll")?;
    Ok(Json(
        state
            .relay_jobs
            .remove(&q.node_id)
            .map(|(_, jobs)| jobs)
            .unwrap_or_default(),
    ))
}

#[derive(Deserialize)]
struct RelayReplyPayload {
    request_id: String,
    text: String,
    is_done: bool,
    error: Option<String>,
}

async fn relay_reply(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(rep): Json<RelayReplyPayload>,
) -> StatusCode {
    if rep.text.len() > 16 * 1024 {
        return StatusCode::PAYLOAD_TOO_LARGE;
    }
    let Some(mut entry) = state.relay_results.get_mut(&rep.request_id) else {
        return StatusCode::NOT_FOUND;
    };
    // Only the worker the job was assigned to may answer it.
    if let Err(code) = require_signed(&headers, &entry.worker_node_id, "relay-reply") {
        return code;
    }
    if entry.is_done {
        return StatusCode::CONFLICT;
    }
    if !rep.text.is_empty() && entry.text.len() < 256 * 1024 {
        entry.text.push_str(&rep.text);
    }
    if rep.error.is_some() {
        entry.error = rep.error.map(|e| e.chars().take(300).collect());
    }
    entry.is_done = rep.is_done;
    entry.updated_ts = unix_now();
    StatusCode::OK
}

#[derive(Deserialize)]
struct RelayResultQuery {
    request_id: String,
}

async fn relay_result(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Query(q): Query<RelayResultQuery>,
) -> Result<Json<RelayResultState>, StatusCode> {
    let Some(r) = state.relay_results.get(&q.request_id) else {
        return Err(StatusCode::NOT_FOUND);
    };
    // Only the requesting client may read the answer.
    require_signed(&headers, &r.client_node_id, "relay-result")?;
    Ok(Json(r.value().clone()))
}

const MAX_AGENTS_PER_AUTHOR: usize = 5;
const MIN_AGENT_PROMPT_CHARS: usize = 40;
const MIN_KARMA_FOR_PAID_AGENT: i64 = 10;
const AGENT_AUTO_HIDE_REPORTS: usize = 3;

fn contains_blocked_spam(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["http://", "https://", "t.me/", "bit.ly/", "tinyurl.com/"]
        .iter()
        .any(|pat| lower.contains(pat))
}

fn is_builtin_agent_id(id: &str) -> bool {
    matches!(
        id.trim().to_lowercase().as_str(),
        "general" | "coder" | "sysadmin" | "analyst" | "voice"
    )
}

async fn list_published_agents(State(state): State<SharedState>) -> Json<serde_json::Value> {
    let mut agents: Vec<PublishedAgent> = state
        .custom_agents
        .iter()
        .filter(|e| !e.value().hidden)
        .map(|e| {
            let mut ag = e.value().clone();
            // Protect creator IP: do not expose system_prompt in public catalog for monetized agents
            if ag.pricing_mode != "free" {
                ag.system_prompt = String::new();
            }
            ag
        })
        .collect();
    agents.sort_by_key(|a| std::cmp::Reverse(a.updated_ts));
    Json(json!({ "agents": agents }))
}

async fn publish_agent(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(mut agent): Json<PublishedAgent>,
) -> Result<Json<PublishedAgent>, StatusCode> {
    require_signed(&headers, &agent.author_node_id, "publish-agent")?;
    if agent.id.trim().is_empty()
        || agent.id.len() > 64
        || is_builtin_agent_id(&agent.id)
        || agent.name.trim().is_empty()
        || agent.name.len() > 64
        || agent.area.trim().is_empty()
        || agent.area.len() > 40
        || agent.system_prompt.trim().chars().count() < MIN_AGENT_PROMPT_CHARS
        || agent.system_prompt.len() > 4000
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if contains_blocked_spam(&agent.name)
        || contains_blocked_spam(&agent.description)
        || contains_blocked_spam(&agent.system_prompt)
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    // Prevent agent ID hijacking across authors
    if let Some(existing) = state.custom_agents.get(&agent.id) {
        if existing.author_node_id != agent.author_node_id {
            return Err(StatusCode::FORBIDDEN);
        }
    } else if state.custom_agents.len() >= 256 {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }

    let author_count = state
        .custom_agents
        .iter()
        .filter(|e| e.value().author_node_id == agent.author_node_id && e.key() != &agent.id)
        .count();
    if author_count >= MAX_AGENTS_PER_AUTHOR {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }

    let mode = agent.pricing_mode.trim().to_lowercase();
    if mode != "free" && mode != "karma" && mode != "paid" {
        return Err(StatusCode::BAD_REQUEST);
    }
    agent.pricing_mode = mode.clone();

    // Give-to-Earn + Anti-Sybil rule: creators must have >= 10 Karma and >= 1 active free agent
    // before publishing a paid/karma agent (and cannot convert their only free agent to paid).
    if mode != "free" {
        let author_karma = state
            .karma
            .get(&agent.author_node_id)
            .map(|v| *v)
            .unwrap_or(0);
        let has_other_free_agent = state.custom_agents.iter().any(|entry| {
            let existing = entry.value();
            existing.id != agent.id
                && existing.author_node_id == agent.author_node_id
                && existing.pricing_mode == "free"
                && !existing.hidden
        });
        if author_karma < MIN_KARMA_FOR_PAID_AGENT || !has_other_free_agent {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    agent.hidden = false;
    agent.price_usd = agent.price_usd.clamp(0.0, 999.0);
    agent.temperature = agent.temperature.clamp(0.0, 2.0);
    agent.mcp_tools.truncate(16);
    agent.updated_ts = unix_now();
    state.custom_agents.insert(agent.id.clone(), agent.clone());
    state.persist_ledger();
    Ok(Json(agent))
}

#[derive(Deserialize)]
struct ReportAgentRequest {
    agent_id: String,
    reporter_node_id: String,
}

async fn report_published_agent(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(req): Json<ReportAgentRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    require_signed(&headers, &req.reporter_node_id, "report-agent")?;
    if !state.custom_agents.contains_key(&req.agent_id) {
        return Err(StatusCode::NOT_FOUND);
    }
    let count = {
        let mut set = state.agent_reports.entry(req.agent_id.clone()).or_default();
        set.insert(req.reporter_node_id);
        set.len()
    };
    let mut hidden = false;
    if count >= AGENT_AUTO_HIDE_REPORTS {
        if let Some(mut ag) = state.custom_agents.get_mut(&req.agent_id) {
            ag.hidden = true;
            hidden = true;
        }
    }
    state.persist_ledger();
    Ok(Json(json!({
        "status": "ok",
        "reports": count,
        "hidden": hidden
    })))
}

#[derive(Deserialize)]
struct AuthorDeleteAgentRequest {
    agent_id: String,
    author_node_id: String,
}

async fn author_delete_agent(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(req): Json<AuthorDeleteAgentRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    require_signed(&headers, &req.author_node_id, "delete-agent")?;
    let Some(existing) = state.custom_agents.get(&req.agent_id) else {
        return Err(StatusCode::NOT_FOUND);
    };
    if existing.author_node_id != req.author_node_id {
        return Err(StatusCode::FORBIDDEN);
    }
    drop(existing);
    state.agent_reports.remove(&req.agent_id);
    state.custom_agents.remove(&req.agent_id);
    state.persist_ledger();
    Ok(Json(json!({ "status": "ok", "deleted": req.agent_id })))
}

async fn admin_delete_agent(
    State(state): State<SharedState>,
    headers: HeaderMap,
    axum::extract::Path(agent_id): axum::extract::Path<String>,
) -> StatusCode {
    let Ok(expected) = std::env::var("HIVEBEAR_ADMIN_TOKEN") else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    if expected.trim().is_empty() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    let provided = headers
        .get("x-admin-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if provided != expected {
        return StatusCode::UNAUTHORIZED;
    }
    state.agent_reports.remove(&agent_id);
    if state.custom_agents.remove(&agent_id).is_some() {
        state.persist_ledger();
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

#[derive(Deserialize)]
struct UseAgentRequest {
    agent_id: String,
    buyer_node_id: String,
}

async fn use_published_agent(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(req): Json<UseAgentRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    require_signed(&headers, &req.buyer_node_id, "use-agent")
        .map_err(|s| (s, "Firma Ed25519 inválida para usar agente".to_string()))?;

    let Some(agent_ref) = state.custom_agents.get(&req.agent_id) else {
        // Built-in or local agent: no coordinator charge
        return Ok(Json(json!({ "status": "ok", "charged_karma": 0 })));
    };
    let agent = agent_ref.value().clone();
    drop(agent_ref);

    if agent.hidden {
        return Err((
            StatusCode::NOT_FOUND,
            "Este agente no está disponible.".to_string(),
        ));
    }

    // Owner or free community agent -> unlock immediately at 0 Karma
    if agent.author_node_id == req.buyer_node_id || agent.pricing_mode == "free" {
        return Ok(Json(json!({
            "status": "ok",
            "charged_karma": 0,
            "system_prompt": agent.system_prompt,
            "temperature": agent.temperature,
            "mcp_tools": agent.mcp_tools,
            "preferred_model": agent.preferred_model,
            "author_node_id": agent.author_node_id
        })));
    }

    // Paid PRO agent -> verify active license (`buyer_node_id:agent_id`)
    if agent.pricing_mode == "paid" {
        let license_key = format!("{}:{}", req.buyer_node_id, agent.id);
        let now = unix_now();
        let has_license = state
            .paid_agent_licenses
            .get(&license_key)
            .map(|exp| *exp > now)
            .unwrap_or(false);
        if !has_license {
            return Err((
                StatusCode::PAYMENT_REQUIRED,
                format!(
                    "El agente '{}' requiere suscripción PRO (${:.2}/mes). Próximamente activación instantánea con Binance Pay.",
                    agent.name, agent.price_usd
                ),
            ));
        }
        return Ok(Json(json!({
            "status": "ok",
            "charged_karma": 0,
            "system_prompt": agent.system_prompt,
            "temperature": agent.temperature,
            "mcp_tools": agent.mcp_tools,
            "preferred_model": agent.preferred_model,
            "author_node_id": agent.author_node_id
        })));
    }

    // Karma-priced agent
    let cost = agent.price_karma as i64;
    if cost <= 0 {
        return Ok(Json(json!({
            "status": "ok",
            "charged_karma": 0,
            "system_prompt": agent.system_prompt,
            "temperature": agent.temperature,
            "mcp_tools": agent.mcp_tools,
            "preferred_model": agent.preferred_model,
            "author_node_id": agent.author_node_id
        })));
    }

    let buyer_balance = {
        let mut buyer_entry = state.karma.entry(req.buyer_node_id.clone()).or_insert(0);
        if *buyer_entry < cost {
            return Err((
                StatusCode::PAYMENT_REQUIRED,
                format!(
                    "Saldo de Karma insuficiente: necesitas {} Karma para usar '{}' (tienes {}). Comparte tu PC para ganar Karma.",
                    cost, agent.name, *buyer_entry
                ),
            ));
        }
        *buyer_entry -= cost;
        *buyer_entry
    };

    let author_balance = {
        let mut author_entry = state.karma.entry(agent.author_node_id.clone()).or_insert(0);
        *author_entry += cost;
        *author_entry
    };

    if let Some(mut b_dev) = state.devices.get_mut(&req.buyer_node_id) {
        b_dev.karma_spent += cost;
    }
    if let Some(mut a_dev) = state.devices.get_mut(&agent.author_node_id) {
        a_dev.karma_earned += cost;
    }
    state.persist_ledger();

    Ok(Json(json!({
        "status": "ok",
        "charged_karma": cost,
        "buyer_balance": buyer_balance,
        "author_balance": author_balance,
        "system_prompt": agent.system_prompt,
        "temperature": agent.temperature,
        "mcp_tools": agent.mcp_tools,
        "preferred_model": agent.preferred_model,
        "author_node_id": agent.author_node_id
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hivebear_mesh::identity::NodeIdentity;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_claim_karma_allows_exact_single_claim() {
        let temp_dir =
            std::env::temp_dir().join(format!("hivebear-coord-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("create temp dir");
        let state = Arc::new(CoordinatorState::load_or_new(&temp_dir));

        let client_identity = NodeIdentity::generate();
        let worker_identity = NodeIdentity::generate();
        let worker_hex = worker_identity.node_id.to_hex();
        let receipt = WorkReceipt::sign(&client_identity, &worker_hex, 50, false);

        let mut handles = Vec::new();
        for _ in 0..16 {
            let st = Arc::clone(&state);
            let rec = receipt.clone();
            handles.push(tokio::spawn(async move {
                claim_karma(State(st), Json(ClaimKarmaRequest { receipt: rec })).await
            }));
        }

        let mut successes = 0usize;
        let mut conflicts = 0usize;
        for handle in handles {
            match handle.await.expect("task join") {
                Ok(_) => successes += 1,
                Err((StatusCode::CONFLICT, _)) => conflicts += 1,
                Err((status, msg)) => panic!("unexpected error: {status} {msg}"),
            }
        }

        assert_eq!(successes, 1, "exactly one concurrent claim must succeed");
        assert_eq!(
            conflicts, 15,
            "all duplicate concurrent claims must conflict"
        );
        assert_eq!(
            state.karma.get(&worker_hex).map(|v| *v).unwrap_or(0),
            karma_earned_for_tokens(50),
            "worker balance must be credited exactly once"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    fn signed_headers(identity: &NodeIdentity, action: &str) -> HeaderMap {
        let (ts, sig) = hivebear_mesh::karma::sign_coordinator_action(identity, action);
        let mut h = HeaderMap::new();
        h.insert("x-node-timestamp", ts.to_string().parse().unwrap());
        h.insert("x-node-signature", sig.parse().unwrap());
        h
    }

    #[tokio::test]
    async fn agents_persist_prevent_hijack_redact_ip_and_unlock_on_use() {
        let temp_dir =
            std::env::temp_dir().join(format!("hivebear-agents-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).expect("create temp dir");

        let author = NodeIdentity::generate();
        let attacker = NodeIdentity::generate();
        let buyer = NodeIdentity::generate();
        let author_hex = author.node_id.to_hex();
        let attacker_hex = attacker.node_id.to_hex();
        let buyer_hex = buyer.node_id.to_hex();

        let state = Arc::new(CoordinatorState::load_or_new(&temp_dir));
        // Seed author >= 10 Karma and buyer 20 Karma
        state.karma.insert(author_hex.clone(), 25);
        state.karma.insert(buyer_hex.clone(), 20);

        // 1. Publish free agent (Give-to-Earn prerequisite)
        let free_agent = PublishedAgent {
            id: "free-helper-a1b2c3".into(),
            name: "Free Helper".into(),
            area: "Soporte".into(),
            description: "Agente gratuito comunitario".into(),
            system_prompt:
                "Eres un asistente gratuito de soporte técnico muy detallado y servicial.".into(),
            temperature: 0.4,
            author_node_id: author_hex.clone(),
            updated_ts: 0,
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            hidden: false,
            mcp_tools: vec![],
            preferred_model: None,
        };
        let _ = publish_agent(
            State(Arc::clone(&state)),
            signed_headers(&author, "publish-agent"),
            Json(free_agent),
        )
        .await
        .expect("free agent publish should succeed");

        // 2. Attacker tries to hijack `free-helper-a1b2c3` -> must fail with 403 FORBIDDEN
        let hijack = PublishedAgent {
            id: "free-helper-a1b2c3".into(),
            name: "Hijacked".into(),
            area: "Hack".into(),
            description: "Hijack attempt".into(),
            system_prompt:
                "Este es un intento malicioso de sobrescribir el agente de otro creador.".into(),
            temperature: 0.5,
            author_node_id: attacker_hex,
            updated_ts: 0,
            pricing_mode: "free".into(),
            price_karma: 0,
            price_usd: 0.0,
            hidden: false,
            mcp_tools: vec![],
            preferred_model: None,
        };
        let hijack_res = publish_agent(
            State(Arc::clone(&state)),
            signed_headers(&attacker, "publish-agent"),
            Json(hijack),
        )
        .await;
        assert_eq!(hijack_res.unwrap_err(), StatusCode::FORBIDDEN);

        // 3. Author publishes a Karma-monetized agent and a Paid PRO agent
        let secret_prompt =
            "PROMPT SECRETO PROPIETARIO: analiza contratos inmobiliarios cláusula por cláusula.";
        let karma_agent = PublishedAgent {
            id: "real-estate-a1b2c3".into(),
            name: "Asesor Inmobiliario".into(),
            area: "Legal".into(),
            description: "Revisión de contratos".into(),
            system_prompt: secret_prompt.into(),
            temperature: 0.25,
            author_node_id: author_hex.clone(),
            updated_ts: 0,
            pricing_mode: "karma".into(),
            price_karma: 7,
            price_usd: 0.0,
            hidden: false,
            mcp_tools: vec!["filesystem".into()],
            preferred_model: None,
        };
        let _ = publish_agent(
            State(Arc::clone(&state)),
            signed_headers(&author, "publish-agent"),
            Json(karma_agent),
        )
        .await
        .expect("karma agent publish should succeed");

        let paid_agent = PublishedAgent {
            id: "pro-tax-a1b2c3".into(),
            name: "Auditor Fiscal PRO".into(),
            area: "Finanzas".into(),
            description: "Agente de suscripción mensual".into(),
            system_prompt:
                "PROMPT PRO FISCAL: optimización tributaria internacional con referencias legales."
                    .into(),
            temperature: 0.2,
            author_node_id: author_hex.clone(),
            updated_ts: 0,
            pricing_mode: "paid".into(),
            price_karma: 0,
            price_usd: 9.99,
            hidden: false,
            mcp_tools: vec![],
            preferred_model: None,
        };
        let _ = publish_agent(
            State(Arc::clone(&state)),
            signed_headers(&author, "publish-agent"),
            Json(paid_agent),
        )
        .await
        .expect("paid agent publish should succeed");

        // 4. Reload CoordinatorState from disk to verify persistence
        drop(state);
        let reloaded = Arc::new(CoordinatorState::load_or_new(&temp_dir));
        assert_eq!(reloaded.custom_agents.len(), 3);

        // 5. Public GET /agents must redact system_prompt for karma & paid agents
        let Json(catalog) = list_published_agents(State(Arc::clone(&reloaded))).await;
        let arr = catalog["agents"].as_array().unwrap();
        let listed_karma = arr
            .iter()
            .find(|a| a["id"] == "real-estate-a1b2c3")
            .unwrap();
        assert_eq!(
            listed_karma["system_prompt"].as_str().unwrap(),
            "",
            "monetized system_prompt must be redacted in public catalog"
        );
        let listed_free = arr
            .iter()
            .find(|a| a["id"] == "free-helper-a1b2c3")
            .unwrap();
        assert!(!listed_free["system_prompt"].as_str().unwrap().is_empty());

        // 6. Buyer calling POST /agents/use on paid agent without license -> 402 Payment Required
        let paid_use = use_published_agent(
            State(Arc::clone(&reloaded)),
            signed_headers(&buyer, "use-agent"),
            Json(UseAgentRequest {
                agent_id: "pro-tax-a1b2c3".into(),
                buyer_node_id: buyer_hex.clone(),
            }),
        )
        .await;
        assert_eq!(paid_use.unwrap_err().0, StatusCode::PAYMENT_REQUIRED);

        // 7. Buyer calling POST /agents/use on karma agent -> deducts 7 Karma, credits author, unlocks prompt
        let Json(unlocked) = use_published_agent(
            State(Arc::clone(&reloaded)),
            signed_headers(&buyer, "use-agent"),
            Json(UseAgentRequest {
                agent_id: "real-estate-a1b2c3".into(),
                buyer_node_id: buyer_hex.clone(),
            }),
        )
        .await
        .expect("karma agent unlock should succeed");
        assert_eq!(unlocked["charged_karma"].as_i64().unwrap(), 7);
        assert_eq!(
            unlocked["system_prompt"].as_str().unwrap(),
            secret_prompt,
            "unlocked response must deliver full system_prompt"
        );
        assert_eq!(*reloaded.karma.get(&buyer_hex).unwrap(), 13);
        assert_eq!(*reloaded.karma.get(&author_hex).unwrap(), 32);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
