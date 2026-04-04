use std::fs;
use std::path::{Path, PathBuf};

use client::cache::BlobCache;
use domain::CacheTier;

fn blob_path(root: &Path, hash: &str) -> PathBuf {
    root.join("blobs").join(BlobCache::hash_to_rel(hash))
}

fn resampled_path(root: &Path, hash: &str) -> PathBuf {
    root.join("resampled")
        .join(format!("{}.webp", BlobCache::hash_to_rel(hash)))
}

fn thumbnail_path(root: &Path, hash: &str) -> PathBuf {
    root.join("thumbs")
        .join(format!("{}.webp", BlobCache::hash_to_rel(hash)))
}

fn write_file(path: &Path, data: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, data).unwrap();
}

#[tokio::test]
async fn test_scan_restores_cache_state_for_fresh_instance() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let hash = BlobCache::hash(b"restore-me");

    write_file(&blob_path(&root, &hash), b"blob");
    write_file(&resampled_path(&root, &hash), b"resampled");
    write_file(&thumbnail_path(&root, &hash), b"thumb");

    let cache = BlobCache::new(&root);
    cache.ensure_dirs().await.unwrap();
    cache.scan().await;

    assert!(cache.has_blob(&hash).await);
    assert!(cache.has_resampled(&hash).await);
    assert!(cache.has_thumbnail(&hash).await);
    assert_eq!(cache.content_tier(&hash).await, CacheTier::Full);
}

#[tokio::test]
async fn test_scan_clears_stale_in_memory_state_after_file_removed() {
    let dir = tempfile::tempdir().unwrap();
    let cache = BlobCache::new(dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();

    let (hash, _) = cache.store_blob(b"transient").await.unwrap();
    assert!(cache.has_blob(&hash).await);

    fs::remove_file(blob_path(cache.root(), &hash)).unwrap();
    cache.scan().await;

    assert!(!cache.has_blob(&hash).await);
    assert_eq!(cache.content_tier(&hash).await, CacheTier::None);
}

#[tokio::test]
async fn test_store_blob_downloaded_rejects_hash_mismatch_without_writing_file() {
    let dir = tempfile::tempdir().unwrap();
    let cache = BlobCache::new(dir.path().join("cache"));
    cache.ensure_dirs().await.unwrap();

    let expected_hash = BlobCache::hash(b"expected");
    let err = cache
        .store_blob_downloaded(b"different-bytes", &expected_hash)
        .await;

    assert!(err.is_err());
    assert!(!cache.has_blob(&expected_hash).await);
    assert!(!blob_path(cache.root(), &expected_hash).exists());
}

#[tokio::test]
async fn test_thumbnail_reads_hit_memory_cache_until_scan_rebuilds_runtime_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let cache = BlobCache::new(&root);
    cache.ensure_dirs().await.unwrap();

    let hash = BlobCache::hash(b"thumb-cache");
    let path = thumbnail_path(&root, &hash);

    write_file(&path, b"thumb-v1");
    cache.scan().await;

    assert_eq!(
        cache.read_thumbnail_by_hash(&hash).await.unwrap(),
        b"thumb-v1"
    );

    write_file(&path, b"thumb-v2");
    assert_eq!(
        cache.read_thumbnail_by_hash(&hash).await.unwrap(),
        b"thumb-v1"
    );

    cache.scan().await;
    assert_eq!(
        cache.read_thumbnail_by_hash(&hash).await.unwrap(),
        b"thumb-v2"
    );
}
