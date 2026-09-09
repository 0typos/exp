//! SQLite cache of extracted pages with full provenance, plus an FTS5
//! index over paragraph text for `exsh search`.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use crate::page::{ArgPolicy, OptSpec, Page, Paragraph, Zone, ZoneKind};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("cannot create cache directory {0}")]
    CacheDir(PathBuf, #[source] std::io::Error),
}

/// Identity of a page file as it was on disk when indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageMeta {
    pub name: String,
    pub section: String,
    pub path: PathBuf,
    pub mtime: i64,
    pub hash: String,
}

/// Bump whenever extraction or tag parsing changes what gets stored.
pub const SCHEMA_VERSION: i32 = 4;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS pages (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    section TEXT NOT NULL,
    path TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    hash TEXT NOT NULL,
    UNIQUE(name, section, path)
);
CREATE TABLE IF NOT EXISTS zones (
    id INTEGER PRIMARY KEY,
    page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    ord INTEGER NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS paragraphs (
    id INTEGER PRIMARY KEY,
    zone_id INTEGER NOT NULL REFERENCES zones(id) ON DELETE CASCADE,
    ord INTEGER NOT NULL,
    tag TEXT,
    text TEXT NOT NULL,
    kind TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS options (
    id INTEGER PRIMARY KEY,
    paragraph_id INTEGER NOT NULL REFERENCES paragraphs(id) ON DELETE CASCADE,
    shorts TEXT NOT NULL,
    longs TEXT NOT NULL,
    arg_policy TEXT NOT NULL,
    arg_name TEXT
);
CREATE INDEX IF NOT EXISTS zones_page ON zones(page_id, ord);
CREATE INDEX IF NOT EXISTS paragraphs_zone ON paragraphs(zone_id, ord);
CREATE INDEX IF NOT EXISTS options_paragraph ON options(paragraph_id);
CREATE VIRTUAL TABLE IF NOT EXISTS paragraphs_fts USING fts5(
    text,
    tag,
    page_name UNINDEXED,
    page_section UNINDEXED,
    zone_kind UNINDEXED,
    zone_title UNINDEXED,
    paragraph_id UNINDEXED,
    tokenize = 'unicode61 tokenchars ''-_'''
);
"#;

pub struct Store {
    conn: Connection,
}

/// Pages whose extraction looks incomplete.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Health {
    pub pages: usize,
    /// No NAME zone at all.
    pub no_name: Vec<String>,
    /// Fewer than two paragraphs in the whole page.
    pub tiny: Vec<String>,
    /// A section 1/8 page whose SYNOPSIS mentions dash options but has no
    /// option paragraph. Library sections are excluded: C prototypes and
    /// `->` are full of dashes.
    pub dashes_without_options: Vec<String>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| StoreError::CacheDir(dir.to_path_buf(), e))?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != SCHEMA_VERSION {
            // Pages extracted by an older extractor are stale even though
            // the files did not change.
            conn.execute_batch(
                "DROP TABLE IF EXISTS paragraphs_fts; DROP TABLE IF EXISTS options; \
                 DROP TABLE IF EXISTS paragraphs; DROP TABLE IF EXISTS zones; \
                 DROP TABLE IF EXISTS pages;",
            )?;
            conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        }
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// Default location: `$XDG_CACHE_HOME/exsh/cache.sqlite`.
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("exsh").join("cache.sqlite")
    }

    /// Cached page if the stored mtime and hash still match.
    pub fn cached(&self, meta: &PageMeta) -> Result<Option<Page>, StoreError> {
        let row: Option<(i64, i64, String)> = self
            .conn
            .query_row(
                "SELECT id, mtime, hash FROM pages WHERE name = ?1 AND section = ?2 AND path = ?3",
                params![meta.name, meta.section, meta.path.to_string_lossy()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((id, mtime, hash)) = row else {
            return Ok(None);
        };
        if mtime != meta.mtime || hash != meta.hash {
            return Ok(None);
        }
        self.load(id).map(Some)
    }

    /// Replace any stored version of this page.
    pub fn insert(&mut self, meta: &PageMeta, page: &Page) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let path = meta.path.to_string_lossy();
        if let Some(old) = tx
            .query_row(
                "SELECT id FROM pages WHERE name = ?1 AND section = ?2 AND path = ?3",
                params![meta.name, meta.section, path],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            let ids: Vec<i64> = {
                let mut stmt = tx.prepare(
                    "SELECT p.id FROM paragraphs p JOIN zones z ON p.zone_id = z.id WHERE z.page_id = ?1",
                )?;
                let rows = stmt.query_map([old], |r| r.get(0))?;
                rows.collect::<Result<_, _>>()?
            };
            for pid in ids {
                tx.execute("DELETE FROM paragraphs_fts WHERE paragraph_id = ?1", [pid])?;
            }
            tx.execute("DELETE FROM pages WHERE id = ?1", [old])?;
        }
        tx.execute(
            "INSERT INTO pages (name, section, path, mtime, hash) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![meta.name, meta.section, path, meta.mtime, meta.hash],
        )?;
        let page_id = tx.last_insert_rowid();
        for (zi, zone) in page.zones.iter().enumerate() {
            tx.execute(
                "INSERT INTO zones (page_id, ord, kind, title) VALUES (?1, ?2, ?3, ?4)",
                params![page_id, zi as i64, zone.kind.as_str(), zone.title],
            )?;
            let zone_id = tx.last_insert_rowid();
            for (pi, para) in zone.paragraphs.iter().enumerate() {
                tx.execute(
                    "INSERT INTO paragraphs (zone_id, ord, tag, text, kind) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![zone_id, pi as i64, para.tag, para.text, para.kind()],
                )?;
                let para_id = tx.last_insert_rowid();
                if let Some(opt) = &para.option {
                    tx.execute(
                        "INSERT INTO options (paragraph_id, shorts, longs, arg_policy, arg_name) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            para_id,
                            opt.shorts.join(" "),
                            opt.longs.join(" "),
                            opt.arg_policy.as_str(),
                            opt.arg_name
                        ],
                    )?;
                }
                tx.execute(
                    "INSERT INTO paragraphs_fts (text, tag, page_name, page_section, zone_kind, zone_title, paragraph_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        para.text,
                        para.tag.clone().unwrap_or_default(),
                        meta.name,
                        meta.section,
                        zone.kind.as_str(),
                        zone.title,
                        para_id
                    ],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn load(&self, page_id: i64) -> Result<Page, StoreError> {
        let (name, section): (String, String) = self.conn.query_row(
            "SELECT name, section FROM pages WHERE id = ?1",
            [page_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut zones = Vec::new();
        let mut zstmt = self
            .conn
            .prepare("SELECT id, kind, title FROM zones WHERE page_id = ?1 ORDER BY ord")?;
        let mut pstmt = self.conn.prepare(
            "SELECT p.id, p.tag, p.text, o.shorts, o.longs, o.arg_policy, o.arg_name \
             FROM paragraphs p LEFT JOIN options o ON o.paragraph_id = p.id \
             WHERE p.zone_id = ?1 ORDER BY p.ord",
        )?;
        let zone_rows: Vec<(i64, String, String)> = zstmt
            .query_map([page_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        for (zone_id, kind, title) in zone_rows {
            let paragraphs = pstmt
                .query_map([zone_id], |r| {
                    let shorts: Option<String> = r.get(3)?;
                    let option = match shorts {
                        Some(shorts) => Some(OptSpec {
                            shorts: split_words(&shorts),
                            longs: split_words(&r.get::<_, String>(4)?),
                            arg_policy: ArgPolicy::parse(&r.get::<_, String>(5)?)
                                .unwrap_or(ArgPolicy::None),
                            arg_name: r.get(6)?,
                        }),
                        None => None,
                    };
                    Ok(Paragraph {
                        tag: r.get(1)?,
                        text: r.get(2)?,
                        option,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            zones.push(Zone {
                kind: ZoneKind::parse(&kind).unwrap_or(ZoneKind::Other),
                title,
                paragraphs,
            });
        }
        Ok(Page {
            name,
            section,
            zones,
        })
    }

    /// Names and sections of every indexed page.
    pub fn indexed_pages(&self) -> Result<Vec<(String, String)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, section FROM pages ORDER BY name, section")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Extraction health across the cache: pages that look broken.
    pub fn health(&self) -> Result<Health, StoreError> {
        let pages = self
            .conn
            .query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, i64>(0))?
            .try_into()
            .unwrap_or(0);
        let names = |sql: &str| -> Result<Vec<String>, StoreError> {
            let mut stmt = self.conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(format!(
                    "{}({})",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let no_name = names(
            "SELECT p.name, p.section FROM pages p WHERE NOT EXISTS \
             (SELECT 1 FROM zones z WHERE z.page_id = p.id AND z.kind = 'name') \
             ORDER BY p.name",
        )?;
        let tiny = names(
            "SELECT p.name, p.section FROM pages p WHERE \
             (SELECT count(*) FROM zones z JOIN paragraphs g ON g.zone_id = z.id \
              WHERE z.page_id = p.id) < 2 ORDER BY p.name",
        )?;
        let dashes_without_options = names(
            "SELECT p.name, p.section FROM pages p WHERE (p.section LIKE '1%' OR p.section LIKE '8%') AND EXISTS \
             (SELECT 1 FROM zones z JOIN paragraphs g ON g.zone_id = z.id \
              WHERE z.page_id = p.id AND z.kind = 'synopsis' AND g.text LIKE '% -%') \
             AND NOT EXISTS \
             (SELECT 1 FROM zones z JOIN paragraphs g ON g.zone_id = z.id \
              WHERE z.page_id = p.id AND g.kind = 'optdesc') ORDER BY p.name",
        )?;
        Ok(Health {
            pages,
            no_name,
            tiny,
            dashes_without_options,
        })
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

fn split_words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

/// Compute the cache identity of a page file.
pub fn page_meta(name: &str, section: &str, path: &Path, source: &str) -> PageMeta {
    use sha2::{Digest, Sha256};
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let hash = format!("{:x}", Sha256::digest(source.as_bytes()));
    PageMeta {
        name: name.to_string(),
        section: section.to_string(),
        path: path.to_path_buf(),
        mtime,
        hash,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_page() -> Page {
        Page {
            name: "demo".into(),
            section: "1".into(),
            zones: vec![
                Zone {
                    kind: ZoneKind::Name,
                    title: "NAME".into(),
                    paragraphs: vec![Paragraph {
                        tag: None,
                        text: "demo - a demo".into(),
                        option: None,
                    }],
                },
                Zone {
                    kind: ZoneKind::Options,
                    title: "OPTIONS".into(),
                    paragraphs: vec![Paragraph {
                        tag: Some("-v, --verbose".into()),
                        text: "be chatty".into(),
                        option: Some(OptSpec {
                            shorts: vec!["-v".into()],
                            longs: vec!["--verbose".into()],
                            arg_policy: ArgPolicy::None,
                            arg_name: None,
                        }),
                    }],
                },
            ],
        }
    }

    fn meta(mtime: i64, hash: &str) -> PageMeta {
        PageMeta {
            name: "demo".into(),
            section: "1".into(),
            path: PathBuf::from("/x/man1/demo.1"),
            mtime,
            hash: hash.into(),
        }
    }

    #[test]
    fn page_roundtrips_through_the_cache() {
        let mut store = Store::open_in_memory().expect("open");
        let page = sample_page();
        store.insert(&meta(1, "h1"), &page).expect("insert");
        let back = store.cached(&meta(1, "h1")).expect("query");
        assert_eq!(
            back.as_ref(),
            Some(&page),
            "loaded page equals the inserted page"
        );
    }

    #[test]
    fn stale_mtime_or_hash_misses_the_cache() {
        let mut store = Store::open_in_memory().expect("open");
        store
            .insert(&meta(1, "h1"), &sample_page())
            .expect("insert");
        assert!(
            store.cached(&meta(2, "h1")).expect("query").is_none(),
            "mtime change invalidates"
        );
        assert!(
            store.cached(&meta(1, "h2")).expect("query").is_none(),
            "hash change invalidates"
        );
    }

    #[test]
    fn extractor_version_change_drops_stored_pages() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cache.sqlite");
        {
            let mut store = Store::open(&path).expect("open");
            store
                .insert(&meta(1, "h1"), &sample_page())
                .expect("insert");
            store
                .conn
                .execute_batch("PRAGMA user_version = 1;")
                .expect("simulate an older extractor");
        }
        let store = Store::open(&path).expect("reopen");
        assert!(
            store.cached(&meta(1, "h1")).expect("query").is_none(),
            "a version mismatch invalidates every page"
        );
        let v: i32 = store
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .expect("version");
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn reinsert_replaces_rows_and_fts_entries() {
        let mut store = Store::open_in_memory().expect("open");
        store
            .insert(&meta(1, "h1"), &sample_page())
            .expect("insert");
        let mut changed = sample_page();
        changed.zones[1].paragraphs[0].text = "be very chatty".into();
        store.insert(&meta(2, "h2"), &changed).expect("reinsert");
        let count: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM paragraphs_fts WHERE page_name = 'demo'",
                [],
                |r| r.get(0),
            )
            .expect("count");
        assert_eq!(count, 2, "one fts row per paragraph after replacement");
        let hits: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM paragraphs_fts WHERE paragraphs_fts MATCH 'chatty'",
                [],
                |r| r.get(0),
            )
            .expect("match");
        assert_eq!(hits, 1);
    }
}
