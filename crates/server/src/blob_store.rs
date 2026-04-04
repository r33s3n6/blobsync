use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// 基于 content-hash 的文件系统 blob 存储
#[derive(Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 计算内容哈希并存储，返回 (content_hash, storage_key)
    pub async fn store(&self, data: &[u8]) -> anyhow::Result<(String, String)> {
        let hash = hex::encode(Sha256::digest(data));
        let storage_key = domain::hash_to_path(&hash);
        let full_path = self.root.join(&storage_key);

        if full_path.exists() {
            return Ok((hash, storage_key));
        }

        if let Some(parent) = full_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut file = tokio::fs::File::create(&full_path).await?;
        file.write_all(data).await?;
        file.flush().await?;

        Ok((hash, storage_key))
    }

    /// 存储指定路径键的数据（用于变体文件）
    pub async fn store_with_key(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        let full_path = self.root.join(key);
        if full_path.exists() {
            return Ok(());
        }
        if let Some(parent) = full_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut file = tokio::fs::File::create(&full_path).await?;
        file.write_all(data).await?;
        file.flush().await?;
        Ok(())
    }

    /// 读取 blob 内容
    pub async fn read(&self, storage_key: &str) -> anyhow::Result<Vec<u8>> {
        let full_path = self.root.join(storage_key);
        let data = tokio::fs::read(&full_path).await?;
        Ok(data)
    }

    /// 检查指定 key 是否存在
    pub fn exists(&self, key: &str) -> bool {
        self.root.join(key).exists()
    }
}
