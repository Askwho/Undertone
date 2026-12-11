//! Pocket Casts: keeps what has been played, and how far into each episode you are, the
//! same in Undertone and your Pocket Casts account, both ways.
//!
//! Pocket Casts has no public API. This speaks the protocol its own apps use (they are
//! open source: github.com/Automattic/pocket-casts-android), and signs in the way its TV
//! app does: Undertone shows a code, and you approve it at pocketcasts.com/pair, signed in
//! however you sign in there (Google and Apple included). What it gets back is kept in
//! Windows' Credential Manager, never in a file.
//!
//! Matching: a podcast there is matched to one here by its feed address (or its title),
//! and its episodes by their audio address (or title and date). Only podcasts you follow
//! in both are kept in step.
//!
//! Each matched episode remembers the state both sides last agreed on (`base_*` in
//! `pc_episodes`). A sync sends what changed here since then and takes what changed there.
//! If both changed, the change made here wins: it is sent stamped with this moment. The
//! first time, nothing has been agreed yet: played on either side means played on both,
//! and otherwise the further place wins.

use crate::db::{now, Db};
use crate::syncdb::What;
use crate::App;
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use prost::Message;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const API: &str = "https://api.pocketcasts.com";
const MAIN: &str = "https://refresh.pocketcasts.com";
const CACHE: &str = "https://cache.pocketcasts.com";
/// How often to sync while nothing asks for one sooner.
const EVERY: Duration = Duration::from_secs(5 * 60);
/// Places closer than this are the same place.
const NEAR: f64 = 30.0;

/// The protocol's messages: only the fields Undertone uses. The rest of what comes back is
/// skipped as unknown fields. Field numbers are from the apps' `sync_api.proto`.
mod pb {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Int32Value {
        #[prost(int32, tag = "1")]
        pub value: i32,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Int64Value {
        #[prost(int64, tag = "1")]
        pub value: i64,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Timestamp {
        #[prost(int64, tag = "1")]
        pub seconds: i64,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SyncUpdateRequest {
        #[prost(int64, tag = "1")]
        pub device_utc_time_ms: i64,
        #[prost(int64, tag = "2")]
        pub last_modified: i64,
        #[prost(string, tag = "4")]
        pub device_id: String,
        #[prost(message, repeated, tag = "5")]
        pub records: Vec<Record>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SyncUpdateResponse {
        #[prost(int64, tag = "1")]
        pub last_modified: i64,
        #[prost(message, repeated, tag = "2")]
        pub records: Vec<Record>,
    }
    /// A `oneof` of podcast, episode, playlist and more; only episodes (2) are read.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Record {
        #[prost(message, optional, tag = "2")]
        pub episode: Option<SyncUserEpisode>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SyncUserEpisode {
        #[prost(string, tag = "1")]
        pub uuid: String,
        #[prost(string, tag = "2")]
        pub podcast_uuid: String,
        #[prost(message, optional, tag = "7")]
        pub playing_status: Option<Int32Value>,
        #[prost(message, optional, tag = "8")]
        pub playing_status_modified: Option<Int64Value>,
        #[prost(message, optional, tag = "9")]
        pub played_up_to: Option<Int64Value>,
        #[prost(message, optional, tag = "10")]
        pub played_up_to_modified: Option<Int64Value>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct UserPodcastListRequest {
        #[prost(string, tag = "1")]
        pub v: String,
        #[prost(string, tag = "2")]
        pub m: String,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct UserPodcastListResponse {
        #[prost(message, repeated, tag = "1")]
        pub podcasts: Vec<UserPodcast>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct UserPodcast {
        #[prost(string, tag = "1")]
        pub uuid: String,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct PodcastsEpisodesRequest {
        #[prost(string, repeated, tag = "1")]
        pub podcast_uuids: Vec<String>,
        #[prost(string, repeated, tag = "2")]
        pub episode_uuids: Vec<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct EpisodesResponse {
        #[prost(message, repeated, tag = "2")]
        pub episodes: Vec<EpisodeResponse>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct EpisodeResponse {
        #[prost(string, tag = "1")]
        pub uuid: String,
        #[prost(string, tag = "2")]
        pub url: String,
        #[prost(message, optional, tag = "3")]
        pub published: Option<Timestamp>,
        #[prost(string, tag = "6")]
        pub title: String,
        #[prost(int32, tag = "8")]
        pub playing_status: i32,
        #[prost(int32, tag = "9")]
        pub played_up_to: i32,
        #[prost(string, tag = "11")]
        pub podcast_uuid: String,
    }
}

// ---------- where an episode is up to ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Play {
    Unplayed,
    /// Part-way through, at this many seconds.
    Progress(f64),
    Played,
}

impl Play {
    /// Pocket Casts' playing status: 1 unplayed, 2 in progress, 3 played.
    fn from_pc(status: i64, up_to: f64) -> Play {
        match status {
            3 => Play::Played,
            2 if up_to > 5.0 => Play::Progress(up_to),
            _ => Play::Unplayed,
        }
    }
    fn from_ut(played: bool, position: f64) -> Play {
        if played {
            Play::Played
        } else if position > 5.0 {
            Play::Progress(position)
        } else {
            Play::Unplayed
        }
    }
    fn code(self) -> i64 {
        match self {
            Play::Unplayed => 1,
            Play::Progress(_) => 2,
            Play::Played => 3,
        }
    }
    fn pos(self) -> f64 {
        if let Play::Progress(p) = self {
            p
        } else {
            0.0
        }
    }
    /// With places not kept in step, part-way through counts as not played.
    fn coarse(self, positions: bool) -> Play {
        match self {
            Play::Progress(_) if !positions => Play::Unplayed,
            p => p,
        }
    }
    pub fn same(a: Play, b: Play, positions: bool) -> bool {
        match (a.coarse(positions), b.coarse(positions)) {
            (Play::Progress(x), Play::Progress(y)) => (x - y).abs() < NEAR,
            (x, y) => x.code() == y.code(),
        }
    }
    /// The first time two sides meet: played anywhere wins, then the further place.
    pub fn first(ut: Play, pc: Play, positions: bool) -> Play {
        match (ut.coarse(positions), pc.coarse(positions)) {
            (Play::Played, _) | (_, Play::Played) => Play::Played,
            (Play::Progress(a), Play::Progress(b)) => Play::Progress(a.max(b)),
            (Play::Progress(a), _) => Play::Progress(a),
            (_, Play::Progress(b)) => Play::Progress(b),
            _ => Play::Unplayed,
        }
    }
}

// ---------- matching ----------

/// A feed address as compared: no scheme, no "www.", no trailing slash, lower case.
fn norm_feed(u: &str) -> String {
    let u = u.trim().to_ascii_lowercase();
    let u = u.split_once("://").map(|(_, r)| r).unwrap_or(&u).to_string();
    let u = u.strip_prefix("www.").unwrap_or(&u);
    u.trim_end_matches('/').to_string()
}

/// An audio address as compared: no scheme or query.
fn norm_audio(u: &str) -> String {
    let u = u.trim().split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    u.split_once("://").map(|(_, r)| r.to_string()).unwrap_or(u)
}

/// The end of an audio address: what is left when a tracking service puts its own
/// address in front (podtrac, chartable, op3 and others all do).
fn audio_tail(u: &str) -> String {
    let n = norm_audio(u);
    let parts: Vec<&str> = n.split('/').filter(|s| !s.is_empty()).collect();
    parts[parts.len().saturating_sub(3)..].join("/")
}

fn norm_title(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// An episode, as either side describes it.
#[derive(Clone, Debug)]
pub struct Ep {
    pub key: String,
    pub url: String,
    pub title: String,
    pub published: i64,
}

/// Matches episodes there (`theirs`, keyed by uuid) to episodes here (`ours`, keyed by id
/// as a string). Audio address first, then its tail, then title, nearest date breaking a tie.
pub fn match_episodes(theirs: &[Ep], ours: &[Ep]) -> HashMap<String, i64> {
    fn index(ours: &[Ep], key: impl Fn(&Ep) -> String) -> HashMap<String, Option<usize>> {
        let mut m: HashMap<String, Option<usize>> = HashMap::new();
        for (i, e) in ours.iter().enumerate() {
            let k = key(e);
            if k.is_empty() {
                continue;
            }
            // A key two episodes share tells nothing.
            m.entry(k).and_modify(|v| *v = None).or_insert(Some(i));
        }
        m
    }
    let by_url = index(ours, |e| norm_audio(&e.url));
    let by_tail = index(ours, |e| audio_tail(&e.url));
    let mut by_title: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in ours.iter().enumerate() {
        let t = norm_title(&e.title);
        if !t.is_empty() {
            by_title.entry(t).or_default().push(i);
        }
    }
    let mut out = HashMap::new();
    for t in theirs {
        let hit = by_url
            .get(&norm_audio(&t.url))
            .copied()
            .flatten()
            .or_else(|| by_tail.get(&audio_tail(&t.url)).copied().flatten())
            .or_else(|| {
                let c = by_title.get(&norm_title(&t.title))?;
                c.iter()
                    .copied()
                    .min_by_key(|i| (ours[*i].published - t.published).abs())
                    .filter(|i| c.len() == 1 || (ours[*i].published - t.published).abs() < 3 * 86_400)
            });
        if let Some(i) = hit {
            if let Ok(id) = ours[i].key.parse() {
                out.insert(t.key.clone(), id);
            }
        }
    }
    out
}

// ---------- the sign-in, kept in Credential Manager ----------

#[cfg(windows)]
mod vault {
    use anyhow::Result;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn save(target: &str, secret: &str) -> Result<()> {
        let t = wide(target);
        let mut blob = secret.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(t.as_ptr() as *mut u16),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0)? };
        Ok(())
    }

    pub fn load(target: &str) -> Option<String> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            CredReadW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None, &mut p).ok()?;
            let c = &*p;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
            CredFree(p as *const _);
            String::from_utf8(bytes).ok()
        }
    }

    pub fn delete(target: &str) {
        let t = wide(target);
        unsafe {
            let _ = CredDeleteW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None);
        }
    }
}

#[cfg(not(windows))]
mod vault {
    pub fn save(_: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("only on Windows")
    }
    pub fn load(_: &str) -> Option<String> {
        None
    }
    pub fn delete(_: &str) {}
}

// ---------- state ----------

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub code: String,
    pub url: String,
    pub expires_at: i64,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub connected: bool,
    pub email: Option<String>,
    pub pairing: Option<Pairing>,
    /// What it is doing now, in words.
    pub busy: Option<String>,
    pub error: Option<String>,
    pub last_sync: Option<i64>,
    /// Podcasts followed there, and how many of them are matched to one here.
    pub podcasts_there: i64,
    pub podcasts_matched: i64,
    pub episodes_matched: i64,
    /// Places in episodes kept in step too, not only what's played.
    pub positions: bool,
    /// What the last sync did, in words.
    pub report: Option<String>,
}

#[derive(Default)]
struct Inner {
    access: Option<(String, i64)>,
    refresh: Option<String>,
    email: Option<String>,
    pairing: Option<Pairing>,
    busy: Option<String>,
    error: Option<String>,
    last_sync: Option<i64>,
    report: Option<String>,
    syncing: bool,
}

pub struct PocketCasts {
    inner: Mutex<Inner>,
    wake: tokio::sync::Notify,
    /// Bumped to call off a pairing under way.
    pairing_gen: AtomicU64,
    /// The Credential Manager entry: one per copy of Undertone (a test copy has its own).
    target: String,
    /// Look, but change nothing on either side (UNDERTONE_PC_DRYRUN=1), for testing.
    dry: bool,
}

/// The sign-in as kept: the refresh token, and the address it belongs to.
#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    refresh: String,
    email: Option<String>,
}

#[derive(Debug)]
struct ApiError {
    status: u16,
    code: String,
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.code.is_empty() {
            write!(f, "Pocket Casts answered {}", self.status)
        } else {
            write!(f, "Pocket Casts answered {} ({})", self.status, self.code)
        }
    }
}
impl std::error::Error for ApiError {}

fn api_error(e: &anyhow::Error) -> Option<&ApiError> {
    e.downcast_ref::<ApiError>()
}

fn st(app: &AppHandle) -> Arc<App> {
    app.state::<Arc<App>>().inner().clone()
}

pub fn pc(app: &AppHandle) -> Arc<PocketCasts> {
    app.state::<Arc<PocketCasts>>().inner().clone()
}

impl PocketCasts {
    pub fn new(identifier: &str) -> PocketCasts {
        let target = format!("Undertone Pocket Casts ({identifier})");
        let mut inner = Inner::default();
        if let Some(k) = vault::load(&target).and_then(|s| serde_json::from_str::<Kept>(&s).ok()) {
            inner.refresh = Some(k.refresh);
            inner.email = k.email;
        }
        PocketCasts {
            inner: Mutex::new(inner),
            wake: tokio::sync::Notify::new(),
            pairing_gen: AtomicU64::new(0),
            target,
            dry: std::env::var("UNDERTONE_PC_DRYRUN").is_ok_and(|v| v == "1"),
        }
    }

    pub fn connected(&self) -> bool {
        self.inner.lock().unwrap().refresh.is_some()
    }

    pub fn info(&self, db: &Db) -> Info {
        let i = self.inner.lock().unwrap();
        let count = |sql: &str| -> i64 { db.conn().query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
        Info {
            connected: i.refresh.is_some(),
            email: i.email.clone(),
            pairing: i.pairing.clone(),
            busy: i.busy.clone(),
            error: i.error.clone(),
            last_sync: i.last_sync.or_else(|| db.state("pc.last_sync").and_then(|v| v.parse().ok())),
            podcasts_there: count("SELECT COUNT(*) FROM pc_podcasts"),
            podcasts_matched: count("SELECT COUNT(*) FROM pc_podcasts WHERE podcast_id IS NOT NULL"),
            episodes_matched: count("SELECT COUNT(*) FROM pc_episodes WHERE episode_id IS NOT NULL"),
            positions: positions(db),
            report: i.report.clone(),
        }
    }

    fn set(&self, app: &AppHandle, f: impl FnOnce(&mut Inner)) {
        f(&mut self.inner.lock().unwrap());
        let _ = app.emit("pocketcasts-changed", self.info(&st(app).db));
    }

    fn keep(&self, refresh: &str, email: Option<String>) {
        let kept = Kept { refresh: refresh.to_string(), email };
        if let Err(e) = vault::save(&self.target, &serde_json::to_string(&kept).unwrap_or_default()) {
            log::warn!("couldn't keep the Pocket Casts sign-in: {e:#}");
        }
    }

    /// Asks to be woken for a sync soon.
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    // ---------- signing in ----------

    /// Starts pairing: the code to show, and the page to approve it on.
    pub async fn connect(self: &Arc<Self>, app: &AppHandle) -> Result<Info> {
        let http = st(app).http.clone();
        let r = post_json(&http, &format!("{API}/device/authorize"), None, &json!({ "scope": "tv" })).await?;
        let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let device_code = s("device_code");
        if device_code.is_empty() {
            bail!("Pocket Casts didn't give a code");
        }
        let url = Some(s("verification_uri_complete")).filter(|u| !u.is_empty()).unwrap_or_else(|| s("verification_uri"));
        let interval = r["interval"].as_u64().unwrap_or(5).max(5);
        let expires_at = now() + r["expires_in"].as_i64().unwrap_or(1800);
        let gen = self.pairing_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.set(app, |i| {
            i.pairing = Some(Pairing { code: s("user_code"), url, expires_at });
            i.error = None;
        });
        let me = self.clone();
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move { me.wait_for_approval(&app2, device_code, interval, expires_at, gen).await });
        Ok(self.info(&st(app).db))
    }

    async fn wait_for_approval(&self, app: &AppHandle, device_code: String, mut interval: u64, expires_at: i64, gen: u64) {
        let http = st(app).http.clone();
        loop {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            if self.pairing_gen.load(Ordering::SeqCst) != gen {
                return;
            }
            if now() > expires_at {
                self.set(app, |i| {
                    i.pairing = None;
                    i.error = Some("The code ran out before it was approved. Try again.".into());
                });
                return;
            }
            let body = json!({ "grant_type": "urn:ietf:params:oauth:grant-type:device_code", "device_code": device_code });
            match post_json(&http, &format!("{API}/user/token"), None, &body).await {
                Ok(v) => {
                    if self.pairing_gen.load(Ordering::SeqCst) != gen {
                        return;
                    }
                    let (Some(access), Some(refresh)) = (v["accessToken"].as_str(), v["refreshToken"].as_str()) else {
                        self.set(app, |i| {
                            i.pairing = None;
                            i.error = Some("Pocket Casts approved the code but sent no sign-in.".into());
                        });
                        return;
                    };
                    let email = v["email"].as_str().map(String::from);
                    self.keep(refresh, email.clone());
                    let expires = now() + v["expiresIn"].as_i64().unwrap_or(3600);
                    self.set(app, |i| {
                        i.access = Some((access.to_string(), expires));
                        i.refresh = Some(refresh.to_string());
                        i.email = email;
                        i.pairing = None;
                        i.error = None;
                    });
                    log::info!("Pocket Casts connected");
                    self.poke();
                    return;
                }
                Err(e) => match api_error(&e).map(|a| a.code.as_str()) {
                    Some("authorization_pending") => {}
                    Some("slow_down") => interval += 5,
                    _ => {
                        if self.pairing_gen.load(Ordering::SeqCst) != gen {
                            return;
                        }
                        log::warn!("Pocket Casts pairing failed: {e:#}");
                        self.set(app, |i| {
                            i.pairing = None;
                            i.error = Some(format!("Pairing didn't work: {e}"));
                        });
                        return;
                    }
                },
            }
        }
    }

    pub fn cancel(&self, app: &AppHandle) {
        self.pairing_gen.fetch_add(1, Ordering::SeqCst);
        self.set(app, |i| i.pairing = None);
    }

    /// Signs out and forgets every match. What's played here stays as it is.
    pub fn disconnect(&self, app: &AppHandle) {
        self.pairing_gen.fetch_add(1, Ordering::SeqCst);
        vault::delete(&self.target);
        let db = &st(app).db;
        let _ = db.conn().execute_batch("DELETE FROM pc_episodes; DELETE FROM pc_podcasts;");
        for k in ["pc.cursor", "pc.mapped_at", "pc.mapped_count", "pc.last_sync", "pc.device"] {
            db.set_state(k, None);
        }
        self.set(app, |i| *i = Inner::default());
    }

    /// A working access token, renewed when it is about to run out.
    async fn token(&self, app: &AppHandle) -> Result<String> {
        {
            let i = self.inner.lock().unwrap();
            if let Some((t, exp)) = &i.access {
                if *exp > now() + 120 {
                    return Ok(t.clone());
                }
            }
        }
        let refresh = self.inner.lock().unwrap().refresh.clone().ok_or_else(|| anyhow!("not connected to Pocket Casts"))?;
        let http = st(app).http.clone();
        let body = json!({ "grant_type": "refresh_token", "refresh_token": refresh });
        match post_json(&http, &format!("{API}/user/token"), None, &body).await {
            Ok(v) => {
                let access = v["accessToken"].as_str().ok_or_else(|| anyhow!("Pocket Casts sent no sign-in"))?.to_string();
                let expires = now() + v["expiresIn"].as_i64().unwrap_or(3600);
                // The refresh token changes each time: the new one must be kept.
                let email = self.inner.lock().unwrap().email.clone();
                if let Some(r) = v["refreshToken"].as_str() {
                    self.keep(r, email);
                    self.inner.lock().unwrap().refresh = Some(r.to_string());
                }
                self.inner.lock().unwrap().access = Some((access.clone(), expires));
                Ok(access)
            }
            Err(e) => {
                // Turned down: the sign-in is no good any more (signed out there, or too old).
                if api_error(&e).is_some_and(|a| (400..500).contains(&a.status)) {
                    vault::delete(&self.target);
                    self.set(app, |i| {
                        i.refresh = None;
                        i.access = None;
                        i.error = Some("Pocket Casts asked Undertone to sign in again. Connect it once more.".into());
                    });
                }
                Err(e)
            }
        }
    }

    /// A call with the access token, renewed once if Pocket Casts turns it down.
    async fn call_json(&self, app: &AppHandle, path: &str, body: &Value) -> Result<Value> {
        let http = st(app).http.clone();
        let t = self.token(app).await?;
        match post_json(&http, &format!("{API}{path}"), Some(&t), body).await {
            Err(e) if api_error(&e).is_some_and(|a| a.status == 401) => {
                self.inner.lock().unwrap().access = None;
                let t = self.token(app).await?;
                post_json(&http, &format!("{API}{path}"), Some(&t), body).await
            }
            r => r,
        }
    }

    async fn call_proto<Q: Message, A: Message + Default>(&self, app: &AppHandle, path: &str, q: &Q) -> Result<A> {
        let http = st(app).http.clone();
        let body = q.encode_to_vec();
        let t = self.token(app).await?;
        let bytes = match post_proto(&http, path, &t, body.clone()).await {
            Err(e) if api_error(&e).is_some_and(|a| a.status == 401) => {
                self.inner.lock().unwrap().access = None;
                let t = self.token(app).await?;
                post_proto(&http, path, &t, body).await?
            }
            r => r?,
        };
        A::decode(bytes.as_slice()).context("Pocket Casts sent something unexpected")
    }

    // ---------- syncing ----------

    /// Runs a sync now, unless one is already under way.
    pub async fn sync(self: &Arc<Self>, app: &AppHandle) -> Result<()> {
        if !self.connected() {
            return Ok(());
        }
        {
            let mut i = self.inner.lock().unwrap();
            if i.syncing {
                return Ok(());
            }
            i.syncing = true;
        }
        let r = self.sync_inner(app).await;
        let at = now();
        if r.is_ok() && !self.dry {
            st(app).db.set_state("pc.last_sync", Some(&at.to_string()));
        }
        self.set(app, |i| {
            i.syncing = false;
            i.busy = None;
            match &r {
                Ok(()) => {
                    i.last_sync = Some(at);
                    i.error = None;
                }
                // A sign-in turned down has said so already.
                Err(e) if i.refresh.is_some() => i.error = Some(format!("The last sync didn't finish: {e}")),
                Err(_) => {}
            }
        });
        r
    }

    async fn sync_inner(&self, app: &AppHandle) -> Result<()> {
        let db = st(app).db.clone();
        self.set(app, |i| i.busy = Some("Matching your podcasts".into()));
        self.map_podcasts(app).await?;
        if db.state("pc.cursor").is_none() {
            self.set(app, |i| i.busy = Some("Reading what you've played in Pocket Casts".into()));
            self.first_sync(app).await
        } else {
            self.set(app, |i| i.busy = Some("Syncing".into()));
            self.step(app).await
        }
    }

    /// Finds which podcasts there are which here, and lists their episodes. Done the first
    /// time, every six hours, and when podcasts come or go here.
    async fn map_podcasts(&self, app: &AppHandle) -> Result<()> {
        let db = st(app).db.clone();
        let http = st(app).http.clone();
        let here: Vec<(i64, String, String)> = {
            let c = db.conn();
            let v = c
                .prepare("SELECT id, feed_url, title FROM podcasts")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        let mapped_at: i64 = db.state("pc.mapped_at").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mapped_count: usize = db.state("pc.mapped_count").and_then(|v| v.parse().ok()).unwrap_or(0);
        if now() - mapped_at > 6 * 3600 || mapped_count != here.len() {
            let list: pb::UserPodcastListResponse = self
                .call_proto(app, "/user/podcast/list", &pb::UserPodcastListRequest { v: "2".into(), m: "mobile".into() })
                .await?;
            let uuids: Vec<String> = list.podcasts.into_iter().map(|p| p.uuid).filter(|u| !u.is_empty()).collect();
            let mut feeds: HashMap<String, String> = HashMap::new();
            for chunk in uuids.chunks(100) {
                feeds.extend(export_feed_urls(&http, chunk).await.unwrap_or_default());
            }
            let by_feed: HashMap<String, i64> = here.iter().map(|(id, u, _)| (norm_feed(u), *id)).collect();
            let mut taken: HashSet<i64> = HashSet::new();
            let mut matched: Vec<(String, Option<i64>)> = uuids
                .iter()
                .map(|u| {
                    let id = feeds.get(u).and_then(|f| by_feed.get(&norm_feed(f))).copied();
                    if let Some(id) = id {
                        taken.insert(id);
                    }
                    (u.clone(), id)
                })
                .collect();
            // Those not found by address: by title, from the podcast's own page there.
            let by_title: HashMap<String, i64> = here
                .iter()
                .filter(|(id, _, _)| !taken.contains(id))
                .map(|(id, _, t)| (norm_title(&crate::db::display_title(t.clone())), *id))
                .collect();
            for (u, id) in matched.iter_mut().filter(|m| m.1.is_none()) {
                if let Ok(full) = podcast_full(&http, u).await {
                    let t = norm_title(full["podcast"]["title"].as_str().unwrap_or(""));
                    if let Some(found) = by_title.get(&t).filter(|f| !taken.contains(f)) {
                        taken.insert(*found);
                        *id = Some(*found);
                    }
                }
            }
            {
                let mut c = db.conn();
                let tx = c.transaction()?;
                let keep: HashSet<&String> = uuids.iter().collect();
                let gone: Vec<String> = {
                    let mut s = tx.prepare("SELECT uuid FROM pc_podcasts")?;
                    let v = s.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
                    v.into_iter().filter(|u| !keep.contains(u)).collect()
                };
                for u in gone {
                    tx.execute("DELETE FROM pc_podcasts WHERE uuid = ?1", [&u])?;
                    tx.execute("DELETE FROM pc_episodes WHERE podcast_uuid = ?1", [&u])?;
                }
                for (u, id) in &matched {
                    tx.execute(
                        "INSERT INTO pc_podcasts(uuid, podcast_id) VALUES (?1, ?2)
                         ON CONFLICT(uuid) DO UPDATE SET podcast_id = excluded.podcast_id",
                        rusqlite::params![u, id],
                    )?;
                }
                tx.commit()?;
            }
            db.set_state("pc.mapped_at", Some(&now().to_string()));
            db.set_state("pc.mapped_count", Some(&here.len().to_string()));
        }

        // Episode lists, for podcasts with episodes here newer than the list there.
        let due: Vec<(String, i64)> = {
            let c = db.conn();
            let v = c
                .prepare(
                    "SELECT m.uuid, m.podcast_id FROM pc_podcasts m WHERE m.podcast_id IS NOT NULL
                     AND m.listed_at < COALESCE((SELECT MAX(first_seen) FROM episodes e WHERE e.podcast_id = m.podcast_id), 1)",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        let total = due.len();
        let mut done = 0;
        let mut jobs = futures_util::stream::iter(due.into_iter().map(|(u, id)| {
            let http = http.clone();
            async move { (podcast_full(&http, &u).await, u, id) }
        }))
        .buffer_unordered(6);
        while let Some((full, u, id)) = jobs.next().await {
            done += 1;
            if total > 20 && done % 20 == 0 {
                self.set(app, |i| i.busy = Some(format!("Matching episodes ({done} of {total} podcasts)")));
            }
            match full {
                Ok(full) => {
                    let theirs: Vec<Ep> = full["podcast"]["episodes"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|e| Ep {
                                    key: e["uuid"].as_str().unwrap_or("").to_string(),
                                    url: e["url"].as_str().unwrap_or("").to_string(),
                                    title: e["title"].as_str().unwrap_or("").to_string(),
                                    published: e["published"]
                                        .as_str()
                                        .and_then(|p| chrono::DateTime::parse_from_rfc3339(p).ok())
                                        .map(|d| d.timestamp())
                                        .unwrap_or(0),
                                })
                                .filter(|e| !e.key.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    store_matches(&db, &u, id, &theirs)?;
                    db.conn().execute("UPDATE pc_podcasts SET listed_at = ?2 WHERE uuid = ?1", rusqlite::params![u, now()])?;
                }
                // A private feed may not be listed there for anyone else: its episodes are
                // matched one by one as Pocket Casts mentions them.
                Err(e) => {
                    log::info!("Pocket Casts has no episode list for {u}: {e:#}");
                    db.conn().execute("UPDATE pc_podcasts SET listed_at = ?2 WHERE uuid = ?1", rusqlite::params![u, now()])?;
                }
            }
        }
        Ok(())
    }

    /// The first sync: everything there, met with everything here.
    async fn first_sync(&self, app: &AppHandle) -> Result<()> {
        let db = st(app).db.clone();
        let positions = positions(&db);
        let at = self.call_json(app, "/user/last_sync_at", &json!({ "m": "mobile", "v": 2 })).await?;
        let cursor = at["lastSyncAt"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp_millis())
            .unwrap_or_else(|| now() * 1000);

        let pods: Vec<String> = {
            let c = db.conn();
            let v = c
                .prepare("SELECT uuid FROM pc_podcasts WHERE podcast_id IS NOT NULL")?
                .query_map([], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        let total = pods.len();
        let mut done = 0;
        let mut jobs = futures_util::stream::iter(pods.into_iter().map(|u| async move {
            let r = self.call_json(app, "/user/podcast/episodes", &json!({ "uuid": u })).await;
            (u, r)
        }))
        .buffer_unordered(4);
        while let Some((u, r)) = jobs.next().await {
            done += 1;
            if done % 10 == 0 {
                self.set(app, |i| i.busy = Some(format!("Reading what you've played in Pocket Casts ({done} of {total} podcasts)")));
            }
            let r = r?;
            let mut c = db.conn();
            let tx = c.transaction()?;
            // What isn't mentioned hasn't been touched there: not played.
            tx.execute("UPDATE pc_episodes SET pc_state = 1, pc_pos = 0 WHERE podcast_uuid = ?1", [&u])?;
            for e in r["episodes"].as_array().into_iter().flatten() {
                let Some(uuid) = e["uuid"].as_str() else { continue };
                let status = e["playingStatus"].as_i64().unwrap_or(1);
                let pos = e["playedUpTo"].as_f64().unwrap_or(0.0);
                tx.execute(
                    "INSERT INTO pc_episodes(uuid, podcast_uuid, pc_state, pc_pos) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(uuid) DO UPDATE SET pc_state = excluded.pc_state, pc_pos = excluded.pc_pos",
                    rusqlite::params![uuid, u, status, pos],
                )?;
            }
            tx.commit()?;
        }
        drop(jobs);
        self.look_up_unmatched(app).await?;

        // Meet: what each side should become, and the state both then share.
        let rows = joined(&db, "")?;
        let mut to_ut: Vec<(i64, Play)> = Vec::new();
        let mut to_pc: Vec<(String, String, Play)> = Vec::new();
        let mut bases: Vec<(String, Play)> = Vec::with_capacity(rows.len());
        for r in rows {
            let ut = Play::from_ut(r.played, r.position);
            let there = Play::from_pc(r.pc_state.unwrap_or(1), r.pc_pos);
            let goal = Play::first(ut, there, positions);
            if !Play::same(ut, goal, positions) {
                to_ut.push((r.episode_id, goal));
            }
            if !Play::same(there, goal, positions) {
                to_pc.push((r.uuid.clone(), r.podcast_uuid.clone(), goal));
            }
            bases.push((r.uuid, goal));
        }
        let report = describe(&to_ut, &to_pc);
        if self.dry {
            log::info!("Pocket Casts first sync (looking only): {report}");
            self.set(app, |i| i.report = Some(format!("Looking only: {report}")));
            return Ok(());
        }
        let applied = apply_here(app, &to_ut, false);
        // Agreed only once Pocket Casts has it: if this fails, the next try meets them again.
        let cursor = self.exchange(app, cursor, &to_pc, positions).await?;
        set_bases(&db, &bases, &applied)?;
        db.set_state("pc.cursor", Some(&cursor.to_string()));
        log::info!("Pocket Casts first sync: {report}");
        self.set(app, |i| i.report = Some(report));
        Ok(())
    }

    /// A sync after the first: send what changed here, take what changed there.
    async fn step(&self, app: &AppHandle) -> Result<()> {
        let db = st(app).db.clone();
        let positions = positions(&db);
        let cursor: i64 = db.state("pc.cursor").and_then(|v| v.parse().ok()).unwrap_or(0);
        // Episodes matched since the last sync meet as on the first; the rest send what changed.
        let rows = joined(
            &db,
            "AND (m.base_state IS NULL OR e.played != (m.base_state = 3)
                  OR (e.played = 0 AND ((e.position > 5) != (m.base_state = 2) OR ABS(e.position - m.base_pos) >= 30)))",
        )?;
        let mut to_ut: Vec<(i64, Play)> = Vec::new();
        let mut to_pc: Vec<(String, String, Play)> = Vec::new();
        let mut bases: Vec<(String, Play)> = Vec::new();
        for r in rows {
            let ut = Play::from_ut(r.played, r.position);
            match r.base {
                None => {
                    let there = Play::from_pc(r.pc_state.unwrap_or(1), r.pc_pos);
                    let goal = Play::first(ut, there, positions);
                    if !Play::same(ut, goal, positions) {
                        to_ut.push((r.episode_id, goal));
                    }
                    if !Play::same(there, goal, positions) {
                        to_pc.push((r.uuid.clone(), r.podcast_uuid.clone(), goal));
                    }
                    bases.push((r.uuid, goal));
                }
                Some(base) if !Play::same(ut, base, positions) => {
                    to_pc.push((r.uuid.clone(), r.podcast_uuid.clone(), ut));
                    bases.push((r.uuid, ut));
                }
                Some(_) => {}
            }
        }
        if self.dry {
            let report = describe(&to_ut, &to_pc);
            log::info!("Pocket Casts sync (looking only): {report}");
            self.set(app, |i| i.report = Some(format!("Looking only: {report}")));
            return Ok(());
        }
        let applied = apply_here(app, &to_ut, false);
        // Agreed only once Pocket Casts has it, so a failed send is sent again next time.
        let cursor = self.exchange(app, cursor, &to_pc, positions).await?;
        set_bases(&db, &bases, &applied)?;
        db.set_state("pc.cursor", Some(&cursor.to_string()));
        if !to_pc.is_empty() || !to_ut.is_empty() {
            log::info!("Pocket Casts sync: sent {}, met {}", to_pc.len(), to_ut.len());
        }
        Ok(())
    }

    /// Sends changes (in batches) and takes in what changed there since `cursor`. Returns
    /// the new cursor.
    async fn exchange(&self, app: &AppHandle, cursor: i64, out: &[(String, String, Play)], positions: bool) -> Result<i64> {
        let db = st(app).db.clone();
        let device = device_id(&db);
        let sent: HashSet<&str> = out.iter().map(|(u, _, _)| u.as_str()).collect();
        let ms = now() * 1000;
        let batches: Vec<&[(String, String, Play)]> = if out.is_empty() { vec![&[]] } else { out.chunks(400).collect() };
        let mut took: Vec<(i64, Play)> = Vec::new();
        let mut unknown: Vec<(String, String)> = Vec::new();
        let mut new_cursor = cursor;
        for batch in batches {
            let req = pb::SyncUpdateRequest {
                device_utc_time_ms: ms,
                last_modified: cursor,
                device_id: device.clone(),
                records: batch.iter().map(|(u, p, play)| record(u, p, *play, positions, ms)).collect(),
            };
            let resp: pb::SyncUpdateResponse = self.call_proto(app, "/user/sync/update", &req).await?;
            let eps = resp.records.iter().filter(|r| r.episode.is_some()).count();
            if eps > 0 {
                log::info!("Pocket Casts sent {eps} episode changes ({} records in all)", resp.records.len());
            }
            for e in resp.records.into_iter().filter_map(|r| r.episode) {
                if sent.contains(e.uuid.as_str()) {
                    continue;
                }
                match take(&db, &e, positions)? {
                    Took::Change(id, play) => took.push((id, play)),
                    Took::Unknown => unknown.push((e.podcast_uuid.clone(), e.uuid.clone())),
                    Took::Nothing => {}
                }
            }
            new_cursor = new_cursor.max(resp.last_modified);
        }
        // Episodes there that haven't been matched yet, because they're new or private.
        if !unknown.is_empty() {
            self.look_up(app, &unknown).await?;
        }
        if !took.is_empty() {
            let applied = apply_here(app, &took, true);
            set_bases(&db, &[], &applied)?;
            log::info!("Pocket Casts: took {} changes", took.len());
        }
        Ok(new_cursor)
    }

    /// Matches episodes Pocket Casts mentioned that weren't matched yet: those played or
    /// started there.
    async fn look_up_unmatched(&self, app: &AppHandle) -> Result<()> {
        let db = st(app).db.clone();
        let want: Vec<(String, String)> = {
            let c = db.conn();
            let v = c
                .prepare(
                    "SELECT m.podcast_uuid, m.uuid FROM pc_episodes m JOIN pc_podcasts p ON p.uuid = m.podcast_uuid
                     WHERE m.episode_id IS NULL AND m.pc_state IN (2, 3) AND p.podcast_id IS NOT NULL",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        self.look_up(app, &want).await
    }

    async fn look_up(&self, app: &AppHandle, want: &[(String, String)]) -> Result<()> {
        let db = st(app).db.clone();
        for chunk in want.chunks(100) {
            let req = pb::PodcastsEpisodesRequest {
                podcast_uuids: chunk.iter().map(|(p, _)| p.clone()).collect(),
                episode_uuids: chunk.iter().map(|(_, e)| e.clone()).collect(),
            };
            let resp: pb::EpisodesResponse = match self.call_proto(app, "/user/episodes", &req).await {
                Ok(r) => r,
                Err(e) => {
                    log::info!("Pocket Casts couldn't describe {} episodes: {e:#}", chunk.len());
                    continue;
                }
            };
            let mut by_pod: HashMap<String, Vec<(Ep, i64, f64)>> = HashMap::new();
            for e in resp.episodes {
                by_pod.entry(e.podcast_uuid.clone()).or_default().push((
                    Ep { key: e.uuid, url: e.url, title: e.title, published: e.published.map(|p| p.seconds).unwrap_or(0) },
                    e.playing_status as i64,
                    e.played_up_to as f64,
                ));
            }
            for (pod, eps) in by_pod {
                let Some(id) = podcast_here(&db, &pod) else { continue };
                let theirs: Vec<Ep> = eps.iter().map(|(e, _, _)| e.clone()).collect();
                store_matches(&db, &pod, id, &theirs)?;
                let c = db.conn();
                for (e, status, pos) in eps {
                    c.execute(
                        "UPDATE pc_episodes SET pc_state = ?2, pc_pos = ?3 WHERE uuid = ?1",
                        rusqlite::params![e.key, status.max(1), pos],
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// What a first meeting did, in words.
fn describe(to_ut: &[(i64, Play)], to_pc: &[(String, String, Play)]) -> String {
    let played = |v: &mut dyn Iterator<Item = Play>| v.filter(|p| *p == Play::Played).count();
    let ut_played = played(&mut to_ut.iter().map(|x| x.1));
    let pc_played = played(&mut to_pc.iter().map(|x| x.2));
    let ut_places = to_ut.iter().filter(|x| matches!(x.1, Play::Progress(_))).count();
    let pc_places = to_pc.iter().filter(|x| matches!(x.2, Play::Progress(_))).count();
    format!(
        "{} marked played here and {} in Pocket Casts; {} places brought here and {} sent there.",
        ut_played.to_formatted(),
        pc_played.to_formatted(),
        ut_places.to_formatted(),
        pc_places.to_formatted()
    )
}

trait Formatted {
    fn to_formatted(&self) -> String;
}
impl Formatted for usize {
    fn to_formatted(&self) -> String {
        let s = self.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        out
    }
}

/// Keeping places in step, not only what's played (on unless turned off).
pub fn positions(db: &Db) -> bool {
    db.state("pc.positions").as_deref() != Some("0")
}

fn device_id(db: &Db) -> String {
    if let Some(d) = db.state("pc.device") {
        return d;
    }
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let id = format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32]);
    db.set_state("pc.device", Some(&id));
    id
}

fn record(uuid: &str, podcast: &str, play: Play, positions: bool, ms: i64) -> pb::Record {
    let mut e = pb::SyncUserEpisode {
        uuid: uuid.to_string(),
        podcast_uuid: podcast.to_string(),
        playing_status: Some(pb::Int32Value { value: play.code() as i32 }),
        playing_status_modified: Some(pb::Int64Value { value: ms }),
        ..Default::default()
    };
    if positions && play != Play::Played {
        e.played_up_to = Some(pb::Int64Value { value: play.pos().round() as i64 });
        e.played_up_to_modified = Some(pb::Int64Value { value: ms });
    }
    pb::Record { episode: Some(e) }
}

enum Took {
    Change(i64, Play),
    Unknown,
    Nothing,
}

/// Takes in one change from there: remembers it, and says what should change here.
fn take(db: &Db, e: &pb::SyncUserEpisode, positions: bool) -> Result<Took> {
    let c = db.conn();
    let row: Option<(Option<i64>, Option<i64>, f64, Option<i64>, f64)> = c
        .query_row(
            "SELECT episode_id, pc_state, pc_pos, base_state, base_pos FROM pc_episodes WHERE uuid = ?1",
            [&e.uuid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .ok();
    let Some((episode, pc_state, pc_pos, base_state, base_pos)) = row else {
        let status = e.playing_status.as_ref().map(|v| v.value as i64).unwrap_or(1);
        if status >= 2 && !e.podcast_uuid.is_empty() {
            c.execute(
                "INSERT OR IGNORE INTO pc_episodes(uuid, podcast_uuid, pc_state, pc_pos) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![e.uuid, e.podcast_uuid, status, e.played_up_to.as_ref().map(|v| v.value as f64).unwrap_or(0.0)],
            )?;
            return Ok(Took::Unknown);
        }
        return Ok(Took::Nothing);
    };
    let status = e.playing_status.as_ref().map(|v| v.value as i64).or(pc_state).unwrap_or(1);
    let pos = e.played_up_to.as_ref().map(|v| v.value as f64).unwrap_or(pc_pos);
    c.execute("UPDATE pc_episodes SET pc_state = ?2, pc_pos = ?3 WHERE uuid = ?1", rusqlite::params![e.uuid, status, pos])?;
    let there = Play::from_pc(status, pos);
    let Some(episode) = episode else { return Ok(Took::Unknown) };
    match base_state {
        Some(b) if Play::same(Play::from_pc(b, base_pos), there, positions) => Ok(Took::Nothing),
        Some(_) => Ok(Took::Change(episode, there.coarse(positions))),
        // Never met: the next sync meets it as on the first.
        None => Ok(Took::Nothing),
    }
}

struct Joined {
    uuid: String,
    podcast_uuid: String,
    episode_id: i64,
    pc_state: Option<i64>,
    pc_pos: f64,
    base: Option<Play>,
    played: bool,
    position: f64,
}

/// Matched episodes with their state on both sides (and `filter` added to the WHERE).
fn joined(db: &Db, filter: &str) -> Result<Vec<Joined>> {
    let c = db.conn();
    let sql = format!(
        "SELECT m.uuid, m.podcast_uuid, m.episode_id, m.pc_state, m.pc_pos, m.base_state, m.base_pos, e.played, e.position
         FROM pc_episodes m JOIN episodes e ON e.id = m.episode_id
         JOIN pc_podcasts p ON p.uuid = m.podcast_uuid AND p.podcast_id = e.podcast_id
         WHERE 1 = 1 {filter}"
    );
    let v = c
        .prepare(&sql)?
        .query_map([], |r| {
            let base: Option<i64> = r.get(5)?;
            let base_pos: f64 = r.get(6)?;
            Ok(Joined {
                uuid: r.get(0)?,
                podcast_uuid: r.get(1)?,
                episode_id: r.get(2)?,
                pc_state: r.get(3)?,
                pc_pos: r.get(4)?,
                base: base.map(|b| Play::from_pc(b, base_pos)),
                played: r.get(7)?,
                position: r.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(v)
}

/// Records what both sides now agree on: for the listed episodes there, and for each
/// episode here that took a change (every uuid matched to it).
fn set_bases(db: &Db, bases: &[(String, Play)], applied: &[(i64, Play)]) -> Result<()> {
    let mut c = db.conn();
    let tx = c.transaction()?;
    {
        let mut s = tx.prepare("UPDATE pc_episodes SET base_state = ?2, base_pos = ?3 WHERE uuid = ?1")?;
        for (u, p) in bases {
            s.execute(rusqlite::params![u, p.code(), p.pos()])?;
        }
        let mut s = tx.prepare("UPDATE pc_episodes SET base_state = ?2, base_pos = ?3 WHERE episode_id = ?1")?;
        for (id, p) in applied {
            s.execute(rusqlite::params![id, p.code(), p.pos()])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The podcast here a podcast there is matched to.
fn podcast_here(db: &Db, uuid: &str) -> Option<i64> {
    db.conn().query_row("SELECT podcast_id FROM pc_podcasts WHERE uuid = ?1", [uuid], |r| r.get(0)).ok().flatten()
}

/// Matches a podcast's episodes there to those here, and remembers the matches.
fn store_matches(db: &Db, pc_podcast: &str, podcast_id: i64, theirs: &[Ep]) -> Result<()> {
    let ours: Vec<Ep> = {
        let c = db.conn();
        let v = c
            .prepare("SELECT id, url, title, pub_date FROM episodes WHERE podcast_id = ?1")?
            .query_map([podcast_id], |r| {
                Ok(Ep { key: r.get::<_, i64>(0)?.to_string(), url: r.get(1)?, title: r.get(2)?, published: r.get(3)? })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        v
    };
    let m = match_episodes(theirs, &ours);
    let mut c = db.conn();
    let tx = c.transaction()?;
    {
        let mut s = tx.prepare(
            "INSERT INTO pc_episodes(uuid, podcast_uuid, episode_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(uuid) DO UPDATE SET podcast_uuid = excluded.podcast_uuid,
               episode_id = COALESCE(excluded.episode_id, pc_episodes.episode_id)",
        )?;
        for t in theirs {
            s.execute(rusqlite::params![t.key, pc_podcast, m.get(&t.key)])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Makes changes from Pocket Casts here, and tells the window and the other PCs. The episode
/// in the player is left alone while it plays: what happens here then is the newer news.
/// A place that arrives `live` was just listened to; one found on the first sync may be an
/// old half-listen, so it isn't made to look recent. Returns what was changed.
fn apply_here(app: &AppHandle, changes: &[(i64, Play)], live: bool) -> Vec<(i64, Play)> {
    if changes.is_empty() {
        return vec![];
    }
    let s = st(app);
    let (playing_id, playing) = {
        let p = s.player.lock().unwrap();
        (p.episode_id, p.playing)
    };
    let mut done = Vec::new();
    let mut any_played = false;
    for (id, play) in changes {
        if playing && playing_id == Some(*id) {
            continue;
        }
        let r = match play {
            Play::Played => {
                any_played = true;
                s.db.set_played(*id, true)
            }
            Play::Unplayed => s
                .db
                .conn()
                .execute("UPDATE episodes SET played = 0, position = 0 WHERE id = ?1", [id])
                .map(|_| ())
                .map_err(Into::into),
            Play::Progress(p) => s
                .db
                .conn()
                .execute(
                    "UPDATE episodes SET played = 0, position = ?2,
                       last_played_at = CASE WHEN ?4 THEN ?3 ELSE COALESCE(last_played_at, pub_date) END WHERE id = ?1",
                    rusqlite::params![id, p, now(), live],
                )
                .map(|_| ())
                .map_err(Into::into),
        };
        match r {
            Ok(()) => done.push((*id, *play)),
            Err(e) => log::warn!("couldn't take a change from Pocket Casts: {e:#}"),
        }
    }
    if done.is_empty() {
        return done;
    }
    s.sync.note(&s.db, What::Episodes(done.iter().map(|d| d.0).collect()));
    if any_played {
        s.sync.note(&s.db, What::Queue);
        crate::queue_changed(app);
    }
    if done.len() <= 20 {
        for (id, play) in &done {
            let _ = app.emit("episode-changed", *id);
            if let Play::Progress(p) = play {
                let _ = app.emit("progress-changed", json!({ "kind": "podcast", "id": id, "position": p, "at": now() }));
            }
        }
    }
    let _ = app.emit("library-changed", ());
    let _ = app.emit("inbox-changed", ());
    done
}

// ---------- the wire ----------

async fn post_json(http: &reqwest::Client, url: &str, token: Option<&str>, body: &Value) -> Result<Value> {
    let mut req = http.post(url).timeout(Duration::from_secs(60)).json(body);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.with_context(|| format!("couldn't reach Pocket Casts ({url})"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let code = v["error"].as_str().or(v["errorMessageId"].as_str()).unwrap_or("").to_string();
        return Err(ApiError { status: status.as_u16(), code }.into());
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn post_proto(http: &reqwest::Client, path: &str, token: &str, body: Vec<u8>) -> Result<Vec<u8>> {
    let resp = http
        .post(format!("{API}{path}"))
        .timeout(Duration::from_secs(120))
        .bearer_auth(token)
        .header("Content-Type", "application/octet-stream")
        .header("Accept", "application/octet-stream")
        .body(body)
        .send()
        .await
        .context("couldn't reach Pocket Casts")?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let code = v["error"].as_str().or(v["errorMessageId"].as_str()).unwrap_or("").to_string();
        return Err(ApiError { status: status.as_u16(), code }.into());
    }
    Ok(resp.bytes().await?.to_vec())
}

/// Feed addresses for podcasts there. No sign-in needed.
async fn export_feed_urls(http: &reqwest::Client, uuids: &[String]) -> Result<HashMap<String, String>> {
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("uuids", &uuids.join(","))
        .append_pair("v", "1.7")
        .append_pair("av", env!("CARGO_PKG_VERSION"))
        .append_pair("dt", "2")
        .append_pair("m", "Undertone")
        .append_pair("scope", "mobile")
        .finish();
    let v: Value = http
        .post(format!("{MAIN}/import/export_feed_urls"))
        .timeout(Duration::from_secs(60))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(v["result"]
        .as_object()
        .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default())
}

/// A podcast's page there, with every episode. No sign-in needed.
async fn podcast_full(http: &reqwest::Client, uuid: &str) -> Result<Value> {
    let v: Value = http
        .get(format!("{CACHE}/mobile/podcast/full/{uuid}"))
        .timeout(Duration::from_secs(60))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if v["podcast"].is_null() {
        bail!("no podcast");
    }
    Ok(v)
}

/// Syncs a little after launch, then every few minutes, and whenever poked.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let me = pc(&app);
        loop {
            if me.connected() {
                if let Err(e) = me.sync(&app).await {
                    log::warn!("Pocket Casts sync failed: {e:#}");
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(EVERY) => {}
                _ = me.wake.notified() => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(key: &str, url: &str, title: &str, published: i64) -> Ep {
        Ep { key: key.into(), url: url.into(), title: title.into(), published }
    }

    #[test]
    fn episodes_match_by_address_then_tail_then_title() {
        let ours = vec![
            ep("1", "https://cdn.example.com/show/ep1.mp3?x=1", "Episode One", 1_000_000),
            ep("2", "https://sphinx.acast.com/p/acast/s/show/e/abc/media.mp3", "Two", 2_000_000),
            ep("3", "https://other.example.com/3.mp3", "The Third One!", 3_000_000),
            ep("4", "https://x.example.com/a.mp3", "Repeat", 4_000_000),
            ep("5", "https://x.example.com/b.mp3", "Repeat", 9_000_000),
        ];
        let theirs = vec![
            ep("u1", "http://cdn.example.com/show/ep1.mp3", "Episode One (renamed)", 0),
            ep("u2", "https://dts.podtrac.com/redirect.mp3/sphinx.acast.com/p/acast/s/show/e/abc/media.mp3", "", 0),
            ep("u3", "https://moved.example.com/x.mp3", "the third one", 3_100_000),
            ep("u5", "https://elsewhere/zzz.mp3", "Repeat", 9_050_000),
            ep("u9", "https://nowhere/none.mp3", "Unknown", 0),
        ];
        let m = match_episodes(&theirs, &ours);
        assert_eq!(m.get("u1"), Some(&1));
        assert_eq!(m.get("u2"), Some(&2));
        assert_eq!(m.get("u3"), Some(&3));
        assert_eq!(m.get("u5"), Some(&5));
        assert_eq!(m.get("u9"), None);
    }

    #[test]
    fn first_meeting_and_sameness() {
        use Play::*;
        assert_eq!(Play::first(Played, Unplayed, true), Played);
        assert_eq!(Play::first(Unplayed, Played, true), Played);
        assert_eq!(Play::first(Progress(100.0), Progress(400.0), true), Progress(400.0));
        assert_eq!(Play::first(Unplayed, Progress(400.0), true), Progress(400.0));
        // Places left alone when only what's played is kept in step.
        assert_eq!(Play::first(Unplayed, Progress(400.0), false), Unplayed);
        assert!(Play::same(Progress(100.0), Progress(120.0), true));
        assert!(!Play::same(Progress(100.0), Progress(200.0), true));
        assert!(Play::same(Progress(100.0), Unplayed, false));
        assert!(!Play::same(Played, Unplayed, false));
        assert_eq!(Play::from_pc(2, 3.0), Unplayed);
        assert_eq!(Play::from_pc(3, 50.0), Played);
    }

    #[test]
    fn records_round_trip() {
        let r = record("e", "p", Play::Progress(612.4), true, 1_700_000_000_000);
        let resp = pb::SyncUpdateResponse { last_modified: 5, records: vec![r] };
        let back = pb::SyncUpdateResponse::decode(resp.encode_to_vec().as_slice()).unwrap();
        let e = back.records[0].episode.as_ref().unwrap();
        assert_eq!(e.playing_status.as_ref().unwrap().value, 2);
        assert_eq!(e.played_up_to.as_ref().unwrap().value, 612);
        // A podcast record (field 1) is skipped, not mistaken for an episode.
        let mut bytes = vec![0x12u8]; // field 2 (records), length-delimited
        let rec = [0x0au8, 0x02, 0x0a, 0x00]; // Record { podcast (1): { uuid: "" } }
        bytes.push(rec.len() as u8);
        bytes.extend_from_slice(&rec);
        let only = pb::SyncUpdateResponse::decode(bytes.as_slice()).unwrap();
        assert!(only.records[0].episode.is_none());
    }

    #[test]
    fn feeds_compare_loosely() {
        assert_eq!(norm_feed("HTTPS://www.Example.com/feed/"), norm_feed("http://example.com/feed"));
        assert_eq!(audio_tail("https://a/b/c/d/e.mp3?x"), "c/d/e.mp3");
    }
}

// ---------- commands ----------

type R<T> = std::result::Result<T, String>;

#[tauri::command]
pub async fn pc_info(app: AppHandle) -> R<Info> {
    Ok(pc(&app).info(&st(&app).db))
}

/// Starts pairing: shows a code to approve at pocketcasts.com/pair.
#[tauri::command]
pub async fn pc_connect(app: AppHandle) -> R<Info> {
    pc(&app).connect(&app).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pc_cancel(app: AppHandle) -> R<Info> {
    let p = pc(&app);
    p.cancel(&app);
    Ok(p.info(&st(&app).db))
}

#[tauri::command]
pub async fn pc_disconnect(app: AppHandle) -> R<Info> {
    let p = pc(&app);
    p.disconnect(&app);
    Ok(p.info(&st(&app).db))
}

#[tauri::command]
pub async fn pc_sync_now(app: AppHandle) -> R<Info> {
    let p = pc(&app);
    p.sync(&app).await.map_err(|e| e.to_string())?;
    Ok(p.info(&st(&app).db))
}

/// Keeps places in step too, or only what's played. Turning it on meets every episode
/// afresh, so places on either side are brought together.
#[tauri::command]
pub async fn pc_set_positions(app: AppHandle, on: bool) -> R<Info> {
    let s = st(&app);
    s.db.set_state("pc.positions", Some(if on { "1" } else { "0" }));
    if on {
        let _ = s.db.conn().execute("UPDATE pc_episodes SET base_state = NULL", []);
    }
    let p = pc(&app);
    p.poke();
    Ok(p.info(&s.db))
}

