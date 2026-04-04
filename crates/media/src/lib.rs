//! 图片/视频变体生成：缩略图（300px）和 resampled 降采样（1280px）。
//! server 和 client 共用，避免重复实现。

pub const THUMB_MAX: u32 = 300;
pub const RESAMPLED_MAX: u32 = 1280;

/// 生成缩略图（最大 300px，WebP，Lanczos3）。
/// 图片无法解码时返回 None。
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

/// 生成 resampled 版本：超过 1280px 时降采样，否则直接编码为 WebP。
/// 图片无法解码时返回 None。
pub fn generate_resampled(data: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
    let img = match image::load_from_memory(data) {
        Ok(img) => img,
        Err(_) => return Ok(None),
    };
    let (w, h) = (img.width(), img.height());
    let output = if w > RESAMPLED_MAX || h > RESAMPLED_MAX {
        img.resize(
            RESAMPLED_MAX,
            RESAMPLED_MAX,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        // 原图已在范围内，直接转 WebP，无需缩放
        img
    };
    let mut buf = Vec::new();
    output.write_to(
        &mut std::io::Cursor::new(&mut buf),
        image::ImageFormat::WebP,
    )?;
    Ok(Some(buf))
}

/// 视频缩略图：提取第 1 秒帧，通过 ffmpeg 输出 WebP。
/// ffmpeg 不可用或失败时返回 None。
pub async fn generate_video_thumbnail(
    video_path: &std::path::Path,
) -> anyhow::Result<Option<Vec<u8>>> {
    let path_str = video_path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("invalid video path"))?;
    let output = tokio::process::Command::new("ffmpeg")
        .args([
            "-i",
            path_str,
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
        Ok(out) if out.status.success() && !out.stdout.is_empty() => Ok(Some(out.stdout)),
        _ => Ok(None),
    }
}
