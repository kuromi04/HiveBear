use std::sync::Arc;

use bytes::Bytes;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::error::{MeshError, Result};
use crate::peer::NodeId;
use crate::pipeline::checkpoint::CheckpointStore;
use crate::pipeline::recovery::{PipelineRecoveryCoordinator, RecoveryPlan};
use crate::protocol::MeshPipelineHandler;
use crate::scheduler::plan::InferencePlan;
use crate::transport::protocol::MeshMessage;
use crate::transport::MeshTransport;
use crate::trust::{ReputationManager, TrustVerifier};
use hivebear_inference::Token;

/// How often to save activation checkpoints (every N tokens).
const CHECKPOINT_INTERVAL: u32 = 10;

/// The initiator orchestrates a distributed inference pipeline.
///
/// It assigns layers to workers, sends activation tensors through the
/// pipeline, receives logits from the final worker, samples the next
/// token, and streams tokens to the caller.
///
/// Includes checkpoint support: every `CHECKPOINT_INTERVAL` tokens, the
/// activation tensor is saved to the `CheckpointStore` so that recovery
/// can resume from the latest checkpoint instead of restarting.
pub struct PipelineInitiator {
    transport: Arc<dyn MeshTransport>,
    plan: InferencePlan,
    local_id: NodeId,
    checkpoints: Arc<CheckpointStore>,
    /// Optional trust verifier for probabilistic output verification.
    verifier: Option<Arc<TrustVerifier>>,
    /// Optional reputation manager for recording verification results.
    reputation: Option<Arc<tokio::sync::Mutex<ReputationManager>>>,
    /// Optional automatic failover coordinator for mid-inference node drops.
    recovery: Option<Arc<PipelineRecoveryCoordinator>>,
    /// Model source string reused when reassigning layers during failover.
    model_source: Option<String>,
}

impl PipelineInitiator {
    pub fn new(transport: Arc<dyn MeshTransport>, plan: InferencePlan, local_id: NodeId) -> Self {
        Self {
            transport,
            plan,
            local_id,
            checkpoints: Arc::new(CheckpointStore::new(20)),
            verifier: None,
            reputation: None,
            recovery: None,
            model_source: None,
        }
    }

    /// Attach trust verification to this initiator.
    ///
    /// When set, the initiator will probabilistically verify peer outputs
    /// and update reputation scores. Peers that fall below the ban threshold
    /// will be disconnected.
    pub fn with_trust(
        mut self,
        verifier: Arc<TrustVerifier>,
        reputation: Arc<tokio::sync::Mutex<ReputationManager>>,
    ) -> Self {
        self.verifier = Some(verifier);
        self.reputation = Some(reputation);
        self
    }

    /// Create an initiator with an existing checkpoint store (for shared recovery).
    pub fn with_checkpoints(
        transport: Arc<dyn MeshTransport>,
        plan: InferencePlan,
        local_id: NodeId,
        checkpoints: Arc<CheckpointStore>,
    ) -> Self {
        Self {
            transport,
            plan,
            local_id,
            checkpoints,
            verifier: None,
            reputation: None,
            recovery: None,
            model_source: None,
        }
    }

    /// Attach automatic failover recovery to this initiator.
    ///
    /// Reuses the coordinator's shared `CheckpointStore` so checkpoints saved
    /// during generation are immediately available for node recovery.
    pub fn with_recovery(
        mut self,
        recovery: Arc<PipelineRecoveryCoordinator>,
        model_source: impl Into<String>,
    ) -> Self {
        self.checkpoints = Arc::clone(recovery.checkpoints());
        self.recovery = Some(recovery);
        self.model_source = Some(model_source.into());
        self
    }

    /// Get a reference to the checkpoint store.
    pub fn checkpoints(&self) -> &Arc<CheckpointStore> {
        &self.checkpoints
    }

    /// Reassign layers from a failed peer to a healthy standby peer, update
    /// the upstream peer's routing if needed, wait for acks, and replay the
    /// latest checkpoint to resume inference.
    async fn apply_recovery(
        &self,
        active_plan: &mut InferencePlan,
        failed_peer: &NodeId,
        current_token_position: u32,
    ) -> Result<RecoveryPlan> {
        let recovery = self.recovery.as_ref().ok_or_else(|| {
            MeshError::Pipeline(format!(
                "Peer {failed_peer} failed and automatic recovery is not configured"
            ))
        })?;
        let model_source = self.model_source.as_deref().unwrap_or_default();
        let recovery_plan =
            recovery.plan_recovery(active_plan, failed_peer, current_token_position)?;

        let stage_idx = recovery_plan.stage_index;
        let next_peer = recovery_plan
            .updated_plan
            .assignments
            .get(stage_idx + 1)
            .map(|a| a.peer_id.clone());

        // 1. Assign the failed stage's layers to the replacement peer.
        let assign_replacement = MeshMessage::AssignLayers {
            session_id: active_plan.session_id,
            model_id: active_plan.model_id.clone(),
            layer_range: recovery_plan.reassigned_layers.clone(),
            total_layers: active_plan.total_layers,
            model_source: model_source.to_string(),
            next_peer,
            initiator_peer: self.local_id.clone(),
        };
        self.transport
            .send(&recovery_plan.replacement_peer, assign_replacement)
            .await?;

        let mut expected_acks = 1usize;

        // 2. If there is an upstream peer, update its `next_peer` to point to the replacement.
        if stage_idx > 0 {
            let upstream = &recovery_plan.updated_plan.assignments[stage_idx - 1];
            let update_upstream = MeshMessage::AssignLayers {
                session_id: active_plan.session_id,
                model_id: active_plan.model_id.clone(),
                layer_range: upstream.layer_range.clone(),
                total_layers: active_plan.total_layers,
                model_source: model_source.to_string(),
                next_peer: Some(recovery_plan.replacement_peer.clone()),
                initiator_peer: self.local_id.clone(),
            };
            self.transport
                .send(&upstream.peer_id, update_upstream)
                .await?;
            expected_acks += 1;
        }

        // 3. Wait for reconfigured peers to acknowledge readiness.
        let mut acks_received = 0usize;
        while acks_received < expected_acks {
            let (peer_id, msg) = self.transport.recv().await?;
            match msg {
                MeshMessage::AssignLayersAck {
                    session_id,
                    ready,
                    error,
                } if session_id == active_plan.session_id => {
                    if ready {
                        debug!("Recovery peer {peer_id} ready");
                        acks_received += 1;
                    } else {
                        let err_msg = error.unwrap_or_else(|| "unknown".into());
                        return Err(MeshError::Pipeline(format!(
                            "Recovery peer {peer_id} failed to initialize: {err_msg}"
                        )));
                    }
                }
                MeshMessage::Error {
                    session_id,
                    message,
                } if session_id == Some(active_plan.session_id) => {
                    return Err(MeshError::Pipeline(format!(
                        "Recovery peer {peer_id} error: {message}"
                    )));
                }
                _ => {
                    debug!("Ignoring unrelated message from {peer_id} during recovery");
                }
            }
        }

        // 4. Replay the checkpoint activation tensor to resume inference.
        let cp = &recovery_plan.resume_checkpoint;
        let resume_msg = MeshMessage::ActivationTensor {
            session_id: active_plan.session_id,
            token_position: cp.token_position,
            data: cp.activation_data.clone(),
            shape: cp.shape.clone(),
            dtype: cp.dtype,
        };
        self.transport
            .send(&recovery_plan.resume_target_peer, resume_msg)
            .await?;

        *active_plan = recovery_plan.updated_plan.clone();
        info!(
            "Recovered session {}: replaced {} with {} and resumed at token {}",
            active_plan.session_id,
            recovery_plan.failed_peer,
            recovery_plan.replacement_peer,
            cp.token_position
        );

        Ok(recovery_plan)
    }

    /// Set up the pipeline by assigning layers to all workers.
    pub async fn setup(&self, model_source: &str) -> Result<()> {
        info!(
            "Setting up pipeline for model '{}' across {} peers",
            self.plan.model_id,
            self.plan.peer_count()
        );

        for (i, assignment) in self.plan.assignments.iter().enumerate() {
            let next_peer = self.plan.assignments.get(i + 1).map(|a| a.peer_id.clone());
            let msg = MeshMessage::AssignLayers {
                session_id: self.plan.session_id,
                model_id: self.plan.model_id.clone(),
                layer_range: assignment.layer_range.clone(),
                total_layers: self.plan.total_layers,
                model_source: model_source.to_string(),
                next_peer,
                initiator_peer: self.local_id.clone(),
            };

            self.transport.send(&assignment.peer_id, msg).await?;
        }

        // Wait for all workers to acknowledge
        let mut acks_received = 0;
        let expected = self.plan.peer_count();

        while acks_received < expected {
            let (peer_id, msg) = self.transport.recv().await?;
            match msg {
                MeshMessage::AssignLayersAck {
                    session_id,
                    ready,
                    error,
                } if session_id == self.plan.session_id => {
                    if ready {
                        debug!("Peer {peer_id} ready");
                        acks_received += 1;
                    } else {
                        let err_msg = error.unwrap_or_else(|| "unknown".into());
                        return Err(MeshError::Pipeline(format!(
                            "Peer {peer_id} failed to set up: {err_msg}"
                        )));
                    }
                }
                MeshMessage::Error {
                    session_id,
                    message,
                } if session_id == Some(self.plan.session_id) => {
                    return Err(MeshError::Pipeline(format!(
                        "Peer {peer_id} error: {message}"
                    )));
                }
                _ => {
                    // Ignore unexpected messages during setup
                    debug!("Ignoring unexpected message from {peer_id} during setup");
                }
            }
        }

        info!("All {} workers ready", expected);
        Ok(())
    }

    /// Run the distributed pipeline, yielding tokens through the returned channel.
    ///
    /// Orchestrates auto-regressive token generation by:
    /// 1. Embedding the prompt tokens via the local `pipeline_handler`.
    /// 2. Sending the resulting activation tensor to the first worker.
    /// 3. Waiting for logits from the final worker, sampling the next token,
    ///    embedding it, and feeding the activation back into the pipeline.
    /// 4. Repeating until EOS or `max_tokens` is reached.
    pub fn stream_tokens(
        self: Arc<Self>,
        prompt_tokens: Vec<u32>,
        max_tokens: u32,
        _temperature: f32,
        _top_p: f32,
        pipeline_handler: Arc<dyn MeshPipelineHandler>,
    ) -> mpsc::Receiver<Result<Token>> {
        let (tx, rx) = mpsc::channel(32);
        let session_id = self.plan.session_id;
        let mut active_plan = self.plan.clone();

        // Determine the first worker in the pipeline.
        let mut first_worker = match active_plan.assignments.first() {
            Some(a) => a.peer_id.clone(),
            None => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = tx
                        .send(Err(MeshError::Pipeline("No peers in plan".into())))
                        .await;
                });
                return rx;
            }
        };

        tokio::spawn(async move {
            // ------------------------------------------------------------------
            // Phase 1: Process prompt tokens
            // ------------------------------------------------------------------
            // Encode the prompt token ids as raw little-endian bytes and pass
            // them through the local pipeline handler (embedding + any layers
            // the initiator owns).
            let embed_result = pipeline_handler
                .forward_layers(
                    prompt_tokens.iter().flat_map(|t| t.to_le_bytes()).collect(),
                    vec![prompt_tokens.len(), 1], // shape: [seq_len, 1]
                    0,                            // dtype marker for "prompt tokens"
                    0,                            // start position
                )
                .await;

            let activation = match embed_result {
                Ok(a) => a,
                Err(e) => {
                    let _ = tx
                        .send(Err(MeshError::Pipeline(format!("Embedding failed: {e}"))))
                        .await;
                    return;
                }
            };

            // Send the initial activation through the pipeline.
            // The dtype MUST come from what the engine actually produced
            // (`activation.2`); hardcoding it mislabels the tensor and the receiving
            // stage then decodes it at the wrong element width.
            let initial_dtype = crate::transport::protocol::TensorDtype::from_u8(activation.2)
                .unwrap_or(crate::transport::protocol::TensorDtype::F32);

            // Save initial checkpoint at token 0 so early failures can still recover.
            self.checkpoints.save(
                session_id,
                0,
                Bytes::from(activation.0.clone()),
                activation.1.clone(),
                initial_dtype,
                0,
            );

            let msg = MeshMessage::ActivationTensor {
                session_id,
                token_position: 0,
                data: Bytes::from(activation.0.clone()),
                shape: activation.1.clone(),
                dtype: initial_dtype,
            };
            if let Err(e) = self.transport.send(&first_worker, msg).await {
                if self.recovery.is_some() {
                    warn!("Initial send to {first_worker} failed ({e}); attempting recovery");
                    match self
                        .apply_recovery(&mut active_plan, &first_worker, 0)
                        .await
                    {
                        Ok(rec) => {
                            first_worker = rec.updated_plan.assignments[0].peer_id.clone();
                        }
                        Err(rec_err) => {
                            let _ = tx.send(Err(rec_err)).await;
                            return;
                        }
                    }
                } else {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            }

            // ------------------------------------------------------------------
            // Phase 2: Auto-regressive generation loop
            // ------------------------------------------------------------------
            for position in 0..max_tokens {
                // Proactive health check: if a peer was marked dead between tokens,
                // fail over before waiting indefinitely for logits.
                if let Some(ref recovery) = self.recovery {
                    if let Some(dead_peer) = recovery.detect_failed_peer(&active_plan) {
                        warn!(
                            "Health monitor detected dead peer {dead_peer} at token {position}; recovering"
                        );
                        match self
                            .apply_recovery(&mut active_plan, &dead_peer, position)
                            .await
                        {
                            Ok(rec) => {
                                first_worker = rec.updated_plan.assignments[0].peer_id.clone();
                            }
                            Err(rec_err) => {
                                let _ = tx.send(Err(rec_err)).await;
                                return;
                            }
                        }
                    }
                }

                // Wait for logits from the final pipeline worker.
                let logits_data = loop {
                    match self.transport.recv().await {
                        Ok((
                            _,
                            MeshMessage::Logits {
                                session_id: sid,
                                data,
                                ..
                            },
                        )) if sid == session_id => {
                            break data;
                        }
                        Ok((peer_id, MeshMessage::Error { message, .. })) => {
                            if self.recovery.is_some()
                                && active_plan.assignment_for(&peer_id).is_some()
                            {
                                warn!(
                                    "Peer {peer_id} reported error ({message}) at token {position}; attempting failover"
                                );
                                match self
                                    .apply_recovery(&mut active_plan, &peer_id, position)
                                    .await
                                {
                                    Ok(rec) => {
                                        first_worker =
                                            rec.updated_plan.assignments[0].peer_id.clone();
                                        continue;
                                    }
                                    Err(rec_err) => {
                                        let _ = tx.send(Err(rec_err)).await;
                                        for a in &active_plan.assignments {
                                            let _ = self
                                                .transport
                                                .send(
                                                    &a.peer_id,
                                                    MeshMessage::ReleaseSession { session_id },
                                                )
                                                .await;
                                        }
                                        return;
                                    }
                                }
                            }
                            let _ = tx.send(Err(MeshError::Pipeline(message))).await;
                            // Teardown on error.
                            for a in &active_plan.assignments {
                                let _ = self
                                    .transport
                                    .send(&a.peer_id, MeshMessage::ReleaseSession { session_id })
                                    .await;
                            }
                            return;
                        }
                        Err(e) => {
                            if let Some(ref recovery) = self.recovery {
                                if let Some(dead_peer) = recovery.detect_failed_peer(&active_plan) {
                                    warn!(
                                        "Transport error ({e}) with dead peer {dead_peer}; attempting failover"
                                    );
                                    match self
                                        .apply_recovery(&mut active_plan, &dead_peer, position)
                                        .await
                                    {
                                        Ok(rec) => {
                                            first_worker =
                                                rec.updated_plan.assignments[0].peer_id.clone();
                                            continue;
                                        }
                                        Err(rec_err) => {
                                            let _ = tx.send(Err(rec_err)).await;
                                            return;
                                        }
                                    }
                                }
                            }
                            let _ = tx.send(Err(e)).await;
                            return;
                        }
                        _ => continue, // Ignore unrelated messages.
                    }
                };

                // Sample the next token from the received logits.
                let sample_result = pipeline_handler
                    .forward_layers(
                        logits_data.to_vec(),
                        vec![1], // shape marker for "sample from logits"
                        255,     // special dtype marker meaning "sample"
                        position as usize,
                    )
                    .await;

                let (token_bytes, _token_text_shape, _) = match sample_result {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx
                            .send(Err(MeshError::Pipeline(format!("Sampling failed: {e}"))))
                            .await;
                        break;
                    }
                };

                // Decode the token: first 4 bytes are the token id (u32 LE),
                // the rest is the UTF-8 text.
                let token_id = if token_bytes.len() >= 4 {
                    u32::from_le_bytes(token_bytes[..4].try_into().unwrap_or([0; 4]))
                } else {
                    0
                };
                let token_text = String::from_utf8_lossy(&token_bytes[4..]).to_string();
                let is_eos = token_text.is_empty() || token_id == 0;

                let token = Token {
                    text: token_text,
                    id: token_id,
                    logprob: None,
                    is_special: is_eos,
                };

                if tx.send(Ok(token)).await.is_err() {
                    break; // Receiver dropped.
                }
                if is_eos {
                    break;
                }

                // Embed the newly generated token and send the activation back
                // into the pipeline for the next position.
                let next_activation = pipeline_handler
                    .forward_layers(
                        token_id.to_le_bytes().to_vec(),
                        vec![1, 1], // shape: [1, 1]
                        0,          // dtype marker for single token
                        (position + 1) as usize,
                    )
                    .await;

                let activation = match next_activation {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx
                            .send(Err(MeshError::Pipeline(format!(
                                "Next embedding failed: {e}"
                            ))))
                            .await;
                        break;
                    }
                };

                // Carry the engine's real dtype, not a hardcoded guess — a checkpoint
                // restored with the wrong dtype resumes the session on garbage.
                let activation_dtype =
                    crate::transport::protocol::TensorDtype::from_u8(activation.2)
                        .unwrap_or(crate::transport::protocol::TensorDtype::F32);

                // Save checkpoint periodically for recovery
                if (position + 1) % CHECKPOINT_INTERVAL == 0 {
                    self.checkpoints.save(
                        session_id,
                        position + 1,
                        Bytes::from(activation.0.clone()),
                        activation.1.clone(),
                        activation_dtype,
                        0, // source layer (initiator-side)
                    );
                    debug!("Saved checkpoint at token position {}", position + 1);
                }

                let msg = MeshMessage::ActivationTensor {
                    session_id,
                    token_position: position + 1,
                    data: Bytes::from(activation.0),
                    shape: activation.1,
                    dtype: activation_dtype,
                };
                if let Err(e) = self.transport.send(&first_worker, msg).await {
                    if self.recovery.is_some() {
                        warn!(
                            "Send to {first_worker} failed at token {} ({e}); attempting recovery",
                            position + 1
                        );
                        match self
                            .apply_recovery(&mut active_plan, &first_worker, position + 1)
                            .await
                        {
                            Ok(rec) => {
                                first_worker = rec.updated_plan.assignments[0].peer_id.clone();
                            }
                            Err(rec_err) => {
                                let _ = tx.send(Err(rec_err)).await;
                                break;
                            }
                        }
                    } else {
                        let _ = tx.send(Err(e)).await;
                        break;
                    }
                }
            }

            // Clean up checkpoints for this session.
            self.checkpoints.clear_session(&session_id);

            // Teardown: release session on all active workers.
            for assignment in &active_plan.assignments {
                let _ = self
                    .transport
                    .send(
                        &assignment.peer_id,
                        MeshMessage::ReleaseSession { session_id },
                    )
                    .await;
            }
        });

        rx
    }

    /// Stream tokens using full-model replication.
    ///
    /// Instead of distributing layers, this sends the entire inference
    /// request to a single peer that has the full model loaded. The peer
    /// streams tokens back via `InferenceToken` messages.
    pub fn stream_tokens_replicated(
        self: Arc<Self>,
        model_id: String,
        messages_json: String,
        max_tokens: u32,
        temperature: f32,
        top_p: f32,
    ) -> mpsc::Receiver<Result<Token>> {
        let (tx, rx) = mpsc::channel(32);
        let session_id = Uuid::new_v4();

        // Pick the first peer (scheduler already ranked by capability)
        let target_peer = match self.plan.assignments.first() {
            Some(a) => a.peer_id.clone(),
            None => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = tx
                        .send(Err(MeshError::Pipeline("No peers in plan".into())))
                        .await;
                });
                return rx;
            }
        };

        tokio::spawn(async move {
            info!("Sending inference request to peer {target_peer} (session {session_id})");

            // Send inference request
            let req = MeshMessage::InferenceRequest {
                session_id,
                model_id,
                messages_json,
                max_tokens,
                temperature,
                top_p,
            };

            if let Err(e) = self.transport.send(&target_peer, req).await {
                let _ = tx
                    .send(Err(MeshError::Transport(format!(
                        "Failed to send inference request: {e}"
                    ))))
                    .await;
                return;
            }

            // Receive streamed tokens
            loop {
                match self.transport.recv().await {
                    Ok((
                        peer_id,
                        MeshMessage::InferenceToken {
                            session_id: sid,
                            text,
                            token_id,
                            is_done,
                        },
                    )) if sid == session_id => {
                        debug!("Token from {peer_id}: {text:?}");
                        let token = Token {
                            text,
                            id: token_id,
                            logprob: None,
                            is_special: is_done,
                        };
                        if tx.send(Ok(token)).await.is_err() {
                            break; // Receiver dropped
                        }
                        if is_done {
                            break;
                        }
                    }
                    Ok((
                        _,
                        MeshMessage::InferenceComplete {
                            session_id: sid,
                            error: Some(err),
                            ..
                        },
                    )) if sid == session_id => {
                        let _ = tx.send(Err(MeshError::Pipeline(err))).await;
                        break;
                    }
                    Ok((
                        _,
                        MeshMessage::InferenceComplete {
                            session_id: sid, ..
                        },
                    )) if sid == session_id => {
                        break; // Done
                    }
                    Ok((_, MeshMessage::Error { message, .. })) => {
                        let _ = tx.send(Err(MeshError::Pipeline(message))).await;
                        break;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        break;
                    }
                    _ => continue, // Ignore unrelated messages
                }
            }

            // Cleanup
            let _ = self
                .transport
                .send(&target_peer, MeshMessage::ReleaseSession { session_id })
                .await;
        });

        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::net::SocketAddr;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use crate::pipeline::health::PeerHealthMonitor;
    use crate::scheduler::plan::LayerAssignment;
    use crate::transport::protocol::TensorDtype;

    struct ScriptedTransport {
        sent: Mutex<Vec<(NodeId, MeshMessage)>>,
        incoming: Mutex<VecDeque<(NodeId, MeshMessage)>>,
    }

    impl ScriptedTransport {
        fn new(incoming: Vec<(NodeId, MeshMessage)>) -> Self {
            Self {
                sent: Mutex::new(Vec::new()),
                incoming: Mutex::new(VecDeque::from(incoming)),
            }
        }

        fn sent_messages(&self) -> Vec<(NodeId, MeshMessage)> {
            self.sent.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl MeshTransport for ScriptedTransport {
        async fn send(&self, peer: &NodeId, msg: MeshMessage) -> Result<()> {
            self.sent.lock().unwrap().push((peer.clone(), msg));
            Ok(())
        }

        async fn recv(&self) -> Result<(NodeId, MeshMessage)> {
            self.incoming
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| MeshError::Transport("scripted queue empty".into()))
        }

        async fn connect(&self, _addr: SocketAddr) -> Result<NodeId> {
            Err(MeshError::Transport("unused".into()))
        }

        async fn disconnect(&self, _peer: &NodeId) -> Result<()> {
            Ok(())
        }

        async fn listen(&self, _addr: SocketAddr) -> Result<()> {
            Ok(())
        }

        fn is_connected(&self, _peer: &NodeId) -> bool {
            true
        }

        fn peer_count(&self) -> usize {
            2
        }
    }

    struct DummyPipelineHandler;

    #[async_trait]
    impl MeshPipelineHandler for DummyPipelineHandler {
        async fn load_layers(
            &self,
            _model_id: &str,
            _layer_range: std::ops::Range<u32>,
            _total_layers: u32,
        ) -> std::result::Result<(), String> {
            Ok(())
        }

        async fn forward_layers(
            &self,
            _data: Vec<u8>,
            _shape: Vec<usize>,
            dtype: u8,
            _token_pos: usize,
        ) -> std::result::Result<(Vec<u8>, Vec<usize>, u8), String> {
            if dtype == 255 {
                // Sample marker -> return token id 42 + "ok"
                let mut out = 42u32.to_le_bytes().to_vec();
                out.extend_from_slice(b"ok");
                Ok((out, vec![1], 0))
            } else {
                // Embedding marker -> return small F16 activation tensor
                Ok((vec![1, 2, 3, 4], vec![1, 2], TensorDtype::F16.to_u8()))
            }
        }

        async fn unload_layers(&self) -> std::result::Result<(), String> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn test_stream_tokens_recovers_from_worker_failure_and_resumes() {
        let (local_id, _) = NodeId::generate();
        let (peer_a, _) = NodeId::generate();
        let (peer_b, _) = NodeId::generate();
        let (standby, _) = NodeId::generate();
        let session_id = Uuid::new_v4();

        let plan = InferencePlan {
            session_id,
            model_id: "test-model".into(),
            total_layers: 24,
            assignments: vec![
                LayerAssignment {
                    peer_id: peer_a.clone(),
                    layer_range: 0..12,
                    estimated_compute_ms: 10.0,
                    estimated_transfer_ms: 2.0,
                },
                LayerAssignment {
                    peer_id: peer_b.clone(),
                    layer_range: 12..24,
                    estimated_compute_ms: 10.0,
                    estimated_transfer_ms: 2.0,
                },
            ],
            estimated_latency_ms: 24.0,
            estimated_throughput_tok_s: 20.0,
        };

        // Scripted sequence:
        // 1. peer_b reports an error mid-inference
        // 2. standby and peer_a ack the reassigned layers
        // 3. standby returns logits after checkpoint replay
        let transport = Arc::new(ScriptedTransport::new(vec![
            (
                peer_b.clone(),
                MeshMessage::Error {
                    session_id: Some(session_id),
                    message: "worker crashed".into(),
                },
            ),
            (
                standby.clone(),
                MeshMessage::AssignLayersAck {
                    session_id,
                    ready: true,
                    error: None,
                },
            ),
            (
                peer_a.clone(),
                MeshMessage::AssignLayersAck {
                    session_id,
                    ready: true,
                    error: None,
                },
            ),
            (
                standby.clone(),
                MeshMessage::Logits {
                    session_id,
                    token_position: 0,
                    data: Bytes::from_static(&[0, 0, 128, 63]),
                    vocab_size: 1,
                },
            ),
        ]));

        let health = Arc::new(PeerHealthMonitor::with_threshold(1));
        health.track_peer(&peer_a);
        health.track_peer(&peer_b);
        let checkpoints = Arc::new(CheckpointStore::new(10));
        let recovery = Arc::new(PipelineRecoveryCoordinator::new(
            health,
            checkpoints,
            vec![standby.clone()],
        ));

        let initiator = Arc::new(
            PipelineInitiator::new(transport.clone(), plan, local_id)
                .with_recovery(recovery, "hf://test-model"),
        );

        let mut rx =
            initiator.stream_tokens(vec![1, 2, 3], 1, 0.7, 0.9, Arc::new(DummyPipelineHandler));

        let token = rx
            .recv()
            .await
            .expect("expected token")
            .expect("recovery should succeed");
        assert_eq!(token.id, 42);
        assert_eq!(token.text, "ok");

        // Verify standby received AssignLayers(12..24) and peer_a was updated to point to standby.
        let sent = transport.sent_messages();
        let standby_assigned = sent.iter().any(|(peer, msg)| {
            peer == &standby
                && matches!(
                    msg,
                    MeshMessage::AssignLayers {
                        layer_range,
                        next_peer: None,
                        ..
                    } if *layer_range == (12..24)
                )
        });
        let upstream_updated = sent.iter().any(|(peer, msg)| {
            peer == &peer_a
                && matches!(
                    msg,
                    MeshMessage::AssignLayers {
                        layer_range,
                        next_peer: Some(next),
                        ..
                    } if *layer_range == (0..12) && next == &standby
                )
        });
        assert!(
            standby_assigned,
            "standby peer must receive reassigned layers 12..24"
        );
        assert!(
            upstream_updated,
            "upstream peer_a must be rewired to standby"
        );
    }
}
