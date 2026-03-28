use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// 缩略图长边最大 px
const THUMB_MAX: u32 = 300;

/// 本地 blob 缓存，管理原始文件、resampled 和缩略图
#[derive(Clone)]
pub struct BlobCache {
    root: PathBuf,
}

impl BlobCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub async fn ensure_dirs(&self) -> anyhow::Result<()> {
        tokio::fs::create_dir_all(self.blobs_dir()).await?;
        tokio::fs::create_dir_all(self.resampled_dir()).await?;
        tokio::fs::create_dir_all(self.thumbs_dir()).await?;
        Ok(())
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

    fn hash_to_rel(hash: &str) -> String {
        format!("{}/{}/{}", &hash[..2], &hash[2..4], hash)
    }

    pub fn hash(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    /// 推算原始文件在缓存中的相对路径（不含目录前缀，仅为 hash 路径）
    pub fn original_path_for_hash(hash: &str) -> String {
        Self::hash_to_rel(hash)
    }

    /// 推算 resampled 文件在缓存中的相对路径
    pub fn resampled_path_for_hash(hash: &str) -> String {
        format!("{}.webp", Self::hash_to_rel(hash))
    }

    /// 推算缩略图文件在缓存中的相对路径
    pub fn thumbnail_path_for_hash(hash: &str) -> String {
        format!("{}.webp", Self::hash_to_rel(hash))
    }

    /// 存储原始 blob，返回 (content_hash, 缓存内相对路径)
    pub async fn store_blob(&self, data: &[u8]) -> anyhow::Result<(String, String)> {
        let hash = Self::hash(data);
        let rel = Self::hash_to_rel(&hash);
        let path = self.blobs_dir().join(&rel);

        if path.exists() {
            return Ok((hash, rel));
        }

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::File::create(&path).await?;
        f.write_all(data).await?;
        f.flush().await?;

        Ok((hash, rel))
    }

    /// 存储从服务端下载的原始 blob，校验 content_hash。
    /// 返回错误表示 hash 不匹配（网络损坏或服务端问题）。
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
        Ok(())
    }

    /// 生成并存储缩略图（webp 格式），返回缓存内相对路径
    pub async fn store_thumbnail(&self, data: &[u8], hash: &str) -> anyhow::Result<Option<String>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.thumbs_dir().join(&rel);

        if path.exists() {
            return Ok(Some(rel));
        }

        let data = data.to_vec();
        let thumb_data = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
            let img = image::load_from_memory(&data)?;
            let resized = img.resize(300, 300, image::imageops::FilterType::Triangle);
            let mut buf = Vec::new();
            resized.write_to(
                &mut std::io::Cursor::new(&mut buf),
                image::ImageFormat::WebP,
            )?;
            Ok(buf)
        })
        .await??;

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::File::create(&path).await?;
        f.write_all(&thumb_data).await?;
        f.flush().await?;

        Ok(Some(rel))
    }

    /// 生成并存储 resampled 版本（1280px webp），返回缓存内相对路径
    /// 如果原图不够大则返回 None
    pub async fn store_resampled(&self, data: &[u8], hash: &str) -> anyhow::Result<Option<String>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.resampled_dir().join(&rel);

        if path.exists() {
            return Ok(Some(rel));
        }

        let data = data.to_vec();
        let resampled_data =
            tokio::task::spawn_blocking(move || -> anyhow::Result<Option<Vec<u8>>> {
                let img = image::load_from_memory(&data)?;
                let (w, h) = (img.width(), img.height());
                if w <= 1280 && h <= 1280 {
                    return Ok(None);
                }
                let resized = img.resize(1280, 1280, image::imageops::FilterType::Lanczos3);
                let mut buf = Vec::new();
                resized.write_to(
                    &mut std::io::Cursor::new(&mut buf),
                    image::ImageFormat::WebP,
                )?;
                Ok(Some(buf))
            })
            .await??;

        let Some(resampled_data) = resampled_data else {
            return Ok(None);
        };

        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut f = tokio::fs::File::create(&path).await?;
        f.write_all(&resampled_data).await?;
        f.flush().await?;

        Ok(Some(rel))
    }

    /// 直接存储已生成的缩略图数据（从服务端下载的）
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
        Ok(rel)
    }

    /// 从视频文件生成缩略图（需要系统安装 ffmpeg）
    /// 提取第 1 秒画面，缩放到 THUMB_MAX px，输出 webp
    pub async fn store_video_thumbnail(
        &self,
        video_path: &Path,
        hash: &str,
    ) -> anyhow::Result<Option<String>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        let path = self.thumbs_dir().join(&rel);

        if path.exists() {
            return Ok(Some(rel));
        }

        let path_str = video_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("invalid video path"))?
            .to_string();

        let output = tokio::process::Command::new("ffmpeg")
            .args([
                "-i",
                &path_str,
                "-ss",
                "00:00:01",
                "-vframes",
                "1",
                "-vf",
                &format!("scale={THUMB_MAX}:{THUMB_MAX}:force_original_aspect_ratio=decrease"),
                "-f",
                "webp",
                "-y",
                "pipe:1",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
            .await;

        match output {
            Ok(out) if out.status.success() && !out.stdout.is_empty() => {
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let mut f = tokio::fs::File::create(&path).await?;
                f.write_all(&out.stdout).await?;
                f.flush().await?;
                Ok(Some(rel))
            }
            _ => Ok(None),
        }
    }

    /// 直接存储已生成的 resampled 数据（从服务端下载的）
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
        Ok(rel)
    }

    pub async fn read_blob(&self, rel_path: &str) -> anyhow::Result<Vec<u8>> {
        Ok(tokio::fs::read(self.blobs_dir().join(rel_path)).await?)
    }

    pub async fn read_resampled(&self, rel_path: &str) -> anyhow::Result<Vec<u8>> {
        Ok(tokio::fs::read(self.resampled_dir().join(rel_path)).await?)
    }

    pub async fn read_thumbnail(&self, rel_path: &str) -> anyhow::Result<Vec<u8>> {
        Ok(tokio::fs::read(self.thumbs_dir().join(rel_path)).await?)
    }

    pub fn has_thumbnail(&self, hash: &str) -> bool {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        self.thumbs_dir().join(rel).exists()
    }

    pub fn has_resampled(&self, hash: &str) -> bool {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        self.resampled_dir().join(rel).exists()
    }

    pub fn has_blob(&self, hash: &str) -> bool {
        let rel = Self::hash_to_rel(hash);
        self.blobs_dir().join(rel).exists()
    }

    /// 按 content_hash 读取原始文件（不需要调用方记路径）
    pub async fn read_blob_by_hash(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        let rel = Self::hash_to_rel(hash);
        Ok(tokio::fs::read(self.blobs_dir().join(rel)).await?)
    }

    /// 按 content_hash 读取 resampled（支持图片）
    pub async fn read_resampled_by_hash(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        Ok(tokio::fs::read(self.resampled_dir().join(rel)).await?)
    }

    /// 按 content_hash 读取缩略图
    pub async fn read_thumbnail_by_hash(&self, hash: &str) -> anyhow::Result<Vec<u8>> {
        let rel = format!("{}.webp", Self::hash_to_rel(hash));
        Ok(tokio::fs::read(self.thumbs_dir().join(rel)).await?)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}
