//! App updates. DictaFlow looks for a newer version shortly after it starts and
//! every few hours. It never downloads or installs one without being asked, and the offer
//! never takes focus, because the user may be dictating into another app.

#[cfg(target_os = "macos")]
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use anyhow::anyhow;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{async_runtime, AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error as UpdateError, Update, UpdaterExt};

use crate::state::AppState;
use crate::{current_state, refresh_tray_menu, settings, show_update};

const FIRST_CHECK: Duration = Duration::from_secs(15);
const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
const INSTALL_FAILED: &str = if cfg!(target_os = "macos") {
    "The update could not be installed. DictaFlow must be in your Applications folder"
} else {
    "The update could not be installed"
};
/// Give up when the server sends nothing for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    #[default]
    Idle,
    Checking,
    /// The user asked, and this is the newest version.
    Current,
    Available {
        version: String,
        notes: String,
    },
    Downloading {
        version: String,
        percent: u8,
    },
    Installing {
        version: String,
    },
    Failed {
        message: String,
        /// The update can be tried again without a new check.
        can_install: bool,
    },
}

static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
/// The newest version found.
static FOUND: Mutex<Option<Update>> = Mutex::new(None);
/// The version the user was last shown, so each is offered once per run.
static OFFERED: Mutex<Option<String>> = Mutex::new(None);
/// A check or an install is running.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The user is waiting for a check's answer, perhaps one that was already running.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Clears `BUSY` however the work ends.
struct Working;

impl Working {
    fn begin() -> Option<Self> {
        (!BUSY.swap(true, Ordering::SeqCst)).then_some(Self)
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

#[cfg(target_os = "macos")]
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let bundle = exe.ancestors().nth(3)?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

/// What an update replaces and then opens. None under `cargo run`.
#[cfg(target_os = "macos")]
fn installed_app() -> Option<PathBuf> {
    bundle_of(&std::env::current_exe().ok()?)
}

/// Only the AppImage can replace itself. It sets this variable.
#[cfg(target_os = "linux")]
fn installed_app() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from)
}

/// Not under `cargo run`, which has no app to replace, nor in the App Store build, which
/// Apple updates.
#[cfg(unix)]
pub fn supported() -> bool {
    installed_app().is_some() && crate::login_item::launch_at_login_supported()
}

/// Only where the installer put it, next to its uninstaller.
#[cfg(windows)]
pub fn supported() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").exists())
}

pub fn status() -> Status {
    STATUS.lock().clone()
}

/// The menu item for a status.
pub fn menu_label(status: &Status) -> String {
    match status {
        Status::Available { version, .. } => format!("Install Update ({version})…"),
        Status::Downloading { .. } | Status::Installing { .. } => "Updating…".into(),
        _ => "Check for Updates…".into(),
    }
}

fn set_status(app: &AppHandle, status: Status) {
    let label = menu_label(&status);
    let previous = std::mem::replace(&mut *STATUS.lock(), status.clone());
    let _ = app.emit_to("update", "update_status", status);
    if menu_label(&previous) != label {
        if let Err(e) = refresh_tray_menu(app) {
            tracing::warn!("could not refresh tray menu: {:?}", e);
        }
    }
}

/// Start the timed checks.
pub fn start(app: AppHandle) {
    if !supported() {
        return;
    }
    thread::spawn(move || {
        thread::sleep(FIRST_CHECK);
        loop {
            if settings::Settings::load().checks_for_updates() {
                check(&app, false);
            }
            thread::sleep(CHECK_EVERY);
        }
    });
}

/// The menu item: show what was found, or look now and say what comes of it.
pub fn open(app: &AppHandle) {
    if let Err(e) = show_update(app, true) {
        tracing::error!("update window: {:?}", e);
    }
    if !matches!(status(), Status::Available { .. }) {
        check_now(app.clone());
    }
}

pub fn check_now(app: AppHandle) {
    thread::spawn(move || check(&app, true));
}

/// `asked`: the user is waiting for the answer. A timed check only speaks up when there
/// is something new.
fn check(app: &AppHandle, asked: bool) {
    if asked {
        ASKED.store(true, Ordering::SeqCst);
    }
    let Some(working) = Working::begin() else {
        return;
    };
    if asked {
        set_status(app, Status::Checking);
    }
    let found = find(app);
    drop(working);
    let asked = ASKED.swap(false, Ordering::SeqCst);
    match found {
        Ok(Some(update)) => {
            let version = update.version.clone();
            tracing::info!("update available: {version}");
            let notes = update.body.clone().unwrap_or_default();
            *FOUND.lock() = Some(update);
            set_status(
                app,
                Status::Available {
                    version: version.clone(),
                    notes,
                },
            );
            let offered = OFFERED.lock().replace(version.clone());
            if !asked && offered != Some(version) {
                wait_until_idle(app);
                if let Err(e) = show_update(app, false) {
                    tracing::error!("update window: {:?}", e);
                }
            }
        }
        Ok(None) => {
            *FOUND.lock() = None;
            let status = if asked { Status::Current } else { Status::Idle };
            set_status(app, status);
        }
        Err(e) => {
            tracing::warn!("update check failed: {:?}", e);
            if asked {
                set_status(
                    app,
                    Status::Failed {
                        message: check_error_message(&e).into(),
                        can_install: false,
                    },
                );
            }
        }
    }
}

fn check_error_message(error: &UpdateError) -> &'static str {
    let unreachable = match error {
        // Reqwest also reports invalid JSON, which a better connection won't fix.
        UpdateError::Reqwest(e) => e.is_connect() || e.is_timeout() || e.is_request(),
        UpdateError::Network(_) => true,
        _ => false,
    };
    if unreachable {
        "Check your internet connection and try again."
    } else {
        "Update information is unavailable. Try again later."
    }
}

fn find(app: &AppHandle) -> tauri_plugin_updater::Result<Option<Update>> {
    let updater = app
        .updater_builder()
        .configure_client(|client| client.read_timeout(STALL_TIMEOUT))
        .timeout(STALL_TIMEOUT)
        .build()?;
    let update = async_runtime::block_on(updater.check())?;
    Ok(update.map(|mut update| {
        // That limit covers a whole request, which is too short for a slow download.
        update.timeout = None;
        update
    }))
}

/// Download, check the signature, replace the app and start the new one.
pub fn install(app: AppHandle) {
    thread::spawn(move || {
        let Some(_working) = Working::begin() else {
            return;
        };
        let Some(update) = FOUND.lock().clone() else {
            return;
        };
        if let Err(e) = install_and_restart(&app, &update) {
            tracing::error!("update to {} failed: {:?}", update.version, e);
            set_status(
                &app,
                Status::Failed {
                    message: format!("{e:#}."),
                    can_install: true,
                },
            );
        }
    });
}

fn install_and_restart(app: &AppHandle, update: &Update) -> Result<()> {
    let version = update.version.clone();
    let downloading = |percent| Status::Downloading {
        version: version.clone(),
        percent,
    };
    set_status(app, downloading(0));
    let mut done = 0;
    let mut shown = 0;
    let download = update.download(
        |bytes, total| {
            done += bytes as u64;
            let percent = percent_of(done, total);
            if percent != shown {
                shown = percent;
                set_status(app, downloading(percent));
            }
        },
        || {},
    );
    let package =
        async_runtime::block_on(download).context("The update could not be downloaded")?;

    wait_until_idle(app);
    set_status(app, Status::Installing { version });
    // On Windows this starts the installer and quits; the installer opens the new version.
    update.install(package).context(INSTALL_FAILED)?;
    tracing::info!("updated to {}; restarting", update.version);
    wait_until_idle(app);
    restart(app)
}

fn percent_of(done: u64, total: Option<u64>) -> u8 {
    match total {
        Some(total) if total > 0 => (done.saturating_mul(100) / total).min(100) as u8,
        _ => 0,
    }
}

/// Never interrupt a dictation.
fn wait_until_idle(app: &AppHandle) {
    while current_state(app) != AppState::Idle {
        thread::sleep(Duration::from_millis(500));
    }
}

/// Open the new version once this one has quit, because only one copy may run. Tauri's
/// own restart starts it too early for that, and is skipped by `exit_without_cxx_cleanup`.
#[cfg(unix)]
fn restart(app: &AppHandle) -> Result<()> {
    let installed = installed_app().ok_or_else(|| anyhow!("no installed app"))?;
    const WAIT_THEN_OPEN: &str = r#"
        for _ in $(seq 100); do kill -0 "$1" 2>/dev/null || break; sleep 0.1; done
        shift; exec "$@""#;
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", WAIT_THEN_OPEN, "sh"])
        .arg(std::process::id().to_string());
    if cfg!(target_os = "macos") {
        command.arg("/usr/bin/open");
    }
    command
        .arg(installed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("The update is installed. Quit and reopen DictaFlow to use it")?;
    app.exit(0);
    Ok(())
}

/// Not reached: the installer has already closed this copy.
#[cfg(windows)]
fn restart(app: &AppHandle) -> Result<()> {
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub fn get_update_status() -> Status {
    status()
}

#[tauri::command]
pub fn check_for_updates(app: AppHandle) {
    check_now(app);
}

#[tauri::command]
pub fn install_update(app: AppHandle) {
    install(app);
}

#[tauri::command]
pub fn close_update(app: AppHandle) {
    if let Some(window) = app.get_webview_window("update") {
        let _ = window.close();
    }
}

/// None when this build doesn't update itself.
#[tauri::command]
pub fn get_update_checks() -> Option<bool> {
    supported().then(|| settings::Settings::load().checks_for_updates())
}

#[tauri::command]
pub fn set_update_checks(enabled: bool) -> Result<bool, String> {
    settings::Settings::update(|s| s.check_for_updates = Some(enabled))
        .map_err(|e| format!("could not save update checks: {e}"))?;
    tracing::info!("update checks set to {enabled}");
    Ok(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_errors_suggest_when_to_retry_without_exposing_details() {
        assert_eq!(
            check_error_message(&UpdateError::Network("connection failed".into())),
            "Check your internet connection and try again."
        );
        let invalid_release =
            serde_json::from_str::<tauri_plugin_updater::RemoteRelease>("{}").unwrap_err();
        for error in [
            UpdateError::ReleaseNotFound,
            UpdateError::Serialization(invalid_release),
            UpdateError::TargetNotFound("darwin".into()),
        ] {
            assert_eq!(
                check_error_message(&error),
                "Update information is unavailable. Try again later."
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn finds_the_app_only_when_bundled() {
        assert_eq!(
            bundle_of(Path::new(
                "/Applications/DictaFlow.app/Contents/MacOS/dictaflow"
            )),
            Some(PathBuf::from("/Applications/DictaFlow.app"))
        );
        assert_eq!(bundle_of(Path::new("/src/target/debug/dictaflow")), None);
        assert_eq!(bundle_of(Path::new("dictaflow")), None);
    }

    #[test]
    fn percent_never_passes_100_or_divides_by_zero() {
        assert_eq!(percent_of(5, Some(10)), 50);
        assert_eq!(percent_of(20, Some(10)), 100);
        assert_eq!(percent_of(5, Some(0)), 0);
        assert_eq!(percent_of(5, None), 0);
    }

    #[test]
    fn the_menu_names_the_version_it_would_install() {
        let available = Status::Available {
            version: "1.2.3".into(),
            notes: String::new(),
        };
        assert_eq!(menu_label(&available), "Install Update (1.2.3)…");
        assert_eq!(menu_label(&Status::Current), "Check for Updates…");
    }

    #[test]
    fn the_page_gets_the_state_as_a_field() {
        let json = serde_json::to_value(Status::Downloading {
            version: "1.2.3".into(),
            percent: 40,
        });
        assert_eq!(
            json.unwrap(),
            serde_json::json!({"state": "downloading", "version": "1.2.3", "percent": 40})
        );
    }
}
