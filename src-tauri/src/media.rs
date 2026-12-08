//! Episode audio and artwork, served to the webview through custom protocols.
//!
//! `media://<episode id>` streams an episode: it starts a full download into the cache
//! and answers the player's range requests from the partial file as it fills, falling
//! back to a ranged request upstream when the player seeks far past what has arrived.
//! Finished downloads are kept (up to the cache limit), so replays and seeks are instant
//! and the queue can be fetched ahead of time.
//!
//! `media://<episode id>?fmt=mp4` serves a finished MP3 download repackaged as an MP4
//! (see mp4.rs), for files the player can't otherwise seek in exactly.
//!
//! `thumb://<podcast id>` serves square, cached, downscaled artwork.

use crate::analysis::{Analyzer, Source};
use crate::db::Db;
use crate::mp4::{self, Remux};
use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use http::{Response, StatusCode};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::{watch, Semaphore};

const CHUNK: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct DlState {
    pub ready: bool,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub done: bool,
    pub failed: Option<String>,
    pub accepts_ranges: bool,
    pub resolved_url: Option<String>,
}

struct Dl {
    rx: watch::Receiver<DlState>,
    part: PathBuf,
    final_path: PathBuf,
}

/// Told when a download finishes or is removed (id, on disk?), or fails (with why).
type OnChange = Box<dyn Fn(i64, bool, Option<&str>) + Send + Sync>;

pub struct Media {
    db: Arc<Db>,
    http: reqwest::Client,
    episodes_dir: PathBuf,
    thumbs_dir: PathBuf,
    active: Mutex<HashMap<i64, Arc<Dl>>>,
    thumb_sem: Semaphore,
    pub cache_limit: Mutex<u64>,
    pub protect: Mutex<Vec<i64>>,
    on_change: Mutex<Option<OnChange>>,
    /// Listens to every download as it arrives (pauses, loudness, chapters).
    pub analyzer: OnceLock<Arc<Analyzer>>,
    remuxed: Mutex<HashMap<PathBuf, Arc<Remux>>>,
}

/// Whether `path` is the file of episode `id` in the episodes folder (`{id}.{ext}`).
fn same_episode(path: &Path, id: i64) -> bool {
    path.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('.').next()) == Some(id.to_string().as_str())
}

/// Reads a Content-Range header ("bytes 100-199/1000"): where the bytes sent start, and
/// how long the whole file is if the server says (it may put `*`).
fn content_range(header: &str) -> Option<(u64, Option<u64>)> {
    let (span, length) = header.trim().strip_prefix("bytes")?.trim().split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let first = first.trim().parse::<u64>().ok()?;
    let last = last.trim().parse::<u64>().ok()?;
    let length = length.trim().parse::<u64>().ok();
    (last >= first && length.is_none_or(|l| last < l)).then_some((first, length))
}

/// The file extension that suits a piece of audio, from its content type.
pub fn ext_for_type(content_type: &str) -> &'static str {
    match content_type.split(';').next().unwrap_or("").trim() {
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" => "flac",
        "audio/wav" => "wav",
        "video/mp4" => "mp4",
        _ => "mp3",
    }
}

fn ext_for(url: &str, mime: Option<&str>) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    for ext in ["mp3", "m4a", "m4b", "aac", "ogg", "opus", "mp4", "wav", "flac", "oga"] {
        if path.ends_with(&format!(".{ext}")) {
            return ext;
        }
    }
    match mime.unwrap_or("") {
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "video/mp4" => "mp4",
        _ => "mp3",
    }
}

fn mime_for(path_or_url: &str, mime: Option<&str>) -> String {
    if let Some(m) = mime.filter(|m| m.starts_with("audio/") || m.starts_with("video/")) {
        return m.to_string();
    }
    match ext_for(path_or_url, None) {
        "m4a" | "m4b" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/ogg",
        "mp4" => "video/mp4",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        _ => "audio/mpeg",
    }
    .to_string()
}

type Resp = Response<Vec<u8>>;

fn plain(status: StatusCode, msg: &str) -> Resp {
    Response::builder()
        .status(status)
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Type", "text/plain")
        .header("Cache-Control", "no-store")
        .body(msg.as_bytes().to_vec())
        .unwrap()
}

fn partial(mime: &str, start: u64, data: Vec<u8>, total: impl std::fmt::Display) -> Resp {
    let end = start + data.len() as u64 - 1;
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Content-Range", format!("bytes {start}-{end}/{total}"))
        .header("Content-Length", data.len().to_string())
        .header("Access-Control-Allow-Origin", "*")
        .header("Access-Control-Expose-Headers", "Content-Range, Content-Length, Accept-Ranges")
        .header("Cache-Control", "no-store")
        .body(data)
        .unwrap()
}

fn unsatisfiable(total: u64) -> Resp {
    Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header("Content-Range", format!("bytes */{total}"))
        .header("Access-Control-Allow-Origin", "*")
        .body(Vec::new())
        .unwrap()
}

fn read_range(path: &Path, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len as usize];
    let mut filled = 0;
    while filled < buf.len() {
        let n = f.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    Ok(buf)
}

/// Parses `bytes=a-b` / `bytes=a-`. Suffix ranges (`bytes=-n`) need the total, so
/// they are returned as a negative start.
fn parse_range(h: Option<&str>) -> Option<(i64, Option<u64>)> {
    let Some(v) = h.and_then(|h| h.trim().strip_prefix("bytes=")) else { return Some((0, None)) };
    let first = v.split(',').next().unwrap_or("");
    let (a, b) = first.split_once('-').unwrap_or((first, ""));
    if a.trim().is_empty() {
        let n: i64 = b.trim().parse().unwrap_or(0);
        return (n > 0).then_some((-n, None));
    }
    let start: i64 = a.trim().parse().ok()?;
    let end: Option<u64> = b.trim().parse().ok();
    if end.is_some_and(|e| (e as i64) < start) {
        return None;
    }
    Some((start, end))
}

impl Media {
    pub fn new(db: Arc<Db>, http: reqwest::Client, cache_root: &Path, cache_limit: u64) -> Arc<Media> {
        let episodes_dir = cache_root.join("episodes");
        let thumbs_dir = cache_root.join("artwork");
        let _ = std::fs::create_dir_all(&episodes_dir);
        let _ = std::fs::create_dir_all(&thumbs_dir);
        Arc::new(Media {
            db,
            http,
            episodes_dir,
            thumbs_dir,
            active: Mutex::new(HashMap::new()),
            thumb_sem: Semaphore::new(6),
            cache_limit: Mutex::new(cache_limit),
            protect: Mutex::new(Vec::new()),
            on_change: Mutex::new(None),
            analyzer: OnceLock::new(),
            remuxed: Mutex::new(HashMap::new()),
        })
    }

    pub fn set_on_change(&self, f: impl Fn(i64, bool, Option<&str>) + Send + Sync + 'static) {
        *self.on_change.lock().unwrap() = Some(Box::new(f));
    }

    fn notify_change(&self, id: i64, downloaded: bool) {
        if let Some(f) = self.on_change.lock().unwrap().as_ref() {
            f(id, downloaded, None);
        }
    }

    fn notify_failed(&self, id: i64, why: &str) {
        if let Some(f) = self.on_change.lock().unwrap().as_ref() {
            f(id, false, Some(why));
        }
    }

    /// Every download under way: (episode, bytes so far, bytes in all if known).
    pub fn active_downloads(&self) -> Vec<(i64, u64, Option<u64>)> {
        self.active
            .lock()
            .unwrap()
            .iter()
            .map(|(id, d)| {
                let s = d.rx.borrow();
                (*id, s.downloaded, s.total)
            })
            .collect()
    }

    /// The finished file for an episode, if it is on disk.
    pub fn complete_file(&self, id: i64) -> Option<PathBuf> {
        let p = self.db.download_path(id).ok().flatten()?;
        let p = PathBuf::from(p);
        if p.exists() {
            Some(p)
        } else {
            let _ = self.db.set_download(id, None);
            None
        }
    }

    pub fn is_active(&self, id: i64) -> bool {
        self.active.lock().unwrap().contains_key(&id)
    }

    /// The whole audio file behind an id, if it is on this PC: an episode's finished
    /// download, or (for a negative id) a file of an audiobook, where it has always been.
    pub fn local_file(&self, id: i64) -> Option<PathBuf> {
        if id >= 0 {
            return self.complete_file(id);
        }
        let p = PathBuf::from(self.db.book_file_path(-id)?);
        p.is_file().then_some(p)
    }

    /// Only files in Undertone's own cache are ever deleted. Audiobooks play from the
    /// listener's folders, and nothing here may touch those.
    fn ours(&self, path: &Path) -> bool {
        path.starts_with(&self.episodes_dir)
    }

    /// Starts downloading an episode unless it is already on disk or underway.
    pub fn ensure_download(self: &Arc<Self>, id: i64) -> Option<Arc<DlStateHandle>> {
        if self.complete_file(id).is_some() {
            return None;
        }
        let mut active = self.active.lock().unwrap();
        if let Some(d) = active.get(&id) {
            return Some(Arc::new(DlStateHandle(d.clone())));
        }
        let (url, mime) = self.db.enclosure(id).ok().flatten()?;
        let ext = ext_for(&url, mime.as_deref());
        let part = self.episodes_dir.join(format!("{id}.{ext}.part"));
        let final_path = self.episodes_dir.join(format!("{id}.{ext}"));
        let (tx, rx) = watch::channel(DlState::default());
        let dl = Arc::new(Dl { rx: rx.clone(), part: part.clone(), final_path: final_path.clone() });
        active.insert(id, dl.clone());
        drop(active);
        self.remuxed.lock().unwrap().retain(|p, _| !same_episode(p, id));
        if let Some(a) = self.analyzer.get() {
            a.start(id, Source::Growing { part: part.clone(), done: final_path.clone(), rx }, ext);
        }

        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = me.run_download(&url, &part, &final_path, &tx).await;
            match result {
                Ok(()) => {
                    let _ = me.db.set_download(id, Some(&final_path.to_string_lossy()));
                    tx.send_modify(|s| s.done = true);
                    me.active.lock().unwrap().remove(&id);
                    me.notify_change(id, true);
                    me.evict();
                }
                Err(e) => {
                    // Without the episode's address, which can hold a subscriber's key.
                    let why = crate::logger::sites_only(&format!("{e:#}"));
                    log::warn!("download {id} failed: {why}");
                    tx.send_modify(|s| {
                        s.failed = Some(why.clone());
                        s.ready = true;
                    });
                    me.active.lock().unwrap().remove(&id);
                    me.notify_failed(id, &why);
                }
            }
        });
        Some(Arc::new(DlStateHandle(dl)))
    }

    async fn run_download(&self, url: &str, part: &Path, final_path: &Path, tx: &watch::Sender<DlState>) -> Result<()> {
        // A partial file only resumes if it came from the same address, and only if the
        // server can vouch that the recording there is still the same one. Hosts that
        // put adverts in make a new file whenever they like; the first half of one
        // joined to the second half of another plays as a jump, or as noise.
        let src_file = part.with_extension("src");
        let noted = tokio::fs::read_to_string(&src_file).await.unwrap_or_default();
        let mut lines = noted.lines();
        let same_source = lines.next() == Some(url);
        let vouched = lines.next().filter(|v| !v.is_empty()).map(String::from);
        let mut existing = tokio::fs::metadata(part).await.map(|m| m.len()).unwrap_or(0);
        if existing > 0 && !(same_source && vouched.is_some()) {
            let _ = tokio::fs::remove_file(part).await;
            existing = 0;
        }
        let send = |from: u64| {
            let mut req = self.http.get(url);
            if from > 0 {
                req = req.header("Range", format!("bytes={from}-"));
                // "The rest, if it is still this recording; otherwise all of the new one."
                if let Some(v) = &vouched {
                    req = req.header("If-Range", v);
                }
            }
            tokio::time::timeout(Duration::from_secs(30), req.send())
        };
        let mut resp = send(existing).await.map_err(|_| anyhow!("the server didn't answer"))??;
        if resp.status() == StatusCode::RANGE_NOT_SATISFIABLE && existing > 0 {
            // The partial file is stale or already complete; start over.
            let _ = tokio::fs::remove_file(part).await;
            existing = 0;
            resp = send(0).await.map_err(|_| anyhow!("the server didn't answer"))??;
        }
        let status = resp.status();
        if !status.is_success() {
            return Err(anyhow!("the server returned HTTP {}", status.as_u16()));
        }
        let resumed = status == StatusCode::PARTIAL_CONTENT && existing > 0;
        // A partial answer says which bytes it is. It must carry on from exactly where
        // the partial file stops (or, with none, be the file from its start).
        let range = resp.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(content_range);
        if status == StatusCode::PARTIAL_CONTENT && range.map(|r| r.0) != Some(existing) {
            let _ = tokio::fs::remove_file(part).await;
            let _ = tokio::fs::remove_file(&src_file).await;
            return Err(anyhow!("the server sent a different part of the file than was asked for"));
        }
        // What the server calls this recording, to resume by: an exact tag, else its date.
        let tag = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
        let voucher = tag("etag").filter(|t| !t.starts_with("W/")).or_else(|| tag("last-modified")).map(String::from);
        let offset = if resumed { existing } else { 0 };
        let accepts = status == StatusCode::PARTIAL_CONTENT
            || resp
                .headers()
                .get("accept-ranges")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.contains("bytes"))
                .unwrap_or(false);
        // How long the whole file is, so that one cut short is not taken for complete.
        let total = range.and_then(|r| r.1).or_else(|| resp.content_length().map(|l| offset + l));
        let resolved = resp.url().to_string();
        let mut file = if resumed {
            tokio::fs::OpenOptions::new().append(true).open(part).await?
        } else {
            // In this order, so that stopping part-way never leaves this recording's
            // name on what is left of another: the old note goes, then the old bytes,
            // and only then is the new one noted.
            let _ = tokio::fs::remove_file(&src_file).await;
            let file = tokio::fs::File::create(part).await?;
            if let Some(v) = &voucher {
                let tmp = part.with_extension("src.tmp");
                if tokio::fs::write(&tmp, format!("{url}\n{v}")).await.is_ok() {
                    let _ = tokio::fs::rename(&tmp, &src_file).await;
                }
            }
            file
        };
        tx.send_modify(|s| {
            s.ready = true;
            s.downloaded = offset;
            s.total = total;
            s.accepts_ranges = accepts;
            s.resolved_url = Some(resolved);
        });

        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::with_capacity(512 * 1024);
        let mut written = offset;
        let mut last_flush = std::time::Instant::now();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(60), stream.next()).await;
            let chunk = match next {
                Err(_) => return Err(anyhow!("the download stalled")),
                Ok(None) => None,
                Ok(Some(c)) => Some(c?),
            };
            let finished = chunk.is_none();
            if let Some(c) = chunk {
                buf.extend_from_slice(&c);
            }
            // Flush in modest blocks so the player can read what has arrived.
            if finished || buf.len() >= 256 * 1024 || (last_flush.elapsed() > Duration::from_millis(400) && !buf.is_empty()) {
                file.write_all(&buf).await?;
                file.flush().await?;
                written += buf.len() as u64;
                buf.clear();
                last_flush = std::time::Instant::now();
                tx.send_modify(|s| s.downloaded = written);
            }
            if finished {
                break;
            }
        }
        file.sync_all().await.ok();
        drop(file);
        if let Some(t) = total {
            if written < t {
                return Err(anyhow!("the download ended early ({written} of {t} bytes)"));
            }
        }
        tx.send_modify(|s| s.total = Some(written));
        let _ = tokio::fs::remove_file(final_path).await;
        tokio::fs::rename(part, final_path).await?;
        let _ = tokio::fs::remove_file(&src_file).await;
        Ok(())
    }

    pub fn delete_download(&self, id: i64) {
        if let Some(p) = self.db.download_path(id).ok().flatten().filter(|p| self.ours(Path::new(p))) {
            let _ = std::fs::remove_file(&p);
        }
        let _ = self.db.set_download(id, None);
        self.forget(id);
        self.notify_change(id, false);
    }

    /// Drops what was learned about a download that no longer exists.
    fn forget(&self, id: i64) {
        self.remuxed.lock().unwrap().retain(|p, _| !same_episode(p, id));
        if let Some(a) = self.analyzer.get() {
            a.forget(id);
        }
    }

    pub fn remove_files(&self, paths: &[String]) {
        for p in paths.iter().filter(|p| self.ours(Path::new(p))) {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Removes downloads that stopped part-way and that nothing has come back to for
    /// three days. They are kept to be carried on with, but they aren't counted
    /// against the cache's limit, so without this a run of failures fills the disk.
    fn sweep_partials(&self) {
        // Held throughout, so that a download can't take one up again as it is removed.
        let downloading = self.active.lock().unwrap();
        let active: Vec<&PathBuf> = downloading.values().map(|d| &d.part).collect();
        let Ok(dir) = std::fs::read_dir(&self.episodes_dir) else { return };
        for f in dir.flatten() {
            let p = f.path();
            if p.extension().and_then(|e| e.to_str()) != Some("part") || active.contains(&&p) {
                continue;
            }
            let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > Duration::from_secs(3 * 86_400)) {
                let _ = std::fs::remove_file(&p);
                let _ = std::fs::remove_file(p.with_extension("src"));
            }
        }
    }

    /// Deletes downloads until the cache fits its limit. Queued, in-progress and
    /// currently playing episodes are removed only as a last resort.
    pub fn evict(&self) {
        self.sweep_partials();
        let limit = *self.cache_limit.lock().unwrap();
        let protect = self.protect.lock().unwrap().clone();
        let Ok(list) = self.db.downloads_for_eviction() else { return };
        let sizes: Vec<(i64, String, bool, u64)> = list
            .into_iter()
            .map(|(id, p, keep)| {
                let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                (id, p, keep, len)
            })
            .collect();
        let mut total: u64 = sizes.iter().map(|s| s.3).sum();
        for pass in 0..2 {
            for (id, p, keep, len) in &sizes {
                if total <= limit {
                    return;
                }
                if protect.contains(id) || (pass == 0 && *keep) || !self.ours(Path::new(p)) {
                    continue;
                }
                if std::fs::remove_file(p).is_ok() || !Path::new(p).exists() {
                    let _ = self.db.set_download(*id, None);
                    total = total.saturating_sub(*len);
                    self.forget(*id);
                    self.notify_change(*id, false);
                }
            }
        }
    }

    // ---------- media:// ----------

    pub async fn serve(self: &Arc<Self>, id: i64, range: Option<&str>, repackaged: bool) -> Resp {
        let Some((raw_start, req_end)) = parse_range(range) else {
            return plain(StatusCode::RANGE_NOT_SATISFIABLE, "bad range");
        };
        if repackaged {
            return self.serve_remux(id, raw_start, req_end).await;
        }
        if id < 0 {
            // A file of an audiobook: played from where it is, nothing fetched or copied.
            return match self.local_file(id) {
                Some(path) => {
                    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    let mime = match ext.as_str() {
                        "m4b" | "m4a" | "mp4" => "audio/mp4",
                        "flac" => "audio/flac",
                        "wav" => "audio/wav",
                        "ogg" | "oga" => "audio/ogg",
                        _ => "audio/mpeg",
                    };
                    serve_file(&path, raw_start, req_end, mime).await
                }
                None => plain(StatusCode::NOT_FOUND, "that file of the book has gone"),
            };
        }
        let (url, mime) = match self.db.enclosure(id) {
            Ok(Some(x)) => x,
            _ => return plain(StatusCode::NOT_FOUND, "no such episode"),
        };
        let mime = mime_for(&url, mime.as_deref());

        for _attempt in 0..2 {
            if let Some(path) = self.complete_file(id) {
                return serve_file(&path, raw_start, req_end, &mime).await;
            }
            let Some(handle) = self.ensure_download(id) else { continue };
            let dl = &handle.0;
            let mut rx = dl.rx.clone();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
            loop {
                let st = rx.borrow_and_update().clone();
                if st.done {
                    return serve_file(&dl.final_path, raw_start, req_end, &mime).await;
                }
                if st.ready {
                    if let Some(total) = st.total {
                        let start = if raw_start < 0 { total.saturating_sub((-raw_start) as u64) } else { raw_start as u64 };
                        if start >= total {
                            return unsatisfiable(total);
                        }
                        let want_end = req_end.unwrap_or(total - 1).min(total - 1).min(start + CHUNK - 1);
                        if start < st.downloaded {
                            let end = want_end.min(st.downloaded - 1);
                            let part = dl.part.clone();
                            let len = end - start + 1;
                            match tokio::task::spawn_blocking(move || read_range(&part, start, len)).await {
                                Ok(Ok(data)) if !data.is_empty() => return partial(&mime, start, data, total),
                                _ => {}
                            }
                        } else if (st.accepts_ranges && start > st.downloaded + 1_500_000) || st.failed.is_some() {
                            let target = st.resolved_url.clone().unwrap_or_else(|| url.clone());
                            if let Ok(r) = self.proxy(&target, start, want_end, &mime).await {
                                return r;
                            }
                        }
                    }
                    if st.total.is_none() && raw_start >= 0 && (raw_start as u64) < st.downloaded {
                        // The server didn't say how big the file is: hand over what has
                        // arrived and let the player ask for more.
                        let start = raw_start as u64;
                        let end = req_end.unwrap_or(u64::MAX).min(st.downloaded - 1).min(start + CHUNK - 1);
                        let part = dl.part.clone();
                        if let Ok(Ok(data)) = tokio::task::spawn_blocking(move || read_range(&part, start, end - start + 1)).await {
                            if !data.is_empty() {
                                return partial(&mime, start, data, "*");
                            }
                        }
                    }
                    if let Some(f) = &st.failed {
                        return plain(StatusCode::BAD_GATEWAY, f);
                    }
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return plain(StatusCode::GATEWAY_TIMEOUT, "the episode is taking too long to arrive");
                }
                if tokio::time::timeout(deadline - now, rx.changed()).await.is_err() {
                    return plain(StatusCode::GATEWAY_TIMEOUT, "the episode is taking too long to arrive");
                }
            }
        }
        plain(StatusCode::INTERNAL_SERVER_ERROR, "couldn't open the episode")
    }

    /// Serves a finished MP3 as an MP4: the generated header, then the file's audio.
    async fn serve_remux(self: &Arc<Self>, id: i64, raw_start: i64, req_end: Option<u64>) -> Resp {
        let Some(path) = self.local_file(id) else {
            return plain(StatusCode::NOT_FOUND, "not downloaded");
        };
        self.serve_remuxed(path, raw_start, req_end).await
    }

    /// Serves any file on this PC for the player (a copy kept from another PC's library):
    /// as it is, or repackaged as an MP4 the way `serve` does for an episode.
    pub async fn serve_path(&self, path: PathBuf, range: Option<&str>, repackaged: bool) -> Resp {
        let Some((raw_start, req_end)) = parse_range(range) else {
            return plain(StatusCode::RANGE_NOT_SATISFIABLE, "bad range");
        };
        if repackaged {
            return self.serve_remuxed(path, raw_start, req_end).await;
        }
        let mime = mime_for(&path.to_string_lossy(), None);
        serve_file(&path, raw_start, req_end, &mime).await
    }

    /// Serves a picture from a file on this PC.
    pub async fn serve_image(&self, path: &Path) -> Option<Resp> {
        tokio::fs::read(path).await.ok().map(image_resp)
    }

    async fn serve_remuxed(&self, path: PathBuf, raw_start: i64, req_end: Option<u64>) -> Resp {
        let cached = self.remuxed.lock().unwrap().get(&path).cloned();
        let remux = match cached {
            Some(r) => r,
            None => {
                let p = path.clone();
                match tokio::task::spawn_blocking(move || mp4::build(&p)).await {
                    Ok(Ok(r)) => {
                        let r = Arc::new(r);
                        let mut map = self.remuxed.lock().unwrap();
                        if map.len() >= 3 {
                            map.clear();
                        }
                        map.insert(path.clone(), r.clone());
                        r
                    }
                    Ok(Err(e)) => {
                        log::warn!("couldn't repackage {}: {e:#}", path.display());
                        return plain(StatusCode::NOT_FOUND, "can't repackage");
                    }
                    Err(_) => return plain(StatusCode::INTERNAL_SERVER_ERROR, "repackaging failed"),
                }
            }
        };
        let total = remux.total();
        let start = if raw_start < 0 { total.saturating_sub((-raw_start) as u64) } else { raw_start as u64 };
        if start >= total {
            return unsatisfiable(total);
        }
        let end = req_end.unwrap_or(total - 1).min(total - 1).min(start + CHUNK - 1);
        let read = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
            let head = remux.header.len() as u64;
            let mut out = Vec::with_capacity((end - start + 1) as usize);
            if start < head {
                out.extend_from_slice(&remux.header[start as usize..head.min(end + 1) as usize]);
            }
            if end >= head {
                let from = start.max(head);
                out.extend(read_range(&path, remux.data_start + from - head, end + 1 - from)?);
            }
            Ok(out)
        })
        .await;
        match read {
            Ok(Ok(data)) if !data.is_empty() => partial("audio/mp4", start, data, total),
            _ => plain(StatusCode::INTERNAL_SERVER_ERROR, "couldn't read the file"),
        }
    }

    async fn proxy(&self, url: &str, start: u64, end: u64, mime: &str) -> Result<Resp> {
        let resp = self
            .http
            .get(url)
            .header("Range", format!("bytes={start}-{end}"))
            .timeout(Duration::from_secs(30))
            .send()
            .await?;
        if resp.status() != StatusCode::PARTIAL_CONTENT {
            return Err(anyhow!("no range support"));
        }
        let total = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit('/').next())
            .and_then(|t| t.parse::<u64>().ok())
            .ok_or_else(|| anyhow!("no total"))?;
        let data = resp.bytes().await?.to_vec();
        if data.is_empty() {
            return Err(anyhow!("empty"));
        }
        Ok(partial(mime, start, data, total))
    }

    // ---------- thumb:// ----------

    pub async fn thumb(&self, podcast_id: i64) -> Resp {
        let Some(src) = self.db.podcast_image(podcast_id).ok().flatten() else {
            return plain(StatusCode::NOT_FOUND, "no artwork");
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        src.hash(&mut h);
        let file = self.thumbs_dir.join(format!("{podcast_id}-{:016x}.jpg", h.finish()));
        if let Ok(bytes) = tokio::fs::read(&file).await {
            return image_resp(bytes);
        }
        let _permit = self.thumb_sem.acquire().await;
        if let Ok(bytes) = tokio::fs::read(&file).await {
            return image_resp(bytes);
        }
        match self.make_thumb(&src).await {
            Ok(bytes) => {
                // Drop older thumbnails for this podcast (artwork changed).
                if let Ok(rd) = std::fs::read_dir(&self.thumbs_dir) {
                    let prefix = format!("{podcast_id}-");
                    for e in rd.flatten() {
                        let name = e.file_name().to_string_lossy().to_string();
                        if name.starts_with(&prefix) {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
                let _ = tokio::fs::write(&file, &bytes).await;
                image_resp(bytes)
            }
            Err(e) => {
                log::debug!("artwork for {podcast_id} failed: {e:#}");
                plain(StatusCode::NOT_FOUND, "artwork unavailable")
            }
        }
    }

    /// A book's cover, squared and scaled: from a picture in its folder, or the art
    /// inside one of its files. `big` is for the book's own page.
    pub async fn book_thumb(&self, book_id: i64, big: bool) -> Resp {
        let Some(src) = self.db.book_cover(book_id) else {
            return plain(StatusCode::NOT_FOUND, "no cover");
        };
        let px: u32 = if big { 960 } else { 440 };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // Bump the number when covers are drawn differently, so old ones are redone.
        (2u8, &src).hash(&mut h);
        if let Ok(m) = std::fs::metadata(&src) {
            m.len().hash(&mut h);
            m.modified().ok().hash(&mut h);
        }
        let tail = format!("-{px}.jpg");
        let file = self.thumbs_dir.join(format!("b{book_id}-{:016x}{tail}", h.finish()));
        if let Ok(bytes) = tokio::fs::read(&file).await {
            return image_resp(bytes);
        }
        let _permit = self.thumb_sem.acquire().await;
        if let Ok(bytes) = tokio::fs::read(&file).await {
            return image_resp(bytes);
        }
        let made = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let path = Path::new(&src);
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let bytes = if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
                std::fs::read(path)?
            } else {
                crate::probe::embedded_cover(path).ok_or_else(|| anyhow!("no picture inside"))?
            };
            use image::imageops::FilterType::{CatmullRom, Triangle};
            let img = image::load_from_memory(&bytes)?;
            let shape = img.width() as f32 / img.height().max(1) as f32;
            let square = if (shape - 1.0).abs() < 0.04 {
                img.resize_to_fill(px, px, CatmullRom).to_rgb8()
            } else {
                // A cover that isn't square (a print book's jacket) is shown whole, on a
                // dim blur of itself, rather than with its title cropped off.
                let mut back = img.resize_to_fill(48, 48, Triangle).blur(4.0).resize_exact(px, px, CatmullRom).to_rgb8();
                for p in back.pixels_mut() {
                    p.0 = p.0.map(|c| (c as f32 * 0.5) as u8);
                }
                let front = img.resize(px, px, CatmullRom).to_rgb8();
                let (x, y) = ((px - front.width()) / 2, (px - front.height()) / 2);
                image::imageops::overlay(&mut back, &front, x as i64, y as i64);
                back
            };
            let mut out = Vec::new();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
            square.write_with_encoder(enc)?;
            Ok(out)
        })
        .await;
        match made {
            Ok(Ok(bytes)) => {
                // Drop this book's older covers of the same size (the art changed).
                if let Ok(rd) = std::fs::read_dir(&self.thumbs_dir) {
                    let prefix = format!("b{book_id}-");
                    for e in rd.flatten() {
                        let name = e.file_name().to_string_lossy().to_string();
                        if name.starts_with(&prefix) && name.ends_with(&tail) {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
                let _ = tokio::fs::write(&file, &bytes).await;
                image_resp(bytes)
            }
            Ok(Err(e)) => {
                log::debug!("cover for book {book_id} failed: {e:#}");
                plain(StatusCode::NOT_FOUND, "cover unavailable")
            }
            Err(_) => plain(StatusCode::INTERNAL_SERVER_ERROR, "cover failed"),
        }
    }

    async fn make_thumb(&self, src: &str) -> Result<Vec<u8>> {
        let bytes = self
            .http
            .get(src)
            .timeout(Duration::from_secs(25))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let img = image::load_from_memory(&bytes)?;
            let img = img.resize_to_fill(400, 400, image::imageops::FilterType::CatmullRom);
            let mut out = Vec::new();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 86);
            img.to_rgb8().write_with_encoder(enc)?;
            Ok(out)
        })
        .await?
    }
}

pub struct DlStateHandle(Arc<Dl>);

fn image_resp(bytes: Vec<u8>) -> Resp {
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "image/jpeg")
        .header("Cache-Control", "max-age=86400")
        .header("Access-Control-Allow-Origin", "*")
        .body(bytes)
        .unwrap()
}

async fn serve_file(path: &Path, raw_start: i64, req_end: Option<u64>, mime: &str) -> Resp {
    let total = match tokio::fs::metadata(path).await {
        Ok(m) => m.len(),
        Err(_) => return plain(StatusCode::NOT_FOUND, "file missing"),
    };
    if total == 0 {
        return plain(StatusCode::NOT_FOUND, "file empty");
    }
    let start = if raw_start < 0 { total.saturating_sub((-raw_start) as u64) } else { raw_start as u64 };
    if start >= total {
        return unsatisfiable(total);
    }
    let end = req_end.unwrap_or(total - 1).min(total - 1).min(start + CHUNK - 1);
    let p = path.to_path_buf();
    match tokio::task::spawn_blocking(move || read_range(&p, start, end - start + 1)).await {
        Ok(Ok(data)) if !data.is_empty() => partial(mime, start, data, total),
        _ => plain(StatusCode::INTERNAL_SERVER_ERROR, "couldn't read the file"),
    }
}

#[cfg(test)]
mod tests {
    use super::content_range;

    #[test]
    fn a_partial_answer_says_which_bytes_it_is() {
        assert_eq!(content_range("bytes 100-199/1000"), Some((100, Some(1000))));
        assert_eq!(content_range(" bytes 0-0/1 "), Some((0, Some(1))));
        assert_eq!(content_range("bytes 5-9/*"), Some((5, None)));
        // Not a range of bytes, back to front, or running past the end it gives.
        assert_eq!(content_range("items 0-4/10"), None);
        assert_eq!(content_range("bytes 9-5/100"), None);
        assert_eq!(content_range("bytes 0-100/100"), None);
        assert_eq!(content_range("bytes */100"), None);
    }
}
