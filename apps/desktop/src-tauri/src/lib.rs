//! Desktop app for iOS Evidence Vault (Tauri 2).
//!
//! All logic stays in the library crates (`vault-core`, `ios-backup`, `ingest-imessage`,
//! `ingest-docs`, `export-engine`); this crate holds the app state ([`Core`]), maps the UI's
//! shapes ([`types`]) and exposes thin commands ([`commands`]). [`Core`] does not depend on a
//! window, so the tests drive the whole flow by calling it directly.
//!
//! Security: one strict CSP with no remote origins, capabilities limited to the dialog's
//! `open`, the window title and events, no file-system or shell plugin exposed to the
//! webview, navigation pinned to the app's own pages, devtools only in debug builds, and
//! secrets wrapped in `SecretString` as they arrive. The only network use is the optional
//! assistant's model download and the speech files' download for voice notes, which she
//! starts herself ([`assistant`], [`transcription`]); case data never leaves.

pub mod assistant;
pub mod commands;
pub mod config;
pub mod core;
mod documents;
pub mod error;
mod export;
mod overnight;
/// The month pass's view of the recordings (tests: a FLAG on a turn of a person she named).
#[doc(hidden)]
pub use overnight::recording_texts;
mod power;
pub mod recordings;
mod review;
mod sources;
mod speed;
pub mod transcription;
pub mod types;
pub mod util;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub use crate::core::{APP_TITLE, Core, CoreOptions, DISCREET_TITLE, EventSink, NullSink};
pub use crate::error::{ApiError, ApiResult, ErrorCode};
pub use crate::export::{CSV_FILE, CUSTODY_FILE, DOCUMENTS_DIR, SUMS_FILE};
pub use crate::overnight::{
    AssistantPick, BATTERY_LOW_REASON, BUSY_OVERNIGHT, Engines, LOCK_NOTE, LOCKED_REASON,
    MODELS_DISK_LOW_REASON, PAUSED_REASON, RealEngines, STOPPED_REASON, SpeechModel, SpeechPick,
    TextModel,
};
pub use crate::power::KeepAwake;
pub use crate::sources::FULL_DISK_ACCESS_STEPS;

/// Label of the one window.
pub const MAIN_WINDOW: &str = "main";

/// How often the auto-lock is checked.
const IDLE_CHECK_EVERY: Duration = Duration::from_secs(5);

/// The window size the app asks for on a big screen (logical pixels).
const WINDOW_SIZE: (f64, f64) = (1200.0, 820.0);
/// The smallest window (fits a 1366x768 screen at 125% scaling with the taskbar).
const MIN_WINDOW_SIZE: (f64, f64) = (800.0, 520.0);
/// Under this much usable height (logical pixels) the window opens maximised: 1366x768 at
/// 100% and 1920x1080 at 125% or 150% all leave less than this above the taskbar.
const MAXIMISE_BELOW_HEIGHT: f64 = 900.0;
/// Room for the title bar (the size asked for is the inside of the window).
const TITLE_BAR: f64 = 40.0;

/// Set by "Close anyway": the close guard lets the window go.
static CLOSE_ANYWAY: AtomicBool = AtomicBool::new(false);

/// The window's size for a screen whose usable area (without the taskbar) is
/// `work_w` x `work_h` logical pixels: never bigger than 95% of it, and maximised when the
/// screen is short (so the bottom of every screen, with its main button, stays above the
/// taskbar).
pub fn window_size_for(work_w: f64, work_h: f64) -> ((f64, f64), bool) {
    let w = WINDOW_SIZE.0.min(work_w * 0.95).max(MIN_WINDOW_SIZE.0);
    let h = WINDOW_SIZE
        .1
        .min(work_h * 0.95 - TITLE_BAR)
        .max(MIN_WINDOW_SIZE.1);
    ((w, h), work_h < MAXIMISE_BELOW_HEIGHT)
}

/// "Keep it running" in the close guard: the window goes to the taskbar, the job goes on.
#[tauri::command]
fn window_minimize(window: tauri::WebviewWindow) {
    let _ = window.minimize();
}

/// "Close anyway" in the close guard: the app quits (the case locks, the job stops and picks
/// up again next time).
#[tauri::command]
fn app_close_anyway(app: tauri::AppHandle) {
    CLOSE_ANYWAY.store(true, Ordering::SeqCst);
    app.exit(0);
}

/// Sends core events to the window.
struct TauriSink {
    app: tauri::AppHandle,
}

impl EventSink for TauriSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        let _ = self.app.emit(event, payload);
    }

    fn set_title(&self, title: &str) {
        if let Some(window) = self.app.get_webview_window(MAIN_WINDOW) {
            let _ = window.set_title(title);
        }
    }
}

/// Only the app's own pages may load in the window (and the Vite dev server in debug builds).
fn allowed_navigation(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => true,
        "http" | "https" => {
            url.host_str() == Some("tauri.localhost")
                || (cfg!(debug_assertions)
                    && url.host_str() == Some("127.0.0.1")
                    && url.port() == Some(5174))
        }
        _ => false,
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let paths = app.path();
    let data_dir = paths.app_local_data_dir()?;
    // Windows: everything under %LOCALAPPDATA%\app.evidencevault.desktop, so nothing (not even
    // the recent case names in settings.json) roams with the user profile.
    let config_dir = if cfg!(windows) {
        data_dir.join("config")
    } else {
        paths.app_config_dir()?
    };
    let work_root = data_dir.join("work");
    let sink = Arc::new(TauriSink {
        app: app.handle().clone(),
    });
    let mut opts = CoreOptions::new(config_dir, work_root);
    // Model files sit beside the work folder, never inside it (that one is swept clean).
    opts.models_dir = data_dir.join("models");
    let core = Core::new(opts, sink)?;
    app.manage(Arc::clone(&core));

    // The window is made here, not in tauri.conf.json, so discreet mode's neutral title is
    // there from the first frame.
    // Sized to the screen she has: her laptop's usable height (1366x768, or 1920x1080 at 125%
    // to 150%) is less than the 820 px the app would like, and a window taller than the
    // screen hides its bottom (and the main button there) under the taskbar.
    let ((width, height), maximised) = match app.primary_monitor() {
        Ok(Some(m)) => {
            let scale = m.scale_factor().max(0.5);
            let area = m.work_area();
            window_size_for(
                f64::from(area.size.width) / scale,
                f64::from(area.size.height) / scale,
            )
        }
        _ => (WINDOW_SIZE, false),
    };
    WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title(core.window_title())
        .inner_size(width, height)
        .min_inner_size(MIN_WINDOW_SIZE.0, MIN_WINDOW_SIZE.1)
        .center()
        .maximized(maximised)
        .on_navigation(allowed_navigation)
        .build()?;

    let weak = Arc::downgrade(&core);
    std::thread::Builder::new()
        .name("evault-autolock".into())
        .spawn(move || {
            loop {
                std::thread::sleep(IDLE_CHECK_EVERY);
                match weak.upgrade() {
                    Some(core) => {
                        core.check_idle(Instant::now());
                    }
                    None => break,
                }
            }
        })?;
    Ok(())
}

/// Starts the app.
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(setup)
        // The close guard: while a long job runs (the overnight review above all), pressing X
        // or Alt+F4 asks first instead of quitting, because she was told she can leave it
        // running and go to bed. The window shows one card: Keep it running (minimise) or
        // Close anyway.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && !CLOSE_ANYWAY.load(Ordering::SeqCst)
                && let Some(core) = window.try_state::<Arc<Core>>()
                && let Some(message) = core.close_warning()
            {
                api.prevent_close();
                let _ = window.set_focus();
                let _ = window
                    .app_handle()
                    .emit("close-requested", serde_json::json!({ "message": message }));
            }
        })
        .invoke_handler(tauri::generate_handler![
            window_minimize,
            app_close_anyway,
            commands::path_skip_documents,
            commands::overnight_plan,
            commands::power_status,
            commands::overnight_start,
            commands::overnight_pause,
            commands::overnight_status,
            commands::speed_test_run,
            commands::review_get,
            commands::review_decide,
            commands::review_save_copy,
            commands::patterns_metrics,
            commands::app_state,
            commands::acknowledge_disclaimer,
            commands::settings_get,
            commands::settings_set,
            commands::activity,
            commands::vault_create,
            commands::vault_open,
            commands::vault_lock,
            commands::case_overview,
            commands::sources_discover,
            commands::source_open,
            commands::source_threads,
            commands::source_close,
            commands::import_start,
            commands::chat_export_preview,
            commands::chat_export_import,
            commands::documents_import,
            commands::job_cancel,
            commands::timeline,
            commands::message_context,
            commands::document_get,
            commands::people,
            commands::tags_list,
            commands::tags_for,
            commands::tag_add,
            commands::tag_remove,
            commands::note_add,
            commands::notes_for,
            commands::document_set_date,
            commands::export_preview,
            commands::export_run,
            commands::vault_verify,
            commands::case_wipe,
            commands::reveal_in_folder,
            commands::assistant_status,
            commands::assistant_acknowledge_notice,
            commands::assistant_disable,
            commands::assistant_download,
            commands::assistant_import_model,
            commands::assistant_remove_model,
            commands::assistant_set_active,
            commands::assistant_ask,
            transcription::transcribe_status,
            transcription::transcribe_enable,
            transcription::transcribe_download,
            transcription::transcribe_import_model,
            transcription::transcribe_remove_model,
            transcription::transcribe_run,
            transcription::transcript_get,
            recordings::recordings_list,
            recordings::recording_get,
            recordings::recording_set_time,
            recordings::speakers_pending,
            recordings::speaker_card,
            recordings::speaker_decide,
            recordings::source_recordings,
            recordings::recordings_add,
            recordings::recordings_listen,
            recordings::recording_playback,
            recordings::recording_audio,
            recordings::speaker_name_person,
            recordings::person_rename,
            recordings::person_remove,
        ])
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(e) => {
            eprintln!("Evidence Vault could not start: {e}");
            std::process::exit(1);
        }
    };
    app.run(|handle, event| {
        if let RunEvent::Exit = event
            && let Some(core) = handle.try_state::<Arc<Core>>()
        {
            // Lock the case and delete every decrypted work folder before the process ends.
            core.shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_stays_inside_the_app() {
        let ok = |s: &str| allowed_navigation(&tauri::Url::parse(s).expect("url"));
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/index.html"));
        assert!(!ok("https://example.com/"));
        assert!(!ok("file:///etc/passwd"));
        assert!(!ok("http://127.0.0.1:9999/"));
    }

    #[test]
    fn the_window_fits_her_screen() {
        // 1366x768 at 100%: about 728 px above the taskbar. Maximised, and never taller.
        let ((w, h), max) = window_size_for(1366.0, 728.0);
        assert!(max);
        assert!(h + TITLE_BAR <= 728.0 && w <= 1366.0, "{w}x{h}");
        // 1920x1080 at 150%: 1280x690 logical.
        let ((_, h), max) = window_size_for(1280.0, 690.0);
        assert!(max && h + TITLE_BAR <= 690.0);
        // 1920x1080 at 125%: 1536x826.
        let ((_, h), max) = window_size_for(1536.0, 826.0);
        assert!(max && h + TITLE_BAR <= 826.0);
        // A big screen gets the full size, not maximised.
        assert_eq!(window_size_for(2560.0, 1400.0), (WINDOW_SIZE, false));
    }
}
