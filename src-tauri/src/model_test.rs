//! The model test in Statistics: the user reads a known text aloud once, and every speech
//! model on this computer writes it down. Unlike everyday dictations, that shows which one
//! mishears less, because the right words are known.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::asr::{self, Transcriber};
use crate::audio::{PcmBuffer, MAX_DURATION_SECS};
use crate::settings::LanguageMode;
use crate::speech_model::{self, SpeechModel};
use crate::state::AppState;
use crate::AppContext;

/// Too short to be the text.
const MIN_READING_SECS: f32 = 3.0;

#[derive(Serialize)]
struct Passage {
    id: &'static str,
    language: &'static str,
    text: &'static str,
}

/// About 25 seconds each. Without numbers and names, which can be right in several ways.
static PASSAGES: [Passage; 2] = [
    Passage {
        id: "en",
        language: "English",
        text: "Last night the power went out while I was writing a letter to my sister. I walked \
               to the kitchen, found a candle behind the cereal, and sat by the window to wait. \
               Through the glass I could hear the rain and a dog barking across the street. When \
               the lights came back, my coffee was cold, the screen was blank, and I had to write \
               the whole thing again.",
    },
    Passage {
        id: "es",
        language: "Español",
        text: "Anoche se fue la luz mientras le escribía una carta a mi hermana. Caminé hasta la \
               cocina, encontré una vela detrás del cereal y me senté junto a la ventana a \
               esperar. Por el vidrio se oía la lluvia y un perro que ladraba al otro lado de la \
               calle. Cuando volvió la luz, el café estaba frío, la pantalla se había apagado y \
               tuve que escribir todo otra vez.",
    },
];

/// Words that were said and what the model made of them. Nothing said means it added words,
/// nothing heard that it left them out.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Mistake {
    said: String,
    heard: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ModelResult {
    name: String,
    /// Words that are wrong, missing or added.
    wrong: usize,
    speech_ms: u64,
    mistakes: Vec<Mistake>,
    error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Test {
    at: String,
    passage: String,
    words: usize,
    audio_secs: f32,
    models: Vec<ModelResult>,
}

#[derive(Serialize)]
pub struct Overview {
    passages: &'static [Passage],
    /// What a test would compare.
    models: Vec<String>,
    last: Option<Test>,
}

/// Lowercase words without punctuation: how a model writes a sentence is not a mistake.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// The fewest words to change, add or remove to get from `said` to `heard`, and which.
/// Mistakes next to each other are one.
fn compare(said: &[String], heard: &[String]) -> (usize, Vec<Mistake>) {
    // cost[i][j]: from said[i..] to heard[j..].
    let mut cost = vec![vec![0; heard.len() + 1]; said.len() + 1];
    for i in (0..=said.len()).rev() {
        for j in (0..=heard.len()).rev() {
            cost[i][j] = if i == said.len() {
                heard.len() - j
            } else if j == heard.len() {
                said.len() - i
            } else {
                let change = cost[i + 1][j + 1] + usize::from(said[i] != heard[j]);
                change.min(cost[i + 1][j] + 1).min(cost[i][j + 1] + 1)
            };
        }
    }

    let mut mistakes = Vec::new();
    let (mut i, mut j) = (0, 0);
    // Where the current mistake started.
    let mut start = (0, 0);
    let mut end_mistake = |from: (usize, usize), i: usize, j: usize| {
        if from != (i, j) {
            mistakes.push(Mistake {
                said: said[from.0..i].join(" "),
                heard: heard[from.1..j].join(" "),
            });
        }
    };
    while i < said.len() || j < heard.len() {
        let both = i < said.len() && j < heard.len();
        if both && said[i] == heard[j] && cost[i][j] == cost[i + 1][j + 1] {
            end_mistake(start, i, j);
            (i, j) = (i + 1, j + 1);
            start = (i, j);
        } else if both && cost[i][j] == cost[i + 1][j + 1] + 1 {
            (i, j) = (i + 1, j + 1);
        } else if i < said.len() && cost[i][j] == cost[i + 1][j] + 1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    end_mistake(start, i, j);
    (cost[0][0], mistakes)
}

/// Keeps the hotkey from starting a dictation during the test.
struct Busy(AppHandle);

impl Busy {
    fn new(app: &AppHandle) -> Result<Self> {
        let ctx = app.state::<AppContext>();
        let mut state = ctx.state.lock();
        if *state != AppState::Idle {
            bail!("Finish your dictation first.");
        }
        // Not through `set_state`, because this is nothing for the pill to show.
        *state = AppState::Processing;
        Ok(Self(app.clone()))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let ctx = self.0.state::<AppContext>();
        let mut state = ctx.state.lock();
        if *state == AppState::Processing {
            *state = AppState::Idle;
        }
    }
}

/// The test being recorded, and when it started.
static RECORDING: Mutex<Option<(Instant, Busy)>> = Mutex::new(None);

fn start(app: &AppHandle) -> Result<()> {
    let busy = Busy::new(app)?;
    let started = Instant::now();
    *RECORDING.lock() = Some((started, busy));
    let audio = &app.state::<AppContext>().audio;
    // The answer comes once the microphone is open, or could not be opened.
    let opened = audio.start(|| {}).and_then(|()| audio.snapshot(0.0));
    if opened.is_err() && take(started).is_some() {
        bail!("The microphone could not be opened. Check it and try again.");
    }

    // The microphone must not stay on if the page never says it is done.
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs_f32(MAX_DURATION_SECS + 5.0));
        stop(&app, take(started));
    });
    Ok(())
}

/// The test that began at `started`, unless it is over.
fn take(started: Instant) -> Option<(Instant, Busy)> {
    RECORDING.lock().take_if(|(at, _)| *at == started)
}

/// Stop without a result.
pub fn cancel(app: &AppHandle) {
    let test = RECORDING.lock().take();
    stop(app, test);
}

fn stop(app: &AppHandle, test: Option<(Instant, Busy)>) {
    if test.is_some() {
        let _ = app.state::<AppContext>().audio.stop();
    }
    // Only now is the app free for a dictation.
    drop(test);
}

fn finish(app: &AppHandle, passage: &str) -> Result<Test> {
    let passage = PASSAGES
        .iter()
        .find(|p| p.id == passage)
        .ok_or_else(|| anyhow!("unknown text: {passage}"))?;
    let _busy = RECORDING
        .lock()
        .take()
        .ok_or_else(|| anyhow!("The test was stopped. Please start again."))?;
    let ctx = app.state::<AppContext>();
    let recording = ctx.audio.stop().map_err(|e| {
        tracing::warn!("model test: {e:?}");
        anyhow!("The microphone gave no sound. Check it and try again.")
    })?;
    if recording.pcm.duration_secs() < MIN_READING_SECS {
        bail!("Too little was heard. Read the whole text aloud, then press Done.");
    }

    let said = words(passage.text);
    let mut models: Vec<ModelResult> = speech_model::downloaded()
        .map(|model| {
            let outcome = run_local(app, model, &recording.pcm);
            result(model.name.to_string(), &said, outcome)
        })
        .collect();
    let cloud = ctx.cloud.read().clone();
    if cloud.is_cloud() {
        let (pcm, prompt) = (&recording.pcm, asr::initial_prompt());
        let outcome =
            timed(|| cloud.transcribe(&pcm.samples, pcm.sample_rate, LanguageMode::Auto, &prompt));
        models.push(result(cloud.label(), &said, outcome));
    }
    if models.is_empty() {
        bail!("There is no speech model on this computer yet.");
    }

    let test = Test {
        at: chrono::Local::now().to_rfc3339(),
        passage: passage.id.to_string(),
        words: said.len(),
        audio_secs: recording.pcm.duration_secs(),
        models,
    };
    tracing::info!("model test: compared {} model(s)", test.models.len());
    let saved = serde_json::to_string_pretty(&test)
        .map_err(Into::into)
        .and_then(|json| crate::fs_util::write_atomic(&last_path()?, &json));
    if let Err(e) = saved {
        tracing::warn!("model test not saved: {e:?}");
    }
    Ok(test)
}

fn timed(work: impl FnOnce() -> Result<String>) -> Result<(String, Duration)> {
    let start = Instant::now();
    let text = work()?;
    Ok((text, start.elapsed()))
}

fn run_local(
    app: &AppHandle,
    model: &'static SpeechModel,
    pcm: &PcmBuffer,
) -> Result<(String, Duration)> {
    let in_use = app.state::<AppContext>().asr.lock().clone();
    let transcriber = match in_use.filter(|loaded| loaded.model == model) {
        Some(loaded) => loaded,
        None => Arc::new(Transcriber::new(model).context("The model could not be loaded")?),
    };
    // The first pass of a model is slower, and one of them may just have been used.
    transcriber.prewarm()?;
    timed(|| transcriber.transcribe(&pcm.samples, LanguageMode::Auto, None))
}

fn result(name: String, said: &[String], outcome: Result<(String, Duration)>) -> ModelResult {
    match outcome {
        Ok((text, time)) => {
            let (wrong, mistakes) = compare(said, &words(&text));
            ModelResult {
                name,
                wrong,
                speech_ms: time.as_millis() as u64,
                mistakes,
                error: None,
            }
        }
        Err(e) => {
            tracing::warn!("model test: {name}: {e:?}");
            ModelResult {
                name,
                wrong: said.len(),
                speech_ms: 0,
                mistakes: Vec::new(),
                error: Some(e.to_string()),
            }
        }
    }
}

/// Where the last result is kept.
pub fn last_path() -> Result<PathBuf> {
    let dir = crate::fs_util::app_dir().ok_or_else(|| anyhow!("no app data dir"))?;
    Ok(dir.join("model-test.json"))
}

#[tauri::command]
pub fn get_model_test(app: AppHandle) -> Overview {
    let mut models: Vec<String> = speech_model::downloaded()
        .map(|model| model.name.to_string())
        .collect();
    let cloud = app.state::<AppContext>().cloud.read().clone();
    if cloud.is_cloud() {
        models.push(cloud.label());
    }
    let last = last_path().ok().and_then(|path| std::fs::read(path).ok());
    Overview {
        passages: &PASSAGES,
        models,
        last: last.and_then(|json| serde_json::from_slice(&json).ok()),
    }
}

#[tauri::command]
pub async fn start_model_test(app: AppHandle) -> Result<(), String> {
    crate::blocking(move || start(&app).map_err(|e| e.to_string())).await?
}

#[tauri::command]
pub async fn finish_model_test(app: AppHandle, passage: String) -> Result<Test, String> {
    crate::blocking(move || finish(&app, &passage).map_err(|e| e.to_string())).await?
}

#[tauri::command]
pub async fn cancel_model_test(app: AppHandle) -> Result<(), String> {
    crate::blocking(move || cancel(&app)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mistakes(said: &str, heard: &str) -> (usize, Vec<(String, String)>) {
        let (wrong, mistakes) = compare(&words(said), &words(heard));
        let pairs = mistakes.into_iter().map(|m| (m.said, m.heard)).collect();
        (wrong, pairs)
    }

    fn pair(said: &str, heard: &str) -> (String, String) {
        (said.into(), heard.into())
    }

    #[test]
    fn punctuation_and_capitals_are_no_mistakes() {
        let text = PASSAGES[0].text;
        let plain = text.to_lowercase().replace(['.', ','], "");
        assert_eq!(mistakes(text, &plain), (0, vec![]));
        assert_eq!(mistakes("", ""), (0, vec![]));
    }

    #[test]
    fn finds_changed_missing_and_added_words() {
        assert_eq!(
            mistakes("behind the cereal and sat", "behind the serial and sat"),
            (1, vec![pair("cereal", "serial")])
        );
        assert_eq!(
            mistakes("the rain and a dog", "the rain and dog"),
            (1, vec![pair("a", "")])
        );
        assert_eq!(
            mistakes("the whole thing", "the whole thing thank you"),
            (2, vec![pair("", "thank you")])
        );
        assert_eq!(mistakes("one two", ""), (2, vec![pair("one two", "")]));
    }

    #[test]
    fn neighbouring_mistakes_are_shown_as_one() {
        assert_eq!(
            mistakes("a candle behind the cereal", "a camel be hind the serial"),
            (
                4,
                vec![
                    pair("candle behind", "camel be hind"),
                    pair("cereal", "serial")
                ]
            )
        );
    }

    #[test]
    fn both_texts_take_about_as_long() {
        for passage in &PASSAGES {
            let count = words(passage.text).len();
            assert!((60..=75).contains(&count), "{}: {count}", passage.id);
            assert!(!passage.text.contains(|c: char| c.is_ascii_digit()));
            assert!(!passage.text.contains("  "));
        }
    }
}
