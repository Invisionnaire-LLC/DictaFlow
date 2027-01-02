//! The local speech models: which one is chosen, downloading it, and putting it to use.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::asr::Transcriber;
use crate::settings::Settings;
use crate::{emit_hud, AppContext};

/// Pinned to a commit, so the files behind it can't change under us.
const DOWNLOAD_FOLDER: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1";
/// Give up when the server sends nothing for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Serialize)]
pub struct SpeechModel {
    /// Also how the choice is saved in the settings.
    pub file: &'static str,
    pub name: &'static str,
    size: &'static str,
    #[serde(skip)]
    bytes: u64,
    /// Checked while downloading only; hashing the file on every launch would be too slow.
    #[serde(skip)]
    sha256: &'static str,
}

/// The first one is the default. Both are Whisper large-v3-turbo.
static MODELS: [SpeechModel; 2] = [
    SpeechModel {
        file: "ggml-large-v3-turbo-q8_0.bin",
        name: "Compact",
        size: "874 MB",
        bytes: 874_188_075,
        sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1",
    },
    SpeechModel {
        file: "ggml-large-v3-turbo.bin",
        name: "Full size",
        size: "1.6 GB",
        bytes: 1_624_555_275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    },
];

/// True while a thread downloads or loads a model, so only one ever does.
static BUSY: AtomicBool = AtomicBool::new(false);
static PROGRESS: Mutex<Progress> = Mutex::new(Progress::Idle);

/// How getting the chosen model is going.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Progress {
    Idle,
    Downloading { percent: u64 },
    Failed { message: String },
}

/// What Settings shows. It gets a new one with every change, as the `speech_model` event.
#[derive(Clone, Serialize)]
pub struct Status {
    models: &'static [SpeechModel],
    chosen: &'static str,
    /// None until one is loaded, and always with Groq or OpenAI.
    in_use: Option<&'static str>,
    progress: Progress,
}

impl SpeechModel {
    pub fn path(&self) -> Result<PathBuf> {
        let dir = crate::fs_util::app_dir()
            .ok_or_else(|| anyhow!("no app data dir"))?
            .join("models");
        fs::create_dir_all(&dir).ok();
        Ok(dir.join(self.file))
    }

    fn is_downloaded(&self) -> bool {
        self.path()
            .and_then(|path| Ok(fs::metadata(path)?.len()))
            .is_ok_and(|len| len == self.bytes)
    }

    /// `progress` gets the bytes so far, and returns false to stop.
    fn download(&self, progress: impl FnMut(u64) -> bool) -> Result<()> {
        let path = self.path()?;
        if path.exists() {
            tracing::warn!("removing damaged speech model at {}", path.display());
            let _ = fs::remove_file(&path);
        }
        tracing::info!("downloading speech model to {}", path.display());
        let url = format!("{DOWNLOAD_FOLDER}/{}", self.file);
        let partial = path.with_extension("bin.tmp");
        let result = fetch_verified(
            &url,
            &partial,
            self.bytes,
            self.sha256,
            STALL_TIMEOUT,
            progress,
        )
        .and_then(|()| Ok(fs::rename(&partial, &path)?));
        if result.is_err() {
            let _ = fs::remove_file(&partial);
        }
        result
    }
}

/// The saved choice, or the default if there is none or this version doesn't know it.
fn find(saved: Option<&str>) -> &'static SpeechModel {
    MODELS
        .iter()
        .find(|model| Some(model.file) == saved)
        .unwrap_or(&MODELS[0])
}

/// The models that are on this computer.
pub fn downloaded() -> impl Iterator<Item = &'static SpeechModel> {
    MODELS.iter().filter(|model| model.is_downloaded())
}

fn chosen() -> &'static SpeechModel {
    find(Settings::load().speech_model.as_deref())
}

fn in_use(app: &AppHandle) -> Option<&'static SpeechModel> {
    let asr = app.state::<AppContext>().asr.lock().clone();
    asr.map(|transcriber| transcriber.model)
}

fn uses_cloud(app: &AppHandle) -> bool {
    app.state::<AppContext>().cloud.read().is_cloud()
}

fn status(app: &AppHandle) -> Status {
    Status {
        models: &MODELS,
        chosen: chosen().file,
        in_use: in_use(app).map(|model| model.file),
        progress: if uses_cloud(app) {
            Progress::Idle
        } else {
            PROGRESS.lock().clone()
        },
    }
}

fn set_progress(app: &AppHandle, progress: Progress) {
    *PROGRESS.lock() = progress;
    let _ = app.emit_to("settings", "speech_model", status(app));
}

/// Puts the chosen model to use, downloading it first if needed. Returns at once when another
/// thread is already at it: that one looks at the choice again before it ends.
pub fn load_chosen(app: &AppHandle) {
    while !BUSY.swap(true, Ordering::SeqCst) {
        let model = chosen();
        let progress = match switch_to(app, model) {
            // Not an error if the user chose another one meanwhile. The next round gets that.
            Err(e) if chosen() == model => {
                tracing::error!("speech model {}: {e:?}", model.file);
                Progress::Failed {
                    message: e.to_string(),
                }
            }
            _ => Progress::Idle,
        };
        set_progress(app, progress);
        BUSY.store(false, Ordering::SeqCst);
        if chosen() == model {
            return;
        }
    }
}

fn switch_to(app: &AppHandle, model: &'static SpeechModel) -> Result<()> {
    if in_use(app) == Some(model) {
        return Ok(());
    }
    if !model.is_downloaded() {
        // Until it is here, dictate with one that already is.
        if in_use(app).is_none() {
            if let Some(other) = downloaded().next() {
                if let Err(e) = load(app, other) {
                    tracing::warn!("speech model {}: {e:?}", other.file);
                }
            }
        }
        download(app, model)?;
        if uses_cloud(app) {
            return Ok(()); // the user switched meanwhile
        }
    }
    load(app, model)
}

fn download(app: &AppHandle, model: &'static SpeechModel) -> Result<()> {
    // The pill only shows it when dictation has to wait for it.
    let on_pill = in_use(app).is_none();
    let mut shown = None;
    let mut show = |percent| {
        if shown != Some(percent) {
            shown = Some(percent);
            tracing::info!("speech model download: {percent}%");
            set_progress(app, Progress::Downloading { percent });
            if on_pill {
                emit_hud(app, "model_download_progress", percent);
            }
        }
    };
    show(0);
    let result = model.download(|bytes| {
        show(bytes * 100 / model.bytes);
        chosen() == model
    });
    if on_pill {
        match &result {
            Ok(()) => emit_hud(app, "model_download_complete", ()),
            Err(_) if chosen() != model => emit_hud(app, "model_download_progress", 0),
            Err(_) => emit_hud(app, "model_download_failed", ()),
        }
    }
    result.map_err(|e| {
        let message = format!("Download failed: {e}");
        e.context(message)
    })
}

/// Reads `model` into memory and dictates with it from now on.
fn load(app: &AppHandle, model: &'static SpeechModel) -> Result<()> {
    let transcriber = Transcriber::new(model).context("The speech model could not be loaded")?;
    let transcriber = Arc::new(transcriber);
    *app.state::<AppContext>().asr.lock() = Some(transcriber.clone());
    tracing::info!("whisper model {} loaded; prewarming", model.file);
    thread::spawn(move || match transcriber.prewarm() {
        Ok(()) => tracing::info!("whisper prewarm complete"),
        Err(e) => tracing::warn!("whisper prewarm failed: {:?}", e),
    });
    Ok(())
}

#[tauri::command]
pub fn get_speech_model(app: AppHandle) -> Status {
    status(&app)
}

#[tauri::command]
pub fn set_speech_model(app: AppHandle, file: String) -> Result<Status, String> {
    if !MODELS.iter().any(|model| model.file == file) {
        return Err(format!("unknown speech model: {file}"));
    }
    tracing::info!("speech model set to {file}");
    Settings::update(|s| s.speech_model = Some(file))
        .map_err(|e| format!("could not save the speech model: {e}"))?;
    if !uses_cloud(&app) {
        retry_model_download(app.clone());
    }
    Ok(status(&app))
}

/// Start getting the chosen model again after it failed.
#[tauri::command]
pub fn retry_model_download(app: AppHandle) {
    thread::spawn(move || load_chosen(&app));
}

/// Download `url` to `path`, hashing the bytes as they arrive. The caller deletes
/// the file on error.
fn fetch_verified(
    url: &str,
    path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
    stall_timeout: Duration,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<()> {
    // reqwest's blocking client restarts this timeout on every body read, so it
    // limits silence, not the length of the download.
    let client = reqwest::blocking::Client::builder()
        .timeout(stall_timeout)
        .build()?;
    let mut resp = client
        .get(url)
        .send()
        .context("could not reach the download server")?;
    if !resp.status().is_success() {
        return Err(anyhow!("download http status {}", resp.status()));
    }

    let mut file = fs::File::create(path)?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut buf = [0u8; 1 << 16];
    loop {
        let n = std::io::Read::read(&mut resp, &mut buf)
            .context("the connection stalled or was lost")?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if !progress(downloaded) {
            return Err(anyhow!("stopped"));
        }
    }
    file.flush()?;
    drop(file);

    if downloaded != expected_bytes {
        return Err(anyhow!(
            "download incomplete: got {} bytes, expected {}",
            downloaded,
            expected_bytes
        ));
    }

    let sha256 = format!("{:x}", hasher.finalize());
    if sha256 != expected_sha256 {
        return Err(anyhow!(
            "the downloaded file is not the expected model (SHA-256 {sha256})"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_known_choice_the_compact_model_is_used() {
        assert_eq!(find(None).name, "Compact");
        assert_eq!(find(Some("ggml-gone.bin")).name, "Compact");
        assert_eq!(find(Some("ggml-large-v3-turbo.bin")).name, "Full size");
    }

    #[test]
    fn a_partial_file_does_not_count_as_downloaded() {
        let model = SpeechModel {
            file: "test-model.bin",
            name: "",
            size: "",
            bytes: 5,
            sha256: "",
        };
        assert!(!model.is_downloaded());
        fs::write(model.path().unwrap(), "hell").unwrap();
        assert!(!model.is_downloaded());
        fs::write(model.path().unwrap(), "hello").unwrap();
        assert!(model.is_downloaded());
    }

    /// Serve "hello world" once over HTTP, in three parts `pause` apart, and fetch it.
    fn fetch_hello(
        name: &str,
        sha256: &str,
        pause: Duration,
        stall: Duration,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Vec<u8>> {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let _ = conn.read(&mut [0u8; 1024]);
            let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\nhello");
            for part in [" wo", "rld"] {
                std::thread::sleep(pause);
                let _ = conn.write_all(part.as_bytes());
            }
        });
        let path = std::env::temp_dir().join(format!("df-fetch-{name}-{}", std::process::id()));
        let result = fetch_verified(&url, &path, 11, sha256, stall, progress);
        let bytes = fs::read(&path);
        let _ = fs::remove_file(&path);
        result?;
        Ok(bytes?)
    }

    const HELLO_SHA256: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";

    #[test]
    fn download_accepts_only_the_expected_hash() {
        let (pause, stall) = (Duration::ZERO, Duration::from_secs(10));
        let good = fetch_hello("good", HELLO_SHA256, pause, stall, |_| true);
        assert_eq!(good.unwrap(), b"hello world");
        let bad = fetch_hello("bad", MODELS[0].sha256, pause, stall, |_| true);
        assert!(bad.unwrap_err().to_string().contains("SHA-256"));
    }

    #[test]
    fn download_timeout_limits_silence_not_total_time() {
        let pause = Duration::from_millis(600);
        // 1.2 s in total, but never silent for 1 s.
        let second = Duration::from_secs(1);
        assert!(fetch_hello("slow", HELLO_SHA256, pause, second, |_| true).is_ok());
        let short = Duration::from_millis(200);
        let stalled = fetch_hello("stalled", HELLO_SHA256, pause, short, |_| true);
        assert!(stalled.unwrap_err().to_string().contains("stalled"));
    }

    #[test]
    fn a_download_can_be_stopped() {
        let (pause, stall) = (Duration::from_millis(100), Duration::from_secs(10));
        let mut seen = 0;
        let stopped = fetch_hello("stopped", HELLO_SHA256, pause, stall, |bytes| {
            seen = bytes;
            false
        });
        assert!(stopped.is_err());
        assert_eq!(seen, 5);
    }
}
