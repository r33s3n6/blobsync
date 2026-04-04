use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::{RwLock, RwLockReadGuard};

/// 本地缓存状态（由文件系统扫描推导）
#[derive(Debug, Clone, Default)]
pub struct CacheState {
    pub has_blob: bool,
    pub has_resampled: bool,
    pub has_thumbnail: bool,
}

/// 本地 blob 缓存
/// 文件系统即真相：启动时扫描三个目录，构建内存索引。
/// 崩溃恢复：重启后重新扫描自动恢复正确状态。
#[derive(Clone)]
pub struct BlobCache {
    root: PathBuf,
    /// content_hash → 本地缓存状态
    states: Arc<RwLock<HashMap<String, CacheState>>>,
    /// thumbnail 字节的进程内缓存，避免热路径重复读盘。
    thumbnail_bytes: Arc<RwLock<HashMap<String, Arc<[u8]>>>>,
}

impl BlobCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            states: Arc::new(RwLock::new(HashMap::new())),
            thumbnail_bytes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn ensure_dirs(&self) -> anyhow::Result<()> {
        tokio::fs::create_dir_all(self.blobs_dir()).await?;
        tokio::fs::create_dir_all(self.resampled_dir()).await?;
        tokio::fs::create_dir_all(self.thumbs_dir()).await?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn blobs_dir(&self) -> PathBuf {
        self.root.join("blobs")
    }
    fn resampled_dir(&self) -> PathBuf {
        self.root.join("resampled")
    }
    fn thumbs_dir(&self) -> PathBuf {
        self.root.join("thumbs")
    }

    pub fn hash_to_rel(hash: &str) -> String {
        format!("{}/{}/{}", &hash[..2], &hash[2..4], hash)
    }

    pub fn hash(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    // ---- 文件系统扫描 ----

    /// 扫描三个缓存目录，构建 HashMap
    pub async fn scan(&self) {
        let blobs_dir = self.blobs_dir();
        let resampled_dir = self.resampled_dir();
        let thumbs_dir = self.thumbs_dir();
        let mut states = HashMap::new();

        // 扫描 blobs 目录：文件名即 content_hash
        scan_dir(&blobs_dir, &mut states, |s| s.has_blob = true).await;
        // 扫描 resampled 目录：文件名 <hash>.webp
        scan_dir_webp(&resampled_dir, &mut states, |s| s.has_resampled = true).await;
        // 扫描 thumbs 目录：文件名 <hash>.webp
        scan_dir_webp(&thumbs_dir, &mut states, |s| s.has_thumbnail = true).await;

        let count = states.len();
        {
            let mut guard = self.states.write().await;
            *guard = states;
        }
        self.thumbnail_bytes.write().await.clear();
        tracing::info!("缓存扫描完成，{count} 个 blob");
    }

    // ---- 查询 ----

    pub async fn get_state(&self, content_hash: &str) -> CacheState {
        let states = self.states.read().await;
        Self::state_in(&states, content_hash)
    }

    pub async fn has_blob(&self, hash: &str) -> bool {
        let states = self.states.read().await;
        Self::has_blob_in(&states, hash)
    }

    pub async fn has_resampled(&self, hash: &str) -> bool {
        let states = self.states.read().await;
        Self::has_resampled_in(&states, hash)
    }

    pub async fn has_thumbnail(&self, hash: &str) -> bool {
        let states = self.states.read().await;
        Self::has_thumbnail_in(&states, hash)
    }

    /// 推算 content_tier
    pub async fn content_tier(&self, hash: &str) -> domain::CacheTier {
        let states = self.states.read().await;
        Self::content_tier_in(&states, hash)
    }

    pub(crate) async fn read_states(&self) -> RwLockReadGuard<'_, HashMap<String, CacheState>> {
        self.states.read().await
    }

    pub(crate) fn state_in(states: &HashMap<String, CacheState>, hash: &str) -> CacheState {
        states.get(hash).cloned().unwrap_or_default()
    }

    pub(crate) fn has_blob_in(states: &HashMap<String, CacheState>, hash: &str) -> bool {
        states.get(hash).map(|s| s.has_blob).unwrap_or(false)
    }

    pub(crate) fn has_resampled_in(states: &HashMap<String, CacheState>, hash: &str) -> bool {
        states.get(hash).map(|s| s.has_resampled).unwrap_or(false)
    }

    pub(crate) fn has_thumbnail_in(states: &HashMap<String, CacheState>, hash: &str) -> bool {
        states.get(hash).map(|s| s.has_thumbnail).unwrap_or(false)
    }

    pub(crate) fn content_tier_in(
        states: &HashMap<String, CacheState>,
        hash: &str,
    ) -> domain::CacheTier {
        match states.get(hash) {
            Some(s) if s.has_blob => domain::CacheTier::Full,
            Some(s) if s.has_resampled => domain::CacheTier::Resampled,
            _ => domain::CacheTier::None,
        }
    }

    // ---- 存储 ----

    pub async fn store_blob(&self, data: &[u8]) -> anyhow::Result<(String, String)> {
        let hash = Self::hash(data);
        let rel = Self::hash_to_rel(&hash);
        let path = self.blobs_dir().join(&rel);

        if !path.exists() {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let mut f = tokio::fs::File::create(&path).await?;
            f.write_all(data).await?;
            f.flush().await?;
        }

        self.mark_has_blob(&hash).await;
        Ok((hash, rel))
    }

    /// 存储从服务端下载的 blob，校验 hash
    pub async fn store_blob_downloaded(
        &self,
        data: &[u8],
        expected_hash: &str,
    ) -> anyhow::Result<()> {
        let actual_hash = Self::hash(data);
        if actual_hash != expected_hash {
            anyhow::bail!("blob hash 校验失败: expected={expected_hash}, got={actual_hash}");
        }
        let rel = Self::hash_to_rel(expected_hash);
        let path = self.blobs_dir().join(&rel);
        if !path.exists() {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let mut f = tokio::fs::File::create(&path).await?;
            f.write_all(data).await?;
            f.flush().await?;
        }
        self.mark_has_blob(expected_hash).await;
        Ok(())
    }

    pub async fn store_thumbnail(&self, data: &[u8], hash: &str) -> anyhow::Result<Option<String>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.thumbs_dir().join(&rel);

        if path.exists() {
            self.mark_has_thumbnail(hash).await;
            return Ok(Some(rel));
        }

        let data = data.to_vec();
        let Some(thumb_data) =
            tokio::task::spawn_blocking(move || media::generate_thumbnail(&data)).await??
        else {
            return Ok(None);
        };

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::File::create(&path).await?;
        f.write_all(&thumb_data).await?;
        f.flush().await?;

        self.cache_thumbnail_bytes(hash, &thumb_data).await;
        self.mark_has_thumbnail(hash).await;
        Ok(Some(rel))
    }

    pub async fn store_resampled(&self, data: &[u8], hash: &str) -> anyhow::Result<Option<String>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.resampled_dir().join(&rel);

        if path.exists() {
            self.mark_has_resampled(hash).await;
            return Ok(Some(rel));
        }

        let data = data.to_vec();
        let Some(resampled_data) =
            tokio::task::spawn_blocking(move || media::generate_resampled(&data)).await??
        else {
            return Ok(None);
        };

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::File::create(&path).await?;
        f.write_all(&resampled_data).await?;
        f.flush().await?;

        self.mark_has_resampled(hash).await;
        Ok(Some(rel))
    }

    pub async fn store_thumbnail_data(&self, data: &[u8], hash: &str) -> anyhow::Result<String> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.thumbs_dir().join(&rel);
        if !path.exists() {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let mut f = tokio::fs::File::create(&path).await?;
            f.write_all(data).await?;
            f.flush().await?;
        }
        self.cache_thumbnail_bytes(hash, data).await;
        self.mark_has_thumbnail(hash).await;
        Ok(rel)
    }

    pub async fn store_resampled_data(&self, data: &[u8], hash: &str) -> anyhow::Result<String> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.resampled_dir().join(&rel);
        if !path.exists() {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let mut f = tokio::fs::File::create(&path).await?;
            f.write_all(data).await?;
            f.flush().await?;
        }
        self.mark_has_resampled(hash).await;
        Ok(rel)
    }

    pub async fn store_video_thumbnail(
        &self,
        video_path: &Path,
        hash: &str,
    ) -> anyhow::Result<Option<String>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.thumbs_dir().join(&rel);

        if path.exists() {
            self.mark_has_thumbnail(hash).await;
            return Ok(Some(rel));
        }

        let Some(data) = media::generate_video_thumbnail(video_path).await? else {
            return Ok(None);
        };

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::File::create(&path).await?;
        f.write_all(&data).await?;
        f.flush().await?;
        self.cache_thumbnail_bytes(hash, &data).await;
        self.mark_has_thumbnail(hash).await;
        Ok(Some(rel))
    }

    // ---- 读取 ----

    pub async fn read_blob_by_hash(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        let rel = Self::hash_to_rel(hash);
        Ok(tokio::fs::read(self.blobs_dir().join(rel)).await?)
    }

    pub async fn read_resampled_by_hash(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        Ok(tokio::fs::read(self.resampled_dir().join(rel)).await?)
    }

    pub async fn read_thumbnail_by_hash(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        if let Some(data) = self.read_thumbnail_from_memory(hash).await {
            return Ok(data);
        }

        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let data = tokio::fs::read(self.thumbs_dir().join(rel)).await?;
        self.cache_thumbnail_bytes(hash, &data).await;
        Ok(data)
    }

    async fn read_thumbnail_from_memory(&self, hash: &str) -> Option<Vec<u8>> {
        let thumbs = self.thumbnail_bytes.read().await;
        thumbs.get(hash).map(|data| data.as_ref().to_vec())
    }

    async fn cache_thumbnail_bytes(&self, hash: &str, data: &[u8]) {
        self.thumbnail_bytes
            .write()
            .await
            .insert(hash.to_string(), Arc::from(data.to_vec()));
    }

    // ---- 内部更新缓存索引 ----

    async fn mark_has_blob(&self, hash: &str) {
        self.states
            .write()
            .await
            .entry(hash.to_string())
            .or_default()
            .has_blob = true;
    }

    async fn mark_has_resampled(&self, hash: &str) {
        self.states
            .write()
            .await
            .entry(hash.to_string())
            .or_default()
            .has_resampled = true;
    }

    async fn mark_has_thumbnail(&self, hash: &str) {
        self.states
            .write()
            .await
            .entry(hash.to_string())
            .or_default()
            .has_thumbnail = true;
    }

    /// 原始 blob 的文件路径
    pub fn blob_path(&self, hash: &str) -> PathBuf {
        self.blobs_dir().join(Self::hash_to_rel(hash))
    }
}

// ---- 文件系统扫描辅助 ----

/// 扫描目录中的文件，提取 content_hash（文件名即 hash）
async fn scan_dir(dir: &Path, states: &mut HashMap<String, CacheState>, mark: fn(&mut CacheState)) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            // 两级子目录结构: xx/yy/hash
            scan_dir_recursive(&path, states, mark).await;
        }
    }
}

async fn scan_dir_recursive(
    dir: &Path,
    states: &mut HashMap<String, CacheState>,
    mark: fn(&mut CacheState),
) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            // 再深入一级
            let Ok(mut sub) = tokio::fs::read_dir(&path).await else {
                continue;
            };
            while let Ok(Some(file)) = sub.next_entry().await {
                if let Some(name) = file.file_name().to_str() {
                    // 文件名就是 content_hash
                    if name.len() == 64 {
                        mark(states.entry(name.to_string()).or_default());
                    }
                }
            }
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            // 直接在子目录下的文件
            if name.len() == 64 {
                mark(states.entry(name.to_string()).or_default());
            }
        }
    }
}

/// 扫描 webp 变体目录（文件名 <hash>.webp）
async fn scan_dir_webp(
    dir: &Path,
    states: &mut HashMap<String, CacheState>,
    mark: fn(&mut CacheState),
) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            scan_dir_webp_recursive(&path, states, mark).await;
        }
    }
}

async fn scan_dir_webp_recursive(
    dir: &Path,
    states: &mut HashMap<String, CacheState>,
    mark: fn(&mut CacheState),
) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            let Ok(mut sub) = tokio::fs::read_dir(&path).await else {
                continue;
            };
            while let Ok(Some(file)) = sub.next_entry().await {
                extract_hash_from_webp(&file, states, mark);
            }
        } else {
            extract_hash_from_webp(&entry, states, mark);
        }
    }
}

fn extract_hash_from_webp(
    entry: &tokio::fs::DirEntry,
    states: &mut HashMap<String, CacheState>,
    mark: fn(&mut CacheState),
) {
    if let Some(name) = entry.file_name().to_str() {
        if let Some(hash) = name.strip_suffix(".webp") {
            if hash.len() == 64 {
                mark(states.entry(hash.to_string()).or_default());
            }
        }
    }
}
