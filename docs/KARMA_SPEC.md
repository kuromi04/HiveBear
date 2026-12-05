# HiveBear Karma & Cryptographic Proof-of-Compute Specification (`v1`)

> **Architectural note**: HiveBear is a **P2P data network with cloud discovery and signaling coordination**. Model weights, prompts, and inference tokens flow peer-to-peer over QUIC (or through an Ed25519-authenticated HTTPS relay fallback when mobile 4G/5G NAT blocks direct UDP), while the cloud coordinator provides peer discovery, NAT signaling, the Karma ledger, and relay routing.

This document specifies the exact cryptographic protocol, anti-replay guarantees, anti-fraud controls, and dispute resolution model implemented in:
- `crates/hivebear-mesh/src/karma.rs`
- `crates/hivebear-coordinator/src/main.rs`
- `crates/hivebear-mesh/src/trust/` (`TrustVerifier` and `ReputationManager`)

---

## 1. How a `WorkReceipt` Is Generated

When a **client node** finishes receiving inference tokens from a **worker node**, the client constructs a `WorkReceipt` using `WorkReceipt::sign(...)`:

```rust
pub struct WorkReceipt {
    pub client_node_id: String,   // 64-char hex Ed25519 public key of the client
    pub worker_node_id: String,   // 64-char hex Ed25519 public key of the worker
    pub tokens_processed: u64,    // Total tokens generated/served (1..=100_000)
    pub timestamp: u64,           // Unix timestamp (seconds)
    pub nonce: String,            // Random UUID v4
    pub is_lan: bool,             // True for local WiFi/LAN sessions (0 Karma sink)
    pub signature_hash: String,   // 128-char hex Ed25519 signature
}
```

- `client_node_id` is the hex-encoded 32-byte Ed25519 verifying key of the client (`NodeIdentity`).
- `nonce` is a fresh random `UUID v4` generated per receipt.
- `timestamp` is the current UTC Unix timestamp in seconds.

---

## 2. Exact Payload Signed

The client signs the canonical UTF-8 domain-separated string produced by `WorkReceipt::signing_payload()`:

```text
hivebear-karma-v1:{client_node_id}:{worker_node_id}:{tokens_processed}:{timestamp}:{nonce}:{is_lan_bit}
```

Where `{is_lan_bit}` is `1` when `is_lan == true` and `0` otherwise.

The client signs `payload.as_bytes()` with its Ed25519 private key (`ed25519_dalek::SigningKey`) and stores the 64-byte signature hex-encoded in `signature_hash`.

---

## 3. How Work Is Verified

When a receipt is submitted to `POST /karma/claim` on the coordinator, it must pass all checks in order:

1. **Self-farming block**: `client_node_id != worker_node_id` (`403 Forbidden` otherwise).
2. **Ed25519 signature verification**: `WorkReceipt::verify_signature()` decodes `client_node_id` as a 32-byte Ed25519 `VerifyingKey` and verifies `signature_hash` against `signing_payload()`. Any tampering with token counts, worker ID, LAN flag, timestamp, or nonce invalidates the signature (`403 Forbidden`).
3. **Timestamp freshness**: `|now - receipt.timestamp| <= RECEIPT_MAX_AGE_SECS` (`600` seconds / 10 minutes) to prevent replay of old receipts after cache pruning (`400 Bad Request`).
4. **Token bounds**: `1 <= tokens_processed <= MAX_TOKENS_PER_RECEIPT` (`100_000` tokens per receipt; `400 Bad Request` otherwise).

### Economy Formulas
- **Worker reward**: `1 Karma` per `10` tokens served (`TOKENS_PER_KARMA = 10`, minimum `1 Karma` for any valid non-empty response).
- **Client cloud sink**: `0 Karma` on LAN (`is_lan = true`); on remote cloud sessions, `1 Karma` per `20` tokens (`CLOUD_SPEND_TOKENS_PER_KARMA = 20`), deducted only from positive balances so `COMMUNITY` users at `0` Karma are never blocked.
- **Priority tiers**:
  - `COMMUNITY`: `0` Karma (rank 1)
  - `CONTRIBUTOR`: `>= 1` Karma (rank 2)
  - `VIP_ALPHA`: `>= 2,000` Karma (rank 3)

---

## 4. How Duplicate Rewards (Double-Claim) Are Prevented

Every receipt has a composite replay key:

```text
{client_node_id}:{nonce}:{timestamp}
```

- **Atomic claim-or-reject**: The coordinator uses a single atomic `DashMap::entry(receipt_key)` operation in `claim_karma`.
  - If `Entry::Occupied(_)`, the request is immediately rejected with `409 Conflict`.
  - If `Entry::Vacant(v)`, the key is inserted under the shard's exclusive lock **before** any Karma balance or hourly counter is mutated.
  - This eliminates TOCTOU race conditions under concurrent duplicate claims (verified by the multi-threaded `concurrent_claim_karma_allows_exact_single_claim` test).
- **Clean rollback on rate-limit**: If the subsequent hourly pair cap rejects the request (`429 Too Many Requests`), the coordinator removes the reserved `receipt_key` so the receipt is not permanently burned by a transient rate limit.
- **Persistence & pruning**: Processed receipt keys are persisted atomically to `karma_ledger.json` (write-to-temp + rename) and pruned after 24 hours (`SECONDS_PER_DAY`), which is strictly longer than `RECEIPT_MAX_AGE_SECS` (10 minutes), ensuring expired receipts can never be replayed even after pruning.

---

## 5. How Fraudulent Contributions Are Detected

HiveBear combines coordinator-side economic bounds with client-side probabilistic verification:

1. **No self-farming**: A node cannot sign a receipt awarding Karma to its own `NodeId`.
2. **Rolling hourly pair cap (anti-collusion)**: A single `(client_node_id, worker_node_id)` pair can earn at most `MAX_PAIR_KARMA_PER_HOUR = 500` Karma per rolling hour (`429 Too Many Requests`).
3. **Single-receipt cap**: No single receipt can claim more than `100,000` tokens.
4. **Weekly soft inactivity decay**: Balances above `WEEKLY_DECAY_FLOOR = 100` decay by `10%` per week of inactivity, preventing stale Karma hoarding.
5. **Probabilistic output verification (`TrustVerifier`)**: During distributed pipeline inference, the initiator probabilistically spot-checks worker outputs by comparing deterministic hashes against reference computation.

---

## 6. How Disputes Between Nodes Are Resolved

- **Client-signed authority**: Because the client signs the `WorkReceipt` only after receiving tokens, a worker cannot unilaterally mint Karma or inflate `tokens_processed` without the client's Ed25519 private key.
- **Probabilistic verification & reputation bans**: If a worker returns corrupted or adversarial activations/logits, `TrustVerifier` flags the mismatch and `ReputationManager` penalizes the worker's reputation score. Peers whose score drops below the ban threshold are disconnected and excluded from future `InferencePlan` scheduling.
- **Honest threat-model boundary**: A `WorkReceipt` proves *client-acknowledged token delivery*, not a zero-knowledge proof of exact floating-point execution. Collusion between two distinct Sybil identities is bounded by the hourly pair cap (`500` Karma/hr), receipt size limits, and weekly decay rather than eliminated cryptographically.
