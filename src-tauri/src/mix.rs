//! Watches the Windows audio mixer.
//!
//! - Works out which app you're in (the "game"): the focused window's process, if it
//!   has an audio session; it stays followed while you alt-tab away.
//! - Meters the game's loudness so the player can lift the podcast over loud moments.
//! - Meters voice-chat apps so the player can duck under people talking.
//! - Turns the game's own session down while the podcast plays and back up when it
//!   pauses, ramping smoothly, restoring on exit (and after a crash, via a small
//!   restore file).

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GameInfo {
    pub exe: String,
    pub name: String,
    pub level_db: f32,
    pub volume: f32,
    pub mix: f32,
    pub fullscreen: bool,
    pub pinned: bool,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MixState {
    pub game: Option<GameInfo>,
    pub voice_active: bool,
    pub voice_app: Option<String>,
    pub listening: bool,
    pub managing: bool,
    pub ducked: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AudioApp {
    pub exe: String,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MixConfig {
    pub manage: bool,
    pub default_mix: f32,
    pub game_mix: HashMap<String, f32>,
    pub voice_apps: Vec<String>,
    pub pinned: Option<String>,
}

pub enum Cmd {
    Listening(bool),
    SetMix(f32),
    Config(MixConfig),
    ListApps(Sender<Vec<AudioApp>>),
    Shutdown(Sender<()>),
}

#[derive(Clone)]
pub struct MixHandle {
    tx: Sender<Cmd>,
    pub state: Arc<Mutex<MixState>>,
}

impl MixHandle {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
    pub fn list_apps(&self) -> Vec<AudioApp> {
        let (tx, rx) = channel();
        self.send(Cmd::ListApps(tx));
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    }
    pub fn shutdown(&self) {
        let (tx, rx) = channel();
        self.send(Cmd::Shutdown(tx));
        let _ = rx.recv_timeout(Duration::from_millis(1500));
    }
}

pub fn pretty_exe(exe: &str) -> String {
    let stem = exe.rsplit_once('.').map(|(s, _)| s).unwrap_or(exe);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => exe.to_string(),
    }
}

/// Windows' own shell processes: never "the game", whatever they have focused.
pub fn is_shell(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "explorer.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "startmenuexperiencehost.exe"
            | "shellexperiencehost.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
            | "taskmgr.exe"
    )
}

pub fn start(
    config: MixConfig,
    restore_file: PathBuf,
    emit: impl Fn(&MixState) + Send + 'static,
    on_device_change: impl Fn() + Send + 'static,
) -> MixHandle {
    let (tx, rx) = channel();
    let state = Arc::new(Mutex::new(MixState::default()));
    let st = state.clone();
    std::thread::Builder::new()
        .name("mixer".into())
        .spawn(move || {
            #[cfg(windows)]
            if let Err(e) = win::run(rx, config, restore_file, st, emit, on_device_change) {
                log::error!("mixer thread stopped: {e:?}");
            }
            #[cfg(not(windows))]
            {
                let _ = (rx, config, restore_file, st, emit, on_device_change);
            }
        })
        .expect("mixer thread");
    MixHandle { tx, state }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::{Interface, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    struct Sess {
        key: String,
        pid: u32,
        exe: String,
        active: bool,
        meter: IAudioMeterInformation,
        vol: ISimpleAudioVolume,
    }

    struct Managed {
        exe: String,
        original: f32,
        last_set: f32,
    }

    #[derive(Clone)]
    struct Game {
        pid: u32,
        exe: String,
        name: String,
        fullscreen: bool,
        pinned: bool,
    }

    fn pwstr_take(p: PWSTR) -> String {
        if p.is_null() {
            return String::new();
        }
        let s = unsafe { p.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(p.0 as _)) };
        s
    }

    fn processes() -> HashMap<u32, (u32, String)> {
        let mut map = HashMap::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return map };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
                    map.insert(e.th32ProcessID, (e.th32ParentProcessID, name));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        map
    }


    /// True if `pid` is `root` or descends from it.
    fn descends(pid: u32, root: u32, procs: &HashMap<u32, (u32, String)>) -> bool {
        let mut cur = pid;
        for _ in 0..8 {
            if cur == root {
                return true;
            }
            match procs.get(&cur) {
                Some((ppid, _)) if *ppid != 0 && *ppid != cur => cur = *ppid,
                _ => return false,
            }
        }
        false
    }

    fn foreground() -> Option<(u32, String, bool)> {
        unsafe {
            let hwnd: HWND = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(hwnd, &mut buf);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            let mut r = RECT::default();
            let mut fullscreen = false;
            if GetWindowRect(hwnd, &mut r).is_ok() {
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                if GetMonitorInfoW(mon, &mut mi).as_bool() {
                    let m = mi.rcMonitor;
                    fullscreen = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
                }
            }
            Some((pid, title, fullscreen))
        }
    }

    fn enumerate(
        en: &IMMDeviceEnumerator,
        our_pid: u32,
        our_exe: &str,
        procs: &HashMap<u32, (u32, String)>,
        labelled: &mut HashSet<String>,
    ) -> windows::core::Result<(String, Vec<Sess>)> {
        unsafe {
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let id = pwstr_take(dev.GetId()?);
            let mgr: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
            let list = mgr.GetSessionEnumerator()?;
            let n = list.GetCount()?;
            let mut out = Vec::new();
            for i in 0..n {
                let Ok(ctl) = list.GetSession(i) else { continue };
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                if ctl2.IsSystemSoundsSession().0 == 0 {
                    continue; // S_OK means "this is the system sounds session"
                }
                let state = ctl.GetState().unwrap_or(AudioSessionStateExpired);
                if state == AudioSessionStateExpired {
                    continue;
                }
                let pid = ctl2.GetProcessId().unwrap_or(0);
                if pid == 0 {
                    continue;
                }
                let key = pwstr_take(ctl2.GetSessionInstanceIdentifier().unwrap_or(PWSTR::null()));
                let exe = procs.get(&pid).map(|p| p.1.clone()).unwrap_or_default();
                if descends(pid, our_pid, procs) {
                    // Our podcast plays through the WebView2 audio process; give its mixer
                    // entry our name and icon instead of "Microsoft Edge WebView2".
                    if labelled.insert(key.clone()) {
                        let _ = ctl.SetDisplayName(windows::core::w!("Undertone"), std::ptr::null());
                        let icon = windows::core::HSTRING::from(format!("{our_exe},0"));
                        let _ = ctl.SetIconPath(&icon, std::ptr::null());
                    }
                    continue;
                }
                let (Ok(meter), Ok(vol)) = (ctl.cast::<IAudioMeterInformation>(), ctl.cast::<ISimpleAudioVolume>()) else {
                    continue;
                };
                out.push(Sess { key, pid, exe, active: state == AudioSessionStateActive, meter, vol });
            }
            Ok((id, out))
        }
    }

    /// Records every volume we owe an app: live ducks plus restores still waiting for the
    /// app to come back. Read at startup to undo anything a crash left behind.
    fn write_restore(path: &PathBuf, managed: &HashMap<String, Managed>, pending: &HashMap<String, f32>) {
        let mut map: HashMap<&str, f32> = pending.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        for m in managed.values().filter(|m| (m.last_set - m.original).abs() > 0.005) {
            map.entry(m.exe.as_str()).or_insert(m.original);
        }
        if map.is_empty() {
            let _ = std::fs::remove_file(path);
        } else if let Ok(s) = serde_json::to_string(&map) {
            let _ = std::fs::write(path, s);
        }
    }

    pub fn run(
        rx: Receiver<Cmd>,
        mut cfg: MixConfig,
        restore_file: PathBuf,
        shared: Arc<Mutex<MixState>>,
        emit: impl Fn(&MixState),
        on_device_change: impl Fn(),
    ) -> windows::core::Result<()> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let en: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let our_pid = std::process::id();
        let our_exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();

        let mut pending_restore: HashMap<String, f32> = std::fs::read_to_string(&restore_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let mut procs = processes();
        let mut sessions: Vec<Sess> = Vec::new();
        let mut device: Option<String> = None;
        let mut labelled = HashSet::new();
        let mut last_enum = Instant::now() - Duration::from_secs(10);
        let mut managed: HashMap<String, Managed> = HashMap::new();
        let mut managed_dirty = false;
        let mut game: Option<Game> = None;
        let mut listening = false;
        let mut env_db: f32 = -90.0;
        let mut voice_until = Instant::now();
        let mut voice_app: Option<String> = None;
        let mut tick: u64 = 0;
        let mut last_emitted = MixState::default();
        let mut last_emit_at = Instant::now();

        loop {
            match rx.recv_timeout(Duration::from_millis(33)) {
                Ok(Cmd::Listening(l)) => listening = l,
                Ok(Cmd::SetMix(m)) => {
                    if let Some(g) = &game {
                        cfg.game_mix.insert(g.exe.clone(), m.clamp(0.0, 1.0));
                    }
                }
                Ok(Cmd::Config(c)) => cfg = c,
                Ok(Cmd::ListApps(reply)) => {
                    let mut seen = HashSet::new();
                    let mut apps = Vec::new();
                    for s in &sessions {
                        if s.exe.is_empty() || !seen.insert(s.exe.clone()) {
                            continue;
                        }
                        apps.push(AudioApp { exe: s.exe.clone(), name: pretty_exe(&s.exe), active: s.active });
                    }
                    let _ = reply.send(apps);
                }
                Ok(Cmd::Shutdown(reply)) => {
                    for s in &sessions {
                        if let Some(m) = managed.get(&s.key) {
                            unsafe {
                                let _ = s.vol.SetMasterVolume(m.original, std::ptr::null());
                            }
                        }
                    }
                    // Keep only restores for apps that aren't running right now.
                    write_restore(&restore_file, &HashMap::new(), &pending_restore);
                    let _ = reply.send(());
                    return Ok(());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            tick += 1;

            // Re-scan sessions once a second (cheap enough, and catches new apps).
            if last_enum.elapsed() >= Duration::from_secs(1) {
                last_enum = Instant::now();
                procs = processes();
                let scanned = match enumerate(&en, our_pid, &our_exe, &procs, &mut labelled) {
                    Ok((id, list)) => {
                        if device.as_ref().is_some_and(|prev| *prev != id) {
                            // Windows keeps per-app volume per device: put the old device's
                            // apps back before following the new one.
                            for s in &sessions {
                                if let Some(m) = managed.get(&s.key) {
                                    unsafe {
                                        let _ = s.vol.SetMasterVolume(m.original, std::ptr::null());
                                    }
                                }
                            }
                            managed.clear();
                            managed_dirty = true;
                            on_device_change();
                        }
                        device = Some(id);
                        sessions = list;
                        true
                    }
                    Err(e) => {
                        // Keep what we had; a transient failure must not forget our ducks.
                        log::debug!("session scan failed: {e:?}");
                        false
                    }
                };
                if scanned {
                    // A ducked session that vanished (game exited or recreated its stream):
                    // Windows remembers the lowered volume for that app, so restore it
                    // when the app next appears.
                    let live: HashSet<&str> = sessions.iter().map(|s| s.key.as_str()).collect();
                    let gone: Vec<String> = managed.keys().filter(|k| !live.contains(k.as_str())).cloned().collect();
                    for k in gone {
                        if let Some(m) = managed.remove(&k) {
                            if (m.last_set - m.original).abs() > 0.005 && !m.exe.is_empty() {
                                pending_restore.entry(m.exe).or_insert(m.original);
                            }
                            managed_dirty = true;
                        }
                    }
                    // Apply waiting restores (from a crash, or from the case above).
                    if !pending_restore.is_empty() {
                        let managed_exes: HashSet<&str> = managed.values().map(|m| m.exe.as_str()).collect();
                        let mut applied = Vec::new();
                        for s in &sessions {
                            if managed_exes.contains(s.exe.as_str()) {
                                continue;
                            }
                            if let Some(v) = pending_restore.get(&s.exe) {
                                unsafe {
                                    let _ = s.vol.SetMasterVolume(*v, std::ptr::null());
                                }
                                applied.push(s.exe.clone());
                            }
                        }
                        for exe in applied {
                            pending_restore.remove(&exe);
                            managed_dirty = true;
                        }
                    }
                }
            }

            // Who are we following?
            if tick % 6 == 0 {
                if let Some(pin) = cfg.pinned.as_ref().map(|p| p.to_lowercase()) {
                    game = sessions.iter().find(|s| s.exe == pin).map(|s| Game {
                        pid: s.pid,
                        exe: s.exe.clone(),
                        name: pretty_exe(&s.exe),
                        fullscreen: false,
                        pinned: true,
                    });
                } else if let Some((fg, title, fullscreen)) = foreground() {
                    if fg != 0 && !descends(fg, our_pid, &procs) {
                        let fg_exe = procs.get(&fg).map(|p| p.1.clone()).unwrap_or_default();
                        let is_voice = cfg.voice_apps.iter().any(|v| v.eq_ignore_ascii_case(&fg_exe));
                        // The desktop, taskbar and Start menu belong to the shell, which is
                        // the parent of nearly every app. Following it would make all of
                        // them "the game", so clicking the desktop keeps whoever we had.
                        let has_audio = !is_voice
                            && !is_shell(&fg_exe)
                            && sessions.iter().any(|s| s.pid == fg || descends(s.pid, fg, &procs) || (!fg_exe.is_empty() && s.exe == fg_exe));
                        if has_audio {
                            let name = if fullscreen && !title.trim().is_empty() && title.chars().count() <= 48 {
                                title.trim().to_string()
                            } else {
                                pretty_exe(&fg_exe)
                            };
                            game = Some(Game { pid: fg, exe: fg_exe, name, fullscreen, pinned: false });
                        }
                    }
                }
                // Forget a game whose sessions have all gone.
                if let Some(g) = &game {
                    let alive = sessions.iter().any(|s| s.pid == g.pid || descends(s.pid, g.pid, &procs) || s.exe == g.exe);
                    if !alive && last_enum.elapsed() < Duration::from_millis(300) {
                        game = None;
                    }
                }
            }

            let in_game = |s: &Sess| -> bool {
                match &game {
                    Some(g) => s.pid == g.pid || descends(s.pid, g.pid, &procs) || s.exe == g.exe,
                    None => false,
                }
            };

            // Game loudness envelope (fast attack, slow release).
            let mut peak = 0f32;
            let mut vpeak = 0f32;
            let mut vapp = None;
            for s in &sessions {
                let p = unsafe { s.meter.GetPeakValue() }.unwrap_or(0.0);
                if in_game(s) {
                    peak = peak.max(p);
                }
                if cfg.voice_apps.iter().any(|v| v.eq_ignore_ascii_case(&s.exe)) && p > vpeak {
                    vpeak = p;
                    vapp = Some(pretty_exe(&s.exe));
                }
            }
            let db = if peak > 0.00001 { 20.0 * peak.log10() } else { -90.0 };
            env_db += (db - env_db) * if db > env_db { 0.45 } else { 0.04 };
            if vpeak > 0.025 {
                voice_until = Instant::now() + Duration::from_millis(650);
                voice_app = vapp;
            }
            let voice_active = Instant::now() < voice_until;

            // Game volume: duck while listening, restore otherwise.
            let mix = game
                .as_ref()
                .map(|g| cfg.game_mix.get(&g.exe).copied().unwrap_or(cfg.default_mix))
                .unwrap_or(cfg.default_mix)
                .clamp(0.0, 1.0);
            let mut game_volume = None;
            for s in &sessions {
                let ig = in_game(s);
                let duck = ig && listening && cfg.manage;
                if !duck && !managed.contains_key(&s.key) {
                    if ig && game_volume.is_none() {
                        game_volume = unsafe { s.vol.GetMasterVolume() }.ok();
                    }
                    continue;
                }
                let Ok(current) = (unsafe { s.vol.GetMasterVolume() }) else { continue };
                let m = managed.entry(s.key.clone()).or_insert_with(|| {
                    managed_dirty = true;
                    Managed { exe: s.exe.clone(), original: current, last_set: current }
                });
                if (current - m.last_set).abs() > 0.015 {
                    // Someone moved the slider in the Windows mixer (or the game did).
                    if !duck {
                        m.original = current;
                    } else if mix > 0.05 {
                        m.original = (current / mix).min(1.0);
                    } // At (near) zero mix the change says nothing about the full level.
                    m.last_set = current;
                    managed_dirty = true;
                }
                let desired = if duck { m.original * mix } else { m.original };
                let step = 0.03f32;
                let next = if (desired - current).abs() <= step { desired } else { current + step * (desired - current).signum() };
                if (next - current).abs() > 0.0005 {
                    let owed = (m.last_set - m.original).abs() > 0.005;
                    unsafe {
                        let _ = s.vol.SetMasterVolume(next, std::ptr::null());
                    }
                    m.last_set = next;
                    // The step that first takes an app off its own level (or brings it
                    // back) changes what a crash would leave to be put right: a game
                    // followed at full volume owes nothing until the level is lowered.
                    if owed != ((next - m.original).abs() > 0.005) {
                        managed_dirty = true;
                    }
                }
                if ig && game_volume.is_none() {
                    game_volume = Some(next);
                }
                if !duck && (next - m.original).abs() < 0.001 {
                    managed.remove(&s.key);
                    managed_dirty = true;
                }
            }
            if managed_dirty && tick % 15 == 0 {
                write_restore(&restore_file, &managed, &pending_restore);
                managed_dirty = false;
            }

            if tick % 3 == 0 {
                let state = MixState {
                    game: game.as_ref().map(|g| GameInfo {
                        exe: g.exe.clone(),
                        name: g.name.clone(),
                        level_db: (env_db * 2.0).round() / 2.0,
                        volume: game_volume.unwrap_or(1.0),
                        mix,
                        fullscreen: g.fullscreen,
                        pinned: g.pinned,
                    }),
                    voice_active,
                    voice_app: if voice_active { voice_app.clone() } else { None },
                    listening,
                    managing: cfg.manage,
                    ducked: listening && cfg.manage && game.is_some() && mix < 0.999,
                };
                if state != last_emitted || last_emit_at.elapsed() > Duration::from_secs(2) {
                    *shared.lock().unwrap() = state.clone();
                    emit(&state);
                    last_emitted = state;
                    last_emit_at = Instant::now();
                }
            }
        }
    }
}
