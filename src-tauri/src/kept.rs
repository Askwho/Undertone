//! Copies kept on this PC of episodes and books from another PC's library.
//!
//! A PC using another PC's library streams everything from it, which stops when that PC
//! is off or out of reach. Keeping an episode or a book copies its files here, with what
//! the player needs to start it without asking (its details, chapters, pauses and
//! pictures). The player then always plays the copy here, and while the other PC can't be
//! reached the library commands are answered from what is kept: the kept books and
//! episodes are the whole library until it answers again. Places reached meanwhile are
//! held (`Remote::hold`) and sent when it does, as any place that couldn't be sent is.
//!
//! Each PC whose library is used gets its own folder, named after it, under `kept`:
//! `kept.json` (what is kept, with the details last seen), `e{id}.{ext}` for an episode,
//! `f{fileId}.{ext}` for a file of a book, `a{mediaId}.json` for its pauses, and
//! `t{podcastId}.jpg`, `b{bookId}.jpg`, `b{bookId}-big.jpg` for pictures.

use crate::{err, App, R};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    episodes: BTreeMap<i64, KeptEpisode>,
    #[serde(default)]
    books: BTreeMap<i64, KeptBook>,
    /// The podcasts of the kept episodes, as last seen.
    #[serde(default)]
    podcasts: BTreeMap<i64, Value>,
    /// Up next as last seen (episode ids), to order the kept episodes the same way.
    #[serde(default)]
    queue: Vec<i64>,
    /// What was in the player last, as last seen.
    #[serde(default)]
    resume: Option<Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct KeptEpisode {
    episode: Value,
    file: String,
    size: u64,
    #[serde(default)]
    chapters: Value,
    kept_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct KeptBook {
    detail: Value,
    /// Each file of the book (by its id) and its name here.
    files: BTreeMap<i64, String>,
    size: u64,
    kept_at: i64,
}

struct Shelf {
    dir: PathBuf,
    m: Manifest,
}

pub struct Kept {
    root: PathBuf,
    shelf: Mutex<Option<Shelf>>,
    /// One copy is made at a time.
    turn: tokio::sync::Mutex<()>,
    /// Copies asked for and not finished ("e12", "b3"), and how far along each is.
    busy: Mutex<BTreeMap<String, f64>>,
    /// Copies called off while being made.
    cancelled: Mutex<HashSet<String>>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeptList {
    pub episodes: Vec<i64>,
    pub books: Vec<i64>,
    /// Copies being made, and how far along (0 to 1).
    pub busy: BTreeMap<String, f64>,
    pub bytes: u64,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A folder name for a PC's name.
fn folder_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if s.is_empty() {
        "library".into()
    } else {
        s
    }
}

fn read_manifest(dir: &Path) -> Manifest {
    std::fs::read_to_string(dir.join("kept.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_manifest(dir: &Path, m: &Manifest) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join("kept.json.tmp");
    if let Ok(s) = serde_json::to_string(m) {
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("kept.json"));
        }
    }
}

fn id_of(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

impl Kept {
    pub fn new(local_dir: &Path) -> Kept {
        Kept {
            root: local_dir.join("kept"),
            shelf: Mutex::new(None),
            turn: tokio::sync::Mutex::new(()),
            busy: Mutex::new(BTreeMap::new()),
            cancelled: Mutex::new(HashSet::new()),
        }
    }

    /// Works on what is kept from the library in use; None when it is this PC's own.
    fn with<T>(&self, st: &App, f: impl FnOnce(&Path, &mut Manifest) -> T) -> Option<T> {
        let link = st.remote.link()?;
        let dir = self.root.join(folder_name(&link.name));
        let mut g = self.shelf.lock().unwrap();
        if g.as_ref().map(|s| &s.dir) != Some(&dir) {
            let m = read_manifest(&dir);
            *g = Some(Shelf { dir, m });
        }
        let s = g.as_mut().unwrap();
        Some(f(&s.dir, &mut s.m))
    }

    /// The kept file for `media://{id}`: an episode, or (negative) a file of a book.
    pub fn media_file(&self, st: &App, id: i64) -> Option<PathBuf> {
        self.with(st, |dir, m| {
            let name = if id > 0 {
                m.episodes.get(&id).map(|e| e.file.clone())
            } else {
                m.books.values().find_map(|b| b.files.get(&-id).cloned())
            };
            name.map(|n| dir.join(n)).filter(|p| p.exists())
        })
        .flatten()
    }

    /// The kept picture for `thumb://{path}`: a podcast's (`12`) or a book's (`b12`).
    pub fn picture(&self, st: &App, path: &str, big: bool) -> Option<PathBuf> {
        self.with(st, |dir, m| {
            let p = if let Some(b) = path.strip_prefix('b') {
                let id: i64 = b.parse().ok()?;
                if !m.books.contains_key(&id) {
                    return None;
                }
                let large = dir.join(format!("b{id}-big.jpg"));
                if big && large.exists() {
                    large
                } else {
                    dir.join(format!("b{id}.jpg"))
                }
            } else {
                let id: i64 = path.parse().ok()?;
                if !m.podcasts.contains_key(&id) {
                    return None;
                }
                dir.join(format!("t{id}.jpg"))
            };
            p.exists().then_some(p)
        })
        .flatten()
    }

    pub fn list(&self, st: &App) -> KeptList {
        let mut out = self
            .with(st, |_, m| KeptList {
                episodes: m.episodes.keys().copied().collect(),
                books: m.books.keys().copied().collect(),
                busy: BTreeMap::new(),
                bytes: m.episodes.values().map(|e| e.size).sum::<u64>() + m.books.values().map(|b| b.size).sum::<u64>(),
            })
            .unwrap_or_default();
        if st.remote.link().is_some() {
            out.busy = self.busy.lock().unwrap().clone();
        }
        out
    }

    // ---------- keeping what the library says up to date ----------

    /// Takes in an answer from the library in use, to keep the kept copies' details as
    /// they are there.
    pub fn observe(&self, app: &AppHandle, st: &App, cmd: &str, a: &Value, v: &Value) {
        let mut dropped = None;
        self.with(st, |dir, m| {
            if m.episodes.is_empty() && m.books.is_empty() && !matches!(cmd, "get_queue" | "resume_state") {
                return;
            }
            let mut changed = false;
            let mut episode = |m: &mut Manifest, row: &Value| {
                if let Some(e) = id_of(row, "id").and_then(|id| m.episodes.get_mut(&id)) {
                    if e.episode != *row {
                        e.episode = row.clone();
                        changed = true;
                    }
                }
            };
            match cmd {
                "get_episode" => episode(m, v),
                "latest_episodes" | "podcast_episodes" | "inbox" | "in_progress" | "history" => {
                    for row in v.as_array().into_iter().flatten() {
                        episode(m, row);
                    }
                }
                "get_queue" => {
                    for row in v.as_array().into_iter().flatten() {
                        episode(m, row);
                    }
                    let ids: Vec<i64> = v.as_array().into_iter().flatten().filter_map(|r| id_of(r, "id")).collect();
                    if m.queue != ids {
                        m.queue = ids;
                        changed = true;
                    }
                }
                "get_book" => {
                    if let Some(b) = v.pointer("/book/id").and_then(Value::as_i64).and_then(|id| m.books.get_mut(&id)) {
                        let ids = |d: &Value| -> Vec<i64> {
                            d.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(|f| id_of(f, "id")).collect()
                        };
                        // The same files: take it all. Different ones (the book was redone
                        // there): only where you are, as the kept files are the old ones.
                        let next = if ids(&b.detail) == ids(v) {
                            v.clone()
                        } else {
                            let mut d = b.detail.clone();
                            d["book"] = v["book"].clone();
                            d
                        };
                        if b.detail != next {
                            b.detail = next;
                            changed = true;
                        }
                    }
                }
                "list_books" => {
                    for row in v.as_array().into_iter().flatten() {
                        if let Some(b) = id_of(row, "id").and_then(|id| m.books.get_mut(&id)) {
                            if b.detail["book"] != *row {
                                b.detail["book"] = row.clone();
                                changed = true;
                            }
                        }
                    }
                }
                "list_podcasts" => {
                    for row in v.as_array().into_iter().flatten() {
                        if let Some(p) = id_of(row, "id").and_then(|id| m.podcasts.get_mut(&id)) {
                            if p != row {
                                *p = row.clone();
                                changed = true;
                            }
                        }
                    }
                }
                "resume_state" => {
                    if m.resume.as_ref() != Some(v) {
                        m.resume = Some(v.clone());
                        changed = true;
                    }
                }
                "set_deck" => changed = note_deck(m, a),
                "episode_chapters" => {
                    if let Some(e) = id_of(a, "episodeId").and_then(|id| m.episodes.get_mut(&id)) {
                        if e.chapters != *v {
                            e.chapters = v.clone();
                            changed = true;
                        }
                    }
                }
                "get_analysis" => {
                    let id = id_of(a, "episodeId").unwrap_or(0);
                    let kept = if id > 0 { m.episodes.contains_key(&id) } else { m.books.values().any(|b| b.files.contains_key(&-id)) };
                    if kept && id_of(a, "from") == Some(0) && v.get("state").and_then(Value::as_str) == Some("done") {
                        let file = dir.join(format!("a{id}.json"));
                        if !file.exists() {
                            let _ = std::fs::write(file, v.to_string());
                        }
                    }
                }
                // The library has taken a place saved from here: the kept copy's details
                // follow, or a start while away would open it where it was when it was
                // last looked up, an hour's listening ago. (A kept episode is finished
                // with once played, as a download is.)
                "save_progress" | "set_played" | "save_book_progress" | "set_book_finished" => {
                    let (noted, done) = note_place(m, cmd, a);
                    changed = noted;
                    dropped = done;
                }
                _ => {}
            }
            if changed {
                write_manifest(dir, m);
            }
        });
        if let Some(id) = dropped {
            self.remove(app, st, "episode", id);
        }
    }

    // ---------- answering while the other PC can't be reached ----------

    /// Answers a library command from what is kept, for when the PC whose library this
    /// is can't be reached. Places and the like are held to send later.
    pub fn offline(&self, app: &AppHandle, st: &App, cmd: &str, a: &Value) -> Option<R<Value>> {
        let name = st.remote.link()?.name;
        let away = || Err(format!("{name} can't be reached, so only what's kept on this PC is here for now."));
        let mut dropped = None;
        let answer = self.with(st, |dir, m| -> R<Value> {
            let episodes = |m: &Manifest| -> Vec<Value> { m.episodes.values().map(|e| e.episode.clone()).collect() };
            let by_date = |mut v: Vec<Value>| {
                v.sort_by(|x, y| num(y, "pubDate").total_cmp(&num(x, "pubDate")));
                v
            };
            let page = |v: Vec<Value>| -> Value {
                let offset = id_of(a, "offset").unwrap_or(0).max(0) as usize;
                let limit = id_of(a, "limit").unwrap_or(i64::MAX).max(0) as usize;
                Value::Array(v.into_iter().skip(offset).take(limit).collect())
            };
            let queued = |m: &Manifest| -> Vec<Value> {
                let rank = |id: i64| m.queue.iter().position(|q| *q == id).unwrap_or(usize::MAX);
                let mut v: Vec<&KeptEpisode> = m.episodes.values().filter(|e| !flag(&e.episode, "played")).collect();
                v.sort_by_key(|e| (rank(id_of(&e.episode, "id").unwrap_or(0)), e.kept_at));
                v.into_iter().map(|e| e.episode.clone()).collect()
            };
            Ok(match cmd {
                "list_podcasts" => Value::Array(m.podcasts.values().cloned().collect()),
                "get_podcast" => id_of(a, "id").and_then(|id| m.podcasts.get(&id)).cloned().unwrap_or(Value::Null),
                "podcast_episodes" => {
                    let pid = id_of(a, "podcastId");
                    let mut v: Vec<Value> = episodes(m)
                        .into_iter()
                        .filter(|e| id_of(e, "podcastId") == pid && !(flag(a, "unplayedOnly") && flag(e, "played")))
                        .collect();
                    v = by_date(v);
                    if flag(a, "oldestFirst") {
                        v.reverse();
                    }
                    page(v)
                }
                "latest_episodes" => page(by_date(episodes(m))),
                "inbox" => json!([]),
                "inbox_count" => json!(0),
                "in_progress" => Value::Array(
                    episodes(m).into_iter().filter(|e| num(e, "position") > 0.0 && !flag(e, "played")).collect(),
                ),
                "history" => {
                    let mut v: Vec<Value> = episodes(m).into_iter().filter(|e| e.get("lastPlayedAt").is_some_and(|t| !t.is_null())).collect();
                    v.sort_by(|x, y| num(y, "lastPlayedAt").total_cmp(&num(x, "lastPlayedAt")));
                    Value::Array(v)
                }
                "get_episode" => id_of(a, "id").and_then(|id| m.episodes.get(&id)).map(|e| e.episode.clone()).unwrap_or(Value::Null),
                "get_queue" => Value::Array(queued(m)),
                "next_auto" => {
                    let q = queued(m);
                    let after = id_of(a, "after");
                    let at = q.iter().position(|e| id_of(e, "id") == after);
                    let next = match at {
                        Some(i) => q.get(i + 1),
                        None => q.iter().find(|e| id_of(e, "id") != after),
                    };
                    next.cloned().unwrap_or(Value::Null)
                }
                "episode_chapters" => id_of(a, "episodeId")
                    .and_then(|id| m.episodes.get(&id))
                    .map(|e| e.chapters.clone())
                    .filter(|c| c.is_array())
                    .unwrap_or(json!([])),
                "get_analysis" => {
                    let id = id_of(a, "episodeId").unwrap_or(0);
                    let from = id_of(a, "from").unwrap_or(0).max(0) as usize;
                    let saved: Option<Value> =
                        std::fs::read_to_string(dir.join(format!("a{id}.json"))).ok().and_then(|s| serde_json::from_str(&s).ok());
                    match saved {
                        Some(mut snap) => {
                            if let Some(sil) = snap.get("silences").and_then(Value::as_array) {
                                let tail: Vec<Value> = sil.iter().skip(from).cloned().collect();
                                snap["silences"] = Value::Array(tail);
                                snap["from"] = json!(from);
                            }
                            snap
                        }
                        None => json!({
                            "episodeId": id, "state": "none", "upTo": 0.0, "duration": null, "loudness": null,
                            "exact": false, "remux": false, "from": from, "silences": [], "chapters": []
                        }),
                    }
                }
                "active_downloads" => json!([]),
                "list_books" => Value::Array(m.books.values().map(|b| b.detail["book"].clone()).collect()),
                "get_book" => id_of(a, "id").and_then(|id| m.books.get(&id)).map(|b| b.detail.clone()).unwrap_or(Value::Null),
                "next_in_series" => Value::Null,
                "resume_state" => {
                    let r = m.resume.clone().unwrap_or(Value::Null);
                    let episode = id_of(&r, "episodeId").filter(|id| m.episodes.contains_key(id));
                    let book = id_of(&r, "bookId").filter(|id| m.books.contains_key(id));
                    let active = match r.get("active").and_then(Value::as_str) {
                        Some("book") if book.is_some() => Some("book"),
                        _ if episode.is_some() => Some("podcast"),
                        _ if book.is_some() => Some("book"),
                        _ => None,
                    };
                    json!({"active": active, "episodeId": episode, "bookId": book})
                }
                "save_progress" | "set_played" | "save_book_progress" | "set_book_finished" => {
                    let (changed, done) = note_place(m, cmd, a);
                    dropped = done;
                    if changed {
                        write_manifest(dir, m);
                    }
                    st.remote.hold(cmd, a);
                    Value::Null
                }
                "set_deck" => {
                    if note_deck(m, a) {
                        write_manifest(dir, m);
                    }
                    Value::Null
                }
                // Listening time isn't kept while away.
                "add_stats" => Value::Null,
                _ => return away(),
            })
        });
        if let Some(id) = dropped {
            self.remove(app, st, "episode", id);
        }
        answer
    }

    // ---------- making and removing copies ----------

    fn remove(&self, app: &AppHandle, st: &App, kind: &str, id: i64) {
        let key = key_for(kind, id);
        if self.busy.lock().unwrap().contains_key(&key) {
            self.cancelled.lock().unwrap().insert(key);
        }
        let removed = self.with(st, |dir, m| {
            let mut files = Vec::new();
            if kind == "book" {
                let Some(b) = m.books.remove(&id) else { return false };
                for (fid, name) in &b.files {
                    files.push(dir.join(name));
                    files.push(dir.join(format!("a-{fid}.json")));
                }
                files.push(dir.join(format!("b{id}.jpg")));
                files.push(dir.join(format!("b{id}-big.jpg")));
            } else {
                let Some(e) = m.episodes.remove(&id) else { return false };
                files.push(dir.join(&e.file));
                files.push(dir.join(format!("a{id}.json")));
                if let Some(pid) = id_of(&e.episode, "podcastId") {
                    if !m.episodes.values().any(|o| id_of(&o.episode, "podcastId") == Some(pid)) {
                        m.podcasts.remove(&pid);
                        files.push(dir.join(format!("t{pid}.jpg")));
                    }
                }
            }
            for f in files {
                let _ = std::fs::remove_file(f);
            }
            write_manifest(dir, m);
            true
        });
        // And whatever a copy that was called off or failed left behind.
        let busy = self.busy.lock().unwrap().clone();
        self.with(st, |dir, m| sweep(dir, m, &busy));
        if removed == Some(true) {
            log::info!("no longer keeping {kind} {id} on this PC");
        }
        let _ = app.emit("kept-changed", ());
    }
}

/// Notes what went into the player (`set_deck`), so a start while away opens it again.
fn note_deck(m: &mut Manifest, a: &Value) -> bool {
    let Some(id) = id_of(a, "id") else { return false };
    let kind = a.get("kind").and_then(Value::as_str).unwrap_or("");
    let mut r = m.resume.clone().filter(Value::is_object).unwrap_or_else(|| json!({}));
    match kind {
        "podcast" => r["episodeId"] = json!(id),
        "book" => r["bookId"] = json!(id),
        _ => return false,
    }
    r["active"] = json!(kind);
    let changed = m.resume.as_ref() != Some(&r);
    m.resume = Some(r);
    changed
}

/// Notes a place saved, or something finished, on the details of the kept copy it is
/// about: whether it went to the library just now or is being held for it. Returns
/// whether anything kept changed, and the kept episode that is now played (to remove).
fn note_place(m: &mut Manifest, cmd: &str, a: &Value) -> (bool, Option<i64>) {
    match cmd {
        "save_progress" | "set_played" => {
            let id = id_of(a, "episodeId").unwrap_or(0);
            let Some(e) = m.episodes.get_mut(&id) else { return (false, None) };
            let ep = &mut e.episode;
            let mut done = None;
            if cmd == "save_progress" {
                ep["position"] = a["position"].clone();
                if ep.get("duration").is_none_or(Value::is_null) {
                    ep["duration"] = a.get("duration").cloned().unwrap_or(Value::Null);
                }
            } else {
                ep["played"] = json!(flag(a, "played"));
                if flag(a, "played") {
                    done = Some(id);
                }
            }
            ep["lastPlayedAt"] = json!(now_secs());
            (true, done)
        }
        "save_book_progress" | "set_book_finished" => {
            let Some(b) = id_of(a, "bookId").and_then(|id| m.books.get_mut(&id)) else { return (false, None) };
            let book = &mut b.detail["book"];
            if cmd == "save_book_progress" {
                book["position"] = a["position"].clone();
            } else {
                book["finished"] = json!(flag(a, "finished"));
            }
            book["lastPlayedAt"] = json!(now_secs());
            (true, None)
        }
        _ => (false, None),
    }
}

fn key_for(kind: &str, id: i64) -> String {
    format!("{}{id}", if kind == "book" { "b" } else { "e" })
}

/// Copies one file (or a piece at a time, as the player would) from the other PC into
/// `dir`, as `{stem}.{ext}`. A copy cut short carries on from where it stopped.
async fn download(st: &App, key: &str, path: &str, dir: &Path, stem: &str, mut progress: impl FnMut(f64)) -> R<(String, u64)> {
    use tokio::io::AsyncWriteExt;
    let part = dir.join(format!("{stem}.part"));
    let mut pos = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
    let mut out = tokio::fs::OpenOptions::new().create(true).append(true).open(&part).await.map_err(err)?;
    let mut total: Option<u64> = None;
    let mut ext = "mp3";
    let mut tries = 0;
    loop {
        if st.kept.cancelled.lock().unwrap().contains(key) {
            drop(out);
            let _ = tokio::fs::remove_file(&part).await;
            return Err("called off".into());
        }
        if total.is_some_and(|t| pos >= t) {
            break;
        }
        let Some(req) = st.remote.request("media", path, None) else { return Err("not using another PC's library".into()) };
        let resp = req.header("Range", format!("bytes={pos}-")).send().await;
        let resp = match resp {
            Ok(r) if r.status() == reqwest::StatusCode::PARTIAL_CONTENT => r,
            Ok(r) if r.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
                // More here than there: start again.
                drop(out);
                let _ = tokio::fs::remove_file(&part).await;
                if pos == 0 {
                    return Err("that file is empty".into());
                }
                pos = 0;
                out = tokio::fs::OpenOptions::new().create(true).append(true).open(&part).await.map_err(err)?;
                continue;
            }
            Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND || r.status() == reqwest::StatusCode::GONE => {
                return Err(r.text().await.unwrap_or_else(|_| "not found".into()));
            }
            other => {
                tries += 1;
                if tries > 6 {
                    return Err(match other {
                        Ok(r) => format!("the other PC answered {}", r.status()),
                        Err(e) => format!("couldn't reach the other PC: {e}"),
                    });
                }
                tokio::time::sleep(Duration::from_secs(2 * tries)).await;
                continue;
            }
        };
        tries = 0;
        if let Some(t) = resp.headers().get("content-type").and_then(|v| v.to_str().ok()) {
            ext = crate::media::ext_for_type(t);
        }
        let range = resp.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        // "bytes 0-2097151/53412345", or "/*" while it is still arriving there.
        let start = range.strip_prefix("bytes ").and_then(|r| r.split('-').next()).and_then(|s| s.parse::<u64>().ok());
        if start != Some(pos) {
            return Err(format!("the other PC sent the wrong piece ({range})"));
        }
        total = range.rsplit('/').next().and_then(|t| t.parse().ok()).or(total);
        let data = resp.bytes().await.map_err(err)?;
        if data.is_empty() {
            return Err("the other PC sent nothing".into());
        }
        out.write_all(&data).await.map_err(err)?;
        pos += data.len() as u64;
        if let Some(t) = total {
            progress(pos as f64 / t.max(1) as f64);
        }
    }
    out.flush().await.map_err(err)?;
    drop(out);
    let name = format!("{stem}.{ext}");
    tokio::fs::rename(&part, dir.join(&name)).await.map_err(err)?;
    Ok((name, pos))
}

/// Copies a picture from the other PC, if it has one.
async fn picture(st: &App, path: &str, query: Option<&str>, to: PathBuf) {
    if to.exists() {
        return;
    }
    let Some(req) = st.remote.request("thumb", path, query) else { return };
    if let Ok(r) = req.send().await {
        if r.status().is_success() {
            if let Ok(b) = r.bytes().await {
                let _ = tokio::fs::write(to, &b).await;
            }
        }
    }
}

/// Keeps the pauses found in a file, if the other PC has finished finding them; waits
/// up to `wait` for it to finish. (Ones not ready are kept later, when the player asks
/// for them while that PC answers.)
async fn analysis(app: &AppHandle, st: &App, key: &str, dir: &Path, media_id: i64, wait: Duration) {
    let until = Instant::now() + wait;
    loop {
        match st.remote.call(app, "get_analysis", &json!({"episodeId": media_id, "from": 0})).await {
            Ok(v) if v.get("state").and_then(Value::as_str) == Some("done") => {
                let _ = std::fs::write(dir.join(format!("a{media_id}.json")), v.to_string());
                return;
            }
            Ok(v) if v.get("state").and_then(Value::as_str) == Some("running") && Instant::now() < until => {
                if st.kept.cancelled.lock().unwrap().contains(key) {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            _ => return,
        }
    }
}

/// A file copied whole earlier (by a copy that stopped before the end), to use again.
fn already_here(dir: &Path, stem: &str) -> Option<(String, u64)> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_string();
        let (s, ext) = name.split_once('.')?;
        (s == stem && ext != "part" && !ext.ends_with(".tmp")).then(|| (name.clone(), e.metadata().map(|m| m.len()).unwrap_or(0)))
    })
}

/// Removes files of episodes and books that aren't kept (or being copied).
fn sweep(dir: &Path, m: &Manifest, busy: &BTreeMap<String, f64>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut wanted: HashSet<String> = m.episodes.values().map(|e| e.file.clone()).collect();
    wanted.extend(m.books.values().flat_map(|b| b.files.values().cloned()));
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let media = (name.starts_with('e') || name.starts_with('f')) && name[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
        if media && !wanted.contains(&name) && !name.ends_with(".part") && busy.is_empty() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn progress_reporter(app: &AppHandle, key: &str) -> impl FnMut(f64) {
    let app = app.clone();
    let key = key.to_string();
    let mut last = Instant::now() - Duration::from_secs(5);
    move |f: f64| {
        let st = app.state::<Arc<App>>();
        st.kept.busy.lock().unwrap().insert(key.clone(), f);
        if last.elapsed() >= Duration::from_millis(500) || f >= 1.0 {
            last = Instant::now();
            let _ = app.emit("kept-progress", json!({"key": key, "fraction": f}));
        }
    }
}

async fn keep_episode(app: &AppHandle, st: &App, id: i64, key: &str, dir: &Path) -> R<()> {
    let ep = st.remote.call(app, "get_episode", &json!({"id": id})).await?;
    if ep.is_null() {
        return Err("that episode isn't in the library any more".into());
    }
    let pid = id_of(&ep, "podcastId");
    let podcast = match pid {
        Some(p) => st.remote.call(app, "get_podcast", &json!({"id": p})).await.unwrap_or(Value::Null),
        None => Value::Null,
    };
    let mut report = progress_reporter(app, key);
    let (file, size) = download(st, key, &id.to_string(), dir, &format!("e{id}"), &mut report).await?;
    let chapters = st.remote.call(app, "episode_chapters", &json!({"episodeId": id})).await.unwrap_or(json!([]));
    analysis(app, st, key, dir, id, Duration::from_secs(20)).await;
    if let Some(p) = pid {
        picture(st, &p.to_string(), None, dir.join(format!("t{p}.jpg"))).await;
    }
    // The copy is made: the details as they are now (the place may have moved on).
    let ep = st.remote.call(app, "get_episode", &json!({"id": id})).await.unwrap_or(ep);
    let entry = KeptEpisode { episode: ep, file, size, chapters, kept_at: now_secs() };
    st.kept.with(st, |d, m| {
        m.episodes.insert(id, entry);
        if let Some(p) = pid.filter(|_| !podcast.is_null()) {
            m.podcasts.insert(p, podcast);
        }
        write_manifest(d, m);
    });
    Ok(())
}

async fn keep_book(app: &AppHandle, st: &App, id: i64, key: &str, dir: &Path) -> R<()> {
    let detail = st.remote.call(app, "get_book", &json!({"id": id})).await?;
    if detail.is_null() {
        return Err("that book isn't in the library any more".into());
    }
    let files: Vec<(i64, f64)> = detail
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| Some((id_of(f, "id")?, num(f, "duration").max(1.0))))
        .collect();
    if files.is_empty() {
        return Err("that book has no files".into());
    }
    let whole: f64 = files.iter().map(|(_, d)| d).sum();
    let mut report = progress_reporter(app, key);
    let mut names = BTreeMap::new();
    let mut size = 0;
    let mut before = 0.0;
    for (fid, dur) in &files {
        let stem = format!("f{fid}");
        let (name, len) = match already_here(dir, &stem) {
            Some(done) => done,
            None => download(st, key, &(-fid).to_string(), dir, &stem, |f| report((before + f * dur) / whole)).await?,
        };
        names.insert(*fid, name);
        size += len;
        before += dur;
    }
    // The pauses in each file, where the other PC has them; a little time for the rest.
    let mut wait = Duration::from_secs(20);
    for (fid, _) in &files {
        let t = Instant::now();
        analysis(app, st, key, dir, -fid, wait).await;
        wait = wait.saturating_sub(t.elapsed());
    }
    if st.kept.cancelled.lock().unwrap().contains(key) {
        return Err("called off".into());
    }
    picture(st, &format!("b{id}"), None, dir.join(format!("b{id}.jpg"))).await;
    picture(st, &format!("b{id}"), Some("big"), dir.join(format!("b{id}-big.jpg"))).await;
    let detail = st.remote.call(app, "get_book", &json!({"id": id})).await.unwrap_or(detail);
    let entry = KeptBook { detail, files: names, size, kept_at: now_secs() };
    st.kept.with(st, |d, m| {
        m.books.insert(id, entry);
        write_manifest(d, m);
    });
    Ok(())
}

/// Removes what a copy cut short left behind.
fn tidy(dir: &Path, key: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let stem_ok = |n: &str| -> bool {
        match key.strip_prefix('e') {
            Some(id) => n == format!("e{id}.part"),
            None => n.starts_with('f') && n.ends_with(".part"),
        }
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if stem_ok(&n) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---------- commands ----------

#[tauri::command]
pub async fn kept_list(app: AppHandle) -> R<KeptList> {
    let st = app.state::<Arc<App>>().inner().clone();
    Ok(st.kept.list(&st))
}

/// Starts keeping a copy of an episode or a book on this PC.
#[tauri::command]
pub async fn keep(app: AppHandle, kind: String, id: i64) -> R<()> {
    let st = app.state::<Arc<App>>().inner().clone();
    let Some(link) = st.remote.link() else { return Err("Copies are kept only from another PC's library.".into()) };
    let kind: &'static str = if kind == "book" { "book" } else { "episode" };
    let key = key_for(kind, id);
    let already = st.kept.with(&st, |_, m| if kind == "book" { m.books.contains_key(&id) } else { m.episodes.contains_key(&id) });
    if already == Some(true) {
        return Ok(());
    }
    {
        let mut busy = st.kept.busy.lock().unwrap();
        if busy.contains_key(&key) {
            return Ok(());
        }
        busy.insert(key.clone(), 0.0);
    }
    st.kept.cancelled.lock().unwrap().remove(&key);
    let _ = app.emit("kept-changed", ());
    let library = st.remote.library_id();
    let dir = st.kept.root.join(folder_name(&link.name));
    tauri::async_runtime::spawn(async move {
        let _turn = st.kept.turn.lock().await;
        let started = std::fs::create_dir_all(&dir).map_err(err);
        let result = match started {
            Err(e) => Err(e),
            Ok(()) if st.remote.library_id() != library => Err("the library changed".into()),
            Ok(()) if kind == "book" => keep_book(&app, &st, id, &key, &dir).await,
            Ok(()) => keep_episode(&app, &st, id, &key, &dir).await,
        };
        let called_off = st.kept.cancelled.lock().unwrap().remove(&key);
        st.kept.busy.lock().unwrap().remove(&key);
        match result {
            Ok(()) if called_off => st.kept.remove(&app, &st, kind, id),
            Ok(()) => log::info!("kept {kind} {id} on this PC"),
            Err(e) => {
                tidy(&dir, &key);
                if called_off {
                    let busy = st.kept.busy.lock().unwrap().clone();
                    st.kept.with(&st, |d, m| sweep(d, m, &busy));
                } else {
                    log::warn!("couldn't keep {kind} {id}: {e}");
                    let _ = app.emit("kept-failed", json!({"key": key, "error": e}));
                }
            }
        }
        let _ = app.emit("kept-changed", ());
    });
    Ok(())
}

/// Stops keeping a copy (or calls off one being made).
#[tauri::command]
pub async fn unkeep(app: AppHandle, kind: String, id: i64) -> R<()> {
    let st = app.state::<Arc<App>>().inner().clone();
    st.kept.remove(&app, &st, if kind == "book" { "book" } else { "episode" }, id);
    Ok(())
}

/// Removes every copy kept from the library in use.
#[tauri::command]
pub async fn unkeep_all(app: AppHandle) -> R<()> {
    let st = app.state::<Arc<App>>().inner().clone();
    let list = st.kept.list(&st);
    for key in list.busy.keys() {
        st.kept.cancelled.lock().unwrap().insert(key.clone());
    }
    for id in list.episodes {
        st.kept.remove(&app, &st, "episode", id);
    }
    for id in list.books {
        st.kept.remove(&app, &st, "book", id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names() {
        assert_eq!(folder_name("2025DESKTOP"), "2025DESKTOP");
        assert_eq!(folder_name("Ann's PC"), "Ann_s_PC");
        assert_eq!(folder_name(""), "library");
    }

    #[test]
    fn manifest_round_trip() {
        let mut m = Manifest::default();
        m.episodes.insert(12, KeptEpisode { episode: json!({"id": 12}), file: "e12.mp3".into(), size: 3, chapters: json!([]), kept_at: 1 });
        m.books.insert(3, KeptBook { detail: json!({"book": {"id": 3}}), files: [(135, "f135.m4a".to_string())].into(), size: 9, kept_at: 2 });
        let s = serde_json::to_string(&m).unwrap();
        let back: Manifest = serde_json::from_str(&s).unwrap();
        assert_eq!(back.episodes[&12].file, "e12.mp3");
        assert_eq!(back.books[&3].files[&135], "f135.m4a");
    }

    #[test]
    fn a_place_saved_is_noted_on_the_kept_copy() {
        let mut m = Manifest::default();
        m.episodes.insert(12, KeptEpisode { episode: json!({"id": 12, "position": 0.0, "duration": null}), file: "e12.mp3".into(), size: 3, chapters: json!([]), kept_at: 1 });
        m.books.insert(3, KeptBook { detail: json!({"book": {"id": 3, "position": 10.0}}), files: [(135, "f135.m4a".to_string())].into(), size: 9, kept_at: 2 });

        // Where you got to, whether the library has just taken it or it is being held.
        assert_eq!(note_place(&mut m, "save_progress", &json!({"episodeId": 12, "position": 640.5, "duration": 1800.0})), (true, None));
        assert_eq!(m.episodes[&12].episode["position"], json!(640.5));
        assert_eq!(m.episodes[&12].episode["duration"], json!(1800.0));
        assert!(m.episodes[&12].episode["lastPlayedAt"].as_i64().unwrap() > 0);
        assert_eq!(note_place(&mut m, "save_book_progress", &json!({"bookId": 3, "position": 7200.0, "fileId": 135, "offset": 12.0})), (true, None));
        assert_eq!(m.books[&3].detail["book"]["position"], json!(7200.0));
        assert_eq!(note_place(&mut m, "set_book_finished", &json!({"bookId": 3, "finished": true})), (true, None));
        assert_eq!(m.books[&3].detail["book"]["finished"], json!(true));

        // A kept episode that has been played is finished with.
        assert_eq!(note_place(&mut m, "set_played", &json!({"episodeId": 12, "played": true})), (true, Some(12)));

        // What isn't kept here, and what isn't a place, changes nothing.
        assert_eq!(note_place(&mut m, "save_progress", &json!({"episodeId": 99, "position": 5.0})), (false, None));
        assert_eq!(note_place(&mut m, "save_book_progress", &json!({"bookId": 99, "position": 5.0})), (false, None));
        assert_eq!(note_place(&mut m, "queue_add", &json!({"episodeId": 12})), (false, None));
    }
}
