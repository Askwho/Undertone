//! User settings, stored as JSON next to the database.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Hotkeys {
    pub overlay: String,
    pub play_pause: String,
    pub back: String,
    pub forward: String,
    pub volume_up: String,
    pub volume_down: String,
    pub game_up: String,
    pub game_down: String,
    pub next: String,
    pub speed_up: String,
    pub speed_down: String,
    /// Switch between the podcast and the audiobook.
    pub swap: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            overlay: "Ctrl+Alt+P".into(),
            play_pause: "Ctrl+Alt+Space".into(),
            back: "Ctrl+Alt+Left".into(),
            forward: "Ctrl+Alt+Right".into(),
            volume_up: "Ctrl+Alt+Up".into(),
            volume_down: "Ctrl+Alt+Down".into(),
            game_up: "Ctrl+Alt+PageUp".into(),
            game_down: "Ctrl+Alt+PageDown".into(),
            next: "Ctrl+Alt+N".into(),
            speed_up: "Ctrl+Alt+BracketRight".into(),
            speed_down: "Ctrl+Alt+BracketLeft".into(),
            swap: "Ctrl+Alt+B".into(),
        }
    }
}

impl Hotkeys {
    pub fn pairs(&self) -> Vec<(&'static str, &str)> {
        vec![
            ("overlay", &self.overlay),
            ("playPause", &self.play_pause),
            ("back", &self.back),
            ("forward", &self.forward),
            ("volumeUp", &self.volume_up),
            ("volumeDown", &self.volume_down),
            ("gameUp", &self.game_up),
            ("gameDown", &self.game_down),
            ("next", &self.next),
            ("speedUp", &self.speed_up),
            ("speedDown", &self.speed_down),
            ("swap", &self.swap),
        ]
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub hotkeys: Hotkeys,
    pub skip_back: f64,
    pub skip_forward: f64,
    pub default_speed: f64,
    pub volume: f64,
    pub overlay_corner: String,
    pub toasts: bool,
    pub smart_rewind: bool,
    pub voice_clarity: bool,
    /// Shorten pauses, for podcasts that haven't chosen their own level: off, mild, medium or max.
    pub trim_silence: String,
    /// Bring every episode to the same loudness.
    pub level_loudness: bool,
    /// When Up next runs out, carry on with the next unplayed episode.
    pub keep_playing: bool,
    /// Raise the podcast a little while the game is loud.
    pub lift_enabled: bool,
    pub lift_max_db: f64,
    /// Lower the podcast while voice chat is talking.
    pub duck_voice_chat: bool,
    pub duck_db: f64,
    pub voice_apps: Vec<String>,
    /// Turn the game down while the podcast plays, back up when paused.
    pub manage_game_volume: bool,
    pub default_game_mix: f64,
    /// Per-executable game level while listening (0..1 of its own volume).
    pub game_mix: BTreeMap<String, f64>,
    /// Follow this executable instead of auto-detecting the focused app.
    pub pinned_app: Option<String>,
    pub pause_on_device_change: bool,
    pub auto_download_queue: bool,
    pub cache_limit_gb: f64,
    pub refresh_hours: f64,
    /// Where versions before 0.5 kept what was playing. Read once, to carry it over, and
    /// never written: the window's copy of the settings went stale and overwrote it,
    /// which is how a restart could come back to the wrong episode. See `state` in db.rs.
    #[serde(skip_serializing)]
    pub last_episode_id: Option<i64>,
    pub start_hidden: bool,
    /// How many days back the Inbox reaches.
    pub inbox_days: i64,
    /// Folders whose audiobooks are in the library. None until Undertone has looked for
    /// the usual places on first run.
    pub book_folders: Option<Vec<String>>,
    /// When Up next runs out, carry on with the audiobook you were in.
    pub return_to_book: bool,
    /// Look for a new version of Undertone at launch and every few hours.
    pub check_updates: bool,
    /// Let PCs paired with this one use its library over the network (remote.rs).
    pub share_library: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hotkeys: Hotkeys::default(),
            skip_back: 15.0,
            skip_forward: 30.0,
            default_speed: 1.0,
            volume: 0.85,
            overlay_corner: "top-right".into(),
            toasts: true,
            smart_rewind: true,
            voice_clarity: true,
            trim_silence: "medium".into(),
            level_loudness: true,
            keep_playing: false,
            lift_enabled: true,
            lift_max_db: 5.0,
            duck_voice_chat: true,
            duck_db: 14.0,
            voice_apps: vec![
                "discord.exe".into(),
                "discordptb.exe".into(),
                "discordcanary.exe".into(),
                "teamspeak.exe".into(),
                "ts3client_win64.exe".into(),
                "mumble.exe".into(),
                "ms-teams.exe".into(),
                "zoom.exe".into(),
                "slack.exe".into(),
            ],
            manage_game_volume: true,
            default_game_mix: 0.8,
            game_mix: BTreeMap::new(),
            pinned_app: None,
            pause_on_device_change: true,
            auto_download_queue: true,
            cache_limit_gb: 4.0,
            refresh_hours: 2.0,
            last_episode_id: None,
            start_hidden: false,
            inbox_days: 7,
            book_folders: None,
            return_to_book: true,
            check_updates: true,
            share_library: false,
        }
    }
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

pub fn load(dir: &Path) -> Settings {
    std::fs::read_to_string(path(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, s: &Settings) {
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let tmp = dir.join("settings.json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path(dir));
        }
    }
}
