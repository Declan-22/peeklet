//! Local persistence: a small SQLite store for shell state. Two tables:
//! `tabs` (the open documents) and `settings` (theme + dock layout).
//! Lives under the platform data dir.
//!
//! The old manuscript-era store is gone: it kept every tab, panel and
//! measure in one opaque key/value blob. Each table here owns one thing,
//! so new file-preview state (recent files, per-file-type docks) has an
//! obvious home.

use std::path::PathBuf;

/// One persisted tab: a title, optional file path, and pinned flag.
#[derive(Clone)]
pub struct TabRecord {
    pub title: String,
    pub path: Option<String>,
    pub pinned: bool,
}

pub struct Store {
    conn: rusqlite::Connection,
}

impl Store {
    pub fn open_default() -> Self {
        let dir = dirs::data_dir()
            .map(|d| d.join("peeklet"))
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&dir);
        let conn =
            rusqlite::Connection::open(dir.join("peeklet.db")).expect("open peeklet db");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tabs (
                 position INTEGER PRIMARY KEY,
                 title    TEXT NOT NULL,
                 path     TEXT,
                 pinned   INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS settings (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )
        .expect("init peeklet db");
        // Idempotent migration for existing databases created before `pinned`.
        let _ = conn.execute(
            "ALTER TABLE tabs ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            [],
        );
        Self { conn }
    }

    /// Open tabs, in display order.
    pub fn tabs(&self) -> Vec<TabRecord> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT title, path, pinned FROM tabs ORDER BY position")
        else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            let pinned_int: i64 = row.get(2).unwrap_or(0);
            Ok(TabRecord {
                title: row.get(0)?,
                path: row.get(1)?,
                pinned: pinned_int != 0,
            })
        });
        match rows {
            Ok(rows) => rows.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Replace the stored tab list with `tabs` (display order).
    pub fn set_tabs(&self, tabs: &[TabRecord]) {
        let _ = self.conn.execute("DELETE FROM tabs", []);
        let Ok(mut stmt) = self.conn.prepare(
            "INSERT INTO tabs (position, title, path, pinned) VALUES (?1, ?2, ?3, ?4)",
        ) else {
            return;
        };
        for (position, tab) in tabs.iter().enumerate() {
            let _ = stmt.execute(rusqlite::params![
                position as i64,
                tab.title,
                tab.path,
                if tab.pinned { 1i64 } else { 0i64 },
            ]);
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .ok()
    }

    pub fn set(&self, key: &str, value: &str) {
        let _ = self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        );
    }
}
