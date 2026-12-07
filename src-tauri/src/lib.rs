mod analysis;
mod bookdb;
mod books;
mod catalog;
mod datamove;
mod db;
mod feeds;
mod kept;
mod logger;
mod media;
mod mix;
mod mp4;
mod overlay;
mod probe;
mod remote;
mod settings;
mod smtc;
mod update;

use db::{Db, Episode, Podcast};
use media::Media;
use mix::{MixConfig, MixHandle, MixState};
use serde::{Deserialize, Serialize};
use serde_json::json;
use settings::Settings;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// Both webviews must share these exactly (they share one WebView2 environment).
/// Media keys are handled natively (smtc.rs), so Chromium's own handling is off;
/// autoplay is allowed so hotkeys can start playback without a click. The player
/// lives in a window that is usually hidden, so its timers must not be slowed down
/// the way a background tab's are (silence trimming relies on them).
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,HardwareMediaKeyHandling \
     --autoplay-policy=no-user-gesture-required --disable-background-timer-throttling \
     --disable-renderer-backgrounding --disable-backgrounding-occluded-windows";

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerState {
    pub episode_id: Option<i64>,
    pub podcast_id: Option<i64>,
    pub title: String,
    pub podcast_title: String,
    pub art_url: Option<String>,
    pub playing: bool,
    pub buffering: bool,
    pub position: f64,
    pub duration: f64,
    pub speed: f64,
    pub volume: f64,
    pub error: Option<String>,
    pub next_title: Option<String>,
    pub lift_db: f64,
    pub duck_db: f64,
    /// Speed including the pauses being trimmed.
    pub eff_speed: f64,
    /// Silence trimming level for this episode: off, mild, medium or max.
    pub trim: String,
    /// Trimming is actually happening (the episode has been analysed).
    pub trimming: bool,
    /// Seconds until the sleep timer pauses; -1 means at the end of the episode.
    pub sleep_left: Option<f64>,
    pub chapter: Option<String>,
    /// Set while an audiobook is playing. Then `title` is the chapter, `podcast_title`
    /// the book, and `position` and `duration` are within the chapter.
    pub book_id: Option<i64>,
    /// Where the book is as a whole, in seconds, and how long it is.
    pub book_position: f64,
    pub book_duration: f64,
    /// The file of the book that is playing, and the place in it.
    pub book_file: Option<i64>,
    pub book_offset: f64,
    /// What switching would go to: "book" or "podcast", and its title.
    pub swap_kind: Option<String>,
    pub swap_title: Option<String>,
    /// The library the player's ids belong to (see remote.rs).
    pub library: Option<String>,
}

/// Which of the two things you listen to is in the player, and where each was left:
/// the podcast episode and the audiobook. Kept in the library database by the app
/// itself, so it survives a restart whatever the window was doing.
#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ResumeState {
    /// "podcast" or "book": what was in the player last.
    pub active: Option<String>,
    pub episode_id: Option<i64>,
    pub book_id: Option<i64>,
}

pub struct App {
    db: Arc<Db>,
    http: reqwest::Client,
    media: Arc<Media>,
    mix: MixHandle,
    settings: RwLock<Settings>,
    config_dir: PathBuf,
    player: Mutex<PlayerState>,
    refreshing: AtomicBool,
    hotkeys: Mutex<HashMap<u32, String>>,
    hotkey_errors: Mutex<Vec<String>>,
    smtc: smtc::Smtc,
    analyzer: Arc<analysis::Analyzer>,
    chapter_cache: Mutex<HashMap<i64, Vec<analysis::Chapter>>>,
    /// Set when the player's page was reloaded while it was playing.
    resume_after_reload: AtomicBool,
    /// Where the main window sits, remembered between runs.
    window_place: Mutex<Option<WindowPlace>>,
    window_place_saved: Mutex<Option<WindowPlace>>,
    /// The window was maximised last time; applied the first time it is shown.
    maximize_on_show: AtomicBool,
    /// The audiobook folders are being read; and whether to read them again after.
    scanning: AtomicBool,
    scan_again: AtomicBool,
    /// Another PC's library this one uses, if any.
    remote: remote::Remote,
    /// This PC's library, shared with other PCs.
    host: remote::Host,
    /// Copies kept here of episodes and books from another PC's library.
    kept: kept::Kept,
}

/// The main window's position and size (physical pixels) when it isn't maximised.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
struct WindowPlace {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

/// The tray menu's entries that change with what is playing.
struct TrayMenu {
    now: MenuItem<tauri::Wry>,
    play: MenuItem<tauri::Wry>,
    next: MenuItem<tauri::Wry>,
    swap: MenuItem<tauri::Wry>,
}

type R<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl App {
    fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }
    fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.write().unwrap();
        f(&mut s);
        settings::save(&self.config_dir, &s);
    }
}

fn mix_config(s: &Settings) -> MixConfig {
    MixConfig {
        manage: s.manage_game_volume,
        default_mix: s.default_game_mix as f32,
        game_mix: s.game_mix.iter().map(|(k, v)| (k.to_lowercase(), *v as f32)).collect(),
        voice_apps: if s.duck_voice_chat { s.voice_apps.iter().map(|v| v.to_lowercase()).collect() } else { Vec::new() },
        pinned: s.pinned_app.clone(),
    }
}

fn command_main(app: &AppHandle, cmd: serde_json::Value) {
    let _ = app.emit_to("main", "player-command", cmd);
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        if app.state::<Arc<App>>().maximize_on_show.swap(false, Ordering::SeqCst) {
            let _ = w.maximize();
        }
        let _ = w.set_focus();
    }
}

// ---------- the main window's place ----------

fn window_place_file(dir: &std::path::Path) -> PathBuf {
    dir.join("window.json")
}

/// Notes where the main window is now (called as it moves and resizes).
fn note_window_place(window: &tauri::Window) {
    if window.is_minimized().unwrap_or(true) || !window.is_visible().unwrap_or(false) {
        return;
    }
    let st = window.state::<Arc<App>>();
    let mut place = st.window_place.lock().unwrap();
    if window.is_maximized().unwrap_or(false) {
        // Keep the size it had before, for when it is restored.
        let mut p = place.unwrap_or_default();
        p.maximized = true;
        *place = Some(p);
    } else if let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) {
        if size.width >= 400 && size.height >= 300 {
            *place = Some(WindowPlace { x: pos.x, y: pos.y, width: size.width, height: size.height, maximized: false });
        }
    }
}

/// Writes the window's place to disk if it has changed since the last write.
fn save_window_place(app: &AppHandle) {
    let st = app.state::<Arc<App>>();
    let place = *st.window_place.lock().unwrap();
    let mut saved = st.window_place_saved.lock().unwrap();
    if place.is_none() || place == *saved {
        return;
    }
    if let Ok(json) = serde_json::to_string(&place) {
        if std::fs::write(window_place_file(&st.config_dir), json).is_ok() {
            *saved = place;
        }
    }
}

/// Puts the main window back where it was, if that spot is still on a screen.
fn restore_window_place(app: &AppHandle, win: &tauri::WebviewWindow) {
    let st = app.state::<Arc<App>>();
    let Some(p) = std::fs::read_to_string(window_place_file(&st.config_dir))
        .ok()
        .and_then(|s| serde_json::from_str::<Option<WindowPlace>>(&s).ok())
        .flatten()
    else {
        return;
    };
    *st.window_place.lock().unwrap() = Some(p);
    *st.window_place_saved.lock().unwrap() = Some(p);
    if p.width >= 400 && p.height >= 300 {
        // Enough of the title bar must be on a screen to grab it (a monitor may have gone).
        let (l, r, top) = (p.x as i64, p.x as i64 + p.width as i64, p.y as i64);
        let reachable = win.available_monitors().unwrap_or_default().iter().any(|m| {
            let (ml, mt) = (m.position().x as i64, m.position().y as i64);
            let (mr, mb) = (ml + m.size().width as i64, mt + m.size().height as i64);
            r.min(mr) - l.max(ml) >= 160 && top >= mt - 8 && top + 60 <= mb
        });
        if reachable {
            let _ = win.set_size(tauri::PhysicalSize::new(p.width, p.height));
            let _ = win.set_position(tauri::PhysicalPosition::new(p.x, p.y));
        }
    }
    st.maximize_on_show.store(p.maximized, Ordering::SeqCst);
}

/// Menus treat "&" as "underline the next letter"; show it as itself.
fn menu_text(s: &str, max: usize) -> String {
    let mut t: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        t = format!("{}…", t.trim_end());
    }
    t.replace('&', "&&")
}

/// Keeps the tray's tooltip and menu in step with the player.
fn update_tray(app: &AppHandle, state: &PlayerState) {
    let loaded = state.episode_id.or(state.book_id);
    if let Some(tray) = app.tray_by_id("main") {
        let tip = match loaded {
            Some(_) => {
                let head = format!("{}{}", if state.playing { "" } else { "Paused: " }, state.title);
                let head: String = head.chars().take(84).collect();
                let pod: String = state.podcast_title.chars().take(36).collect();
                if pod.is_empty() {
                    head
                } else {
                    format!("{head}\n{pod}")
                }
            }
            None => "Undertone".into(),
        };
        let _ = tray.set_tooltip(Some(tip));
    }
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let now = match loaded {
            Some(_) => menu_text(&state.title, 56),
            None => "Nothing playing".into(),
        };
        let _ = menu.now.set_text(now);
        let _ = menu.play.set_text(if state.playing {
            "Pause"
        } else if loaded.is_some() {
            "Play"
        } else {
            "Play Up next"
        });
        let _ = menu.play.set_enabled(loaded.is_some() || state.next_title.is_some());
        let _ = menu.swap.set_text(match (state.swap_kind.as_deref(), &state.swap_title) {
            (Some("book"), Some(t)) => format!("Switch to your book: {}", menu_text(t, 40)),
            (Some(_), Some(t)) => format!("Switch to your podcast: {}", menu_text(t, 40)),
            _ => "Switch between podcast and book".into(),
        });
        let _ = menu.swap.set_enabled(state.swap_title.is_some());
        let _ = menu.next.set_text(match &state.next_title {
            Some(t) => format!("Next: {}", menu_text(t, 44)),
            None => "Next (Up next is empty)".into(),
        });
        let _ = menu.next.set_enabled(state.next_title.is_some());
    }
}

/// Writes down where the player is, from what it last reported (at most a second
/// ago), and makes sure it is on the disk. Called when quitting and when Windows is
/// shutting down or signing out: the player's own page may already be gone by then.
///
/// Only while playing: a paused player saved its place when it paused, and the same
/// book may have moved on since on another PC sharing the library.
fn save_place(app: &AppHandle) {
    let st = app.state::<Arc<App>>();
    let p = st.player.lock().unwrap().clone();
    let ours = p.library.as_deref().is_none_or(|l| l == st.remote.library_id());
    if p.error.is_none() && p.playing && ours {
        let remote = remote::using_other(app);
        if let Some(id) = p.book_id {
            if p.book_position > 0.0 {
                if remote {
                    let args = json!({"bookId": id, "position": p.book_position, "fileId": p.book_file, "offset": p.book_offset});
                    remote::library_blocking(app, "save_book_progress", args, 2);
                } else {
                    let _ = st.db.save_book_progress(id, p.book_position, p.book_file, p.book_offset);
                }
            }
        } else if let Some(id) = p.episode_id {
            if p.position > 0.0 {
                let duration = (p.duration > 0.0).then_some(p.duration);
                if remote {
                    let args = json!({"episodeId": id, "position": p.position, "duration": duration});
                    remote::library_blocking(app, "save_progress", args, 2);
                } else {
                    let _ = st.db.save_progress(id, p.position, duration);
                }
            }
        }
    }
    st.db.flush();
}

fn quit(app: &AppHandle) {
    save_window_place(app);
    save_place(app);
    app.state::<Arc<App>>().mix.shutdown();
    app.exit(0);
}

/// Windows tells every window when the session is ending (shut down, restart, sign
/// out) and then kills what is left. Undertone lives in the tray and never gets a
/// chance to quit by itself, so this is where the place you were at is saved and the
/// games' volumes are put back.
#[cfg(windows)]
mod session_end {
    use super::*;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{WM_ENDSESSION, WM_QUERYENDSESSION};

    static APP: OnceLock<AppHandle> = OnceLock::new();

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if msg == WM_QUERYENDSESSION || (msg == WM_ENDSESSION && wparam.0 != 0) {
            if let Some(app) = APP.get() {
                // Twice is harmless: once when asked, again when it is certain.
                save_window_place(app);
                save_place(app);
                if msg == WM_ENDSESSION {
                    log::info!("Windows is ending the session: place saved");
                    app.state::<Arc<App>>().mix.shutdown();
                }
            }
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    pub fn watch(app: &AppHandle) {
        let Some(hwnd) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()) else { return };
        if APP.set(app.clone()).is_ok() {
            unsafe {
                let _ = SetWindowSubclass(HWND(hwnd.0), Some(proc), 0x554E_4454, 0);
            }
        }
    }
}

// ---------- hotkeys ----------

fn register_hotkeys(app: &AppHandle) {
    let st = app.state::<Arc<App>>();
    let s = st.settings();
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let mut map = HashMap::new();
    let mut errors = Vec::new();
    for (action, accel) in s.hotkeys.pairs() {
        if accel.trim().is_empty() {
            continue;
        }
        match accel.parse::<Shortcut>() {
            Ok(sc) => match gs.register(sc) {
                Ok(()) => {
                    map.insert(sc.id(), action.to_string());
                }
                Err(e) => errors.push(format!("{accel} is taken by another app ({e})")),
            },
            Err(e) => errors.push(format!("{accel} isn't a valid shortcut ({e})")),
        }
    }
    *st.hotkeys.lock().unwrap() = map;
    *st.hotkey_errors.lock().unwrap() = errors;
}

fn nudge_game(app: &AppHandle, delta: f32) -> Option<String> {
    let st = app.state::<Arc<App>>();
    let game = st.mix.state.lock().unwrap().game.clone()?;
    let next = ((game.mix + delta) * 20.0).round() / 20.0;
    let next = next.clamp(0.0, 1.0);
    st.mix.send(mix::Cmd::SetMix(next));
    st.update_settings(|s| {
        s.game_mix.insert(game.exe.clone(), next as f64);
    });
    // The windows keep their own copy of the settings; tell them it has changed.
    let _ = app.emit("settings-changed", st.settings());
    Some(format!("{}|{}", game.name, (next * 100.0).round()))
}

fn hotkey_action(app: &AppHandle, action: &str) {
    let st = app.state::<Arc<App>>();
    let s = st.settings();
    let corner = s.overlay_corner.clone();
    let mut detail = None;
    match action {
        "overlay" => return overlay::toggle(app, &corner),
        "playPause" => command_main(app, json!({"type": "toggle"})),
        "back" => command_main(app, json!({"type": "skipBack"})),
        "forward" => command_main(app, json!({"type": "skipForward"})),
        "volumeUp" => command_main(app, json!({"type": "volumeBy", "value": 0.05})),
        "volumeDown" => command_main(app, json!({"type": "volumeBy", "value": -0.05})),
        "next" => command_main(app, json!({"type": "next"})),
        "speedUp" => command_main(app, json!({"type": "speedBy", "value": 0.1})),
        "speedDown" => command_main(app, json!({"type": "speedBy", "value": -0.1})),
        "swap" => {
            // The pop-up says where the switch is going (what the player last offered).
            let p = st.player.lock().unwrap();
            detail = Some(match (&p.swap_kind, &p.swap_title) {
                (Some(k), Some(t)) => format!("{k}|{t}"),
                _ => String::new(),
            });
            drop(p);
            command_main(app, json!({"type": "swap"}));
        }
        "gameUp" => detail = Some(nudge_game(app, 0.1).unwrap_or_default()),
        "gameDown" => detail = Some(nudge_game(app, -0.1).unwrap_or_default()),
        _ => return,
    }
    if s.toasts {
        overlay::show_toast(app, &corner, action, detail);
    }
}

// ---------- background work ----------

fn spawn_refresh(app: &AppHandle, only: Option<Vec<i64>>) {
    let st = app.state::<Arc<App>>().inner().clone();
    if st.refreshing.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let targets = match &only {
            Some(ids) => ids.iter().filter_map(|id| st.db.feed_target(*id).ok().flatten()).collect(),
            None => st.db.feed_targets().unwrap_or_default(),
        };
        let a = app.clone();
        let done = feeds::refresh_many(st.http.clone(), st.db.clone(), targets, move |p| {
            let _ = a.emit("refresh-progress", p);
        })
        .await;
        st.refreshing.store(false, Ordering::SeqCst);
        let _ = app.emit("library-changed", ());
        if done.new_episodes > 0 {
            // Some podcasts put their new episodes straight into Up next.
            queue_changed(&app);
        }
    });
}

/// Checks the feeds, of whichever library is in use (the tray's "Check for new episodes").
fn refresh_library(app: &AppHandle) {
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = remote::library(&a, "refresh", json!({ "podcastId": null })).await;
    });
}

fn prefetch(app: &AppHandle) {
    if remote::using_other(app) {
        // The PC whose library this is keeps its own downloads.
        return;
    }
    let st = app.state::<Arc<App>>();
    let s = st.settings();
    let current = st.player.lock().unwrap().episode_id;
    let queue = st.db.queue_ids().unwrap_or_default();
    let mut protect: Vec<i64> = current.into_iter().collect();
    // What the PCs using this library are playing stays too.
    protect.extend(st.host.playing_elsewhere());
    protect.extend(queue.iter().take(5));
    *st.media.protect.lock().unwrap() = protect;
    if s.auto_download_queue {
        for id in queue.iter().filter(|id| Some(**id) != current).take(2) {
            st.media.ensure_download(*id);
        }
    }
}

/// Reads an OPML file on this PC and adds its podcasts to the library in use.
async fn import_file(app: &AppHandle, path: &str) -> R<usize> {
    let xml = tokio::fs::read(path).await.map_err(|e| format!("couldn't read {path}: {e}"))?;
    if xml.len() > 20_000_000 {
        return Err("That file is too big to be a list of podcasts.".into());
    }
    let xml = String::from_utf8_lossy(&xml).to_string();
    let n = remote::library(app, "import_opml_text", json!({ "xml": xml })).await?;
    serde_json::from_value(n).map_err(err)
}

async fn import_xml(app: &AppHandle, xml: &str) -> R<usize> {
    let st = app.state::<Arc<App>>().inner().clone();
    let feeds = feeds::parse_opml(xml).map_err(err)?;
    let mut added = Vec::new();
    for (title, url) in feeds {
        if let Ok((id, true)) = st.db.add_podcast(&url, &title) {
            added.push(id);
        }
    }
    let n = added.len();
    let _ = app.emit("library-changed", ());
    if n > 0 {
        // A big import can't wait for an in-flight refresh; queue it right after.
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move {
            while app2.state::<Arc<App>>().refreshing.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            spawn_refresh(&app2, Some(added));
        });
    }
    Ok(n)
}

// ---------- commands ----------

#[tauri::command]
async fn list_podcasts(s: State<'_, Arc<App>>) -> R<Vec<Podcast>> {
    s.db.podcasts().map_err(err)
}

#[tauri::command]
async fn get_podcast(s: State<'_, Arc<App>>, id: i64) -> R<Option<Podcast>> {
    s.db.podcast(id).map_err(err)
}

#[tauri::command]
async fn podcast_episodes(
    s: State<'_, Arc<App>>,
    podcast_id: i64,
    unplayed_only: bool,
    oldest_first: bool,
    offset: i64,
    limit: i64,
) -> R<Vec<Episode>> {
    s.db.podcast_episodes(podcast_id, unplayed_only, oldest_first, offset, limit).map_err(err)
}

#[tauri::command]
async fn latest_episodes(s: State<'_, Arc<App>>, offset: i64, limit: i64) -> R<Vec<Episode>> {
    s.db.latest(offset, limit).map_err(err)
}

/// The Inbox (or, with `dismissed`, what has been dismissed from it), a page at a time.
#[tauri::command]
/// `days` is how far back the window asking is set to reach (another PC's may differ).
async fn inbox(s: State<'_, Arc<App>>, dismissed: bool, before: Option<(i64, i64)>, limit: i64, days: Option<i64>) -> R<Vec<Episode>> {
    s.db.inbox(days.unwrap_or(s.settings().inbox_days), dismissed, before, limit).map_err(err)
}

#[tauri::command]
async fn inbox_count(s: State<'_, Arc<App>>, days: Option<i64>) -> R<i64> {
    s.db.inbox_count(days.unwrap_or(s.settings().inbox_days)).map_err(err)
}

/// Dismisses episodes from the Inbox, or puts them back.
#[tauri::command]
async fn set_dismissed(s: State<'_, Arc<App>>, ids: Vec<i64>, dismissed: bool) -> R<()> {
    s.db.set_dismissed(&ids, dismissed).map_err(err)
}

/// Dismisses everything in the Inbox published in [from, to), optionally from one
/// podcast only. Returns the episodes it dismissed, so that can be undone.
#[tauri::command]
async fn dismiss_inbox(s: State<'_, Arc<App>>, from: i64, to: i64, podcast_id: Option<i64>, days: Option<i64>) -> R<Vec<i64>> {
    s.db.dismiss_inbox(days.unwrap_or(s.settings().inbox_days), from, to, podcast_id).map_err(err)
}

#[tauri::command]
async fn in_progress(s: State<'_, Arc<App>>) -> R<Vec<Episode>> {
    s.db.in_progress(30).map_err(err)
}

#[tauri::command]
async fn history(s: State<'_, Arc<App>>) -> R<Vec<Episode>> {
    s.db.history(80).map_err(err)
}

#[tauri::command]
async fn get_episode(s: State<'_, Arc<App>>, id: i64) -> R<Option<Episode>> {
    s.db.episode(id).map_err(err)
}

#[derive(Serialize)]
struct SearchResult {
    podcasts: Vec<Podcast>,
    episodes: Vec<Episode>,
    books: Vec<bookdb::Book>,
}

#[tauri::command]
async fn search(s: State<'_, Arc<App>>, q: String) -> R<SearchResult> {
    let (podcasts, episodes) = s.db.search(q.trim(), 60).map_err(err)?;
    let books = s.db.search_books(q.trim(), 40).map_err(err)?;
    Ok(SearchResult { podcasts, episodes, books })
}

// ---------- audiobooks ----------

/// The usual places audiobooks are kept, for the first run. Only folders that exist.
fn usual_book_folders(app: &AppHandle) -> Vec<String> {
    let p = app.path();
    let mut found: Vec<PathBuf> = Vec::new();
    for (base, rest) in [
        (p.document_dir().ok(), "Audiobooks"),
        (p.audio_dir().ok(), "Audiobooks"),
        (p.home_dir().ok(), "Audiobooks"),
        (p.home_dir().ok(), "Libation/Books"),
    ] {
        let Some(dir) = base.map(|b| rest.split('/').fold(b, |d, part| d.join(part))) else { continue };
        if dir.is_dir() && !found.contains(&dir) {
            found.push(dir);
        }
    }
    found.into_iter().map(|d| d.to_string_lossy().to_string()).collect()
}

/// Reads the audiobook folders (in the background) and brings the shelf up to date.
/// Unchanged files aren't opened again, so a rescan of a big library takes moments.
fn spawn_book_scan(app: &AppHandle) {
    let st = app.state::<Arc<App>>().inner().clone();
    if st.scanning.swap(true, Ordering::SeqCst) {
        st.scan_again.store(true, Ordering::SeqCst);
        return;
    }
    let app = app.clone();
    let flag = st.clone();
    let spawned = std::thread::Builder::new().name("book-scan".into()).spawn(move || {
        loop {
            let started = std::time::Instant::now();
            let folders: Vec<PathBuf> = st.settings().book_folders.unwrap_or_default().iter().map(PathBuf::from).collect();
            let _ = app.emit("books-scan", json!({"running": true, "done": 0, "total": 0}));
            let cache = st.db.scan_cache();
            let last = Mutex::new(std::time::Instant::now());
            let a = app.clone();
            // What is known about series, with the user's own additions laid over it.
            let (catalog, catalog_error) = catalog::Catalog::load(&st.config_dir.join("catalog.json"));
            if let Some(e) = catalog_error {
                log::warn!("{e}");
            }
            let scan = books::scan(&folders, &cache, &catalog, &|done, total| {
                let mut l = last.lock().unwrap();
                if l.elapsed() >= std::time::Duration::from_millis(150) || done == total {
                    *l = std::time::Instant::now();
                    let _ = a.emit("books-scan", json!({"running": true, "done": done, "total": total}));
                }
            });
            let entries: Vec<(String, u64, i64, &books::Probe)> = scan.seen.iter().map(|(p, s, m, pr)| (p.clone(), *s, *m, pr)).collect();
            if let Err(e) = st.db.set_scan_cache(&entries) {
                log::warn!("couldn't remember the scan: {e:#}");
            }
            match st.db.sync_books(&scan.books) {
                Ok(r) => {
                    let shown = scan.books.iter().filter(|b| b.hidden_reason.is_none()).count();
                    log::info!(
                        "audiobooks: {} files in {} folders read in {:.1} s; {} books ({} on the shelf), {} new, {} gone, {} unreadable",
                        scan.seen.len(),
                        folders.len(),
                        started.elapsed().as_secs_f64(),
                        r.total,
                        shown,
                        r.added,
                        r.removed,
                        scan.unreadable
                    );
                    let _ = app.emit("books-scan", json!({"running": false, "done": scan.seen.len(), "total": scan.seen.len(), "added": r.added}));
                }
                Err(e) => {
                    log::error!("couldn't update the audiobook shelf: {e:#}");
                    let _ = app.emit("books-scan", json!({"running": false, "done": 0, "total": 0, "error": format!("{e:#}")}));
                }
            }
            let _ = app.emit("books-changed", ());
            if !st.scan_again.swap(false, Ordering::SeqCst) {
                break;
            }
        }
        st.scanning.store(false, Ordering::SeqCst);
    });
    if spawned.is_err() {
        flag.scanning.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
async fn list_books(s: State<'_, Arc<App>>) -> R<Vec<bookdb::Book>> {
    s.db.books().map_err(err)
}

#[tauri::command]
async fn get_book(s: State<'_, Arc<App>>, id: i64) -> R<Option<bookdb::BookDetail>> {
    s.db.book_detail(id).map_err(err)
}

#[tauri::command]
async fn scan_books(app: AppHandle) -> R<()> {
    spawn_book_scan(&app);
    Ok(())
}

#[tauri::command]
async fn save_book_progress(s: State<'_, Arc<App>>, book_id: i64, position: f64, file_id: Option<i64>, offset: f64) -> R<()> {
    s.db.save_book_progress(book_id, position, file_id, offset).map_err(err)
}

#[tauri::command]
async fn set_book_finished(app: AppHandle, s: State<'_, Arc<App>>, book_id: i64, finished: bool) -> R<()> {
    s.db.set_book_finished(book_id, finished).map_err(err)?;
    let _ = app.emit("books-changed", ());
    Ok(())
}

#[tauri::command]
async fn set_book_options(s: State<'_, Arc<App>>, book_id: i64, speed: Option<f64>, trim: Option<String>) -> R<()> {
    let trim = trim.filter(|t| matches!(t.as_str(), "off" | "mild" | "medium" | "max"));
    s.db.set_book_options(book_id, speed, trim.as_deref()).map_err(err)
}

/// Takes a book off the shelf, or puts it back (including one the scanner hid).
#[tauri::command]
async fn set_book_hidden(app: AppHandle, s: State<'_, Arc<App>>, book_id: i64, hidden: bool) -> R<()> {
    s.db.set_book_hidden(book_id, hidden).map_err(err)?;
    let _ = app.emit("books-changed", ());
    Ok(())
}

#[tauri::command]
async fn add_bookmark(s: State<'_, Arc<App>>, book_id: i64, position: f64, note: String) -> R<bookdb::Bookmark> {
    s.db.add_bookmark(book_id, position, note.trim()).map_err(err)
}

#[tauri::command]
async fn delete_bookmark(s: State<'_, Arc<App>>, id: i64) -> R<()> {
    s.db.delete_bookmark(id).map_err(err)
}

/// The book after this one in its series, if the series has an order.
#[tauri::command]
async fn next_in_series(s: State<'_, Arc<App>>, book_id: i64) -> R<Option<bookdb::Book>> {
    match s.db.next_in_series(book_id).map_err(err)? {
        Some(id) => s.db.book(id).map_err(err),
        None => Ok(None),
    }
}

/// Shows a book's first file in Explorer.
#[tauri::command]
async fn reveal_book(s: State<'_, Arc<App>>, book_id: i64) -> R<()> {
    let detail = s.db.book_detail(book_id).map_err(err)?.ok_or("no such book")?;
    let first = detail.files.first().and_then(|f| s.db.book_file_path(f.id));
    let target = first.filter(|p| std::path::Path::new(p).exists()).unwrap_or(detail.book.folder);
    tauri_plugin_opener::reveal_item_in_dir(target).map_err(err)
}

/// What was in the player when Undertone last ran, and what the other deck holds.
#[tauri::command]
async fn resume_state(s: State<'_, Arc<App>>) -> R<ResumeState> {
    let number = |k: &str| s.db.state(k).and_then(|v| v.parse::<i64>().ok());
    let episode_id = number("deck.episode").filter(|id| s.db.episode(*id).ok().flatten().is_some_and(|e| !e.played));
    // The book you were in, else the one listened to most recently.
    let book_id = number("deck.book")
        .filter(|id| s.db.book(*id).ok().flatten().is_some_and(|b| !b.finished && !b.missing))
        .or_else(|| s.db.current_book().ok().flatten());
    let active = match s.db.state("deck.active").as_deref() {
        Some("book") if book_id.is_some() => Some("book"),
        _ if episode_id.is_some() => Some("podcast"),
        _ if book_id.is_some() => Some("book"),
        _ => None,
    };
    Ok(ResumeState { active: active.map(String::from), episode_id, book_id })
}

#[tauri::command]
async fn get_queue(s: State<'_, Arc<App>>) -> R<Vec<Episode>> {
    s.db.queue().map_err(err)
}

fn queue_changed(app: &AppHandle) {
    let _ = app.emit("queue-changed", ());
    prefetch(app);
}

#[tauri::command]
async fn queue_add(app: AppHandle, s: State<'_, Arc<App>>, episode_id: i64, next: bool) -> R<Vec<Episode>> {
    let mut ids = s.db.queue_ids().map_err(err)?;
    ids.retain(|i| *i != episode_id);
    if next {
        ids.insert(0, episode_id);
    } else {
        ids.push(episode_id);
    }
    s.db.set_queue(&ids).map_err(err)?;
    queue_changed(&app);
    s.db.queue().map_err(err)
}

#[tauri::command]
async fn queue_remove(app: AppHandle, s: State<'_, Arc<App>>, episode_id: i64) -> R<Vec<Episode>> {
    let mut ids = s.db.queue_ids().map_err(err)?;
    ids.retain(|i| *i != episode_id);
    s.db.set_queue(&ids).map_err(err)?;
    queue_changed(&app);
    s.db.queue().map_err(err)
}

#[tauri::command]
async fn queue_set(app: AppHandle, s: State<'_, Arc<App>>, ids: Vec<i64>) -> R<Vec<Episode>> {
    s.db.set_queue(&ids).map_err(err)?;
    queue_changed(&app);
    s.db.queue().map_err(err)
}

#[tauri::command]
async fn save_progress(s: State<'_, Arc<App>>, episode_id: i64, position: f64, duration: Option<f64>) -> R<()> {
    s.db.save_progress(episode_id, position, duration).map_err(err)
}

#[tauri::command]
async fn set_played(app: AppHandle, s: State<'_, Arc<App>>, episode_id: i64, played: bool) -> R<()> {
    s.db.set_played(episode_id, played).map_err(err)?;
    let _ = app.emit("episode-changed", episode_id);
    if played {
        queue_changed(&app);
    }
    Ok(())
}

/// Marks a whole podcast as played, and returns what that changed so it can be undone.
#[tauri::command]
async fn mark_all_played(app: AppHandle, s: State<'_, Arc<App>>, podcast_id: i64) -> R<Vec<db::Unplayed>> {
    let before = s.db.mark_all_played(podcast_id).map_err(err)?;
    let _ = app.emit("library-changed", ());
    queue_changed(&app);
    Ok(before)
}

/// Undoes marking episodes as played: they are unplayed again, where they were left.
#[tauri::command]
async fn restore_unplayed(app: AppHandle, s: State<'_, Arc<App>>, items: Vec<db::Unplayed>) -> R<()> {
    s.db.restore_unplayed(&items).map_err(err)?;
    let _ = app.emit("library-changed", ());
    Ok(())
}

#[tauri::command]
async fn subscribe(app: AppHandle, s: State<'_, Arc<App>>, feed_url: String) -> R<Podcast> {
    let url = feed_url.trim().to_string();
    if !url.starts_with("http") {
        return Err("Enter a feed address starting with http:// or https://".into());
    }
    let (id, new) = s.db.add_podcast(&url, "").map_err(err)?;
    if !new {
        // Already subscribed: never undo that, whatever the feed does now.
        return s.db.podcast(id).map_err(err)?.ok_or_else(|| "subscription vanished".into());
    }
    if let Err(e) = feeds::refresh_one(&s.http, &s.db, id, &url, None, None).await {
        let _ = s.db.remove_podcast(id);
        return Err(format!("Couldn't subscribe: {e:#}"));
    }
    let _ = app.emit("library-changed", ());
    s.db.podcast(id).map_err(err)?.ok_or_else(|| "subscription vanished".into())
}

#[tauri::command]
async fn unsubscribe(app: AppHandle, s: State<'_, Arc<App>>, podcast_id: i64) -> R<()> {
    let files = s.db.remove_podcast(podcast_id).map_err(err)?;
    s.media.remove_files(&files);
    let _ = app.emit("library-changed", ());
    queue_changed(&app);
    Ok(())
}

#[tauri::command]
async fn refresh(app: AppHandle, podcast_id: Option<i64>) -> R<()> {
    spawn_refresh(&app, podcast_id.map(|id| vec![id]));
    Ok(())
}

#[tauri::command]
async fn import_opml(app: AppHandle, path: String) -> R<usize> {
    import_file(&app, &path).await
}

/// Writes the library's subscriptions to a file on this PC.
#[tauri::command]
async fn export_opml(app: AppHandle, path: String) -> R<()> {
    let xml = remote::library(&app, "export_opml_text", serde_json::Value::Null).await?;
    let xml: String = serde_json::from_value(xml).map_err(err)?;
    std::fs::write(&path, xml).map_err(err)
}

#[tauri::command]
async fn search_directory(s: State<'_, Arc<App>>, term: String) -> R<Vec<feeds::DirectoryResult>> {
    let subscribed: std::collections::HashSet<String> =
        s.db.all_feeds().map_err(err)?.into_iter().map(|(_, u)| u).collect();
    let found = feeds::search_directory(&s.http, &term)
        .await
        .map_err(|e| format!("The podcast directory didn't answer ({e})"))?;
    Ok(found
        .into_iter()
        .map(|(title, author, feed_url, artwork)| feeds::DirectoryResult {
            subscribed: subscribed.contains(&feed_url),
            title,
            author,
            feed_url,
            artwork,
        })
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    settings: Settings,
    hotkey_errors: Vec<String>,
}

#[tauri::command]
async fn get_settings(s: State<'_, Arc<App>>) -> R<SettingsView> {
    Ok(SettingsView { settings: s.settings(), hotkey_errors: s.hotkey_errors.lock().unwrap().clone() })
}

#[tauri::command]
async fn set_settings(app: AppHandle, s: State<'_, Arc<App>>, settings: Settings) -> R<SettingsView> {
    apply_settings(&app, settings).await;
    Ok(SettingsView { settings: s.settings(), hotkey_errors: s.hotkey_errors.lock().unwrap().clone() })
}

/// Saves new settings and puts them into effect.
async fn apply_settings(app: &AppHandle, settings: Settings) {
    let s = app.state::<Arc<App>>();
    let old = s.settings();
    s.update_settings(|cur| *cur = settings.clone());
    if old.book_folders != settings.book_folders && !remote::using_other(app) {
        spawn_book_scan(app);
    }
    if old.share_library != settings.share_library {
        remote::apply_sharing(app);
    }
    s.mix.send(mix::Cmd::Config(mix_config(&settings)));
    *s.media.cache_limit.lock().unwrap() = (settings.cache_limit_gb.max(0.25) * 1_073_741_824.0) as u64;
    if old.cache_limit_gb > settings.cache_limit_gb {
        s.media.evict();
    }
    let hotkeys_changed = serde_json::to_string(&old.hotkeys).ok() != serde_json::to_string(&settings.hotkeys).ok();
    if hotkeys_changed {
        let a = app.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = app.run_on_main_thread(move || {
            register_hotkeys(&a);
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
    }
    let _ = app.emit("settings-changed", s.settings());
}

#[tauri::command]
async fn suspend_hotkeys(app: AppHandle, suspend: bool) -> R<()> {
    // While recording a new shortcut, the old ones must not fire.
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        if suspend {
            let _ = a.global_shortcut().unregister_all();
        } else {
            register_hotkeys(&a);
        }
    });
    Ok(())
}

#[tauri::command]
async fn set_podcast_speed(s: State<'_, Arc<App>>, podcast_id: i64, speed: Option<f64>) -> R<()> {
    s.db.set_podcast_speed(podcast_id, speed).map_err(err)
}

#[tauri::command]
async fn set_podcast_options(
    s: State<'_, Arc<App>>,
    podcast_id: i64,
    trim: Option<String>,
    skip_intro: f64,
    skip_outro: f64,
    auto_queue: i64,
    skip_inbox: bool,
) -> R<()> {
    let trim = trim.filter(|t| matches!(t.as_str(), "off" | "mild" | "medium" | "max"));
    s.db.set_podcast_options(podcast_id, trim.as_deref(), skip_intro, skip_outro, auto_queue, skip_inbox).map_err(err)
}

/// What the analyser knows about an episode (pauses from index `from` on). Starts
/// analysing a finished download that hasn't been listened to yet.
#[tauri::command]
async fn get_analysis(s: State<'_, Arc<App>>, episode_id: i64, from: usize) -> R<analysis::Snapshot> {
    let snap = s.analyzer.get(episode_id, from);
    let file = s.media.local_file(episode_id);
    Ok(match (snap.state, file) {
        ("none", Some(path)) => {
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            s.analyzer.start(episode_id, analysis::Source::File(path), &ext);
            s.analyzer.get(episode_id, from)
        }
        ("done" | "failed", None) if !s.media.is_active(episode_id) => {
            // The download this described has gone; a new one may differ (ads change).
            s.analyzer.forget(episode_id);
            s.analyzer.get(episode_id, from)
        }
        _ => snap,
    })
}

/// Chapters from the file itself, or else from the feed's chapters file.
#[tauri::command]
async fn episode_chapters(s: State<'_, Arc<App>>, episode_id: i64) -> R<Vec<analysis::Chapter>> {
    let own = s.analyzer.get(episode_id, usize::MAX).chapters;
    if !own.is_empty() {
        return Ok(own);
    }
    if let Some(c) = s.chapter_cache.lock().unwrap().get(&episode_id) {
        return Ok(c.clone());
    }
    let Some(url) = s.db.chapters_url(episode_id).map_err(err)? else { return Ok(Vec::new()) };
    let fetched = async {
        let resp = s.http.get(&url).timeout(std::time::Duration::from_secs(12)).send().await.ok()?;
        resp.error_for_status().ok()?.text().await.ok()
    }
    .await;
    // A failed fetch isn't remembered, so the next play tries again.
    let Some(text) = fetched else { return Ok(Vec::new()) };
    let chapters = analysis::json_chapters(&text);
    let mut cache = s.chapter_cache.lock().unwrap();
    if cache.len() > 200 {
        cache.clear();
    }
    cache.insert(episode_id, chapters.clone());
    Ok(chapters)
}

#[tauri::command]
async fn next_auto(s: State<'_, Arc<App>>, after: i64) -> R<Option<Episode>> {
    match s.db.next_auto(after).map_err(err)? {
        Some(id) => s.db.episode(id).map_err(err),
        None => Ok(None),
    }
}

#[tauri::command]
async fn add_stats(s: State<'_, Arc<App>>, deltas: HashMap<String, f64>) -> R<()> {
    let v: Vec<(String, f64)> = deltas.into_iter().collect();
    s.db.add_stats(&v).map_err(err)
}

/// True once after the player's page was reloaded while playing: it should carry on.
#[tauri::command]
async fn take_resume(s: State<'_, Arc<App>>) -> R<bool> {
    Ok(s.resume_after_reload.swap(false, Ordering::SeqCst))
}

#[tauri::command]
async fn get_stats(s: State<'_, Arc<App>>) -> R<HashMap<String, f64>> {
    s.db.stats().map_err(err)
}

#[tauri::command]
async fn download_episode(s: State<'_, Arc<App>>, episode_id: i64) -> R<()> {
    s.media.ensure_download(episode_id);
    Ok(())
}

#[tauri::command]
async fn delete_download(s: State<'_, Arc<App>>, episode_id: i64) -> R<()> {
    s.media.delete_download(episode_id);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DlProgress {
    id: i64,
    downloaded: u64,
    total: Option<u64>,
}

/// Every download that is under way, for showing progress.
#[tauri::command]
async fn active_downloads(s: State<'_, Arc<App>>) -> R<Vec<DlProgress>> {
    Ok(s.media
        .active_downloads()
        .into_iter()
        .map(|(id, downloaded, total)| DlProgress { id, downloaded, total })
        .collect())
}

#[tauri::command]
async fn report_state(app: AppHandle, s: State<'_, Arc<App>>, state: PlayerState) -> R<()> {
    // From a window still showing the library that was in use before a switch.
    let library = s.remote.library_id();
    if state.library.as_deref().is_some_and(|l| l != library) {
        return Ok(());
    }
    let prev = {
        let mut p = s.player.lock().unwrap();
        let prev = p.clone();
        *p = state.clone();
        prev
    };
    if prev.playing != state.playing {
        s.mix.send(mix::Cmd::Listening(state.playing));
    }
    // The media controls show one thing at a time: an episode, or a chapter of a book
    // (which gets a number of its own so the title follows the chapters).
    let showing = state.episode_id.or_else(|| {
        state.book_id.map(|b| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (b, &state.title).hash(&mut h);
            -((h.finish() >> 2) as i64) - 1
        })
    });
    s.smtc.update(
        showing,
        &state.title,
        &state.podcast_title,
        state.art_url.as_deref(),
        state.playing,
        state.position,
        state.duration,
    );
    let _ = app.emit_to("overlay", "player-state", &state);
    if prev.episode_id != state.episode_id
        || prev.book_id != state.book_id
        || prev.playing != state.playing
        || prev.title != state.title
        || prev.next_title != state.next_title
        || prev.swap_title != state.swap_title
    {
        update_tray(&app, &state);
    }
    // Remember what is in the player, and what the other deck holds, for next time: in
    // the library, so another PC sharing it picks up what was last played here. Noted
    // again when playing starts, since another PC may have played something else since.
    let switched = prev.episode_id != state.episode_id || prev.book_id != state.book_id;
    let started = state.playing && !prev.playing;
    if switched || started {
        if let Some(id) = state.episode_id {
            remote::set_deck(&app, library, "podcast", id);
        } else if let Some(id) = state.book_id {
            remote::set_deck(&app, library, "book", id);
        }
    }
    if switched {
        prefetch(&app);
    }
    Ok(())
}

#[tauri::command]
async fn get_player_state(s: State<'_, Arc<App>>) -> R<PlayerState> {
    Ok(s.player.lock().unwrap().clone())
}

#[tauri::command]
async fn get_mix_state(s: State<'_, Arc<App>>) -> R<MixState> {
    Ok(s.mix.state.lock().unwrap().clone())
}

#[tauri::command]
async fn set_game_mix(app: AppHandle, s: State<'_, Arc<App>>, mix: f32) -> R<()> {
    let game = s.mix.state.lock().unwrap().game.clone();
    if let Some(g) = game {
        let v = mix.clamp(0.0, 1.0);
        s.mix.send(mix::Cmd::SetMix(v));
        s.update_settings(|st| {
            st.game_mix.insert(g.exe.clone(), v as f64);
        });
        // The main window keeps its own copy of the settings; without this its next
        // save (a volume change is enough) would put the old game levels back.
        let _ = app.emit_to("main", "settings-changed", s.settings());
    }
    Ok(())
}

#[tauri::command]
async fn list_audio_apps(s: State<'_, Arc<App>>) -> R<Vec<mix::AudioApp>> {
    let m = s.mix.clone();
    tokio::task::spawn_blocking(move || m.list_apps()).await.map_err(err)
}

#[tauri::command]
async fn overlay_toggle(app: AppHandle, s: State<'_, Arc<App>>) -> R<()> {
    overlay::toggle(&app, &s.settings().overlay_corner);
    Ok(())
}

#[tauri::command]
async fn overlay_hide(app: AppHandle, restore_focus: bool) -> R<()> {
    overlay::hide(&app, restore_focus);
    Ok(())
}

#[tauri::command]
async fn overlay_toast_done(app: AppHandle, seq: u64) -> R<()> {
    overlay::toast_done(&app, seq);
    Ok(())
}

#[tauri::command]
async fn open_main(app: AppHandle) -> R<()> {
    overlay::hide(&app, false);
    show_main(&app);
    Ok(())
}

#[tauri::command]
async fn quit_app(app: AppHandle) -> R<()> {
    quit(&app);
    Ok(())
}

/// Whether Undertone starts (in the tray) when you sign in to Windows. Kept by Windows
/// itself, in the Run key, not in the settings file.
#[tauri::command]
async fn get_autostart(app: AppHandle) -> R<bool> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(err)
}

#[tauri::command]
async fn set_autostart(app: AppHandle, on: bool) -> R<()> {
    use tauri_plugin_autostart::ManagerExt;
    let al = app.autolaunch();
    if on { al.enable() } else { al.disable() }.map_err(err)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CacheInfo {
    bytes: u64,
    files: usize,
    folder: String,
}

#[tauri::command]
async fn cache_info(app: AppHandle) -> R<CacheInfo> {
    let dir = app.path().app_local_data_dir().map_err(err)?.join("cache").join("episodes");
    let mut bytes = 0;
    let mut files = 0;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                bytes += m.len();
                files += 1;
            }
        }
    }
    Ok(CacheInfo { bytes, files, folder: dir.to_string_lossy().to_string() })
}

// ---------- setup ----------

fn build_windows(app: &AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Undertone")
        .inner_size(1180.0, 760.0)
        .min_inner_size(860.0, 560.0)
        .decorations(false)
        .visible(false)
        .disable_drag_drop_handler()
        .background_color(tauri::window::Color(24, 21, 30, 255))
        .additional_browser_args(BROWSER_ARGS)
        .build()?;
    if let Some(main) = app.get_webview_window("main") {
        restore_window_place(app, &main);
    }

    WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("overlay.html".into()))
        .title("Undertone controls")
        .inner_size(overlay::FULL.0, overlay::FULL.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .additional_browser_args(BROWSER_ARGS)
        .build()?;
    Ok(())
}

/// If a page's process dies (out of memory while a game is hogging it, a graphics
/// driver reset), WebView2 leaves a dead window behind and the podcast stops for
/// good. Reload the page instead; the player then picks the episode back up.
#[cfg(windows)]
fn watch_page_process(app: &AppHandle, label: &'static str) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    };
    use webview2_com::ProcessFailedEventHandler;
    let Some(win) = app.get_webview_window(label) else { return };
    let app = app.clone();
    let _ = win.with_webview(move |wv| unsafe {
        let Ok(core) = wv.controller().CoreWebView2() else { return };
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(a) = &args {
                let _ = a.ProcessFailedKind(&mut kind);
            }
            log::error!("the {label} page's process failed (kind {})", kind.0);
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                if label == "main" {
                    let st = app.state::<Arc<App>>();
                    let was_playing = st.player.lock().unwrap().playing;
                    st.resume_after_reload.store(was_playing, Ordering::SeqCst);
                    // The player went with the page: nothing is playing until it is back.
                    st.mix.send(mix::Cmd::Listening(false));
                }
                if let Some(s) = &sender {
                    let _ = s.Reload();
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        let _ = core.add_ProcessFailed(&handler, &mut token);
    });
}

#[cfg(not(windows))]
fn watch_page_process(_app: &AppHandle, _label: &'static str) {}

/// The pages are an app, not a browser: F5 or Ctrl+R must not reload the player in the
/// middle of an episode, nor Ctrl+P print it. Typing and copy and paste are unaffected.
#[cfg(windows)]
fn quiet_browser_keys(app: &AppHandle, label: &str) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows::core::Interface;
    let Some(win) = app.get_webview_window(label) else { return };
    let _ = win.with_webview(|wv| unsafe {
        let Ok(core) = wv.controller().CoreWebView2() else { return };
        let Ok(settings) = core.Settings() else { return };
        if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
        }
    });
}

#[cfg(not(windows))]
fn quiet_browser_keys(_app: &AppHandle, _label: &str) {}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let now = MenuItem::with_id(app, "now", "Nothing playing", false, None::<&str>)?;
    let play = MenuItem::with_id(app, "play", "Play", true, None::<&str>)?;
    let back = MenuItem::with_id(app, "back", "Skip back", true, None::<&str>)?;
    let forward = MenuItem::with_id(app, "forward", "Skip forward", true, None::<&str>)?;
    let next = MenuItem::with_id(app, "next", "Next (Up next is empty)", false, None::<&str>)?;
    let swap = MenuItem::with_id(app, "swap", "Switch between podcast and book", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open Undertone", true, None::<&str>)?;
    let controls = MenuItem::with_id(app, "controls", "Show the in-game controls", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "Check for new episodes", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "Quit Undertone", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &now,
            &PredefinedMenuItem::separator(app)?,
            &play,
            &back,
            &forward,
            &next,
            &swap,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &controls,
            &refresh,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &quit_i,
        ],
    )?;
    app.manage(TrayMenu { now, play, next, swap });
    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().cloned().expect("icon"))
        .tooltip("Undertone")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "play" => command_main(app, json!({"type": "toggle"})),
            "back" => command_main(app, json!({"type": "skipBack"})),
            "forward" => command_main(app, json!({"type": "skipForward"})),
            "next" => command_main(app, json!({"type": "next"})),
            "swap" => command_main(app, json!({"type": "swap"})),
            "controls" => {
                let corner = app.state::<Arc<App>>().settings().overlay_corner;
                overlay::show_full(app, &corner);
            }
            "open" => show_main(app),
            "settings" => {
                let _ = app.emit_to("main", "navigate", "settings");
                show_main(app);
            }
            "refresh" => refresh_library(app),
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| match ev {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => {
                show_main(tray.app_handle());
            }
            // A middle click is the quickest way to pause from the desktop.
            TrayIconEvent::Click { button: MouseButton::Middle, button_state: MouseButtonState::Up, .. } => {
                command_main(tray.app_handle(), json!({"type": "toggle"}));
            }
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let import_arg = args.iter().position(|a| a == "--import").and_then(|i| args.get(i + 1).cloned());
    let hidden_arg = args.iter().any(|a| a == "--hidden");
    let scan_arg = args.iter().any(|a| a == "--scan-books");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // Remote control from the command line (Stream Deck, macros, scripts):
            //   undertone.exe --toggle | --next | --skip-back | --skip-forward | --overlay | --play-episode <id>
            let flag = |f: &str| argv.iter().any(|a| a == f);
            let mut handled = true;
            if flag("--toggle") {
                command_main(app, json!({"type": "toggle"}));
            } else if flag("--quit") {
                quit(app);
            } else if flag("--play") {
                command_main(app, json!({"type": "play"}));
            } else if flag("--pause") {
                command_main(app, json!({"type": "pause"}));
            } else if flag("--speed-up") {
                command_main(app, json!({"type": "speedBy", "value": 0.1}));
            } else if flag("--speed-down") {
                command_main(app, json!({"type": "speedBy", "value": -0.1}));
            } else if flag("--next") {
                command_main(app, json!({"type": "next"}));
            } else if flag("--skip-back") {
                command_main(app, json!({"type": "skipBack"}));
            } else if flag("--skip-forward") {
                command_main(app, json!({"type": "skipForward"}));
            } else if flag("--swap") {
                command_main(app, json!({"type": "swap"}));
            } else if flag("--scan-books") {
                let a = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = remote::library(&a, "scan_books", serde_json::Value::Null).await;
                });
            } else if let Some(id) = argv
                .iter()
                .position(|a| a == "--play-book")
                .and_then(|i| argv.get(i + 1))
                .and_then(|v| v.parse::<i64>().ok())
            {
                command_main(app, json!({"type": "playBook", "value": id}));
            } else if let Some(v) = argv.iter().position(|a| a == "--view").and_then(|i| argv.get(i + 1)) {
                let _ = app.emit_to("main", "navigate", v.clone());
                show_main(app);
            } else if flag("--overlay") {
                let corner = app.state::<Arc<App>>().settings().overlay_corner;
                overlay::toggle(app, &corner);
            } else if let Some(id) = argv
                .iter()
                .position(|a| a == "--play-episode")
                .and_then(|i| argv.get(i + 1))
                .and_then(|v| v.parse::<i64>().ok())
            {
                command_main(app, json!({"type": "playEpisode", "value": id}));
            } else {
                handled = false;
            }
            if handled {
                return;
            }
            if let Some(i) = argv.iter().position(|a| a == "--import") {
                if let Some(p) = argv.get(i + 1).cloned() {
                    let a = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = import_file(&a, &p).await;
                    });
                }
            }
            show_main(app);
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let action = app.state::<Arc<App>>().hotkeys.lock().unwrap().get(&shortcut.id()).cloned();
                    if let Some(a) = action {
                        hotkey_action(app, &a);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .register_asynchronous_uri_scheme_protocol("media", |ctx, req, responder| {
            let app = ctx.app_handle().clone();
            if req.method() == http::Method::OPTIONS {
                responder.respond(
                    http::Response::builder()
                        .status(204)
                        .header("Access-Control-Allow-Origin", "*")
                        .header("Access-Control-Allow-Headers", "Range")
                        .body(Vec::new())
                        .unwrap(),
                );
                return;
            }
            let path = req.uri().path().trim_start_matches('/').to_string();
            let query = req.uri().query().map(String::from);
            let repackaged = req.uri().query().is_some_and(|q| q.split('&').any(|p| p == "fmt=mp4"));
            let range = req.headers().get("range").and_then(|v| v.to_str().ok()).map(String::from);
            tauri::async_runtime::spawn(async move {
                let st = app.state::<Arc<App>>().inner().clone();
                if !remote::same_library(&st, query.as_deref()) {
                    responder.respond(remote::gone());
                    return;
                }
                if st.remote.link().is_some() {
                    // A copy kept on this PC, else played from the PC whose library this is.
                    if let Some(file) = path.parse::<i64>().ok().and_then(|id| st.kept.media_file(&st, id)) {
                        responder.respond(st.media.serve_path(file, range.as_deref(), repackaged).await);
                        return;
                    }
                    responder.respond(st.remote.fetch("media", &path, query.as_deref(), range.as_deref()).await);
                    return;
                }
                let media = st.media.clone();
                let resp = match path.parse::<i64>() {
                    Ok(id) => media.serve(id, range.as_deref(), repackaged).await,
                    Err(_) => http::Response::builder().status(404).body(Vec::new()).unwrap(),
                };
                responder.respond(resp);
            });
        })
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, req, responder| {
            let app = ctx.app_handle().clone();
            let path = req.uri().path().trim_start_matches('/').to_string();
            let query = req.uri().query().map(String::from);
            let big = req.uri().query().is_some_and(|q| q.split('&').any(|p| p == "big"));
            tauri::async_runtime::spawn(async move {
                let st = app.state::<Arc<App>>().inner().clone();
                if !remote::same_library(&st, query.as_deref()) {
                    responder.respond(remote::gone());
                    return;
                }
                if st.remote.link().is_some() {
                    if let Some(file) = st.kept.picture(&st, &path, big) {
                        if let Some(r) = st.media.serve_image(&file).await {
                            responder.respond(r);
                            return;
                        }
                    }
                    responder.respond(st.remote.fetch("thumb", &path, query.as_deref(), None).await);
                    return;
                }
                let media = st.media.clone();
                // thumb://12 is a podcast's artwork, thumb://b12 a book's cover.
                let resp = match (path.strip_prefix('b').map(str::parse::<i64>), path.parse::<i64>()) {
                    (Some(Ok(id)), _) => media.book_thumb(id, big).await,
                    (_, Ok(id)) => media.thumb(id).await,
                    _ => http::Response::builder().status(404).body(Vec::new()).unwrap(),
                };
                responder.respond(resp);
            });
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let config_dir = app.path().app_data_dir()?;
            let local_dir = app.path().app_local_data_dir()?;
            // Before anything opens them: carry a library over from the folders' old name.
            let identifier = app.config().identifier.clone();
            let mut moved = Vec::new();
            for dir in [&config_dir, &local_dir] {
                match datamove::move_old(dir, &identifier) {
                    datamove::Moved::Nothing => {}
                    datamove::Moved::Moved(old) => moved.push(format!("{} -> {}", old.display(), dir.display())),
                    datamove::Moved::Failed(old, e) => datamove::tell_and_exit(&old, &e),
                }
            }
            std::fs::create_dir_all(&config_dir)?;
            std::fs::create_dir_all(&local_dir)?;
            logger::init(local_dir.clone());
            log::info!("Undertone {} starting", env!("CARGO_PKG_VERSION"));
            for m in moved {
                log::info!("moved data folder: {m}");
            }
            let mut settings = settings::load(&config_dir);
            let db = Arc::new(Db::open(&config_dir.join("library.db")).map_err(|e| e.to_string())?);
            // What was playing used to be kept in the settings file; carry it over once.
            if let Some(id) = settings.last_episode_id.take() {
                if db.state("deck.episode").is_none() {
                    db.set_state("deck.episode", Some(&id.to_string()));
                    db.set_state("deck.active", Some("podcast"));
                }
            }
            // First run with audiobooks: look in the usual places.
            if settings.book_folders.is_none() {
                let found = usual_book_folders(&handle);
                log::info!("audiobook folders found: {found:?}");
                settings.book_folders = Some(found);
                settings::save(&config_dir, &settings);
            }
            let http = feeds::client();
            let media = Media::new(
                db.clone(),
                http.clone(),
                &local_dir.join("cache"),
                (settings.cache_limit_gb.max(0.25) * 1_073_741_824.0) as u64,
            );
            let h = handle.clone();
            media.set_on_change(move |id, downloaded, error| {
                let _ = h.emit("download-changed", json!({"id": id, "downloaded": downloaded, "error": error}));
            });
            let h = handle.clone();
            let analyzer = analysis::Analyzer::new(db.clone(), move |id| {
                let _ = h.emit_to("main", "analysis-changed", id);
            });
            let _ = media.analyzer.set(analyzer.clone());
            let h1 = handle.clone();
            let h2 = handle.clone();
            let mix = mix::start(
                mix_config(&settings),
                config_dir.join("restore-volumes.json"),
                move |st| {
                    let _ = h1.emit("mix-state", st);
                },
                move || {
                    let _ = h2.emit_to("main", "audio-device-changed", ());
                },
            );
            let start_hidden = settings.start_hidden || hidden_arg;
            let remote = remote::Remote::load(&config_dir);
            let host = remote::Host::load(&config_dir);
            if let Some(l) = remote.link() {
                log::info!("using the library on {} ({}:{})", l.name, l.host, l.port);
            }
            app.manage(overlay::Overlay::new());
            app.manage(Arc::new(App {
                db: db.clone(),
                http,
                media: media.clone(),
                mix,
                settings: RwLock::new(settings),
                config_dir,
                player: Mutex::new(PlayerState::default()),
                refreshing: AtomicBool::new(false),
                hotkeys: Mutex::new(HashMap::new()),
                hotkey_errors: Mutex::new(Vec::new()),
                smtc: smtc::Smtc::new(),
                analyzer,
                chapter_cache: Mutex::new(HashMap::new()),
                resume_after_reload: AtomicBool::new(false),
                window_place: Mutex::new(None),
                window_place_saved: Mutex::new(None),
                maximize_on_show: AtomicBool::new(false),
                scanning: AtomicBool::new(false),
                scan_again: AtomicBool::new(false),
                remote,
                host,
                kept: kept::Kept::new(&local_dir),
            }));
            remote::watch_events(&handle);
            remote::apply_sharing(&handle);
            let using_other = remote::using_other(&handle);
            if using_other {
                remote::start_events(&handle);
            }

            build_windows(&handle)?;
            for label in ["main", "overlay"] {
                watch_page_process(&handle, label);
                quiet_browser_keys(&handle, label);
            }
            if !start_hidden {
                show_main(&handle);
            }
            build_tray(&handle)?;
            register_hotkeys(&handle);
            #[cfg(windows)]
            session_end::watch(&handle);
            if !using_other {
                spawn_book_scan(&handle);
            } else if scan_arg {
                let a = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = remote::library(&a, "scan_books", serde_json::Value::Null).await;
                });
            }

            // A test copy running beside the real one must not take the media keys
            // from it: UNDERTONE_NO_MEDIA_KEYS=1 leaves them alone.
            let media_keys = std::env::var_os("UNDERTONE_NO_MEDIA_KEYS").is_none();
            if let Some(w) = handle.get_webview_window("main").filter(|_| media_keys) {
                if let Ok(hwnd) = w.hwnd() {
                    let st = handle.state::<Arc<App>>();
                    if let Err(e) = st.smtc.init(handle.clone(), hwnd.0 as isize) {
                        log::warn!("media controls unavailable: {e:?}");
                    }
                }
            }

            media.evict();

            if let Some(p) = import_arg.clone() {
                let a = handle.clone();
                tauri::async_runtime::spawn(async move {
                    match import_file(&a, &p).await {
                        Ok(n) => log::info!("imported {n} podcasts from {p}"),
                        Err(e) => log::error!("import failed: {e}"),
                    }
                });
            }

            // Check feeds shortly after launch, then on the configured interval.
            let a = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                let mut first = true;
                loop {
                    let st = a.state::<Arc<App>>().inner().clone();
                    // Another PC's library is kept up to date by that PC.
                    if remote::using_other(&a) {
                        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
                        continue;
                    }
                    if st.db.podcast_count().unwrap_or(0) > 0 {
                        spawn_refresh(&a, None);
                    }
                    // New chapters of a book still being made turn up on the same round.
                    if !std::mem::take(&mut first) {
                        spawn_book_scan(&a);
                    }
                    let hours = st.settings().refresh_hours.max(0.25);
                    tokio::time::sleep(std::time::Duration::from_secs_f64(hours * 3600.0)).await;
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.label() == "main" {
                    save_window_place(window.app_handle());
                }
                let _ = window.hide();
            }
            WindowEvent::Moved(_) | WindowEvent::Resized(_) if window.label() == "main" => note_window_place(window),
            WindowEvent::Focused(false) if window.label() == "main" => save_window_place(window.app_handle()),
            WindowEvent::Focused(false) if window.label() == "overlay" => {
                let app = window.app_handle();
                if app.state::<overlay::Overlay>().mode() == overlay::Mode::Full {
                    overlay::hide(app, false);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            list_podcasts,
            get_podcast,
            podcast_episodes,
            latest_episodes,
            inbox,
            inbox_count,
            set_dismissed,
            dismiss_inbox,
            in_progress,
            history,
            get_episode,
            search,
            get_queue,
            queue_add,
            queue_remove,
            queue_set,
            save_progress,
            set_played,
            mark_all_played,
            subscribe,
            unsubscribe,
            refresh,
            import_opml,
            export_opml,
            search_directory,
            get_settings,
            set_settings,
            suspend_hotkeys,
            set_podcast_speed,
            set_podcast_options,
            get_analysis,
            episode_chapters,
            next_auto,
            add_stats,
            get_stats,
            take_resume,
            download_episode,
            delete_download,
            active_downloads,
            restore_unplayed,
            report_state,
            get_player_state,
            get_mix_state,
            set_game_mix,
            list_audio_apps,
            overlay_toggle,
            overlay_hide,
            overlay_toast_done,
            open_main,
            quit_app,
            get_autostart,
            set_autostart,
            update::check_update,
            update::install_update,
            cache_info,
            list_books,
            get_book,
            scan_books,
            save_book_progress,
            set_book_finished,
            set_book_options,
            set_book_hidden,
            add_bookmark,
            delete_bookmark,
            next_in_series,
            reveal_book,
            resume_state,
            remote::lib_call,
            remote::remote_status,
            remote::remote_find,
            remote::remote_pair,
            remote::remote_disconnect,
            remote::sharing_info,
            remote::sharing_code,
            remote::sharing_forget,
            kept::kept_list,
            kept::keep,
            kept::unkeep,
            kept::unkeep_all,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Undertone")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = &event {
                // Closing windows never quits; only the tray's Quit (code Some) does.
                if code.is_none() {
                    api.prevent_exit();
                }
            }
            if let tauri::RunEvent::Exit = event {
                app.state::<Arc<App>>().mix.shutdown();
            }
        });
}
