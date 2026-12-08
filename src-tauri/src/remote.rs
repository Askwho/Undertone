//! One library, several PCs on the same network.
//!
//! A PC can *share* its library: it answers on the network (an HTTP server, and a small
//! UDP responder so other PCs can find it), and PCs that were paired with it using a
//! short code may use the library as if it were their own. A PC can *use* another PC's
//! library: every library command then goes to that PC, and so does every file it
//! plays, so audiobooks stream from where they are and nothing is copied. Progress,
//! Up next, the Inbox and subscriptions are the host's, so they follow you between PCs.
//! What belongs to the PC you are sitting at stays local: the player, the hotkeys, the
//! mixer, the in-game controls and the settings.
//!
//! The window never talks to the network itself. It calls `lib_call`, which either runs
//! the command here (`dispatch`) or sends it to the host, whose server runs the same
//! `dispatch`. The `media://` and `thumb://` protocols are forwarded the same way.

use crate::{err, App, R};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Listener, Manager};

/// The port the library is shared on, and the one PCs are found on.
pub fn port() -> u16 {
    std::env::var("UNDERTONE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47810)
}
fn discovery_port() -> u16 {
    std::env::var("UNDERTONE_DISCOVERY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47811)
}
/// Bumped when the two sides stop understanding each other.
const PROTOCOL: u32 = 1;
const PROTOCOL_HEADER: &str = "x-undertone-protocol";
const HELLO: &[u8] = b"UNDERTONE?";
/// How long a pairing code lasts, and how many wrong tries it survives.
const CODE_LIFE: Duration = Duration::from_secs(600);
const CODE_TRIES: u32 = 5;

/// Events about the library that a PC using it from elsewhere needs to hear.
pub const LIBRARY_EVENTS: &[&str] = &[
    "library-changed",
    "refresh-progress",
    "books-changed",
    "books-scan",
    "queue-changed",
    "download-changed",
    "analysis-changed",
    "episode-changed",
    "progress-changed",
    "inbox-changed",
];

/// This PC's name on the network.
pub fn pc_name() -> String {
    std::env::var("UNDERTONE_PC_NAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "This PC".into())
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("no randomness from the system");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Addresses on the same network as us: private ranges, link-local, loopback, and the
/// shared range Tailscale uses. Anything else is turned away before it is looked at.
pub fn nearby(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_loopback() || a.is_private() || a.is_link_local() || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return nearby(IpAddr::V4(v4));
            }
            let s0 = a.segments()[0];
            a.is_loopback() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80
        }
    }
}

/// The same in time, whatever the clock: compares every byte.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn sha256_hex(parts: &[&[u8]]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Names a pairing without giving its token away, so the host knows which one is asked about.
fn token_tag(token: &str) -> String {
    sha256_hex(&[b"undertone-tag\n", token.as_bytes()])[..16].to_string()
}

/// What only a PC holding the pairing's token can say back to a number picked just now.
/// A PC found again at a new address has to give this before the token is sent to it.
fn proof(token: &str, nonce: &str) -> String {
    let inner = sha256_hex(&[b"undertone-proof\n", token.as_bytes(), b"\n", nonce.as_bytes()]);
    sha256_hex(&[token.as_bytes(), b"\n", inner.as_bytes()])
}

// ---------- using another PC's library ----------

/// The PC whose library this one uses. Kept in `remote.json`, apart from the settings,
/// so the token never travels with them.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// Where it was last reached: an address, or its name.
    pub host: String,
    pub port: u16,
    pub token: String,
    /// Its name, to show and to look for again if its address changes.
    pub name: String,
}

impl Link {
    fn base(&self) -> String {
        let host = if self.host.contains(':') && !self.host.starts_with('[') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("http://{host}:{}", self.port)
    }
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Changes whenever the library in use changes; the window sends it with every
    /// call so nothing it meant for one library can land in another.
    pub library_id: String,
    /// The PC whose library is in use, or None for this PC's own.
    pub host_name: Option<String>,
    pub host: Option<String>,
    /// Whether that PC is answering right now.
    pub connected: bool,
    pub error: Option<String>,
    pub this_pc: String,
}

pub struct Remote {
    link: RwLock<Option<Link>>,
    file: PathBuf,
    http: reqwest::Client,
    status: Mutex<Status>,
    /// Bumped when the link changes, which stops the old event stream.
    generation: AtomicU64,
    /// Places saved while the host couldn't be reached: the latest for each episode or
    /// book, with when (this PC's clock), sent when it answers again. Kept on disk too,
    /// in case Undertone is quit before then.
    pending: Mutex<std::collections::HashMap<String, Pending>>,
    pending_file: PathBuf,
    /// Held while the file of them is written.
    pending_io: Mutex<()>,
}

/// A short name for the library a link is with (this PC's own, with none), so that
/// what is kept for one library is never used for another.
fn library_of(link: Option<&Link>) -> String {
    match link {
        Some(l) => {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            l.token.hash(&mut h);
            format!("{:x}", h.finish() & 0xffff_ffff)
        }
        None => "local".into(),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Pending {
    library: String,
    cmd: String,
    args: Value,
    at: i64,
}

/// Saves of your place (and of finishing something) that are worth keeping until the
/// host can take them.
fn place_key(cmd: &str, args: &Value) -> Option<String> {
    match cmd {
        "save_progress" => Some(format!("e{}", args.get("episodeId")?)),
        "save_book_progress" => Some(format!("b{}", args.get("bookId")?)),
        "set_played" => Some(format!("pe{}", args.get("episodeId")?)),
        "set_book_finished" => Some(format!("fb{}", args.get("bookId")?)),
        _ => None,
    }
}

/// The episode or book a held save is about: how to ask the host about it, and its id.
fn held_item(cmd: &str, args: &Value) -> (&'static str, Value) {
    if matches!(cmd, "save_book_progress" | "set_book_finished") {
        ("get_book", args.get("bookId").cloned().unwrap_or(Value::Null))
    } else {
        ("get_episode", args.get("episodeId").cloned().unwrap_or(Value::Null))
    }
}

impl Remote {
    pub fn load(config_dir: &Path) -> Remote {
        let file = config_dir.join("remote.json");
        let link = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str::<Link>(&s).ok());
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .no_proxy()
            // A library PC never sends this one elsewhere. Something that does is not
            // one: following it would let it answer with another PC's words.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client");
        let pending_file = config_dir.join("remote-pending.json");
        let r = Remote {
            link: RwLock::new(None),
            file,
            http,
            status: Mutex::new(Status::default()),
            generation: AtomicU64::new(0),
            pending: Mutex::new(Default::default()),
            pending_file,
            pending_io: Mutex::new(()),
        };
        // Places that never reached the host last time: those that were for this
        // library are still owed to it. (The file is replaced whole, never emptied first.)
        let waiting: std::collections::HashMap<String, Pending> =
            std::fs::read_to_string(&r.pending_file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        r.adopt(link);
        let id = r.library_id();
        r.pending.lock().unwrap().extend(waiting.into_iter().filter(|(_, p)| p.library == id));
        r.keep_pending();
        r
    }

    pub fn link(&self) -> Option<Link> {
        self.link.read().unwrap().clone()
    }

    pub fn library_id(&self) -> String {
        self.status.lock().unwrap().library_id.clone()
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Changes which library this PC uses. Places still waiting to be sent were for the
    /// one before, and go with it.
    fn set_link(&self, link: Option<Link>) {
        self.adopt(link);
        self.pending.lock().unwrap().clear();
        self.keep_pending();
    }

    /// Takes up a link (or none: this PC's own library), leaving what is waiting alone.
    fn adopt(&self, link: Option<Link>) {
        *self.status.lock().unwrap() = Status {
            library_id: library_of(link.as_ref()),
            host_name: link.as_ref().map(|l| l.name.clone()),
            host: link.as_ref().map(|l| l.host.clone()),
            connected: link.is_none(),
            error: None,
            this_pc: pc_name(),
        };
        *self.link.write().unwrap() = link;
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    fn keep_pending(&self) {
        // One writer at a time, from reading the list to replacing the file: two at
        // once could leave the older list on disk.
        let _writing = self.pending_io.lock().unwrap();
        let p = self.pending.lock().unwrap().clone();
        if p.is_empty() {
            let _ = std::fs::remove_file(&self.pending_file);
        } else if let Ok(s) = serde_json::to_string(&p) {
            // Whole or not at all: a half-written list would lose every place in it.
            let tmp = self.pending_file.with_extension("json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &self.pending_file);
            }
        }
    }

    /// Sends the places saved while the host was out of reach, unless the host has had
    /// that episode or book played on since (on itself, or another PC).
    async fn replay(&self, app: &AppHandle) {
        // The library these are sent to is the one linked now, for every request made
        // here. If another is switched to meanwhile this stops: its episodes and books
        // only share numbers with the ones these are about.
        let Some(link) = self.link() else { return };
        let generation = self.generation.load(Ordering::SeqCst);
        let current = || self.generation.load(Ordering::SeqCst) == generation;
        let library = library_of(Some(&link));
        // Each stays on the list (and on disk) until the host has it.
        let mut waiting: Vec<(String, Pending)> =
            self.pending.lock().unwrap().iter().filter(|(_, p)| p.library == library).map(|(k, p)| (k.clone(), p.clone())).collect();
        if waiting.is_empty() {
            return;
        }
        // Done with one: off the list, unless a later place was saved for it meanwhile.
        let settled = |key: &str, at: i64| {
            let mut m = self.pending.lock().unwrap();
            if m.get(key).is_some_and(|q| q.at == at) {
                m.remove(key);
            }
        };
        // In the order they were made; each item is compared with the host as it was
        // before any of them, since sending one moves the host's "last played".
        waiting.sort_by_key(|(_, p)| p.at);
        let mut theirs_before: std::collections::HashMap<String, Option<i64>> = Default::default();
        for (key, p) in waiting {
            if !current() {
                return;
            }
            let (ask, id) = held_item(&p.cmd, &p.args);
            let item = format!("{ask}{id}");
            let theirs = match theirs_before.get(&item) {
                Some(t) => *t,
                None => {
                    let Ok(found) = self.call_on(app, &link, ask, &json!({ "id": id }), false).await else { continue };
                    let t = found.pointer("/book/lastPlayedAt").or_else(|| found.get("lastPlayedAt")).and_then(Value::as_i64);
                    theirs_before.insert(item, t);
                    t
                }
            };
            if !current() {
                return;
            }
            if theirs.is_some_and(|t| t >= p.at) {
                log::info!("not sending an old place for {key}: it has been played on since");
                settled(&key, p.at);
                continue;
            }
            if self.call_on(app, &link, &p.cmd, &p.args, false).await.is_ok() && current() {
                settled(&key, p.at);
            }
        }
        if current() {
            self.keep_pending();
        }
    }

    fn save(&self) {
        match self.link() {
            Some(l) => {
                if let Ok(s) = serde_json::to_string_pretty(&l) {
                    let _ = std::fs::write(&self.file, s);
                }
            }
            None => {
                let _ = std::fs::remove_file(&self.file);
            }
        }
    }

    fn note(&self, app: &AppHandle, connected: bool, error: Option<String>) {
        let changed = {
            let mut s = self.status.lock().unwrap();
            let changed = s.connected != connected || s.error != error;
            s.connected = connected;
            s.error = error;
            if let Some(l) = self.link() {
                s.host = Some(l.host);
            }
            changed
        };
        if changed {
            let _ = app.emit("remote-status", self.status());
        }
    }

    fn not_reached(&self, e: &reqwest::Error) -> String {
        let name = self.link().map(|l| l.name).unwrap_or_default();
        if e.is_timeout() {
            format!("{name} took too long to answer")
        } else {
            format!("Can't reach {name}. Is it on, with Undertone running?")
        }
    }

    /// Whether the host is known to be out of reach right now (not merely not yet tried).
    pub fn offline(&self) -> bool {
        let s = self.status.lock().unwrap();
        !s.connected && s.error.is_some()
    }

    /// Holds a save of your place to send when the host answers again.
    pub fn hold(&self, cmd: &str, args: &Value) {
        if let Some(key) = place_key(cmd, args) {
            let p = Pending { library: self.library_id(), cmd: cmd.to_string(), args: args.clone(), at: now_secs() };
            self.pending.lock().unwrap().insert(key, p);
            self.keep_pending();
        }
    }

    /// A request to the host for a file or a picture (`kind` is media or thumb).
    pub fn request(&self, kind: &str, path: &str, query: Option<&str>) -> Option<reqwest::RequestBuilder> {
        let link = self.link()?;
        let mut url = format!("{}/{kind}/{path}", link.base());
        if let Some(q) = query.filter(|q| !q.is_empty()) {
            url.push('?');
            url.push_str(q);
        }
        Some(self.http.get(url).bearer_auth(&link.token).header(PROTOCOL_HEADER, PROTOCOL).timeout(Duration::from_secs(90)))
    }

    /// Sends one library command to the host.
    pub async fn call(&self, app: &AppHandle, cmd: &str, args: &Value) -> R<Value> {
        let Some(link) = self.link() else { return Err("not using another PC's library".into()) };
        self.call_on(app, &link, cmd, args, true).await
    }

    /// Sends one library command to the PC a link is with. With `hold`, a save of your
    /// place that doesn't get there is kept to send later.
    async fn call_on(&self, app: &AppHandle, link: &Link, cmd: &str, args: &Value, hold: bool) -> R<Value> {
        // A feed being added, or the directory searched, can take a while.
        let wait = if matches!(cmd, "subscribe" | "search_directory" | "import_opml_text") { 90 } else { 30 };
        let resp = self
            .http
            .post(format!("{}/call", link.base()))
            .bearer_auth(&link.token)
            .header(PROTOCOL_HEADER, PROTOCOL)
            .json(&json!({"cmd": cmd, "args": args}))
            .timeout(Duration::from_secs(wait))
            .send()
            .await;
        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                let msg = self.not_reached(&e);
                if e.is_connect() {
                    self.note(app, false, Some(msg.clone()));
                }
                // Kept for the library it was meant for, if that is still the one in use.
                let library = library_of(Some(link));
                if let Some(key) = place_key(cmd, args).filter(|_| hold && library == self.library_id()) {
                    let p = Pending { library, cmd: cmd.to_string(), args: args.clone(), at: now_secs() };
                    self.pending.lock().unwrap().insert(key, p);
                    self.keep_pending();
                }
                return Err(msg);
            }
        };
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            let msg = format!("This PC is no longer paired with {}. Pair it again in Settings.", link.name);
            self.note(app, false, Some(msg.clone()));
            return Err(msg);
        }
        let body = resp.bytes().await.map_err(|e| self.not_reached(&e))?;
        if status.is_success() {
            serde_json::from_slice(&body).map_err(err)
        } else {
            Err(String::from_utf8_lossy(&body).to_string())
        }
    }

    /// Fetches a file (or a piece of one) or a picture from the host for the player.
    pub async fn fetch(&self, kind: &str, path: &str, query: Option<&str>, range: Option<&str>) -> http::Response<Vec<u8>> {
        let fail = |status: u16, msg: String| {
            http::Response::builder()
                .status(status)
                .header("Access-Control-Allow-Origin", "*")
                .header("Content-Type", "text/plain")
                .body(msg.into_bytes())
                .unwrap()
        };
        let Some(link) = self.link() else { return fail(404, "no library".into()) };
        let mut url = format!("{}/{kind}/{path}", link.base());
        if let Some(q) = query.filter(|q| !q.is_empty()) {
            url.push('?');
            url.push_str(q);
        }
        let mut req = self.http.get(url).bearer_auth(&link.token).header(PROTOCOL_HEADER, PROTOCOL).timeout(Duration::from_secs(60));
        if let Some(r) = range {
            req = req.header("Range", r);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return fail(502, self.not_reached(&e)),
        };
        let mut out = http::Response::builder().status(resp.status().as_u16());
        for (k, v) in resp.headers() {
            let k = k.as_str();
            if matches!(k, "content-type" | "content-range" | "accept-ranges" | "cache-control") {
                out = out.header(k, v.as_bytes());
            }
        }
        match resp.bytes().await {
            Ok(b) => out.header("Access-Control-Allow-Origin", "*").body(b.to_vec()).unwrap(),
            Err(e) => fail(502, self.not_reached(&e)),
        }
    }
}

/// Whether a `media://` or `thumb://` request (its query) was made for the library in
/// use: a page loaded for another one may still ask for a moment after a switch.
pub fn same_library(st: &App, query: Option<&str>) -> bool {
    let tag = query.and_then(|q| q.split('&').find_map(|p| p.strip_prefix("lib=")));
    tag.is_none_or(|t| t == st.remote.library_id())
}

pub fn gone() -> http::Response<Vec<u8>> {
    http::Response::builder()
        .status(410)
        .header("Access-Control-Allow-Origin", "*")
        .body(b"the library changed".to_vec())
        .unwrap()
}

/// Runs a library command: here, or on the PC whose library this one uses.
pub async fn library(app: &AppHandle, cmd: &str, args: Value) -> R<Value> {
    let st = app.state::<Arc<App>>().inner().clone();
    if st.remote.link().is_some() {
        // Known to be out of reach: what is kept on this PC answers, without waiting.
        if st.remote.offline() {
            if let Some(answer) = st.kept.offline(app, &st, cmd, &args) {
                return answer;
            }
        }
        return match st.remote.call(app, cmd, &args).await {
            Ok(v) => {
                st.kept.observe(app, &st, cmd, &args, &v);
                Ok(v)
            }
            Err(e) if st.remote.offline() => st.kept.offline(app, &st, cmd, &args).unwrap_or(Err(e)),
            Err(e) => Err(e),
        };
    }
    dispatch(app, cmd, &args).await
}

/// Whether this PC is using another PC's library.
pub fn using_other(app: &AppHandle) -> bool {
    app.state::<Arc<App>>().remote.link().is_some()
}

/// Notes what is in the player, in the library `library` (if it is still the one in use).
pub fn set_deck(app: &AppHandle, library_id: String, kind: &'static str, id: i64) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if app.state::<Arc<App>>().remote.library_id() != library_id {
            return;
        }
        if let Err(e) = library(&app, "set_deck", json!({"kind": kind, "id": id})).await {
            log::debug!("couldn't note what is playing: {e}");
        }
    });
}

/// Like `library`, but waits for it from code that isn't async (quitting, Windows
/// shutting down), for at most `secs`.
pub fn library_blocking(app: &AppHandle, cmd: &'static str, args: Value, secs: u64) {
    let app = app.clone();
    let worker = std::thread::spawn(move || {
        tauri::async_runtime::block_on(async move {
            let _ = tokio::time::timeout(Duration::from_secs(secs), library(&app, cmd, args)).await;
        })
    });
    let _ = worker.join();
}

fn arg<T: serde::de::DeserializeOwned>(a: &Value, k: &str) -> R<T> {
    serde_json::from_value(a.get(k).cloned().unwrap_or(Value::Null)).map_err(|e| format!("{k}: {e}"))
}
fn ok<T: Serialize>(v: T) -> R<Value> {
    serde_json::to_value(v).map_err(err)
}

/// Runs a library command against this PC's own library. Both the window's calls (by
/// way of `lib_call`) and other PCs' calls come through here.
pub async fn dispatch(app: &AppHandle, cmd: &str, a: &Value) -> R<Value> {
    use crate::*;
    let s = || app.state::<Arc<App>>();
    let h = || app.clone();
    match cmd {
        "list_podcasts" => ok(list_podcasts(s()).await?),
        "get_podcast" => ok(get_podcast(s(), arg(a, "id")?).await?),
        "podcast_episodes" => ok(podcast_episodes(
            s(),
            arg(a, "podcastId")?,
            arg(a, "unplayedOnly")?,
            arg(a, "oldestFirst")?,
            arg(a, "offset")?,
            arg(a, "limit")?,
        )
        .await?),
        "latest_episodes" => ok(latest_episodes(s(), arg(a, "offset")?, arg(a, "limit")?).await?),
        "inbox" => ok(inbox(s(), arg(a, "dismissed")?, arg(a, "before")?, arg(a, "limit")?, arg(a, "days")?).await?),
        "inbox_count" => ok(inbox_count(s(), arg(a, "days")?).await?),
        "set_dismissed" => {
            let r = ok(set_dismissed(s(), arg(a, "ids")?, arg(a, "dismissed")?).await?);
            let _ = app.emit("inbox-changed", ());
            r
        }
        "dismiss_inbox" => {
            let r = ok(dismiss_inbox(s(), arg(a, "from")?, arg(a, "to")?, arg(a, "podcastId")?, arg(a, "days")?).await?);
            let _ = app.emit("inbox-changed", ());
            r
        }
        "in_progress" => ok(in_progress(s()).await?),
        "history" => ok(history(s()).await?),
        "get_episode" => ok(get_episode(s(), arg(a, "id")?).await?),
        "search" => ok(search(s(), arg(a, "q")?).await?),
        "get_queue" => ok(get_queue(s()).await?),
        "queue_add" => ok(queue_add(h(), s(), arg(a, "episodeId")?, arg(a, "next")?).await?),
        "queue_remove" => ok(queue_remove(h(), s(), arg(a, "episodeId")?).await?),
        "queue_set" => ok(queue_set(h(), s(), arg(a, "ids")?).await?),
        "save_progress" => {
            let id: i64 = arg(a, "episodeId")?;
            let position: f64 = arg(a, "position")?;
            save_progress(s(), id, position, arg(a, "duration")?).await?;
            let _ = app.emit("progress-changed", json!({"kind": "podcast", "id": id, "position": position, "at": now_secs()}));
            ok(())
        }
        "set_played" => ok(set_played(h(), s(), arg(a, "episodeId")?, arg(a, "played")?).await?),
        "mark_all_played" => ok(mark_all_played(h(), s(), arg(a, "podcastId")?).await?),
        "restore_unplayed" => ok(restore_unplayed(h(), s(), arg(a, "items")?).await?),
        "subscribe" => ok(subscribe(h(), s(), arg(a, "feedUrl")?).await?),
        "unsubscribe" => ok(unsubscribe(h(), s(), arg(a, "podcastId")?).await?),
        "refresh" => ok(refresh(h(), arg(a, "podcastId")?).await?),
        "search_directory" => ok(search_directory(s(), arg(a, "term")?).await?),
        "set_podcast_speed" => ok(set_podcast_speed(s(), arg(a, "podcastId")?, arg(a, "speed")?).await?),
        "set_podcast_options" => ok(set_podcast_options(
            s(),
            arg(a, "podcastId")?,
            arg(a, "trim")?,
            arg(a, "skipIntro")?,
            arg(a, "skipOutro")?,
            arg(a, "autoQueue")?,
            arg(a, "skipInbox")?,
        )
        .await?),
        "get_analysis" => ok(get_analysis(s(), arg(a, "episodeId")?, arg(a, "from")?).await?),
        "episode_chapters" => ok(episode_chapters(s(), arg(a, "episodeId")?).await?),
        "next_auto" => ok(next_auto(s(), arg(a, "after")?).await?),
        "add_stats" => ok(add_stats(s(), arg(a, "deltas")?).await?),
        "get_stats" => ok(get_stats(s()).await?),
        "download_episode" => ok(download_episode(s(), arg(a, "episodeId")?).await?),
        "delete_download" => ok(delete_download(s(), arg(a, "episodeId")?).await?),
        "active_downloads" => ok(active_downloads(s()).await?),
        "list_books" => ok(list_books(s()).await?),
        "get_book" => ok(get_book(s(), arg(a, "id")?).await?),
        "scan_books" => ok(scan_books(h()).await?),
        "save_book_progress" => {
            let id: i64 = arg(a, "bookId")?;
            let position: f64 = arg(a, "position")?;
            let file_id: Option<i64> = arg(a, "fileId")?;
            let offset: f64 = arg(a, "offset")?;
            save_book_progress(s(), id, position, file_id, offset).await?;
            let _ = app.emit(
                "progress-changed",
                json!({"kind": "book", "id": id, "position": position, "fileId": file_id, "offset": offset, "at": now_secs()}),
            );
            ok(())
        }
        "set_book_finished" => ok(set_book_finished(h(), s(), arg(a, "bookId")?, arg(a, "finished")?).await?),
        "set_book_options" => ok(set_book_options(s(), arg(a, "bookId")?, arg(a, "speed")?, arg(a, "trim")?).await?),
        "set_book_hidden" => ok(set_book_hidden(h(), s(), arg(a, "bookId")?, arg(a, "hidden")?).await?),
        "add_bookmark" => ok(add_bookmark(s(), arg(a, "bookId")?, arg(a, "position")?, arg(a, "note")?).await?),
        "delete_bookmark" => ok(delete_bookmark(s(), arg(a, "id")?).await?),
        "next_in_series" => ok(next_in_series(s(), arg(a, "bookId")?).await?),
        "resume_state" => ok(resume_state(s()).await?),
        // What is in the player: kept by the library, so it follows you between PCs.
        "set_deck" => {
            let id: i64 = arg(a, "id")?;
            let kind: String = arg(a, "kind")?;
            let db = &s().db;
            match kind.as_str() {
                "podcast" => db.set_state("deck.episode", Some(&id.to_string())),
                "book" => db.set_state("deck.book", Some(&id.to_string())),
                _ => return Err("unknown deck".into()),
            }
            db.set_state("deck.active", Some(&kind));
            ok(())
        }
        "import_opml_text" => ok(import_xml(app, &arg::<String>(a, "xml")?).await?),
        "export_opml_text" => {
            let feeds = s().db.all_feeds().map_err(err)?;
            ok(feeds::build_opml(&feeds))
        }
        _ => Err(format!("unknown library command {cmd}")),
    }
}

/// The window's one way into the library. `library` is the library id the window was
/// loaded with: a call meant for one library is refused once another is in use.
#[tauri::command]
pub async fn lib_call(app: AppHandle, cmd: String, args: Option<Value>, library: Option<String>) -> R<Value> {
    let st = app.state::<Arc<App>>().inner().clone();
    if let Some(l) = library {
        if l != st.remote.library_id() {
            return Err("The library changed; this window is reloading.".into());
        }
    }
    self::library(&app, &cmd, args.unwrap_or(Value::Null)).await
}

#[tauri::command]
pub async fn remote_status(app: AppHandle) -> R<Status> {
    Ok(app.state::<Arc<App>>().remote.status())
}

/// A PC that answered on the network.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub name: String,
    #[serde(default)]
    pub host: String,
    pub port: u16,
    pub version: String,
    pub protocol: u32,
}

/// Asks the network which PCs are sharing a library.
#[tauri::command]
pub async fn remote_find() -> R<Vec<Found>> {
    let sock = tokio::net::UdpSocket::bind("0.0.0.0:0").await.map_err(err)?;
    sock.set_broadcast(true).map_err(err)?;
    let dport = discovery_port();
    let mut targets: Vec<SocketAddr> = vec![SocketAddr::from(([255, 255, 255, 255], dport)), SocketAddr::from(([127, 0, 0, 1], dport))];
    targets.extend(subnet_broadcasts().into_iter().map(|ip| SocketAddr::from((ip, dport))));
    let mut found: Vec<Found> = Vec::new();
    for round in 0..2 {
        for t in &targets {
            let _ = sock.send_to(HELLO, t).await;
        }
        let until = Instant::now() + Duration::from_millis(if round == 0 { 700 } else { 900 });
        let mut buf = [0u8; 2048];
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match tokio::time::timeout(left, sock.recv_from(&mut buf)).await {
                Ok(Ok((n, from))) => {
                    if let Ok(mut f) = serde_json::from_slice::<Found>(&buf[..n]) {
                        f.host = from.ip().to_string();
                        // The same PC answers on each of its addresses: keep a private one,
                        // and prefer anything over loopback.
                        if let Some(prev) = found.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&f.name) && p.port == f.port) {
                            if prev.host.starts_with("127.") && !f.host.starts_with("127.") {
                                *prev = f;
                            }
                        } else {
                            found.push(f);
                        }
                    }
                }
                _ => break,
            }
        }
    }
    Ok(found)
}

/// The broadcast address of each network this PC is on, so a PC is found even when the
/// default broadcast goes out of a VPN.
fn subnet_broadcasts() -> Vec<std::net::Ipv4Addr> {
    let mut out: Vec<std::net::Ipv4Addr> = Vec::new();
    for (a, m) in interfaces() {
        let b = std::net::Ipv4Addr::from(u32::from(a) | !u32::from(m));
        if nearby(IpAddr::V4(b)) && !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// This PC's addresses on the home network, for typing in on the other PC: not those of
/// VPNs and virtual adapters (WSL, Hyper-V), which another PC can't reach it on.
fn addresses() -> Vec<String> {
    let mut v: Vec<std::net::Ipv4Addr> =
        interfaces_named().into_iter().filter(|(name, a, _)| nearby(IpAddr::V4(*a)) && !a.is_loopback() && !virtual_adapter(name)).map(|(_, a, _)| a).collect();
    // Home routers mostly hand out 192.168.x.x: those first.
    v.sort_by_key(|a| (a.octets()[0] != 192, *a));
    v.dedup();
    v.into_iter().map(|a| a.to_string()).collect()
}

fn virtual_adapter(name: &str) -> bool {
    let n = name.to_lowercase();
    ["vethernet", "vpn", "virtual", "wsl", "hyper-v", "vmware", "virtualbox", "tailscale", "zerotier", "loopback", "bluetooth", "unknown adapter"]
        .iter()
        .any(|k| n.contains(k))
}

/// Each network adapter's IPv4 address and mask.
fn interfaces() -> Vec<(std::net::Ipv4Addr, std::net::Ipv4Addr)> {
    interfaces_named().into_iter().map(|(_, a, m)| (a, m)).collect()
}

/// Each network adapter's name, IPv4 address and mask, as `ipconfig` shows them.
fn interfaces_named() -> Vec<(String, std::net::Ipv4Addr, std::net::Ipv4Addr)> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("ipconfig").creation_flags(0x0800_0000).output();
        let Ok(out) = out else { return Vec::new() };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut found = Vec::new();
        let mut addr: Option<std::net::Ipv4Addr> = None;
        let mut adapter = String::new();
        for line in text.lines() {
            // An adapter's heading starts at the left edge and ends with a colon.
            if !line.starts_with(' ') && line.trim_end().ends_with(':') {
                adapter = line.trim_end().trim_end_matches(':').to_string();
                addr = None;
                continue;
            }
            let Some((_, value)) = line.split_once(':') else { continue };
            let value = value.trim().trim_end_matches("(Preferred)");
            let Ok(ip) = value.parse::<std::net::Ipv4Addr>() else { continue };
            let lower = line.to_lowercase();
            if lower.contains("ipv4") {
                addr = Some(ip);
            } else if lower.contains("subnet") {
                if let Some(a) = addr.take() {
                    found.push((adapter.clone(), a, ip));
                }
            }
        }
        found
    }
    #[cfg(not(windows))]
    Vec::new()
}

fn host_and_port(input: &str) -> (String, u16) {
    let t = input.trim().trim_start_matches("http://").trim_end_matches('/');
    if let Ok(sa) = t.parse::<SocketAddr>() {
        return (sa.ip().to_string(), sa.port());
    }
    if let Some((h, p)) = t.rsplit_once(':') {
        if !h.contains(':') {
            if let Ok(p) = p.parse() {
                return (h.to_string(), p);
            }
        }
    }
    (t.trim_matches(|c| c == '[' || c == ']').to_string(), port())
}

/// Settings that belong to the PC itself, not to the person: never copied across.
fn keep_local(theirs: &mut crate::settings::Settings, ours: &crate::settings::Settings) {
    theirs.book_folders = ours.book_folders.clone();
    theirs.pinned_app = ours.pinned_app.clone();
    theirs.start_hidden = ours.start_hidden;
    theirs.check_updates = ours.check_updates;
    theirs.cache_limit_gb = ours.cache_limit_gb;
    theirs.share_library = ours.share_library;
}

/// Pairs with a PC sharing its library, using the code it shows, and starts using that
/// library. With `copy_settings`, its settings come across too (all but the ones that
/// belong to this PC: folders, the pinned app, starting in the tray, updates, space).
#[tauri::command]
pub async fn remote_pair(app: AppHandle, host: String, code: String, copy_settings: bool) -> R<Status> {
    let st = app.state::<Arc<App>>().inner().clone();
    let (host, port) = host_and_port(&host);
    if host.is_empty() {
        return Err("Enter the other PC's name or address.".into());
    }
    let probe = Link { host: host.clone(), port, token: String::new(), name: host.clone() };
    let http = &st.remote.http;
    let no_answer = |e: reqwest::Error| {
        log::info!("pairing: {host} didn't answer: {e}");
        format!(
            "{host} didn't answer. Check that Undertone is running there with \"Let other PCs use this library\" turned on, \
             and that its firewall lets Undertone through."
        )
    };
    let hello: Value = http
        .get(format!("{}/hello", probe.base()))
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .map_err(no_answer)?
        .json()
        .await
        .map_err(|_| format!("Something at {host} answered, but it isn't Undertone."))?;
    let protocol = hello.get("protocol").and_then(Value::as_u64).unwrap_or(0) as u32;
    let name = hello.get("name").and_then(Value::as_str).unwrap_or(&host).to_string();
    let version = hello.get("version").and_then(Value::as_str).unwrap_or("?").to_string();
    if protocol != PROTOCOL {
        return Err(format!(
            "{name} has Undertone {version}, which can't share with this version ({}). Update both to the same version.",
            env!("CARGO_PKG_VERSION")
        ));
    }
    let resp = http
        .post(format!("{}/pair", probe.base()))
        .json(&json!({"code": code.trim(), "device": pc_name()}))
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(no_answer)?;
    if !resp.status().is_success() {
        return Err(resp.text().await.unwrap_or_else(|_| "Pairing didn't work.".into()));
    }
    let paired: Value = resp.json().await.map_err(err)?;
    let token = paired.get("token").and_then(Value::as_str).ok_or("Pairing didn't work.")?.to_string();
    let link = Link { host: host.clone(), port, token, name: name.clone() };

    if copy_settings {
        let theirs = http
            .get(format!("{}/settings", link.base()))
            .bearer_auth(&link.token)
            .header(PROTOCOL_HEADER, PROTOCOL)
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .ok()
            .and_then(|r| r.error_for_status().ok());
        let theirs = match theirs {
            Some(r) => r.json::<crate::settings::Settings>().await.ok(),
            None => None,
        };
        if let Some(mut theirs) = theirs {
            keep_local(&mut theirs, &st.settings());
            crate::apply_settings(&app, theirs).await;
            log::info!("copied settings from {name}");
        }
    }

    log::info!("now using the library on {name} ({host}:{port})");
    st.remote.set_link(Some(link));
    st.remote.save();
    apply_sharing(&app);
    start_events(&app);
    reload_windows(&app);
    Ok(st.remote.status())
}

/// Stops using another PC's library and goes back to this PC's own.
#[tauri::command]
pub async fn remote_disconnect(app: AppHandle) -> R<Status> {
    let st = app.state::<Arc<App>>().inner().clone();
    if let Some(l) = st.remote.link() {
        // Tell it to forget this PC; if it can't be reached it can be removed there.
        let _ = st.remote.http.post(format!("{}/unpair", l.base())).bearer_auth(&l.token).header(PROTOCOL_HEADER, PROTOCOL).timeout(Duration::from_secs(4)).send().await;
        log::info!("stopped using the library on {}", l.name);
    }
    st.remote.set_link(None);
    st.remote.save();
    apply_sharing(&app);
    reload_windows(&app);
    Ok(st.remote.status())
}

/// Both windows start again, against the library now in use.
fn reload_windows(app: &AppHandle) {
    for (_, w) in app.webview_windows() {
        let _ = w.eval("location.reload()");
    }
}

/// Listens to the host's library events and passes them to this PC's windows, for as
/// long as the link lasts. Reconnects by itself, finding the host again by name if its
/// address has changed.
pub fn start_events(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app.state::<Arc<App>>().inner().clone();
        let generation = st.remote.generation.load(Ordering::SeqCst);
        let live = || st.remote.generation.load(Ordering::SeqCst) == generation;
        let mut wait = 1u64;
        let mut fails = 0u32;
        while live() {
            let Some(link) = st.remote.link() else { return };
            let resp = st.remote.http.get(format!("{}/events", link.base())).bearer_auth(&link.token).header(PROTOCOL_HEADER, PROTOCOL).send().await;
            let error = match resp {
                Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => {
                    Some(format!("This PC is no longer paired with {}. Pair it again in Settings.", link.name))
                }
                Ok(r) if r.status() == reqwest::StatusCode::CONFLICT => Some(r.text().await.unwrap_or_default()),
                Ok(r) if r.status().is_success() => {
                    st.remote.note(&app, true, None);
                    st.remote.replay(&app).await;
                    wait = 1;
                    fails = 0;
                    // Anything may have changed while out of touch.
                    for e in ["library-changed", "books-changed", "queue-changed"] {
                        let _ = app.emit(e, ());
                    }
                    let why = relay(&app, r, &live).await;
                    if !live() {
                        return;
                    }
                    Some(why)
                }
                Ok(r) => Some(format!("{} answered {}", link.name, r.status())),
                Err(e) => Some(st.remote.not_reached(&e)),
            };
            st.remote.note(&app, false, error);
            fails += 1;
            // Its address may have changed: look for it by name.
            if fails.is_multiple_of(3) {
                if let Ok(found) = remote_find().await {
                    if let Some(f) = found.iter().find(|f| f.name.eq_ignore_ascii_case(&link.name) && f.host != link.host) {
                        let mut l = link.clone();
                        l.host = f.host.clone();
                        l.port = f.port;
                        // Anything on the network can answer to a name. The token only goes
                        // to an address that shows it already holds it.
                        let proven = holds_token(&st.remote.http, &l).await;
                        if proven && live() {
                            log::info!("{} is now at {}", link.name, f.host);
                            *st.remote.link.write().unwrap() = Some(l);
                            st.remote.save();
                            continue;
                        }
                        if !proven {
                            log::warn!("something at {} answers to the name {}, but didn't show it is the paired PC: not used", f.host, link.name);
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = (wait * 2).min(30);
        }
    });
}

/// Whether the PC at this address holds the link's token, asked without sending it.
async fn holds_token(http: &reqwest::Client, link: &Link) -> bool {
    let nonce = random_hex(16);
    let url = format!("{}/hello?n={nonce}&k={}", link.base(), token_tag(&link.token));
    let Ok(resp) = http.get(url).timeout(Duration::from_secs(6)).send().await else { return false };
    let Ok(hello) = resp.json::<Value>().await else { return false };
    hello.get("proof").and_then(Value::as_str).is_some_and(|p| same(p, &proof(&link.token, &nonce)))
}

/// Reads the host's event stream (server-sent events) until it ends. Returns why.
async fn relay(app: &AppHandle, resp: reqwest::Response, live: &impl Fn() -> bool) -> String {
    use futures_util::StreamExt;
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    loop {
        // The host sends a keep-alive every 15 seconds; silence for longer means it's gone.
        let next = match tokio::time::timeout(Duration::from_secs(40), stream.next()).await {
            Err(_) => return "lost touch".into(),
            Ok(None) => return "it stopped sharing, or closed".into(),
            Ok(Some(Err(e))) => return format!("lost touch ({e})"),
            Ok(Some(Ok(b))) => b,
        };
        if !live() {
            return "switched".into();
        }
        buf.extend_from_slice(&next);
        while let Some(end) = buf.windows(2).position(|w| w == b"\n\n") {
            let block: Vec<u8> = buf.drain(..end + 2).collect();
            let text = String::from_utf8_lossy(&block);
            let (mut name, mut data) = (None, String::new());
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("event:") {
                    name = Some(v.trim().to_string());
                } else if let Some(v) = line.strip_prefix("data:") {
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(v.strip_prefix(' ').unwrap_or(v));
                }
            }
            let Some(name) = name else { continue };
            if name == "resync" {
                for e in ["library-changed", "books-changed", "queue-changed"] {
                    let _ = app.emit(e, ());
                }
            } else if LIBRARY_EVENTS.contains(&name.as_str()) {
                let payload: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                let _ = app.emit(&name, payload);
            }
        }
    }
}

// ---------- sharing this PC's library ----------

/// A PC that has been paired with this one.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    name: String,
    token: String,
    paired_at: i64,
    last_seen: Option<i64>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    id: String,
    name: String,
    paired_at: i64,
    last_seen: Option<i64>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SharingView {
    on: bool,
    /// Sharing is on and the server is answering.
    running: bool,
    error: Option<String>,
    name: String,
    port: u16,
    /// Its addresses on the network, for typing in when it can't be found.
    addresses: Vec<String>,
    devices: Vec<DeviceView>,
    /// The pairing code on show, and the seconds it has left.
    code: Option<String>,
    code_left: Option<u64>,
}

struct Code {
    code: String,
    made: Instant,
    wrong: u32,
}

pub struct Host {
    file: PathBuf,
    devices: Mutex<Vec<Device>>,
    code: Mutex<Option<Code>>,
    /// The server and the discovery responder, while sharing.
    tasks: Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    error: Mutex<Option<String>>,
    /// The library's events, for the PCs listening.
    events: tokio::sync::broadcast::Sender<(String, String)>,
    /// Bumped when sharing stops, which ends every event stream.
    generation: AtomicU64,
    /// The episode each PC using this library last started, so its download isn't
    /// cleared away while it plays there.
    elsewhere: Mutex<std::collections::HashMap<String, (i64, Instant)>>,
}

impl Host {
    /// Episodes being played on other PCs (started within the last day).
    pub fn playing_elsewhere(&self) -> Vec<i64> {
        let mut m = self.elsewhere.lock().unwrap();
        m.retain(|_, (_, t)| t.elapsed() < Duration::from_secs(86_400));
        m.values().map(|(id, _)| *id).collect()
    }

    pub fn load(config_dir: &Path) -> Host {
        let file = config_dir.join("devices.json");
        let devices = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let (events, _) = tokio::sync::broadcast::channel(256);
        Host {
            file,
            devices: Mutex::new(devices),
            code: Mutex::new(None),
            tasks: Mutex::new(Vec::new()),
            error: Mutex::new(None),
            events,
            generation: AtomicU64::new(0),
            elsewhere: Mutex::new(Default::default()),
        }
    }

    /// Writes the device list. Called with the list's lock held, so writes land in order.
    fn save(&self, devices: &[Device]) {
        if let Ok(s) = serde_json::to_string_pretty(devices) {
            let tmp = self.file.with_extension("json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &self.file);
            }
        }
    }

    fn paired(&self, id: &str) -> bool {
        self.devices.lock().unwrap().iter().any(|d| d.id == id)
    }

    fn running(&self) -> bool {
        self.tasks.lock().unwrap().iter().any(|t| !t.inner().is_finished())
    }

    fn view(&self, on: bool) -> SharingView {
        let mut code = self.code.lock().unwrap();
        if code.as_ref().is_some_and(|c| c.made.elapsed() >= CODE_LIFE) {
            *code = None;
        }
        SharingView {
            on,
            running: self.running(),
            error: self.error.lock().unwrap().clone(),
            name: pc_name(),
            port: port(),
            addresses: addresses(),
            devices: self
                .devices
                .lock()
                .unwrap()
                .iter()
                .map(|d| DeviceView { id: d.id.clone(), name: d.name.clone(), paired_at: d.paired_at, last_seen: d.last_seen })
                .collect(),
            code: code.as_ref().map(|c| c.code.clone()),
            code_left: code.as_ref().map(|c| CODE_LIFE.saturating_sub(c.made.elapsed()).as_secs()),
        }
    }

    /// The device a token belongs to, noting that it has been seen.
    fn check(&self, token: &str) -> Option<String> {
        let mut devices = self.devices.lock().unwrap();
        let d = devices.iter_mut().find(|d| same(&d.token, token))?;
        let now = now_secs();
        let stale = d.last_seen.is_none_or(|t| now - t > 3600);
        d.last_seen = Some(now);
        let id = d.id.clone();
        if stale {
            self.save(&devices);
        }
        Some(id)
    }

    fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

/// Passes the library's own events to the PCs using it. Set up once, at startup.
pub fn watch_events(app: &AppHandle) {
    let st = app.state::<Arc<App>>().inner().clone();
    for name in LIBRARY_EVENTS {
        let tx = st.host.events.clone();
        let n = name.to_string();
        let remote = st.clone();
        app.listen_any(*name, move |e| {
            // Events passed on from another PC's library aren't ours to pass on.
            if remote.remote.link().is_none() && tx.receiver_count() > 0 {
                let _ = tx.send((n.clone(), e.payload().to_string()));
            }
        });
    }
}

/// Starts or stops sharing to match the settings.
pub fn apply_sharing(app: &AppHandle) {
    let st = app.state::<Arc<App>>().inner().clone();
    // While this PC uses another PC's library it has none of its own to share.
    let on = st.settings().share_library && st.remote.link().is_none();
    if !on {
        if st.host.running() {
            log::info!("stopped sharing the library");
        }
        st.host.stop();
        *st.host.error.lock().unwrap() = None;
        return;
    }
    if st.host.running() {
        return;
    }
    st.host.stop();
    let port = port();
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = match std::net::TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("Couldn't share on port {port}: {e}. Is another copy of Undertone sharing?");
            log::warn!("{msg}");
            *st.host.error.lock().unwrap() = Some(msg);
            let _ = app.emit("sharing-changed", ());
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    *st.host.error.lock().unwrap() = None;
    let router = router(app.clone());
    let server = tauri::async_runtime::spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        if let Err(e) = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await {
            log::warn!("the sharing server stopped: {e}");
        }
    });
    let responder = tauri::async_runtime::spawn(answer_finders(port));
    *st.host.tasks.lock().unwrap() = vec![server, responder];
    log::info!("sharing the library on port {port}");
    let _ = app.emit("sharing-changed", ());
}

/// Tells PCs looking for a library that this one is here.
async fn answer_finders(port: u16) {
    let sock = match tokio::net::UdpSocket::bind(("0.0.0.0", discovery_port())).await {
        Ok(s) => s,
        Err(e) => {
            log::warn!("can't answer PCs looking for this one: {e}");
            return;
        }
    };
    let reply = serde_json::to_vec(&json!({
        "name": pc_name(),
        "port": port,
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": PROTOCOL,
    }))
    .unwrap_or_default();
    let mut buf = [0u8; 64];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf).await else { continue };
        if nearby(from.ip()) && buf[..n].starts_with(HELLO) {
            let _ = sock.send_to(&reply, from).await;
        }
    }
}

#[tauri::command]
pub async fn sharing_info(app: AppHandle) -> R<SharingView> {
    let st = app.state::<Arc<App>>();
    Ok(st.host.view(st.settings().share_library))
}

/// Shows a new pairing code (and forgets the old one).
#[tauri::command]
pub async fn sharing_code(app: AppHandle) -> R<SharingView> {
    let st = app.state::<Arc<App>>();
    let mut n = [0u8; 4];
    getrandom::fill(&mut n).map_err(err)?;
    let code = format!("{:06}", u32::from_le_bytes(n) % 1_000_000);
    *st.host.code.lock().unwrap() = Some(Code { code, made: Instant::now(), wrong: 0 });
    let _ = app.emit("sharing-changed", ());
    Ok(st.host.view(st.settings().share_library))
}

/// Unpairs a PC: it can't use this library any more.
#[tauri::command]
pub async fn sharing_forget(app: AppHandle, id: String) -> R<SharingView> {
    let st = app.state::<Arc<App>>();
    forget(&st.host, &id);
    Ok(st.host.view(st.settings().share_library))
}

fn forget(host: &Host, id: &str) {
    let mut devices = host.devices.lock().unwrap();
    devices.retain(|d| d.id != id);
    host.save(&devices);
    drop(devices);
    // Its event stream checks the token each time round; end them all to be sure.
    host.generation.fetch_add(1, Ordering::SeqCst);
}

// ---------- the server ----------

use axum::body::Body;
use axum::extract::{ConnectInfo, State as AxState};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

fn router(app: AppHandle) -> Router {
    Router::new()
        .route("/hello", get(hello))
        .route("/pair", post(pair))
        .route("/unpair", post(unpair))
        .route("/call", post(call))
        .route("/settings", get(settings))
        .route("/events", get(events))
        .route("/media/{*rest}", get(media))
        .route("/thumb/{*rest}", get(thumb))
        .with_state(app)
}

fn deny(status: StatusCode, msg: &str) -> Response {
    (status, msg.to_string()).into_response()
}

/// Lets a request through if it comes from nearby with a paired PC's token.
fn admit(app: &AppHandle, peer: SocketAddr, headers: &HeaderMap) -> Result<String, Response> {
    if !nearby(peer.ip()) {
        return Err(deny(StatusCode::FORBIDDEN, "only PCs on the same network"));
    }
    let st = app.state::<Arc<App>>();
    if !st.settings().share_library {
        return Err(deny(StatusCode::SERVICE_UNAVAILABLE, "this PC has stopped sharing its library"));
    }
    let theirs = headers.get(PROTOCOL_HEADER).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u32>().ok());
    if theirs != Some(PROTOCOL) {
        return Err(deny(
            StatusCode::CONFLICT,
            &format!("{} has a different version of Undertone ({}). Update both PCs to the same version.", pc_name(), env!("CARGO_PKG_VERSION")),
        ));
    }
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    st.host.check(token).ok_or_else(|| deny(StatusCode::UNAUTHORIZED, "not paired"))
}

async fn hello(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, uri: Uri) -> Response {
    if !nearby(peer.ip()) {
        return deny(StatusCode::FORBIDDEN, "only PCs on the same network");
    }
    let mut out = json!({"name": pc_name(), "version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL});
    // A paired PC that has found this one at a new address asks it to show it is the
    // same PC: `n` is a number it picked, `k` names its pairing.
    let asked: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect();
    if let (Some(n), Some(k)) = (asked.get("n"), asked.get("k")) {
        let st = app.state::<Arc<App>>();
        if n.len() <= 64 && st.settings().share_library {
            let devices = st.host.devices.lock().unwrap();
            if let Some(d) = devices.iter().find(|d| same(&token_tag(&d.token), k)) {
                out["proof"] = json!(proof(&d.token, n));
            }
        }
    }
    Json(out).into_response()
}

#[derive(Deserialize)]
struct PairReq {
    code: String,
    device: String,
}

async fn pair(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Json(req): Json<PairReq>) -> Response {
    if !nearby(peer.ip()) {
        return deny(StatusCode::FORBIDDEN, "only PCs on the same network");
    }
    let st = app.state::<Arc<App>>().inner().clone();
    if !st.settings().share_library {
        return deny(StatusCode::SERVICE_UNAVAILABLE, "That PC isn't sharing its library.");
    }
    {
        let mut code = st.host.code.lock().unwrap();
        let Some(c) = code.as_mut().filter(|c| c.made.elapsed() < CODE_LIFE) else {
            *code = None;
            return deny(
                StatusCode::FORBIDDEN,
                &format!("There's no pairing code showing on {}. Press \"Pair a PC\" there for a new one.", pc_name()),
            );
        };
        let given: String = req.code.chars().filter(|c| c.is_ascii_digit()).collect();
        if !same(&given, &c.code) {
            c.wrong += 1;
            if c.wrong >= CODE_TRIES {
                *code = None;
                return deny(StatusCode::FORBIDDEN, "That code isn't right, and has now stopped working. Make a new one.");
            }
            return deny(StatusCode::FORBIDDEN, "That code isn't right.");
        }
        *code = None;
    }
    let name: String = req.device.trim().chars().take(60).collect();
    let device = Device {
        id: random_hex(6),
        name: if name.is_empty() { peer.ip().to_string() } else { name },
        token: random_hex(32),
        paired_at: now_secs(),
        last_seen: Some(now_secs()),
    };
    let token = device.token.clone();
    log::info!("paired with {} at {}", device.name, peer.ip());
    {
        let mut devices = st.host.devices.lock().unwrap();
        // Pairing the same PC again replaces it, and ends the old pairing's streams.
        let before = devices.len();
        devices.retain(|d| !d.name.eq_ignore_ascii_case(&device.name));
        if devices.len() != before {
            st.host.generation.fetch_add(1, Ordering::SeqCst);
        }
        devices.push(device);
        st.host.save(&devices);
    }
    let _ = app.emit("sharing-changed", ());
    Json(json!({"token": token, "name": pc_name()})).into_response()
}

async fn unpair(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    match admit(&app, peer, &headers) {
        Ok(id) => {
            forget(&app.state::<Arc<App>>().host, &id);
            let _ = app.emit("sharing-changed", ());
            Json(json!(null)).into_response()
        }
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct CallReq {
    cmd: String,
    #[serde(default)]
    args: Value,
}

async fn call(
    AxState(app): AxState<AppHandle>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CallReq>,
) -> Response {
    let device = match admit(&app, peer, &headers) {
        Ok(d) => d,
        Err(r) => return r,
    };
    if req.cmd == "set_deck" {
        let st = app.state::<Arc<App>>();
        let mut m = st.host.elsewhere.lock().unwrap();
        match (req.args.get("kind").and_then(Value::as_str), req.args.get("id").and_then(Value::as_i64)) {
            (Some("podcast"), Some(id)) => {
                m.insert(device, (id, Instant::now()));
            }
            _ => {
                m.remove(&device);
            }
        }
        drop(m);
        crate::prefetch(&app);
    }
    match dispatch(&app, &req.cmd, &req.args).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => deny(StatusCode::BAD_REQUEST, &e),
    }
}

async fn settings(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if let Err(r) = admit(&app, peer, &headers) {
        return r;
    }
    let mut s = app.state::<Arc<App>>().settings();
    s.book_folders = None;
    Json(s).into_response()
}

async fn media(
    AxState(app): AxState<AppHandle>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = admit(&app, peer, &headers) {
        return r;
    }
    let id = uri.path().trim_start_matches("/media/").parse::<i64>();
    let repackaged = uri.query().is_some_and(|q| q.split('&').any(|p| p == "fmt=mp4"));
    let range = headers.get("range").and_then(|v| v.to_str().ok()).map(String::from);
    let media = app.state::<Arc<App>>().media.clone();
    let resp = match id {
        Ok(id) => media.serve(id, range.as_deref(), repackaged).await,
        Err(_) => return deny(StatusCode::NOT_FOUND, "no such file"),
    };
    resp.map(Body::from)
}

async fn thumb(
    AxState(app): AxState<AppHandle>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = admit(&app, peer, &headers) {
        return r;
    }
    let path = uri.path().trim_start_matches("/thumb/").to_string();
    let big = uri.query().is_some_and(|q| q.split('&').any(|p| p == "big"));
    let media = app.state::<Arc<App>>().media.clone();
    let resp = match (path.strip_prefix('b').map(str::parse::<i64>), path.parse::<i64>()) {
        (Some(Ok(id)), _) => media.book_thumb(id, big).await,
        (_, Ok(id)) => media.thumb(id).await,
        _ => return deny(StatusCode::NOT_FOUND, "no such picture"),
    };
    resp.map(Body::from)
}

async fn events(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use tokio::sync::broadcast::error::RecvError;
    let device = match admit(&app, peer, &headers) {
        Ok(d) => d,
        Err(r) => return r,
    };
    let st = app.state::<Arc<App>>().inner().clone();
    let rx = st.host.events.subscribe();
    let generation = st.host.generation.load(Ordering::SeqCst);
    let name = st.host.devices.lock().unwrap().iter().find(|d| d.id == device).map(|d| d.name.clone()).unwrap_or(device.clone());
    log::info!("{name} is listening to the library");
    let stream = futures_util::stream::unfold((rx, st, device), move |(mut rx, st, device)| async move {
        loop {
            if st.host.generation.load(Ordering::SeqCst) != generation || !st.host.paired(&device) {
                return None;
            }
            // Wake now and then to notice sharing stopping or the PC being unpaired.
            let got = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
            let ev = match got {
                Err(_) => continue,
                Ok(Ok((name, data))) => Event::default().event(name).data(data),
                Ok(Err(RecvError::Lagged(_))) => Event::default().event("resync").data("null"),
                Ok(Err(RecvError::Closed)) => return None,
            };
            return Some((Ok::<_, std::convert::Infallible>(ev), (rx, st, device)));
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearby_addresses() {
        for ok in ["127.0.0.1", "192.168.1.154", "10.0.0.5", "172.20.1.1", "169.254.3.4", "100.101.1.2", "::1", "fe80::1", "fd00::5", "::ffff:192.168.1.2"] {
            assert!(nearby(ok.parse().unwrap()), "{ok}");
        }
        for bad in ["8.8.8.8", "100.200.1.1", "2001:4860::8888", "::ffff:1.1.1.1"] {
            assert!(!nearby(bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn hosts_and_ports() {
        assert_eq!(host_and_port("2025DESKTOP"), ("2025DESKTOP".into(), port()));
        assert_eq!(host_and_port(" 192.168.1.154:5000 "), ("192.168.1.154".into(), 5000));
        assert_eq!(host_and_port("http://laptop:47810/"), ("laptop".into(), 47810));
        assert_eq!(host_and_port("[fe80::1]:47810"), ("fe80::1".into(), 47810));
        assert_eq!(host_and_port("fe80::1"), ("fe80::1".into(), port()));
    }

    #[test]
    fn only_the_token_holder_can_answer() {
        let (token, other) = (random_hex(32), random_hex(32));
        let nonce = random_hex(16);
        assert_eq!(proof(&token, &nonce), proof(&token, &nonce));
        assert_ne!(proof(&token, &nonce), proof(&other, &nonce));
        assert_ne!(proof(&token, &nonce), proof(&token, &random_hex(16)));
        assert_eq!(proof(&token, &nonce).len(), 64);
        // The tag names the pairing and says nothing a request can be made with.
        assert_eq!(token_tag(&token).len(), 16);
        assert_ne!(token_tag(&token), token_tag(&other));
        assert!(!token.contains(&token_tag(&token)));
    }

    #[test]
    fn same_compares() {
        assert!(same("123456", "123456"));
        assert!(!same("123456", "123457"));
        assert!(!same("12345", "123456"));
    }
}
