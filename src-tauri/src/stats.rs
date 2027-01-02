//! Statistics: how fast and how well dictation works, per speech model and microphone. Only
//! numbers are kept, never the text or the app it went into, on this computer for 90 days.
//!
//! The file has one JSON line per dictation. How many words the user fixed is known only
//! later, so that is a line of its own.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use chrono::{Days, Local, NaiveTime};
use serde::{Deserialize, Serialize};

const KEEP_DAYS: u32 = 90;
/// How many misheard words the page lists.
const MAX_LEARNED: usize = 10;
/// Shorter recordings say little about how fast someone talks or whether text is missing.
const MIN_PACE_MS: u32 = 5_000;
/// People say 8 to 17 letters a second. Bytes, so that Chinese and Japanese count as well.
const LITTLE_TEXT_BYTES_PER_SEC: f32 = 4.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Pasted,
    /// It didn't arrive, or could only be copied.
    NotPasted,
    NotTranscribed,
    NoSpeech,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dictation {
    /// Also the id of its History entry.
    pub id: String,
    /// Unix time in seconds.
    pub at: i64,
    pub model: String,
    pub microphone: String,
    pub outcome: Outcome,
    /// Without the silence around it.
    pub audio_ms: u32,
    pub words: u32,
    pub little_text: bool,
    /// Words the dictionary corrected.
    pub corrected: u32,
    // One after the other, from the key press until the text is there.
    pub ending_ms: u32,
    pub speech_ms: u32,
    pub cleanup_ms: u32,
    pub paste_ms: u32,
    /// Misheard words the user fixed. `None` if the text could not be read again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<u32>,
}

impl Dictation {
    /// Fill in what the text says about the dictation. The text itself is not kept.
    pub fn count_text(&mut self, text: &str) {
        self.words = text.split_whitespace().count() as u32;
        self.little_text = self.audio_ms >= MIN_PACE_MS
            && (text.len() as f32) < LITTLE_TEXT_BYTES_PER_SEC * self.audio_ms as f32 / 1000.0;
    }

    fn wait_ms(&self) -> u32 {
        self.ending_ms + self.speech_ms + self.cleanup_ms + self.paste_ms
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Line {
    /// The user fixed words in the dictation with this id, or looked at it and fixed none.
    Checked {
        checked: String,
        fixed: u32,
    },
    Dictation(Dictation),
}

/// Add a finished dictation.
pub fn record(dictation: Dictation) {
    add(&Line::Dictation(dictation));
}

/// A dictation's text was read again later, with this many misheard words fixed.
pub fn checked(id: &str, fixed: usize) {
    add(&Line::Checked {
        checked: id.to_string(),
        fixed: fixed as u32,
    });
}

fn add(line: &Line) {
    let added = stats_path().and_then(|path| append(&path, line));
    if let Err(e) = added {
        tracing::warn!("statistics not saved: {:?}", e);
    }
}

fn stats_path() -> Result<PathBuf> {
    let dir = crate::fs_util::app_dir().ok_or_else(|| anyhow!("no app data dir"))?;
    Ok(dir.join("stats.jsonl"))
}

fn locked<T>(path: &Path, work: impl FnOnce() -> Result<T>) -> Result<T> {
    crate::fs_util::with_file_lock(path, "stats.lock", work)
}

fn append(path: &Path, line: &Line) -> Result<()> {
    let line = serde_json::to_string(line)? + "\n";
    locked(path, || {
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(path).context("open statistics")?;
        file.write_all(line.as_bytes()).context("write statistics")
    })
}

/// Every dictation in the file, oldest first. Lines a crash left half-written are skipped.
fn read(path: &Path) -> Result<Vec<Dictation>> {
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context("read statistics"),
    };
    let mut dictations: Vec<Dictation> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for line in String::from_utf8_lossy(&text).lines() {
        match serde_json::from_str(line) {
            Ok(Line::Dictation(dictation)) => {
                by_id.insert(dictation.id.clone(), dictations.len());
                dictations.push(dictation);
            }
            Ok(Line::Checked { checked, fixed }) => {
                if let Some(i) = by_id.get(&checked) {
                    *dictations[*i].fixed.get_or_insert(0) += fixed;
                }
            }
            Err(_) => {}
        }
    }
    Ok(dictations)
}

/// The start of the day `days` days ago, counting today as the first one.
fn since(days: u32) -> i64 {
    let day = Local::now().date_naive() - Days::new(u64::from(days.max(1) - 1));
    day.and_time(NaiveTime::MIN)
        .and_local_timezone(Local)
        .earliest()
        // Midnight can be missing on the day the clocks change.
        .map_or_else(|| day.and_time(NaiveTime::MIN).and_utc(), |at| at.to_utc())
        .timestamp()
}

/// Delete what is older than `KEEP_DAYS`.
pub fn prune() -> Result<()> {
    prune_before(&stats_path()?, since(KEEP_DAYS))
}

fn prune_before(path: &Path, start: i64) -> Result<()> {
    locked(path, || {
        let all = read(path)?;
        if all.iter().all(|dictation| dictation.at >= start) {
            return Ok(());
        }
        let mut kept = String::new();
        for dictation in all.into_iter().filter(|dictation| dictation.at >= start) {
            kept += &serde_json::to_string(&Line::Dictation(dictation))?;
            kept.push('\n');
        }
        crate::fs_util::write_atomic(path, &kept)
    })
}

/// Delete all statistics, with the last model test.
pub fn clear() -> Result<()> {
    let path = stats_path()?;
    locked(&path, || {
        for path in [&path, &crate::model_test::last_path()?] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("delete {}", path.display()));
                }
                _ => {}
            }
        }
        Ok(())
    })
}

/// A normal value, and one that only 1 in 10 is slower than.
#[derive(Debug, PartialEq, Serialize)]
struct Times {
    typical: u32,
    slow: u32,
}

impl Times {
    fn of(values: impl Iterator<Item = u32>) -> Option<Self> {
        let mut values: Vec<u32> = values.collect();
        values.sort_unstable();
        let at = |percent: usize| values.get(values.len().checked_sub(1)? * percent / 100);
        Some(Self {
            typical: *at(50)?,
            slow: *at(90)?,
        })
    }
}

#[derive(Debug, PartialEq, Serialize)]
struct Steps {
    ending: u32,
    speech: u32,
    cleanup: u32,
    paste: u32,
}

/// The numbers of some dictations, such as those of one model.
#[derive(Debug, Serialize)]
struct Row {
    name: String,
    /// Without those in which nothing was said.
    dictations: usize,
    words: u32,
    words_per_minute: Option<u32>,
    wait_ms: Option<Times>,
    speech_ms: Option<Times>,
    steps_ms: Option<Steps>,
    not_transcribed: usize,
    not_pasted: usize,
    no_speech: usize,
    little_text: usize,
    /// Dictations whose text could be read again, and what the user fixed in them.
    checked: usize,
    checked_words: u32,
    fixed_words: u32,
    corrected: u32,
}

impl Row {
    fn of(name: &str, dictations: &[&Dictation]) -> Self {
        let with = |outcome: Outcome| dictations.iter().filter(move |d| d.outcome == outcome);
        let count = |outcome| with(outcome).count();
        let pasted = || with(Outcome::Pasted);
        let typical = |step: fn(&Dictation) -> u32| {
            Times::of(pasted().map(|d| step(d))).map(|times| times.typical)
        };
        let steps = || {
            Some(Steps {
                ending: typical(|d| d.ending_ms)?,
                speech: typical(|d| d.speech_ms)?,
                cleanup: typical(|d| d.cleanup_ms)?,
                paste: typical(|d| d.paste_ms)?,
            })
        };
        // One with missing text would make the user look slower than they are.
        let paced = || {
            dictations
                .iter()
                .filter(|d| d.words > 0 && d.audio_ms >= MIN_PACE_MS && !d.little_text)
        };
        let paced_ms: u64 = paced().map(|d| u64::from(d.audio_ms)).sum();
        let paced_words: u64 = paced().map(|d| u64::from(d.words)).sum();
        let checked = || dictations.iter().filter(|d| d.fixed.is_some());

        Self {
            name: name.to_string(),
            dictations: dictations.len() - count(Outcome::NoSpeech),
            words: dictations.iter().map(|d| d.words).sum(),
            words_per_minute: (paced_words * 60_000)
                .checked_div(paced_ms)
                .map(|pace| pace as u32),
            wait_ms: Times::of(pasted().map(|d| d.wait_ms())),
            speech_ms: Times::of(pasted().map(|d| d.speech_ms)),
            steps_ms: steps(),
            not_transcribed: count(Outcome::NotTranscribed),
            not_pasted: count(Outcome::NotPasted),
            no_speech: count(Outcome::NoSpeech),
            little_text: dictations.iter().filter(|d| d.little_text).count(),
            checked: checked().count(),
            checked_words: checked().map(|d| d.words).sum(),
            fixed_words: checked().filter_map(|d| d.fixed).sum(),
            corrected: dictations.iter().map(|d| d.corrected).sum(),
        }
    }

    /// One row for each different `name`, the most used first.
    fn each(dictations: &[&Dictation], name: fn(&Dictation) -> &str) -> Vec<Self> {
        let mut groups: HashMap<&str, Vec<&Dictation>> = HashMap::new();
        for dictation in dictations {
            let name = name(dictation);
            if !name.is_empty() {
                groups.entry(name).or_default().push(dictation);
            }
        }
        let mut rows: Vec<Self> = groups
            .into_iter()
            .map(|(name, dictations)| Self::of(name, &dictations))
            .collect();
        rows.sort_by(|a, b| (b.dictations, &a.name).cmp(&(a.dictations, &b.name)));
        rows
    }
}

#[derive(Serialize)]
pub struct Stats {
    all: Row,
    models: Vec<Row>,
    microphones: Vec<Row>,
    learned: Vec<crate::LearnedWord>,
}

#[tauri::command]
pub async fn get_stats(days: u32) -> Result<Stats, String> {
    crate::blocking(move || {
        let all = stats_path()
            .and_then(|path| read(&path))
            .map_err(|e| e.to_string())?;
        let start = since(days);
        let shown: Vec<&Dictation> = all.iter().filter(|d| d.at >= start).collect();
        let mut learned = crate::learned_words();
        learned.sort_by_key(|word| std::cmp::Reverse(word.times));
        learned.truncate(MAX_LEARNED);
        Ok(Stats {
            all: Row::of("", &shown),
            models: Row::each(&shown, |d| &d.model),
            microphones: Row::each(&shown, |d| &d.microphone),
            learned,
        })
    })
    .await?
}

#[tauri::command]
pub async fn clear_stats() -> Result<(), String> {
    crate::blocking(|| clear().map_err(|e| e.to_string())).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictation(id: &str, model: &str, speech_ms: u32) -> Dictation {
        let mut dictation = Dictation {
            id: id.into(),
            at: 1_000,
            model: model.into(),
            microphone: "Desk".into(),
            audio_ms: 6_000,
            ending_ms: 200,
            speech_ms,
            cleanup_ms: 1,
            paste_ms: 40,
            ..Dictation::default()
        };
        dictation.count_text("one two three four five six seven eight nine ten");
        dictation
    }

    fn file(name: &str) -> PathBuf {
        let dir = crate::fs_util::app_dir().unwrap().join("stats-tests");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn times_are_the_middle_and_the_slowest_tenth() {
        assert_eq!(Times::of(std::iter::empty()), None);
        let one = Times::of([7].into_iter()).unwrap();
        assert_eq!((one.typical, one.slow), (7, 7));
        let many = Times::of((1..=101).rev()).unwrap();
        assert_eq!((many.typical, many.slow), (51, 91));
    }

    #[test]
    fn rows_compare_models() {
        let mut failed = dictation("4", "Full", 0);
        failed.outcome = Outcome::NotTranscribed;
        failed.words = 0;
        let mut silent = dictation("5", "Compact", 0);
        silent.outcome = Outcome::NoSpeech;
        silent.words = 0;
        let mut fixed = dictation("2", "Compact", 500);
        fixed.fixed = Some(2);
        let all = [
            dictation("1", "Compact", 400),
            fixed,
            dictation("3", "Compact", 900),
            failed,
            silent,
        ];
        let all: Vec<&Dictation> = all.iter().collect();

        let rows = Row::each(&all, |d| &d.model);
        let names: Vec<_> = rows.iter().map(|r| (&*r.name, r.dictations)).collect();
        assert_eq!(names, [("Compact", 3), ("Full", 1)]);
        let compact = &rows[0];
        assert_eq!(compact.speech_ms.as_ref().unwrap().typical, 500);
        assert_eq!(compact.wait_ms.as_ref().unwrap().typical, 741);
        assert_eq!(compact.words_per_minute, Some(100));
        assert_eq!((compact.no_speech, compact.not_transcribed), (1, 0));
        let fixes = (compact.checked, compact.checked_words, compact.fixed_words);
        assert_eq!(fixes, (1, 10, 2));
        // Nothing arrived, so there is no time to show.
        assert_eq!((rows[1].not_transcribed, &rows[1].wait_ms), (1, &None));
        assert_eq!(rows[1].words_per_minute, None);
    }

    #[test]
    fn notices_text_that_is_too_short_for_the_recording() {
        let mut dictation = Dictation {
            audio_ms: 35_560,
            ..Dictation::default()
        };
        dictation.count_text(&"x".repeat(65));
        assert!(dictation.little_text);
        dictation.count_text(&"x".repeat(300));
        assert!(!dictation.little_text);
        dictation.audio_ms = 2_000;
        dictation.count_text("Yes.");
        assert!(!dictation.little_text);
    }

    #[test]
    fn fixes_reported_later_belong_to_their_dictation() {
        let path = file("later.jsonl");
        append(&path, &Line::Dictation(dictation("a", "Compact", 1))).unwrap();
        append(&path, &Line::Dictation(dictation("b", "Compact", 2))).unwrap();
        for (id, fixed) in [("a", 0), ("a", 2), ("gone", 5)] {
            let checked = id.to_string();
            append(&path, &Line::Checked { checked, fixed }).unwrap();
        }
        // A crash while writing.
        let mut torn = OpenOptions::new().append(true).open(&path).unwrap();
        torn.write_all(b"{\"id\":\"c\",\"at\":1\n").unwrap();

        let fixed: Vec<_> = read(&path).unwrap().iter().map(|d| d.fixed).collect();
        assert_eq!(fixed, [Some(2), None]);
    }

    #[test]
    fn old_dictations_go_and_the_rest_stays_as_it_was() {
        let path = file("old.jsonl");
        let mut old = dictation("old", "Compact", 1);
        old.at = 10;
        append(&path, &Line::Dictation(old)).unwrap();
        append(&path, &Line::Dictation(dictation("new", "Compact", 2))).unwrap();
        let checked = "new".to_string();
        append(&path, &Line::Checked { checked, fixed: 3 }).unwrap();

        prune_before(&path, 500).unwrap();
        let mut expected = dictation("new", "Compact", 2);
        expected.fixed = Some(3);
        assert_eq!(read(&path).unwrap(), [expected]);
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
    }

    #[test]
    fn a_day_starts_at_midnight() {
        let now = Local::now().timestamp();
        let today = since(1);
        assert!(today <= now && now - today < 25 * 3600);
        assert!((5..=7).contains(&((today - since(7)) / 86_400)));
    }

    #[test]
    fn the_file_never_holds_the_text() {
        let line = serde_json::to_string(&Line::Dictation(dictation("a", "Compact", 1))).unwrap();
        assert!(!line.contains("seven"));
    }
}
