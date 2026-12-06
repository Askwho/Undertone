//! Windows media controls: keyboard media keys, the volume flyout, and the Game Bar
//! media widget all talk to Undertone through the System Media Transport Controls.

use serde_json::json;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

pub struct Smtc {
    #[cfg(windows)]
    inner: Mutex<Option<windows::Media::SystemMediaTransportControls>>,
    last: Mutex<(Option<i64>, bool)>,
}

impl Smtc {
    pub fn new() -> Self {
        Smtc {
            #[cfg(windows)]
            inner: Mutex::new(None),
            last: Mutex::new((None, false)),
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::HSTRING;
    use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
    use windows::Media::*;
    use windows::Storage::Streams::RandomAccessStreamReference;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

    fn ts(secs: f64) -> TimeSpan {
        TimeSpan { Duration: (secs.max(0.0) * 10_000_000.0) as i64 }
    }

    impl Smtc {
        /// Must run on the main (window) thread.
        pub fn init(&self, app: AppHandle, hwnd: isize) -> windows::core::Result<()> {
            let interop = windows::core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
            let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(HWND(hwnd as _))? };
            smtc.SetIsEnabled(true)?;
            smtc.SetIsPlayEnabled(true)?;
            smtc.SetIsPauseEnabled(true)?;
            smtc.SetIsNextEnabled(true)?;
            smtc.SetIsPreviousEnabled(true)?;
            smtc.SetIsFastForwardEnabled(true)?;
            smtc.SetIsRewindEnabled(true)?;
            smtc.SetIsStopEnabled(true)?;
            smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
            let a = app.clone();
            smtc.ButtonPressed(&TypedEventHandler::new(
                move |_, args: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                    let b = args.ok()?.Button()?;
                    let cmd = match b {
                        SystemMediaTransportControlsButton::Play => json!({"type": "play"}),
                        SystemMediaTransportControlsButton::Pause => json!({"type": "pause"}),
                        SystemMediaTransportControlsButton::Stop => json!({"type": "pause"}),
                        SystemMediaTransportControlsButton::Next | SystemMediaTransportControlsButton::FastForward => {
                            json!({"type": "skipForward"})
                        }
                        SystemMediaTransportControlsButton::Previous | SystemMediaTransportControlsButton::Rewind => {
                            json!({"type": "skipBack"})
                        }
                        _ => return Ok(()),
                    };
                    let _ = a.emit_to("main", "player-command", cmd);
                    Ok(())
                },
            ))?;
            let a = app.clone();
            smtc.PlaybackPositionChangeRequested(&TypedEventHandler::new(
                move |_, args: windows::core::Ref<PlaybackPositionChangeRequestedEventArgs>| {
                    let pos = args.ok()?.RequestedPlaybackPosition()?;
                    let _ = a.emit_to(
                        "main",
                        "player-command",
                        json!({"type": "seekTo", "value": pos.Duration as f64 / 10_000_000.0}),
                    );
                    Ok(())
                },
            ))?;
            *self.inner.lock().unwrap() = Some(smtc);
            Ok(())
        }

        pub fn update(
            &self,
            episode_id: Option<i64>,
            title: &str,
            artist: &str,
            art: Option<&str>,
            playing: bool,
            position: f64,
            duration: f64,
        ) {
            let guard = self.inner.lock().unwrap();
            let Some(smtc) = guard.as_ref() else { return };
            let mut last = self.last.lock().unwrap();
            let r: windows::core::Result<()> = (|| {
                if episode_id.is_none() {
                    smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
                    smtc.DisplayUpdater()?.ClearAll()?;
                    return Ok(());
                }
                if last.0 != episode_id {
                    let up = smtc.DisplayUpdater()?;
                    up.SetType(MediaPlaybackType::Music)?;
                    let mp = up.MusicProperties()?;
                    mp.SetTitle(&HSTRING::from(title))?;
                    mp.SetArtist(&HSTRING::from(artist))?;
                    mp.SetAlbumTitle(&HSTRING::from(artist))?;
                    if let Some(u) = art.filter(|u| u.starts_with("http")) {
                        if let Ok(uri) = Uri::CreateUri(&HSTRING::from(u)) {
                            if let Ok(r) = RandomAccessStreamReference::CreateFromUri(&uri) {
                                let _ = up.SetThumbnail(&r);
                            }
                        }
                    }
                    up.Update()?;
                }
                if last.0 != episode_id || last.1 != playing {
                    smtc.SetPlaybackStatus(if playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
                }
                if duration > 0.0 {
                    let tl = SystemMediaTransportControlsTimelineProperties::new()?;
                    tl.SetStartTime(ts(0.0))?;
                    tl.SetEndTime(ts(duration))?;
                    tl.SetMinSeekTime(ts(0.0))?;
                    tl.SetMaxSeekTime(ts(duration))?;
                    tl.SetPosition(ts(position.min(duration)))?;
                    smtc.UpdateTimelineProperties(&tl)?;
                }
                Ok(())
            })();
            if let Err(e) = r {
                log::debug!("media controls update failed: {e:?}");
            }
            *last = (episode_id, playing);
        }
    }
}

#[cfg(not(windows))]
impl Smtc {
    pub fn init(&self, _app: AppHandle, _hwnd: isize) -> Result<(), ()> {
        Ok(())
    }
    pub fn update(&self, _: Option<i64>, _: &str, _: &str, _: Option<&str>, _: bool, _: f64, _: f64) {}
}
