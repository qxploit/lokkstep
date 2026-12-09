//! Time-based access changes: expired assignments and holdings whose start
//! or end moment has passed.
//!
//! Correctness does not depend on this task: resolution already filters by
//! time, and cached grants expire at the next such moment. The sweeper makes
//! the audit log and the events complete: it revokes expired assignments
//! (`assignment.expired`, revoked at their expiry time) and writes the
//! `position.holder_started` / `holder_ended` and `derived.*` entries of
//! future-dated holdings once their moment arrives.
//!
//! Each workspace is processed in its own transaction, under the same
//! workspace row lock and organisation lock as the services, so the sweeper
//! never interleaves with an admin's change. Every step is guarded in SQL
//! (`revoked_at IS NULL`, `start_applied_at IS NULL`...), so two instances
//! sweeping at once still apply each item exactly once.

use std::{sync::Arc, time::Duration};

use sqlx::PgPool;
use uuid::Uuid;

use super::{
    RbacAuthorizer,
    assignments::revoke_live_assignment,
    events::ChangeSet,
    model::{ASSIGNMENT_COLUMNS, AssignmentRecord, HOLDER_COLUMNS, HolderRecord},
    org::{apply_holding_end, apply_holding_start, lock_org},
};
use crate::{AppError, events::EventBroker};

/// Pause between sweeps.
pub const INTERVAL: Duration = Duration::from_secs(30);
/// Items handled per workspace and kind in one sweep.
const BATCH: i64 = 500;

/// What one sweep did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub expired_assignments: usize,
    pub started_holdings: usize,
    pub ended_holdings: usize,
}

/// Runs one sweep over every workspace with due items.
pub async fn sweep_once(
    db: &PgPool,
    engine: &RbacAuthorizer,
    broker: &EventBroker,
) -> Result<SweepReport, AppError> {
    let workspaces: Vec<Uuid> = sqlx::query_scalar(
        "SELECT workspace_id FROM role_assignments
          WHERE revoked_at IS NULL AND expires_at <= now()
         UNION
         SELECT workspace_id FROM position_holders
          WHERE start_applied_at IS NULL AND starts_at <= now()
         UNION
         SELECT workspace_id FROM position_holders
          WHERE end_applied_at IS NULL AND ends_at <= now()",
    )
    .fetch_all(db)
    .await?;
    let mut report = SweepReport::default();
    for workspace_id in workspaces {
        let done = sweep_workspace(db, engine, broker, workspace_id).await?;
        report.expired_assignments += done.expired_assignments;
        report.started_holdings += done.started_holdings;
        report.ended_holdings += done.ended_holdings;
    }
    Ok(report)
}

async fn sweep_workspace(
    db: &PgPool,
    engine: &RbacAuthorizer,
    broker: &EventBroker,
    workspace_id: Uuid,
) -> Result<SweepReport, AppError> {
    let mut tx = db.begin().await?;
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Ok(SweepReport::default());
    }
    lock_org(&mut tx, workspace_id).await?;
    let mut changes = ChangeSet::new(workspace_id);
    let mut report = SweepReport::default();

    let expired: Vec<AssignmentRecord> = sqlx::query_as(&format!(
        "SELECT {ASSIGNMENT_COLUMNS} FROM role_assignments ra
          WHERE ra.workspace_id = $1 AND ra.revoked_at IS NULL AND ra.expires_at <= now()
          ORDER BY ra.expires_at LIMIT $2"
    ))
    .bind(workspace_id)
    .bind(BATCH)
    .fetch_all(&mut *tx)
    .await?;
    for assignment in &expired {
        if revoke_live_assignment(&mut tx, &mut changes, assignment, None, "expired", None).await? {
            report.expired_assignments += 1;
        }
    }

    // Starts before ends, so a holding that both started and ended since
    // the last sweep gets its entries in order.
    let starting: Vec<HolderRecord> = sqlx::query_as(&format!(
        "SELECT {HOLDER_COLUMNS} FROM position_holders h
          WHERE h.workspace_id = $1 AND h.start_applied_at IS NULL AND h.starts_at <= now()
          ORDER BY h.starts_at LIMIT $2"
    ))
    .bind(workspace_id)
    .bind(BATCH)
    .fetch_all(&mut *tx)
    .await?;
    for holder in &starting {
        if apply_holding_start(&mut tx, &mut changes, holder, None).await? {
            report.started_holdings += 1;
        }
    }
    let ending: Vec<HolderRecord> = sqlx::query_as(&format!(
        "SELECT {HOLDER_COLUMNS} FROM position_holders h
          WHERE h.workspace_id = $1 AND h.end_applied_at IS NULL AND h.ends_at <= now()
          ORDER BY h.ends_at LIMIT $2"
    ))
    .bind(workspace_id)
    .bind(BATCH)
    .fetch_all(&mut *tx)
    .await?;
    for holder in &ending {
        if apply_holding_end(&mut tx, &mut changes, holder, None).await? {
            report.ended_holdings += 1;
        }
    }

    changes.bump_epochs(&mut tx).await?;
    tx.commit().await?;
    changes.publish(Some(engine), broker).await;
    Ok(report)
}

/// Starts the background sweeper (every [`INTERVAL`]). It stops when the
/// engine is dropped.
pub fn spawn(db: PgPool, engine: &Arc<RbacAuthorizer>, broker: EventBroker) {
    let engine = Arc::downgrade(engine);
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(INTERVAL);
        loop {
            ticker.tick().await;
            let Some(engine) = engine.upgrade() else {
                break;
            };
            match sweep_once(&db, &engine, &broker).await {
                Ok(report) if report != SweepReport::default() => {
                    tracing::info!(?report, "access sweeper applied time-based changes");
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "access sweeper failed, retrying next interval")
                }
            }
        }
    });
}
