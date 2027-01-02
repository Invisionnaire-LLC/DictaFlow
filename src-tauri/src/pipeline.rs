//! Dictation pipeline: hotkey press/release → record → transcribe → cleanup → paste,
//! plus the live partial-transcription preview worker. Extracted from `main.rs`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tauri::{AppHandle, Manager};

use crate::audio::{self, PcmBuffer, Recording, MAX_DURATION_SECS, MIN_DURATION_SECS};
use crate::paste::PasteOutcome;
use crate::state::AppState;
use crate::stats::{self, Dictation, Outcome};
use crate::{
    accessibility, asr, compact_hud, dictionary, emit_cleanup_status, emit_hud, expand_hud,
    history, hud_notice, live_transcript_enabled, paste, set_state, settings, AppContext,
};

const PARTIAL_MIN_SECS: f32 = 0.45;
const PARTIAL_POLL_MS: u64 = 350;
const PARTIAL_NEW_AUDIO_SECS: f32 = 0.12;
/// Audio handed to each preview pass. A little more than the 2 s Whisper keeps
/// (asr::transcribe_partial), so the high-pass filter's start-up edge is dropped.
const PARTIAL_TAIL_SECS: f32 = 2.5;
const PARTIAL_PREVIEW_CHARS: usize = 96;
/// Releases shorter than this are treated as tap-to-toggle (e.g. mouse button → Cmd+/).
const HOTKEY_HOLD_RELEASE_MS: u64 = 250;
/// Shorter recordings with no speech are accidental taps, dropped without a message.
const NO_SPEECH_NOTICE_SECS: f32 = 1.0;
/// The dictation wasn't pasted; it waits on the clipboard.
const COPIED_NOTICE: &str = if cfg!(target_os = "macos") {
    "Copied – ⌘V"
} else {
    "Copied – Ctrl+V"
};

/// The live preview of one recording. Each recording gets a new one, so nothing
/// carries over to the next.
#[derive(Clone, Default)]
pub(crate) struct PreviewSession {
    cancel: Arc<AtomicBool>,
    languages: Arc<Mutex<asr::PreviewLanguages>>,
}

fn release_should_stop_recording(press_at: Instant) -> bool {
    press_at.elapsed() >= Duration::from_millis(HOTKEY_HOLD_RELEASE_MS)
}

pub(crate) fn handle_press(app: AppHandle) {
    let ctx = match app.try_state::<AppContext>() {
        Some(c) => c,
        None => return,
    };

    let state = *ctx.state.lock();
    if state == AppState::Recording {
        *ctx.ignore_hotkey_release.lock() = true;
        finish_recording(app);
        return;
    }
    if state != AppState::Idle {
        tracing::debug!("ignore press while not idle");
        return;
    }

    #[cfg(target_os = "macos")]
    crate::learn::stop_watching();
    *ctx.hotkey_press_at.lock() = Some(Instant::now());
    *ctx.ignore_hotkey_release.lock() = false;
    *ctx.paste_target.lock() = paste::target_in_front();

    let app_fail = app.clone();
    let on_fail = move || {
        // On the main thread, like the hotkey handlers, so the two never race.
        let app = app_fail.clone();
        let _ = app_fail.run_on_main_thread(move || recording_failed(app));
    };
    if let Err(e) = ctx.audio.start(on_fail) {
        tracing::error!("audio start failed: {:?}", e);
        set_state(&app, AppState::Error);
        reset_to_idle_soon(app);
        return;
    }
    set_state(&app, AppState::Recording);
    expand_hud(&app);
    start_partial_transcription(app);
}

/// The microphone could not be opened, so stop showing a recording that isn't happening.
fn recording_failed(app: AppHandle) {
    let recording = app
        .try_state::<AppContext>()
        .is_some_and(|ctx| *ctx.state.lock() == AppState::Recording);
    // If the hotkey was already released, `finish_recording` handles the state.
    if recording {
        stop_partial_transcription(&app);
        set_state(&app, AppState::Error);
        reset_to_idle_soon(app.clone());
    }
    hud_notice(&app, "Mic unavailable");
}

pub(crate) fn handle_release(app: AppHandle) {
    let ctx = match app.try_state::<AppContext>() {
        Some(c) => c,
        None => return,
    };
    if *ctx.state.lock() != AppState::Recording {
        tracing::debug!("ignore release while not recording");
        return;
    }

    if *ctx.ignore_hotkey_release.lock() {
        *ctx.ignore_hotkey_release.lock() = false;
        tracing::debug!("ignore release after toggle stop");
        return;
    }

    let press_at = match *ctx.hotkey_press_at.lock() {
        Some(t) => t,
        None => {
            tracing::debug!("ignore release without press timestamp");
            return;
        }
    };

    if !release_should_stop_recording(press_at) {
        tracing::debug!(
            "ignore quick release ({:?}ms); tap hotkey again to stop",
            press_at.elapsed().as_millis()
        );
        return;
    }

    finish_recording(app);
}

fn finish_recording(app: AppHandle) {
    let ctx = match app.try_state::<AppContext>() {
        Some(c) => c,
        None => return,
    };
    if *ctx.state.lock() != AppState::Recording {
        tracing::debug!("ignore finish while not recording");
        return;
    }
    // The time since the last call, for the statistics.
    let mut last = Instant::now();
    let mut step_ms = move || {
        let before = std::mem::replace(&mut last, Instant::now());
        (last - before).as_millis() as u32
    };
    let preview = stop_partial_transcription(&app);
    set_state(&app, AppState::Processing);

    let app_clone = app.clone();
    thread::spawn(move || {
        let ctx = match app_clone.try_state::<AppContext>() {
            Some(c) => c,
            None => return,
        };

        let recording = match ctx.audio.stop() {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("audio stop: {:?}", e);
                set_state(&app_clone, AppState::Error);
                reset_to_idle_soon(app_clone.clone());
                return;
            }
        };
        let mut stat = Dictation {
            id: history::new_id(),
            at: chrono::Utc::now().timestamp(),
            model: speech_engine(&ctx),
            microphone: recording.microphone.clone(),
            audio_ms: (recording.pcm.duration_secs() * 1000.0) as u32,
            ending_ms: step_ms(),
            ..Dictation::default()
        };
        let auto_submit = settings::Settings::load().auto_submit;
        let title = auto_submit
            .then(|| paste::window_title(*ctx.paste_target.lock()))
            .flatten();

        if recording.pcm.duration_secs() < MIN_DURATION_SECS {
            skip_without_speech(&app_clone, &recording, stat);
            return;
        }

        let known_language = preview.and_then(|p| p.languages.lock().agreed());
        let text = match transcribe(&ctx, &recording.pcm, known_language) {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("transcription: {:?}", e);
                set_state(&app_clone, AppState::Error);
                stat.outcome = Outcome::NotTranscribed;
                save_failed_dictation(
                    app_clone.clone(),
                    stat.id.clone(),
                    recording.pcm,
                    e.to_string(),
                );
                stats::record(stat);
                reset_to_idle_soon(app_clone.clone());
                return;
            }
        };

        if text.trim().is_empty() {
            skip_without_speech(&app_clone, &recording, stat);
            return;
        }

        stat.speech_ms = step_ms();
        let cleaned = ctx.cleaner.clean(&text);
        stat.cleanup_ms = step_ms();
        stat.count_text(&cleaned);
        stat.corrected = dictionary::count_corrections(&text) as u32;
        emit_cleanup_status(&app_clone);
        // Before the paste, so the text is in History (unless it's off) even if pasting fails.
        save_dictation(
            stat.id.clone(),
            recording.pcm,
            text.clone(),
            cleaned.clone(),
        );

        let target = ctx.paste_target.lock().take();
        if !accessibility::can_paste_into(target) {
            tracing::error!("no permission to paste into this app; text copied instead");
            stat.outcome = Outcome::NotPasted;
            stats::record(stat);
            let _ = paste::copy_dictation(&app_clone, &cleaned);
            hud_notice(&app_clone, COPIED_NOTICE);
            accessibility::explain_once(&app_clone);
            set_state(&app_clone, AppState::Error);
            reset_to_idle_soon(app_clone.clone());
            return;
        }

        let pasting = Instant::now();
        let paste::Pasted { outcome, at } = match paste::paste(&app_clone, &cleaned, target) {
            Ok(pasted) => pasted,
            Err(e) => {
                tracing::error!("paste: {:?}", e);
                stat.outcome = Outcome::NotPasted;
                stats::record(stat);
                // With History off, this is the only place left to get the text from.
                if paste::copy_dictation(&app_clone, &cleaned).is_ok() {
                    hud_notice(&app_clone, COPIED_NOTICE);
                }
                set_state(&app_clone, AppState::Error);
                reset_to_idle_soon(app_clone.clone());
                return;
            }
        };

        stat.paste_ms = (at - pasting).as_millis() as u32;
        stat.outcome = match outcome {
            PasteOutcome::Confirmed | PasteOutcome::Unverified => Outcome::Pasted,
            PasteOutcome::Failed | PasteOutcome::Copied => Outcome::NotPasted,
        };
        #[cfg(target_os = "macos")]
        let id = stat.id.clone();
        stats::record(stat);

        let mut notice = None;
        if outcome == PasteOutcome::Copied {
            tracing::info!("not where the dictation started any more; copied instead of pasted");
            notice = Some(COPIED_NOTICE);
        } else if settings::Settings::load().auto_submit {
            if !auto_send(&app_clone, outcome, target, title) {
                notice = Some("Not sent");
            }
        } else {
            #[cfg(target_os = "macos")]
            crate::learn::watch(&app_clone, &cleaned, target, id);
        }

        tracing::info!(
            "pipeline ok: raw={} chars, cleaned={} chars",
            text.len(),
            cleaned.len()
        );
        if notice.is_none() && ctx.cleaner.take_off_notice() {
            notice = Some("AI cleanup off");
        }
        if let Some(notice) = notice {
            hud_notice(&app_clone, notice);
        }
        set_state(&app_clone, AppState::Idle);
    });
}

/// Press Enter after pasting, as chat apps expect. Not if the paste failed: that could
/// send a half-written message or answer a question on screen. Returns whether it did.
fn auto_send(
    app: &AppHandle,
    outcome: PasteOutcome,
    target: paste::Target,
    title: Option<String>,
) -> bool {
    if outcome == PasteOutcome::Failed {
        return false;
    }
    thread::sleep(Duration::from_millis(120));
    paste::press_enter(app, target, title).unwrap_or_else(|e| {
        tracing::warn!("auto-submit enter failed: {:?}", e);
        false
    })
}

/// End a dictation in which nothing was said. The logged level shows whether the
/// silence threshold is too high for this microphone.
fn skip_without_speech(app: &AppHandle, recording: &Recording, mut stat: Dictation) {
    tracing::info!(
        "no speech: recorded {:.2}s, kept {:.2}s, loudest level {:.4} (silence is {} or less)",
        recording.captured_secs,
        recording.pcm.duration_secs(),
        recording.loudest,
        audio::SILENCE_RMS
    );
    if recording.captured_secs >= NO_SPEECH_NOTICE_SECS {
        hud_notice(app, "No speech heard");
        stat.outcome = Outcome::NoSpeech;
        stats::record(stat);
    }
    set_state(app, AppState::Idle);
}

/// Add a finished dictation to History in the background, unless History is off. Its audio
/// is kept only when the user turned on "Keep recordings".
fn save_dictation(id: String, pcm: PcmBuffer, text: String, cleaned: String) {
    thread::spawn(move || {
        let settings = settings::Settings::load();
        if settings.history_days == Some(0) {
            // A failed dictation that was retried stays until the next one.
            if let Err(e) = history::prune(0) {
                tracing::warn!("history cleanup failed: {:?}", e);
            }
            return;
        }
        let audio_path = if settings.save_recordings {
            save_recording(&pcm)
        } else {
            None
        };
        if let Err(e) = history::append(id, &text, &cleaned, pcm.duration_secs(), audio_path, None)
        {
            tracing::warn!("history append failed: {:?}", e);
        }
    });
}

/// Keep the audio of a dictation that could not be transcribed, so it can be retried
/// from History.
fn save_failed_dictation(app: AppHandle, id: String, pcm: PcmBuffer, error: String) {
    thread::spawn(move || {
        let Some(audio_path) = save_recording(&pcm) else {
            return;
        };
        match history::append(
            id,
            "",
            "",
            pcm.duration_secs(),
            Some(audio_path),
            Some(error),
        ) {
            // The audio can be retried from History.
            Ok(_) => hud_notice(&app, "See History"),
            Err(e) => tracing::warn!("history append failed: {:?}", e),
        }
    });
}

fn save_recording(pcm: &PcmBuffer) -> Option<String> {
    match audio::save_wav(pcm) {
        Ok(path) => Some(path.to_string_lossy().into_owned()),
        Err(e) => {
            tracing::warn!("could not save recording: {:?}", e);
            None
        }
    }
}

/// Transcribe a failed dictation again from its saved audio, with the current
/// settings. The text lands in History; nothing is pasted.
pub(crate) fn retry_dictation(app: &AppHandle, id: &str) -> anyhow::Result<history::HistoryEntry> {
    let gone = || anyhow::anyhow!("history entry not found");
    let entry = history::find(id)?.ok_or_else(gone)?;
    let audio_path = entry
        .audio_path
        .ok_or_else(|| anyhow::anyhow!("this dictation has no saved audio"))?;
    let pcm = audio::read_wav(Path::new(&audio_path))?;

    let ctx = app.state::<AppContext>();
    let text = transcribe(&ctx, &pcm, None)?;
    if text.trim().is_empty() {
        anyhow::bail!("no speech was recognized in this recording");
    }
    let cleaned = ctx.cleaner.clean(&text);
    emit_cleanup_status(app);
    let keep_audio = settings::Settings::load().save_recordings;
    history::complete_retry(id, &text, &cleaned, keep_audio)?.ok_or_else(gone)
}

pub(crate) fn current_language_mode() -> settings::LanguageMode {
    settings::Settings::load().language_mode()
}

/// What turns speech into text at the moment, for the statistics.
fn speech_engine(ctx: &AppContext) -> String {
    let cloud = ctx.cloud.read();
    if cloud.is_cloud() {
        return cloud.label();
    }
    let transcriber = ctx.asr.lock();
    let name = transcriber.as_ref().map(|loaded| loaded.model.name);
    name.unwrap_or_default().to_string()
}

fn transcribe(
    ctx: &AppContext,
    pcm: &PcmBuffer,
    known_language: Option<&'static str>,
) -> anyhow::Result<String> {
    let lang = current_language_mode();
    {
        // Clone out of the lock so a slow upload never blocks a settings change.
        let cloud = ctx.cloud.read().clone();
        if cloud.is_cloud() {
            return cloud.transcribe(&pcm.samples, pcm.sample_rate, lang, &asr::initial_prompt());
        }
    }
    let transcriber = {
        let guard = ctx.asr.lock();
        guard.clone()
    };
    match transcriber {
        Some(t) => t.transcribe(&pcm.samples, lang, known_language),
        None => {
            tracing::warn!("whisper not ready yet");
            Err(anyhow::anyhow!(
                "whisper model still loading, please try again"
            ))
        }
    }
}

fn partial_preview_tail(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let char_count = trimmed.chars().count();
    if char_count <= PARTIAL_PREVIEW_CHARS {
        return trimmed.to_string();
    }
    trimmed
        .chars()
        .skip(char_count - PARTIAL_PREVIEW_CHARS)
        .collect()
}

fn start_partial_transcription(app: AppHandle) {
    cancel_partial_worker(&app);
    let session = PreviewSession::default();
    if let Some(ctx) = app.try_state::<AppContext>() {
        *ctx.preview.lock() = Some(session.clone());
    }
    let PreviewSession { cancel, languages } = session;

    // Previews run one at a time on this thread; a pass in flight is aborted
    // through `cancel` as soon as the hotkey is released.
    thread::spawn(move || {
        let mut last_captured_secs = 0.0f32;
        let mut last_emitted = String::new();

        loop {
            thread::sleep(Duration::from_millis(PARTIAL_POLL_MS));
            if cancel.load(Ordering::Relaxed) {
                break;
            }

            let ctx = match app.try_state::<AppContext>() {
                Some(c) => c,
                None => break,
            };
            if *ctx.state.lock() != AppState::Recording {
                break;
            }

            // With live text off or without local Whisper (cloud backend) there's no
            // preview, but the loop still watches the length cap, so ask for no audio
            // tail. Checked every time: the setting can change mid-recording.
            let transcriber = if live_transcript_enabled() {
                ctx.asr.lock().clone()
            } else {
                None
            };
            let tail_secs = if transcriber.is_some() {
                PARTIAL_TAIL_SECS
            } else {
                0.0
            };
            let Ok(snapshot) = ctx.audio.snapshot(tail_secs) else {
                continue;
            };
            if snapshot.captured_secs >= MAX_DURATION_SECS - 0.05 {
                // Capture stops at the cap; finish instead of silently dropping speech.
                // On the main thread, like the hotkey handlers, so the two never race.
                tracing::info!("recording hit the {}s cap; finishing", MAX_DURATION_SECS);
                let app_finish = app.clone();
                let _ = app.run_on_main_thread(move || finish_recording(app_finish));
                break;
            }
            if snapshot.captured_secs < PARTIAL_MIN_SECS
                || snapshot.captured_secs - last_captured_secs < PARTIAL_NEW_AUDIO_SECS
            {
                continue;
            }
            last_captured_secs = snapshot.captured_secs;

            let Some(transcriber) = transcriber else {
                continue;
            };
            let partial = match transcriber.transcribe_partial(
                &snapshot.tail.samples,
                current_language_mode(),
                &cancel,
            ) {
                Ok(Some(p)) => p,
                Ok(None) => continue,
                Err(e) => {
                    tracing::debug!("partial transcription failed: {:?}", e);
                    continue;
                }
            };

            if let Some(language) = partial.detected_language {
                languages.lock().add(language);
            }

            let preview = partial_preview_tail(&partial.text);
            if preview.is_empty() || preview == last_emitted || cancel.load(Ordering::Relaxed) {
                continue;
            }
            if live_transcript_enabled() {
                emit_hud(&app, "partial", &preview);
            }
            last_emitted = preview;
        }
    });
}

pub(crate) fn cancel_partial_worker(app: &AppHandle) -> Option<PreviewSession> {
    let session = app.try_state::<AppContext>()?.preview.lock().take()?;
    session.cancel.store(true, Ordering::Relaxed);
    Some(session)
}

fn stop_partial_transcription(app: &AppHandle) -> Option<PreviewSession> {
    let session = cancel_partial_worker(app);
    compact_hud(app);
    session
}

fn reset_to_idle_soon(app: AppHandle) {
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(1200));
        set_state(&app, AppState::Idle);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_release_is_toggle_not_hold() {
        let press_at = Instant::now();
        assert!(!release_should_stop_recording(press_at));
    }

    #[test]
    fn held_release_stops_recording() {
        let press_at = Instant::now() - Duration::from_millis(HOTKEY_HOLD_RELEASE_MS + 50);
        assert!(release_should_stop_recording(press_at));
    }
}
