use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use cef::*;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::playback::{
    AuthStatus, EngineError, PlaybackCommand, PlaybackEngine, PlaybackEvent, PlaybackState,
};
use crate::player::SharedState;
use crate::widevine::widevine_cdm_path;

const BRIDGE_JS: &str = include_str!("../assets/bridge.js");
static ENGINE_BROWSER: OnceLock<Browser> = OnceLock::new();

// Chromium's Linux close() interposer resolves libc close with RTLD_NEXT. Keep
// libcef as a required direct dependency of the executable (rather than letting
// --as-needed discard the early -lcef due its Rust wrapper refs living in an rlib).
#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn cef_initialize();
}

#[cfg(target_os = "linux")]
pub fn ensure_linked_before_libc() {
    std::hint::black_box(cef_initialize as unsafe extern "C" fn());
}

#[cfg(not(target_os = "linux"))]
pub fn ensure_linked_before_libc() {}
static SPOTIFY_AUTHENTICATED: AtomicBool = AtomicBool::new(false);
static CEF_INITIALIZED: AtomicBool = AtomicBool::new(false);

wrap_app! {
    pub struct SpotifyCefApp;

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(command_line) = command_line else { return };
            command_line.append_switch(Some(&CefString::from("enable-proprietary-codecs")));
            command_line.append_switch(Some(&CefString::from("autoplay-policy=no-user-gesture-required")));
            command_line.append_switch(Some(&CefString::from("enable-widevine-cdm")));
            command_line.append_switch(Some(&CefString::from("enable-features=WidevineCdm")));
            if std::env::var_os("SPOTIRUST_CEF_DISABLE_GPU").is_some() {
                command_line.append_switch(Some(&CefString::from("disable-gpu")));
                command_line.append_switch(Some(&CefString::from("disable-gpu-compositing")));
            }

            if let Some(cdm_path) = widevine_cdm_path() {
                // CEF/Chromium's CDM path switch takes the Widevine package directory.
                let cdm_dir = if cdm_path.is_file() {
                    cdm_path.parent().and_then(|p| p.parent()).unwrap_or(cdm_path.as_path())
                } else {
                    cdm_path.as_path()
                };
                command_line.append_switch_with_value(
                    Some(&CefString::from("widevine-cdm-path")),
                    Some(&CefString::from(cdm_dir.to_string_lossy().as_ref())),
                );
            }
        }
    }
}

wrap_client! {
    pub struct SpotifyClient {
        state: SharedState,
        events: broadcast::Sender<PlaybackEvent>,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(SpotifyDisplayHandler::new(self.state.clone(), self.events.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(SpotifyLoadHandler::new())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SpotifyLifeSpanHandler::new())
        }
    }
}

wrap_load_handler! {
    struct SpotifyLoadHandler;

    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else { return };
            let raw_url = frame.url();
            let url = CefStringUtf16::from(&raw_url).to_string();
            if url.starts_with("https://open.spotify.com/") || url == "https://open.spotify.com" {
                let code = CefString::from(BRIDGE_JS);
                let origin = CefString::from(url.as_str());
                frame.execute_java_script(Some(&code), Some(&origin), 0);
            }
        }
    }
}

wrap_display_handler! {
    struct SpotifyDisplayHandler {
        state: SharedState,
        events: broadcast::Sender<PlaybackEvent>,
    }

    impl DisplayHandler {
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: i32,
        ) -> i32 {
            let Some(message) = message else { return 0 };
            let message = message.to_string();
            let Some(json) = message.strip_prefix("SPOTI_EVENT:") else { return 0 };
            handle_bridge_event(json.trim(), &self.state, &self.events);
            1
        }
    }
}

wrap_life_span_handler! {
    struct SpotifyLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                let _ = ENGINE_BROWSER.set(browser.clone());
            }
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 { 0 }
    }
}

/// Initialize CEF's browser process. Call `run_subprocess` before this in every process.
pub fn initialize() -> Result<(), String> {
    if CEF_INITIALIZED.load(Ordering::Acquire) {
        return Ok(());
    }
    ensure_linked_before_libc();
    eprintln!("CEF: preparing API and args");
    let _ = ::cef::api_hash(::cef::sys::CEF_API_VERSION_LAST, 0);
    let args = ::cef::args::Args::new();
    let mut app = SpotifyCefApp::new();
    let settings = build_settings()?;
    eprintln!("CEF: calling initialize");
    let result = cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    eprintln!("CEF: initialize returned {result}");
    if result == 1 {
        CEF_INITIALIZED.store(true, Ordering::Release);
        Ok(())
    } else {
        Err(format!("CEF initialize returned {result}"))
    }
}

/// Returns `Some(exit_code)` for a CEF subprocess; `None` for the main process.
pub fn run_subprocess() -> Option<i32> {
    let _ = ::cef::api_hash(::cef::sys::CEF_API_VERSION_LAST, 0);
    let args = ::cef::args::Args::new();
    let process_type = args
        .as_cmd_line()
        .map(|command_line| {
            let value = command_line.switch_value(Some(&CefString::from("type")));
            CefStringUtf16::from(&value).to_string()
        })
        .unwrap_or_default();
    let code = cef::execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    eprintln!("CEF subprocess check: type={process_type:?}, return={code}");
    (code >= 0).then_some(code)
}

fn build_settings() -> Result<Settings, String> {
    let profile = dirs::data_local_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("spoti-rust")
        .join("cef-profile");
    std::fs::create_dir_all(&profile)
        .map_err(|error| format!("create CEF profile {}: {error}", profile.display()))?;

    let mut settings = Settings::default();
    // Sandbox remains enabled normally. `--no-sandbox` is a temporary diagnostic
    // escape hatch only; do not use it for ordinary builds or distribution.
    settings.no_sandbox = std::env::args().any(|arg| arg == "--no-sandbox") as i32;
    settings.multi_threaded_message_loop = 0;
    settings.external_message_pump = 1;
    settings.root_cache_path = CefString::from(profile.to_string_lossy().as_ref());
    settings.cache_path = CefString::from(profile.join("cache").to_string_lossy().as_ref());
    settings.persist_session_cookies = 1;
    settings.log_severity = LogSeverity::WARNING;
    settings.user_agent = CefString::from(
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36",
    );
    let helper = std::env::current_exe()
        .map_err(|error| format!("locate SpotiRust executable: {error}"))?
        .with_file_name(format!("spoti-rust-cef-helper{}", std::env::consts::EXE_SUFFIX));
    if !helper.is_file() {
        return Err(format!("CEF helper executable is missing: {}", helper.display()));
    }
    settings.browser_subprocess_path = CefString::from(helper.to_string_lossy().as_ref());
    Ok(settings)
}

pub fn create_browser(
    parent_window: *mut c_void,
    bounds: Rect,
    initial_url: &str,
    state: SharedState,
    events: broadcast::Sender<PlaybackEvent>,
) -> Result<(), String> {
    let window_info = WindowInfo::default().set_as_child(parent_window as _, &bounds);
    let browser_settings = BrowserSettings::default();
    let mut client = SpotifyClient::new(state, events);
    let url = CefString::from(initial_url);
    let created = browser_host_create_browser(
        Some(&window_info),
        Some(&mut client),
        Some(&url),
        Some(&browser_settings),
        None,
        None,
    );
    if created != 1 {
        return Err("CEF rejected browser creation".into());
    }
    Ok(())
}

pub fn navigate(url: &str) -> Result<(), EngineError> {
    let browser = ENGINE_BROWSER
        .get()
        .ok_or_else(|| EngineError::Unavailable("Spotify browser has not been created".into()))?;
    let frame = browser
        .main_frame()
        .ok_or_else(|| EngineError::Unavailable("Spotify frame is not ready".into()))?;
    frame.load_url(Some(&CefString::from(url)));
    Ok(())
}

pub fn pump() {
    cef::do_message_loop_work();
}

pub fn shutdown() {
    if let Some(browser) = ENGINE_BROWSER.get() {
        if let Some(host) = browser.host() {
            host.close_browser(1);
        }
    }
    cef::shutdown();
}

fn execute(script: &str) -> Result<(), EngineError> {
    let browser = ENGINE_BROWSER
        .get()
        .ok_or_else(|| EngineError::Unavailable("Spotify browser has not been created".into()))?;
    let frame = browser
        .main_frame()
        .ok_or_else(|| EngineError::Unavailable("Spotify frame is not ready".into()))?;
    frame.execute_java_script(
        Some(&CefString::from(script)),
        Some(&CefString::from("https://open.spotify.com/")),
        0,
    );
    Ok(())
}

pub struct CefEngine {
    state: SharedState,
    events: broadcast::Sender<PlaybackEvent>,
}

impl CefEngine {
    pub fn new(state: SharedState, events: broadcast::Sender<PlaybackEvent>) -> Self {
        Self { state, events }
    }
}

impl PlaybackEngine for CefEngine {
    fn play(&self) -> Result<(), EngineError> {
        execute("window.__SPOTI_RUST__?.togglePlay?.();")
    }

    fn pause(&self) -> Result<(), EngineError> {
        execute("window.__SPOTI_RUST__?.togglePlay?.();")
    }

    fn seek(&self, position_ms: u64) -> Result<(), EngineError> {
        let duration = self.state.lock().duration_ms;
        if duration == 0 {
            return Err(EngineError::Unavailable("track duration is not known".into()));
        }
        let ratio = (position_ms as f64 / duration as f64).clamp(0.0, 1.0);
        execute(&format!("window.__SPOTI_RUST__?.seek?.({ratio});"))
    }

    fn auth_status(&self) -> AuthStatus {
        if SPOTIFY_AUTHENTICATED.load(Ordering::Acquire) {
            AuthStatus::SignedIn
        } else {
            AuthStatus::SignedOut
        }
    }

    fn state(&self) -> PlaybackState {
        let state = self.state.lock();
        PlaybackState {
            title: state.title.clone(),
            artist: state.artist.clone(),
            album_art_url: state.album_art_url.clone(),
            is_playing: state.is_playing,
            position_ms: state.progress_ms,
            duration_ms: state.duration_ms,
            is_ad: state.is_ad,
            auth_status: if state.authenticated { AuthStatus::SignedIn } else { AuthStatus::SignedOut },
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent> {
        self.events.subscribe()
    }

    fn send_command(&self, command: PlaybackCommand) -> Result<(), EngineError> {
        match command {
            PlaybackCommand::Play | PlaybackCommand::TogglePlay => self.play(),
            PlaybackCommand::Pause => self.pause(),
            PlaybackCommand::Next => execute("window.__SPOTI_RUST__?.next?.();"),
            PlaybackCommand::Prev => execute("window.__SPOTI_RUST__?.prev?.();"),
            PlaybackCommand::Seek { position_ms } => self.seek(position_ms),
            PlaybackCommand::SetVolume { volume } => {
                let volume = volume.clamp(0.0, 1.0);
                self.state.lock().volume = volume;
                execute(&format!("window.__SPOTI_RUST__?.setVolume?.({volume});"))
            }
        }
    }
}

fn handle_bridge_event(json: &str, shared: &SharedState, events: &broadcast::Sender<PlaybackEvent>) {
    let payload: Value = match serde_json::from_str(json) {
        Ok(payload) => payload,
        Err(error) => {
            eprintln!("[cef] ignoring invalid bridge payload: {error}");
            return;
        }
    };

    match payload.get("type").and_then(Value::as_str) {
        Some("PLAYER_READY") => {
            let authenticated = payload.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
            SPOTIFY_AUTHENTICATED.store(authenticated, Ordering::Release);
            shared.lock().authenticated = authenticated;
            let status = if authenticated { AuthStatus::SignedIn } else { AuthStatus::SignedOut };
            let _ = events.send(PlaybackEvent::AuthChanged(status));
        }
        Some("STATE_UPDATE") => {
            let update = crate::ipc::StateUpdate {
                title: string_field(&payload, "title"),
                artist: string_field(&payload, "artist"),
                album_art_url: string_field(&payload, "album_art_url"),
                is_playing: payload.get("is_playing").and_then(Value::as_bool).unwrap_or(false),
                progress_ms: payload.get("progress_ms").and_then(Value::as_u64).unwrap_or(0),
                duration_ms: payload.get("duration_ms").and_then(Value::as_u64).unwrap_or(0),
                is_ad: payload.get("is_ad").and_then(Value::as_bool).unwrap_or(false),
            };
            let mut player = shared.lock();
            player.title = update.title.clone();
            player.artist = update.artist.clone();
            player.album_art_url = update.album_art_url.clone();
            player.is_playing = update.is_playing;
            player.progress_ms = update.progress_ms;
            player.duration_ms = update.duration_ms;
            player.is_ad = update.is_ad;
            let state = PlaybackState {
                title: update.title,
                artist: update.artist,
                album_art_url: update.album_art_url,
                is_playing: update.is_playing,
                position_ms: update.progress_ms,
                duration_ms: update.duration_ms,
                is_ad: update.is_ad,
                auth_status: if player.authenticated { AuthStatus::SignedIn } else { AuthStatus::Unknown },
            };
            drop(player);
            let _ = events.send(PlaybackEvent::StateChanged(state));
        }
        _ => {}
    }
}

fn string_field(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}
