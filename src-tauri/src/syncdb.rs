//! The library's side of keeping PCs in step (sync.rs carries the records between them).
//!
//! Every PC has a whole library of its own and fetches its podcasts from where they are
//! published. What is worth sharing becomes a *record*: a key, a value, and a stamp (a
//! hybrid clock, see sync.rs) that orders it against the same key changed elsewhere. The
//! `sync` table keeps the latest record of each key, from this PC or another, so it is
//! never a growing history: it is the shared state itself, and a PC that has been away
//! catches up by asking for whatever arrived after the last record it saw.
//!
//! Records name things the same way on every PC: a podcast by its feed address, an
//! episode by its feed and guid, a book by the PC its files are on and its id there
//! ("{pc}:{id}"), a bookmark by a random uid. Ids in this PC's own tables differ from
//! another PC's and never travel.
//!
//! Keys (parts joined with U+001F):
//! - `pod␟{feed}` subscribed or not, with the podcast's own settings
//! - `ep␟{feed}␟{guid}` place, played, when last heard
//! - `dis␟{feed}␟{guid}` dismissed from the Inbox
//! - `queue` Up next, and what left it lately (so a feed check elsewhere doesn't put it back)
//! - `deck` what is in the player
//! - `stats␟{pc}` one PC's listening totals (the totals shown add every PC's up)
//! - `bk␟{book}` place in a book; `bko␟{book}` its speed, trimming, on the shelf or not
//! - `bm␟{uid}` a bookmark
//! - `pc␟{pc}` a PC in step with this one: its name and how to reach it
//! - `hub` the hub the PCs leave records with for each other

use crate::db::{now, Db};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const SEP: char = '\u{1f}';
pub const QUEUE: &str = "queue";
pub const DECK: &str = "deck";
pub const HUB: &str = "hub";
/// How long Up next remembers what left it.
const GONE_FOR: i64 = 45 * 86_400;
const GONE_MAX: usize = 2000;

/// One record, as stored and as sent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Rec {
    #[serde(rename = "k")]
    pub key: String,
    #[serde(rename = "s", default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(rename = "v")]
    pub value: Value,
    #[serde(rename = "h")]
    pub hlc: String,
}

/// A change made on this PC, before it is stamped.
#[derive(Clone, Debug)]
pub struct Change {
    pub key: String,
    pub scope: Option<String>,
    pub value: Value,
}

/// What laying records onto the library did: what the windows should hear, and what
/// is left to do outside the database.
#[derive(Default, Debug)]
pub struct Effects {
    pub library: bool,
    pub inbox: bool,
    pub queue: bool,
    pub books: bool,
    pub deck: bool,
    pub stats: bool,
    /// A PC's details, or the hub, changed.
    pub peers: bool,
    /// Podcasts newly subscribed to: their feeds want fetching.
    pub refresh: Vec<i64>,
    /// Downloads of podcasts unsubscribed from, to delete.
    pub files: Vec<String>,
    /// `progress-changed` payloads, for a paused player holding the same thing.
    pub progress: Vec<Value>,
    pub episodes: Vec<i64>,
}

impl Effects {
    fn merge(&mut self, o: Effects) {
        self.library |= o.library;
        self.inbox |= o.inbox;
        self.queue |= o.queue;
        self.books |= o.books;
        self.deck |= o.deck;
        self.stats |= o.stats;
        self.peers |= o.peers;
        self.refresh.extend(o.refresh);
        self.files.extend(o.files);
        self.progress.extend(o.progress);
        self.episodes.extend(o.episodes);
    }
}

/// What to make records of.
pub enum What {
    Podcast(i64),
    PodcastGone(String),
    Episodes(Vec<i64>),
    Dismissed(Vec<i64>),
    Queue,
    Deck,
    Stats,
    Book(i64),
    BookOptions(i64),
    Bookmark(i64),
    BookmarkGone { uid: String, book: String },
    /// Everything there is: when PCs are first put in step.
    Everything,
    /// This PC's own audiobooks (places, settings, bookmarks): when it joins others.
    OwnBooks,
}

// ---------- keys ----------

pub fn pod_key(feed: &str) -> String {
    format!("pod{SEP}{feed}")
}
pub fn ep_key(feed: &str, guid: &str) -> String {
    format!("ep{SEP}{feed}{SEP}{guid}")
}
pub fn dis_key(feed: &str, guid: &str) -> String {
    format!("dis{SEP}{feed}{SEP}{guid}")
}
pub fn stats_key(pc: &str) -> String {
    format!("stats{SEP}{pc}")
}
pub fn pc_key(pc: &str) -> String {
    format!("pc{SEP}{pc}")
}
fn bk_key(book: &str) -> String {
    format!("bk{SEP}{book}")
}
fn bko_key(book: &str) -> String {
    format!("bko{SEP}{book}")
}
fn bm_key(uid: &str) -> String {
    format!("bm{SEP}{uid}")
}
fn feed_scope(feed: &str) -> Option<String> {
    Some(format!("f{SEP}{feed}"))
}
fn book_scope(book: &str) -> Option<String> {
    Some(format!("b{SEP}{book}"))
}

/// An episode as every PC knows it: its feed and its guid.
type Ref = (String, String);

fn as_ref(v: &Value) -> Option<Ref> {
    let a = v.as_array()?;
    Some((a.first()?.as_str()?.to_string(), a.get(1)?.as_str()?.to_string()))
}

fn random_uid() -> String {
    let mut b = [0u8; 9];
    getrandom::fill(&mut b).expect("no randomness from the system");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------- names on this PC ----------

fn episode_id(c: &Connection, r: &Ref) -> Result<Option<i64>> {
    Ok(c.query_row(
        "SELECT e.id FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE p.feed_url = ?1 AND e.guid = ?2",
        params![r.0, r.1],
        |x| x.get(0),
    )
    .optional()?)
}

fn episode_ref(c: &Connection, id: i64) -> Result<Option<Ref>> {
    Ok(c.query_row(
        "SELECT p.feed_url, e.guid FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE e.id = ?1",
        [id],
        |x| Ok((x.get(0)?, x.get(1)?)),
    )
    .optional()?)
}

/// A book's name on every PC: the PC its files are on, and its id there.
fn book_ref(c: &Connection, id: i64, me: &str) -> Result<Option<String>> {
    let row: Option<(Option<String>, Option<i64>)> =
        c.query_row("SELECT holder, holder_id FROM books WHERE id = ?1", [id], |x| Ok((x.get(0)?, x.get(1)?))).optional()?;
    Ok(row.map(|(holder, hid)| match holder {
        Some(h) => format!("{h}:{}", hid.unwrap_or(0)),
        None => format!("{me}:{id}"),
    }))
}

fn book_id(c: &Connection, r: &str, me: &str) -> Result<Option<i64>> {
    let Some((pc, id)) = r.rsplit_once(':') else { return Ok(None) };
    let Ok(id) = id.parse::<i64>() else { return Ok(None) };
    if pc == me {
        return Ok(c.query_row("SELECT id FROM books WHERE id = ?1 AND holder IS NULL", [id], |x| x.get(0)).optional()?);
    }
    Ok(c.query_row("SELECT id FROM books WHERE holder = ?1 AND holder_id = ?2", params![pc, id], |x| x.get(0)).optional()?)
}

// ---------- records of what is here ----------

fn podcast_change(c: &Connection, id: i64) -> Result<Option<Change>> {
    let row = c
        .query_row(
            "SELECT feed_url, title, speed, trim, skip_intro, skip_outro, auto_queue, skip_inbox, added_at FROM podcasts WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    json!({
                        "on": true,
                        "title": r.get::<_, String>(1)?,
                        "speed": r.get::<_, Option<f64>>(2)?,
                        "trim": r.get::<_, Option<String>>(3)?,
                        "skipIntro": r.get::<_, f64>(4)?,
                        "skipOutro": r.get::<_, f64>(5)?,
                        "autoQueue": r.get::<_, i64>(6)?,
                        "skipInbox": r.get::<_, bool>(7)?,
                        "addedAt": r.get::<_, i64>(8)?,
                    }),
                ))
            },
        )
        .optional()?;
    Ok(row.map(|(feed, value)| Change { key: pod_key(&feed), scope: feed_scope(&feed), value }))
}

fn episode_change(c: &Connection, id: i64) -> Result<Option<Change>> {
    let row = c
        .query_row(
            "SELECT p.feed_url, e.guid, e.position, e.played, e.last_played_at, e.duration
             FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE e.id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    json!({
                        "position": r.get::<_, f64>(2)?,
                        "played": r.get::<_, bool>(3)?,
                        "at": r.get::<_, Option<i64>>(4)?,
                        "duration": r.get::<_, Option<f64>>(5)?,
                    }),
                ))
            },
        )
        .optional()?;
    Ok(row.map(|(feed, guid, value)| Change { key: ep_key(&feed, &guid), scope: feed_scope(&feed), value }))
}

fn dismissed_change(c: &Connection, id: i64) -> Result<Option<Change>> {
    let row = c
        .query_row(
            "SELECT p.feed_url, e.guid, e.dismissed FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE e.id = ?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)),
        )
        .optional()?;
    Ok(row.map(|(feed, guid, d)| Change { key: dis_key(&feed, &guid), scope: feed_scope(&feed), value: json!({ "dismissed": d }) }))
}

fn get_value(c: &Connection, key: &str) -> Result<Option<Value>> {
    let s: Option<String> = c.query_row("SELECT value FROM sync WHERE key = ?1", [key], |r| r.get(0)).optional()?;
    Ok(s.and_then(|s| serde_json::from_str(&s).ok()))
}

fn local_queue(c: &Connection) -> Result<Vec<Ref>> {
    let v = c
        .prepare("SELECT p.feed_url, e.guid FROM queue q JOIN episodes e ON e.id = q.episode_id JOIN podcasts p ON p.id = e.podcast_id ORDER BY q.pos")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<Ref>, _>>()?;
    Ok(v)
}

fn queue_record(c: &Connection) -> Result<(Vec<Ref>, Vec<(Ref, i64)>)> {
    let v = get_value(c, QUEUE)?.unwrap_or(Value::Null);
    let items = v.get("items").and_then(Value::as_array).map(|a| a.iter().filter_map(as_ref).collect()).unwrap_or_default();
    let gone = v
        .get("gone")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|g| {
                    let r = as_ref(g)?;
                    Some((r, g.as_array()?.get(2)?.as_i64()?))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((items, gone))
}

/// `local`, with each item of `record` that `keep` says to add put back where it was:
/// after the item before it in `record`, or at the top.
fn merge_in(local: &[Ref], record: &[Ref], keep: impl Fn(&Ref) -> bool) -> Vec<Ref> {
    let mut out = local.to_vec();
    let mut prev: Option<&Ref> = None;
    for r in record {
        if out.contains(r) {
            prev = Some(r);
            continue;
        }
        if keep(r) {
            let at = prev.and_then(|p| out.iter().position(|x| x == p)).map(|i| i + 1).unwrap_or(0);
            out.insert(at, r.clone());
            prev = Some(r);
        }
    }
    out
}

/// Up next as it is here, with what is in Up next elsewhere but not on this PC yet (its
/// feed not checked here since) kept in its place.
fn queue_change(c: &Connection) -> Result<Change> {
    let local = local_queue(c)?;
    let (items, gone) = queue_record(c)?;
    let merged = merge_in(&local, &items, |r| episode_id(c, r).ok().flatten().is_none());
    let t = now();
    let mut left: HashMap<Ref, i64> = gone.into_iter().filter(|(_, at)| t - at < GONE_FOR).collect();
    for r in &items {
        if !merged.contains(r) {
            left.insert(r.clone(), t);
        }
    }
    for r in &merged {
        left.remove(r);
    }
    let mut left: Vec<(Ref, i64)> = left.into_iter().collect();
    left.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    left.truncate(GONE_MAX);
    Ok(Change {
        key: QUEUE.into(),
        scope: None,
        value: json!({
            "items": merged.iter().map(|(f, g)| json!([f, g])).collect::<Vec<_>>(),
            "gone": left.iter().map(|((f, g), at)| json!([f, g, at])).collect::<Vec<_>>(),
        }),
    })
}

fn state(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM state WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
}

fn set_state(c: &Connection, key: &str, value: &str) -> Result<()> {
    c.execute(
        "INSERT INTO state(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn deck_change(c: &Connection, me: &str) -> Result<Change> {
    let num = |k: &str| state(c, k).and_then(|v| v.parse::<i64>().ok());
    let episode = match num("deck.episode") {
        Some(id) => episode_ref(c, id)?.map(|(f, g)| json!([f, g])),
        None => None,
    };
    let book = match num("deck.book") {
        Some(id) => book_ref(c, id, me)?,
        None => None,
    };
    Ok(Change { key: DECK.into(), scope: None, value: json!({ "active": state(c, "deck.active"), "episode": episode, "book": book }) })
}

fn stats_change(c: &Connection, me: &str) -> Result<Change> {
    let mut st = c.prepare("SELECT key, value FROM stats")?;
    let m: serde_json::Map<String, Value> = st.query_map([], |r| Ok((r.get::<_, String>(0)?, json!(r.get::<_, f64>(1)?))))?.collect::<Result<_, _>>()?;
    Ok(Change { key: stats_key(me), scope: None, value: Value::Object(m) })
}

/// The file a place in a book is in, by its id on the PC the book's files are on.
fn file_ref(c: &Connection, file_id: i64) -> Result<Option<i64>> {
    Ok(c.query_row(
        "SELECT CASE WHEN b.holder IS NULL THEN f.id ELSE f.remote_id END FROM book_files f JOIN books b ON b.id = f.book_id WHERE f.id = ?1",
        [file_id],
        |r| r.get(0),
    )
    .optional()?
    .flatten())
}

fn book_change(c: &Connection, id: i64, me: &str) -> Result<Option<Change>> {
    let Some(r) = book_ref(c, id, me)? else { return Ok(None) };
    let row: Option<(f64, Option<i64>, f64, bool, Option<i64>)> = c
        .query_row("SELECT position, pos_file, pos_offset, finished, last_played_at FROM books WHERE id = ?1", [id], |x| {
            Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?, x.get(4)?))
        })
        .optional()?;
    let Some((position, pos_file, offset, finished, at)) = row else { return Ok(None) };
    let file = match pos_file {
        Some(f) => file_ref(c, f)?,
        None => None,
    };
    Ok(Some(Change {
        key: bk_key(&r),
        scope: book_scope(&r),
        value: json!({ "position": position, "file": file, "offset": offset, "finished": finished, "at": at }),
    }))
}

fn book_options_change(c: &Connection, id: i64, me: &str) -> Result<Option<Change>> {
    let Some(r) = book_ref(c, id, me)? else { return Ok(None) };
    let row: Option<(Option<f64>, Option<String>, String)> =
        c.query_row("SELECT speed, trim, visibility FROM books WHERE id = ?1", [id], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).optional()?;
    Ok(row.map(|(speed, trim, visibility)| Change {
        key: bko_key(&r),
        scope: book_scope(&r),
        value: json!({ "speed": speed, "trim": trim, "visibility": visibility }),
    }))
}

fn bookmark_change(c: &Connection, id: i64, me: &str) -> Result<Option<Change>> {
    let row: Option<(i64, f64, String, i64, Option<String>)> = c
        .query_row("SELECT book_id, position, note, created_at, uid FROM bookmarks WHERE id = ?1", [id], |x| {
            Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?, x.get(4)?))
        })
        .optional()?;
    let Some((book, position, note, created_at, uid)) = row else { return Ok(None) };
    let uid = match uid {
        Some(u) => u,
        None => {
            let u = random_uid();
            c.execute("UPDATE bookmarks SET uid = ?2 WHERE id = ?1", params![id, u])?;
            u
        }
    };
    let Some(r) = book_ref(c, book, me)? else { return Ok(None) };
    Ok(Some(Change {
        key: bm_key(&uid),
        scope: book_scope(&r),
        value: json!({ "book": r, "position": position, "note": note, "createdAt": created_at, "deleted": false }),
    }))
}

fn everything(c: &Connection, me: &str) -> Result<Vec<Change>> {
    let ids = |sql: &str| -> Result<Vec<i64>> { Ok(c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?) };
    let mut out = Vec::new();
    for id in ids("SELECT id FROM podcasts")? {
        out.extend(podcast_change(c, id)?);
    }
    for id in ids("SELECT id FROM episodes WHERE position > 0 OR played = 1 OR last_played_at IS NOT NULL")? {
        out.extend(episode_change(c, id)?);
    }
    for id in ids("SELECT id FROM episodes WHERE dismissed = 1")? {
        out.extend(dismissed_change(c, id)?);
    }
    out.push(queue_change(c)?);
    out.push(deck_change(c, me)?);
    out.push(stats_change(c, me)?);
    out.extend(own_books(c, me)?);
    Ok(out)
}

fn own_books(c: &Connection, me: &str) -> Result<Vec<Change>> {
    let ids = |sql: &str| -> Result<Vec<i64>> { Ok(c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?) };
    let mut out = Vec::new();
    for id in ids(
        "SELECT id FROM books WHERE holder IS NULL AND (position > 0 OR finished = 1 OR last_played_at IS NOT NULL)",
    )? {
        out.extend(book_change(c, id, me)?);
    }
    for id in ids("SELECT id FROM books WHERE holder IS NULL AND (speed IS NOT NULL OR trim IS NOT NULL OR visibility != 'auto')")? {
        out.extend(book_options_change(c, id, me)?);
    }
    for id in ids("SELECT m.id FROM bookmarks m JOIN books b ON b.id = m.book_id WHERE b.holder IS NULL")? {
        out.extend(bookmark_change(c, id, me)?);
    }
    Ok(out)
}

// ---------- laying records onto the library ----------

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(String::from)
}
fn trim_level(v: &Value) -> Option<String> {
    text(v, "trim").filter(|t| matches!(t.as_str(), "off" | "mild" | "medium" | "max"))
}

fn set_queue(c: &Connection, ids: &[i64]) -> Result<()> {
    c.execute("DELETE FROM queue", [])?;
    let mut st = c.prepare("INSERT OR IGNORE INTO queue(episode_id, pos) VALUES (?1, ?2)")?;
    for (i, id) in ids.iter().enumerate() {
        st.execute(params![id, i as f64])?;
    }
    Ok(())
}

fn played(c: &Connection, id: i64) -> bool {
    c.query_row("SELECT played FROM episodes WHERE id = ?1", [id], |r| r.get::<_, bool>(0)).unwrap_or(false)
}

fn apply_queue(c: &Connection, v: &Value) -> Result<()> {
    let mut ids = Vec::new();
    for r in v.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(as_ref) {
        if let Some(id) = episode_id(c, &r)? {
            if !played(c, id) {
                ids.push(id);
            }
        }
    }
    set_queue(c, &ids)
}

fn apply_deck(c: &Connection, v: &Value, me: &str) -> Result<()> {
    if let Some(r) = v.get("episode").and_then(as_ref) {
        if let Some(id) = episode_id(c, &r)? {
            set_state(c, "deck.episode", &id.to_string())?;
        }
    }
    if let Some(r) = v.get("book").and_then(Value::as_str) {
        if let Some(id) = book_id(c, r, me)? {
            set_state(c, "deck.book", &id.to_string())?;
        }
    }
    if let Some(a) = text(v, "active").filter(|a| a == "podcast" || a == "book") {
        set_state(c, "deck.active", &a)?;
    }
    Ok(())
}

fn apply_episode(c: &Connection, id: i64, v: &Value, fx: &mut Effects) -> Result<()> {
    let was_played = played(c, id);
    let position = num(v, "position").unwrap_or(0.0).max(0.0);
    let now_played = flag(v, "played");
    let at = v.get("at").and_then(Value::as_i64);
    c.execute(
        "UPDATE episodes SET position = ?2, played = ?3, last_played_at = ?4,
           duration = CASE WHEN ?5 IS NOT NULL AND ?5 > 0 THEN ?5 ELSE duration END WHERE id = ?1",
        params![id, position, now_played, at, num(v, "duration")],
    )?;
    if now_played && c.execute("DELETE FROM queue WHERE episode_id = ?1", [id])? > 0 {
        fx.queue = true;
    }
    if was_played != now_played {
        fx.library = true;
    }
    fx.episodes.push(id);
    if let Some(at) = at {
        fx.progress.push(json!({ "kind": "podcast", "id": id, "position": position, "at": at }));
    }
    Ok(())
}

fn apply_book(c: &Connection, id: i64, v: &Value, me: &str, holder_is_me: bool, fx: &mut Effects) -> Result<()> {
    let file = match v.get("file").and_then(Value::as_i64) {
        Some(f) if holder_is_me => c.query_row("SELECT id FROM book_files WHERE id = ?1 AND book_id = ?2", params![f, id], |r| r.get::<_, i64>(0)).optional()?,
        Some(f) => c.query_row("SELECT id FROM book_files WHERE remote_id = ?1 AND book_id = ?2", params![f, id], |r| r.get::<_, i64>(0)).optional()?,
        None => None,
    };
    let _ = me;
    let position = num(v, "position").unwrap_or(0.0).max(0.0);
    let at = v.get("at").and_then(Value::as_i64);
    c.execute(
        "UPDATE books SET position = ?2, pos_file = ?3, pos_offset = ?4, finished = ?5, last_played_at = ?6 WHERE id = ?1",
        params![id, position, file, num(v, "offset").unwrap_or(0.0).max(0.0), flag(v, "finished"), at],
    )?;
    fx.books = true;
    if let Some(at) = at {
        fx.progress.push(json!({ "kind": "book", "id": id, "position": position, "at": at }));
    }
    Ok(())
}

/// Lays one record onto the library. Something it names that isn't here yet (an
/// episode whose feed hasn't been checked here, a book not yet mirrored) is left: the
/// record stays, and is laid down when that arrives.
fn apply(c: &Connection, rec: &Rec, me: &str, fx: &mut Effects) -> Result<()> {
    let mut parts = rec.key.split(SEP);
    let kind = parts.next().unwrap_or("");
    let v = &rec.value;
    match kind {
        "pod" => {
            let Some(feed) = parts.next() else { return Ok(()) };
            let id: Option<i64> = c.query_row("SELECT id FROM podcasts WHERE feed_url = ?1", [feed], |r| r.get(0)).optional()?;
            if flag(v, "on") {
                let id = match id {
                    Some(id) => id,
                    None => {
                        c.execute(
                            "INSERT INTO podcasts(feed_url, title, added_at) VALUES (?1, ?2, ?3)",
                            params![feed, text(v, "title").unwrap_or_default(), v.get("addedAt").and_then(Value::as_i64).unwrap_or_else(now)],
                        )?;
                        let id = c.last_insert_rowid();
                        fx.refresh.push(id);
                        id
                    }
                };
                c.execute(
                    "UPDATE podcasts SET speed = ?2, trim = ?3, skip_intro = ?4, skip_outro = ?5, auto_queue = ?6, skip_inbox = ?7 WHERE id = ?1",
                    params![
                        id,
                        num(v, "speed"),
                        trim_level(v),
                        num(v, "skipIntro").unwrap_or(0.0).max(0.0),
                        num(v, "skipOutro").unwrap_or(0.0).max(0.0),
                        v.get("autoQueue").and_then(Value::as_i64).unwrap_or(0).clamp(0, 2),
                        flag(v, "skipInbox"),
                    ],
                )?;
                fx.library = true;
            } else if let Some(id) = id {
                let files: Vec<String> = c
                    .prepare("SELECT download_path FROM episodes WHERE podcast_id = ?1 AND download_path IS NOT NULL")?
                    .query_map([id], |r| r.get(0))?
                    .filter_map(|r| r.ok())
                    .collect();
                c.execute("DELETE FROM podcasts WHERE id = ?1", [id])?;
                fx.files.extend(files);
                fx.library = true;
                fx.queue = true;
            }
        }
        "ep" => {
            let (Some(feed), Some(guid)) = (parts.next(), parts.next()) else { return Ok(()) };
            if let Some(id) = episode_id(c, &(feed.to_string(), guid.to_string()))? {
                apply_episode(c, id, v, fx)?;
            }
        }
        "dis" => {
            let (Some(feed), Some(guid)) = (parts.next(), parts.next()) else { return Ok(()) };
            if let Some(id) = episode_id(c, &(feed.to_string(), guid.to_string()))? {
                c.execute("UPDATE episodes SET dismissed = ?2 WHERE id = ?1", params![id, flag(v, "dismissed")])?;
                fx.inbox = true;
            }
        }
        "queue" => {
            apply_queue(c, v)?;
            fx.queue = true;
        }
        "deck" => {
            apply_deck(c, v, me)?;
            fx.deck = true;
        }
        "stats" => fx.stats = true,
        "bk" | "bko" => {
            let Some(r) = parts.next() else { return Ok(()) };
            let Some(id) = book_id(c, r, me)? else { return Ok(()) };
            if kind == "bk" {
                apply_book(c, id, v, me, r.rsplit_once(':').is_some_and(|(pc, _)| pc == me), fx)?;
            } else {
                let visibility = text(v, "visibility").filter(|x| matches!(x.as_str(), "auto" | "hidden" | "shown")).unwrap_or_else(|| "auto".into());
                c.execute(
                    "UPDATE books SET speed = ?2, trim = ?3, visibility = ?4 WHERE id = ?1",
                    params![id, num(v, "speed"), trim_level(v), visibility],
                )?;
                fx.books = true;
            }
        }
        "bm" => {
            let Some(uid) = parts.next() else { return Ok(()) };
            let existing: Option<i64> = c.query_row("SELECT id FROM bookmarks WHERE uid = ?1", [uid], |r| r.get(0)).optional()?;
            if flag(v, "deleted") {
                if let Some(id) = existing {
                    c.execute("DELETE FROM bookmarks WHERE id = ?1", [id])?;
                }
            } else if let Some(id) = existing {
                c.execute(
                    "UPDATE bookmarks SET position = ?2, note = ?3 WHERE id = ?1",
                    params![id, num(v, "position").unwrap_or(0.0).max(0.0), text(v, "note").unwrap_or_default()],
                )?;
            } else if let Some(book) = text(v, "book").and_then(|b| book_id(c, &b, me).ok().flatten()) {
                c.execute(
                    "INSERT INTO bookmarks(book_id, position, note, created_at, uid) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        book,
                        num(v, "position").unwrap_or(0.0).max(0.0),
                        text(v, "note").unwrap_or_default(),
                        v.get("createdAt").and_then(Value::as_i64).unwrap_or_else(now),
                        uid
                    ],
                )?;
            }
            fx.books = true;
        }
        "pc" | "hub" => fx.peers = true,
        _ => {}
    }
    Ok(())
}

fn rec_row(r: &rusqlite::Row) -> rusqlite::Result<(Rec, i64, Option<String>)> {
    let value: String = r.get(2)?;
    Ok((
        Rec { key: r.get(0)?, scope: r.get(1)?, value: serde_json::from_str(&value).unwrap_or(Value::Null), hlc: r.get(3)? },
        r.get(4)?,
        r.get(5)?,
    ))
}

/// Lays down again every record about something that has just arrived here.
fn apply_scope(c: &Connection, scope: &str, me: &str, fx: &mut Effects) -> Result<()> {
    let recs: Vec<Rec> = c
        .prepare("SELECT key, scope, value, hlc, seq, via FROM sync WHERE scope = ?1")?
        .query_map([scope], rec_row)?
        .map(|r| r.map(|x| x.0))
        .collect::<Result<_, _>>()?;
    for rec in &recs {
        apply(c, rec, me, fx)?;
    }
    Ok(())
}

/// Called as a feed's new episodes are stored: lays down what other PCs know of them
/// (their places; Up next; what is in the player).
pub fn apply_new_episodes(c: &Connection, podcast_id: i64, ids: &[i64]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let any: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sync)", [], |r| r.get(0))?;
    if !any {
        return Ok(());
    }
    let feed: String = c.query_row("SELECT feed_url FROM podcasts WHERE id = ?1", [podcast_id], |r| r.get(0))?;
    let mut fx = Effects::default();
    for &id in ids {
        let Some((f, g)) = episode_ref(c, id)? else { continue };
        for key in [ep_key(&f, &g), dis_key(&f, &g)] {
            let rec: Option<Rec> =
                c.query_row("SELECT key, scope, value, hlc, seq, via FROM sync WHERE key = ?1", [&key], rec_row).optional()?.map(|x| x.0);
            if let Some(rec) = rec {
                apply(c, &rec, "", &mut fx)?;
            }
        }
    }
    // Up next elsewhere holding some of them: they go in, in their places there.
    let (items, _) = queue_record(c)?;
    if items.iter().any(|(f, _)| *f == feed) {
        let local = local_queue(c)?;
        let merged = merge_in(&local, &items, |r| {
            r.0 == feed && episode_id(c, r).ok().flatten().is_some_and(|id| ids.contains(&id) && !played(c, id))
        });
        if merged != local {
            let mut want = Vec::new();
            for r in &merged {
                want.extend(episode_id(c, r)?);
            }
            set_queue(c, &want)?;
        }
    }
    if let Some(r) = get_value(c, DECK)?.and_then(|d| d.get("episode").and_then(as_ref)) {
        if r.0 == feed {
            if let Some(id) = episode_id(c, &r)?.filter(|id| ids.contains(id)) {
                set_state(c, "deck.episode", &id.to_string())?;
            }
        }
    }
    Ok(())
}

// ---------- the mirror of another PC's shelf ----------

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CatFile {
    pub id: i64,
    pub idx: i64,
    pub title: String,
    pub duration: f64,
    pub size: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CatChapter {
    pub file_idx: i64,
    pub start: f64,
    pub title: String,
}

/// A book as the PC its files are on describes it to the others.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CatBook {
    pub id: i64,
    pub source: String,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub edition: Option<String>,
    pub thread: Option<String>,
    pub year: Option<i32>,
    pub work: String,
    pub duration: f64,
    pub added_at: i64,
    pub mtime: i64,
    pub hidden_reason: Option<String>,
    pub has_cover: bool,
    pub loudness: Option<f64>,
    pub files: Vec<CatFile>,
    pub chapters: Vec<CatChapter>,
}

#[derive(Default, Debug)]
pub struct MirrorReport {
    pub added: usize,
    pub removed: usize,
    /// Copies kept here that no longer match a file there: to delete.
    pub stale: Vec<String>,
}

/// Paths of copies kept here start with this until a copy is made.
pub const PEER_PATH: &str = "peer:";

impl Db {
    // ---------- the record store ----------

    pub fn sync_get(&self, key: &str) -> Option<Rec> {
        let c = self.conn();
        c.query_row("SELECT key, scope, value, hlc, seq, via FROM sync WHERE key = ?1", [key], rec_row).optional().ok().flatten().map(|x| x.0)
    }

    /// Every record whose key starts with `prefix` (the PCs, say).
    pub fn sync_prefix(&self, prefix: &str) -> Vec<Rec> {
        let c = self.conn();
        let hi = format!("{prefix}\u{10ffff}");
        let Ok(mut st) = c.prepare("SELECT key, scope, value, hlc, seq, via FROM sync WHERE key >= ?1 AND key < ?2") else { return Vec::new() };
        st.query_map(params![prefix, hi], rec_row).map(|rows| rows.flatten().map(|x| x.0).collect()).unwrap_or_default()
    }

    /// Names this PC's log of records; a new one is made whenever the log starts again
    /// from nothing, so the others know to ask for all of it.
    pub fn sync_epoch(&self) -> String {
        if let Some(e) = self.state("sync.epoch") {
            return e;
        }
        let e = random_uid();
        self.set_state("sync.epoch", Some(&e));
        e
    }

    pub fn sync_seq(&self) -> i64 {
        self.conn().query_row("SELECT COALESCE(MAX(seq), 0) FROM sync", [], |r| r.get(0)).unwrap_or(0)
    }

    /// Records that arrived after `since`, oldest first, leaving out those that came
    /// from `skip`. Returns them, the last place looked at, and whether there are more.
    pub fn sync_since(&self, since: i64, limit: i64, skip: Option<&str>) -> Result<(Vec<Rec>, i64, bool)> {
        let c = self.conn();
        let rows: Vec<(Rec, i64, Option<String>)> = c
            .prepare("SELECT key, scope, value, hlc, seq, via FROM sync WHERE seq > ?1 ORDER BY seq LIMIT ?2")?
            .query_map(params![since, limit], rec_row)?
            .collect::<Result<_, _>>()?;
        let more = rows.len() as i64 == limit;
        let last = rows.last().map(|r| r.1).unwrap_or(since);
        let recs = rows.into_iter().filter(|(_, _, via)| skip.is_none() || via.as_deref() != skip).map(|r| r.0).collect();
        Ok((recs, last, more))
    }

    pub fn sync_cursor(&self, peer: &str) -> (i64, i64) {
        self.conn().query_row("SELECT recv, sent FROM sync_cursor WHERE peer = ?1", [peer], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0))
    }

    pub fn set_sync_cursor(&self, peer: &str, recv: Option<i64>, sent: Option<i64>) {
        let _ = self.conn().execute(
            "INSERT INTO sync_cursor(peer, recv, sent) VALUES (?1, COALESCE(?2, 0), COALESCE(?3, 0))
             ON CONFLICT(peer) DO UPDATE SET recv = COALESCE(?2, recv), sent = COALESCE(?3, sent)",
            params![peer, recv, sent],
        );
    }

    /// Makes records of changes made here, stamping each with `stamp()`. A change to
    /// the value already recorded is left out. Returns how many were recorded.
    pub fn sync_record(&self, changes: Vec<Change>, stamp: &mut dyn FnMut() -> String) -> Result<usize> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let mut seq: i64 = tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM sync", [], |r| r.get(0))?;
        let mut n = 0;
        {
            let mut get = tx.prepare("SELECT value FROM sync WHERE key = ?1")?;
            let mut put = tx.prepare(
                "INSERT INTO sync(key, scope, value, hlc, seq, via) VALUES (?1, ?2, ?3, ?4, ?5, NULL)
                 ON CONFLICT(key) DO UPDATE SET scope = excluded.scope, value = excluded.value, hlc = excluded.hlc, seq = excluded.seq, via = NULL",
            )?;
            for ch in changes {
                let value = serde_json::to_string(&ch.value)?;
                let old: Option<String> = get.query_row([&ch.key], |r| r.get(0)).optional()?;
                if old.as_deref() == Some(value.as_str()) {
                    continue;
                }
                seq += 1;
                put.execute(params![ch.key, ch.scope, value, stamp(), seq])?;
                n += 1;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// The changes worth recording for `what`, read from the library as it is now.
    pub fn sync_changes(&self, what: What, me: &str) -> Result<Vec<Change>> {
        let c = self.conn();
        let c = &*c;
        Ok(match what {
            What::Podcast(id) => podcast_change(c, id)?.into_iter().collect(),
            What::PodcastGone(feed) => vec![Change { key: pod_key(&feed), scope: feed_scope(&feed), value: json!({ "on": false }) }],
            What::Episodes(ids) => {
                let mut v = Vec::new();
                for id in ids {
                    v.extend(episode_change(c, id)?);
                }
                v
            }
            What::Dismissed(ids) => {
                let mut v = Vec::new();
                for id in ids {
                    v.extend(dismissed_change(c, id)?);
                }
                v
            }
            What::Queue => vec![queue_change(c)?],
            What::Deck => vec![deck_change(c, me)?],
            What::Stats => vec![stats_change(c, me)?],
            What::Book(id) => book_change(c, id, me)?.into_iter().collect(),
            What::BookOptions(id) => book_options_change(c, id, me)?.into_iter().collect(),
            What::Bookmark(id) => bookmark_change(c, id, me)?.into_iter().collect(),
            What::BookmarkGone { uid, book } => vec![Change {
                key: bm_key(&uid),
                scope: book_scope(&book),
                value: json!({ "book": book, "deleted": true }),
            }],
            What::Everything => everything(c, me)?,
            What::OwnBooks => own_books(c, me)?,
        })
    }

    /// A bookmark's uid and its book's name, before it is deleted.
    pub fn bookmark_ident(&self, id: i64, me: &str) -> Option<(String, String)> {
        let c = self.conn();
        let (book, uid): (i64, Option<String>) = c.query_row("SELECT book_id, uid FROM bookmarks WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
        Some((uid?, book_ref(&c, book, me).ok()??))
    }

    /// Records from another PC (`via`), laid onto this library: each one newer than
    /// what is here replaces it. Returns how many were taken, and what that did.
    pub fn sync_receive(&self, recs: &[Rec], via: &str, me: &str) -> Result<(usize, Effects)> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let mut seq: i64 = tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM sync", [], |r| r.get(0))?;
        let mut fx = Effects::default();
        let mut n = 0;
        for rec in recs {
            let have: Option<String> = tx.query_row("SELECT hlc FROM sync WHERE key = ?1", [&rec.key], |r| r.get(0)).optional()?;
            if have.as_deref().is_some_and(|h| h >= rec.hlc.as_str()) {
                continue;
            }
            seq += 1;
            tx.execute(
                "INSERT INTO sync(key, scope, value, hlc, seq, via) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(key) DO UPDATE SET scope = excluded.scope, value = excluded.value, hlc = excluded.hlc, seq = excluded.seq, via = excluded.via",
                params![rec.key, rec.scope, serde_json::to_string(&rec.value)?, rec.hlc, seq, via],
            )?;
            let mut one = Effects::default();
            apply(&tx, rec, me, &mut one)?;
            fx.merge(one);
            n += 1;
        }
        tx.commit()?;
        Ok((n, fx))
    }

    /// Listening totals from the other PCs, to add to this one's.
    pub fn others_stats(&self, me: &str) -> HashMap<String, f64> {
        let mut out: HashMap<String, f64> = HashMap::new();
        for rec in self.sync_prefix(&format!("stats{SEP}")) {
            if rec.key == stats_key(me) {
                continue;
            }
            if let Some(m) = rec.value.as_object() {
                for (k, v) in m {
                    *out.entry(k.clone()).or_default() += v.as_f64().unwrap_or(0.0);
                }
            }
        }
        out
    }

    /// Episodes (just found in a feed) that no other PC has dealt with: not played,
    /// and not taken out of Up next. The rest aren't put in Up next by a feed check.
    pub fn not_dealt_with(&self, ids: &[i64]) -> Result<Vec<i64>> {
        let c = self.conn();
        let (_, gone) = queue_record(&c)?;
        let gone: HashSet<Ref> = gone.into_iter().map(|g| g.0).collect();
        let mut out = Vec::new();
        for &id in ids {
            if played(&c, id) {
                continue;
            }
            if episode_ref(&c, id)?.is_some_and(|r| gone.contains(&r)) {
                continue;
            }
            out.push(id);
        }
        Ok(out)
    }

    /// Before this PC takes up another's library: a copy of the library as it was goes
    /// to `backup`, then its podcasts, Up next, places in episodes, the player's decks,
    /// listening totals and the shared records go. Its own audiobooks and its place in
    /// them stay (they are its files). Returns the downloads to delete.
    pub fn clear_for_joining(&self, backup: &std::path::Path) -> Result<Vec<String>> {
        let c = self.conn();
        let _ = std::fs::remove_file(backup);
        c.execute("VACUUM INTO ?1", [backup.to_string_lossy()])?;
        let files: Vec<String> = c
            .prepare("SELECT download_path FROM episodes WHERE download_path IS NOT NULL")?
            .query_map([], |r| r.get(0))?
            .filter_map(|r| r.ok())
            .collect();
        c.execute_batch(
            "BEGIN;
             DELETE FROM queue;
             DELETE FROM podcasts;
             DELETE FROM stats;
             DELETE FROM state WHERE key LIKE 'deck.%' OR key LIKE 'sync.%';
             DELETE FROM sync;
             DELETE FROM sync_cursor;
             DELETE FROM books WHERE holder IS NOT NULL;
             COMMIT;",
        )?;
        Ok(files)
    }

    /// When this PC stops being in step with others: the shared records, and the books
    /// mirrored from other PCs, go. Returns the paths of copies kept of those books.
    pub fn clear_sync(&self) -> Result<Vec<String>> {
        let c = self.conn();
        let kept: Vec<String> = c
            .prepare(&format!(
                "SELECT f.path FROM book_files f JOIN books b ON b.id = f.book_id WHERE b.holder IS NOT NULL AND f.path NOT LIKE '{PEER_PATH}%'"
            ))?
            .query_map([], |r| r.get(0))?
            .filter_map(|r| r.ok())
            .collect();
        c.execute_batch(
            "BEGIN;
             DELETE FROM sync;
             DELETE FROM sync_cursor;
             DELETE FROM state WHERE key LIKE 'sync.%';
             DELETE FROM books WHERE holder IS NOT NULL;
             COMMIT;",
        )?;
        Ok(kept)
    }

    // ---------- books on other PCs ----------

    /// This PC's own books, as described to the others.
    pub fn catalog(&self) -> Result<Vec<CatBook>> {
        let c = self.conn();
        let mut books: Vec<CatBook> = c
            .prepare(
                "SELECT id, source, title, author, narrator, series, series_index, edition, thread, year, work, duration,
                   added_at, mtime, CASE WHEN auto_hidden = 1 THEN COALESCE(hidden_reason, 'Kept off the shelf') END,
                   cover IS NOT NULL, loudness
                 FROM books WHERE holder IS NULL AND missing = 0 ORDER BY id",
            )?
            .query_map([], |r| {
                Ok(CatBook {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    title: r.get(2)?,
                    author: r.get(3)?,
                    narrator: r.get(4)?,
                    series: r.get(5)?,
                    series_index: r.get(6)?,
                    edition: r.get(7)?,
                    thread: r.get(8)?,
                    year: r.get(9)?,
                    work: r.get(10)?,
                    duration: r.get(11)?,
                    added_at: r.get(12)?,
                    mtime: r.get(13)?,
                    hidden_reason: r.get(14)?,
                    has_cover: r.get(15)?,
                    loudness: r.get(16)?,
                    files: Vec::new(),
                    chapters: Vec::new(),
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut files: HashMap<i64, Vec<CatFile>> = HashMap::new();
        let mut st = c.prepare(
            "SELECT f.book_id, f.id, f.idx, f.title, f.duration, f.size FROM book_files f JOIN books b ON b.id = f.book_id
             WHERE b.holder IS NULL AND b.missing = 0 ORDER BY f.book_id, f.idx",
        )?;
        for row in st.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, CatFile { id: r.get(1)?, idx: r.get(2)?, title: r.get(3)?, duration: r.get(4)?, size: r.get(5)? }))
        })? {
            let (b, f) = row?;
            files.entry(b).or_default().push(f);
        }
        let mut chapters: HashMap<i64, Vec<CatChapter>> = HashMap::new();
        let mut st = c.prepare(
            "SELECT ch.book_id, ch.file_idx, ch.start, ch.title FROM book_chapters ch JOIN books b ON b.id = ch.book_id
             WHERE b.holder IS NULL AND b.missing = 0 ORDER BY ch.book_id, ch.idx",
        )?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, CatChapter { file_idx: r.get(1)?, start: r.get(2)?, title: r.get(3)? })))? {
            let (b, ch) = row?;
            chapters.entry(b).or_default().push(ch);
        }
        for b in books.iter_mut() {
            b.files = files.remove(&b.id).unwrap_or_default();
            b.chapters = chapters.remove(&b.id).unwrap_or_default();
        }
        Ok(books)
    }

    /// Brings the mirror of another PC's shelf (`holder`, called `name`) in line with
    /// what it describes. Copies kept here stay with their files while those files are
    /// the same there. What is recorded about a book just mirrored is laid onto it.
    pub fn mirror_books(&self, holder: &str, name: &str, me: &str, books: &[CatBook]) -> Result<(MirrorReport, Effects)> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let mut report = MirrorReport::default();
        let mut fx = Effects::default();
        let existing: HashMap<i64, i64> = tx
            .prepare("SELECT holder_id, id FROM books WHERE holder = ?1")?
            .query_map([holder], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut seen: HashSet<i64> = HashSet::new();
        for cb in books {
            seen.insert(cb.id);
            let (id, new) = match existing.get(&cb.id) {
                Some(id) => (*id, false),
                None => {
                    tx.execute(
                        "INSERT INTO books(key, title, folder, added_at, holder, holder_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![format!("p:{holder}:{}", cb.id), cb.title, name, cb.added_at, holder, cb.id],
                    )?;
                    report.added += 1;
                    (tx.last_insert_rowid(), true)
                }
            };
            tx.execute(
                "UPDATE books SET source = ?2, title = ?3, author = ?4, narrator = ?5, series = ?6, series_index = ?7, edition = ?8,
                   folder = ?9, cover = ?10, duration = ?11, mtime = ?12, auto_hidden = ?13, hidden_reason = ?14, thread = ?15,
                   year = ?16, work = ?17, loudness = ?18, missing = 0 WHERE id = ?1",
                params![
                    id,
                    cb.source,
                    cb.title,
                    cb.author,
                    cb.narrator,
                    cb.series,
                    cb.series_index,
                    cb.edition,
                    name,
                    cb.has_cover.then_some("peer"),
                    cb.duration,
                    cb.mtime,
                    cb.hidden_reason.is_some(),
                    cb.hidden_reason,
                    cb.thread,
                    cb.year,
                    cb.work,
                    cb.loudness,
                ],
            )?;
            let mut old: HashMap<i64, (i64, String, i64)> = tx
                .prepare("SELECT remote_id, id, path, size FROM book_files WHERE book_id = ?1")?
                .query_map([id], |r| Ok((r.get::<_, Option<i64>>(0)?.unwrap_or(-1), (r.get(1)?, r.get(2)?, r.get(3)?))))?
                .collect::<Result<_, _>>()?;
            for f in &cb.files {
                match old.remove(&f.id) {
                    Some((fid, path, size)) => {
                        let stale = size != f.size && !path.starts_with(PEER_PATH);
                        if stale {
                            report.stale.push(path);
                        }
                        tx.execute(
                            "UPDATE book_files SET idx = ?2, title = ?3, duration = ?4, size = ?5,
                               path = CASE WHEN ?6 THEN ?7 ELSE path END WHERE id = ?1",
                            params![fid, f.idx, f.title, f.duration, f.size, stale, format!("{PEER_PATH}{}", f.id)],
                        )?;
                        if size != f.size {
                            tx.execute("DELETE FROM book_analysis WHERE file_id = ?1", [fid])?;
                        }
                    }
                    None => {
                        tx.execute(
                            "INSERT INTO book_files(book_id, idx, path, size, mtime, duration, title, remote_id) VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7)",
                            params![id, f.idx, format!("{PEER_PATH}{}", f.id), f.size, f.duration, f.title, f.id],
                        )?;
                    }
                }
            }
            for (_, (fid, path, _)) in old {
                if !path.starts_with(PEER_PATH) {
                    report.stale.push(path);
                }
                tx.execute("DELETE FROM book_files WHERE id = ?1", [fid])?;
            }
            tx.execute("DELETE FROM book_chapters WHERE book_id = ?1", [id])?;
            {
                let mut st = tx.prepare("INSERT INTO book_chapters(book_id, idx, file_idx, start, title) VALUES (?1, ?2, ?3, ?4, ?5)")?;
                for (i, ch) in cb.chapters.iter().enumerate() {
                    st.execute(params![id, i as i64, ch.file_idx, ch.start, ch.title])?;
                }
            }
            if new {
                apply_scope(&tx, &format!("b{SEP}{holder}:{}", cb.id), me, &mut fx)?;
            }
        }
        for (hid, id) in existing {
            if seen.contains(&hid) {
                continue;
            }
            let kept: Vec<String> = tx
                .prepare(&format!("SELECT path FROM book_files WHERE book_id = ?1 AND path NOT LIKE '{PEER_PATH}%'"))?
                .query_map([id], |r| r.get(0))?
                .filter_map(|r| r.ok())
                .collect();
            report.stale.extend(kept);
            tx.execute("DELETE FROM books WHERE id = ?1", [id])?;
            report.removed += 1;
        }
        tx.commit()?;
        fx.books = true;
        Ok((report, fx))
    }

    /// The PC a book's files are on, and its id there, if not this PC.
    pub fn book_holder(&self, id: i64) -> Option<(String, i64)> {
        self.conn()
            .query_row("SELECT holder, holder_id FROM books WHERE id = ?1 AND holder IS NOT NULL", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .ok()
            .flatten()
    }

    /// A file of a book on another PC that isn't kept here: that PC, and the file's id there.
    pub fn peer_file(&self, file_id: i64) -> Option<(String, i64)> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT b.holder, f.remote_id FROM book_files f JOIN books b ON b.id = f.book_id
                     WHERE f.id = ?1 AND b.holder IS NOT NULL AND f.path LIKE '{PEER_PATH}%'"
                ),
                [file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// The path of a file of one of this PC's own books (never a copy kept from another).
    pub fn own_book_file(&self, file_id: i64) -> Option<String> {
        self.conn()
            .query_row(
                "SELECT f.path FROM book_files f JOIN books b ON b.id = f.book_id WHERE f.id = ?1 AND b.holder IS NULL AND b.missing = 0",
                [file_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Whether a book is one of this PC's own (for answering other PCs about it).
    pub fn own_book(&self, id: i64) -> bool {
        self.conn().query_row("SELECT 1 FROM books WHERE id = ?1 AND holder IS NULL", [id], |_| Ok(())).is_ok()
    }

    /// Each file of a book from another PC: (file id here, its id there, path here, size, duration).
    pub fn mirrored_files(&self, book_id: i64) -> Vec<(i64, i64, String, i64, f64)> {
        let c = self.conn();
        let Ok(mut st) = c.prepare(
            "SELECT f.id, f.remote_id, f.path, f.size, f.duration FROM book_files f JOIN books b ON b.id = f.book_id
             WHERE f.book_id = ?1 AND b.holder IS NOT NULL ORDER BY f.idx",
        ) else {
            return Vec::new();
        };
        st.query_map([book_id], |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0), r.get(2)?, r.get(3)?, r.get(4)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn set_book_file_path(&self, file_id: i64, path: &str) -> Result<()> {
        self.conn().execute("UPDATE book_files SET path = ?2 WHERE id = ?1", params![file_id, path])?;
        Ok(())
    }

    /// Books from another PC with a copy (whole or in part) kept here.
    pub fn kept_books(&self) -> Vec<(i64, i64)> {
        let c = self.conn();
        let Ok(mut st) = c.prepare(&format!(
            "SELECT f.book_id, SUM(f.size) FROM book_files f JOIN books b ON b.id = f.book_id
             WHERE b.holder IS NOT NULL AND f.path NOT LIKE '{PEER_PATH}%' GROUP BY f.book_id"
        )) else {
            return Vec::new();
        };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{FeedMeta, NewEpisode};

    fn ep(guid: &str, date: i64) -> NewEpisode {
        NewEpisode { guid: guid.into(), title: guid.into(), pub_date: date, url: format!("https://x/{guid}.mp3"), ..Default::default() }
    }

    fn library(feed: &str, guids: &[&str]) -> (Db, i64) {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (id, _) = db.add_podcast(feed, "Show").unwrap();
        let items: Vec<NewEpisode> = guids.iter().enumerate().map(|(i, g)| ep(g, 1000 + i as i64)).collect();
        db.store_feed(id, &FeedMeta::default(), None, None, &items).unwrap();
        (db, id)
    }

    fn stamp_from(start: u64) -> impl FnMut() -> String {
        let mut n = start;
        move || {
            n += 1;
            format!("{n:012x}.0000.a")
        }
    }

    fn id_of(db: &Db, guid: &str) -> i64 {
        db.conn().query_row("SELECT id FROM episodes WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
    }

    #[test]
    fn places_and_up_next_cross_over() {
        let feed = "https://example.com/feed";
        let (a, _) = library(feed, &["e1", "e2", "e3"]);
        let mut stamp = stamp_from(100);
        // On A: halfway through e2, e1 played, e3 then e2 in Up next.
        a.save_progress(id_of(&a, "e2"), 600.0, Some(1200.0)).unwrap();
        a.set_played(id_of(&a, "e1"), true).unwrap();
        a.set_queue(&[id_of(&a, "e3"), id_of(&a, "e2")]).unwrap();
        a.sync_record(a.sync_changes(What::Everything, "a").unwrap(), &mut stamp).unwrap();
        let (recs, _, _) = a.sync_since(0, 1000, None).unwrap();

        // B has never heard of the podcast: subscribing comes first, then the feed.
        let b = Db::open(std::path::Path::new(":memory:")).unwrap();
        let (_, fx) = b.sync_receive(&recs, "a", "b").unwrap();
        assert_eq!(fx.refresh.len(), 1);
        let items: Vec<NewEpisode> = ["e1", "e2", "e3"].iter().enumerate().map(|(i, g)| ep(g, 1000 + i as i64)).collect();
        b.store_feed(fx.refresh[0], &FeedMeta::default(), None, None, &items).unwrap();
        let e2 = b.episode(id_of(&b, "e2")).unwrap().unwrap();
        assert_eq!(e2.position, 600.0);
        assert!(b.episode(id_of(&b, "e1")).unwrap().unwrap().played);
        assert_eq!(b.queue_ids().unwrap(), vec![id_of(&b, "e3"), id_of(&b, "e2")]);

        // B listens on, later: A takes it. An older record changes nothing.
        b.save_progress(id_of(&b, "e2"), 900.0, None).unwrap();
        let mut later = stamp_from(500);
        b.sync_record(b.sync_changes(What::Episodes(vec![id_of(&b, "e2")]), "b").unwrap(), &mut later).unwrap();
        let (from_b, _, _) = b.sync_since(0, 1000, Some("a")).unwrap();
        assert_eq!(from_b.len(), 1, "only what B made itself goes back to A");
        let (n, fx) = a.sync_receive(&from_b, "b", "a").unwrap();
        assert_eq!(n, 1);
        assert_eq!(fx.progress.len(), 1);
        assert_eq!(a.episode(id_of(&a, "e2")).unwrap().unwrap().position, 900.0);
        let (n, _) = a.sync_receive(&recs, "b", "a").unwrap();
        assert_eq!(n, 0);
        assert_eq!(a.episode(id_of(&a, "e2")).unwrap().unwrap().position, 900.0);
    }

    #[test]
    fn up_next_keeps_what_isnt_here_yet_and_remembers_what_left() {
        let feed = "https://example.com/feed";
        let (a, pa) = library(feed, &["e1", "e2"]);
        let (b, pb) = library(feed, &["e1", "e2"]);
        let mut stamp = stamp_from(100);
        // A finds e3 first and puts it in Up next.
        a.store_feed(pa, &FeedMeta::default(), None, None, &[ep("e1", 1000), ep("e2", 1001), ep("e3", 1002)]).unwrap();
        a.set_queue(&[id_of(&a, "e1"), id_of(&a, "e3")]).unwrap();
        a.sync_record(a.sync_changes(What::Queue, "a").unwrap(), &mut stamp).unwrap();
        b.sync_receive(&a.sync_since(0, 100, None).unwrap().0, "a", "b").unwrap();
        assert_eq!(b.queue_ids().unwrap(), vec![id_of(&b, "e1")]);
        // B changes Up next before it has seen e3: e3 keeps its place in what B records.
        b.queue_put(id_of(&b, "e2"), false).unwrap();
        let mut later = stamp_from(200);
        b.sync_record(b.sync_changes(What::Queue, "b").unwrap(), &mut later).unwrap();
        let q = b.sync_get(QUEUE).unwrap().value;
        let items: Vec<Ref> = q["items"].as_array().unwrap().iter().filter_map(as_ref).collect();
        assert_eq!(items.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), vec!["e1", "e3", "e2"]);
        // B's feed check finds e3: it goes where it was.
        b.store_feed(pb, &FeedMeta::default(), None, None, &[ep("e1", 1000), ep("e2", 1001), ep("e3", 1002)]).unwrap();
        assert_eq!(b.queue_ids().unwrap(), vec![id_of(&b, "e1"), id_of(&b, "e3"), id_of(&b, "e2")]);
        // B takes e1 out of Up next: a feed check on another PC mustn't put it back.
        b.queue_remove(id_of(&b, "e1")).unwrap();
        b.sync_record(b.sync_changes(What::Queue, "b").unwrap(), &mut later).unwrap();
        a.sync_receive(&b.sync_since(0, 100, Some("a")).unwrap().0, "b", "a").unwrap();
        assert_eq!(a.not_dealt_with(&[id_of(&a, "e1"), id_of(&a, "e2")]).unwrap(), vec![id_of(&a, "e2")]);
    }

    #[test]
    fn a_shelf_on_another_pc_is_mirrored_with_its_places() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let book = CatBook {
            id: 7,
            source: "files".into(),
            title: "Book".into(),
            duration: 200.0,
            files: vec![
                CatFile { id: 70, idx: 0, title: "one".into(), duration: 100.0, size: 10 },
                CatFile { id: 71, idx: 1, title: "two".into(), duration: 100.0, size: 10 },
            ],
            chapters: vec![CatChapter { file_idx: 0, start: 0.0, title: "One".into() }],
            ..Default::default()
        };
        // A place in it arrives before the shelf does.
        let rec = Rec {
            key: bk_key("hostpc:7"),
            scope: book_scope("hostpc:7"),
            value: json!({ "position": 130.0, "file": 71, "offset": 30.0, "finished": false, "at": 5 }),
            hlc: "000000000010.0000.hostpc".into(),
        };
        db.sync_receive(&[rec], "hostpc", "me").unwrap();
        let (r, _) = db.mirror_books("hostpc", "DESKTOP", "me", &[book.clone()]).unwrap();
        assert_eq!(r.added, 1);
        let b = &db.books().unwrap()[0];
        assert_eq!(b.position, 130.0);
        assert_eq!(b.folder, "DESKTOP");
        let id = b.id;
        // Its place, recorded here, names the file by its id there.
        let ch = db.sync_changes(What::Book(id), "me").unwrap();
        assert_eq!(ch[0].key, bk_key("hostpc:7"));
        assert_eq!(ch[0].value["file"], json!(71));
        // A copy is kept of one file; the shelf there changes that file: the copy goes.
        let files = db.mirrored_files(id);
        db.set_book_file_path(files[0].0, "C:\\kept\\f70.mp3").unwrap();
        assert!(db.peer_file(files[0].0).is_none());
        let mut changed = book.clone();
        changed.files[0].size = 11;
        let (r, _) = db.mirror_books("hostpc", "DESKTOP", "me", &[changed]).unwrap();
        assert_eq!(r.stale, vec!["C:\\kept\\f70.mp3".to_string()]);
        assert!(db.peer_file(files[0].0).is_some());
        // The book goes from there: it goes here too.
        let (r, _) = db.mirror_books("hostpc", "DESKTOP", "me", &[]).unwrap();
        assert_eq!(r.removed, 1);
        assert!(db.books().unwrap().is_empty());
    }
}
