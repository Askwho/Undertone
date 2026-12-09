//! PCs in step with each other: equals, not a main PC and the ones using its library.
//!
//! Every PC keeps a whole library of its own, checks its podcasts' feeds itself and
//! downloads episodes from where they are published. What is worth sharing (what you
//! follow, where you are in everything, Up next, the Inbox, what is in the player) is
//! recorded as it changes (syncdb.rs), and the records go between the PCs:
//!
//! - **Directly**, whenever two of them can reach each other: on the home network, or
//!   over the internet at an address one of them is given (a tunnel to its port). Each
//!   tells the other the moment something changes, so the two move in lockstep.
//! - **Through a hub**, if one is set: a small server on the internet (hub/ in this
//!   repository) that holds the latest records, sealed with a key only the PCs have.
//!   A PC that was off catches up from it even when the others are off now.
//!
//! The newest change to each thing wins, ordered by a hybrid clock (wall time, nudged
//! forward past anything already seen, so a PC with a slow clock can't go back in time).
//!
//! Audiobooks stay where their files are. The PC holding them describes its shelf to the
//! others, which show it, play the files from there while it can be reached, and can keep
//! a copy of a book to play when it can't. Places in books are shared like any other.
//!
//! PCs are put in step by pairing on the home network, with a six-digit code shown on the
//! one whose library the other takes up. They share a secret from then on: what they send
//! each other is checked against it, and what they leave with the hub is sealed with it.

use crate::syncdb::{self, CatBook, Effects, Rec, What, PEER_PATH};
use crate::{err, App, R};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

/// Bumped when the PCs stop understanding each other. (1 was 0.7's one shared library.)
const PROTOCOL: u32 = 2;
const PROTOCOL_HEADER: &str = "x-undertone-protocol";
const DEVICE_HEADER: &str = "x-undertone-device";
const HELLO: &[u8] = b"UNDERTONE?";
const CODE_LIFE: Duration = Duration::from_secs(600);
const CODE_TRIES: u32 = 5;
/// Records sent or asked for at a time.
const PAGE: i64 = 1000;
const HUB_PAGE: i64 = 400;

pub fn port() -> u16 {
    std::env::var("UNDERTONE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47810)
}
fn discovery_port() -> u16 {
    std::env::var("UNDERTONE_DISCOVERY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47811)
}

/// This PC's name on the network.
pub fn pc_name() -> String {
    std::env::var("UNDERTONE_PC_NAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "This PC".into())
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("no randomness from the system");
    hex(&buf)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

fn sha256_hex(parts: &[&[u8]]) -> String {
    hex(&sha256(parts))
}

/// The same in time, whatever the content: compares every byte.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Addresses on the same network as us: private ranges, link-local, loopback, and the
/// shared range Tailscale uses.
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

/// Names a pairing without giving its token away.
fn token_tag(token: &str) -> String {
    sha256_hex(&[b"undertone-tag\n", token.as_bytes()])[..16].to_string()
}

/// What only a PC holding the token can say back to a number picked just now.
fn proof(token: &str, nonce: &str) -> String {
    let inner = sha256_hex(&[b"undertone-proof\n", token.as_bytes(), b"\n", nonce.as_bytes()]);
    sha256_hex(&[token.as_bytes(), b"\n", inner.as_bytes()])
}

// ---------- the clock ----------

/// A hybrid logical clock: milliseconds, a counter for changes in the same millisecond,
/// and the PC, written so that comparing the text compares the times.
pub struct Clock {
    last: Mutex<(u64, u32)>,
    me: String,
}

impl Clock {
    fn new(me: &str) -> Clock {
        Clock { last: Mutex::new((0, 0)), me: me.to_string() }
    }

    pub fn tick(&self) -> String {
        let mut l = self.last.lock().unwrap();
        let wall = now_ms();
        *l = if wall > l.0 { (wall, 0) } else { (l.0, l.1 + 1) };
        format!("{:012x}.{:04x}.{}", l.0, l.1, self.me)
    }

    /// Moves past a time seen from another PC, unless that PC's clock is plainly wrong
    /// (more than an hour ahead), which would drag this one along with it.
    fn observe(&self, hlc: &str) {
        let mut it = hlc.split('.');
        let (Some(ms), Some(n)) = (it.next().and_then(|m| u64::from_str_radix(m, 16).ok()), it.next().and_then(|n| u32::from_str_radix(n, 16).ok())) else {
            return;
        };
        if ms > now_ms() + 3_600_000 {
            return;
        }
        let mut l = self.last.lock().unwrap();
        if (ms, n) > *l {
            *l = (ms, n);
        }
    }
}

// ---------- what this PC remembers ----------

/// The PCs this one is in step with share this.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Circle {
    pub id: String,
    /// 32 random bytes, as hex.
    pub secret: String,
    pub since: i64,
}

impl Circle {
    fn new() -> Circle {
        Circle { id: random_hex(8), secret: random_hex(32), since: now_secs() }
    }
    /// What the PCs show each other to be let in.
    fn token(&self) -> String {
        sha256_hex(&[b"undertone-peer\n", self.secret.as_bytes()])
    }
    fn hub_token(&self) -> String {
        sha256_hex(&[b"undertone-hub-auth\n", self.secret.as_bytes()])
    }
    fn hub_id(&self) -> String {
        sha256_hex(&[b"undertone-hub-id\n", self.secret.as_bytes()])[..32].to_string()
    }
    fn hub_key(&self) -> [u8; 32] {
        sha256(&[b"undertone-hub-key\n", self.secret.as_bytes()])
    }
    /// A record's key as the hub sees it: the same each time, telling it nothing.
    fn hub_name(&self, key: &str) -> String {
        sha256_hex(&[b"undertone-hub-name\n", self.secret.as_bytes(), b"\n", key.as_bytes()])[..32].to_string()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// This PC's id, made once.
    device: String,
    circle: Option<Circle>,
    /// How to reach this PC from the internet (a tunnel to its port), for the others.
    url: Option<String>,
    /// The hub, as set here (the PCs also share it as the `hub` record).
    hub: Option<String>,
}

/// A PC paired with this one before 0.8 (devices.json), until it moves over.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct LegacyDevice {
    id: String,
    name: String,
    token: String,
    #[serde(default)]
    paired_at: i64,
    #[serde(default)]
    last_seen: Option<i64>,
}

/// The PC whose library this one used before 0.8 (remote.json), until it moves over.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct LegacyLink {
    host: String,
    port: u16,
    token: String,
    name: String,
}

/// What another PC says about itself, as its `pc` record.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct PcInfo {
    name: String,
    url: Option<String>,
    port: u16,
    lan: Vec<String>,
    version: String,
    /// Changes whenever its shelf of audiobooks does.
    catalog: String,
    books: i64,
    left: bool,
}

/// How a PC is doing, as far as this one knows.
#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PeerView {
    id: String,
    name: String,
    /// In touch right now.
    connected: bool,
    /// "home" or "internet", while connected.
    via: Option<String>,
    /// When the two last exchanged what they had.
    last: Option<i64>,
    error: Option<String>,
    books: i64,
    version: String,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubView {
    url: Option<String>,
    ok: bool,
    last: Option<i64>,
    error: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncView {
    /// In step with other PCs.
    on: bool,
    this_pc: String,
    device: String,
    peers: Vec<PeerView>,
    hub: HubView,
    /// This PC's internet address, as set here.
    url: Option<String>,
    /// Its addresses on the home network, for typing in on another PC.
    addresses: Vec<String>,
    port: u16,
    /// Answering other PCs.
    listening: bool,
    listen_error: Option<String>,
    code: Option<String>,
    code_left: Option<u64>,
    /// Waiting to move from 0.7's sharing: the PC whose library this one used.
    moving_from: Option<String>,
}

#[derive(Default)]
struct Live {
    /// Where it answered last.
    base: Option<String>,
    connected: bool,
    via: Option<String>,
    last: Option<i64>,
    error: Option<String>,
}

#[derive(Default)]
struct HubLive {
    ok: bool,
    last: Option<i64>,
    error: Option<String>,
}

struct Code {
    code: String,
    made: Instant,
    wrong: u32,
}

pub struct InStep {
    me: String,
    config_dir: PathBuf,
    kept_root: PathBuf,
    covers: PathBuf,
    config: RwLock<Config>,
    pub clock: Clock,
    http: reqwest::Client,
    /// The newest record here: links wake when it moves.
    seq: tokio::sync::watch::Sender<i64>,
    /// Bumped when the PCs in step change: every link and the hub's round end.
    generation: AtomicU64,
    live: Mutex<HashMap<String, Live>>,
    links: Mutex<HashSet<String>>,
    hub: Mutex<HubLive>,
    hub_running: AtomicBool,
    hub_wake: tokio::sync::Notify,
    code: Mutex<Option<Code>>,
    server: Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    server_error: Mutex<Option<String>>,
    legacy_devices: Mutex<Vec<LegacyDevice>>,
    legacy_link: Mutex<Option<LegacyLink>>,
    /// Feeds to check once the check under way finishes (subscribed elsewhere).
    to_refresh: Mutex<Vec<i64>>,
    refresh_waiting: AtomicBool,
    /// Copies of books being made, and how far along; and those called off.
    keeping: Mutex<BTreeMap<String, f64>>,
    cancelled: Mutex<HashSet<String>>,
    keep_turn: tokio::sync::Mutex<()>,
}

impl InStep {
    pub fn load(config_dir: &Path, local_dir: &Path) -> InStep {
        let file = config_dir.join("sync.json");
        let mut config: Config = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if config.device.is_empty() {
            config.device = random_hex(6);
            write_json(&file, &config);
        }
        let legacy_devices: Vec<LegacyDevice> =
            std::fs::read_to_string(config_dir.join("devices.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let legacy_link: Option<LegacyLink> =
            std::fs::read_to_string(config_dir.join("remote.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
        let me = config.device.clone();
        let (seq, _) = tokio::sync::watch::channel(0);
        InStep {
            clock: Clock::new(&me),
            me,
            config_dir: config_dir.to_path_buf(),
            kept_root: local_dir.join("kept"),
            covers: local_dir.join("covers"),
            config: RwLock::new(config),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(6))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("http client"),
            seq,
            generation: AtomicU64::new(0),
            live: Mutex::new(HashMap::new()),
            links: Mutex::new(HashSet::new()),
            hub: Mutex::new(HubLive::default()),
            hub_running: AtomicBool::new(false),
            hub_wake: tokio::sync::Notify::new(),
            code: Mutex::new(None),
            server: Mutex::new(Vec::new()),
            server_error: Mutex::new(None),
            legacy_devices: Mutex::new(legacy_devices),
            legacy_link: Mutex::new(legacy_link),
            to_refresh: Mutex::new(Vec::new()),
            refresh_waiting: AtomicBool::new(false),
            keeping: Mutex::new(BTreeMap::new()),
            cancelled: Mutex::new(HashSet::new()),
            keep_turn: tokio::sync::Mutex::new(()),
        }
    }

    pub fn me(&self) -> &str {
        &self.me
    }

    fn circle(&self) -> Option<Circle> {
        self.config.read().unwrap().circle.clone()
    }

    pub fn on(&self) -> bool {
        self.config.read().unwrap().circle.is_some()
    }

    fn save_config(&self) {
        let c = self.config.read().unwrap().clone();
        write_json(&self.config_dir.join("sync.json"), &c);
    }

    fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    /// Records changes made here, if this PC is in step with others.
    pub fn note(&self, db: &crate::db::Db, what: What) {
        if !self.on() {
            return;
        }
        let changes = match db.sync_changes(what, &self.me) {
            Ok(c) => c,
            Err(e) => {
                log::warn!("couldn't record a change to share: {e:#}");
                return;
            }
        };
        match db.sync_record(changes, &mut || self.clock.tick()) {
            Ok(0) => {}
            Ok(_) => {
                let _ = self.seq.send(db.sync_seq());
            }
            Err(e) => log::warn!("couldn't record a change to share: {e:#}"),
        }
    }

    /// The hub in use: set here, or shared by another PC.
    fn hub_url(&self, db: &crate::db::Db) -> Option<String> {
        let shared = db.sync_get(syncdb::HUB).and_then(|r| r.value.get("url").and_then(Value::as_str).map(String::from));
        shared.or_else(|| self.config.read().unwrap().hub.clone()).filter(|u| !u.is_empty())
    }

    fn pcs(&self, db: &crate::db::Db) -> Vec<(String, PcInfo)> {
        db.sync_prefix(&syncdb::pc_key(""))
            .into_iter()
            .filter_map(|r| {
                let id = r.key.split(syncdb::SEP).nth(1)?.to_string();
                Some((id, serde_json::from_value::<PcInfo>(r.value).ok()?))
            })
            .filter(|(id, _)| *id != self.me)
            .collect()
    }

    fn view(&self, db: &crate::db::Db) -> SyncView {
        let mut code = self.code.lock().unwrap();
        if code.as_ref().is_some_and(|c| c.made.elapsed() >= CODE_LIFE) {
            *code = None;
        }
        let live = self.live.lock().unwrap();
        let mut peers: Vec<PeerView> = self
            .pcs(db)
            .into_iter()
            .filter(|(_, p)| !p.left)
            .map(|(id, p)| {
                let l = live.get(&id);
                PeerView {
                    name: p.name,
                    connected: l.is_some_and(|l| l.connected),
                    via: l.and_then(|l| l.via.clone()),
                    last: l.and_then(|l| l.last).or_else(|| db.state(&format!("sync.last.{id}")).and_then(|v| v.parse().ok())),
                    error: l.and_then(|l| l.error.clone()),
                    books: p.books,
                    version: p.version,
                    id,
                }
            })
            .collect();
        peers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        let hub = self.hub.lock().unwrap();
        let cfg = self.config.read().unwrap();
        SyncView {
            on: cfg.circle.is_some(),
            this_pc: pc_name(),
            device: self.me.clone(),
            peers,
            hub: HubView { url: self.hub_url(db), ok: hub.ok, last: hub.last, error: hub.error.clone() },
            url: cfg.url.clone(),
            addresses: addresses(),
            port: port(),
            listening: self.server.lock().unwrap().iter().any(|t| !t.inner().is_finished()),
            listen_error: self.server_error.lock().unwrap().clone(),
            code: code.as_ref().map(|c| c.code.clone()),
            code_left: code.as_ref().map(|c| CODE_LIFE.saturating_sub(c.made.elapsed()).as_secs()),
            moving_from: self.legacy_link.lock().unwrap().as_ref().map(|l| l.name.clone()),
        }
    }

    fn set_live(&self, app: &AppHandle, peer: &str, f: impl FnOnce(&mut Live)) {
        let changed = {
            let mut m = self.live.lock().unwrap();
            let l = m.entry(peer.to_string()).or_default();
            let before = (l.connected, l.via.clone(), l.error.clone());
            f(l);
            before != (l.connected, l.via.clone(), l.error.clone())
        };
        if changed {
            let _ = app.emit("sync-changed", ());
        }
    }

    fn base_of(&self, peer: &str) -> Option<String> {
        self.live.lock().unwrap().get(peer).filter(|l| l.connected).and_then(|l| l.base.clone())
    }

    fn any_connected(&self) -> bool {
        self.live.lock().unwrap().values().any(|l| l.connected)
    }
}

fn write_json<T: Serialize>(path: &Path, v: &T) {
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

fn st(app: &AppHandle) -> Arc<App> {
    app.state::<Arc<App>>().inner().clone()
}

// ---------- starting up ----------

/// Called once at startup: carries 0.7's sharing over, and starts what keeps this PC in
/// step (the server, the links to the other PCs, the hub).
pub fn start(app: &AppHandle) {
    let s = st(app);
    let sync = &s.sync;
    // A PC that shared its library under 0.7: the PCs that used it move over by asking
    // for the shared secret with their old token. It is in step with them from now.
    if !sync.on() && !sync.legacy_devices.lock().unwrap().is_empty() {
        log::info!("moving 0.7's shared library to PCs in step: this PC's library becomes the shared one");
        begin_circle(app, Circle::new());
    }
    if sync.on() {
        publish_self(app);
        // A hub set on this PC alone (in sync.json) that no PC has shared yet: share it.
        let own = sync.config.read().unwrap().hub.clone().filter(|u| !u.is_empty());
        if let (Some(url), None) = (own, s.db.sync_get(syncdb::HUB)) {
            let change = syncdb::Change { key: syncdb::HUB.into(), scope: None, value: json!({ "url": url }) };
            if s.db.sync_record(vec![change], &mut || sync.clock.tick()).unwrap_or(0) > 0 {
                let _ = sync.seq.send(s.db.sync_seq());
            }
        }
    }
    apply_server(app);
    if sync.on() {
        ensure_links(app);
        ensure_hub(app);
    }
    if sync.legacy_link.lock().unwrap().is_some() && !sync.on() {
        tauri::async_runtime::spawn(move_from_legacy(app.clone()));
    }
}

/// Starts a circle with this PC's library as the shared one.
fn begin_circle(app: &AppHandle, circle: Circle) {
    let s = st(app);
    s.sync.config.write().unwrap().circle = Some(circle);
    s.sync.save_config();
    s.sync.generation.fetch_add(1, Ordering::SeqCst);
    s.sync.note(&s.db, What::Everything);
    publish_self(app);
}

/// Writes this PC's own `pc` record: its name, how to reach it, and its shelf.
pub fn publish_self(app: &AppHandle) {
    let s = st(app);
    if !s.sync.on() {
        return;
    }
    let catalog = s.db.catalog().unwrap_or_default();
    let version = if catalog.is_empty() { String::new() } else { sha256_hex(&[serde_json::to_string(&catalog).unwrap_or_default().as_bytes()])[..16].to_string() };
    let info = PcInfo {
        name: pc_name(),
        url: s.sync.config.read().unwrap().url.clone(),
        port: port(),
        lan: addresses(),
        version: env!("CARGO_PKG_VERSION").into(),
        catalog: version,
        books: catalog.len() as i64,
        left: false,
    };
    let change = syncdb::Change { key: syncdb::pc_key(&s.sync.me), scope: None, value: serde_json::to_value(&info).unwrap_or_default() };
    if let Ok(n) = s.db.sync_record(vec![change], &mut || s.sync.clock.tick()) {
        if n > 0 {
            let _ = s.sync.seq.send(s.db.sync_seq());
        }
    }
}

// ---------- taking records in ----------

/// Lays records from another PC (or the hub) onto this library, and acts on what changed.
async fn receive(app: &AppHandle, recs: Vec<Rec>, via: &str) -> R<usize> {
    if recs.is_empty() {
        return Ok(0);
    }
    let s = st(app);
    for r in &recs {
        s.sync.clock.observe(&r.hlc);
    }
    let me = s.sync.me.clone();
    let db = s.db.clone();
    let via_owned = via.to_string();
    let (n, fx) = tokio::task::spawn_blocking(move || db.sync_receive(&recs, &via_owned, &me)).await.map_err(err)?.map_err(|e| format!("{e:#}"))?;
    if n > 0 {
        let _ = s.sync.seq.send(s.db.sync_seq());
        act(app, fx);
    }
    Ok(n)
}

/// Does what records from elsewhere call for, and tells the windows.
fn act(app: &AppHandle, fx: Effects) {
    let s = st(app);
    if !fx.files.is_empty() {
        s.media.remove_files(&fx.files);
    }
    if !fx.refresh.is_empty() {
        s.sync.to_refresh.lock().unwrap().extend(fx.refresh.iter().copied());
        refresh_soon(app);
    }
    if fx.library {
        let _ = app.emit("library-changed", ());
    }
    if fx.inbox {
        let _ = app.emit("inbox-changed", ());
    }
    if fx.queue {
        crate::queue_changed(app);
    }
    if fx.books {
        let _ = app.emit("books-changed", ());
    }
    // Places: a paused player holding one of these moves with it. Many at once is a
    // catching up, not someone listening.
    if fx.progress.len() <= 20 {
        for p in fx.progress {
            let _ = app.emit("progress-changed", p);
        }
    }
    if fx.episodes.len() <= 20 {
        for id in fx.episodes {
            let _ = app.emit("episode-changed", id);
        }
    }
    if fx.deck {
        let _ = app.emit("deck-changed", ());
    }
    if fx.peers {
        ensure_links(app);
        ensure_hub(app);
        let _ = app.emit("sync-changed", ());
    }
}

/// Checks feeds of podcasts subscribed to elsewhere, after any check under way.
fn refresh_soon(app: &AppHandle) {
    let s = st(app);
    if s.sync.refresh_waiting.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            while s.refreshing.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let ids: Vec<i64> = std::mem::take(&mut *s.sync.to_refresh.lock().unwrap());
            if ids.is_empty() {
                break;
            }
            crate::spawn_refresh(&app, Some(ids));
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        s.sync.refresh_waiting.store(false, Ordering::SeqCst);
        if !s.sync.to_refresh.lock().unwrap().is_empty() {
            refresh_soon(&app);
        }
    });
}

// ---------- links to the other PCs ----------

fn auth(req: reqwest::RequestBuilder, circle: &Circle, me: &str) -> reqwest::RequestBuilder {
    req.bearer_auth(circle.token()).header(PROTOCOL_HEADER, PROTOCOL).header(DEVICE_HEADER, me)
}

/// Starts a link to each PC in step with this one that hasn't one.
fn ensure_links(app: &AppHandle) {
    let s = st(app);
    if !s.sync.on() {
        return;
    }
    for (id, info) in s.sync.pcs(&s.db) {
        if info.left {
            continue;
        }
        if s.sync.links.lock().unwrap().insert(id.clone()) {
            tauri::async_runtime::spawn(link(app.clone(), id));
        }
    }
}

/// Where a PC might be: where it answered last, its addresses at home, where it
/// answered a search of the network, and its internet address.
async fn candidates(app: &AppHandle, peer: &str, search: bool) -> Vec<String> {
    let s = st(app);
    let mut out: Vec<String> = Vec::new();
    let mut add = |u: String| {
        if !out.contains(&u) {
            out.push(u);
        }
    };
    if let Some(b) = s.sync.live.lock().unwrap().get(peer).and_then(|l| l.base.clone()) {
        add(b);
    }
    let info = s.sync.pcs(&s.db).into_iter().find(|(id, _)| id == peer).map(|(_, p)| p);
    if let Some(p) = &info {
        for a in &p.lan {
            add(base_url(a, p.port));
        }
    }
    if search {
        if let Ok(found) = find_pcs().await {
            for f in found.into_iter().filter(|f| f.device == peer) {
                add(base_url(&f.host, f.port));
            }
        }
    }
    if let Some(u) = info.and_then(|p| p.url).filter(|u| !u.is_empty()) {
        add(u.trim_end_matches('/').to_string());
    }
    out
}

fn base_url(host: &str, port: u16) -> String {
    let h = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    format!("http://{h}:{port}")
}

/// Whether the PC at `base` is `peer`, holding the circle's secret: asked without
/// sending anything a request could be made with.
async fn is_peer(http: &reqwest::Client, base: &str, circle: &Circle, peer: &str) -> bool {
    let nonce = random_hex(16);
    let url = format!("{base}/hello?n={nonce}&k={}", token_tag(&circle.token()));
    let wait = if base.starts_with("https://") { 10 } else { 4 };
    let Ok(resp) = http.get(url).timeout(Duration::from_secs(wait)).send().await else { return false };
    let Ok(hello) = resp.json::<Value>().await else { return false };
    hello.get("device").and_then(Value::as_str) == Some(peer)
        && hello.get("proof").and_then(Value::as_str).is_some_and(|p| same(p, &proof(&circle.token(), &nonce)))
}

/// Keeps in step with one other PC for as long as both are in the circle: finds it,
/// exchanges records, and listens for its changes while telling it ours.
async fn link(app: AppHandle, peer: String) {
    let s = st(&app);
    let generation = s.sync.generation.load(Ordering::SeqCst);
    let mut wait = 3u64;
    let mut tries = 0u32;
    log::info!("keeping in step with {}", peer_name(&s, &peer));
    while s.sync.current(generation) {
        let Some(circle) = s.sync.circle() else { break };
        let gone = s.sync.pcs(&s.db).into_iter().find(|(id, _)| *id == peer).is_none_or(|(_, p)| p.left);
        if gone {
            break;
        }
        tries += 1;
        let mut found = None;
        for base in candidates(&app, &peer, tries % 3 == 1).await {
            if is_peer(&s.sync.http, &base, &circle, &peer).await {
                found = Some(base);
                break;
            }
        }
        let Some(base) = found else {
            s.sync.set_live(&app, &peer, |l| {
                l.connected = false;
                l.via = None;
                l.error = Some("Not found on the home network or the internet".into());
            });
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = (wait * 2).min(60);
            continue;
        };
        let why = keep_in_step(&app, &s, &circle, &peer, &base, generation).await;
        s.sync.set_live(&app, &peer, |l| {
            l.connected = false;
            l.via = None;
            l.error = why.clone();
        });
        if let Some(w) = why {
            log::info!("out of touch with {}: {w}", peer_name(&s, &peer));
        }
        tries = 0;
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(60);
    }
    s.sync.links.lock().unwrap().remove(&peer);
    s.sync.live.lock().unwrap().remove(&peer);
}

fn peer_name(s: &App, peer: &str) -> String {
    s.sync.pcs(&s.db).into_iter().find(|(id, _)| id == peer).map(|(_, p)| p.name).unwrap_or_else(|| peer.to_string())
}

/// One spell of being in touch: until the other PC goes quiet or the circle changes.
/// Returns why it ended (None if the circle changed).
async fn keep_in_step(app: &AppHandle, s: &App, circle: &Circle, peer: &str, base: &str, generation: u64) -> Option<String> {
    use futures_util::StreamExt;
    let resp = auth(s.sync.http.get(format!("{base}/sync/events")), circle, &s.sync.me).send().await;
    let resp = match resp {
        Ok(r) if r.status().is_success() => r,
        Ok(r) if r.status() == reqwest::StatusCode::CONFLICT => return Some(r.text().await.unwrap_or_default()),
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => return Some("It isn't in step with this PC any more".into()),
        Ok(r) => return Some(format!("It answered {}", r.status())),
        Err(e) => return Some(format!("Couldn't reach it ({e})")),
    };
    let via = if base.starts_with("https://") { "internet" } else { "home" };
    s.sync.set_live(app, peer, |l| {
        l.base = Some(base.to_string());
        l.connected = true;
        l.via = Some(via.into());
        l.error = None;
    });
    if let Err(e) = round(app, s, circle, peer, base).await {
        return Some(e);
    }
    let mut events = resp.bytes_stream();
    let mut seq_rx = s.sync.seq.subscribe();
    seq_rx.borrow_and_update();
    loop {
        if !s.sync.current(generation) {
            return None;
        }
        tokio::select! {
            next = tokio::time::timeout(Duration::from_secs(40), events.next()) => {
                match next {
                    Err(_) => return Some("It went quiet".into()),
                    Ok(None) => return Some("It closed the connection".into()),
                    Ok(Some(Err(e))) => return Some(format!("Lost touch ({e})")),
                    Ok(Some(Ok(chunk))) => {
                        if chunk.windows(9).any(|w| w == b"event: se") {
                            if let Err(e) = pull(app, s, circle, peer, base).await {
                                return Some(e);
                            }
                        }
                    }
                }
            }
            changed = seq_rx.changed() => {
                if changed.is_err() {
                    return None;
                }
                // A moment for changes made together to go together.
                tokio::time::sleep(Duration::from_millis(250)).await;
                seq_rx.borrow_and_update();
                if let Err(e) = push(s, circle, peer, base).await {
                    return Some(e);
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

/// Takes what the other PC has that this one hasn't, sends what it hasn't had from
/// here, then mirrors its shelf of audiobooks if that changed.
async fn round(app: &AppHandle, s: &App, circle: &Circle, peer: &str, base: &str) -> Result<(), String> {
    // Taking first: if the other PC's log has started again, everything goes to it again.
    pull(app, s, circle, peer, base).await?;
    push(s, circle, peer, base).await?;
    let t = now_secs();
    s.db.set_state(&format!("sync.last.{peer}"), Some(&t.to_string()));
    s.sync.set_live(app, peer, |l| l.last = Some(t));
    mirror(app, s, circle, peer, base).await;
    Ok(())
}

async fn push(s: &App, circle: &Circle, peer: &str, base: &str) -> Result<(), String> {
    loop {
        let (_, sent) = s.db.sync_cursor(peer);
        let (recs, last, more) = s.db.sync_since(sent, PAGE, Some(peer)).map_err(|e| format!("{e:#}"))?;
        if !recs.is_empty() {
            let resp = auth(s.sync.http.post(format!("{base}/sync/push")), circle, &s.sync.me)
                .json(&json!({ "records": recs }))
                .timeout(Duration::from_secs(60))
                .send()
                .await
                .map_err(|e| format!("Couldn't send ({e})"))?;
            if !resp.status().is_success() {
                return Err(format!("It wouldn't take what was sent ({})", resp.status()));
            }
        }
        if last > sent {
            s.db.set_sync_cursor(peer, None, Some(last));
        }
        if !more {
            return Ok(());
        }
    }
}

#[derive(Deserialize)]
struct Page {
    records: Vec<Rec>,
    next: i64,
    more: bool,
    #[serde(default)]
    epoch: String,
}

/// Whether a log (another PC's, or the hub's) has started again since it was last read:
/// if so, it is read again from the start and everything is sent to it again.
fn new_epoch(s: &App, peer: &str, epoch: &str) -> bool {
    let key = format!("sync.epoch.{peer}");
    if s.db.state(&key).as_deref() == Some(epoch) {
        return false;
    }
    let first = s.db.state(&key).is_none();
    s.db.set_state(&key, Some(epoch));
    s.db.set_sync_cursor(peer, Some(0), Some(0));
    if !first {
        log::info!("the records at {peer} started again: exchanging everything");
    }
    true
}

async fn pull(app: &AppHandle, s: &App, circle: &Circle, peer: &str, base: &str) -> Result<(), String> {
    loop {
        let (recv, _) = s.db.sync_cursor(peer);
        let resp = auth(s.sync.http.get(format!("{base}/sync/pull?since={recv}&limit={PAGE}")), circle, &s.sync.me)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| format!("Couldn't fetch ({e})"))?;
        if !resp.status().is_success() {
            return Err(format!("It answered {}", resp.status()));
        }
        let page: Page = resp.json().await.map_err(|e| format!("Couldn't read its answer ({e})"))?;
        if new_epoch(s, peer, &page.epoch) && recv > 0 {
            continue;
        }
        let more = page.more;
        receive(app, page.records, peer).await?;
        if page.next > recv {
            s.db.set_sync_cursor(peer, Some(page.next), None);
        }
        if !more {
            return Ok(());
        }
    }
}

/// Brings the mirror of the other PC's shelf up to date, if its shelf has changed.
async fn mirror(app: &AppHandle, s: &App, circle: &Circle, peer: &str, base: &str) {
    let Some((_, info)) = s.sync.pcs(&s.db).into_iter().find(|(id, _)| id == peer) else { return };
    let key = format!("sync.catalog.{peer}");
    if s.db.state(&key).unwrap_or_default() == info.catalog {
        return;
    }
    let books: Vec<CatBook> = if info.catalog.is_empty() {
        Vec::new()
    } else {
        let resp = auth(s.sync.http.get(format!("{base}/books/catalog")), circle, &s.sync.me).timeout(Duration::from_secs(120)).send().await;
        let Ok(resp) = resp else { return };
        let Ok(body) = resp.json::<Value>().await else { return };
        let Ok(books) = serde_json::from_value(body.get("books").cloned().unwrap_or(Value::Null)) else { return };
        books
    };
    let db = s.db.clone();
    let (holder, name, me) = (peer.to_string(), info.name.clone(), s.sync.me.clone());
    let done = tokio::task::spawn_blocking(move || db.mirror_books(&holder, &name, &me, &books)).await;
    match done {
        Ok(Ok((report, fx))) => {
            for p in &report.stale {
                let _ = std::fs::remove_file(p);
            }
            let found = adopt_kept_files(s, peer, &info.name);
            log::info!(
                "audiobooks on {}: {} new, {} gone{}",
                info.name,
                report.added,
                report.removed,
                if found > 0 { format!(", {found} files already kept here") } else { String::new() }
            );
            s.db.set_state(&key, Some(&info.catalog));
            act(app, fx);
        }
        Ok(Err(e)) => log::warn!("couldn't mirror the audiobooks on {}: {e:#}", info.name),
        Err(e) => log::warn!("couldn't mirror the audiobooks on {}: {e}", info.name),
    }
}

/// Files already in the kept folder for a PC (copies made before, or under 0.7) are
/// used for the books they belong to. Returns how many were taken up.
fn adopt_kept_files(s: &App, peer: &str, name: &str) -> usize {
    let dir = s.sync.kept_root.join(folder_name(name));
    let Ok(rd) = std::fs::read_dir(&dir) else { return 0 };
    let mut on_disk: HashMap<i64, (PathBuf, u64)> = HashMap::new();
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        let Some((stem, ext)) = n.split_once('.') else { continue };
        if ext == "part" || ext.ends_with("tmp") {
            continue;
        }
        if let Some(rid) = stem.strip_prefix('f').and_then(|r| r.parse::<i64>().ok()) {
            on_disk.insert(rid, (e.path(), e.metadata().map(|m| m.len()).unwrap_or(0)));
        }
    }
    let mut n = 0;
    for (book, _) in s.db.books().unwrap_or_default().iter().filter(|b| b.elsewhere).map(|b| (b.id, ())) {
        if s.db.book_holder(book).is_none_or(|(h, _)| h != peer) {
            continue;
        }
        for (fid, rid, path, size, _) in s.db.mirrored_files(book) {
            if !path.starts_with(PEER_PATH) {
                continue;
            }
            if let Some((p, len)) = on_disk.get(&rid) {
                if *len as i64 == size {
                    let _ = s.db.set_book_file_path(fid, &p.to_string_lossy());
                    n += 1;
                }
            }
        }
    }
    n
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

// ---------- the hub ----------

fn ensure_hub(app: &AppHandle) {
    let s = st(app);
    if !s.sync.on() || s.sync.hub_url(&s.db).is_none() {
        return;
    }
    if s.sync.hub_running.swap(true, Ordering::SeqCst) {
        s.sync.hub_wake.notify_one();
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let s = st(&app);
        let mut seq_rx = s.sync.seq.subscribe();
        loop {
            let (Some(circle), Some(url)) = (s.sync.circle(), s.sync.hub_url(&s.db)) else { break };
            let generation = s.sync.generation.load(Ordering::SeqCst);
            let result = async {
                hub_pull(&app, &s, &circle, &url, generation).await?;
                hub_push(&s, &circle, &url, generation).await
            }
            .await;
            {
                let mut h = s.sync.hub.lock().unwrap();
                let before = (h.ok, h.error.clone());
                match result {
                    Ok(()) => {
                        h.ok = true;
                        h.error = None;
                        h.last = Some(now_secs());
                    }
                    Err(e) => {
                        h.ok = false;
                        h.error = Some(e);
                    }
                }
                if before != (h.ok, h.error.clone()) {
                    let _ = app.emit("sync-changed", ());
                }
            }
            // Asked again often while no other PC is in touch (it is how they hear of
            // each other then), rarely while one is.
            let idle = if s.sync.any_connected() { 300 } else { 45 };
            tokio::select! {
                _ = seq_rx.changed() => {
                    // Places change every few seconds while listening: gathered up.
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    seq_rx.borrow_and_update();
                }
                _ = s.sync.hub_wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(idle)) => {}
            }
        }
        s.sync.hub_running.store(false, Ordering::SeqCst);
    });
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    /// The record's key, as the hub sees it.
    k: String,
    h: String,
    /// The record, sealed: base64 of a 24-byte nonce and the ciphertext.
    b: String,
}

fn seal(circle: &Circle, rec: &Rec) -> R<Sealed> {
    use base64::Engine;
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    let k = circle.hub_name(&rec.key);
    let cipher = chacha20poly1305::XChaCha20Poly1305::new_from_slice(&circle.hub_key()).map_err(err)?;
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).map_err(err)?;
    let plain = serde_json::to_vec(rec).map_err(err)?;
    let sealed = cipher.encrypt(chacha20poly1305::XNonce::from_slice(&nonce), Payload { msg: &plain, aad: k.as_bytes() }).map_err(err)?;
    let mut all = nonce.to_vec();
    all.extend(sealed);
    Ok(Sealed { k, h: rec.hlc.clone(), b: base64::engine::general_purpose::STANDARD.encode(all) })
}

fn open(circle: &Circle, s: &Sealed) -> Option<Rec> {
    use base64::Engine;
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    let all = base64::engine::general_purpose::STANDARD.decode(&s.b).ok()?;
    if all.len() < 24 {
        return None;
    }
    let cipher = chacha20poly1305::XChaCha20Poly1305::new_from_slice(&circle.hub_key()).ok()?;
    let plain = cipher.decrypt(chacha20poly1305::XNonce::from_slice(&all[..24]), Payload { msg: &all[24..], aad: s.k.as_bytes() }).ok()?;
    let rec: Rec = serde_json::from_slice(&plain).ok()?;
    // The name and the stamp outside must be the record's own.
    (circle.hub_name(&rec.key) == s.k && rec.hlc == s.h).then_some(rec)
}

fn hub_endpoint(url: &str, circle: &Circle, what: &str) -> String {
    format!("{}/v1/{}/{what}", url.trim_end_matches('/'), circle.hub_id())
}

async fn hub_answer(resp: Result<reqwest::Response, reqwest::Error>) -> Result<reqwest::Response, String> {
    match resp {
        Ok(r) if r.status().is_success() => Ok(r),
        Ok(r) => {
            let status = r.status();
            let text = r.text().await.unwrap_or_default();
            Err(format!("The hub answered {status}{}", if text.is_empty() { String::new() } else { format!(": {}", text.chars().take(160).collect::<String>()) }))
        }
        Err(e) if e.is_timeout() => Err("The hub took too long to answer".into()),
        Err(_) => Err("Couldn't reach the hub".into()),
    }
}

async fn hub_push(s: &App, circle: &Circle, url: &str, generation: u64) -> Result<(), String> {
    loop {
        if !s.sync.current(generation) {
            return Ok(());
        }
        let (_, sent) = s.db.sync_cursor("hub");
        let (recs, last, more) = s.db.sync_since(sent, HUB_PAGE, Some("hub")).map_err(|e| format!("{e:#}"))?;
        if !recs.is_empty() {
            let sealed: Vec<Sealed> = recs.iter().map(|r| seal(circle, r)).collect::<R<_>>()?;
            let resp = s
                .sync
                .http
                .post(hub_endpoint(url, circle, "push"))
                .bearer_auth(circle.hub_token())
                .json(&json!({ "records": sealed }))
                .timeout(Duration::from_secs(60))
                .send()
                .await;
            hub_answer(resp).await?;
        }
        if last > sent {
            s.db.set_sync_cursor("hub", None, Some(last));
        }
        if !more {
            return Ok(());
        }
    }
}

#[derive(Deserialize)]
struct HubPage {
    records: Vec<Sealed>,
    next: i64,
    more: bool,
    #[serde(default)]
    epoch: String,
}

async fn hub_pull(app: &AppHandle, s: &App, circle: &Circle, url: &str, generation: u64) -> Result<(), String> {
    loop {
        if !s.sync.current(generation) {
            return Ok(());
        }
        let (recv, _) = s.db.sync_cursor("hub");
        let resp = s
            .sync
            .http
            .get(format!("{}?since={recv}&limit={HUB_PAGE}", hub_endpoint(url, circle, "pull")))
            .bearer_auth(circle.hub_token())
            .timeout(Duration::from_secs(60))
            .send()
            .await;
        let page: HubPage = hub_answer(resp).await?.json().await.map_err(|e| format!("Couldn't read the hub's answer ({e})"))?;
        if new_epoch(s, "hub", &page.epoch) && recv > 0 {
            continue;
        }
        let recs: Vec<Rec> = page.records.iter().filter_map(|x| open(circle, x)).collect();
        if recs.len() < page.records.len() {
            log::warn!("the hub gave {} records that couldn't be opened", page.records.len() - recs.len());
        }
        receive(app, recs, "hub").await?;
        if page.next > recv {
            s.db.set_sync_cursor("hub", Some(page.next), None);
        }
        if !page.more {
            return Ok(());
        }
    }
}

// ---------- finding PCs on the network ----------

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
    #[serde(default)]
    pub device: String,
}

async fn find_pcs() -> R<Vec<Found>> {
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

#[tauri::command]
pub async fn sync_find(app: AppHandle) -> R<Vec<Found>> {
    let me = st(&app).sync.me.clone();
    Ok(find_pcs().await?.into_iter().filter(|f| f.device != me).collect())
}

fn subnet_broadcasts() -> Vec<std::net::Ipv4Addr> {
    let mut out: Vec<std::net::Ipv4Addr> = Vec::new();
    for (_, a, m) in interfaces_named() {
        let b = std::net::Ipv4Addr::from(u32::from(a) | !u32::from(m));
        if nearby(IpAddr::V4(b)) && !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// This PC's addresses on the home network: not those of VPNs and virtual adapters.
fn addresses() -> Vec<String> {
    let mut v: Vec<std::net::Ipv4Addr> =
        interfaces_named().into_iter().filter(|(name, a, _)| nearby(IpAddr::V4(*a)) && !a.is_loopback() && !virtual_adapter(name)).map(|(_, a, _)| a).collect();
    v.sort_by_key(|a| (a.octets()[0] != 192, *a));
    v.dedup();
    v.into_iter().map(|a| a.to_string()).collect()
}

fn virtual_adapter(name: &str) -> bool {
    let n = name.to_lowercase();
    ["vethernet", "vpn", "virtual", "wsl", "hyper-v", "vmware", "virtualbox", "zerotier", "loopback", "bluetooth", "unknown adapter"]
        .iter()
        .any(|k| n.contains(k))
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

// ---------- pairing ----------

/// What the PC showing the code gives the one that entered it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Welcome {
    circle: Circle,
    device: String,
    name: String,
    hub: Option<String>,
}

/// Shows a new pairing code. The PC that enters it takes up this PC's library.
#[tauri::command]
pub async fn sync_code(app: AppHandle) -> R<SyncView> {
    let s = st(&app);
    let mut n = [0u8; 4];
    getrandom::fill(&mut n).map_err(err)?;
    let code = format!("{:06}", u32::from_le_bytes(n) % 1_000_000);
    *s.sync.code.lock().unwrap() = Some(Code { code, made: Instant::now(), wrong: 0 });
    apply_server(&app);
    let _ = app.emit("sync-changed", ());
    Ok(s.sync.view(&s.db))
}

/// Settings that belong to the PC itself, not to the person: never copied across.
fn keep_local(theirs: &mut crate::settings::Settings, ours: &crate::settings::Settings) {
    theirs.book_folders = ours.book_folders.clone();
    theirs.pinned_app = ours.pinned_app.clone();
    theirs.start_hidden = ours.start_hidden;
    theirs.check_updates = ours.check_updates;
    theirs.cache_limit_gb = ours.cache_limit_gb;
}

/// Pairs with the PC showing `code`: this PC takes up its library (a copy of this PC's
/// own as it was is kept), and the two are in step from then on. With `copy_settings`,
/// its settings come across too, all but those that belong to this PC.
#[tauri::command]
pub async fn sync_pair(app: AppHandle, host: String, code: String, copy_settings: bool) -> R<SyncView> {
    let s = st(&app);
    let (host, port) = host_and_port(&host);
    if host.is_empty() {
        return Err("Enter the other PC's name or address.".into());
    }
    let base = base_url(&host, port);
    let no_answer = |e: reqwest::Error| {
        log::info!("pairing: {host} didn't answer: {e}");
        format!("{host} didn't answer. Check that Undertone is running there, showing a pairing code, and that its firewall lets Undertone through.")
    };
    let hello: Value = s
        .sync
        .http
        .get(format!("{base}/hello"))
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
        return Err(format!("{name} has Undertone {version}, which can't pair with this version ({}). Update both to the same version.", env!("CARGO_PKG_VERSION")));
    }
    if hello.get("device").and_then(Value::as_str) == Some(s.sync.me.as_str()) {
        return Err("That is this PC.".into());
    }
    let resp = s
        .sync
        .http
        .post(format!("{base}/pair"))
        .header(PROTOCOL_HEADER, PROTOCOL)
        .json(&json!({ "code": code.trim(), "device": s.sync.me, "name": pc_name() }))
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(no_answer)?;
    if !resp.status().is_success() {
        return Err(resp.text().await.unwrap_or_else(|_| "Pairing didn't work.".into()));
    }
    let welcome: Welcome = resp.json().await.map_err(err)?;
    if copy_settings {
        let theirs = auth(s.sync.http.get(format!("{base}/settings")), &welcome.circle, &s.sync.me)
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .ok()
            .and_then(|r| r.error_for_status().ok());
        if let Some(r) = theirs {
            if let Ok(mut theirs) = r.json::<crate::settings::Settings>().await {
                keep_local(&mut theirs, &s.settings());
                crate::apply_settings(&app, theirs).await;
                log::info!("copied settings from {name}");
            }
        }
    }
    join(&app, welcome, &base).await?;
    Ok(s.sync.view(&s.db))
}

/// This PC takes up the library of the PC that welcomed it (at `base`).
async fn join(app: &AppHandle, welcome: Welcome, base: &str) -> R<()> {
    let s = st(app);
    // Whatever this PC was in step with before, it isn't now.
    if s.sync.on() {
        if let Ok(kept) = s.db.clear_sync() {
            for p in kept {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M%S");
    let backup = s.sync.config_dir.join(format!("library-before-pairing-{stamp}.db"));
    let db = s.db.clone();
    let b = backup.clone();
    let files = tokio::task::spawn_blocking(move || db.clear_for_joining(&b)).await.map_err(err)?.map_err(|e| format!("Couldn't set this PC's library aside: {e:#}"))?;
    s.media.remove_files(&files);
    log::info!("took up the library of {}; this PC's own was kept in {}", welcome.name, backup.display());
    {
        let mut cfg = s.sync.config.write().unwrap();
        cfg.circle = Some(welcome.circle.clone());
        if welcome.hub.is_some() {
            cfg.hub = welcome.hub.clone();
        }
    }
    s.sync.save_config();
    s.sync.generation.fetch_add(1, Ordering::SeqCst);
    // This PC's own audiobooks are its own: what it knows of them is shared.
    s.sync.note(&s.db, What::OwnBooks);
    publish_self(app);
    s.sync.set_live(app, &welcome.device, |l| l.base = Some(base.to_string()));
    // Straight away, from where it was found: its records name it, and the rest.
    let _ = round(app, &s, &welcome.circle, &welcome.device, base).await;
    apply_server(app);
    ensure_links(app);
    ensure_hub(app);
    for (_, w) in app.webview_windows() {
        let _ = w.eval("location.reload()");
    }
    Ok(())
}

/// A PC that used this one's library under 0.7 moves over: once it has a pairing's
/// secret, its old token is spent.
async fn move_from_legacy(app: AppHandle) {
    let s = st(&app);
    let mut wait = 10u64;
    loop {
        let Some(link) = s.sync.legacy_link.lock().unwrap().clone() else { return };
        if s.sync.on() {
            return;
        }
        let mut bases = vec![base_url(&link.host, link.port)];
        if let Ok(found) = find_pcs().await {
            for f in found.into_iter().filter(|f| f.name.eq_ignore_ascii_case(&link.name)) {
                let b = base_url(&f.host, f.port);
                if !bases.contains(&b) {
                    bases.push(b);
                }
            }
        }
        for base in bases {
            let resp = s
                .sync
                .http
                .post(format!("{base}/circle/upgrade"))
                .bearer_auth(&link.token)
                .header(PROTOCOL_HEADER, PROTOCOL)
                .json(&json!({ "device": s.sync.me, "name": pc_name() }))
                .timeout(Duration::from_secs(60))
                .send()
                .await;
            let Ok(resp) = resp else { continue };
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                log::warn!("{} no longer knows this PC: pair again in Settings", link.name);
                forget_legacy_link(&s);
                let _ = app.emit("sync-changed", ());
                return;
            }
            if !resp.status().is_success() {
                continue;
            }
            let Ok(welcome) = resp.json::<Welcome>().await else { continue };
            log::info!("moved from using {}'s library to being in step with it", link.name);
            forget_legacy_link(&s);
            tidy_legacy_kept(&s, &link.name);
            if let Err(e) = join(&app, welcome, &base).await {
                log::error!("couldn't take up {}'s library: {e}", link.name);
            }
            return;
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(120);
    }
}

fn forget_legacy_link(s: &App) {
    *s.sync.legacy_link.lock().unwrap() = None;
    for f in ["remote.json", "remote-pending.json"] {
        let _ = std::fs::remove_file(s.sync.config_dir.join(f));
    }
}

/// 0.7's copies of episodes go (episodes come from where they are published now); its
/// copies of audiobook files stay, to be taken up when that PC's shelf is mirrored.
fn tidy_legacy_kept(s: &App, name: &str) {
    let dir = s.sync.kept_root.join(folder_name(name));
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        let book_file = n.starts_with('f') && n[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) && !n.ends_with(".part");
        if !book_file && e.path().is_file() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Stops being in step with the other PCs. This PC keeps its library as it is now;
/// books mirrored from other PCs (and copies kept of them) go.
#[tauri::command]
pub async fn sync_leave(app: AppHandle) -> R<SyncView> {
    let s = st(&app);
    if let Some(circle) = s.sync.circle() {
        // Tell the others (those in touch now, and the hub) this PC has gone.
        let mut info: PcInfo = s.db.sync_get(&syncdb::pc_key(&s.sync.me)).and_then(|r| serde_json::from_value(r.value).ok()).unwrap_or_default();
        info.left = true;
        let change = syncdb::Change { key: syncdb::pc_key(&s.sync.me), scope: None, value: serde_json::to_value(&info).unwrap_or_default() };
        let _ = s.db.sync_record(vec![change], &mut || s.sync.clock.tick());
        let peers: Vec<(String, String)> =
            s.sync.live.lock().unwrap().iter().filter(|(_, l)| l.connected).filter_map(|(id, l)| Some((id.clone(), l.base.clone()?))).collect();
        for (peer, base) in peers {
            let _ = tokio::time::timeout(Duration::from_secs(4), push(&s, &circle, &peer, &base)).await;
        }
        if let Some(url) = s.sync.hub_url(&s.db) {
            let g = s.sync.generation.load(Ordering::SeqCst);
            let _ = tokio::time::timeout(Duration::from_secs(6), hub_push(&s, &circle, &url, g)).await;
        }
    }
    s.sync.config.write().unwrap().circle = None;
    s.sync.save_config();
    s.sync.generation.fetch_add(1, Ordering::SeqCst);
    let kept = s.db.clear_sync().map_err(|e| format!("{e:#}"))?;
    for p in kept {
        let _ = std::fs::remove_file(p);
    }
    s.sync.legacy_devices.lock().unwrap().clear();
    let _ = std::fs::remove_file(s.sync.config_dir.join("devices.json"));
    log::info!("no longer in step with other PCs");
    apply_server(&app);
    let _ = app.emit("books-changed", ());
    let _ = app.emit("sync-changed", ());
    Ok(s.sync.view(&s.db))
}

/// Takes a PC that has gone for good (reinstalled, given away) off the list. It is not
/// shut out: it still holds the secret, and turns up again if it is used.
#[tauri::command]
pub async fn sync_forget(app: AppHandle, id: String) -> R<SyncView> {
    let s = st(&app);
    let mut info: PcInfo = s.db.sync_get(&syncdb::pc_key(&id)).and_then(|r| serde_json::from_value(r.value).ok()).unwrap_or_default();
    info.left = true;
    let change = syncdb::Change { key: syncdb::pc_key(&id), scope: None, value: serde_json::to_value(&info).unwrap_or_default() };
    if s.db.sync_record(vec![change], &mut || s.sync.clock.tick()).map_err(|e| format!("{e:#}"))? > 0 {
        let _ = s.sync.seq.send(s.db.sync_seq());
    }
    let kept = s.db.mirror_books(&id, &info.name, &s.sync.me, &[]).map(|(r, _)| r.stale).unwrap_or_default();
    for p in kept {
        let _ = std::fs::remove_file(p);
    }
    let _ = app.emit("books-changed", ());
    let _ = app.emit("sync-changed", ());
    Ok(s.sync.view(&s.db))
}

/// Sets this PC's internet address and the hub. Empty clears one; None leaves it.
#[tauri::command]
pub async fn sync_set(app: AppHandle, url: Option<String>, hub: Option<String>) -> R<SyncView> {
    let s = st(&app);
    let clean = |u: String| -> R<Option<String>> {
        let u = u.trim().trim_end_matches('/').to_string();
        if u.is_empty() {
            return Ok(None);
        }
        let parsed = url::Url::parse(&u).map_err(|_| format!("{u} isn't a web address."))?;
        // What goes there carries the key to this circle: over the internet, only https.
        let this_pc = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if parsed.scheme() != "https" && !(parsed.scheme() == "http" && this_pc) {
            return Err(format!("{u} should start with https://"));
        }
        Ok(Some(u))
    };
    if let Some(u) = url {
        let u = clean(u)?;
        s.sync.config.write().unwrap().url = u;
        s.sync.save_config();
        publish_self(&app);
    }
    if let Some(h) = hub {
        let h = clean(h)?;
        if let Some(url) = &h {
            let ok = s.sync.http.get(format!("{url}/v1/hello")).timeout(Duration::from_secs(10)).send().await;
            let fine = match ok {
                Ok(r) => r.json::<Value>().await.ok().and_then(|v| v.get("undertone").and_then(Value::as_str).map(String::from)).is_some(),
                Err(_) => false,
            };
            if !fine {
                return Err(format!("{url} didn't answer as an Undertone hub."));
            }
        }
        s.sync.config.write().unwrap().hub = h.clone();
        s.sync.save_config();
        if s.sync.on() {
            let change = syncdb::Change { key: syncdb::HUB.into(), scope: None, value: json!({ "url": h }) };
            if s.db.sync_record(vec![change], &mut || s.sync.clock.tick()).unwrap_or(0) > 0 {
                let _ = s.sync.seq.send(s.db.sync_seq());
            }
            *s.sync.hub.lock().unwrap() = HubLive::default();
            ensure_hub(&app);
        }
    }
    let _ = app.emit("sync-changed", ());
    Ok(s.sync.view(&s.db))
}

#[tauri::command]
pub async fn sync_info(app: AppHandle) -> R<SyncView> {
    let s = st(&app);
    Ok(s.sync.view(&s.db))
}

/// Exchanges records now with every PC in touch, and the hub.
#[tauri::command]
pub async fn sync_now(app: AppHandle) -> R<SyncView> {
    let s = st(&app);
    let _ = s.sync.seq.send(s.db.sync_seq());
    s.sync.hub_wake.notify_one();
    ensure_links(&app);
    ensure_hub(&app);
    Ok(s.sync.view(&s.db))
}

/// Listening totals: this PC's, and every other PC's added in.
pub fn all_stats(s: &App) -> R<HashMap<String, f64>> {
    let mut mine = s.db.stats().map_err(err)?;
    for (k, v) in s.db.others_stats(&s.sync.me) {
        *mine.entry(k).or_default() += v;
    }
    Ok(mine)
}

// ---------- audiobooks on other PCs ----------

/// A file of a book on another PC, for the player: from that PC while it can be reached.
pub async fn fetch_book_file(app: &AppHandle, holder: &str, rid: i64, query: Option<&str>, range: Option<&str>) -> http::Response<Vec<u8>> {
    let s = st(app);
    let fail = |status: u16, msg: String| {
        http::Response::builder().status(status).header("Access-Control-Allow-Origin", "*").header("Content-Type", "text/plain").body(msg.into_bytes()).unwrap()
    };
    // Just started, or just back: give the link to it a moment to come up.
    let mut base = s.sync.base_of(holder);
    let waiting = Instant::now();
    while base.is_none() && s.sync.on() && waiting.elapsed() < Duration::from_secs(8) {
        tokio::time::sleep(Duration::from_millis(250)).await;
        base = s.sync.base_of(holder);
    }
    let (Some(circle), Some(base)) = (s.sync.circle(), base) else {
        return fail(502, format!("{} can't be reached just now. Keep a copy of the book on this PC to play it while it can't.", peer_name(&s, holder)));
    };
    let mut url = format!("{base}/books/file/{rid}");
    if let Some(q) = query.filter(|q| q.contains("fmt=mp4")) {
        let _ = q;
        url.push_str("?fmt=mp4");
    }
    let mut req = auth(s.sync.http.get(url), &circle, &s.sync.me).timeout(Duration::from_secs(60));
    if let Some(r) = range {
        req = req.header("Range", r);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return fail(502, format!("Couldn't reach {} ({e})", peer_name(&s, holder))),
    };
    let mut out = http::Response::builder().status(resp.status().as_u16());
    for (k, v) in resp.headers() {
        if matches!(k.as_str(), "content-type" | "content-range" | "accept-ranges" | "cache-control") {
            out = out.header(k.as_str(), v.as_bytes());
        }
    }
    match resp.bytes().await {
        Ok(b) => out.header("Access-Control-Allow-Origin", "*").body(b.to_vec()).unwrap(),
        Err(e) => fail(502, format!("Lost touch with {} ({e})", peer_name(&s, holder))),
    }
}

/// A book's cover from the PC its files are on, kept here once fetched.
pub async fn book_cover(app: &AppHandle, book: i64, big: bool) -> Option<PathBuf> {
    let s = st(app);
    let (holder, hid) = s.db.book_holder(book)?;
    let file = s.sync.covers.join(format!("{holder}-{hid}{}.jpg", if big { "-big" } else { "" }));
    if file.is_file() {
        return Some(file);
    }
    let circle = s.sync.circle()?;
    let base = s.sync.base_of(&holder)?;
    let url = format!("{base}/books/cover/{hid}{}", if big { "?big" } else { "" });
    let resp = auth(s.sync.http.get(url), &circle, &s.sync.me).timeout(Duration::from_secs(20)).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    let _ = std::fs::create_dir_all(&s.sync.covers);
    std::fs::write(&file, &bytes).ok()?;
    Some(file)
}

/// What the PC holding a book's file has found in it (its pauses), for trimming them
/// while it plays from there.
pub async fn book_analysis(app: &AppHandle, holder: &str, rid: i64, local_id: i64, from: usize) -> R<Value> {
    let s = st(app);
    let (Some(circle), Some(base)) = (s.sync.circle(), s.sync.base_of(holder)) else {
        return Ok(json!({ "episodeId": local_id, "state": "none", "upTo": 0.0, "exact": false, "remux": false, "from": from, "silences": [], "chapters": [] }));
    };
    let resp = auth(s.sync.http.get(format!("{base}/books/analysis/{rid}?from={from}")), &circle, &s.sync.me)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(err)?;
    let mut v: Value = resp.error_for_status().map_err(err)?.json().await.map_err(err)?;
    v["episodeId"] = json!(local_id);
    Ok(v)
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

#[tauri::command]
pub async fn kept_list(app: AppHandle) -> R<KeptList> {
    let s = st(&app);
    let kept = s.db.kept_books();
    let whole: HashSet<i64> = s.db.books().unwrap_or_default().into_iter().filter(|b| b.kept).map(|b| b.id).collect();
    let busy = s.sync.keeping.lock().unwrap().clone();
    Ok(KeptList {
        episodes: Vec::new(),
        books: kept.iter().map(|k| k.0).filter(|id| whole.contains(id)).collect(),
        busy,
        bytes: kept.iter().map(|k| k.1.max(0) as u64).sum(),
    })
}

/// Keeps a copy on this PC of a book whose files are on another PC. (An episode is
/// simply downloaded: every PC fetches episodes from where they are published.)
#[tauri::command]
pub async fn keep(app: AppHandle, kind: String, id: i64) -> R<()> {
    let s = st(&app);
    if kind != "book" {
        s.media.ensure_download(id);
        return Ok(());
    }
    let Some((holder, _)) = s.db.book_holder(id) else { return Err("That book's files are on this PC already.".into()) };
    let key = format!("b{id}");
    {
        let mut busy = s.sync.keeping.lock().unwrap();
        if busy.contains_key(&key) {
            return Ok(());
        }
        busy.insert(key.clone(), 0.0);
    }
    s.sync.cancelled.lock().unwrap().remove(&key);
    let _ = app.emit("kept-changed", ());
    let name = peer_name(&s, &holder);
    let dir = s.sync.kept_root.join(folder_name(&name));
    tauri::async_runtime::spawn(async move {
        let s = st(&app);
        let _turn = s.sync.keep_turn.lock().await;
        let result = match std::fs::create_dir_all(&dir) {
            Ok(()) => keep_book(&app, &s, id, &holder, &key, &dir).await,
            Err(e) => Err(e.to_string()),
        };
        let called_off = s.sync.cancelled.lock().unwrap().remove(&key);
        s.sync.keeping.lock().unwrap().remove(&key);
        match result {
            Ok(()) if called_off => unkeep_book(&s, id),
            Ok(()) => log::info!("kept a copy of book {id} from {name}"),
            Err(e) if called_off => {
                let _ = e;
                unkeep_book(&s, id);
            }
            Err(e) => {
                log::warn!("couldn't keep book {id}: {e}");
                let _ = app.emit("kept-failed", json!({ "key": key, "error": e }));
            }
        }
        let _ = app.emit("kept-changed", ());
        let _ = app.emit("books-changed", ());
    });
    Ok(())
}

async fn keep_book(app: &AppHandle, s: &App, id: i64, holder: &str, key: &str, dir: &Path) -> R<()> {
    let files = s.db.mirrored_files(id);
    let whole: f64 = files.iter().map(|f| f.4.max(1.0)).sum::<f64>().max(1.0);
    let mut before = 0.0;
    let mut last = Instant::now() - Duration::from_secs(5);
    for (fid, rid, path, _, dur) in files {
        let dur = dur.max(1.0);
        if !path.starts_with(PEER_PATH) && Path::new(&path).is_file() {
            before += dur;
            continue;
        }
        let stem = format!("f{rid}");
        let report = |f: f64| {
            let frac = (before + f * dur) / whole;
            s.sync.keeping.lock().unwrap().insert(key.to_string(), frac);
            if last.elapsed() >= Duration::from_millis(500) {
                last = Instant::now();
                let _ = app.emit("kept-progress", json!({ "key": key, "fraction": frac }));
            }
        };
        let name = download(s, holder, key, rid, dir, &stem, report).await?;
        s.db.set_book_file_path(fid, &dir.join(name).to_string_lossy()).map_err(err)?;
        before += dur;
    }
    Ok(())
}

/// Copies one file of a book from the PC holding it into `dir`, as `{stem}.{ext}`, a
/// piece at a time; a copy cut short carries on from where it stopped.
async fn download(s: &App, holder: &str, key: &str, rid: i64, dir: &Path, stem: &str, mut progress: impl FnMut(f64)) -> R<String> {
    use tokio::io::AsyncWriteExt;
    let part = dir.join(format!("{stem}.part"));
    let mut pos = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
    let mut out = tokio::fs::OpenOptions::new().create(true).append(true).open(&part).await.map_err(err)?;
    let mut total: Option<u64> = None;
    let mut ext = "mp3";
    let mut tries = 0;
    loop {
        if s.sync.cancelled.lock().unwrap().contains(key) {
            drop(out);
            let _ = tokio::fs::remove_file(&part).await;
            return Err("called off".into());
        }
        if total.is_some_and(|t| pos >= t) {
            break;
        }
        let (Some(circle), Some(base)) = (s.sync.circle(), s.sync.base_of(holder)) else {
            tries += 1;
            if tries > 30 {
                return Err(format!("{} couldn't be reached", peer_name(s, holder)));
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
            continue;
        };
        let resp = auth(s.sync.http.get(format!("{base}/books/file/{rid}")), &circle, &s.sync.me)
            .header("Range", format!("bytes={pos}-"))
            .timeout(Duration::from_secs(90))
            .send()
            .await;
        let resp = match resp {
            Ok(r) if r.status() == reqwest::StatusCode::PARTIAL_CONTENT => r,
            Ok(r) if r.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
                drop(out);
                let _ = tokio::fs::remove_file(&part).await;
                if pos == 0 {
                    return Err("that file is empty".into());
                }
                pos = 0;
                out = tokio::fs::OpenOptions::new().create(true).append(true).open(&part).await.map_err(err)?;
                continue;
            }
            Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => return Err(r.text().await.unwrap_or_else(|_| "not found".into())),
            other => {
                tries += 1;
                if tries > 8 {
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
        let start = range.strip_prefix("bytes ").and_then(|r| r.split('-').next()).and_then(|x| x.parse::<u64>().ok());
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
    Ok(name)
}

/// Removes the copy kept here of a book from another PC: it plays from there again.
fn unkeep_book(s: &App, id: i64) {
    for (fid, rid, path, _, _) in s.db.mirrored_files(id) {
        if !path.starts_with(PEER_PATH) {
            let _ = std::fs::remove_file(&path);
            let _ = s.db.set_book_file_path(fid, &format!("{PEER_PATH}{rid}"));
        }
    }
}

#[tauri::command]
pub async fn unkeep(app: AppHandle, kind: String, id: i64) -> R<()> {
    let s = st(&app);
    if kind != "book" {
        s.media.delete_download(id);
        return Ok(());
    }
    let key = format!("b{id}");
    if s.sync.keeping.lock().unwrap().contains_key(&key) {
        s.sync.cancelled.lock().unwrap().insert(key);
    } else {
        unkeep_book(&s, id);
    }
    let _ = app.emit("kept-changed", ());
    let _ = app.emit("books-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn unkeep_all(app: AppHandle) -> R<()> {
    let s = st(&app);
    for key in s.sync.keeping.lock().unwrap().keys() {
        s.sync.cancelled.lock().unwrap().insert(key.clone());
    }
    for (id, _) in s.db.kept_books() {
        unkeep_book(&s, id);
    }
    let _ = app.emit("kept-changed", ());
    let _ = app.emit("books-changed", ());
    Ok(())
}

// ---------- answering other PCs ----------

use axum::body::Body;
use axum::extract::{ConnectInfo, Path as AxPath, Query, State as AxState};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

/// Answers other PCs while this one is in step with them, is showing a pairing code, or
/// has PCs from 0.7 still to move over.
pub fn apply_server(app: &AppHandle) {
    let s = st(app);
    let code = s.sync.code.lock().unwrap().as_ref().is_some_and(|c| c.made.elapsed() < CODE_LIFE);
    let on = s.sync.on() || code || !s.sync.legacy_devices.lock().unwrap().is_empty();
    let running = s.sync.server.lock().unwrap().iter().any(|t| !t.inner().is_finished());
    if !on {
        for t in s.sync.server.lock().unwrap().drain(..) {
            t.abort();
        }
        *s.sync.server_error.lock().unwrap() = None;
        return;
    }
    if running {
        return;
    }
    let port = port();
    let listener = match std::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))) {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("Couldn't listen on port {port}: {e}. Is another copy of Undertone running?");
            log::warn!("{msg}");
            *s.sync.server_error.lock().unwrap() = Some(msg);
            let _ = app.emit("sync-changed", ());
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    *s.sync.server_error.lock().unwrap() = None;
    let router = router(app.clone());
    let server = tauri::async_runtime::spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        if let Err(e) = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await {
            log::warn!("the server for other PCs stopped: {e}");
        }
    });
    let responder = tauri::async_runtime::spawn(answer_finders(app.clone(), port));
    *s.sync.server.lock().unwrap() = vec![server, responder];
    log::info!("answering other PCs on port {port}");
    let _ = app.emit("sync-changed", ());
}

/// Tells PCs looking for others on the network that this one is here.
async fn answer_finders(app: AppHandle, port: u16) {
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
        "device": st(&app).sync.me,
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

fn router(app: AppHandle) -> Router {
    Router::new()
        .route("/hello", get(hello))
        .route("/pair", post(pair))
        .route("/circle/upgrade", post(upgrade))
        .route("/settings", get(settings))
        .route("/sync/pull", get(sync_pull))
        .route("/sync/push", post(sync_push))
        .route("/sync/events", get(events))
        .route("/books/catalog", get(catalog))
        .route("/books/file/{id}", get(book_file))
        .route("/books/cover/{id}", get(cover))
        .route("/books/analysis/{id}", get(analysis))
        .layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024))
        .with_state(app)
}

fn deny(status: StatusCode, msg: &str) -> Response {
    (status, msg.to_string()).into_response()
}

/// Asked from this home network, not passed on from the internet by a tunnel.
fn from_home(peer: SocketAddr, headers: &HeaderMap) -> bool {
    nearby(peer.ip()) && !headers.contains_key("cf-connecting-ip") && !headers.contains_key("x-forwarded-for")
}

/// Lets a request through if it carries the circle's token. Returns the asking PC's id.
fn admit(app: &AppHandle, headers: &HeaderMap) -> Result<String, Response> {
    let theirs = headers.get(PROTOCOL_HEADER).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u32>().ok());
    if theirs != Some(PROTOCOL) {
        return Err(deny(
            StatusCode::CONFLICT,
            &format!("{} has a different version of Undertone ({}). Update both PCs to the same version.", pc_name(), env!("CARGO_PKG_VERSION")),
        ));
    }
    let s = st(app);
    let Some(circle) = s.sync.circle() else { return Err(deny(StatusCode::SERVICE_UNAVAILABLE, "this PC isn't in step with others")) };
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !same(token, &circle.token()) {
        return Err(deny(StatusCode::UNAUTHORIZED, "not paired"));
    }
    let device = headers.get(DEVICE_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("").chars().take(64).collect();
    Ok(device)
}

async fn hello(AxState(app): AxState<AppHandle>, uri: Uri) -> Response {
    let s = st(&app);
    let mut out = json!({ "name": pc_name(), "version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL, "device": s.sync.me });
    let asked: HashMap<String, String> = url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect();
    if let (Some(n), Some(k), Some(circle)) = (asked.get("n"), asked.get("k"), s.sync.circle()) {
        if n.len() <= 64 && same(&token_tag(&circle.token()), k) {
            out["proof"] = json!(proof(&circle.token(), n));
        }
    }
    Json(out).into_response()
}

#[derive(Deserialize)]
struct PairReq {
    code: String,
    #[serde(default)]
    name: String,
}

async fn pair(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(req): Json<PairReq>) -> Response {
    if !from_home(peer, &headers) {
        return deny(StatusCode::FORBIDDEN, "Pairing works only between PCs on the same network.");
    }
    let s = st(&app);
    {
        let mut code = s.sync.code.lock().unwrap();
        let Some(c) = code.as_mut().filter(|c| c.made.elapsed() < CODE_LIFE) else {
            *code = None;
            return deny(StatusCode::FORBIDDEN, &format!("There's no pairing code showing on {}. Press \"Pair a PC\" there for a new one.", pc_name()));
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
    if !s.sync.on() {
        let a = app.clone();
        if tokio::task::spawn_blocking(move || begin_circle(&a, Circle::new())).await.is_err() {
            return deny(StatusCode::INTERNAL_SERVER_ERROR, "Couldn't start sharing this library.");
        }
        ensure_hub(&app);
    }
    let Some(circle) = s.sync.circle() else { return deny(StatusCode::INTERNAL_SERVER_ERROR, "no circle") };
    log::info!("paired with {} at {}", req.name.chars().take(60).collect::<String>(), peer.ip());
    let _ = app.emit("sync-changed", ());
    Json(Welcome { circle, device: s.sync.me.clone(), name: pc_name(), hub: s.sync.hub_url(&s.db) }).into_response()
}

/// A PC that used this one's library under 0.7, moving over with its old token.
async fn upgrade(AxState(app): AxState<AppHandle>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if !from_home(peer, &headers) {
        return deny(StatusCode::FORBIDDEN, "only PCs on the same network");
    }
    let s = st(&app);
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    let found = {
        let mut devices = s.sync.legacy_devices.lock().unwrap();
        let i = devices.iter().position(|d| same(&d.token, token));
        i.map(|i| devices.remove(i))
    };
    let Some(device) = found else { return deny(StatusCode::UNAUTHORIZED, "not paired") };
    if !s.sync.on() {
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || begin_circle(&a, Circle::new())).await;
    }
    let Some(circle) = s.sync.circle() else { return deny(StatusCode::INTERNAL_SERVER_ERROR, "no circle") };
    write_json(&s.sync.config_dir.join("devices.json"), &*s.sync.legacy_devices.lock().unwrap());
    if s.sync.legacy_devices.lock().unwrap().is_empty() {
        let _ = std::fs::remove_file(s.sync.config_dir.join("devices.json"));
    }
    log::info!("{} moved over from 0.7's sharing", device.name);
    let _ = app.emit("sync-changed", ());
    Json(Welcome { circle, device: s.sync.me.clone(), name: pc_name(), hub: s.sync.hub_url(&s.db) }).into_response()
}

async fn settings(AxState(app): AxState<AppHandle>, headers: HeaderMap) -> Response {
    if let Err(r) = admit(&app, &headers) {
        return r;
    }
    let mut s = st(&app).settings();
    s.book_folders = None;
    Json(s).into_response()
}

#[derive(Deserialize)]
struct PullQ {
    since: i64,
    limit: Option<i64>,
}

async fn sync_pull(AxState(app): AxState<AppHandle>, headers: HeaderMap, Query(q): Query<PullQ>) -> Response {
    let device = match admit(&app, &headers) {
        Ok(d) => d,
        Err(r) => return r,
    };
    let s = st(&app);
    let db = s.db.clone();
    let limit = q.limit.unwrap_or(PAGE).clamp(1, 5000);
    let got = tokio::task::spawn_blocking(move || db.sync_since(q.since, limit, Some(&device))).await;
    match got {
        Ok(Ok((records, next, more))) => Json(json!({ "records": records, "next": next, "more": more, "epoch": s.db.sync_epoch() })).into_response(),
        _ => deny(StatusCode::INTERNAL_SERVER_ERROR, "couldn't read the records"),
    }
}

#[derive(Deserialize)]
struct PushReq {
    records: Vec<Rec>,
}

async fn sync_push(AxState(app): AxState<AppHandle>, headers: HeaderMap, Json(req): Json<PushReq>) -> Response {
    let device = match admit(&app, &headers) {
        Ok(d) => d,
        Err(r) => return r,
    };
    if device.is_empty() {
        return deny(StatusCode::BAD_REQUEST, "which PC?");
    }
    match receive(&app, req.records, &device).await {
        Ok(n) => Json(json!({ "taken": n })).into_response(),
        Err(e) => deny(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn events(AxState(app): AxState<AppHandle>, headers: HeaderMap) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    if let Err(r) = admit(&app, &headers) {
        return r;
    }
    let s = st(&app);
    let generation = s.sync.generation.load(Ordering::SeqCst);
    let rx = s.sync.seq.subscribe();
    let stream = futures_util::stream::unfold((rx, s), move |(mut rx, s)| async move {
        loop {
            if !s.sync.current(generation) || !s.sync.on() {
                return None;
            }
            match tokio::time::timeout(Duration::from_secs(5), rx.changed()).await {
                Err(_) => continue,
                Ok(Err(_)) => return None,
                Ok(Ok(())) => {
                    let v = *rx.borrow_and_update();
                    return Some((Ok::<_, std::convert::Infallible>(Event::default().event("seq").data(v.to_string())), (rx, s)));
                }
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))).into_response()
}

async fn catalog(AxState(app): AxState<AppHandle>, headers: HeaderMap) -> Response {
    if let Err(r) = admit(&app, &headers) {
        return r;
    }
    let db = st(&app).db.clone();
    match tokio::task::spawn_blocking(move || db.catalog()).await {
        Ok(Ok(books)) => Json(json!({ "books": books })).into_response(),
        _ => deny(StatusCode::INTERNAL_SERVER_ERROR, "couldn't read the shelf"),
    }
}

async fn book_file(AxState(app): AxState<AppHandle>, headers: HeaderMap, AxPath(id): AxPath<i64>, uri: Uri) -> Response {
    if let Err(r) = admit(&app, &headers) {
        return r;
    }
    let s = st(&app);
    if s.db.own_book_file(id).is_none() {
        return deny(StatusCode::NOT_FOUND, "that file of the book has gone");
    }
    let repackaged = uri.query().is_some_and(|q| q.split('&').any(|p| p == "fmt=mp4"));
    let range = headers.get("range").and_then(|v| v.to_str().ok()).map(String::from);
    s.media.clone().serve(-id, range.as_deref(), repackaged).await.map(Body::from)
}

async fn cover(AxState(app): AxState<AppHandle>, headers: HeaderMap, AxPath(id): AxPath<i64>, uri: Uri) -> Response {
    if let Err(r) = admit(&app, &headers) {
        return r;
    }
    let s = st(&app);
    if !s.db.own_book(id) {
        return deny(StatusCode::NOT_FOUND, "no such book");
    }
    let big = uri.query().is_some_and(|q| q.split('&').any(|p| p == "big"));
    s.media.book_thumb(id, big).await.map(Body::from)
}

#[derive(Deserialize)]
struct FromQ {
    from: Option<usize>,
}

async fn analysis(AxState(app): AxState<AppHandle>, headers: HeaderMap, AxPath(id): AxPath<i64>, Query(q): Query<FromQ>) -> Response {
    if let Err(r) = admit(&app, &headers) {
        return r;
    }
    let s = st(&app);
    if s.db.own_book_file(id).is_none() {
        return deny(StatusCode::NOT_FOUND, "that file of the book has gone");
    }
    Json(crate::analysis_snapshot(&s, -id, q.from.unwrap_or(0))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_only_goes_forward() {
        let c = Clock::new("a");
        let t1 = c.tick();
        let t2 = c.tick();
        assert!(t2 > t1);
        // Another PC an hour and more ahead is not followed; one a little ahead is.
        let far = format!("{:012x}.0000.b", now_ms() + 7_200_000);
        c.observe(&far);
        assert!(c.tick() < far);
        let near = format!("{:012x}.0005.b", now_ms() + 60_000);
        c.observe(&near);
        assert!(c.tick() > near);
    }

    #[test]
    fn sealed_records_open_only_with_the_secret() {
        let circle = Circle::new();
        let rec = Rec { key: "ep\u{1f}https://x/feed\u{1f}g1".into(), scope: None, value: json!({ "position": 12.5 }), hlc: "000000000001.0000.a".into() };
        let sealed = seal(&circle, &rec).unwrap();
        assert!(!sealed.b.contains("position"));
        assert_eq!(open(&circle, &sealed), Some(rec.clone()));
        assert_eq!(open(&Circle::new(), &sealed), None);
        // A sealed record can't be passed off under another name or stamp.
        let moved = Sealed { k: circle.hub_name("queue"), h: sealed.h.clone(), b: sealed.b.clone() };
        assert_eq!(open(&circle, &moved), None);
        let restamped = Sealed { k: sealed.k.clone(), h: "ffffffffffff.0000.z".into(), b: sealed.b.clone() };
        assert_eq!(open(&circle, &restamped), None);
    }

    #[test]
    fn only_the_secret_holder_can_answer() {
        let (a, b) = (Circle::new(), Circle::new());
        let nonce = random_hex(16);
        assert_ne!(proof(&a.token(), &nonce), proof(&b.token(), &nonce));
        assert_ne!(a.hub_id(), b.hub_id());
        assert_ne!(a.token(), a.hub_token());
        assert!(!a.token().contains(&token_tag(&a.token())));
    }

    #[test]
    fn hosts_and_ports() {
        assert_eq!(host_and_port("2025DESKTOP"), ("2025DESKTOP".into(), port()));
        assert_eq!(host_and_port(" 192.168.1.154:5000 "), ("192.168.1.154".into(), 5000));
        assert_eq!(host_and_port("[fe80::1]:47810"), ("fe80::1".into(), 47810));
    }

    #[test]
    fn nearby_addresses() {
        for ok in ["127.0.0.1", "192.168.1.154", "10.0.0.5", "100.101.1.2", "::1", "fe80::1"] {
            assert!(nearby(ok.parse().unwrap()), "{ok}");
        }
        for bad in ["8.8.8.8", "100.200.1.1", "2001:4860::8888"] {
            assert!(!nearby(bad.parse().unwrap()), "{bad}");
        }
    }
}
