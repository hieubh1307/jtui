//! On-disk LRU attachment cache rooted at `<cache_dir>/jtui/attachments/{site-hash}/{id}`.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;

use crate::media::MediaError;

/// Default maximum disk cache size in bytes (500 MB per PLAN §6).
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 500 * 1024 * 1024;

/// Disk-backed LRU cache for downloaded Jira attachments.
#[derive(Debug, Clone)]
pub struct DiskCache {
    dir: PathBuf,
    max_bytes: u64,
}

impl DiskCache {
    /// Creates a new [`DiskCache`] rooted at `dir` with an LRU size cap of `max_bytes`.
    #[must_use]
    pub fn new(dir: PathBuf, max_bytes: u64) -> Self {
        Self { dir, max_bytes }
    }

    /// Creates a [`DiskCache`] in the platform cache directory for the given Jira `base_url`.
    #[must_use]
    pub fn for_site(base_url: &str, max_bytes: u64) -> Self {
        Self::new(default_attachment_cache_dir(base_url), max_bytes)
    }

    /// Returns the cache directory root path.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the configured LRU cap in bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Computes the safe on-disk path for `attachment_id`.
    #[must_use]
    pub fn entry_path(&self, attachment_id: &str) -> PathBuf {
        self.dir.join(sanitize_attachment_id(attachment_id))
    }

    /// Reads cached bytes for `attachment_id`, updating its modification time on hit for LRU tracking.
    pub fn get(&self, attachment_id: &str) -> Result<Option<(Vec<u8>, PathBuf)>, MediaError> {
        let path = self.entry_path(attachment_id);
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(&path)?;
        let _ = touch_mtime(&path, SystemTime::now());
        Ok(Some((bytes, path)))
    }

    /// Returns the cached path if present on disk and refreshes its LRU timestamp.
    #[must_use]
    pub fn get_path(&self, attachment_id: &str) -> Option<PathBuf> {
        let path = self.entry_path(attachment_id);
        if path.is_file() {
            let _ = touch_mtime(&path, SystemTime::now());
            Some(path)
        } else {
            None
        }
    }

    /// Atomically writes `bytes` to the cache under `attachment_id` and evicts LRU entries over cap.
    pub fn put(&self, attachment_id: &str, bytes: &[u8]) -> Result<PathBuf, MediaError> {
        self.put_with_time(attachment_id, bytes, SystemTime::now())
    }

    /// Writes `bytes` with an explicit modification timestamp (used by deterministic LRU unit tests).
    pub fn put_with_time(
        &self,
        attachment_id: &str,
        bytes: &[u8],
        mtime: SystemTime,
    ) -> Result<PathBuf, MediaError> {
        fs::create_dir_all(&self.dir)?;
        let final_path = self.entry_path(attachment_id);
        let safe_id = sanitize_attachment_id(attachment_id);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_path = self
            .dir
            .join(format!(".{safe_id}.tmp.{}.{nonce}", std::process::id()));

        fs::write(&tmp_path, bytes)?;
        let _ = touch_mtime(&tmp_path, mtime);
        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(MediaError::Io(err));
        }
        let _ = touch_mtime(&final_path, mtime);

        self.evict_lru(Some(&final_path))?;
        Ok(final_path)
    }

    /// Updates the modification timestamp of an existing cache entry (helper for LRU tracking & tests).
    pub fn touch(&self, attachment_id: &str, mtime: SystemTime) -> Result<bool, MediaError> {
        let path = self.entry_path(attachment_id);
        if !path.is_file() {
            return Ok(false);
        }
        touch_mtime(&path, mtime)?;
        Ok(true)
    }

    /// Computes total cached bytes currently stored in this cache directory.
    pub fn current_size_bytes(&self) -> Result<u64, MediaError> {
        if !self.dir.exists() {
            return Ok(0);
        }
        let entries = self.scan_entries()?;
        Ok(entries.iter().map(|e| e.size).sum())
    }

    /// Evicts least-recently-used entries until total cache size is `<= max_bytes`.
    ///
    /// Returns the number of files removed.
    pub fn evict_lru(&self, protect: Option<&Path>) -> Result<usize, MediaError> {
        if !self.dir.exists() {
            return Ok(0);
        }

        let mut entries = self.scan_entries()?;
        let mut total: u64 = entries.iter().map(|e| e.size).sum();
        if total <= self.max_bytes {
            return Ok(0);
        }

        // Evict oldest modification timestamp first; tie-break by path for deterministic order.
        entries.sort_by(|a, b| {
            a.modified
                .cmp(&b.modified)
                .then_with(|| a.path.cmp(&b.path))
        });

        let mut removed = 0_usize;
        for entry in entries {
            if total <= self.max_bytes {
                break;
            }
            if protect.is_some_and(|p| p == entry.path) {
                continue;
            }
            if fs::remove_file(&entry.path).is_ok() {
                total = total.saturating_sub(entry.size);
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn scan_entries(&self) -> Result<Vec<CacheEntry>, MediaError> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let entry = item?;
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|s| s.to_str())
                && name.starts_with('.')
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            entries.push(CacheEntry {
                path,
                size: meta.len(),
                modified,
            });
        }
        Ok(entries)
    }
}

struct CacheEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

/// Computes the platform attachment cache directory `jtui/attachments/{site-hash}`.
#[must_use]
pub fn default_attachment_cache_dir(base_url: &str) -> PathBuf {
    let base = ProjectDirs::from("", "", "jtui")
        .map(|proj| proj.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("jtui"));
    base.join("attachments").join(site_hash(base_url))
}

/// Computes a deterministic 16-hex-character FNV-1a 64-bit hash of a normalized Jira site URL.
#[must_use]
pub fn site_hash(base_url: &str) -> String {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let normalized = base_url.trim().trim_end_matches('/').to_ascii_lowercase();
    let mut hash = FNV_OFFSET;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!("{hash:016x}")
}

/// Sanitizes an attachment ID into a single safe filename without path separators or traversal.
#[must_use]
pub fn sanitize_attachment_id(id: &str) -> String {
    let cleaned: String = id
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.starts_with('.') {
        format!("att_{}", site_hash(id))
    } else {
        cleaned
    }
}

fn touch_mtime(path: &Path, mtime: SystemTime) -> std::io::Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_modified(mtime)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "jtui-cache-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn site_hash_is_normalized_and_deterministic() {
        let a = site_hash("https://Example-Site.Atlassian.Net/");
        let b = site_hash("https://example-site.atlassian.net");
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn sanitizes_traversal_attachment_ids() {
        assert_eq!(sanitize_attachment_id("att-101"), "att-101");
        let nasty = sanitize_attachment_id("../../etc/passwd");
        assert!(!nasty.contains('/'));
        assert!(!nasty.starts_with('.'));
    }

    #[test]
    fn disk_cache_hits_and_evicts_least_recently_used_entries() {
        let dir = unique_temp_dir("lru");
        // Cap at 250 bytes; each entry is 100 bytes so at most 2 entries fit.
        let cache = DiskCache::new(dir.clone(), 250);
        let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        cache
            .put_with_time("att-1", &[1_u8; 100], t0)
            .expect("put att-1");
        cache
            .put_with_time("att-2", &[2_u8; 100], t0 + Duration::from_secs(10))
            .expect("put att-2");
        assert_eq!(cache.current_size_bytes().expect("size"), 200);

        // Touch att-1 so att-2 becomes the least recently used entry.
        assert!(
            cache
                .touch("att-1", t0 + Duration::from_secs(20))
                .expect("touch att-1")
        );

        // Insert att-3 (100 bytes) -> total 300 > 250 -> att-2 must be evicted, att-1 & att-3 survive.
        cache
            .put_with_time("att-3", &[3_u8; 100], t0 + Duration::from_secs(30))
            .expect("put att-3");

        assert!(cache.get("att-2").expect("get att-2").is_none());
        let (bytes_1, _) = cache
            .get("att-1")
            .expect("get att-1")
            .expect("att-1 should survive LRU eviction");
        assert_eq!(bytes_1.len(), 100);
        let (bytes_3, _) = cache
            .get("att-3")
            .expect("get att-3")
            .expect("att-3 should be cached");
        assert_eq!(bytes_3.len(), 100);
        assert!(cache.current_size_bytes().expect("size") <= 250);

        let _ = fs::remove_dir_all(&dir);
    }
}
