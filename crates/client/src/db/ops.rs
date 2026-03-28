use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

/// 待同步操作
pub struct PendingOp {
    pub op_id: String,
    pub entity_id: String,
    pub op_type: i32,
    pub payload: String,
    pub base_version: Option<i64>,
    pub status: i32,
}

/// 添加待同步操作
pub async fn add(
    pool: &SqlitePool,
    entity_id: &str,
    op_type: i32,
    payload: &str,
    base_version: Option<i64>,
) -> anyhow::Result<()> {
    let op_id = Uuid::now_v7().to_string();
    let now = Utc::now().timestamp_millis();
    sqlx::query(
        "INSERT INTO pending_ops (op_id, entity_id, op_type, payload, base_version, status, retry_count, created_at)
         VALUES (?, ?, ?, ?, ?, 0, 0, ?)",
    )
    .bind(&op_id)
    .bind(entity_id)
    .bind(op_type)
    .bind(payload)
    .bind(base_version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// 查询所有待处理操作
pub async fn list_pending(pool: &SqlitePool) -> anyhow::Result<Vec<PendingOp>> {
    let rows: Vec<(String, String, i32, String, Option<i64>, i32)> = sqlx::query_as(
        "SELECT op_id, entity_id, op_type, payload, base_version, status
         FROM pending_ops WHERE status = 0 ORDER BY created_at ASC",
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(
            |(op_id, entity_id, op_type, payload, base_version, status)| PendingOp {
                op_id,
                entity_id,
                op_type,
                payload,
                base_version,
                status,
            },
        )
        .collect())
}

/// 标记操作完成
pub async fn mark_done(pool: &SqlitePool, op_id: &str) -> anyhow::Result<()> {
    sqlx::query("UPDATE pending_ops SET status = 2 WHERE op_id = ?")
        .bind(op_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 标记操作失败
pub async fn mark_failed(pool: &SqlitePool, op_id: &str) -> anyhow::Result<()> {
    sqlx::query("UPDATE pending_ops SET status = 3, retry_count = retry_count + 1 WHERE op_id = ?")
        .bind(op_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 清除已完成的操作
pub async fn cleanup_done(pool: &SqlitePool) -> anyhow::Result<u64> {
    let r = sqlx::query("DELETE FROM pending_ops WHERE status = 2")
        .execute(pool)
        .await?;
    Ok(r.rows_affected())
}

/// 查询待处理操作数量
pub async fn pending_count(pool: &SqlitePool) -> anyhow::Result<i64> {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM pending_ops WHERE status = 0")
        .fetch_one(pool)
        .await?;
    Ok(count)
}
