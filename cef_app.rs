use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cef::*;
use once_cell::sync::OnceCell;
use serde_json::Value;

use crate::{ENGINE_BROWSER, UI_BROWSER, SPOTIFY_URL, BRIDGE_JS};

static SPOTIFY_AUTHENTICATED: AtomicBool = AtomicBool::new(false);
static MEDIA_READY: OnceCell<()> = OnceCell::new();

pub fn build_main_args(args: &[String]) -> MainArgs {
    #[cfg(target_os = "windows")]
    {
        let mut a = MainArgs::default();
        let _ = a;
        let instance = unsafe {
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null())
        };
        MainArgs {
            instance,
            ..Default::default()
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = args;
        MainArgs::default()
    }
}

pub fn build_settings() -> Settings {
    let cache = crate::root_cache_path();
    let cache_str = cache.to_string_lossy().to_string();

    let mut settings = Settings::default();
    settings.windowless_rendering_enabled = 0;
    settings.multi_threaded_message_loop = 0;
    settings.external_message_pump = 0;
    settings.no_sandbox = 1;
    settings.log_severity = LogSeverity::Warning;
    settings.root_cache_path = Some(cache_str.clone());
    settings.cache_path = Some(cache_str.clone());
    settings.persist_session_cookies = 1;
    settings.command_line_args_disabled = 0;
    settings.disable_gpu = 0;

    settings.user_agent = Some(
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36"
        .to_string(),
    );

    let mut args: Vec<String> = vec![
        "--enable-widevine-cdm".to_string(),
        "--autoplay-policy=no-user-gesture-required".to_string(),
        "--disable-features=HardwareMediaKeyHandling".to_string(),
        "--enable-features=WidevineCdm".to_string(),
    ];

    if let Some(cdm) = crate::widevine_cdm_path() {
        let cdm_str = cdm.to_string_lossy().to_string();
        args.push(format!("--widevine-cdm-path={}", cdm_str));
        args.push("--widevine-cdm-version=4.10.3112.0".to_string());
    }

    if let Ok(extra) = std::env::var("SPOTIFY_CEF_ARGS") {
        for tok in extra.split_whitespace() {
            args.push(tok.to_string());
        }
    }

    settings.browser_subprocess_path = None;
    settings.windowless_frame_rate = 60;

    let mut builder = CommandLine::new();
    for a in args {
        builder.append_switch(&a);
    }
    settings.command_line_args = Some(builder.build());

    settings
}

pub struct SpotifyCefApp {
    media_keys_initialized: Arc<AtomicBool>,
}

impl SpotifyCefApp {
    pub fn new() -> Self {
        Self {
            media_keys_initialized: Arc::new(AtomicBool::new(false)),
        }
    }
}

pub struct SpotifyAppImpl;

impl ImplApp for SpotifyAppImpl {
    fn on_before_command_line_processing(
        &self,
        _process_type: Option<&CefString>,
        command_line: Option<&mut CommandLine>,
    ) {
        if let Some(cl) = command_line {
            cl.append_switch("--enable-widevine-cdm");
            cl.append_switch("--autoplay-policy=no-user-gesture-required");
            cl.append_switch("--enable-features=WidevineCdm");
        }
    }

    fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
        if let Some(r) = registrar {
            r.add_custom_scheme("app", 0);
        }
    }

    fn on_context_initialized(&self) {
        self.launch_engine_and_ui();
    }

    fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
        Some(BrowserProcessHandler::new(Box::new(BrowserProcessHandlerImpl)))
    }
}

impl SpotifyAppImpl {
    fn launch_engine_and_ui(&self) {
        let engine_url = SPOTIFY_URL.to_string();
        let show_window = std::env::var("OPEN_LOGIN_WINDOW")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

        let mut engine_window_info = WindowInfo::default();
        engine_window_info.window = std::ptr::null_mut();
        engine_window_info.windowless_rendering_enabled = 0;
        engine_window_info.hidden = if show_window { 0 } else { 1 };

        let mut engine_settings = BrowserSettings::default();
        engine_settings.background_color = 0xFFFFFFFF;

        let mut engine_client = Client::new(Box::new(EngineClientImpl));
        let engine_url_cef = CefString::from(&engine_url);

        let _ = browser_host_create_browser(
            Some(&engine_window_info),
                                            Some(&mut engine_client),
                                            Some(&engine_url_cef),
                                            Some(&engine_settings),
                                            None,
                                            std::ptr::null_mut(),
        );
    }
}

struct EngineClientImpl;

impl ImplClient for EngineClientImpl {
    fn life_span_handler(&self) -> Option<LifeSpanHandler> {
        Some(LifeSpanHandler::new(Box::new(EngineLifeSpan)))
    }
    fn load_handler(&self) -> Option<LoadHandler> {
        Some(LoadHandler::new(Box::new(EngineLoadHandler)))
    }
    fn display_handler(&self) -> Option<DisplayHandler> {
        Some(DisplayHandler::new(Box::new(EngineDisplayHandler)))
    }
    fn render_handler(&self) -> Option<RenderHandler> {
        Some(RenderHandler::new(Box::new(EngineRenderHandler)))
    }
    fn request_handler(&self) -> Option<RequestHandler> {
        Some(RequestHandler::new(Box::new(EngineRequestHandler)))
    }
    fn keyboard_handler(&self) -> Option<KeyboardHandler> {
        None
    }
}

struct EngineLifeSpan;

impl ImplLifeSpanHandler for EngineLifeSpan {
    fn on_after_created(&self, browser: Option<&mut Browser>) {
        if let Some(b) = browser {
            let _ = ENGINE_BROWSER.set(b.clone());
        }
    }

    fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
        crate::media::shutdown_media_keys();
        1
    }

    fn on_before_close(&self, _browser: Option<&mut Browser>) {}
}

struct EngineLoadHandler;

impl ImplLoadHandler for EngineLoadHandler {
    fn on_load_end(
        &self,
        _browser: Option<&mut Browser>,
        frame: Option<&mut Frame>,
        _http_status_code: i32,
    ) {
        if let Some(f) = frame {
            let bridge = CefString::from(BRIDGE_JS);
            let script_url = CefString::from("app://bridge.js");
            let _ = f.execute_java_script(Some(&bridge), Some(&script_url), 0);
        }
    }

    fn on_load_error(
        &self,
        _browser: Option<&mut Browser>,
        _frame: Option<&mut Frame>,
        _error_code: Errorcode,
        _error_text: Option<&CefString>,
        _failed_url: Option<&CefString>,
    ) {}
}

struct EngineDisplayHandler;

impl ImplDisplayHandler for EngineDisplayHandler {
    fn on_console_message(
        &self,
        _browser: Option<&mut Browser>,
        _level: LogSeverity,
        message: Option<&CefString>,
        _source: Option<&CefString>,
        _line: i32,
    ) -> i32 {
        if let Some(m) = message {
            let msg = m.to_string();
            if msg.starts_with("SPOTI_EVENT:") {
                let payload = msg.trim_start_matches("SPOTI_EVENT:").trim().to_string();
                handle_js_event(&payload);
                return 1;
            }
            log::debug!("[spotify] {}", msg);
        }
        0
    }
}

struct EngineRenderHandler;

impl ImplRenderHandler for EngineRenderHandler {
    fn view_rect(&self, _browser: Option<&mut Browser>, _rect: Option<&mut Rect>) {}
    fn on_paint(
        &self,
        _browser: Option<&mut Browser>,
        _paint_element_type: PaintElementType,
        _dirty_rects: Option<&[Rect]>,
        _buffer: *const u8,
        _width: i32,
        _height: i32,
    ) {
    }
    fn on_accelerated_paint(
        &self,
        _browser: Option<&mut Browser>,
        _paint_element_type: PaintElementType,
        _dirty_rects: Option<&[Rect]>,
        _shared_handle: *const std::ffi::c_void,
        _width: i32,
        _height: i32,
    ) {
    }
    fn on_ime_composition_range_changed(
        &self,
        _browser: Option<&mut Browser>,
        _selected_range: Option<&Range>,
        _character_bounds: Option<&[Rect]>,
    ) {
    }
    fn on_text_selection_changed(
        &self,
        _browser: Option<&mut Browser>,
        _selected_text: Option<&CefString>,
        _selected_range: Option<&Range>,
    ) {
    }
}

struct EngineRequestHandler;

impl ImplRequestHandler for EngineRequestHandler {
    fn on_before_resource_load(
        &self,
        _browser: Option<&mut Browser>,
        _frame: Option<&mut Frame>,
        request: Option<&mut Request>,
        _callback: Option<&mut Callback>,
    ) -> ReturnValue {
        if let Some(req) = request {
            let url = req.url().map(|u| u.to_string()).unwrap_or_default();
            if should_block_url(&url) {
                return ReturnValue::Cancel;
            }
        }
        ReturnValue::Continue
    }
}

fn should_block_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    if lower.contains("doubleclick.net") {
        return true;
    }
    if lower.contains("googlesyndication.com") {
        return true;
    }
    if lower.contains("/ad-logic/") || lower.contains("/adlogic/") {
        return true;
    }
    false
}

fn handle_js_event(json_str: &str) {
    let parsed: Value = match serde_json::from_str(json_str) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("bad JS payload: {} ({})", e, json_str);
            return;
        }
    };
    let kind = parsed.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "PLAYER_READY" => {
            let auth = parsed
            .get("authenticated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
            SPOTIFY_AUTHENTICATED.store(auth, Ordering::SeqCst);
            let _ = MEDIA_READY.set(());
            if !crate::media::media_keys_active() {
                crate::media::init_media_keys();
            }
            forward_to_ui(&parsed);
        }
        "STATE_UPDATE" => {
            crate::media::update_now_playing(&parsed);
            forward_to_ui(&parsed);
        }
        _ => {}
    }
}

fn forward_to_ui(value: &Value) {
    let browser_opt = UI_BROWSER.get();
    if let Some(browser) = browser_opt {
        if let Some(frame) = browser.main_frame() {
            let js = format!(
                "if (window.updatePlayerUI) {{ window.updatePlayerUI({}); }}",
                             value
            );
            let _ = frame.execute_java_script(Some(&CefString::from(&js)), None, 0);
        }
    }
}

pub fn dispatch_command_to_engine(command: &str) {
    if let Some(browser) = ENGINE_BROWSER.get() {
        if let Some(frame) = browser.main_frame() {
            let js = CefString::from(command);
            let _ = frame.execute_java_script(Some(&js), None, 0);
        }
    }
}

struct BrowserProcessHandlerImpl;

impl ImplBrowserProcessHandler for BrowserProcessHandlerImpl {
    fn on_context_initialized(&self) {}

    fn on_before_child_process_launch(&self, _command_line: Option<&mut CommandLine>) {}

    fn on_schedule_message_pump_work(&self, _delay_ms: i64) {}

    fn default_client(&self) -> Option<Client> {
        None
    }
}

pub fn launch_ui_window() {
    let url = crate::data_url_for_ui();
    let mut window_info = WindowInfo::default();
    window_info.window = std::ptr::null_mut();
    window_info.windowless_rendering_enabled = 0;
    window_info.hidden = 0;

    let mut settings = BrowserSettings::default();
    settings.background_color = 0xFF1E1E1E;

    let mut client = Client::new(Box::new(UiClientImpl));
    let url_cef = CefString::from(&url);

    let _ = browser_host_create_browser(
        Some(&window_info),
                                        Some(&mut client),
                                        Some(&url_cef),
                                        Some(&settings),
                                        None,
                                        std::ptr::null_mut(),
    );
}

struct UiClientImpl;

impl ImplClient for UiClientImpl {
    fn life_span_handler(&self) -> Option<LifeSpanHandler> {
        Some(LifeSpanHandler::new(Box::new(UiLifeSpan)))
    }
    fn load_handler(&self) -> Option<LoadHandler> {
        Some(LoadHandler::new(Box::new(UiLoadHandler)))
    }
    fn render_process_message_received(
        &self,
        _browser: Option<&mut Browser>,
        _frame: Option<&mut Frame>,
        _source_process: ProcessId,
        _message: Option<&mut ProcessMessage>,
    ) -> i32 {
        0
    }
}

struct UiLifeSpan;

impl ImplLifeSpanHandler for UiLifeSpan {
    fn on_after_created(&self, browser: Option<&mut Browser>) {
        if let Some(b) = browser {
            let _ = UI_BROWSER.set(b.clone());
            crate::media::init_media_keys();
            crate::media::init_tray();
        }
    }

    fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
        0
    }

    fn on_before_close(&self, _browser: Option<&mut Browser>) {}
}

struct UiLoadHandler;

impl ImplLoadHandler for UiLoadHandler {
    fn on_load_end(
        &self,
        _browser: Option<&mut Browser>,
        frame: Option<&mut Frame>,
        _http_status_code: i32,
    ) {
        if let Some(f) = frame {
            let bootstrap = r#"
            (function () {
            if (window.__SPOTI_UI_BRIDGE__) return;
            window.__SPOTI_UI_BRIDGE__ = true;
            window.dispatchCommand = function (cmd) {
            console.log('SPOTI_CMD:' + JSON.stringify(cmd));
        };
        })();
        "#;
        let _ = f.execute_java_script(Some(&CefString::from(bootstrap)), None, 0);
        }
    }

    fn on_load_error(
        &self,
        _browser: Option<&mut Browser>,
        _frame: Option<&mut Frame>,
        _error_code: Errorcode,
        _error_text: Option<&CefString>,
        _failed_url: Option<&CefString>,
    ) {}
}

pub struct RcImpl_SpotifyCefApp {
    inner: SpotifyCefApp,
    app_impl: SpotifyAppImpl,
}

impl RcImpl_SpotifyCefApp {
    pub fn new(app: SpotifyCefApp) -> Self {
        Self {
            inner: app,
            app_impl: SpotifyAppImpl,
        }
    }
}

impl ImplApp for RcImpl_SpotifyCefApp {
    fn on_before_command_line_processing(
        &self,
        process_type: Option<&CefString>,
        command_line: Option<&mut CommandLine>,
    ) {
        self.app_impl
        .on_before_command_line_processing(process_type, command_line);
    }
    fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
        self.app_impl.on_register_custom_schemes(registrar);
    }
    fn on_context_initialized(&self) {
        self.app_impl.on_context_initialized();
    }
    fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
        self.app_impl.browser_process_handler()
    }
}

mod log {
    pub fn debug(_msg: &str) {}
    pub fn warn(_msg: &str) {}
    pub fn error(_msg: &str) {}
    pub fn info(_msg: &str) {}
}
