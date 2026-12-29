use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditRecord {
    pub timestamp: DateTime<Utc>,
    pub plan_id: String,
    pub action: String,
    pub rule_id: Option<String>,
    pub target: String,
    pub dry_run: bool,
    pub success: bool,
    pub bytes_reclaimed: u64,
    pub restore_hint: Option<String>,
    pub error: Option<String>,
}

/// Crash-safe, thread-synchronized append-only `operations.jsonl` journal with fsync,
/// symlink rejection, automatic rotation, and corrupt-line-tolerant bounded tail reads.
#[derive(Debug)]
pub struct AuditJournal {
    path: PathBuf,
    max_bytes: AtomicU64,
    io_lock: Mutex<()>,
}

impl AuditJournal {
    pub fn new(path: PathBuf, max_bytes: u64) -> Self {
        Self {
            path,
            max_bytes: AtomicU64::new(max_bytes.max(64 * 1024)),
            io_lock: Mutex::new(()),
        }
    }

    pub fn set_max_bytes(&self, max_bytes: u64) {
        self.max_bytes
            .store(max_bytes.max(64 * 1024), Ordering::Relaxed);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(&self, record: &AuditRecord) -> anyhow::Result<()> {
        let _guard = self.io_lock.lock().expect("audit lock poisoned");

        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&self.path) {
            if meta.file_type().is_symlink() {
                anyhow::bail!(
                    "Refusing to append audit log through symlink: {}",
                    self.path.display()
                );
            }
        }
        self.rotate_if_needed()?;

        let mut line = serde_json::to_string(record)?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())?;
        file.sync_data()?;
        Ok(())
    }

    fn rotate_if_needed(&self) -> anyhow::Result<()> {
        let limit = self.max_bytes.load(Ordering::Relaxed);
        if let Ok(meta) = std::fs::symlink_metadata(&self.path) {
            if meta.is_file() && meta.len() >= limit {
                let rotated = self.path.with_extension("jsonl.1");
                let _ = std::fs::remove_file(&rotated);
                std::fs::rename(&self.path, &rotated)?;
            }
        }
        Ok(())
    }

    /// Reads the latest `limit` audit records into a bounded `VecDeque`.
    /// Tolerates corrupted or non-UTF-8 mid-file crash lines without losing newer records!
    pub fn read_recent(&self, limit: usize) -> anyhow::Result<Vec<AuditRecord>> {
        let _guard = self.io_lock.lock().expect("audit lock poisoned");
        if limit == 0 || !self.path.exists() {
            return Ok(Vec::new());
        }
        if let Ok(meta) = std::fs::symlink_metadata(&self.path) {
            if meta.file_type().is_symlink() {
                anyhow::bail!(
                    "Refusing to read symlink audit log: {}",
                    self.path.display()
                );
            }
        }

        let file = File::open(&self.path)?;
        let mut reader = BufReader::new(file);
        let mut ring: VecDeque<AuditRecord> = VecDeque::with_capacity(limit.min(512) + 1);
        let mut buf = Vec::with_capacity(512);

        loop {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            let Ok(text) = std::str::from_utf8(&buf) else {
                // Corrupt non-UTF-8 bytes from sudden power loss: skip and continue to newer entries!
                continue;
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<AuditRecord>(trimmed) {
                if ring.len() >= limit {
                    ring.pop_front();
                }
                ring.push_back(rec);
            }
        }

        let mut out: Vec<AuditRecord> = ring.into_iter().collect();
        out.reverse();
        Ok(out)
    }
}
