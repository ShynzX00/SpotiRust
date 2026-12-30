use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use once_cell::sync::Lazy;
use serde_json::Value;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};

use crate::cef_app::dispatch_command_to_engine;

static MEDIA_ACTIVE: AtomicBool = AtomicBool::new(false);
static TRAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static CONTROLS: Lazy<Mutex<Option<MediaControls>>> = Lazy::new(|| Mutex::new(None));
static TRAY: Lazy<Mutex<Option<TrayIcon>>> = Lazy::new(|| Mutex::new(None));
static CURRENT_STATE: Lazy<Mutex<Option<Value>>> = Lazy::new(|| Mutex::new(None));

pub fn media_keys_active() -> bool {
    MEDIA_ACTIVE.load(Ordering::SeqCst)
}

pub fn init_media_keys() {
    if MEDIA_ACTIVE.swap(true, Ordering::SeqCst) {
        return;
    }

    let config = PlatformConfig {
        dbus_name: "spotify_desktop",
        display_name: "Spotify",
        hwnd: hwnd_handle(),
    };

    match MediaControls::new(config) {
        Ok(mut controls) => {
            let _ = controls.attach(|event| {
                handle_media_event(event);
            });
            if let Some(state) = CURRENT_STATE.lock().ok().and_then(|g| g.clone()) {
                apply_metadata(&mut controls, &state);
            }
            if let Ok(mut guard) = CONTROLS.lock() {
                *guard = Some(controls);
            }
        }
        Err(e) => {
            eprintln!("[media] MediaControls init failed: {:?}", e);
            MEDIA_ACTIVE.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(target_os = "windows")]
fn hwnd_handle() -> Option<*mut std::ffi::c_void> {
    None
}

#[cfg(not(target_os = "windows"))]
fn hwnd_handle() -> Option<*mut std::ffi::c_void> {
    None
}

fn handle_media_event(event: MediaControlEvent) {
    match event {
        MediaControlEvent::Play | MediaControlEvent::Pause | MediaControlEvent::Toggle => {
            dispatch_command_to_engine("window.__SPOTI_RUST__ && window.__SPOTI_RUST__.togglePlay();");
        }
        MediaControlEvent::Next => {
            dispatch_command_to_engine("window.__SPOTI_RUST__ && window.__SPOTI_RUST__.next();");
        }
        MediaControlEvent::Previous => {
            dispatch_command_to_engine("window.__SPOTI_RUST__ && window.__SPOTI_RUST__.prev();");
        }
        MediaControlEvent::Stop => {
            dispatch_command_to_engine("window.__SPOTI_RUST__ && window.__SPOTI_RUST__.togglePlay();");
        }
        MediaControlEvent::Seek(dir) => {
            let delta = match dir {
                SeekDirection::Forward => 5.0,
                SeekDirection::Backward => -5.0,
            };
            let pct = current_percent().map(|p| (p + delta).clamp(0.0, 100.0)).unwrap_or(0.0);
            let js = format!(
                "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.seek({});",
                             pct
            );
            dispatch_command_to_engine(&js);
        }
        MediaControlEvent::SeekBy(dir, secs) => {
            let delta = match dir {
                SeekDirection::Forward => secs as f64,
                SeekDirection::Backward => -(secs as f64),
            };
            let cur = current_seconds().unwrap_or(0.0);
            let target = (cur + delta).max(0.0);
            let dur = current_duration().unwrap_or(0.0);
            if dur > 0.0 {
                let pct = (target / dur * 100.0).clamp(0.0, 100.0);
                let js = format!(
                    "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.seek({});",
                                 pct
                );
                dispatch_command_to_engine(&js);
            }
        }
        MediaControlEvent::SetPosition(MediaPosition(pos)) => {
            let dur = current_duration().unwrap_or(0.0);
            if dur > 0.0 {
                let pct = ((pos.as_secs_f64() / dur) * 100.0).clamp(0.0, 100.0);
                let js = format!(
                    "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.seek({});",
                                 pct
                );
                dispatch_command_to_engine(&js);
            }
        }
        MediaControlEvent::SetVolume(v) => {
            let pct = (v * 100.0).clamp(0.0, 100.0);
            let js = format!(
                "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.setVolume({});",
                             pct
            );
            dispatch_command_to_engine(&js);
        }
        MediaControlEvent::OpenUri(uri) => {
            let _ = uri;
        }
        MediaControlEvent::Raise => {}
        MediaControlEvent::Quit => {
            std::process::exit(0);
        }
    }
}

fn current_percent() -> Option<f64> {
    let cur = current_seconds()?;
    let dur = current_duration()?;
    if dur <= 0.0 {
        return None;
    }
    Some((cur / dur * 100.0).clamp(0.0, 100.0))
}

fn current_seconds() -> Option<f64> {
    CURRENT_STATE
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .and_then(|v| v.get("progress_ms").and_then(Value::as_f64))
    .map(|ms| ms / 1000.0)
}

fn current_duration() -> Option<f64> {
    CURRENT_STATE
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .and_then(|v| v.get("duration_ms").and_then(Value::as_f64))
    .map(|ms| ms / 1000.0)
}

pub fn update_now_playing(state: &Value) {
    if let Ok(mut g) = CURRENT_STATE.lock() {
        *g = Some(state.clone());
    }
    if let Ok(mut guard) = CONTROLS.lock() {
        if let Some(controls) = guard.as_mut() {
            apply_metadata(controls, state);
        }
    }
}

fn apply_metadata(controls: &mut MediaControls, state: &Value) {
    let title = state
    .get("title")
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string();
    let artist = state
    .get("artist")
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string();
    let art = state
    .get("album_art_url")
    .and_then(Value::as_str)
    .map(str::to_string);
    let is_playing = state
    .get("is_playing")
    .and_then(Value::as_bool)
    .unwrap_or(false);
    let progress_ms = state
    .get("progress_ms")
    .and_then(Value::as_f64)
    .unwrap_or(0.0);
    let duration_ms = state
    .get("duration_ms")
    .and_then(Value::as_f64)
    .unwrap_or(0.0);

    let cover_url = match art.as_deref() {
        Some(u) if u.starts_with("http") => Some(u),
        _ => None,
    };

    let metadata = MediaMetadata {
        title: Some(&title),
        artist: Some(&artist),
        album: None,
        cover_url,
        duration: if duration_ms > 0.0 {
            Some(std::time::Duration::from_millis(duration_ms as u64))
        } else {
            None
        },
    };
    let _ = controls.set_metadata(metadata);

    let playback = if is_playing {
        MediaPlayback::Playing {
            progress: if progress_ms > 0.0 {
                Some(MediaPosition(std::time::Duration::from_millis(
                    progress_ms as u64,
                )))
            } else {
                None
            },
        }
    } else if progress_ms > 0.0 {
        MediaPlayback::Paused {
            progress: Some(MediaPosition(std::time::Duration::from_millis(
                progress_ms as u64,
            ))),
        }
    } else {
        MediaPlayback::Stopped
    };
    let _ = controls.set_playback(playback);
}

pub fn shutdown_media_keys() {
    if let Ok(mut guard) = CONTROLS.lock() {
        if let Some(mut controls) = guard.take() {
            let _ = controls.detach();
        }
    }
    MEDIA_ACTIVE.store(false, Ordering::SeqCst);
}

pub fn init_tray() {
    if TRAY_ACTIVE.swap(true, Ordering::SeqCst) {
        return;
    }

    let icon = match build_icon() {
        Some(i) => i,
        None => {
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };

    let menu = Menu::new();
    let show_item = match MenuItem::new("Show Window", true, None) {
        Ok(i) => i,
        Err(_) => {
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };
    let play_pause_item = match MenuItem::new("Play / Pause", true, None) {
        Ok(i) => i,
        Err(_) => {
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };
    let next_item = match MenuItem::new("Next", true, None) {
        Ok(i) => i,
        Err(_) => {
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };
    let prev_item = match MenuItem::new("Previous", true, None) {
        Ok(i) => i,
        Err(_) => {
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };
    let sep = PredefinedMenuItem::separator();
    let quit_item = match MenuItem::new("Quit", true, None) {
        Ok(i) => i,
        Err(_) => {
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };

    let _ = menu.append(&show_item);
    let _ = menu.append(&play_pause_item);
    let _ = menu.append(&next_item);
    let _ = menu.append(&prev_item);
    let _ = menu.append(&sep);
    let _ = menu.append(&quit_item);

    let tray = match TrayIconBuilder::new()
    .with_menu(Box::new(menu))
    .with_tooltip("Spotify Desktop")
    .with_icon(icon)
    .build()
    {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[tray] build failed: {:?}", e);
            TRAY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
    };

    if let Ok(mut guard) = TRAY.lock() {
        *guard = Some(tray);
    }

    let show_id = show_item.id().clone();
    let play_id = play_pause_item.id().clone();
    let next_id = next_item.id().clone();
    let prev_id = prev_item.id().clone();
    let quit_id = quit_item.id().clone();

    let rx = MenuEvent::receiver();
    let _ = rx;
    std::thread::spawn(move || {
        let receiver = MenuEvent::receiver();
        loop {
            if let Ok(event) = receiver.recv() {
                if event.id == show_id {
                    dispatch_command_to_engine("window.__SPOTI_UI_BRIDGE__ && window.__SPOTI_UI_BRIDGE__.show && window.__SPOTI_UI_BRIDGE__.show();");
                } else if event.id == play_id {
                    dispatch_command_to_engine(
                        "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.togglePlay();",
                    );
                } else if event.id == next_id {
                    dispatch_command_to_engine(
                        "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.next();",
                    );
                } else if event.id == prev_id {
                    dispatch_command_to_engine(
                        "window.__SPOTI_RUST__ && window.__SPOTI_RUST__.prev();",
                    );
                } else if event.id == quit_id {
                    std::process::exit(0);
                }
            } else {
                break;
            }
        }
    });
}

fn build_icon() -> Option<Icon> {
    const SIZE: u32 = 32;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let cx = SIZE as f32 / 2.0;
    let cy = SIZE as f32 / 2.0;
    let r = SIZE as f32 / 2.0 - 2.0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let d = (dx * dx + dy * dy).sqrt();
            if d <= r {
                rgba.extend_from_slice(&[30, 215, 96, 255]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).ok()
}
