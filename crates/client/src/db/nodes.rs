use chrono::Utc;
use std::collections::HashSet;

use domain::{BlobId, CacheTier, Node, NodeId, NodeMetadataPatch, NodeType, SortOrder, SyncStatus};
use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

fn uuid_from_blob(data: Vec<u8>) -> anyhow::Result<Uuid> {
    let bytes: [u8; 16] = data
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid UUID BLOB length"))?;
    Ok(Uuid::from_bytes(bytes))
}

fn ts_millis(dt: chrono::DateTime<Utc>) -> i64 {
    dt.timestamp_millis()
}

fn ts_from(millis: i64) -> chrono::DateTime<Utc> {
    chrono::DateTime::from_timestamp_millis(millis).unwrap_or_else(|| Utc::now())
}

#[derive(sqlx::FromRow)]
struct ClientNodeRow {
    id: Vec<u8>,
    parent_id: Option<Vec<u8>>,
    name: String,
    node_type: i32,
    blob_id: Option<Vec<u8>>,
    sort_order: i32,
    remark: Option<String>,
    tags: String,
    rating: Option<i32>,
    version: i64,
    deleted: bool,
    created_at: i64,
    updated_at: i64,
    sync_status: i32,
    pin_level: i32,
}

/// API 返回的客户端节点视图
#[derive(Debug, Clone, Serialize)]
pub struct ClientNode {
    #[serde(flatten)]
    pub node: Node,
    pub sync_status: SyncStatus,
    /// 由内存树 enrich 时从 BlobCache 推算
    pub content_tier: CacheTier,
    pub pin_level: CacheTier,
    /// 计算后的有效 pin（继承父级）
    pub effective_pin: CacheTier,
    /// pin 是否已满足
    pub pin_satisfied: bool,
    pub has_thumbnail: bool,
    pub cover_blob_id: Option<BlobId>,
}

impl ClientNodeRow {
    fn into_node(self) -> anyhow::Result<Node> {
        Ok(Node {
            id: NodeId(uuid_from_blob(self.id)?),
            parent_id: self.parent_id.map(uuid_from_blob).transpose()?.map(NodeId),
            name: self.name,
            node_type: match self.node_type {
                0 => NodeType::Folder,
                1 => NodeType::File,
                v => anyhow::bail!("unknown node_type: {v}"),
            },
            blob_id: self.blob_id.map(uuid_from_blob).transpose()?.map(BlobId),
            sort_order: SortOrder::from_i32(self.sort_order),
            remark: self.remark,
            tags: serde_json::from_str(&self.tags).unwrap_or_default(),
            rating: self.rating,
            version: self.version,
            deleted: self.deleted,
            created_at: ts_from(self.created_at),
            updated_at: ts_from(self.updated_at),
        })
    }

    fn into_client_node(self) -> anyhow::Result<ClientNode> {
        let ss = SyncStatus::from_i32(self.sync_status);
        let pl = CacheTier::from_i32(self.pin_level);
        let node = self.into_node()?;
        Ok(ClientNode {
            node,
            sync_status: ss,
            content_tier: CacheTier::None,
            pin_level: pl,
            effective_pin: CacheTier::None,
            pin_satisfied: false,
            has_thumbnail: false,
            cover_blob_id: None,
        })
    }
}

// ---- 查询 ----

pub async fn list_all(pool: &SqlitePool) -> anyhow::Result<Vec<ClientNode>> {
    let rows = sqlx::query_as::<_, ClientNodeRow>("SELECT * FROM nodes WHERE deleted = 0")
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(|r| r.into_client_node()).collect()
}

pub async fn prune_missing_synced_active(
    pool: &SqlitePool,
    server_ids: &HashSet<NodeId>,
) -> anyhow::Result<u64> {
    let active = list_all(pool).await?;
    let stale_ids: Vec<NodeId> = active
        .into_iter()
        .filter(|node| node.sync_status == SyncStatus::Synced)
        .filter(|node| !server_ids.contains(&node.node.id))
        .map(|node| node.node.id)
        .collect();

    let mut affected = 0;
    for id in stale_ids {
        let result = sqlx::query("UPDATE nodes SET deleted = 1 WHERE id = ? AND sync_status = ?")
            .bind(id.0.as_bytes().as_slice())
            .bind(SyncStatus::Synced as i32)
            .execute(pool)
            .await?;
        affected += result.rows_affected();
    }

    Ok(affected)
}

pub async fn get_by_id(pool: &SqlitePool, id: NodeId) -> anyhow::Result<Option<ClientNode>> {
    let row =
        sqlx::query_as::<_, ClientNodeRow>("SELECT * FROM nodes WHERE id = ? AND deleted = 0")
            .bind(id.0.as_bytes().as_slice())
            .fetch_optional(pool)
            .await?;
    row.map(|r| r.into_client_node()).transpose()
}

pub async fn get_by_id_including_deleted(
    pool: &SqlitePool,
    id: NodeId,
) -> anyhow::Result<Option<ClientNode>> {
    let row = sqlx::query_as::<_, ClientNodeRow>("SELECT * FROM nodes WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_client_node()).transpose()
}

async fn insert_with_pin_level(
    pool: &SqlitePool,
    node: &Node,
    sync_status: SyncStatus,
    pin_level: CacheTier,
) -> anyhow::Result<()> {
    let parent_bytes: Option<Vec<u8>> = node.parent_id.map(|p| p.0.into_bytes().to_vec());
    let blob_bytes: Option<Vec<u8>> = node.blob_id.map(|b| b.0.into_bytes().to_vec());

    sqlx::query(
        "INSERT INTO nodes (id, parent_id, name, node_type, blob_id, sort_order,
         remark, tags, rating, version, deleted, created_at, updated_at,
         sync_status, pin_level)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?)",
    )
    .bind(node.id.0.as_bytes().as_slice())
    .bind(parent_bytes.as_deref())
    .bind(&node.name)
    .bind(node.node_type as i32)
    .bind(blob_bytes.as_deref())
    .bind(node.sort_order as i32)
    .bind(&node.remark)
    .bind(serde_json::to_string(&node.tags)?)
    .bind(node.rating)
    .bind(node.version)
    .bind(ts_millis(node.created_at))
    .bind(ts_millis(node.updated_at))
    .bind(sync_status as i32)
    .bind(pin_level as i32)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn insert(pool: &SqlitePool, node: &Node, sync_status: SyncStatus) -> anyhow::Result<()> {
    let pin_level = if sync_status == SyncStatus::LocalOnly
        && (node.blob_id.is_some() || node.node_type == NodeType::Folder)
    {
        CacheTier::Full
    } else {
        CacheTier::None
    };

    insert_with_pin_level(pool, node, sync_status, pin_level).await
}

pub async fn insert_conflict_copy(pool: &SqlitePool, node: &Node) -> anyhow::Result<()> {
    insert_with_pin_level(pool, node, SyncStatus::ConflictLocal, CacheTier::None).await
}

pub type NodeUpdate = NodeMetadataPatch;

pub async fn update_metadata(
    pool: &SqlitePool,
    id: NodeId,
    upd: &NodeUpdate,
    mark_modified: bool,
) -> anyhow::Result<Option<ClientNode>> {
    let existing =
        sqlx::query_as::<_, ClientNodeRow>("SELECT * FROM nodes WHERE id = ? AND deleted = 0")
            .bind(id.0.as_bytes().as_slice())
            .fetch_optional(pool)
            .await?;

    let Some(row) = existing else {
        return Ok(None);
    };

    let name = upd.name.as_deref().unwrap_or(&row.name);
    let remark = match &upd.remark {
        Some(r) => r.as_deref(),
        None => row.remark.as_deref(),
    };
    let tags = match &upd.tags {
        Some(t) => serde_json::to_string(t)?,
        None => row.tags.clone(),
    };
    let rating = match &upd.rating {
        Some(r) => *r,
        None => row.rating,
    };
    let sort_order = upd.sort_order.map(|s| s as i32).unwrap_or(row.sort_order);
    let now = ts_millis(Utc::now());
    let new_version = row.version + 1;
    let new_sync = if row.sync_status == SyncStatus::ConflictLocal as i32 {
        row.sync_status
    } else if mark_modified && row.sync_status != SyncStatus::LocalOnly as i32 {
        SyncStatus::Modified as i32
    } else {
        row.sync_status
    };

    sqlx::query(
        "UPDATE nodes SET name = ?, remark = ?, tags = ?, rating = ?, sort_order = ?,
         version = ?, updated_at = ?, sync_status = ? WHERE id = ?",
    )
    .bind(name)
    .bind(remark)
    .bind(&tags)
    .bind(rating)
    .bind(sort_order)
    .bind(new_version)
    .bind(now)
    .bind(new_sync)
    .bind(id.0.as_bytes().as_slice())
    .execute(pool)
    .await?;

    get_by_id(pool, id).await
}

pub async fn move_node(
    pool: &SqlitePool,
    id: NodeId,
    new_parent: Option<NodeId>,
) -> anyhow::Result<()> {
    let now = ts_millis(Utc::now());
    let parent_bytes: Option<Vec<u8>> = new_parent.map(|p| p.0.into_bytes().to_vec());
    sqlx::query(
        "UPDATE nodes SET parent_id = ?, updated_at = ?,
         sync_status = CASE
             WHEN sync_status = 1 THEN 1
             WHEN sync_status = 4 THEN 4
             ELSE 2
         END
         WHERE id = ? AND deleted = 0",
    )
    .bind(parent_bytes.as_deref())
    .bind(now)
    .bind(id.0.as_bytes().as_slice())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn soft_delete(pool: &SqlitePool, id: NodeId) -> anyhow::Result<u64> {
    let now = ts_millis(Utc::now());
    let result = sqlx::query(
        "WITH RECURSIVE tree AS (
             SELECT id FROM nodes WHERE id = ?
             UNION ALL
             SELECT n.id FROM nodes n JOIN tree t ON n.parent_id = t.id
         )
         UPDATE nodes SET deleted = 1, updated_at = ?,
                     sync_status = CASE
                             WHEN sync_status = 1 THEN 1
                             WHEN sync_status = 4 THEN 4
                             ELSE 3
                     END
         WHERE id IN (SELECT id FROM tree) AND deleted = 0",
    )
    .bind(id.0.as_bytes().as_slice())
    .bind(now)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub struct SearchFilter {
    pub q: Option<String>,
    pub min_rating: Option<i32>,
    pub has_rating: Option<bool>,
    pub tags: Vec<String>,
}

pub async fn search(pool: &SqlitePool, filter: &SearchFilter) -> anyhow::Result<Vec<ClientNode>> {
    let mut sql = String::from("SELECT * FROM nodes WHERE deleted = 0");
    let mut binds: Vec<String> = Vec::new();

    if let Some(q) = &filter.q {
        sql.push_str(" AND (name LIKE ? OR remark LIKE ?)");
        let pat = format!("%{q}%");
        binds.push(pat.clone());
        binds.push(pat);
    }
    if let Some(min) = filter.min_rating {
        sql.push_str(" AND rating >= ?");
        binds.push(min.to_string());
    }
    if let Some(true) = filter.has_rating {
        sql.push_str(" AND rating IS NOT NULL");
    }
    for tag in &filter.tags {
        sql.push_str(" AND tags LIKE ?");
        binds.push(format!("%\"{tag}\"%"));
    }
    sql.push_str(" ORDER BY updated_at DESC LIMIT 200");

    let mut query = sqlx::query_as::<_, ClientNodeRow>(&sql);
    for b in &binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(pool).await?;
    rows.into_iter().map(|r| r.into_client_node()).collect()
}

pub async fn list_subtree_including_deleted(
    pool: &SqlitePool,
    id: NodeId,
) -> anyhow::Result<Vec<ClientNode>> {
    let rows = sqlx::query_as::<_, ClientNodeRow>(
        "WITH RECURSIVE tree AS (
             SELECT * FROM nodes WHERE id = ?
             UNION ALL
             SELECT n.* FROM nodes n JOIN tree t ON n.parent_id = t.id
         )
         SELECT * FROM tree",
    )
    .bind(id.0.as_bytes().as_slice())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(|r| r.into_client_node()).collect()
}

pub struct HardDeletedSubtree {
    pub node_ids: Vec<NodeId>,
    pub blob_ids: Vec<BlobId>,
    pub affected: u64,
}

pub async fn hard_delete_subtree(
    pool: &SqlitePool,
    id: NodeId,
) -> anyhow::Result<HardDeletedSubtree> {
    let subtree = list_subtree_including_deleted(pool, id).await?;
    if subtree.is_empty() {
        return Ok(HardDeletedSubtree {
            node_ids: Vec::new(),
            blob_ids: Vec::new(),
            affected: 0,
        });
    }

    let node_ids = subtree.iter().map(|cn| cn.node.id).collect();
    let blob_ids = subtree
        .iter()
        .filter_map(|cn| cn.node.blob_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let result = sqlx::query(
        "WITH RECURSIVE tree AS (
             SELECT id FROM nodes WHERE id = ?
             UNION ALL
             SELECT n.id FROM nodes n JOIN tree t ON n.parent_id = t.id
         )
         DELETE FROM nodes WHERE id IN (SELECT id FROM tree)",
    )
    .bind(id.0.as_bytes().as_slice())
    .execute(pool)
    .await?;

    Ok(HardDeletedSubtree {
        node_ids,
        blob_ids,
        affected: result.rows_affected(),
    })
}

/// 批量 upsert（bootstrap/增量同步用）
pub async fn upsert_from_server(pool: &SqlitePool, node: &Node) -> anyhow::Result<()> {
    let parent_bytes: Option<Vec<u8>> = node.parent_id.map(|p| p.0.into_bytes().to_vec());
    let blob_bytes: Option<Vec<u8>> = node.blob_id.map(|b| b.0.into_bytes().to_vec());

    sqlx::query(
        "INSERT INTO nodes (id, parent_id, name, node_type, blob_id, sort_order,
         remark, tags, rating, version, deleted, created_at, updated_at,
         sync_status, pin_level)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0)
         ON CONFLICT(id) DO UPDATE SET
           parent_id = excluded.parent_id,
           name = excluded.name,
           node_type = excluded.node_type,
           blob_id = excluded.blob_id,
           sort_order = excluded.sort_order,
           remark = excluded.remark,
           tags = excluded.tags,
           rating = excluded.rating,
           version = excluded.version,
           deleted = excluded.deleted,
           updated_at = excluded.updated_at,
           sync_status = 0
         WHERE nodes.sync_status IN (0, 1, 2, 3)
           AND (nodes.sync_status = 0 OR excluded.version > nodes.version OR excluded.deleted = 1)",
    )
    .bind(node.id.0.as_bytes().as_slice())
    .bind(parent_bytes.as_deref())
    .bind(&node.name)
    .bind(node.node_type as i32)
    .bind(blob_bytes.as_deref())
    .bind(node.sort_order as i32)
    .bind(&node.remark)
    .bind(serde_json::to_string(&node.tags)?)
    .bind(node.rating)
    .bind(node.version)
    .bind(node.deleted as i32)
    .bind(ts_millis(node.created_at))
    .bind(ts_millis(node.updated_at))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_all_tags(pool: &SqlitePool) -> anyhow::Result<Vec<String>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT DISTINCT tags FROM nodes WHERE deleted = 0 AND tags != '[]'")
            .fetch_all(pool)
            .await?;

    let mut all_tags = std::collections::BTreeSet::new();
    for (tags_json,) in rows {
        if let Ok(tags) = serde_json::from_str::<Vec<String>>(&tags_json) {
            all_tags.extend(tags);
        }
    }
    Ok(all_tags.into_iter().collect())
}

pub async fn set_pin_level(pool: &SqlitePool, id: NodeId, level: CacheTier) -> anyhow::Result<()> {
    sqlx::query("UPDATE nodes SET pin_level = ? WHERE id = ? AND deleted = 0")
        .bind(level as i32)
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_sync_status(pool: &SqlitePool, id: NodeId) -> anyhow::Result<()> {
    sqlx::query("UPDATE nodes SET sync_status = 0 WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_sync_status_including_deleted(
    pool: &SqlitePool,
    id: NodeId,
    status: SyncStatus,
) -> anyhow::Result<()> {
    sqlx::query("UPDATE nodes SET sync_status = ? WHERE id = ?")
        .bind(status as i32)
        .bind(id.0.as_bytes().as_slice())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn mark_subtree_synced_including_deleted(
    pool: &SqlitePool,
    id: NodeId,
) -> anyhow::Result<()> {
    sqlx::query(
        "WITH RECURSIVE tree AS (
             SELECT id FROM nodes WHERE id = ?
             UNION ALL
             SELECT n.id FROM nodes n JOIN tree t ON n.parent_id = t.id
         )
         UPDATE nodes SET sync_status = 0 WHERE id IN (SELECT id FROM tree)",
    )
    .bind(id.0.as_bytes().as_slice())
    .execute(pool)
    .await?;
    Ok(())
}
