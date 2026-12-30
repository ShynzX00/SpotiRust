#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(feature = "cef")]
mod cef;
#[cfg(feature = "cef")]
mod widevine;
mod controls;
mod ipc;
mod playback;
mod player;
mod tray;

use playback::{PlaybackCommand, PlaybackEngine};
use player::new_shared_state;
use std::sync::Arc;

#[cfg(feature = "cef")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[cfg(all(feature = "cef", target_os = "linux"))]
unsafe extern "C" {
    fn spotirust_force_cef_link();
}

slint::include_modules!();

const SPOTIFY_LOGIN_URL: &str = "https://accounts.spotify.com/en/login";
const SPOTIFY_SIGNUP_URL: &str = "https://www.spotify.com/signup";

#[tokio::main]
async fn main() {
    #[cfg(target_os = "linux")]
    prepare_linux_window_backend();


    let (state, _legacy_sink, _legacy_rx) = new_shared_state();
    let (cmd_tx, mut cmd_rx) = ipc::command_channel();
    let (event_tx, mut event_rx) = tokio::sync::broadcast::channel(64);
    let window = MainWindow::new().expect("Failed to create Slint window");

    #[cfg(feature = "cef")]
    let engine: Arc<dyn PlaybackEngine> = Arc::new(cef::CefEngine::new(
        Arc::clone(&state),
        event_tx.clone(),
    ));
    #[cfg(not(feature = "cef"))]
    let engine: Arc<dyn PlaybackEngine> = Arc::new(playback::NoopEngine::new());

    // State events from CEF or the fallback engine update the shared model.
    let state_for_events = Arc::clone(&state);
    tokio::spawn(async move {
        while let Ok(event) = event_rx.recv().await {
            state_for_events.lock().apply_event(&event);
        }
    });

    // Keep platform controls responsive without running browser commands on a worker.
    let engine_for_commands = Arc::clone(&engine);
    tokio::spawn(async move {
        while let Some(command) = cmd_rx.recv().await {
            if let Err(error) = engine_for_commands.send_command(command) {
                eprintln!("SpotiRust playback command failed: {error}");
            }
        }
    });

    eprintln!("SpotiRust startup: initializing desktop integrations");
    #[cfg(target_os = "linux")]
    if let Err(error) = gtk::init() {
        eprintln!("SpotiRust: GTK initialization failed: {error}");
        #[cfg(feature = "cef")]
        cef::shutdown();
        std::process::exit(1);
    }

    let media_controls = Arc::new(parking_lot::Mutex::new(controls::init_media_controls(&cmd_tx)));
    let _tray = tray::TrayManager::new(&cmd_tx);

    #[cfg(feature = "cef")]
    let browser_started = Arc::new(std::sync::atomic::AtomicBool::new(false));

    #[cfg(feature = "cef")]
    {
        let weak = window.as_weak();
        let login_state = Arc::clone(&state);
        let login_events = event_tx.clone();
        let login_started = Arc::clone(&browser_started);
        window.on_login(move || {
            if let Some(window) = weak.upgrade() {
                window.set_auth_in_progress(true);
                window.set_status_text("Opening Spotify login…".into());
                start_spotify_browser(&window, SPOTIFY_LOGIN_URL, Arc::clone(&login_state), login_events.clone(), Arc::clone(&login_started));
            }
        });

        let weak = window.as_weak();
        let signup_state = Arc::clone(&state);
        let signup_events = event_tx.clone();
        let signup_started = Arc::clone(&browser_started);
        window.on_signup(move || {
            if let Some(window) = weak.upgrade() {
                window.set_auth_in_progress(true);
                window.set_status_text("Opening Spotify sign-up…".into());
                start_spotify_browser(&window, SPOTIFY_SIGNUP_URL, Arc::clone(&signup_state), signup_events.clone(), Arc::clone(&signup_started));
            }
        });

        let weak = window.as_weak();
        window.on_logout(move || {
            // Never handle or store passwords. Navigate the existing CEF profile
            // to Spotify's own logout page; session removal is performed by Spotify.
            if cef::navigate("https://accounts.spotify.com/logout").is_ok() {
                if let Some(window) = weak.upgrade() {
                    window.set_authenticated(false);
                    window.set_auth_in_progress(true);
                    window.set_status_text("Signing out through Spotify…".into());
                }
            }
        });
    }

    #[cfg(not(feature = "cef"))]
    {
        window.on_login(|| {});
        window.on_signup(|| {});
        window.on_logout(|| {});
    }

    let engine_cb = Arc::clone(&engine);
    window.on_play_pause(move || { let _ = engine_cb.send_command(PlaybackCommand::TogglePlay); });
    let engine_cb = Arc::clone(&engine);
    window.on_next(move || { let _ = engine_cb.send_command(PlaybackCommand::Next); });
    let engine_cb = Arc::clone(&engine);
    window.on_prev(move || { let _ = engine_cb.send_command(PlaybackCommand::Prev); });
    let engine_cb = Arc::clone(&engine);
    window.on_seek(move |fraction| {
        // The native progress slider supplies a 0..1 fraction; engine seek takes ms.
        let duration = engine_cb.state().duration_ms;
        let position_ms = (duration as f64 * f64::from(fraction).clamp(0.0, 1.0)).round() as u64;
        let _ = engine_cb.send_command(PlaybackCommand::Seek { position_ms });
    });
    let engine_cb = Arc::clone(&engine);
    window.on_set_volume(move |volume| {
        let _ = engine_cb.send_command(PlaybackCommand::SetVolume { volume });
    });

    #[cfg(feature = "cef")]
    let mut cef_timer = {
        let mut timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(16), cef::pump);
        timer
    };

    let mc = Arc::clone(&media_controls);
    let state_for_media = Arc::clone(&state);
    let mut media_timer = slint::Timer::default();
    media_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(250), move || {
        let player = state_for_media.lock();
        let mut controls = mc.lock();
        let _ = controls::update_metadata(&mut controls, &player);
    });

    let weak = window.as_weak();
    let state_for_ui = Arc::clone(&state);
    let engine_for_ui = Arc::clone(&engine);
    #[cfg(feature = "cef")]
    let browser_started_for_ui = Arc::clone(&browser_started);
    #[cfg(not(feature = "cef"))]
    let browser_started_for_ui = false;
    let mut ui_timer = slint::Timer::default();
    ui_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), move || {
        let Some(window) = weak.upgrade() else { return };
        let player = state_for_ui.lock();
        window.set_authenticated(player.authenticated);
        #[cfg(feature = "cef")]
        let connecting = browser_started_for_ui.load(std::sync::atomic::Ordering::Acquire);
        #[cfg(not(feature = "cef"))]
        let connecting = false;
        window.set_auth_in_progress(!player.authenticated && connecting);
        window.set_status_text(if player.authenticated {
            "Connected to Spotify".into()
        } else if connecting {
            "Waiting for Spotify sign-in".into()
        } else {
            "Sign in to Spotify to continue".into()
        });
        window.set_connection_color(if player.authenticated {
            slint::Color::from_rgb_u8(30, 215, 96)
        } else {
            slint::Color::from_rgb_u8(119, 119, 119)
        });
        window.set_login_button_text(if player.authenticated { "Log out".into() } else { "Log in".into() });
        window.set_track_title(if player.title.is_empty() { "Nothing playing".into() } else { player.title.clone().into() });
        window.set_track_artist(if player.artist.is_empty() { "Your music will appear here".into() } else { player.artist.clone().into() });
        window.set_is_playing(player.is_playing);
        window.set_is_ad(player.is_ad);
        window.set_playback_label(if player.is_playing { "Pause".into() } else { "Play".into() });
        window.set_volume(player.volume);
        window.set_track_status_label(if player.is_ad {
            "Spotify advertisement".into()
        } else {
            format!("{} / {}", format_time(player.progress_ms), format_time(player.duration_ms)).into()
        });
        drop(player);
        let engine_state = engine_for_ui.state();
        if engine_state.auth_status == playback::AuthStatus::SignedIn {
            window.set_authenticated(true);
        }
    });

    // Start timers before showing. Slint::show only maps the native window;
    // run_event_loop is what keeps it responsive.
    window.window().set_maximized(true);
    eprintln!("SpotiRust: showing window");
    if let Err(error) = window.show() {
        eprintln!("SpotiRust: show failed: {error}");
        #[cfg(feature = "cef")]
        cef::shutdown();
        return;
    }
    eprintln!("SpotiRust: entering event loop");
    if let Err(error) = slint::run_event_loop() {
        eprintln!("SpotiRust: event loop failed: {error}");
    }

    #[cfg(feature = "cef")]
    cef::shutdown();
}

fn format_time(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(target_os = "linux")]
fn prepare_linux_window_backend() {
    // Windowed CEF embedding on Linux requires an X11 child window. On a
    // Wayland desktop this uses XWayland; never pass a Wayland surface to CEF.
    if std::env::var_os("DISPLAY").is_some() && std::env::var_os("WINIT_UNIX_BACKEND").is_none() {
        std::env::set_var("WINIT_UNIX_BACKEND", "x11");
    }
}

#[cfg(feature = "cef")]
fn start_spotify_browser(
    window: &MainWindow,
    url: &str,
    state: player::SharedState,
    events: tokio::sync::broadcast::Sender<playback::PlaybackEvent>,
    started: Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    if started.swap(true, Ordering::AcqRel) {
        if let Err(error) = cef::navigate(url) {
            eprintln!("SpotiRust: Spotify navigation failed: {error}");
            started.store(false, Ordering::Release);
        }
        return;
    }

    let raw = match window.window().window_handle().window_handle() {
        Ok(handle) => handle.as_raw(),
        Err(error) => {
            eprintln!("SpotiRust: native window handle unavailable: {error}");
            started.store(false, Ordering::Release);
            window.set_auth_in_progress(false);
            window.set_status_text("This display backend cannot embed CEF".into());
            return;
        }
    };

    let parent = match raw {
        #[cfg(target_os = "windows")]
        RawWindowHandle::Win32(handle) => handle.hwnd.as_ptr() as ::cef::sys::cef_window_handle_t,
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(handle) => handle.ns_view.as_ptr() as ::cef::sys::cef_window_handle_t,
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xlib(handle) => handle.window as ::cef::sys::cef_window_handle_t,
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xcb(handle) => handle.window.get() as ::cef::sys::cef_window_handle_t,
        _ => {
            eprintln!("SpotiRust: CEF child-window embedding is unsupported for this native handle");
            started.store(false, Ordering::Release);
            window.set_auth_in_progress(false);
            window.set_status_text("CEF embedding requires X11/XWayland on Linux".into());
            return;
        }
    };

    let bounds = ::cef::Rect { x: 0, y: 58, width: 1100, height: 546 };
    match cef::create_browser(parent as *mut std::ffi::c_void, bounds, url, state, events) {
        Ok(()) => window.set_status_text("Loading Spotify…".into()),
        Err(error) => {
            eprintln!("SpotiRust: could not create CEF browser: {error}");
            started.store(false, Ordering::Release);
            window.set_auth_in_progress(false);
            window.set_status_text("Could not start Spotify browser".into());
        }
    }
}

