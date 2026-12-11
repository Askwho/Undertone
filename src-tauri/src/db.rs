//! SQLite storage: podcasts, episodes, the Up Next queue.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

pub struct Db(Mutex<Connection>);

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Podcast {
    pub id: i64,
    pub feed_url: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub image_url: Option<String>,
    pub link: Option<String>,
    pub last_checked: Option<i64>,
    pub last_error: Option<String>,
    pub speed: Option<f64>,
    pub episode_count: i64,
    pub unplayed_count: i64,
    pub latest_pub: Option<i64>,
    /// Unplayed episodes from the last 30 days (the back catalogue doesn't count).
    pub recent_unplayed: i64,
    /// Silence trimming for this podcast: None follows the default, else off/mild/medium/max.
    pub trim: Option<String>,
    /// Seconds to skip at the start and end of every episode.
    pub skip_intro: f64,
    pub skip_outro: f64,
    /// New episodes go into Up next: 0 no, 1 at the end, 2 at the top.
    pub auto_queue: i64,
    /// This podcast's episodes are kept out of the Inbox.
    pub skip_inbox: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Episode {
    pub id: i64,
    pub podcast_id: i64,
    pub podcast_title: String,
    pub guid: String,
    pub title: String,
    pub pub_date: i64,
    pub duration: Option<f64>,
    pub url: String,
    pub mime: Option<String>,
    pub size: Option<i64>,
    pub image_url: Option<String>,
    pub position: f64,
    pub played: bool,
    pub last_played_at: Option<i64>,
    pub downloaded: bool,
    pub queue_pos: Option<f64>,
    pub link: Option<String>,
    /// Dismissed from the Inbox (it stays everywhere else).
    pub dismissed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Feed-level metadata parsed from RSS.
#[derive(Default)]
pub struct FeedMeta {
    pub title: String,
    pub author: String,
    pub description: String,
    pub image_url: Option<String>,
    pub link: Option<String>,
}

#[derive(Default)]
pub struct NewEpisode {
    pub guid: String,
    pub title: String,
    pub description: String,
    pub pub_date: i64,
    pub duration: Option<f64>,
    pub url: String,
    pub mime: Option<String>,
    pub size: Option<i64>,
    pub image_url: Option<String>,
    pub link: Option<String>,
    pub chapters_url: Option<String>,
}

/// What the analyser learned about a downloaded episode.
#[derive(Clone, Debug, Default)]
pub struct AnalysisRow {
    pub ok: bool,
    pub duration: Option<f64>,
    pub loudness: Option<f64>,
    pub vbr: bool,
    pub remux: bool,
    /// Flat pairs of seconds: start, end, start, end.
    pub silences: Vec<f32>,
    pub chapters_json: String,
}

/// How long the episodes in a list may be, in seconds. Either end may be open; with
/// either set, episodes whose length isn't known are left out.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
pub struct Length {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Length {
    /// The condition to add to a WHERE clause ("" for any length). Numbers only, so safe to format in.
    fn sql(&self) -> String {
        let ok = |v: Option<f64>| v.filter(|x| x.is_finite() && *x > 0.0);
        let mut s = String::new();
        if let Some(m) = ok(self.min) {
            s += &format!(" AND e.duration >= {m}");
        }
        if let Some(m) = ok(self.max) {
            s += &format!(" AND e.duration < {m}");
        }
        s
    }
}

/// What Shuffle picks from, and how many.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShuffleOpts {
    /// Only these podcasts (none: all of them).
    pub podcasts: Option<Vec<i64>>,
    /// Only what is in the Inbox, which reaches back this many days.
    pub inbox_days: Option<i64>,
    pub min_len: Option<f64>,
    pub max_len: Option<f64>,
    /// Published in the last so many days.
    pub newer_than_days: Option<i64>,
    /// Published more than so many days ago: the back catalogue.
    pub older_than_days: Option<i64>,
    pub include_played: bool,
    /// Give every podcast the same chance, rather than every episode.
    pub spread: bool,
    pub count: i64,
    /// Seconds of listening to fill, instead of a count: at the speed each podcast plays
    /// at, its own or `default_speed`.
    pub budget: Option<f64>,
    pub default_speed: Option<f64>,
    /// Episodes not to pick (already picked, or turned down).
    pub exclude: Vec<i64>,
}

const EP_COLS: &str = "e.id, e.podcast_id, p.title, e.guid, e.title, e.pub_date, e.duration, e.url, e.mime, \
    e.size, e.image_url, e.position, e.played, e.last_played_at, e.download_path IS NOT NULL, \
    (SELECT q.pos FROM queue q WHERE q.episode_id = e.id), e.link, e.dismissed";

/// What belongs in the Inbox, before the dismissed flag is looked at: unplayed, recent
/// (?1 < pub_date <= ?2), not already in Up next, from a podcast that takes part.
const INBOX: &str = "e.played = 0 AND e.pub_date > ?1 AND e.pub_date <= ?2 AND p.skip_inbox = 0 \
    AND NOT EXISTS (SELECT 1 FROM queue q WHERE q.episode_id = e.id)";

/// The title a podcast is shown under. Private feeds (Substack and others) are
/// titled "Show (private feed for you@example.com)"; the address has no place on
/// screen, least of all over a game that might be streamed or recorded.
pub fn display_title(raw: String) -> String {
    // ASCII lowercasing keeps every byte where it was, so the offset fits the original.
    let Some(at) = raw.to_ascii_lowercase().find("(private feed for ") else { return raw };
    let rest = &raw[at..];
    let end = rest.find(')').map(|i| at + i + 1).unwrap_or(raw.len());
    let joined = format!("{} {}", raw[..at].trim_end(), raw[end..].trim_start());
    let cleaned = joined.trim();
    if cleaned.is_empty() {
        raw
    } else {
        cleaned.to_string()
    }
}

/// An episode's state before it was marked played, so that can be undone.
#[derive(Serialize, serde::Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Unplayed {
    pub id: i64,
    pub position: f64,
    pub last_played_at: Option<i64>,
}

fn ep_row(r: &Row) -> rusqlite::Result<Episode> {
    Ok(Episode {
        id: r.get(0)?,
        podcast_id: r.get(1)?,
        podcast_title: display_title(r.get(2)?),
        guid: r.get(3)?,
        title: r.get(4)?,
        pub_date: r.get(5)?,
        duration: r.get(6)?,
        url: r.get(7)?,
        mime: r.get(8)?,
        size: r.get(9)?,
        image_url: r.get(10)?,
        position: r.get(11)?,
        played: r.get::<_, i64>(12)? != 0,
        last_played_at: r.get(13)?,
        downloaded: r.get(14)?,
        queue_pos: r.get(15)?,
        link: r.get(16)?,
        dismissed: r.get::<_, i64>(17)? != 0,
        description: None,
    })
}

const POD_COLS: &str = "p.id, p.feed_url, p.title, p.author, p.description, p.image_url, p.link, \
    p.last_checked, p.last_error, p.speed, \
    (SELECT COUNT(*) FROM episodes e WHERE e.podcast_id = p.id), \
    (SELECT COUNT(*) FROM episodes e WHERE e.podcast_id = p.id AND e.played = 0), \
    (SELECT MAX(pub_date) FROM episodes e WHERE e.podcast_id = p.id), \
    (SELECT COUNT(*) FROM episodes e WHERE e.podcast_id = p.id AND e.played = 0 \
       AND e.pub_date > CAST(strftime('%s','now') AS INTEGER) - 2592000), \
    p.trim, p.skip_intro, p.skip_outro, p.auto_queue, p.skip_inbox";

fn pod_row(r: &Row) -> rusqlite::Result<Podcast> {
    Ok(Podcast {
        id: r.get(0)?,
        feed_url: r.get(1)?,
        title: display_title(r.get(2)?),
        author: r.get(3)?,
        description: r.get(4)?,
        image_url: r.get(5)?,
        link: r.get(6)?,
        last_checked: r.get(7)?,
        // (One noted by an older version may hold the feed's whole address.)
        last_error: r.get::<_, Option<String>>(8)?.map(|e| crate::logger::sites_only(&e)),
        speed: r.get(9)?,
        episode_count: r.get(10)?,
        unplayed_count: r.get(11)?,
        latest_pub: r.get(12)?,
        recent_unplayed: r.get(13)?,
        trim: r.get(14)?,
        skip_intro: r.get(15)?,
        skip_outro: r.get(16)?,
        auto_queue: r.get(17)?,
        skip_inbox: r.get::<_, i64>(18)? != 0,
    })
}

/// Schema changes since the first release, applied once each (tracked in user_version).
fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE podcasts ADD COLUMN trim TEXT;
             ALTER TABLE podcasts ADD COLUMN skip_intro REAL NOT NULL DEFAULT 0;
             ALTER TABLE podcasts ADD COLUMN skip_outro REAL NOT NULL DEFAULT 0;
             ALTER TABLE podcasts ADD COLUMN auto_queue INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE episodes ADD COLUMN loudness REAL;
             ALTER TABLE episodes ADD COLUMN chapters_url TEXT;
             CREATE TABLE analysis(
               episode_id INTEGER PRIMARY KEY REFERENCES episodes(id) ON DELETE CASCADE,
               version INTEGER NOT NULL, ok INTEGER NOT NULL,
               duration REAL, loudness REAL,
               vbr INTEGER NOT NULL DEFAULT 0, remux INTEGER NOT NULL DEFAULT 0,
               silences BLOB, chapters TEXT);
             CREATE TABLE stats(key TEXT PRIMARY KEY, value REAL NOT NULL);
             PRAGMA user_version = 1;
             COMMIT;",
        )?;
    }
    if version < 2 {
        // The Inbox: episodes can be dismissed from it, and podcasts kept out of it.
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE episodes ADD COLUMN dismissed INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE podcasts ADD COLUMN skip_inbox INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version = 2;
             COMMIT;",
        )?;
    }
    if version < 3 {
        // Audiobooks: books found in the library folders, played from where they are.
        // `state` holds what the app itself must remember between runs (what was playing).
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE books(
               id INTEGER PRIMARY KEY,
               key TEXT NOT NULL UNIQUE,
               source TEXT NOT NULL DEFAULT 'files',
               title TEXT NOT NULL, author TEXT NOT NULL DEFAULT '', narrator TEXT NOT NULL DEFAULT '',
               series TEXT, series_index REAL, edition TEXT,
               folder TEXT NOT NULL, cover TEXT,
               duration REAL NOT NULL DEFAULT 0,
               added_at INTEGER NOT NULL, mtime INTEGER NOT NULL DEFAULT 0,
               position REAL NOT NULL DEFAULT 0, pos_file INTEGER, pos_offset REAL NOT NULL DEFAULT 0,
               finished INTEGER NOT NULL DEFAULT 0, last_played_at INTEGER,
               speed REAL, trim TEXT, loudness REAL,
               visibility TEXT NOT NULL DEFAULT 'auto',
               auto_hidden INTEGER NOT NULL DEFAULT 0, hidden_reason TEXT,
               missing INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE book_files(
               id INTEGER PRIMARY KEY,
               book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
               idx INTEGER NOT NULL, path TEXT NOT NULL,
               size INTEGER NOT NULL, mtime INTEGER NOT NULL,
               duration REAL NOT NULL, title TEXT NOT NULL DEFAULT '', loudness REAL);
             CREATE INDEX book_files_book ON book_files(book_id, idx);
             CREATE TABLE book_chapters(
               book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
               idx INTEGER NOT NULL, file_idx INTEGER NOT NULL,
               start REAL NOT NULL, title TEXT NOT NULL,
               PRIMARY KEY(book_id, idx)) WITHOUT ROWID;
             CREATE TABLE bookmarks(
               id INTEGER PRIMARY KEY,
               book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
               position REAL NOT NULL, note TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL);
             CREATE TABLE book_analysis(
               file_id INTEGER PRIMARY KEY REFERENCES book_files(id) ON DELETE CASCADE,
               version INTEGER NOT NULL, ok INTEGER NOT NULL,
               duration REAL, loudness REAL,
               vbr INTEGER NOT NULL DEFAULT 0, remux INTEGER NOT NULL DEFAULT 0,
               silences BLOB, chapters TEXT);
             CREATE TABLE scan_cache(
               path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime INTEGER NOT NULL, probe TEXT NOT NULL);
             CREATE TABLE state(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version = 3;
             COMMIT;",
        )?;
    }
    if version < 4 {
        // What the catalogue knows about a book (its thread of a series, its year), and
        // what it is a recording of, for finding its other editions.
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE books ADD COLUMN thread TEXT;
             ALTER TABLE books ADD COLUMN year INTEGER;
             ALTER TABLE books ADD COLUMN work TEXT NOT NULL DEFAULT '';
             PRAGMA user_version = 4;
             COMMIT;",
        )?;
    }
    if version < 5 {
        // PCs in step with each other (sync.rs, syncdb.rs). `sync` holds the latest
        // record of everything worth sharing, from this PC or another, in the order it
        // arrived here (`seq`); `sync_cursor` how far each other PC (or the hub) has got.
        // Books whose files are on another PC are mirrored here: `holder` is that PC
        // (NULL for this PC's own), `holder_id` the book's id there, and each file's
        // `remote_id` its id there.
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE sync(
               key TEXT PRIMARY KEY, scope TEXT, value TEXT NOT NULL,
               hlc TEXT NOT NULL, seq INTEGER NOT NULL, via TEXT);
             CREATE INDEX sync_seq ON sync(seq);
             CREATE INDEX sync_scope ON sync(scope);
             CREATE TABLE sync_cursor(peer TEXT PRIMARY KEY, recv INTEGER NOT NULL DEFAULT 0, sent INTEGER NOT NULL DEFAULT 0);
             ALTER TABLE books ADD COLUMN holder TEXT;
             ALTER TABLE books ADD COLUMN holder_id INTEGER;
             CREATE INDEX books_holder ON books(holder, holder_id);
             ALTER TABLE book_files ADD COLUMN remote_id INTEGER;
             ALTER TABLE bookmarks ADD COLUMN uid TEXT;
             PRAGMA user_version = 5;
             COMMIT;",
        )?;
    }
    if version < 6 {
        // Lengths written "M:SS" were stored as M seconds (feed-rs reads only "H:MM:SS").
        // Episodes still in their feeds are put right by reading every feed once more in
        // full (no etag); for older ones, a file far too big for its length was given in
        // minutes, so that is undone, to the middle of the minute. 64 kB a second is past
        // any podcast's audio bitrate, and video is left alone.
        conn.execute_batch(
            "BEGIN;
             UPDATE episodes SET duration = duration * 60 + 30
               WHERE duration > 0 AND duration < 100 AND duration = CAST(duration AS INTEGER)
                 AND size > 0 AND size / duration > 64000 AND COALESCE(mime, '') NOT LIKE 'video/%';
             UPDATE podcasts SET etag = NULL, last_modified = NULL;
             PRAGMA user_version = 6;
             COMMIT;",
        )?;
    }
    if version < 7 {
        // Pocket Casts (pocketcasts.rs): each podcast there and the one here it matches,
        // each episode there and the one here, the state it was last seen in there, and
        // the state both sides last agreed on.
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE pc_podcasts(uuid TEXT PRIMARY KEY, podcast_id INTEGER, listed_at INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE pc_episodes(
               uuid TEXT PRIMARY KEY, podcast_uuid TEXT NOT NULL, episode_id INTEGER,
               pc_state INTEGER, pc_pos REAL NOT NULL DEFAULT 0,
               base_state INTEGER, base_pos REAL NOT NULL DEFAULT 0);
             CREATE INDEX pc_ep_episode ON pc_episodes(episode_id);
             CREATE INDEX pc_ep_podcast ON pc_episodes(podcast_uuid);
             PRAGMA user_version = 7;
             COMMIT;",
        )?;
    }
    Ok(())
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            // synchronous=FULL: each change reaches the disk before it counts as saved, so
            // the place you were at survives a power cut or a crash of the whole PC, not
            // just a tidy shutdown. (NORMAL can lose everything since the last checkpoint.)
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS podcasts(
               id INTEGER PRIMARY KEY,
               feed_url TEXT NOT NULL UNIQUE,
               title TEXT NOT NULL DEFAULT '',
               author TEXT NOT NULL DEFAULT '',
               description TEXT NOT NULL DEFAULT '',
               image_url TEXT, link TEXT, etag TEXT, last_modified TEXT,
               last_checked INTEGER, last_error TEXT,
               added_at INTEGER NOT NULL, speed REAL);
             CREATE TABLE IF NOT EXISTS episodes(
               id INTEGER PRIMARY KEY,
               podcast_id INTEGER NOT NULL REFERENCES podcasts(id) ON DELETE CASCADE,
               guid TEXT NOT NULL, title TEXT NOT NULL,
               description TEXT NOT NULL DEFAULT '',
               pub_date INTEGER NOT NULL DEFAULT 0, duration REAL,
               url TEXT NOT NULL, mime TEXT, size INTEGER, image_url TEXT, link TEXT,
               position REAL NOT NULL DEFAULT 0, played INTEGER NOT NULL DEFAULT 0,
               last_played_at INTEGER, download_path TEXT,
               first_seen INTEGER NOT NULL,
               UNIQUE(podcast_id, guid));
             CREATE INDEX IF NOT EXISTS ep_pod_date ON episodes(podcast_id, pub_date DESC);
             CREATE INDEX IF NOT EXISTS ep_date ON episodes(pub_date DESC);
             CREATE INDEX IF NOT EXISTS ep_last_played ON episodes(last_played_at);
             CREATE INDEX IF NOT EXISTS ep_in_progress ON episodes(last_played_at) WHERE position > 5 AND played = 0;
             CREATE TABLE IF NOT EXISTS queue(
               episode_id INTEGER PRIMARY KEY REFERENCES episodes(id) ON DELETE CASCADE,
               pos REAL NOT NULL);",
        )?;
        migrate(&conn)?;
        Ok(Db(Mutex::new(conn)))
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Folds the write-ahead log into the database file. Done when quitting and when
    /// Windows is shutting down, so nothing waits in the log across a restart.
    pub fn flush(&self) {
        let _ = self.conn().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    // ---------- what the app remembers between runs ----------

    pub fn state(&self, key: &str) -> Option<String> {
        self.conn().query_row("SELECT value FROM state WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn set_state(&self, key: &str, value: Option<&str>) {
        let c = self.conn();
        let _ = match value {
            Some(v) => c.execute(
                "INSERT INTO state(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, v],
            ),
            None => c.execute("DELETE FROM state WHERE key = ?1", [key]),
        };
    }

    // ---------- podcasts ----------

    /// Adds a feed if it isn't there yet. Returns (id, was_new).
    pub fn add_podcast(&self, feed_url: &str, title: &str) -> Result<(i64, bool)> {
        let c = self.conn();
        if let Some(id) = c
            .query_row("SELECT id FROM podcasts WHERE feed_url = ?1", [feed_url], |r| r.get(0))
            .optional()?
        {
            return Ok((id, false));
        }
        c.execute(
            "INSERT INTO podcasts(feed_url, title, added_at) VALUES (?1, ?2, ?3)",
            params![feed_url, title, now()],
        )?;
        Ok((c.last_insert_rowid(), true))
    }

    pub fn remove_podcast(&self, id: i64) -> Result<Vec<String>> {
        let c = self.conn();
        let files: Vec<String> = c
            .prepare("SELECT download_path FROM episodes WHERE podcast_id = ?1 AND download_path IS NOT NULL")?
            .query_map([id], |r| r.get(0))?
            .filter_map(|r| r.ok())
            .collect();
        c.execute("DELETE FROM podcasts WHERE id = ?1", [id])?;
        Ok(files)
    }

    pub fn podcasts(&self) -> Result<Vec<Podcast>> {
        let c = self.conn();
        let sql = format!("SELECT {POD_COLS} FROM podcasts p ORDER BY p.title COLLATE NOCASE");
        let v = c.prepare(&sql)?.query_map([], pod_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn podcast(&self, id: i64) -> Result<Option<Podcast>> {
        let c = self.conn();
        let sql = format!("SELECT {POD_COLS} FROM podcasts p WHERE p.id = ?1");
        Ok(c.query_row(&sql, [id], pod_row).optional()?)
    }

    /// (id, feed_url, etag, last_modified)
    pub fn feed_targets(&self) -> Result<Vec<(i64, String, Option<String>, Option<String>)>> {
        let c = self.conn();
        let v = c
            .prepare("SELECT id, feed_url, etag, last_modified FROM podcasts ORDER BY COALESCE(last_checked, 0)")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn feed_target(&self, id: i64) -> Result<Option<(i64, String, Option<String>, Option<String>)>> {
        let c = self.conn();
        Ok(c.query_row(
            "SELECT id, feed_url, etag, last_modified FROM podcasts WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?)
    }

    pub fn podcast_image(&self, id: i64) -> Result<Option<String>> {
        let c = self.conn();
        Ok(c
            .query_row("SELECT image_url FROM podcasts WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn set_podcast_speed(&self, id: i64, speed: Option<f64>) -> Result<()> {
        self.conn().execute("UPDATE podcasts SET speed = ?2 WHERE id = ?1", params![id, speed])?;
        Ok(())
    }

    pub fn set_podcast_options(
        &self,
        id: i64,
        trim: Option<&str>,
        skip_intro: f64,
        skip_outro: f64,
        auto_queue: i64,
        skip_inbox: bool,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE podcasts SET trim = ?2, skip_intro = ?3, skip_outro = ?4, auto_queue = ?5, skip_inbox = ?6 WHERE id = ?1",
            params![id, trim, skip_intro.max(0.0), skip_outro.max(0.0), auto_queue.clamp(0, 2), skip_inbox],
        )?;
        Ok(())
    }

    pub fn auto_queue_mode(&self, id: i64) -> Result<i64> {
        Ok(self
            .conn()
            .query_row("SELECT auto_queue FROM podcasts WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }

    pub fn mark_checked(&self, id: i64, error: Option<&str>) -> Result<()> {
        self.conn().execute(
            "UPDATE podcasts SET last_checked = ?2, last_error = ?3 WHERE id = ?1",
            params![id, now(), error],
        )?;
        Ok(())
    }

    /// Stores a parsed feed. Returns the episodes that were new (none on a podcast's
    /// first fetch, which only fills in its back catalogue), oldest first.
    pub fn store_feed(
        &self,
        podcast_id: i64,
        meta: &FeedMeta,
        etag: Option<&str>,
        last_modified: Option<&str>,
        items: &[NewEpisode],
    ) -> Result<Vec<i64>> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE podcasts SET title = CASE WHEN ?2 = '' THEN title ELSE ?2 END, author = ?3,
               description = ?4, image_url = COALESCE(?5, image_url), link = ?6, etag = ?7,
               last_modified = ?8, last_checked = ?9, last_error = NULL WHERE id = ?1",
            params![
                podcast_id,
                meta.title,
                meta.author,
                meta.description,
                meta.image_url,
                meta.link,
                etag,
                last_modified,
                now()
            ],
        )?;
        let before: i64 =
            tx.query_row("SELECT COUNT(*) FROM episodes WHERE podcast_id = ?1", [podcast_id], |r| r.get(0))?;
        let last_id: i64 = tx.query_row("SELECT COALESCE(MAX(id), 0) FROM episodes", [], |r| r.get(0))?;
        let t = now();
        {
            let mut st = tx.prepare(
                "INSERT INTO episodes(podcast_id, guid, title, description, pub_date, duration, url, mime,
                   size, image_url, link, first_seen, chapters_url)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(podcast_id, guid) DO UPDATE SET
                   title = excluded.title, description = excluded.description,
                   pub_date = excluded.pub_date,
                   duration = COALESCE(excluded.duration, duration),
                   url = excluded.url, mime = excluded.mime, size = excluded.size,
                   image_url = excluded.image_url, link = excluded.link,
                   chapters_url = excluded.chapters_url",
            )?;
            for it in items {
                st.execute(params![
                    podcast_id,
                    it.guid,
                    it.title,
                    it.description,
                    it.pub_date,
                    it.duration,
                    it.url,
                    it.mime,
                    it.size,
                    it.image_url,
                    it.link,
                    t,
                    it.chapters_url
                ])?;
            }
        }
        // Rows inserted by this call have ids above anything that existed before it.
        let inserted: Vec<i64> = {
            let mut st = tx.prepare("SELECT id FROM episodes WHERE podcast_id = ?1 AND id > ?2 ORDER BY pub_date, id")?;
            let v = st.query_map(params![podcast_id, last_id], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
            v
        };
        // Another PC may already have listened to them, or put them in Up next.
        crate::syncdb::apply_new_episodes(&tx, podcast_id, &inserted)?;
        // A podcast's first fetch fills in its back catalogue; that isn't "new".
        let fresh = if before == 0 { Vec::new() } else { inserted };
        tx.commit()?;
        Ok(fresh)
    }

    // ---------- episodes ----------

    fn episodes_where(&self, clause: &str, p: impl rusqlite::Params) -> Result<Vec<Episode>> {
        let c = self.conn();
        let sql = format!("SELECT {EP_COLS} FROM episodes e JOIN podcasts p ON p.id = e.podcast_id {clause}");
        let v = c.prepare(&sql)?.query_map(p, ep_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn podcast_episodes(
        &self,
        podcast_id: i64,
        unplayed_only: bool,
        oldest_first: bool,
        offset: i64,
        limit: i64,
        len: Length,
    ) -> Result<Vec<Episode>> {
        let filter = if unplayed_only { "AND e.played = 0" } else { "" };
        let order = if oldest_first { "e.pub_date ASC, e.id ASC" } else { "e.pub_date DESC, e.id DESC" };
        let len = len.sql();
        self.episodes_where(
            &format!("WHERE e.podcast_id = ?1 {filter} {len} ORDER BY {order} LIMIT ?2 OFFSET ?3"),
            params![podcast_id, limit, offset],
        )
    }

    pub fn latest(&self, offset: i64, limit: i64, len: Length) -> Result<Vec<Episode>> {
        let len = len.sql();
        self.episodes_where(
            &format!("WHERE e.played = 0 AND e.pub_date <= ?3 {len} ORDER BY e.pub_date DESC LIMIT ?1 OFFSET ?2"),
            params![limit, offset, now() + 86_400],
        )
    }

    /// Episodes picked at random for Shuffle, in the order they should play.
    pub fn shuffle(&self, o: &ShuffleOpts) -> Result<Vec<Episode>> {
        let mut cond = vec![if o.include_played { "1 = 1".to_string() } else { "e.played = 0".to_string() }];
        cond.push(format!("e.pub_date <= {}", now() + 86_400));
        // What is already lined up, or playing, isn't picked again.
        cond.push("NOT EXISTS (SELECT 1 FROM queue q WHERE q.episode_id = e.id)".into());
        if let Some(ids) = o.podcasts.as_ref().filter(|v| !v.is_empty()) {
            let list: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
            cond.push(format!("e.podcast_id IN ({})", list.join(",")));
        }
        if let Some(days) = o.inbox_days {
            cond.push(format!("e.dismissed = 0 AND p.skip_inbox = 0 AND e.pub_date > {}", now() - days.max(1) * 86_400));
        }
        if let Some(d) = o.newer_than_days {
            cond.push(format!("e.pub_date > {}", now() - d.max(1) * 86_400));
        }
        if let Some(d) = o.older_than_days {
            cond.push(format!("e.pub_date <= {}", now() - d.max(1) * 86_400));
        }
        if !o.exclude.is_empty() {
            let list: Vec<String> = o.exclude.iter().map(|i| i.to_string()).collect();
            cond.push(format!("e.id NOT IN ({})", list.join(",")));
        }
        let speed = o.default_speed.filter(|s| s.is_finite() && *s > 0.1).unwrap_or(1.0);
        // The length that counts towards a budget is the time it takes to hear.
        let sql = format!(
            "SELECT e.id, e.podcast_id, e.duration / COALESCE(NULLIF(p.speed, 0), {speed}) \
             FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE {} {}",
            cond.join(" AND "),
            Length { min: o.min_len, max: o.max_len }.sql()
        );
        let pool: Vec<(i64, i64, Option<f64>)> = {
            let c = self.conn();
            let v = c.prepare(&sql)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<Vec<_>, _>>()?;
            v
        };
        let picks = crate::shuffle::pick(pool, o.count, o.budget, o.spread);
        if picks.is_empty() {
            return Ok(vec![]);
        }
        let list: Vec<String> = picks.iter().map(|i| i.to_string()).collect();
        let mut eps = self.episodes_where(&format!("WHERE e.id IN ({})", list.join(",")), [])?;
        eps.sort_by_key(|e| picks.iter().position(|p| *p == e.id).unwrap_or(usize::MAX));
        Ok(eps)
    }

    // ---------- the Inbox ----------

    /// The Inbox: recent unplayed episodes that haven't been dismissed or queued, newest
    /// first. With `dismissed`, the ones that were dismissed instead. `before` is the
    /// (pub_date, id) of the last episode already shown, for the next page; paging by
    /// position would skip episodes as the list shrinks under the listener's hands.
    pub fn inbox(&self, days: i64, dismissed: bool, before: Option<(i64, i64)>, limit: i64, len: Length) -> Result<Vec<Episode>> {
        let (date, id) = before.unwrap_or((i64::MAX, i64::MAX));
        let len = len.sql();
        self.episodes_where(
            &format!(
                "WHERE {INBOX} AND e.dismissed = ?3 AND (e.pub_date < ?4 OR (e.pub_date = ?4 AND e.id < ?5)) {len} \
                 ORDER BY e.pub_date DESC, e.id DESC LIMIT ?6"
            ),
            params![now() - days.max(1) * 86_400, now() + 86_400, dismissed, date, id, limit],
        )
    }

    pub fn inbox_count(&self, days: i64) -> Result<i64> {
        let sql = format!("SELECT COUNT(*) FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE {INBOX} AND e.dismissed = 0");
        Ok(self.conn().query_row(&sql, params![now() - days.max(1) * 86_400, now() + 86_400], |r| r.get(0))?)
    }

    /// Dismisses episodes from the Inbox, or puts them back.
    pub fn set_dismissed(&self, ids: &[i64], dismissed: bool) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        {
            let mut st = tx.prepare("UPDATE episodes SET dismissed = ?2 WHERE id = ?1")?;
            for id in ids {
                st.execute(params![id, dismissed])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Dismisses everything in the Inbox published in [from, to), optionally from one
    /// podcast only. Returns what it dismissed, so that can be undone.
    /// With a length given, only episodes of that length go: the ones on screen.
    pub fn dismiss_inbox(&self, days: i64, from: i64, to: i64, podcast_id: Option<i64>, len: Length) -> Result<Vec<i64>> {
        let ids: Vec<i64> = {
            let c = self.conn();
            let len = len.sql();
            let sql = format!(
                "SELECT e.id FROM episodes e JOIN podcasts p ON p.id = e.podcast_id \
                 WHERE {INBOX} AND e.dismissed = 0 AND e.pub_date >= ?3 AND e.pub_date < ?4 AND (?5 IS NULL OR e.podcast_id = ?5) {len}"
            );
            let v = c
                .prepare(&sql)?
                .query_map(params![now() - days.max(1) * 86_400, now() + 86_400, from, to, podcast_id], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        self.set_dismissed(&ids, true)?;
        Ok(ids)
    }

    pub fn in_progress(&self, limit: i64) -> Result<Vec<Episode>> {
        self.episodes_where(
            "WHERE e.position > 5 AND e.played = 0 ORDER BY e.last_played_at DESC LIMIT ?1",
            params![limit],
        )
    }

    pub fn history(&self, limit: i64) -> Result<Vec<Episode>> {
        self.episodes_where(
            "WHERE e.last_played_at IS NOT NULL ORDER BY e.last_played_at DESC LIMIT ?1",
            params![limit],
        )
    }

    pub fn episode(&self, id: i64) -> Result<Option<Episode>> {
        let mut v = self.episodes_where("WHERE e.id = ?1", [id])?;
        let Some(mut e) = v.pop() else { return Ok(None) };
        let c = self.conn();
        e.description = c
            .query_row("SELECT description FROM episodes WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        Ok(Some(e))
    }

    pub fn search(&self, q: &str, limit: i64) -> Result<(Vec<Podcast>, Vec<Episode>)> {
        let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let pods = {
            let c = self.conn();
            let sql = format!(
                "SELECT {POD_COLS} FROM podcasts p WHERE p.title LIKE ?1 ESCAPE '\\' OR p.author LIKE ?1 ESCAPE '\\'
                 ORDER BY p.title COLLATE NOCASE LIMIT 30"
            );
            let v = c.prepare(&sql)?.query_map([&like], pod_row)?.collect::<Result<Vec<_>, _>>()?;
            v
        };
        let eps = self.episodes_where(
            "WHERE e.title LIKE ?1 ESCAPE '\\' ORDER BY e.pub_date DESC LIMIT ?2",
            params![like, limit],
        )?;
        Ok((pods, eps))
    }

    pub fn save_progress(&self, id: i64, position: f64, duration: Option<f64>) -> Result<()> {
        self.conn().execute(
            "UPDATE episodes SET position = ?2, last_played_at = ?3,
               duration = CASE WHEN ?4 IS NOT NULL AND ?4 > 0 THEN ?4 ELSE duration END WHERE id = ?1",
            params![id, position, now(), duration],
        )?;
        Ok(())
    }

    pub fn set_played(&self, id: i64, played: bool) -> Result<()> {
        let c = self.conn();
        if played {
            c.execute(
                "UPDATE episodes SET played = 1, position = 0, last_played_at = COALESCE(last_played_at, ?2) WHERE id = ?1",
                params![id, now()],
            )?;
            c.execute("DELETE FROM queue WHERE episode_id = ?1", [id])?;
        } else {
            c.execute("UPDATE episodes SET played = 0 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// Marks every episode of a podcast as played. Returns the ones this changed, as
    /// they were, so the listener can take it back.
    pub fn mark_all_played(&self, podcast_id: i64) -> Result<Vec<Unplayed>> {
        let c = self.conn();
        let before: Vec<Unplayed> = c
            .prepare("SELECT id, position, last_played_at FROM episodes WHERE podcast_id = ?1 AND played = 0")?
            .query_map([podcast_id], |r| Ok(Unplayed { id: r.get(0)?, position: r.get(1)?, last_played_at: r.get(2)? }))?
            .collect::<Result<Vec<_>, _>>()?;
        c.execute("UPDATE episodes SET played = 1, position = 0 WHERE podcast_id = ?1", [podcast_id])?;
        c.execute(
            "DELETE FROM queue WHERE episode_id IN (SELECT id FROM episodes WHERE podcast_id = ?1)",
            [podcast_id],
        )?;
        Ok(before)
    }

    /// Undoes "mark as played": the episodes are unplayed again, where they were left.
    pub fn restore_unplayed(&self, items: &[Unplayed]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        {
            let mut st = tx.prepare("UPDATE episodes SET played = 0, position = ?2, last_played_at = ?3 WHERE id = ?1")?;
            for it in items {
                st.execute(params![it.id, it.position, it.last_played_at])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// What to play when Up next runs out: the next unplayed episode of the same
    /// podcast (the one published after this one), else the newest unplayed anywhere.
    pub fn next_auto(&self, after: i64) -> Result<Option<i64>> {
        let c = self.conn();
        let same: Option<i64> = c
            .query_row(
                "SELECT n.id FROM episodes n JOIN episodes cur ON cur.id = ?1
                 WHERE n.podcast_id = cur.podcast_id AND n.played = 0 AND n.dismissed = 0 AND n.id != cur.id
                   AND (n.pub_date > cur.pub_date OR (n.pub_date = cur.pub_date AND n.id > cur.id))
                 ORDER BY n.pub_date, n.id LIMIT 1",
                [after],
                |r| r.get(0),
            )
            .optional()?;
        if same.is_some() {
            return Ok(same);
        }
        Ok(c.query_row(
            "SELECT id FROM episodes WHERE played = 0 AND dismissed = 0 AND id != ?1 AND pub_date <= ?2 ORDER BY pub_date DESC LIMIT 1",
            params![after, now() + 86_400],
            |r| r.get(0),
        )
        .optional()?)
    }

    pub fn set_download(&self, id: i64, path: Option<&str>) -> Result<()> {
        self.conn().execute("UPDATE episodes SET download_path = ?2 WHERE id = ?1", params![id, path])?;
        Ok(())
    }

    pub fn download_path(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT download_path FROM episodes WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn enclosure(&self, id: i64) -> Result<Option<(String, Option<String>)>> {
        Ok(self
            .conn()
            .query_row("SELECT url, mime FROM episodes WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub fn chapters_url(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT chapters_url FROM episodes WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    // ---------- analysis ----------
    //
    // Audio is known to the player, the media server and the analyser by one number:
    // an episode's id, or for a file of an audiobook the negative of its id.

    pub fn save_analysis(&self, id: i64, version: i64, a: &AnalysisRow) -> Result<()> {
        let blob: Vec<u8> = a.silences.iter().flat_map(|v| v.to_le_bytes()).collect();
        let c = self.conn();
        if id < 0 {
            c.execute(
                "INSERT OR REPLACE INTO book_analysis(file_id, version, ok, duration, loudness, vbr, remux, silences, chapters)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![-id, version, a.ok, a.duration, a.loudness, a.vbr, a.remux, blob, a.chapters_json],
            )?;
            if let Some(l) = a.loudness {
                // A book plays at one level throughout: the average of its files heard so far.
                c.execute("UPDATE book_files SET loudness = ?2 WHERE id = ?1", params![-id, l])?;
                c.execute(
                    "UPDATE books SET loudness = (SELECT SUM(f.loudness * f.duration) / SUM(f.duration) FROM book_files f
                       WHERE f.book_id = books.id AND f.loudness IS NOT NULL AND f.duration > 0)
                     WHERE id = (SELECT book_id FROM book_files WHERE id = ?1)",
                    [-id],
                )?;
            }
            return Ok(());
        }
        c.execute(
            "INSERT OR REPLACE INTO analysis(episode_id, version, ok, duration, loudness, vbr, remux, silences, chapters)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![id, version, a.ok, a.duration, a.loudness, a.vbr, a.remux, blob, a.chapters_json],
        )?;
        if let Some(l) = a.loudness {
            c.execute("UPDATE episodes SET loudness = ?2 WHERE id = ?1", params![id, l])?;
        }
        Ok(())
    }

    pub fn load_analysis(&self, id: i64, version: i64) -> Result<Option<AnalysisRow>> {
        let sql = if id < 0 {
            "SELECT ok, duration, loudness, vbr, remux, silences, chapters FROM book_analysis
             WHERE file_id = ?1 AND version = ?2"
        } else {
            "SELECT ok, duration, loudness, vbr, remux, silences, chapters FROM analysis
             WHERE episode_id = ?1 AND version = ?2"
        };
        Ok(self
            .conn()
            .query_row(
                sql,
                params![id.abs(), version],
                |r| {
                    let blob: Option<Vec<u8>> = r.get(5)?;
                    let silences = blob
                        .unwrap_or_default()
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect();
                    Ok(AnalysisRow {
                        ok: r.get(0)?,
                        duration: r.get(1)?,
                        loudness: r.get(2)?,
                        vbr: r.get(3)?,
                        remux: r.get(4)?,
                        silences,
                        chapters_json: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    pub fn delete_analysis(&self, id: i64) -> Result<()> {
        if id < 0 {
            self.conn().execute("DELETE FROM book_analysis WHERE file_id = ?1", [-id])?;
        } else {
            self.conn().execute("DELETE FROM analysis WHERE episode_id = ?1", [id])?;
        }
        Ok(())
    }

    /// The loudness last measured for an episode (kept after its download is removed,
    /// so levelling can start right away when it is streamed again). For a file of a
    /// book, the level of the book as a whole.
    pub fn loudness(&self, id: i64) -> Result<Option<f64>> {
        let sql = if id < 0 {
            "SELECT COALESCE(b.loudness, f.loudness) FROM book_files f JOIN books b ON b.id = f.book_id WHERE f.id = ?1"
        } else {
            "SELECT loudness FROM episodes WHERE id = ?1"
        };
        Ok(self.conn().query_row(sql, [id.abs()], |r| r.get(0)).optional()?.flatten())
    }

    // ---------- listening stats ----------

    pub fn add_stats(&self, deltas: &[(String, f64)]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        for (k, v) in deltas {
            if v.is_finite() && *v != 0.0 {
                tx.execute(
                    "INSERT INTO stats(key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = value + excluded.value",
                    params![k, v],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn stats(&self) -> Result<std::collections::HashMap<String, f64>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT key, value FROM stats")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    /// Downloaded files, least valuable first: played, then oldest listened.
    /// (id, path, queued_or_in_progress)
    pub fn downloads_for_eviction(&self) -> Result<Vec<(i64, String, bool)>> {
        let c = self.conn();
        let v = c
            .prepare(
                "SELECT e.id, e.download_path,
                   (EXISTS(SELECT 1 FROM queue q WHERE q.episode_id = e.id) OR (e.position > 0 AND e.played = 0))
                 FROM episodes e WHERE e.download_path IS NOT NULL
                 ORDER BY e.played DESC, COALESCE(e.last_played_at, 0) ASC",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    // ---------- queue ----------

    pub fn queue(&self) -> Result<Vec<Episode>> {
        let c = self.conn();
        let sql = format!(
            "SELECT {EP_COLS} FROM queue q JOIN episodes e ON e.id = q.episode_id
             JOIN podcasts p ON p.id = e.podcast_id ORDER BY q.pos"
        );
        let v = c.prepare(&sql)?.query_map([], ep_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn queue_ids(&self) -> Result<Vec<i64>> {
        let c = self.conn();
        let v = c
            .prepare("SELECT episode_id FROM queue ORDER BY pos")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn set_queue(&self, ids: &[i64]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM queue", [])?;
        {
            let mut st = tx.prepare("INSERT OR IGNORE INTO queue(episode_id, pos) VALUES (?1, ?2)")?;
            for (i, id) in ids.iter().enumerate() {
                st.execute(params![id, i as f64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts one episode at the top or the end of Up next, moving it if it is already
    /// there. One step, so two changes made at the same moment (the player's, another
    /// PC's, a feed check's) can't undo each other.
    pub fn queue_put(&self, id: i64, top: bool) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM queue WHERE episode_id = ?1", [id])?;
        let edge = if top { "COALESCE(MIN(pos), 0) - 1" } else { "COALESCE(MAX(pos), 0) + 1" };
        tx.execute(
            &format!(
                "INSERT INTO queue(episode_id, pos) SELECT ?1, (SELECT {edge} FROM queue)
                 WHERE EXISTS (SELECT 1 FROM episodes WHERE id = ?1)"
            ),
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn queue_remove(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM queue WHERE episode_id = ?1", [id])?;
        Ok(())
    }

    /// Adds episodes to Up next (at the top or the end, in the order given), skipping
    /// any already there.
    pub fn queue_add_many(&self, ids: &[i64], top: bool) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        {
            let (mut low, mut high): (f64, f64) =
                tx.query_row("SELECT COALESCE(MIN(pos), 0), COALESCE(MAX(pos), 0) FROM queue", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut st = tx.prepare(
                "INSERT OR IGNORE INTO queue(episode_id, pos) SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM episodes WHERE id = ?1)",
            )?;
            if top {
                // The last of them goes in first, just above what is there; the first ends on top.
                for id in ids.iter().rev() {
                    if st.execute(params![id, low - 1.0])? > 0 {
                        low -= 1.0;
                    }
                }
            } else {
                for id in ids {
                    if st.execute(params![id, high + 1.0])? > 0 {
                        high += 1.0;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn podcast_count(&self) -> Result<i64> {
        Ok(self.conn().query_row("SELECT COUNT(*) FROM podcasts", [], |r| r.get(0))?)
    }

    pub fn all_feeds(&self) -> Result<Vec<(String, String)>> {
        let c = self.conn();
        let v = c
            .prepare("SELECT title, feed_url FROM podcasts ORDER BY title COLLATE NOCASE")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::{display_title, now, Db, Length, ShuffleOpts};

    #[test]
    fn inbox_holds_recent_undismissed_unqueued_episodes() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (pod, _) = db.add_podcast("https://example.com/a", "A").unwrap();
        let (quiet, _) = db.add_podcast("https://example.com/b", "B").unwrap();
        let day = 86_400;
        {
            let c = db.conn();
            let add = |id: i64, podcast: i64, age_days: i64, played: i64| {
                c.execute(
                    "INSERT INTO episodes(id, podcast_id, guid, title, pub_date, url, played, first_seen) VALUES (?1, ?2, ?1, 'e', ?3, 'u', ?4, ?3)",
                    rusqlite::params![id, podcast, now() - age_days * day, played],
                )
                .unwrap();
            };
            add(1, pod, 1, 0);
            add(2, pod, 2, 0);
            add(3, pod, 3, 1); // played
            add(4, pod, 30, 0); // too old for a week
            add(5, quiet, 1, 0);
            add(6, pod, 4, 0);
        }
        const L: Length = Length { min: None, max: None };
        let ids = |v: Vec<super::Episode>| v.into_iter().map(|e| e.id).collect::<Vec<_>>();
        // Newest first; episodes published at the same moment go by id.
        assert_eq!(ids(db.inbox(7, false, None, 50, L).unwrap()), vec![5, 1, 2, 6]);
        assert_eq!(db.inbox_count(7).unwrap(), 4);
        assert_eq!(ids(db.inbox(60, false, None, 50, L).unwrap()), vec![5, 1, 2, 6, 4]);

        // Paging continues after the last one shown, even as the list changes.
        let first = db.inbox(7, false, None, 2, L).unwrap();
        let last = first.last().unwrap();
        assert_eq!(ids(db.inbox(7, false, Some((last.pub_date, last.id)), 2, L).unwrap()), vec![2, 6]);

        // Dismissing sticks, and shows under "dismissed".
        db.set_dismissed(&[2], true).unwrap();
        assert_eq!(ids(db.inbox(7, false, None, 50, L).unwrap()), vec![5, 1, 6]);
        assert_eq!(ids(db.inbox(7, true, None, 50, L).unwrap()), vec![2]);
        assert!(db.episode(2).unwrap().unwrap().dismissed);

        // Queued episodes have been dealt with; they come back if unqueued.
        db.set_queue(&[1]).unwrap();
        assert_eq!(ids(db.inbox(7, false, None, 50, L).unwrap()), vec![5, 6]);
        db.set_queue(&[]).unwrap();

        // A podcast can be kept out altogether.
        db.set_podcast_options(quiet, None, 0.0, 0.0, 0, true).unwrap();
        assert_eq!(ids(db.inbox(7, false, None, 50, L).unwrap()), vec![1, 6]);

        // Bulk dismissal of a stretch of days, one podcast only, returns what it took.
        let took = db.dismiss_inbox(7, now() - 5 * day, now() - 3 * day, Some(pod), L).unwrap();
        assert_eq!(took, vec![6]);
        assert_eq!(ids(db.inbox(7, false, None, 50, L).unwrap()), vec![1]);
        db.set_dismissed(&took, false).unwrap();
        assert_eq!(db.inbox_count(7).unwrap(), 2);

        // Keep playing never chooses something that was dismissed.
        db.set_dismissed(&[1], true).unwrap();
        assert_eq!(db.next_auto(6).unwrap(), Some(5));
    }

    #[test]
    fn length_filters_lists_and_shuffle_picks_from_them() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (a, _) = db.add_podcast("https://example.com/a", "A").unwrap();
        let (b, _) = db.add_podcast("https://example.com/b", "B").unwrap();
        let day = 86_400;
        {
            let c = db.conn();
            let add = |id: i64, podcast: i64, age_days: i64, duration: Option<f64>| {
                c.execute(
                    "INSERT INTO episodes(id, podcast_id, guid, title, pub_date, duration, url, first_seen) VALUES (?1, ?2, ?1, 'e', ?3, ?4, 'u', ?3)",
                    rusqlite::params![id, podcast, now() - age_days * day, duration],
                )
                .unwrap();
            };
            add(1, a, 1, Some(600.0));
            add(2, a, 2, Some(3_900.0));
            add(3, a, 3, None);
            add(4, b, 400, Some(7_300.0));
            add(5, b, 2, Some(2_000.0));
        }
        let ids = |v: Vec<super::Episode>| v.into_iter().map(|e| e.id).collect::<Vec<_>>();
        let long = Length { min: Some(3_600.0), max: None };
        assert_eq!(ids(db.latest(0, 50, long).unwrap()), vec![2, 4]);
        assert_eq!(ids(db.inbox(7, false, None, 50, long).unwrap()), vec![2]);
        assert_eq!(ids(db.podcast_episodes(a, false, true, 0, 50, Length { min: None, max: Some(3_600.0) }).unwrap()), vec![1]);
        // Dismissing a day with a length set leaves what isn't on screen.
        let took = db.dismiss_inbox(7, now() - 3 * day, now(), Some(a), long).unwrap();
        assert_eq!(took, vec![2]);

        let mut o = ShuffleOpts { count: 10, ..Default::default() };
        let mut got = ids(db.shuffle(&o).unwrap());
        got.sort();
        assert_eq!(got, vec![1, 2, 3, 4, 5]);
        o.min_len = Some(3_600.0);
        o.older_than_days = Some(365);
        assert_eq!(ids(db.shuffle(&o).unwrap()), vec![4]);
        // A budget is time to hear: at 2x, 600 s and 3,900 s fill 2,250 s between them.
        let o2 = ShuffleOpts { podcasts: Some(vec![a]), budget: Some(2_250.0), default_speed: Some(2.0), ..Default::default() };
        let mut got = ids(db.shuffle(&o2).unwrap());
        got.sort();
        assert_eq!(got, vec![1, 2]);
        // Queued episodes aren't picked again.
        db.set_queue(&[4]).unwrap();
        assert!(db.shuffle(&o).unwrap().is_empty());
        // The Inbox leaves out what was dismissed.
        let o = ShuffleOpts { count: 10, inbox_days: Some(7), podcasts: Some(vec![a]), ..Default::default() };
        let mut got = ids(db.shuffle(&o).unwrap());
        got.sort();
        assert_eq!(got, vec![1, 3]);
    }

    #[test]
    fn up_next_takes_episodes_at_either_end() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (pod, _) = db.add_podcast("https://example.com/a", "A").unwrap();
        {
            let c = db.conn();
            for id in 1..=6_i64 {
                c.execute(
                    "INSERT INTO episodes(id, podcast_id, guid, title, pub_date, url, played, first_seen) VALUES (?1, ?2, ?1, 'e', ?1, 'u', 0, ?1)",
                    rusqlite::params![id, pod],
                )
                .unwrap();
            }
        }
        db.set_queue(&[1, 2, 3]).unwrap();
        // To the top: the episode that was interrupted plays next.
        db.queue_put(4, true).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![4, 1, 2, 3]);
        // One already there moves; nothing is queued twice.
        db.queue_put(2, true).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![2, 4, 1, 3]);
        db.queue_put(4, false).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![2, 1, 3, 4]);
        db.queue_remove(1).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![2, 3, 4]);
        // An episode that is no longer in the library is left out, quietly.
        db.queue_put(99, true).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![2, 3, 4]);
        // Several at once keep their order, and skip what is already queued.
        db.queue_add_many(&[5, 3, 6], true).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![5, 6, 2, 3, 4]);
        db.queue_remove(5).unwrap();
        db.queue_remove(6).unwrap();
        db.queue_add_many(&[5, 2, 6, 99], false).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![2, 3, 4, 5, 6]);
        // Into an empty queue.
        db.set_queue(&[]).unwrap();
        db.queue_put(3, false).unwrap();
        db.queue_add_many(&[1, 2], true).unwrap();
        assert_eq!(db.queue_ids().unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn private_feed_addresses_are_hidden() {
        let t = |s: &str| display_title(s.to_string());
        assert_eq!(t("The Argument (private feed for someone@example.com)"), "The Argument");
        assert_eq!(t("The Argument (Private Feed For a@b.c) Extra"), "The Argument Extra");
        assert_eq!(t("Plain Show"), "Plain Show");
        assert_eq!(t("Show (bonus feed)"), "Show (bonus feed)");
        assert_eq!(t("İstanbul Öyküleri (private feed for a@b.c)"), "İstanbul Öyküleri");
        // Never leaves a podcast nameless.
        assert_eq!(t("(private feed for a@b.c)"), "(private feed for a@b.c)");
    }
}
