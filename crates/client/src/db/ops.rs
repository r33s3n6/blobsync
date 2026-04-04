use chrono::Utc;
use domain::{NodeChangeKind, NodeId};
use sqlx::SqlitePool;
use uuid::Uuid;

pub struct PendingOp {
    pub op_id: String,
    pub entity_id: String,
    pub op_type: NodeChangeKind,
    pub payload: String,
    pub base_version: Option<i64>,
    pub base_seq: Option<i64>,
    pub status: i32,
}

pub async fn add(
    pool: &SqlitePool,
    entity_id: &str,
    op_type: NodeChangeKind,
    payload: &str,
    base_version: Option<i64>,
    base_seq: Option<i64>,
) -> anyhow::Result<()> {
    let op_id = Uuid::now_v7().to_string();
    let now = Utc::now().timestamp_millis();
    sqlx::query(
        "INSERT INTO pending_ops (op_id, entity_id, op_type, payload, base_version, base_seq, status, retry_count, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 0, 0, ?)",
    )
    .bind(&op_id)
    .bind(entity_id)
    .bind(op_type.as_i32())
    .bind(payload)
    .bind(base_version)
    .bind(base_seq)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_pending(pool: &SqlitePool) -> anyhow::Result<Vec<PendingOp>> {
    let rows: Vec<(String, String, i32, String, Option<i64>, Option<i64>, i32)> = sqlx::query_as(
        "SELECT op_id, entity_id, op_type, payload, base_version, base_seq, status
         FROM pending_ops WHERE status = 0 ORDER BY created_at ASC",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(
            |(op_id, entity_id, op_type, payload, base_version, base_seq, status)| PendingOp {
                op_id,
                entity_id,
                op_type: NodeChangeKind::from_i32(op_type),
                payload,
                base_version,
                base_seq,
                status,
            },
        )
        .collect())
}

pub async fn mark_done(pool: &SqlitePool, op_id: &str) -> anyhow::Result<()> {
    sqlx::query("UPDATE pending_ops SET status = 2 WHERE op_id = ?")
        .bind(op_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn cleanup_done(pool: &SqlitePool) -> anyhow::Result<u64> {
    let r = sqlx::query("DELETE FROM pending_ops WHERE status = 2")
        .execute(pool)
        .await?;
    Ok(r.rows_affected())
}

pub async fn delete_pending_for_entities(
    pool: &SqlitePool,
    entity_ids: &[NodeId],
) -> anyhow::Result<u64> {
    let mut deleted = 0u64;
    for entity_id in entity_ids {
        let result = sqlx::query("DELETE FROM pending_ops WHERE entity_id = ? AND status = 0")
            .bind(entity_id.to_string())
            .execute(pool)
            .await?;
        deleted += result.rows_affected();
    }
    Ok(deleted)
}

pub async fn pending_count(pool: &SqlitePool) -> anyhow::Result<i64> {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM pending_ops WHERE status = 0")
        .fetch_one(pool)
        .await?;
    Ok(count)
}
