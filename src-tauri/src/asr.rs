//! Local transcription with whisper.cpp (via `whisper-rs`), plus model download
//! and the custom-vocabulary prompt. Building needs CMake and libclang.

use std::ffi::c_void;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::settings::LanguageMode;

pub const MODEL_FILENAME: &str = "ggml-large-v3-turbo.bin";
/// Pinned to a commit, so the file behind the URL can't change under us.
pub const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin";
pub const EXPECTED_BYTES: u64 = 1_624_555_275;
/// Checked while downloading only; hashing 1.5 GB on every launch would be too slow.
const MODEL_SHA256: &str = "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69";
/// Give up when the server sends nothing for this long.
const DOWNLOAD_STALL_TIMEOUT: Duration = Duration::from_secs(30);

pub const VOCAB_FILENAME: &str = "vocabulary.txt";

/// Encoder window for preview passes (the full one is 1500, for 30 s of audio).
/// 512 covers about 10 s, plenty for the 2 s tail, and is far faster. 256 got
/// words wrong.
const PREVIEW_AUDIO_CTX: i32 = 512;

/// A finished live-preview pass.
pub struct Preview {
    pub text: String,
    /// Set only when Whisper had to detect the language itself.
    pub detected_language: Option<&'static str>,
}

/// The languages detected by the preview passes of one recording. Passes with no
/// usable text (noise, silence) are not added.
#[derive(Default)]
pub struct PreviewLanguages {
    first: Option<&'static str>,
    count: u32,
    mixed: bool,
}

impl PreviewLanguages {
    pub fn add(&mut self, language: &'static str) {
        self.mixed |= *self.first.get_or_insert(language) != language;
        self.count += 1;
    }

    /// The language, if at least two passes detected one and none disagreed.
    pub fn agreed(&self) -> Option<&'static str> {
        self.first.filter(|_| self.count >= 2 && !self.mixed)
    }
}

pub struct Transcriber {
    ctx: Mutex<WhisperContext>,
}

impl Transcriber {
    pub fn new(model_path: &Path) -> Result<Self> {
        let mut params = WhisperContextParameters::default();
        params.use_gpu(true).flash_attn(true);
        tracing::info!(
            "whisper context: use_gpu={}, gpu_device={}, flash_attn={}",
            params.use_gpu,
            params.gpu_device,
            params.flash_attn
        );
        let ctx = WhisperContext::new_with_params(
            model_path
                .to_str()
                .ok_or_else(|| anyhow!("model path not utf-8"))?,
            params,
        )
        .context("whisper context init")?;
        Ok(Transcriber {
            ctx: Mutex::new(ctx),
        })
    }

    /// Run one pass on silence so the first real dictation doesn't pay GPU setup.
    pub fn prewarm(&self) -> Result<()> {
        let silent = vec![0.0_f32; 16_000];
        // Silence transcribes to nothing; that's success here, not an error.
        self.transcribe_inner(&silent, false, None, LanguageMode::Auto, None)
            .map(|_| ())
    }

    /// Empty when nothing intelligible was said (the caller skips the paste).
    /// `known_language` saves the detection pass when `lang` doesn't force a language.
    pub fn transcribe(
        &self,
        samples: &[f32],
        lang: LanguageMode,
        known_language: Option<&'static str>,
    ) -> Result<String> {
        Ok(self
            .transcribe_inner(samples, true, None, lang, known_language)?
            .map(|pass| pass.text)
            .unwrap_or_default())
    }

    /// Live preview pass — only the most recent audio tail to keep latency bounded.
    /// Setting `cancel` aborts the pass mid-decode, so the final transcription
    /// never waits behind a stale preview.
    pub fn transcribe_partial(
        &self,
        samples: &[f32],
        lang: LanguageMode,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<Preview>> {
        const MAX_PARTIAL_SAMPLES: usize = 16_000 * 2;
        const MIN_PARTIAL_SAMPLES: usize = 16_000 * 3 / 10;
        let tail = if samples.len() > MAX_PARTIAL_SAMPLES {
            &samples[samples.len() - MAX_PARTIAL_SAMPLES..]
        } else {
            samples
        };
        if tail.len() < MIN_PARTIAL_SAMPLES {
            return Ok(None);
        }
        if !tail_has_speech(tail) {
            return Ok(None);
        }
        self.transcribe_inner(tail, false, Some(cancel.clone()), lang, None)
    }

    /// `preview_cancel` is `Some` for live-preview passes (abortable, tuned for
    /// short tails) and `None` for final/prewarm passes.
    fn transcribe_inner(
        &self,
        samples: &[f32],
        log_result: bool,
        preview_cancel: Option<Arc<AtomicBool>>,
        lang: LanguageMode,
        known_language: Option<&'static str>,
    ) -> Result<Option<Preview>> {
        let live_preview = preview_cancel.is_some();
        let start = std::time::Instant::now();
        let audio_secs = samples.len() as f32 / 16_000.0;
        let ctx = self.ctx.lock();
        let mut state = ctx.create_state().context("whisper state")?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(num_cpus());
        params.set_translate(lang.translate_to_english());
        let language = lang.whisper_language().or(known_language);
        params.set_language(language);
        params.set_suppress_blank(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_no_context(true);
        params.set_temperature(0.0);
        if let Some(cancel) = preview_cancel.as_ref() {
            // whisper-rs 0.16's `set_abort_callback_safe` casts its boxed closure to the
            // wrong type, so register a plain trampoline over the flag instead. The
            // `Arc` in `preview_cancel` outlives `state.full` below.
            unsafe {
                params.set_abort_callback(Some(abort_when_set));
                params.set_abort_callback_user_data(Arc::as_ptr(cancel) as *mut c_void);
            }
            // Language detection, when needed, still uses the full window: whisper.cpp
            // runs it before applying this.
            params.set_audio_ctx(PREVIEW_AUDIO_CTX);
            params.set_single_segment(true);
            params.set_suppress_nst(true);
            params.set_entropy_thold(2.2);
            params.set_logprob_thold(-1.0);
            // Vocabulary prompt helps final transcription but can leak into live preview.
        } else {
            params.set_single_segment(false);
            // `prompt` must outlive `state.full` below; whisper-rs copies it internally.
            let prompt = initial_prompt();
            if !prompt.is_empty() {
                params.set_initial_prompt(&prompt);
            }
        }

        state.full(params, samples).context("whisper full")?;
        let detected_language = match language {
            Some(_) => None,
            None => whisper_rs::get_lang_str(state.full_lang_id_from_state()),
        };

        let n_segments = state.full_n_segments();
        let mut out = String::new();
        for i in 0..n_segments {
            let seg = state
                .get_segment(i)
                .ok_or_else(|| anyhow!("segment {} missing", i))?;
            if live_preview && !segment_is_reliable(&seg) {
                tracing::debug!(
                    "partial segment rejected: no_speech={:.2}, avg_prob={:.2}",
                    seg.no_speech_probability(),
                    segment_avg_token_probability(&seg)
                );
                continue;
            }
            let text = seg.to_str().context("segment text")?;
            out.push_str(text);
        }
        let elapsed = start.elapsed();
        let rtf = if elapsed.as_secs_f32() > 0.0 {
            audio_secs / elapsed.as_secs_f32()
        } else {
            0.0
        };
        let trimmed = out.trim().to_string();
        if live_preview && (trimmed.is_empty() || looks_like_partial_hallucination(&trimmed)) {
            return Ok(None);
        }
        if log_result {
            tracing::info!(
                "transcribed {:.2}s audio in {}ms (rtf={:.2}x)",
                audio_secs,
                elapsed.as_millis(),
                rtf
            );
        } else {
            tracing::debug!(
                "partial transcribed {:.2}s audio in {}ms",
                audio_secs,
                elapsed.as_millis()
            );
        }
        Ok(if trimmed.is_empty() {
            None
        } else {
            Some(Preview {
                text: trimmed,
                detected_language,
            })
        })
    }
}

/// whisper.cpp abort hook; `flag` points at the preview's `AtomicBool` cancel flag.
unsafe extern "C" fn abort_when_set(flag: *mut c_void) -> bool {
    (*(flag as *const AtomicBool)).load(Ordering::Relaxed)
}

const PARTIAL_MIN_RMS: f32 = 0.008;
const PARTIAL_TAIL_RMS_SECS: f32 = 0.35;
const PARTIAL_MAX_NO_SPEECH: f32 = 0.72;
const PARTIAL_MIN_AVG_TOKEN_PROB: f32 = 0.28;

pub fn tail_has_speech(samples: &[f32]) -> bool {
    let tail_samples = (16_000.0 * PARTIAL_TAIL_RMS_SECS) as usize;
    let start = samples.len().saturating_sub(tail_samples);
    crate::audio::rms(&samples[start..]) >= PARTIAL_MIN_RMS
}

fn segment_avg_token_probability(seg: &whisper_rs::WhisperSegment<'_>) -> f32 {
    let n = seg.n_tokens();
    if n == 0 {
        return 0.0;
    }
    let sum: f32 = (0..n)
        .filter_map(|i| seg.get_token(i).map(|token| token.token_probability()))
        .sum();
    sum / n as f32
}

fn segment_is_reliable(seg: &whisper_rs::WhisperSegment<'_>) -> bool {
    seg.no_speech_probability() <= PARTIAL_MAX_NO_SPEECH
        && segment_avg_token_probability(seg) >= PARTIAL_MIN_AVG_TOKEN_PROB
}

fn looks_like_partial_hallucination(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const PHRASES: &[&str] = &[
        "thank you for watching",
        "thanks for watching",
        "please subscribe",
        "subtitles by",
        "subtitle by",
        "amara.org",
        "audible.com",
        "copyright",
        "all rights reserved",
        "[music]",
        "(music)",
        "♪",
        "www.",
        ".com",
        "mbc news",
        "breaking news",
    ];
    PHRASES.iter().any(|phrase| lower.contains(phrase))
}

fn num_cpus() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as i32)
        .unwrap_or(4)
        .min(8)
}

pub fn model_path() -> Result<PathBuf> {
    let dir = crate::fs_util::app_dir()
        .ok_or_else(|| anyhow!("no app data dir"))?
        .join("models");
    fs::create_dir_all(&dir).ok();
    Ok(dir.join(MODEL_FILENAME))
}

fn vocabulary_path() -> Option<PathBuf> {
    Some(crate::fs_util::app_dir()?.join(VOCAB_FILENAME))
}

/// User-editable custom words/names (comma-separated) that bias transcription.
pub fn read_vocabulary() -> String {
    vocabulary_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// Persist the custom vocabulary. Applied fresh on the next transcription.
pub fn write_vocabulary(text: &str) -> Result<()> {
    let path = vocabulary_path().ok_or_else(|| anyhow!("no vocabulary path"))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    crate::fs_util::write_atomic(&path, text.trim()).context("write vocabulary")
}

/// The Whisper initial prompt: learned words, custom vocabulary and dictionary terms.
/// Read fresh each call so edits apply without restarting the app.
pub fn initial_prompt() -> String {
    let mut parts: Vec<String> = Vec::new();
    let vocab = read_vocabulary();
    if !vocab.is_empty() {
        parts.push(vocab);
    }
    let dict = crate::dictionary::whisper_prompt();
    if !dict.is_empty() {
        parts.push(dict);
    }
    // First, because Whisper drops the start of a prompt that is too long.
    let prompt = parts.join(" ");
    let learned = crate::dictionary::learned_prompt(&prompt);
    match (learned.is_empty(), prompt.is_empty()) {
        (true, _) => prompt,
        (_, true) => learned,
        _ => format!("{learned}, {prompt}"),
    }
}

pub fn is_model_downloaded() -> bool {
    model_path()
        .ok()
        .filter(|path| path.exists())
        .is_some_and(|path| validate_model_file(&path).is_ok())
}

pub fn validate_model_file(path: &Path) -> Result<()> {
    let len = fs::metadata(path)
        .with_context(|| format!("stat {}", path.display()))?
        .len();
    if len != EXPECTED_BYTES {
        return Err(anyhow!(
            "model size mismatch at {}: got {} bytes, expected {}",
            path.display(),
            len,
            EXPECTED_BYTES
        ));
    }
    Ok(())
}

pub fn download_model<F: FnMut(u64, u64)>(progress: F) -> Result<PathBuf> {
    let dest = model_path()?;
    if is_model_downloaded() {
        return Ok(dest);
    }
    if dest.exists() {
        tracing::warn!(
            "removing invalid whisper model at {} before re-download",
            dest.display()
        );
        let _ = fs::remove_file(&dest);
    }
    let tmp = dest.with_extension("bin.tmp");
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }

    tracing::info!("downloading whisper model to {}", dest.display());
    let fetched = fetch_verified(
        MODEL_URL,
        &tmp,
        EXPECTED_BYTES,
        MODEL_SHA256,
        DOWNLOAD_STALL_TIMEOUT,
        progress,
    );
    if let Err(e) = fetched {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    validate_model_file(&tmp)?;
    fs::rename(&tmp, &dest)?;
    tracing::info!("whisper model ready: {} bytes", EXPECTED_BYTES);
    Ok(dest)
}

/// Download `url` to `path`, hashing the bytes as they arrive. The caller deletes
/// the file on error.
fn fetch_verified<F: FnMut(u64, u64)>(
    url: &str,
    path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
    stall_timeout: Duration,
    mut progress: F,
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
    let total = resp.content_length().unwrap_or(expected_bytes);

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
        progress(downloaded, total);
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
    if total != expected_bytes {
        tracing::warn!(
            "content-length was {} but expected {}; downloaded bytes matched expected size",
            total,
            expected_bytes
        );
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
    fn abort_hook_reads_the_cancel_flag() {
        let flag = Arc::new(AtomicBool::new(false));
        let ptr = Arc::as_ptr(&flag) as *mut c_void;
        assert!(!unsafe { abort_when_set(ptr) });
        flag.store(true, Ordering::Relaxed);
        assert!(unsafe { abort_when_set(ptr) });
    }

    fn agreed(languages: &[&'static str]) -> Option<&'static str> {
        let mut seen = PreviewLanguages::default();
        languages.iter().for_each(|language| seen.add(language));
        seen.agreed()
    }

    #[test]
    fn preview_language_needs_two_passes_that_all_agree() {
        assert_eq!(agreed(&[]), None);
        assert_eq!(agreed(&["es"]), None);
        assert_eq!(agreed(&["es", "es"]), Some("es"));
        assert_eq!(agreed(&["en", "es"]), None);
        assert_eq!(agreed(&["es", "es", "en", "es"]), None);
    }

    /// Serve "hello world" once over HTTP, in three parts `pause` apart, and fetch it.
    fn fetch_hello(name: &str, sha256: &str, pause: Duration, stall: Duration) -> Result<Vec<u8>> {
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
        let result = fetch_verified(&url, &path, 11, sha256, stall, |_, _| {});
        let bytes = fs::read(&path);
        let _ = fs::remove_file(&path);
        result?;
        Ok(bytes?)
    }

    const HELLO_SHA256: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";

    #[test]
    fn download_accepts_only_the_expected_hash() {
        let (pause, stall) = (Duration::ZERO, Duration::from_secs(10));
        let good = fetch_hello("good", HELLO_SHA256, pause, stall);
        assert_eq!(good.unwrap(), b"hello world");
        let bad = fetch_hello("bad", MODEL_SHA256, pause, stall);
        assert!(bad.unwrap_err().to_string().contains("SHA-256"));
    }

    #[test]
    fn download_timeout_limits_silence_not_total_time() {
        let pause = Duration::from_millis(600);
        // 1.2 s in total, but never silent for 1 s.
        assert!(fetch_hello("slow", HELLO_SHA256, pause, Duration::from_secs(1)).is_ok());
        let stalled = fetch_hello("stalled", HELLO_SHA256, pause, Duration::from_millis(200));
        assert!(stalled.unwrap_err().to_string().contains("stalled"));
    }

    #[test]
    fn flags_known_youtube_hallucinations() {
        assert!(looks_like_partial_hallucination("Thanks for watching!"));
        assert!(looks_like_partial_hallucination("Please subscribe"));
        assert!(looks_like_partial_hallucination(
            "Subtitles by the community"
        ));
        assert!(looks_like_partial_hallucination("visit www.example"));
        assert!(looks_like_partial_hallucination("[Music]"));
    }

    #[test]
    fn allows_normal_speech() {
        assert!(!looks_like_partial_hallucination(
            "Let's ship the audit fixes today."
        ));
        assert!(!looks_like_partial_hallucination("Bayamón y Guaynabo"));
        assert!(!looks_like_partial_hallucination(""));
    }

    #[test]
    fn tail_has_speech_detects_energy_above_silence() {
        let silence = vec![0.0_f32; 16_000];
        assert!(!tail_has_speech(&silence));
        let loud = vec![0.5_f32; 16_000];
        assert!(tail_has_speech(&loud));
    }
}
