//! The audiobook shelf in the library database: books, their files and chapters,
//! where you are in each, and bookmarks. The scanner (books.rs) decides what the
//! books are; this keeps them, and your place in them, across rescans.

use crate::books::{Probe, ScannedBook};
use crate::db::{now, Db};
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Book {
    pub id: i64,
    /// "files" (audio files in a folder) or "feed" (a local podcast feed folder).
    pub source: String,
    pub title: String,
    pub author: String,
    pub narrator: String,
    /// The shelf it sits on: a series, or the folder it shares with other books.
    pub series: Option<String>,
    /// Its place in the series, when the series has an order.
    pub series_index: Option<f64>,
    pub edition: Option<String>,
    /// The strand of its series it belongs to (Discworld's "Death"), when known.
    pub thread: Option<String>,
    /// The year it first came out, when known.
    pub year: Option<i32>,
    /// What it is a recording of: books with the same `work` are editions of one book.
    pub work: String,
    pub folder: String,
    pub has_cover: bool,
    pub duration: f64,
    pub added_at: i64,
    /// When its newest file was last changed.
    pub mtime: i64,
    /// Seconds from the start of the book.
    pub position: f64,
    pub finished: bool,
    pub last_played_at: Option<i64>,
    pub speed: Option<f64>,
    /// Silence trimming for this book: None follows the default, else off/mild/medium/max.
    pub trim: Option<String>,
    pub loudness: Option<f64>,
    pub hidden: bool,
    /// Why the scanner keeps it off the shelf (None when you hid it yourself).
    pub hidden_reason: Option<String>,
    pub file_count: i64,
    pub chapter_count: i64,
    /// Its files weren't there at the last scan (a drive unplugged, a folder moved).
    pub missing: bool,
    /// Its files are on another PC (`folder` is that PC's name), played from there.
    pub elsewhere: bool,
    /// From another PC, with a copy of every file kept here.
    pub kept: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BookFile {
    pub id: i64,
    pub idx: i64,
    pub title: String,
    pub duration: f64,
    /// Seconds of the book before this file.
    pub offset: f64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BookChapter {
    pub idx: i64,
    pub file_idx: i64,
    /// Seconds from the start of its file.
    pub start: f64,
    /// Seconds from the start of the book.
    pub at: f64,
    pub duration: f64,
    pub title: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub id: i64,
    pub position: f64,
    pub note: String,
    pub created_at: i64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BookDetail {
    pub book: Book,
    pub files: Vec<BookFile>,
    pub chapters: Vec<BookChapter>,
    pub bookmarks: Vec<Bookmark>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub added: usize,
    pub removed: usize,
    pub total: usize,
}

/// Where you are is kept as a file and a place in it, so re-rendering an earlier
/// chapter (which changes every later chapter's distance from the start) doesn't move
/// you. The plain `position` is the fallback when that file has gone.
const POSITION: &str = "COALESCE((SELECT (SELECT COALESCE(SUM(f2.duration), 0) FROM book_files f2 \
       WHERE f2.book_id = b.id AND f2.idx < pf.idx) + min(b.pos_offset, pf.duration) \
     FROM book_files pf WHERE pf.id = b.pos_file AND pf.book_id = b.id), b.position)";

const HIDDEN: &str = "(b.visibility = 'hidden' OR (b.visibility = 'auto' AND b.auto_hidden = 1))";

fn book_cols() -> String {
    format!(
        "b.id, b.source, b.title, b.author, b.narrator, b.series, b.series_index, b.edition, b.folder, \
         b.cover IS NOT NULL, b.duration, b.added_at, b.mtime, {POSITION}, b.finished, b.last_played_at, \
         b.speed, b.trim, b.loudness, {HIDDEN}, \
         CASE WHEN b.visibility = 'auto' AND b.auto_hidden = 1 THEN b.hidden_reason END, \
         (SELECT COUNT(*) FROM book_files f WHERE f.book_id = b.id), \
         (SELECT COUNT(*) FROM book_chapters c WHERE c.book_id = b.id), b.missing, b.thread, b.year, b.work, \
         b.holder IS NOT NULL, \
         b.holder IS NOT NULL AND NOT EXISTS(SELECT 1 FROM book_files f WHERE f.book_id = b.id AND f.path LIKE 'peer:%')"
    )
}

fn book_row(r: &Row) -> rusqlite::Result<Book> {
    let duration: f64 = r.get(10)?;
    let position: f64 = r.get(13)?;
    Ok(Book {
        id: r.get(0)?,
        source: r.get(1)?,
        title: r.get(2)?,
        author: r.get(3)?,
        narrator: r.get(4)?,
        series: r.get(5)?,
        series_index: r.get(6)?,
        edition: r.get(7)?,
        folder: r.get(8)?,
        has_cover: r.get(9)?,
        duration,
        added_at: r.get(11)?,
        mtime: r.get(12)?,
        position: position.clamp(0.0, duration.max(0.0)),
        finished: r.get::<_, i64>(14)? != 0,
        last_played_at: r.get(15)?,
        speed: r.get(16)?,
        trim: r.get(17)?,
        loudness: r.get(18)?,
        hidden: r.get::<_, i64>(19)? != 0,
        hidden_reason: r.get(20)?,
        file_count: r.get(21)?,
        chapter_count: r.get(22)?,
        missing: r.get::<_, i64>(23)? != 0,
        thread: r.get(24)?,
        year: r.get(25)?,
        work: r.get(26)?,
        elsewhere: r.get::<_, i64>(27)? != 0,
        kept: r.get::<_, i64>(28)? != 0,
    })
}

impl Db {
    fn books_where(&self, clause: &str, p: impl rusqlite::Params) -> Result<Vec<Book>> {
        let c = self.conn();
        let sql = format!("SELECT {} FROM books b {clause}", book_cols());
        let v = c.prepare(&sql)?.query_map(p, book_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Every book whose files are there. Hidden ones are included: the page decides.
    pub fn books(&self) -> Result<Vec<Book>> {
        self.books_where("WHERE b.missing = 0 ORDER BY b.title COLLATE NOCASE", [])
    }

    pub fn book(&self, id: i64) -> Result<Option<Book>> {
        Ok(self.books_where("WHERE b.id = ?1", [id])?.pop())
    }

    pub fn book_detail(&self, id: i64) -> Result<Option<BookDetail>> {
        let Some(book) = self.book(id)? else { return Ok(None) };
        let c = self.conn();
        let mut files: Vec<BookFile> = c
            .prepare("SELECT id, idx, title, duration FROM book_files WHERE book_id = ?1 ORDER BY idx")?
            .query_map([id], |r| Ok(BookFile { id: r.get(0)?, idx: r.get(1)?, title: r.get(2)?, duration: r.get(3)?, offset: 0.0 }))?
            .collect::<Result<_, _>>()?;
        let mut at = 0.0;
        for (i, f) in files.iter_mut().enumerate() {
            f.idx = i as i64;
            f.offset = at;
            at += f.duration;
        }
        let total = at;
        let mut chapters: Vec<BookChapter> = c
            .prepare("SELECT idx, file_idx, start, title FROM book_chapters WHERE book_id = ?1 ORDER BY idx")?
            .query_map([id], |r| {
                Ok(BookChapter { idx: r.get(0)?, file_idx: r.get(1)?, start: r.get(2)?, at: 0.0, duration: 0.0, title: r.get(3)? })
            })?
            .collect::<Result<_, _>>()?;
        chapters.retain(|ch| (ch.file_idx as usize) < files.len());
        for ch in chapters.iter_mut() {
            let f = &files[ch.file_idx as usize];
            ch.start = ch.start.clamp(0.0, f.duration);
            ch.at = f.offset + ch.start;
        }
        chapters.sort_by(|a, b| a.at.total_cmp(&b.at));
        for i in 0..chapters.len() {
            let end = chapters.get(i + 1).map(|n| n.at).unwrap_or(total);
            chapters[i].idx = i as i64;
            chapters[i].duration = (end - chapters[i].at).max(0.0);
        }
        let bookmarks = c
            .prepare("SELECT id, position, note, created_at FROM bookmarks WHERE book_id = ?1 ORDER BY position")?
            .query_map([id], |r| Ok(Bookmark { id: r.get(0)?, position: r.get(1)?, note: r.get(2)?, created_at: r.get(3)? }))?
            .collect::<Result<_, _>>()?;
        Ok(Some(BookDetail { book, files, chapters, bookmarks }))
    }

    /// The path of one file of a book.
    pub fn book_file_path(&self, file_id: i64) -> Option<String> {
        self.conn().query_row("SELECT path FROM book_files WHERE id = ?1", [file_id], |r| r.get(0)).optional().ok().flatten()
    }

    /// Where a book's cover is: an image file, or an audio file with a picture inside.
    pub fn book_cover(&self, id: i64) -> Option<String> {
        self.conn().query_row("SELECT cover FROM books WHERE id = ?1", [id], |r| r.get(0)).optional().ok().flatten().flatten()
    }

    pub fn save_book_progress(&self, id: i64, position: f64, file_id: Option<i64>, offset: f64) -> Result<()> {
        self.conn().execute(
            "UPDATE books SET position = ?2, pos_file = ?3, pos_offset = ?4, last_played_at = ?5 WHERE id = ?1",
            params![id, position.max(0.0), file_id, offset.max(0.0), now()],
        )?;
        Ok(())
    }

    /// Marks a book finished (back to its start, ready to hear again) or not.
    pub fn set_book_finished(&self, id: i64, finished: bool) -> Result<()> {
        let c = self.conn();
        if finished {
            c.execute(
                "UPDATE books SET finished = 1, position = 0, pos_file = NULL, pos_offset = 0,
                   last_played_at = COALESCE(last_played_at, ?2) WHERE id = ?1",
                params![id, now()],
            )?;
        } else {
            c.execute("UPDATE books SET finished = 0 WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn set_book_options(&self, id: i64, speed: Option<f64>, trim: Option<&str>) -> Result<()> {
        self.conn().execute("UPDATE books SET speed = ?2, trim = ?3 WHERE id = ?1", params![id, speed, trim])?;
        Ok(())
    }

    /// Takes a book off the shelf, or puts it back. Your choice outlasts rescans.
    pub fn set_book_hidden(&self, id: i64, hidden: bool) -> Result<()> {
        self.conn().execute(
            "UPDATE books SET visibility = ?2 WHERE id = ?1",
            params![id, if hidden { "hidden" } else { "shown" }],
        )?;
        Ok(())
    }

    pub fn add_bookmark(&self, book_id: i64, position: f64, note: &str) -> Result<Bookmark> {
        let c = self.conn();
        let t = now();
        c.execute(
            "INSERT INTO bookmarks(book_id, position, note, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![book_id, position.max(0.0), note, t],
        )?;
        Ok(Bookmark { id: c.last_insert_rowid(), position: position.max(0.0), note: note.to_string(), created_at: t })
    }

    pub fn delete_bookmark(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM bookmarks WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The book that follows this one in its series, if the series has an order.
    pub fn next_in_series(&self, id: i64) -> Result<Option<i64>> {
        let sql = format!(
            "SELECT b.id FROM books b JOIN books cur ON cur.id = ?1
             WHERE b.series = cur.series AND b.series_index > cur.series_index AND b.missing = 0 AND NOT {HIDDEN}
             ORDER BY b.series_index LIMIT 1"
        );
        Ok(self.conn().query_row(&sql, [id], |r| r.get(0)).optional()?)
    }

    /// The book you are in the middle of: the one listened to most recently.
    pub fn current_book(&self) -> Result<Option<i64>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id FROM books WHERE missing = 0 AND finished = 0 AND last_played_at IS NOT NULL
                 ORDER BY last_played_at DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn search_books(&self, q: &str, limit: i64) -> Result<Vec<Book>> {
        let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        self.books_where(
            &format!(
                "WHERE b.missing = 0 AND NOT {HIDDEN} AND (b.title LIKE ?1 ESCAPE '\\' OR b.author LIKE ?1 ESCAPE '\\' \
                 OR b.series LIKE ?1 ESCAPE '\\' OR b.thread LIKE ?1 ESCAPE '\\' OR b.narrator LIKE ?1 ESCAPE '\\') ORDER BY b.title COLLATE NOCASE LIMIT ?2"
            ),
            params![like, limit],
        )
    }

    // ---------- the scanner's memory ----------

    /// What was learned about each audio file last time: path -> (size, mtime, probe).
    pub fn scan_cache(&self) -> HashMap<String, (u64, i64, Probe)> {
        let c = self.conn();
        let Ok(mut st) = c.prepare("SELECT path, size, mtime, probe FROM scan_cache") else { return HashMap::new() };
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)));
        let Ok(rows) = rows else { return HashMap::new() };
        rows.flatten()
            .filter_map(|(path, size, mtime, json)| Some((path, (size as u64, mtime, serde_json::from_str(&json).ok()?))))
            .collect()
    }

    /// Replaces the scanner's memory with what this scan saw.
    pub fn set_scan_cache(&self, entries: &[(String, u64, i64, &Probe)]) -> Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM scan_cache", [])?;
        {
            let mut st = tx.prepare("INSERT OR REPLACE INTO scan_cache(path, size, mtime, probe) VALUES (?1, ?2, ?3, ?4)")?;
            for (path, size, mtime, probe) in entries {
                st.execute(params![path, *size as i64, mtime, serde_json::to_string(probe)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Brings the shelf in line with what the scanner found. Books keep their identity
    /// (and with it your place, speed and bookmarks) across rescans, and when files are
    /// renamed or moved. A book whose files have gone is kept out of sight if you had
    /// started it, in case the drive or folder comes back; otherwise it is forgotten.
    pub fn sync_books(&self, scanned: &[ScannedBook]) -> Result<SyncReport> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let existing: Vec<(i64, String, String, f64, bool)> = tx
            .prepare(
                "SELECT id, key, title, duration,
                   (position > 0 OR finished = 1 OR last_played_at IS NOT NULL OR visibility != 'auto'
                    OR EXISTS(SELECT 1 FROM bookmarks m WHERE m.book_id = books.id))
                 FROM books WHERE holder IS NULL",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<Result<_, _>>()?;
        let by_key: HashMap<&str, i64> = existing.iter().map(|e| (e.1.as_str(), e.0)).collect();
        let scanned_keys: HashSet<&str> = scanned.iter().map(|s| s.key.as_str()).collect();
        let mut matched: HashSet<i64> = HashSet::new();
        let mut report = SyncReport::default();
        let t = now();

        for sb in scanned {
            let mut id = by_key.get(sb.key.as_str()).copied().filter(|id| !matched.contains(id));
            if id.is_none() {
                // Renamed or moved: the same title and length, under a key nothing claims now.
                id = existing
                    .iter()
                    .find(|e| {
                        !matched.contains(&e.0)
                            && !scanned_keys.contains(e.1.as_str())
                            && e.2.eq_ignore_ascii_case(&sb.title)
                            && (e.3 - sb.duration).abs() < 5.0
                    })
                    .map(|e| e.0);
                if let Some(id) = id {
                    tx.execute("UPDATE books SET key = ?2 WHERE id = ?1", params![id, sb.key])?;
                }
            }
            let id = match id {
                Some(id) => id,
                None => {
                    tx.execute(
                        "INSERT INTO books(key, title, folder, added_at) VALUES (?1, ?2, ?3, ?4)",
                        params![sb.key, sb.title, sb.folder, t],
                    )?;
                    report.added += 1;
                    tx.last_insert_rowid()
                }
            };
            if !matched.insert(id) {
                continue;
            }
            tx.execute(
                "UPDATE books SET source = ?2, title = ?3, author = ?4, narrator = ?5, series = ?6, series_index = ?7,
                   edition = ?8, folder = ?9, cover = ?10, duration = ?11, mtime = ?12, auto_hidden = ?13,
                   hidden_reason = ?14, thread = ?15, year = ?16, work = ?17, missing = 0 WHERE id = ?1",
                params![
                    id,
                    sb.source,
                    sb.title,
                    sb.author,
                    sb.narrator,
                    sb.series,
                    sb.series_index,
                    sb.edition,
                    sb.folder,
                    sb.cover,
                    sb.duration,
                    sb.mtime,
                    sb.hidden_reason.is_some(),
                    sb.hidden_reason,
                    sb.thread,
                    sb.year,
                    sb.work,
                ],
            )?;

            // Files keep their ids while they stay the same file, so what the analyser
            // learned about them (pauses, loudness) is kept too.
            let mut old: HashMap<String, (i64, i64, i64)> = tx
                .prepare("SELECT id, path, size, mtime FROM book_files WHERE book_id = ?1")?
                .query_map([id], |r| Ok((r.get::<_, String>(1)?.to_lowercase(), (r.get(0)?, r.get(2)?, r.get(3)?))))?
                .collect::<Result<_, _>>()?;
            for (i, f) in sb.files.iter().enumerate() {
                match old.remove(&f.path.to_lowercase()) {
                    Some((fid, size, mtime)) if size == f.size as i64 && mtime == f.mtime => {
                        tx.execute(
                            "UPDATE book_files SET idx = ?2, title = ?3, duration = ?4, path = ?5 WHERE id = ?1",
                            params![fid, i as i64, f.title, f.duration, f.path],
                        )?;
                    }
                    Some((fid, _, _)) => {
                        tx.execute(
                            "UPDATE book_files SET idx = ?2, title = ?3, duration = ?4, path = ?5, size = ?6, mtime = ?7,
                               loudness = NULL WHERE id = ?1",
                            params![fid, i as i64, f.title, f.duration, f.path, f.size as i64, f.mtime],
                        )?;
                        tx.execute("DELETE FROM book_analysis WHERE file_id = ?1", [fid])?;
                    }
                    None => {
                        tx.execute(
                            "INSERT INTO book_files(book_id, idx, path, size, mtime, duration, title) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![id, i as i64, f.path, f.size as i64, f.mtime, f.duration, f.title],
                        )?;
                    }
                }
            }
            for (fid, _, _) in old.into_values() {
                tx.execute("DELETE FROM book_files WHERE id = ?1", [fid])?;
            }
            tx.execute("DELETE FROM book_chapters WHERE book_id = ?1", [id])?;
            {
                let mut st = tx.prepare("INSERT INTO book_chapters(book_id, idx, file_idx, start, title) VALUES (?1, ?2, ?3, ?4, ?5)")?;
                for (i, ch) in sb.chapters.iter().enumerate() {
                    st.execute(params![id, i as i64, ch.file_idx as i64, ch.start, ch.title])?;
                }
            }
        }

        for (id, _, _, _, kept) in &existing {
            if matched.contains(id) {
                continue;
            }
            if *kept {
                tx.execute("UPDATE books SET missing = 1 WHERE id = ?1", [id])?;
            } else {
                tx.execute("DELETE FROM books WHERE id = ?1", [id])?;
                report.removed += 1;
            }
        }
        report.total = scanned.len();
        tx.commit()?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use crate::books::{ScannedBook, ScannedChapter, ScannedFile};
    use crate::db::Db;

    fn book(key: &str, title: &str, files: &[(&str, f64)]) -> ScannedBook {
        ScannedBook {
            key: key.into(),
            source: "files",
            title: title.into(),
            folder: "C:\\books".into(),
            files: files
                .iter()
                .map(|(p, d)| ScannedFile { path: p.to_string(), size: 100, mtime: 1, duration: *d, title: p.to_string() })
                .collect(),
            chapters: files.iter().enumerate().map(|(i, (p, _))| ScannedChapter { file_idx: i, start: 0.0, title: p.to_string() }).collect(),
            duration: files.iter().map(|f| f.1).sum(),
            ..Default::default()
        }
    }

    #[test]
    fn your_place_survives_rescans_renames_and_re_rendered_chapters() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let v1 = book("d:c:\\books\\serial", "Serial", &[("a.mp3", 100.0), ("b.mp3", 100.0), ("c.mp3", 100.0)]);
        assert_eq!(db.sync_books(&[v1.clone()]).unwrap().added, 1);
        let d = db.book_detail(db.books().unwrap()[0].id).unwrap().unwrap();
        assert_eq!(d.chapters.len(), 3);
        assert_eq!(d.chapters[2].at, 200.0);
        // Twenty seconds into the third file.
        db.save_book_progress(d.book.id, 220.0, Some(d.files[2].id), 20.0).unwrap();
        assert_eq!(db.current_book().unwrap(), Some(d.book.id));

        // The first chapter is re-rendered longer, under a new name: still 20 s into "c".
        let v2 = book("d:c:\\books\\serial", "Serial", &[("a_r2.mp3", 130.0), ("b.mp3", 100.0), ("c.mp3", 100.0), ("d.mp3", 50.0)]);
        let r = db.sync_books(&[v2]).unwrap();
        assert_eq!((r.added, r.removed), (0, 0));
        let b = db.book(d.book.id).unwrap().unwrap();
        assert_eq!(b.position, 250.0);
        assert_eq!(b.duration, 380.0);

        // The folder is renamed: the same book, found again by its title and length.
        let v3 = book("d:c:\\books\\serial (full cast)", "Serial", &[("a_r2.mp3", 130.0), ("b.mp3", 100.0), ("c.mp3", 100.0), ("d.mp3", 50.0)]);
        db.sync_books(&[v3]).unwrap();
        let all = db.books().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, d.book.id);
        assert_eq!(all[0].position, 250.0);

        // Its files vanish (a drive unplugged): out of sight, but not forgotten.
        db.sync_books(&[]).unwrap();
        assert!(db.books().unwrap().is_empty());
        assert_eq!(db.current_book().unwrap(), None);
        let back = book("d:c:\\books\\serial (full cast)", "Serial", &[("a_r2.mp3", 130.0), ("b.mp3", 100.0), ("c.mp3", 100.0), ("d.mp3", 50.0)]);
        db.sync_books(&[back]).unwrap();
        assert_eq!(db.books().unwrap()[0].position, 250.0);

        // A book never started is simply dropped when it goes.
        db.sync_books(&[book("f:x", "Other", &[("x.m4b", 10.0)])]).unwrap();
        let r = db.sync_books(&[]).unwrap();
        assert_eq!(r.removed, 1);
    }

    #[test]
    fn hiding_is_remembered_and_series_have_an_order() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let mut a = book("f:a", "One", &[("a.m4b", 10.0)]);
        let mut b = book("f:b", "Two", &[("b.m4b", 10.0)]);
        let mut extra = book("f:c", "Two (sample)", &[("c.m4b", 1.0)]);
        (a.series, a.series_index) = (Some("Saga".into()), Some(1.0));
        (b.series, b.series_index) = (Some("Saga".into()), Some(2.0));
        extra.hidden_reason = Some("A sample".into());
        db.sync_books(&[a.clone(), b.clone(), extra.clone()]).unwrap();
        let books = db.books().unwrap();
        let id = |t: &str| books.iter().find(|x| x.title == t).unwrap().id;
        assert!(books.iter().find(|x| x.title == "Two (sample)").unwrap().hidden);
        assert_eq!(db.next_in_series(id("One")).unwrap(), Some(id("Two")));
        assert_eq!(db.next_in_series(id("Two")).unwrap(), None);

        // Showing a book the scanner hid, and hiding one it showed, both outlast a rescan.
        db.set_book_hidden(id("Two (sample)"), false).unwrap();
        db.set_book_hidden(id("Two"), true).unwrap();
        db.sync_books(&[a, b, extra]).unwrap();
        let books = db.books().unwrap();
        assert!(!books.iter().find(|x| x.title == "Two (sample)").unwrap().hidden);
        assert!(books.iter().find(|x| x.title == "Two").unwrap().hidden);
        assert_eq!(db.next_in_series(id("One")).unwrap(), None);
    }
}
