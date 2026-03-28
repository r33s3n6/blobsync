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

    fn hash_to_key(hash: &str) -> String {
        format!("{}/{}/{}", &hash[..2], &hash[2..4], hash)
    }

    /// 计算内容哈希并存储，返回 (content_hash, storage_key)
    pub async fn store(&self, data: &[u8]) -> anyhow::Result<(String, String)> {
        let hash = hex::encode(Sha256::digest(data));
        let storage_key = Self::hash_to_key(&hash);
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
}

/// 图片/视频变体生成（在阻塞线程中调用）
pub mod variants {
    /// 缩略图大小（长边最大 px）
    const THUMB_MAX: u32 = 300;
    /// resampled 大小（长边最大 px）
    const RESAMPLED_MAX: u32 = 1280;

    /// 生成缩略图（webp 格式），返回 None 如果不是图片
    /// 保持原始纵横比，长边不超过 THUMB_MAX，避免裁剪长图
    pub fn generate_thumbnail(data: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
        let img = match image::load_from_memory(data) {
            Ok(img) => img,
            Err(_) => return Ok(None),
        };
        let resized = img.resize(THUMB_MAX, THUMB_MAX, image::imageops::FilterType::Lanczos3);
        let mut buf = Vec::new();
        resized.write_to(
            &mut std::io::Cursor::new(&mut buf),
            image::ImageFormat::WebP,
        )?;
        Ok(Some(buf))
    }

    /// 生成 resampled 版本（1280px 长边 webp），返回 None 如果不是图片或原图已经足够小
    pub fn generate_resampled(data: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
        let img = match image::load_from_memory(data) {
            Ok(img) => img,
            Err(_) => return Ok(None),
        };
        let (w, h) = (img.width(), img.height());
        // 如果原图长边不超过 resampled 上限，不生成（直接用原图）
        if w <= RESAMPLED_MAX && h <= RESAMPLED_MAX {
            return Ok(None);
        }
        let resized = img.resize(RESAMPLED_MAX, RESAMPLED_MAX, image::imageops::FilterType::Lanczos3);
        let mut buf = Vec::new();
        resized.write_to(
            &mut std::io::Cursor::new(&mut buf),
            image::ImageFormat::WebP,
        )?;
        Ok(Some(buf))
    }

    /// 从视频中提取缩略图（需要系统安装 ffmpeg）
    /// 提取第 1 秒的画面，缩放到 300px，输出 webp
    pub async fn generate_video_thumbnail(video_path: &std::path::Path) -> anyhow::Result<Option<Vec<u8>>> {
        let path_str = video_path.to_str().ok_or_else(|| anyhow::anyhow!("invalid video path"))?;
        let output = tokio::process::Command::new("ffmpeg")
            .args([
                "-i", path_str,
                "-ss", "00:00:01",
                "-vframes", "1",
                "-vf", &format!("scale={THUMB_MAX}:{THUMB_MAX}:force_original_aspect_ratio=decrease"),
                "-f", "webp",
                "-y", "pipe:1",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
            .await;

        match output {
            Ok(out) if out.status.success() && !out.stdout.is_empty() => Ok(Some(out.stdout)),
            _ => Ok(None),
        }
    }
}
