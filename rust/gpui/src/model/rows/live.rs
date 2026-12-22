//! The row facts a watch patch changes in place, in flat columns beside the
//! rows. A health summary of 10k rows reads one byte per row here instead of
//! one cache line per `ResourceSummary`.

use super::{HealthSummary, PreparedRows, ResourceSummary};
use kubecove_lib::models::HealthAssessmentState;

/// The bit set for a row with restarts. The bits below hold its health state.
const RESTARTED: u8 = 1 << 3;

#[derive(Default)]
pub(super) struct LiveColumns {
    /// Each row's health state, and `RESTARTED`.
    health: Vec<u8>,
    /// The `PreparedRows::revision` that last replaced each row.
    replaced: Vec<u64>,
}

fn health_byte(row: &ResourceSummary) -> u8 {
    let state = match row.health_assessment.state {
        HealthAssessmentState::Healthy => 0,
        HealthAssessmentState::NeedsAttention => 1,
        HealthAssessmentState::Degraded => 2,
        HealthAssessmentState::NotEvaluated => 3,
        HealthAssessmentState::Unknown => 4,
    };
    state
        | if row.restarts.unwrap_or(0) > 0 {
            RESTARTED
        } else {
            0
        }
}

impl LiveColumns {
    pub(super) fn new(rows: &[ResourceSummary]) -> Self {
        Self {
            health: rows.iter().map(health_byte).collect(),
            replaced: vec![0; rows.len()],
        }
    }
}

impl PreparedRows {
    /// Counts one patch that replaced the rows at `indices`, `offset` rows
    /// further on, and refreshes their columns.
    pub(super) fn note_replaced(&mut self, offset: usize, indices: &[usize]) {
        if indices.is_empty() {
            return;
        }
        self.revision += 1;
        for &index in indices {
            let index = offset + index;
            self.live.health[index] = health_byte(&self.rows[index]);
            self.live.replaced[index] = self.revision;
        }
    }

    /// Whether a patch after `revision` of these same rows replaced row `index`.
    pub(crate) fn replaced_since(&self, index: usize, revision: u64) -> bool {
        self.live.replaced[index] > revision
    }

    /// `HealthSummary::of` the rows at `indices`.
    pub(crate) fn health_of(&self, indices: impl Iterator<Item = usize>) -> HealthSummary {
        let mut states = [0_usize; 5];
        let mut restart_evidence = 0;
        for index in indices {
            let health = self.live.health[index];
            states[usize::from(health & (RESTARTED - 1))] += 1;
            restart_evidence += usize::from(health & RESTARTED != 0);
        }
        let [healthy, attention, degraded, not_evaluated, unknown] = states;
        HealthSummary {
            total: states.iter().sum(),
            healthy,
            attention,
            degraded,
            unknown,
            not_evaluated,
            restart_evidence,
        }
    }
}
