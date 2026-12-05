use std::ops::Range;
use std::sync::{Arc, Mutex};

use tracing::{info, warn};

use crate::error::{MeshError, Result};
use crate::peer::NodeId;
use crate::pipeline::checkpoint::{ActivationCheckpoint, CheckpointStore};
use crate::pipeline::health::PeerHealthMonitor;
use crate::scheduler::plan::InferencePlan;

/// Result of planning an automatic node failover during distributed inference.
#[derive(Debug, Clone)]
pub struct RecoveryPlan {
    pub failed_peer: NodeId,
    pub replacement_peer: NodeId,
    pub reassigned_layers: Range<u32>,
    /// Index of the reassigned stage inside `updated_plan.assignments`.
    pub stage_index: usize,
    pub updated_plan: InferencePlan,
    /// Checkpoint used to resume inference without restarting from token 0.
    pub resume_checkpoint: ActivationCheckpoint,
    /// Peer that should receive `resume_checkpoint` to continue the pipeline.
    pub resume_target_peer: NodeId,
}

/// Coordinates automatic failure detection, layer reassignment, and checkpoint
/// resumption when a pipeline worker drops mid-inference.
pub struct PipelineRecoveryCoordinator {
    health: Arc<PeerHealthMonitor>,
    checkpoints: Arc<CheckpointStore>,
    standby_peers: Mutex<Vec<NodeId>>,
}

impl PipelineRecoveryCoordinator {
    pub fn new(
        health: Arc<PeerHealthMonitor>,
        checkpoints: Arc<CheckpointStore>,
        standby_peers: Vec<NodeId>,
    ) -> Self {
        Self {
            health,
            checkpoints,
            standby_peers: Mutex::new(standby_peers),
        }
    }

    /// Add a standby peer to the replacement pool.
    pub fn register_standby(&self, peer_id: NodeId) {
        let mut pool = self.standby_peers.lock().unwrap_or_else(|e| e.into_inner());
        if !pool.contains(&peer_id) {
            pool.push(peer_id);
        }
    }

    /// Access the underlying peer health monitor.
    pub fn health(&self) -> &Arc<PeerHealthMonitor> {
        &self.health
    }

    /// Access the shared checkpoint store.
    pub fn checkpoints(&self) -> &Arc<CheckpointStore> {
        &self.checkpoints
    }

    /// Return the first peer in `plan` currently marked dead by `PeerHealthMonitor`.
    pub fn detect_failed_peer(&self, plan: &InferencePlan) -> Option<NodeId> {
        plan.assignments
            .iter()
            .find(|assignment| self.health.is_dead(&assignment.peer_id))
            .map(|assignment| assignment.peer_id.clone())
    }

    /// Plan failover for `failed_peer`: select a healthy standby peer, reassign
    /// the failed layer range, and locate the best checkpoint to resume from.
    pub fn plan_recovery(
        &self,
        plan: &InferencePlan,
        failed_peer: &NodeId,
        current_token_position: u32,
    ) -> Result<RecoveryPlan> {
        let stage_index = plan
            .assignments
            .iter()
            .position(|a| &a.peer_id == failed_peer)
            .ok_or_else(|| {
                MeshError::Pipeline(format!(
                    "Failed peer {failed_peer} is not part of active plan"
                ))
            })?;

        let reassigned_layers = plan.assignments[stage_index].layer_range.clone();

        let replacement_peer = {
            let mut pool = self.standby_peers.lock().unwrap_or_else(|e| e.into_inner());
            let candidate_idx = pool.iter().position(|candidate| {
                candidate != failed_peer
                    && !self.health.is_dead(candidate)
                    && !plan.assignments.iter().any(|a| &a.peer_id == candidate)
            });

            match candidate_idx {
                Some(idx) => pool.remove(idx),
                None => {
                    warn!(
                        "No healthy standby peer available to replace {failed_peer} (layers {:?})",
                        reassigned_layers
                    );
                    return Err(MeshError::Pipeline(format!(
                        "No healthy standby peer available to replace {failed_peer}"
                    )));
                }
            }
        };

        let mut updated_plan = plan.clone();
        updated_plan.assignments[stage_index].peer_id = replacement_peer.clone();

        // Prefer a checkpoint at the exact entry boundary of the failed stage;
        // fall back to layer 0 (initiator boundary) if only initiator checkpoints exist.
        let resume_checkpoint = self
            .checkpoints
            .latest_at_layer(
                &plan.session_id,
                current_token_position,
                reassigned_layers.start,
            )
            .or_else(|| {
                self.checkpoints
                    .latest_at_layer(&plan.session_id, current_token_position, 0)
            })
            .ok_or_else(|| {
                MeshError::Pipeline(format!(
                    "No checkpoint available to resume session {} at or before token {}",
                    plan.session_id, current_token_position
                ))
            })?;

        let resume_target_peer = updated_plan
            .assignments
            .iter()
            .find(|a| a.layer_range.start == resume_checkpoint.source_layer)
            .or_else(|| updated_plan.assignments.first())
            .map(|a| a.peer_id.clone())
            .ok_or_else(|| MeshError::Pipeline("Updated plan has no peers".into()))?;

        self.health.track_peer(&replacement_peer);

        info!(
            "Planned failover for session {}: {} -> {} (layers {:?}, resume token {} at layer {})",
            plan.session_id,
            failed_peer,
            replacement_peer,
            reassigned_layers,
            resume_checkpoint.token_position,
            resume_checkpoint.source_layer
        );

        Ok(RecoveryPlan {
            failed_peer: failed_peer.clone(),
            replacement_peer,
            reassigned_layers,
            stage_index,
            updated_plan,
            resume_checkpoint,
            resume_target_peer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use uuid::Uuid;

    use crate::scheduler::plan::LayerAssignment;
    use crate::transport::protocol::TensorDtype;

    fn make_plan(peer_a: NodeId, peer_b: NodeId) -> InferencePlan {
        InferencePlan {
            session_id: Uuid::new_v4(),
            model_id: "test-model".into(),
            total_layers: 24,
            assignments: vec![
                LayerAssignment {
                    peer_id: peer_a,
                    layer_range: 0..12,
                    estimated_compute_ms: 10.0,
                    estimated_transfer_ms: 2.0,
                },
                LayerAssignment {
                    peer_id: peer_b,
                    layer_range: 12..24,
                    estimated_compute_ms: 10.0,
                    estimated_transfer_ms: 2.0,
                },
            ],
            estimated_latency_ms: 24.0,
            estimated_throughput_tok_s: 20.0,
        }
    }

    #[test]
    fn test_detect_and_plan_recovery_at_stage_boundary() {
        let (peer_a, _) = NodeId::generate();
        let (peer_b, _) = NodeId::generate();
        let (standby, _) = NodeId::generate();
        let plan = make_plan(peer_a.clone(), peer_b.clone());

        let health = Arc::new(PeerHealthMonitor::with_threshold(2));
        health.track_peer(&peer_a);
        health.track_peer(&peer_b);
        health.record_ping_failure(&peer_b);
        health.record_ping_failure(&peer_b);

        let checkpoints = Arc::new(CheckpointStore::new(10));
        checkpoints.save(
            plan.session_id,
            10,
            Bytes::from_static(&[1, 2]),
            vec![1, 2],
            TensorDtype::F16,
            0,
        );
        checkpoints.save(
            plan.session_id,
            10,
            Bytes::from_static(&[9, 8]),
            vec![1, 2],
            TensorDtype::F16,
            12,
        );

        let coordinator =
            PipelineRecoveryCoordinator::new(health, checkpoints, vec![standby.clone()]);

        let detected = coordinator.detect_failed_peer(&plan).unwrap();
        assert_eq!(detected, peer_b);

        let recovery = coordinator.plan_recovery(&plan, &detected, 12).unwrap();
        assert_eq!(recovery.replacement_peer, standby);
        assert_eq!(recovery.reassigned_layers, 12..24);
        assert_eq!(recovery.resume_checkpoint.source_layer, 12);
        assert_eq!(recovery.resume_checkpoint.activation_data.as_ref(), &[9, 8]);
        assert_eq!(recovery.resume_target_peer, standby);
        assert_eq!(recovery.updated_plan.assignments[1].peer_id, standby);
    }

    #[test]
    fn test_recovery_falls_back_to_layer_zero_checkpoint() {
        let (peer_a, _) = NodeId::generate();
        let (peer_b, _) = NodeId::generate();
        let (standby, _) = NodeId::generate();
        let plan = make_plan(peer_a.clone(), peer_b.clone());

        let health = Arc::new(PeerHealthMonitor::with_threshold(1));
        let checkpoints = Arc::new(CheckpointStore::new(10));
        checkpoints.save(
            plan.session_id,
            5,
            Bytes::from_static(&[7, 7]),
            vec![1, 2],
            TensorDtype::F32,
            0,
        );

        let coordinator =
            PipelineRecoveryCoordinator::new(health, checkpoints, vec![standby.clone()]);

        let recovery = coordinator.plan_recovery(&plan, &peer_b, 8).unwrap();
        assert_eq!(recovery.resume_checkpoint.source_layer, 0);
        assert_eq!(recovery.resume_checkpoint.token_position, 5);
        assert_eq!(recovery.resume_target_peer, peer_a);
    }

    #[test]
    fn test_recovery_skips_dead_standby_peers() {
        let (peer_a, _) = NodeId::generate();
        let (peer_b, _) = NodeId::generate();
        let (dead_standby, _) = NodeId::generate();
        let (healthy_standby, _) = NodeId::generate();
        let plan = make_plan(peer_a, peer_b.clone());

        let health = Arc::new(PeerHealthMonitor::with_threshold(1));
        health.track_peer(&dead_standby);
        health.record_ping_failure(&dead_standby);

        let checkpoints = Arc::new(CheckpointStore::new(10));
        checkpoints.save(
            plan.session_id,
            0,
            Bytes::from_static(&[1]),
            vec![1],
            TensorDtype::F16,
            0,
        );

        let coordinator = PipelineRecoveryCoordinator::new(
            health,
            checkpoints,
            vec![dead_standby, healthy_standby.clone()],
        );

        let recovery = coordinator.plan_recovery(&plan, &peer_b, 0).unwrap();
        assert_eq!(recovery.replacement_peer, healthy_standby);
    }
}
