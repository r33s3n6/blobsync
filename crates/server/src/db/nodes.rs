use chrono::{DateTime, Utc};
use domain::{BlobId, Node, NodeChangeKind, NodeId, NodeMetadataPatch, NodeType, SortOrder};
use sqlx::SqlitePool;
use uuid::Uuid;

// ---- 辅助转换 ----

fn uuid_from_blob(data: Vec<u8>) -> anyhow::Result<Uuid> {
    let bytes: [u8; 16] = data
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid UUID BLOB length"))?;
    Ok(Uuid::from_bytes(bytes))
}

fn ts_millis(dt: DateTime<Utc>) -> i64 {
    dt.timestamp_millis()
}

fn ts_from(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).unwrap_or_else(|| Utc::now())
}

const CHANGE_CREATE: i32 = NodeChangeKind::Create as i32;
const CHANGE_UPDATE: i32 = NodeChangeKind::Update as i32;
const CHANGE_DELETE: i32 = NodeChangeKind::Delete as i32;
const CHANGE_MOVE: i32 = NodeChangeKind::Move as i32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveNodeResult {
    Moved,
    NotFound,
    ParentNotFound,
    ParentNotFolder,
    WouldCycle,
}

async fn log_change(
    pool: &SqlitePool,
    node_id: NodeId,
    change_type: i32,
    version: i64,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO change_log (node_id, change_type, version, changed_at) VALUES (?, ?, ?, ?)",
    )
    .bind(node_id.0.as_bytes().as_slice())
    .bind(change_type)
    .bind(version)
    .bind(ts_millis(Utc::now()))
    .execute(pool)
    .await?;
    Ok(())
}

// ---- 行映射 ----

#[derive(sqlx::FromRow)]
struct NodeRow {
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
}

impl NodeRow {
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
}

// ---- 查询 ----

pub async fn list_all_active(pool: &SqlitePool) -> anyhow::Result<Vec<Node>> {
    let rows = sqlx::query_as::<_, NodeRow>("SELECT * FROM nodes WHERE deleted = 0")
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(|r| r.into_node()).collect()
}

pub async fn list_roots(pool: &SqlitePool) -> anyhow::Result<Vec<Node>> {
    let rows = sqlx::query_as::<_, NodeRow>(
        "SELECT * FROM nodes WHERE parent_id IS NULL AND deleted = 0 ORDER BY name",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(|r| r.into_node()).collect()
}

pub async fn list_children(pool: &SqlitePool, parent_id: NodeId) -> anyhow::Result<Vec<Node>> {
    let rows =
        sqlx::query_as::<_, NodeRow>("SELECT * FROM nodes WHERE parent_id = ? AND deleted = 0")
            .bind(parent_id.0.as_bytes().as_slice())
            .fetch_all(pool)
            .await?;
    rows.into_iter().map(|r| r.into_node()).collect()
}

pub async fn get_by_id(pool: &SqlitePool, id: NodeId) -> anyhow::Result<Option<Node>> {
    let row = sqlx::query_as::<_, NodeRow>("SELECT * FROM nodes WHERE id = ? AND deleted = 0")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_node()).transpose()
}

pub async fn get_by_id_including_deleted(
    pool: &SqlitePool,
    id: NodeId,
) -> anyhow::Result<Option<Node>> {
    let row = sqlx::query_as::<_, NodeRow>("SELECT * FROM nodes WHERE id = ?")
        .bind(id.0.as_bytes().as_slice())
        .fetch_optional(pool)
        .await?;
    row.map(|r| r.into_node()).transpose()
}

pub async fn insert(pool: &SqlitePool, node: &Node) -> anyhow::Result<()> {
    let now = ts_millis(Utc::now());
    let tags_json = serde_json::to_string(&node.tags)?;
    let parent_bytes: Option<Vec<u8>> = node.parent_id.map(|p| p.0.into_bytes().to_vec());
    let blob_bytes: Option<Vec<u8>> = node.blob_id.map(|b| b.0.into_bytes().to_vec());

    sqlx::query(
        "INSERT INTO nodes (id, parent_id, name, node_type, blob_id, sort_order, \
         remark, tags, rating, version, deleted, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 0, ?, ?)",
    )
    .bind(node.id.0.as_bytes().as_slice())
    .bind(parent_bytes.as_deref())
    .bind(&node.name)
    .bind(node.node_type as i32)
    .bind(blob_bytes.as_deref())
    .bind(node.sort_order as i32)
    .bind(&node.remark)
    .bind(&tags_json)
    .bind(node.rating)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;

    log_change(pool, node.id, CHANGE_CREATE, 1).await?;
    Ok(())
}

// ---- 更新 ----

pub type NodeUpdate = NodeMetadataPatch;

pub async fn update_metadata(
    pool: &SqlitePool,
    id: NodeId,
    update: &NodeUpdate,
) -> anyhow::Result<Option<Node>> {
    let current = match get_by_id(pool, id).await? {
        Some(n) => n,
        None => return Ok(None),
    };

    let now = ts_millis(Utc::now());
    let name = update.name.as_deref().unwrap_or(&current.name);
    let sort_order = update.sort_order.unwrap_or(current.sort_order) as i32;
    let remark = match &update.remark {
        Some(r) => r.as_deref(),
        None => current.remark.as_deref(),
    };
    let tags = update.tags.as_ref().unwrap_or(&current.tags);
    let tags_json = serde_json::to_string(tags)?;
    let rating = match &update.rating {
        Some(r) => *r,
        None => current.rating,
    };

    sqlx::query(
        "UPDATE nodes SET name = ?, sort_order = ?, remark = ?, tags = ?, rating = ?, \
         version = version + 1, updated_at = ? \
         WHERE id = ? AND deleted = 0",
    )
    .bind(name)
    .bind(sort_order)
    .bind(remark)
    .bind(&tags_json)
    .bind(rating)
    .bind(now)
    .bind(id.0.as_bytes().as_slice())
    .execute(pool)
    .await?;

    if let Some(node) = get_by_id(pool, id).await? {
        log_change(pool, id, CHANGE_UPDATE, node.version).await?;
    }

    get_by_id(pool, id).await
}

async fn would_create_cycle(
    pool: &SqlitePool,
    node_id: NodeId,
    new_parent_id: NodeId,
) -> anyhow::Result<bool> {
    let rows: Vec<(Vec<u8>,)> = sqlx::query_as(
        "WITH RECURSIVE ancestors(id) AS (
             SELECT id FROM nodes WHERE id = ? AND deleted = 0
             UNION ALL
             SELECT n.parent_id FROM nodes n JOIN ancestors a ON n.id = a.id
             WHERE n.parent_id IS NOT NULL
         )
         SELECT id FROM ancestors WHERE id IS NOT NULL",
    )
    .bind(new_parent_id.0.as_bytes().as_slice())
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .any(|(id_bytes,)| uuid_from_blob(id_bytes).map(NodeId).ok() == Some(node_id)))
}

pub async fn subtree_changed_since(
    pool: &SqlitePool,
    id: NodeId,
    since_seq: i64,
) -> anyhow::Result<bool> {
    let row: (i64,) = sqlx::query_as(
        "WITH RECURSIVE subtree(id) AS (
             SELECT id FROM nodes WHERE id = ? AND deleted = 0
             UNION ALL
             SELECT n.id FROM nodes n JOIN subtree s ON n.parent_id = s.id WHERE n.deleted = 0
         )
         SELECT COUNT(*)
         FROM change_log cl
         JOIN subtree s ON cl.node_id = s.id
         WHERE cl.seq > ?",
    )
    .bind(id.0.as_bytes().as_slice())
    .bind(since_seq)
    .fetch_one(pool)
    .await?;
    Ok(row.0 > 0)
}

pub async fn move_node(
    pool: &SqlitePool,
    id: NodeId,
    new_parent_id: Option<NodeId>,
) -> anyhow::Result<MoveNodeResult> {
    let Some(current) = get_by_id(pool, id).await? else {
        return Ok(MoveNodeResult::NotFound);
    };

    if let Some(parent_id) = new_parent_id {
        let Some(parent) = get_by_id(pool, parent_id).await? else {
            return Ok(MoveNodeResult::ParentNotFound);
        };
        if parent.node_type != NodeType::Folder {
            return Ok(MoveNodeResult::ParentNotFolder);
        }
        if parent_id == id || would_create_cycle(pool, id, parent_id).await? {
            return Ok(MoveNodeResult::WouldCycle);
        }
    }

    if current.parent_id == new_parent_id {
        return Ok(MoveNodeResult::Moved);
    }

    let now = ts_millis(Utc::now());
    let parent_bytes: Option<Vec<u8>> = new_parent_id.map(|p| p.0.into_bytes().to_vec());
    sqlx::query(
        "UPDATE nodes SET parent_id = ?, version = version + 1, updated_at = ? \
         WHERE id = ? AND deleted = 0",
    )
    .bind(parent_bytes.as_deref())
    .bind(now)
    .bind(id.0.as_bytes().as_slice())
    .execute(pool)
    .await?;

    if let Some(node) = get_by_id(pool, id).await? {
        log_change(pool, id, CHANGE_MOVE, node.version).await?;
    }
    Ok(MoveNodeResult::Moved)
}

pub async fn soft_delete(pool: &SqlitePool, id: NodeId) -> anyhow::Result<bool> {
    let now = ts_millis(Utc::now());

    let descendant_rows: Vec<(Vec<u8>,)> = sqlx::query_as(
        "WITH RECURSIVE descendants(nid) AS ( \
             SELECT id FROM nodes WHERE id = ? AND deleted = 0 \
             UNION ALL \
             SELECT n.id FROM nodes n JOIN descendants d ON n.parent_id = d.nid WHERE n.deleted = 0 \
         ) \
         SELECT nid FROM descendants",
    )
    .bind(id.0.as_bytes().as_slice())
    .fetch_all(pool)
    .await?;

    if descendant_rows.is_empty() {
        return Ok(false);
    }

    let result = sqlx::query(
        "WITH RECURSIVE descendants(id) AS ( \
             SELECT id FROM nodes WHERE id = ? \
             UNION ALL \
             SELECT n.id FROM nodes n JOIN descendants d ON n.parent_id = d.id WHERE n.deleted = 0 \
         ) \
         UPDATE nodes SET deleted = 1, version = version + 1, updated_at = ? \
         WHERE id IN (SELECT id FROM descendants) AND deleted = 0",
    )
    .bind(id.0.as_bytes().as_slice())
    .bind(now)
    .execute(pool)
    .await?;

    if result.rows_affected() > 0 {
        for (id_bytes,) in &descendant_rows {
            let nid = NodeId(uuid::Uuid::from_slice(id_bytes)?);
            log_change(pool, nid, CHANGE_DELETE, 0).await?;
        }
    }
    Ok(true)
}

// ---- 搜索 ----

#[derive(serde::Deserialize, Default)]
pub struct SearchFilter {
    pub q: Option<String>,
    pub min_rating: Option<i32>,
    pub has_rating: Option<bool>,
    pub tags: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<i64>,
}

pub async fn search(pool: &SqlitePool, filter: &SearchFilter) -> anyhow::Result<Vec<Node>> {
    let query_active: i32 = filter.q.as_ref().map(|q| !q.is_empty()).unwrap_or(false) as i32;
    let like_pattern = filter
        .q
        .as_ref()
        .map(|q| format!("%{q}%"))
        .unwrap_or_default();
    let has_rating: i32 = filter.has_rating.unwrap_or(false) as i32;
    let tags_list: Vec<String> = filter
        .tags
        .as_ref()
        .map(|t| {
            t.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let tags_active: i32 = (!tags_list.is_empty()) as i32;
    let tags_json = serde_json::to_string(&tags_list)?;
    let limit = filter.limit.unwrap_or(200).min(1000);

    let rows = sqlx::query_as::<_, NodeRow>(
        "SELECT * FROM nodes WHERE deleted = 0 \
         AND (? = 0 OR name LIKE ? COLLATE NOCASE OR COALESCE(remark, '') LIKE ? COLLATE NOCASE) \
         AND (? IS NULL OR rating >= ?) \
         AND (? = 0 OR rating IS NOT NULL) \
         AND (? = 0 OR EXISTS ( \
             SELECT 1 FROM json_each(tags) je, json_each(?) st WHERE je.value = st.value \
         )) \
         ORDER BY updated_at DESC \
         LIMIT ?",
    )
    .bind(query_active)
    .bind(&like_pattern)
    .bind(&like_pattern)
    .bind(filter.min_rating)
    .bind(filter.min_rating.unwrap_or(0))
    .bind(has_rating)
    .bind(tags_active)
    .bind(&tags_json)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut nodes: Vec<Node> = rows
        .into_iter()
        .map(|r| r.into_node())
        .collect::<Result<_, _>>()?;

    match filter.sort.as_deref() {
        Some("name_asc") => domain::sort_nodes(&mut nodes, SortOrder::NameAsc),
        Some("name_desc") => domain::sort_nodes(&mut nodes, SortOrder::NameDesc),
        Some("rating_desc") => domain::sort_nodes(&mut nodes, SortOrder::RatingDesc),
        Some("created_asc") => domain::sort_nodes(&mut nodes, SortOrder::CreatedAtAsc),
        Some("created_desc") => domain::sort_nodes(&mut nodes, SortOrder::CreatedAtDesc),
        _ => {}
    }

    Ok(nodes)
}

// ---- 增量同步 ----

pub struct ChangeEntry {
    pub seq: i64,
    pub node_id: NodeId,
    pub change_type: i32,
    pub version: i64,
}

pub async fn changes_since(
    pool: &SqlitePool,
    since_seq: i64,
    limit: i64,
) -> anyhow::Result<Vec<ChangeEntry>> {
    let rows: Vec<(i64, Vec<u8>, i32, i64)> = sqlx::query_as(
        "SELECT seq, node_id, change_type, version \
         FROM change_log WHERE seq > ? ORDER BY seq ASC LIMIT ?",
    )
    .bind(since_seq)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(seq, node_id_blob, change_type, version)| {
            Ok(ChangeEntry {
                seq,
                node_id: NodeId(uuid_from_blob(node_id_blob)?),
                change_type,
                version,
            })
        })
        .collect()
}

pub async fn latest_seq(pool: &SqlitePool) -> anyhow::Result<i64> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT MAX(seq) FROM change_log")
        .fetch_optional(pool)
        .await?;
    Ok(row.and_then(|(v,)| Some(v)).unwrap_or(0))
}
