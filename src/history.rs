//! Local file version history backed by a dedicated SQLite store
//! (`<data_dir>/peeklet/history.db`), completely separate from `peeklet.db`.
//!
//! Storage model:
//! - Text files (Markdown, Typst, code, SVG, CSV, plain text) are stored as
//!   zlib-compressed periodic keyframes (`text_keyframe`, every 32 versions)
//!   plus zlib-compressed line-level forward deltas (`text_delta`).
//! - The `payload_kind` column + `BLOB` payload are intentionally generic so
//!   future binary file history (e.g. `binary_blob`, `pdf_order`, `ink_strokes`)
//!   can plug into the exact same table and timeline UI without schema migration.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::PathBuf;

use chrono::{DateTime, Local, TimeZone};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

/// Write a full compressed keyframe every N versions so reconstructing any
/// historical revision never walks more than `KEYFRAME_INTERVAL - 1` deltas.
const KEYFRAME_INTERVAL: usize = 32;

/// Payload format stored in `versions.payload_kind`.
/// Designed so binary payload variants can be added without changing the schema.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PayloadKind {
    TextKeyframe,
    TextDelta,
    PdfBlob,
}

impl PayloadKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PayloadKind::TextKeyframe => "text_keyframe",
            PayloadKind::TextDelta => "text_delta",
            PayloadKind::PdfBlob => "pdf_blob",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "text_keyframe" => Some(PayloadKind::TextKeyframe),
            "text_delta" => Some(PayloadKind::TextDelta),
            "pdf_blob" => Some(PayloadKind::PdfBlob),
            _ => None,
        }
    }
}

/// Lightweight metadata row shown in the Version History sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionSummary {
    pub id: i64,
    pub file_path: String,
    pub created_at: i64,
    pub byte_size: usize,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub pages_moved: usize,
    pub label: Option<String>,
    pub payload_kind: String,
}

impl VersionSummary {
    /// Human-friendly date group heading ("Today", "Yesterday", or "Dec 2, 2026").
    pub fn date_group(&self, now: DateTime<Local>) -> String {
        let Some(dt) = Local.timestamp_opt(self.created_at, 0).single() else {
            return "Earlier".to_string();
        };
        let today = now.date_naive();
        let d = dt.date_naive();
        if d == today {
            "Today".to_string()
        } else if today.signed_duration_since(d).num_days() == 1 {
            "Yesterday".to_string()
        } else {
            dt.format("%b %-d, %Y").to_string()
        }
    }

    /// Full readable date + time matching Google Docs (e.g. "December 2, 6:51 PM").
    pub fn full_date_time(&self) -> String {
        Local
            .timestamp_opt(self.created_at, 0)
            .single()
            .map(|dt| dt.format("%B %-d, %-I:%M %p").to_string())
            .unwrap_or_default()
    }

    /// Short clock time (e.g. "6:14 PM").
    pub fn time_label(&self) -> String {
        Local
            .timestamp_opt(self.created_at, 0)
            .single()
            .map(|dt| dt.format("%-I:%M %p").to_string())
            .unwrap_or_default()
    }
}

pub struct HistoryStore {
    conn: rusqlite::Connection,
}

impl HistoryStore {
    pub fn open_default() -> Self {
        let dir = dirs::data_dir()
            .map(|d| d.join("peeklet"))
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&dir);
        let conn = rusqlite::Connection::open(dir.join("history.db"))
            .expect("open peeklet history db");
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Self {
        let conn = rusqlite::Connection::open_in_memory().expect("open in-memory history db");
        Self::init(conn)
    }

    fn init(conn: rusqlite::Connection) -> Self {
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS versions (
                 id            INTEGER PRIMARY KEY AUTOINCREMENT,
                 file_path     TEXT NOT NULL,
                 created_at    INTEGER NOT NULL,
                 content_hash  TEXT NOT NULL,
                 payload_kind  TEXT NOT NULL,
                 parent_id     INTEGER,
                 payload       BLOB NOT NULL,
                 byte_size     INTEGER NOT NULL,
                 lines_added   INTEGER NOT NULL DEFAULT 0,
                 lines_removed INTEGER NOT NULL DEFAULT 0,
                 pages_moved   INTEGER NOT NULL DEFAULT 0,
                 label         TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_versions_file_time
                 ON versions (file_path, created_at DESC, id DESC);",
        )
        .expect("init peeklet history db");
        let _ = conn.execute(
            "ALTER TABLE versions ADD COLUMN pages_moved INTEGER NOT NULL DEFAULT 0",
            [],
        );
        Self { conn }
    }

    /// Whether any saved versions exist for `file_path` yet.
    pub fn has_versions(&self, file_path: &str) -> bool {
        let norm_path = normalize_path(file_path);
        self.conn
            .query_row(
                "SELECT 1 FROM versions WHERE file_path = ?1 LIMIT 1",
                [norm_path],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// If `file_path` is already tracked in `history.db` and the on-disk text
    /// differs from the latest stored version (meaning it was edited outside
    /// Peeklet), record a new `"External edit"` version automatically.
    ///
    /// Does nothing for untracked files or unchanged files.
    pub fn record_external_if_changed(
        &self,
        file_path: &str,
        disk_text: &str,
    ) -> Option<VersionSummary> {
        let norm_path = normalize_path(file_path);
        let latest = self.latest_meta(&norm_path)?;
        let hash = content_hash(disk_text.as_bytes());
        if latest.content_hash == hash {
            return None;
        }
        self.record_text_save(file_path, disk_text, Some("External edit"))
    }

    /// Record a text file save into version history.
    ///
    /// - Skips duplicates when the content hash matches the latest version
    ///   (unless a `label` is provided, in which case it names that version).
    /// - Uses zlib-compressed forward line deltas between periodic keyframes.
    pub fn record_text_save(
        &self,
        file_path: &str,
        text: &str,
        label: Option<&str>,
    ) -> Option<VersionSummary> {
        let now = Local::now().timestamp();
        self.record_text_save_at(file_path, text, label, now)
    }

    pub fn record_text_save_at(
        &self,
        file_path: &str,
        text: &str,
        label: Option<&str>,
        now: i64,
    ) -> Option<VersionSummary> {
        let norm_path = normalize_path(file_path);
        let hash = content_hash(text.as_bytes());
        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Inspect latest existing version for this file.
        let latest = self.latest_meta(&norm_path);
        if let Some(ref prev) = latest {
            if prev.content_hash == hash {
                if let Some(ref lbl) = clean_label {
                    let _ = self.rename_version(prev.id, Some(lbl));
                    return self.get_summary(prev.id);
                }
                return None;
            }
        }

        // Decide keyframe vs forward delta from `latest`.
        let (kind, parent_id, payload, added, removed) = match latest {
            Some(ref prev) if self.delta_chain_len(prev.id) + 1 < KEYFRAME_INTERVAL => {
                if let Some(prev_text) = self.load_text_version(prev.id) {
                    let (delta_bytes, a, r) = encode_line_delta(&prev_text, text);
                    (
                        PayloadKind::TextDelta,
                        Some(prev.id),
                        compress_bytes(&delta_bytes),
                        a,
                        r,
                    )
                } else {
                    (
                        PayloadKind::TextKeyframe,
                        None,
                        compress_bytes(text.as_bytes()),
                        0,
                        0,
                    )
                }
            }
            Some(ref prev) => {
                let (a, r) = self
                    .load_text_version(prev.id)
                    .map(|prev_text| {
                        let (_, a, r) = encode_line_delta(&prev_text, text);
                        (a, r)
                    })
                    .unwrap_or((0, 0));
                (
                    PayloadKind::TextKeyframe,
                    None,
                    compress_bytes(text.as_bytes()),
                    a,
                    r,
                )
            }
            None => (
                PayloadKind::TextKeyframe,
                None,
                compress_bytes(text.as_bytes()),
                0,
                0,
            ),
        };

        self.conn
            .execute(
                "INSERT INTO versions
                 (file_path, created_at, content_hash, payload_kind, parent_id,
                  payload, byte_size, lines_added, lines_removed, label)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    norm_path,
                    now,
                    hash,
                    kind.as_str(),
                    parent_id,
                    payload,
                    text.len() as i64,
                    added as i64,
                    removed as i64,
                    clean_label,
                ],
            )
            .ok()?;

        let id = self.conn.last_insert_rowid();
        self.get_summary(id)
    }

    /// List all saved versions for `file_path`, newest first.
    pub fn list_versions(&self, file_path: &str) -> Vec<VersionSummary> {
        let norm_path = normalize_path(file_path);
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, file_path, created_at, byte_size, lines_added,
                    lines_removed, pages_moved, label, payload_kind
             FROM versions
             WHERE file_path = ?1
             ORDER BY created_at DESC, id DESC",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([norm_path], |row| {
            Ok(VersionSummary {
                id: row.get(0)?,
                file_path: row.get(1)?,
                created_at: row.get(2)?,
                byte_size: row.get::<_, i64>(3)?.max(0) as usize,
                lines_added: row.get::<_, i64>(4)?.max(0) as usize,
                lines_removed: row.get::<_, i64>(5)?.max(0) as usize,
                pages_moved: row.get::<_, i64>(6)?.max(0) as usize,
                label: row.get(7)?,
                payload_kind: row.get(8)?,
            })
        });
        match rows {
            Ok(iter) => iter.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Reconstruct the full UTF-8 text of a saved version by walking back to its
    /// keyframe and replaying any compressed deltas forward.
    pub fn load_text_version(&self, version_id: i64) -> Option<String> {
        let mut chain: Vec<(PayloadKind, Vec<u8>)> = Vec::new();
        let mut cur = Some(version_id);
        let mut guard = 0usize;
        while let Some(id) = cur {
            guard += 1;
            if guard > KEYFRAME_INTERVAL + 4 {
                return None;
            }
            let row: (String, Option<i64>, Vec<u8>) = self
                .conn
                .query_row(
                    "SELECT payload_kind, parent_id, payload FROM versions WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .ok()?;
            let kind = PayloadKind::from_str(&row.0)?;
            chain.push((kind, row.2));
            if kind == PayloadKind::TextKeyframe {
                break;
            }
            cur = row.1;
        }
        let (first_kind, first_payload) = chain.pop()?;
        if first_kind != PayloadKind::TextKeyframe {
            return None;
        }
        let mut text = String::from_utf8(decompress_bytes(&first_payload)?).ok()?;
        while let Some((kind, payload)) = chain.pop() {
            if kind != PayloadKind::TextDelta {
                return None;
            }
            let delta = decompress_bytes(&payload)?;
            text = apply_line_delta(&text, &delta)?;
        }
        Some(text)
    }

    /// Record a PDF save (zlib-compressed PDF bytes) into version history.
    pub fn record_pdf_save(
        &self,
        file_path: &str,
        pdf_bytes: &[u8],
        label: Option<&str>,
        pages_added: i64,
        pages_removed: i64,
        pages_moved: i64,
    ) -> Option<VersionSummary> {
        let now = Local::now().timestamp();
        self.record_pdf_save_at(
            file_path,
            pdf_bytes,
            label,
            pages_added,
            pages_removed,
            pages_moved,
            now,
        )
    }

    pub fn record_pdf_save_at(
        &self,
        file_path: &str,
        pdf_bytes: &[u8],
        label: Option<&str>,
        pages_added: i64,
        pages_removed: i64,
        pages_moved: i64,
        now: i64,
    ) -> Option<VersionSummary> {
        let norm_path = normalize_path(file_path);
        let hash = content_hash(pdf_bytes);
        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(prev) = self.latest_meta(&norm_path) {
            if prev.content_hash == hash {
                if let Some(ref lbl) = clean_label {
                    let _ = self.rename_version(prev.id, Some(lbl));
                    return self.get_summary(prev.id);
                }
                return None;
            }
        }

        let payload = compress_bytes(pdf_bytes);
        self.conn
            .execute(
                "INSERT INTO versions
                 (file_path, created_at, content_hash, payload_kind, parent_id,
                  payload, byte_size, lines_added, lines_removed, pages_moved, label)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    norm_path,
                    now,
                    hash,
                    PayloadKind::PdfBlob.as_str(),
                    payload,
                    pdf_bytes.len() as i64,
                    pages_added.max(0),
                    pages_removed.max(0),
                    pages_moved.max(0),
                    clean_label,
                ],
            )
            .ok()?;

        let id = self.conn.last_insert_rowid();
        self.get_summary(id)
    }

    /// Reconstruct the raw PDF bytes of a historical `pdf_blob` version.
    pub fn load_pdf_version(&self, version_id: i64) -> Option<Vec<u8>> {
        let row: (String, Vec<u8>) = self
            .conn
            .query_row(
                "SELECT payload_kind, payload FROM versions WHERE id = ?1",
                [version_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        if PayloadKind::from_str(&row.0) != Some(PayloadKind::PdfBlob) {
            return None;
        }
        decompress_bytes(&row.1)
    }

    /// Set or clear a user-chosen name on a version (pinning it).
    pub fn rename_version(&self, version_id: i64, label: Option<&str>) -> bool {
        let clean = label.map(str::trim).filter(|s| !s.is_empty());
        self.conn
            .execute(
                "UPDATE versions SET label = ?1 WHERE id = ?2",
                rusqlite::params![clean, version_id],
            )
            .is_ok()
    }

    /// Update stored diff counts for a version (used to repair legacy PDF rows
    /// created before `pages_moved` was tracked separately).
    pub fn update_version_stats(
        &self,
        version_id: i64,
        lines_added: i64,
        lines_removed: i64,
        pages_moved: i64,
    ) {
        let _ = self.conn.execute(
            "UPDATE versions SET lines_added = ?1, lines_removed = ?2, pages_moved = ?3 WHERE id = ?4",
            rusqlite::params![
                lines_added.max(0),
                lines_removed.max(0),
                pages_moved.max(0),
                version_id
            ],
        );
    }

    fn get_summary(&self, id: i64) -> Option<VersionSummary> {
        self.conn
            .query_row(
                "SELECT id, file_path, created_at, byte_size, lines_added,
                        lines_removed, pages_moved, label, payload_kind
                 FROM versions WHERE id = ?1",
                [id],
                |row| {
                    Ok(VersionSummary {
                        id: row.get(0)?,
                        file_path: row.get(1)?,
                        created_at: row.get(2)?,
                        byte_size: row.get::<_, i64>(3)?.max(0) as usize,
                        lines_added: row.get::<_, i64>(4)?.max(0) as usize,
                        lines_removed: row.get::<_, i64>(5)?.max(0) as usize,
                        pages_moved: row.get::<_, i64>(6)?.max(0) as usize,
                        label: row.get(7)?,
                        payload_kind: row.get(8)?,
                    })
                },
            )
            .ok()
    }

    fn latest_meta(&self, norm_path: &str) -> Option<LatestMeta> {
        self.conn
            .query_row(
                "SELECT id, created_at, content_hash, parent_id, label
                 FROM versions
                 WHERE file_path = ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT 1",
                [norm_path],
                |r| {
                    Ok(LatestMeta {
                        id: r.get(0)?,
                        created_at: r.get(1)?,
                        content_hash: r.get(2)?,
                        parent_id: r.get(3)?,
                        label: r.get(4)?,
                    })
                },
            )
            .ok()
    }

    fn delta_chain_len(&self, start_id: i64) -> usize {
        let mut len = 0usize;
        let mut cur = Some(start_id);
        while let Some(id) = cur {
            let row: Option<(String, Option<i64>)> = self
                .conn
                .query_row(
                    "SELECT payload_kind, parent_id FROM versions WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok();
            match row {
                Some((k, parent)) if k == PayloadKind::TextDelta.as_str() => {
                    len += 1;
                    cur = parent;
                }
                _ => break,
            }
            if len > KEYFRAME_INTERVAL {
                break;
            }
        }
        len
    }
}

struct LatestMeta {
    id: i64,
    created_at: i64,
    content_hash: String,
    parent_id: Option<i64>,
    label: Option<String>,
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn content_hash(bytes: &[u8]) -> String {
    let mut h1 = DefaultHasher::new();
    bytes.hash(&mut h1);
    let a = h1.finish();
    let mut h2 = DefaultHasher::new();
    (bytes.len() as u64).hash(&mut h2);
    for &b in bytes.iter().rev() {
        b.hash(&mut h2);
    }
    let b = h2.finish();
    format!("{a:016x}{b:016x}")
}

fn compress_bytes(raw: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = enc.write_all(raw);
    enc.finish().unwrap_or_else(|_| raw.to_vec())
}

fn decompress_bytes(compressed: &[u8]) -> Option<Vec<u8>> {
    let mut dec = ZlibDecoder::new(compressed);
    let mut out = Vec::new();
    dec.read_to_end(&mut out).ok()?;
    Some(out)
}

// ---------- Compact line-delta codec ----------
//
// Binary format:
//   [u8 op]
//     op = 0 => Copy lines from base: [u32 start_line_le][u32 count_le]
//     op = 1 => Insert literal UTF-8 slice: [u32 byte_len_le][utf8 bytes]
//
// Lines include their exact trailing newline (`split_inclusive('\n')`) so
// round-tripping preserves `\n`, `\r\n`, and trailing-newline presence 100%.

fn split_lines_exact(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split_inclusive('\n').collect()
}

fn encode_line_delta(base: &str, target: &str) -> (Vec<u8>, usize, usize) {
    let a = split_lines_exact(base);
    let b = split_lines_exact(target);
    let ops = diff_slices(&a, &b);

    let mut out = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;

    let mut i = 0usize;
    while i < ops.len() {
        match ops[i] {
            SliceOp::Equal(ai, _) => {
                let start = ai;
                let mut count = 1usize;
                while i + 1 < ops.len() {
                    if let SliceOp::Equal(next_ai, _) = ops[i + 1] {
                        if next_ai == start + count {
                            count += 1;
                            i += 1;
                            continue;
                        }
                    }
                    break;
                }
                out.push(0u8);
                out.extend_from_slice(&(start as u32).to_le_bytes());
                out.extend_from_slice(&(count as u32).to_le_bytes());
            }
            SliceOp::Delete(_) => {
                removed += 1;
            }
            SliceOp::Insert(bi) => {
                let mut lit = String::from(b[bi]);
                added += 1;
                while i + 1 < ops.len() {
                    if let SliceOp::Insert(next_bi) = ops[i + 1] {
                        lit.push_str(b[next_bi]);
                        added += 1;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let bytes = lit.as_bytes();
                out.push(1u8);
                out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                out.extend_from_slice(bytes);
            }
        }
        i += 1;
    }

    (out, added, removed)
}

fn apply_line_delta(base: &str, delta: &[u8]) -> Option<String> {
    let a = split_lines_exact(base);
    let mut out = String::with_capacity(base.len());
    let mut pos = 0usize;
    while pos < delta.len() {
        let op = delta[pos];
        pos += 1;
        match op {
            0 => {
                if pos + 8 > delta.len() {
                    return None;
                }
                let start = u32::from_le_bytes(delta[pos..pos + 4].try_into().ok()?) as usize;
                let count = u32::from_le_bytes(delta[pos + 4..pos + 8].try_into().ok()?) as usize;
                pos += 8;
                if start + count > a.len() {
                    return None;
                }
                for line in &a[start..start + count] {
                    out.push_str(line);
                }
            }
            1 => {
                if pos + 4 > delta.len() {
                    return None;
                }
                let len = u32::from_le_bytes(delta[pos..pos + 4].try_into().ok()?) as usize;
                pos += 4;
                if pos + len > delta.len() {
                    return None;
                }
                let s = std::str::from_utf8(&delta[pos..pos + len]).ok()?;
                pos += len;
                out.push_str(s);
            }
            _ => return None,
        }
    }
    Some(out)
}

// ---------- Inline word-level diff for the canvas preview ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSegment {
    Unchanged(String),
    Removed(String),
    Added(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub line_no: Option<usize>,
    pub segments: Vec<DiffSegment>,
}

#[derive(Clone, Debug)]
pub struct InlineDiff {
    pub lines: Vec<DiffLine>,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub has_changes: bool,
}

/// Compute an inline word-level diff transforming `current_text` into
/// `target_text` (e.g. previewing restoring an older version).
///
/// - `Removed` tokens = text in `current_text` that will be removed/replaced.
/// - `Added` tokens = text from `target_text` that will be restored.
pub fn compute_inline_diff(current_text: &str, target_text: &str) -> InlineDiff {
    let old_lines: Vec<&str> = current_text.lines().collect();
    let new_lines: Vec<&str> = target_text.lines().collect();
    let ops = diff_slices(&old_lines, &new_lines);

    let mut out_lines: Vec<DiffLine> = Vec::new();
    let mut lines_added = 0usize;
    let mut lines_removed = 0usize;
    let mut display_line = 1usize;

    let mut i = 0usize;
    while i < ops.len() {
        match ops[i] {
            SliceOp::Equal(oi, _) => {
                out_lines.push(DiffLine {
                    line_no: Some(display_line),
                    segments: vec![DiffSegment::Unchanged(old_lines[oi].to_string())],
                });
                display_line += 1;
                i += 1;
            }
            SliceOp::Delete(_) | SliceOp::Insert(_) => {
                // Collect contiguous change hunk of deletes + inserts.
                let mut dels = Vec::new();
                let mut ins = Vec::new();
                while i < ops.len() {
                    match ops[i] {
                        SliceOp::Delete(oi) => {
                            dels.push(old_lines[oi]);
                            lines_removed += 1;
                            i += 1;
                        }
                        SliceOp::Insert(ni) => {
                            ins.push(new_lines[ni]);
                            lines_added += 1;
                            i += 1;
                        }
                        SliceOp::Equal(_, _) => break,
                    }
                }
                let paired = dels.len().min(ins.len());
                for p in 0..paired {
                    let segs = diff_inline_tokens(dels[p], ins[p]);
                    out_lines.push(DiffLine {
                        line_no: Some(display_line),
                        segments: segs,
                    });
                    display_line += 1;
                }
                for &d in &dels[paired..] {
                    out_lines.push(DiffLine {
                        line_no: None,
                        segments: vec![DiffSegment::Removed(d.to_string())],
                    });
                }
                for &n in &ins[paired..] {
                    out_lines.push(DiffLine {
                        line_no: Some(display_line),
                        segments: vec![DiffSegment::Added(n.to_string())],
                    });
                    display_line += 1;
                }
            }
        }
    }

    InlineDiff {
        has_changes: lines_added > 0 || lines_removed > 0,
        lines: out_lines,
        lines_added,
        lines_removed,
    }
}

fn tokenize_for_inline_diff(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        let ch = line[i..].chars().next().unwrap();
        let start = i;
        if ch.is_whitespace() {
            while i < line.len() {
                let c = line[i..].chars().next().unwrap();
                if !c.is_whitespace() {
                    break;
                }
                i += c.len_utf8();
            }
        } else if ch.is_alphanumeric() || ch == '_' {
            while i < line.len() {
                let c = line[i..].chars().next().unwrap();
                if !(c.is_alphanumeric() || c == '_') {
                    break;
                }
                i += c.len_utf8();
            }
        } else {
            let _ = bytes;
            i += ch.len_utf8();
        }
        tokens.push(&line[start..i]);
    }
    tokens
}

fn diff_inline_tokens(old_line: &str, new_line: &str) -> Vec<DiffSegment> {
    let a = tokenize_for_inline_diff(old_line);
    let b = tokenize_for_inline_diff(new_line);
    let ops = diff_slices(&a, &b);

    let mut segs: Vec<DiffSegment> = Vec::new();
    let push_seg = |segs: &mut Vec<DiffSegment>, seg: DiffSegment| {
        match (segs.last_mut(), seg) {
            (Some(DiffSegment::Unchanged(prev)), DiffSegment::Unchanged(s)) => prev.push_str(&s),
            (Some(DiffSegment::Removed(prev)), DiffSegment::Removed(s)) => prev.push_str(&s),
            (Some(DiffSegment::Added(prev)), DiffSegment::Added(s)) => prev.push_str(&s),
            (_, seg) => segs.push(seg),
        }
    };

    for op in ops {
        match op {
            SliceOp::Equal(ai, _) => push_seg(&mut segs, DiffSegment::Unchanged(a[ai].to_string())),
            SliceOp::Delete(ai) => push_seg(&mut segs, DiffSegment::Removed(a[ai].to_string())),
            SliceOp::Insert(bi) => push_seg(&mut segs, DiffSegment::Added(b[bi].to_string())),
        }
    }
    segs
}

// ---------- Generic LCS slice diff with prefix/suffix trimming ----------

#[derive(Clone, Copy, Debug)]
enum SliceOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

fn diff_slices<T: PartialEq>(a: &[T], b: &[T]) -> Vec<SliceOp> {
    let mut prefix = 0usize;
    let min_len = a.len().min(b.len());
    while prefix < min_len && a[prefix] == b[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < (a.len() - prefix).min(b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut out = Vec::with_capacity(a.len().max(b.len()));
    for i in 0..prefix {
        out.push(SliceOp::Equal(i, i));
    }

    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];

    // Guard DP memory for pathological huge diffs (> 400k cells): fall back to
    // delete-all + insert-all for the middle slice so we never lag or OOM.
    if a_mid.is_empty() {
        for j in 0..b_mid.len() {
            out.push(SliceOp::Insert(prefix + j));
        }
    } else if b_mid.is_empty() {
        for i in 0..a_mid.len() {
            out.push(SliceOp::Delete(prefix + i));
        }
    } else if a_mid.len().saturating_mul(b_mid.len()) > 400_000 {
        for i in 0..a_mid.len() {
            out.push(SliceOp::Delete(prefix + i));
        }
        for j in 0..b_mid.len() {
            out.push(SliceOp::Insert(prefix + j));
        }
    } else {
        let n = a_mid.len();
        let m = b_mid.len();
        let cols = m + 1;
        let mut dp = vec![0u32; (n + 1) * cols];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * cols + j] = if a_mid[i] == b_mid[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let mut i = 0usize;
        let mut j = 0usize;
        while i < n && j < m {
            if a_mid[i] == b_mid[j] {
                out.push(SliceOp::Equal(prefix + i, prefix + j));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                out.push(SliceOp::Delete(prefix + i));
                i += 1;
            } else {
                out.push(SliceOp::Insert(prefix + j));
                j += 1;
            }
        }
        while i < n {
            out.push(SliceOp::Delete(prefix + i));
            i += 1;
        }
        while j < m {
            out.push(SliceOp::Insert(prefix + j));
            j += 1;
        }
    }

    let a_suf_start = a.len() - suffix;
    let b_suf_start = b.len() - suffix;
    for k in 0..suffix {
        out.push(SliceOp::Equal(a_suf_start + k, b_suf_start + k));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_reconstructs_and_renames_versions_across_deltas_and_keyframes() {
        let store = HistoryStore::open_in_memory();
        let path = "C:\\notes\\physics.md";

        let mut expected = Vec::new();
        for i in 0..40 {
            let text = format!("# Notes\nLine 1\nRevision {i}\nFooter\n");
            let v = store
                .record_text_save_at(path, &text, None, 1_700_000_000 + (i as i64) * 120)
                .expect("should record version");
            expected.push((v.id, text));
        }

        // Duplicate save with same content is skipped.
        assert!(
            store
                .record_text_save_at(
                    path,
                    &expected.last().unwrap().1,
                    None,
                    1_700_010_000
                )
                .is_none()
        );

        // Verify all 40 versions reconstruct byte-for-byte (spanning a keyframe boundary at 32).
        for (id, want) in &expected {
            let got = store.load_text_version(*id).expect("load version");
            assert_eq!(&got, want);
        }

        // Naming a version persists on the summary.
        let target_id = expected[5].0;
        assert!(store.rename_version(target_id, Some("Before rewrite")));
        let list = store.list_versions(path);
        assert_eq!(list.len(), 40);
        let found = list.iter().find(|v| v.id == target_id).unwrap();
        assert_eq!(found.label.as_deref(), Some("Before rewrite"));
    }

    #[test]
    fn single_word_edit_reports_one_line_changed_and_preserves_both_versions() {
        let store = HistoryStore::open_in_memory();
        let path = "/tmp/doc.typ";
        let orig = (0..249)
            .map(|i| if i == 100 { "color: white".to_string() } else { format!("line {i}") })
            .collect::<Vec<_>>()
            .join("\n");
        let edited = orig.replace("color: white", "color: blue");

        let v1 = store.record_text_save_at(path, &orig, None, 1000).unwrap();
        assert_eq!((v1.lines_added, v1.lines_removed), (0, 0));

        let v2 = store.record_text_save_at(path, &edited, None, 1005).unwrap();
        assert_eq!((v2.lines_added, v2.lines_removed), (1, 1));
        assert_eq!(store.list_versions(path).len(), 2);
        assert_eq!(store.load_text_version(v1.id).as_deref(), Some(orig.as_str()));
        assert_eq!(store.load_text_version(v2.id).as_deref(), Some(edited.as_str()));
    }

    #[test]
    fn records_external_edit_only_for_tracked_changed_files() {
        let store = HistoryStore::open_in_memory();
        let path = "/tmp/notes.md";

        // Untracked file: opening does not pollute history.db.
        assert!(store.record_external_if_changed(path, "v1").is_none());
        assert_eq!(store.list_versions(path).len(), 0);

        // Once tracked via a save, unchanged open is a no-op.
        store.record_text_save_at(path, "v1", None, 1000).unwrap();
        assert!(store.record_external_if_changed(path, "v1").is_none());
        assert_eq!(store.list_versions(path).len(), 1);

        // External modification on disk is auto-recorded as "External edit".
        let ext = store
            .record_external_if_changed(path, "v1\nedited in vscode")
            .expect("should record external edit");
        assert_eq!(ext.label.as_deref(), Some("External edit"));
        assert_eq!(ext.lines_added, 2);
        assert_eq!(store.list_versions(path).len(), 2);
    }

    #[test]
    fn computes_inline_word_level_diff() {
        let current = "Use Button for the primary action in a view.";
        let target = "Use Button for the main action in a view.";
        let diff = compute_inline_diff(current, target);
        assert!(diff.has_changes);
        assert_eq!(diff.lines.len(), 1);
        assert_eq!(
            diff.lines[0].segments,
            vec![
                DiffSegment::Unchanged("Use Button for the ".into()),
                DiffSegment::Removed("primary".into()),
                DiffSegment::Added("main".into()),
                DiffSegment::Unchanged(" action in a view.".into()),
            ]
        );
    }

    #[test]
    fn records_and_restores_pdf_blob_versions() {
        let store = HistoryStore::open_in_memory();
        let path = "/tmp/slides.pdf";
        let v1_bytes = b"%PDF-1.5 version one payload";
        let v2_bytes = b"%PDF-1.5 version two payload with extra page";

        let s1 = store
            .record_pdf_save_at(path, v1_bytes, Some("Original"), 0, 0, 0, 1000)
            .expect("record v1");
        // Duplicate save without label is skipped.
        assert!(store.record_pdf_save_at(path, v1_bytes, None, 0, 0, 0, 1005).is_none());

        let s2 = store
            .record_pdf_save_at(path, v2_bytes, None, 1, 0, 2, 1010)
            .expect("record v2");
        assert_eq!(s2.payload_kind, "pdf_blob");
        assert_eq!(s2.lines_added, 1);
        assert_eq!(s2.pages_moved, 2);
        assert_eq!(store.list_versions(path).len(), 2);
        assert_eq!(store.load_pdf_version(s1.id).as_deref(), Some(v1_bytes.as_slice()));
        assert_eq!(store.load_pdf_version(s2.id).as_deref(), Some(v2_bytes.as_slice()));
    }
}
