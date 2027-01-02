use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

const MAX_ENTRIES: usize = 500;
const ORPHAN_MIN_AGE: Duration = Duration::from_secs(60 * 60);

static ID_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    pub id: String,
    pub created_at: String,
    pub raw: String,
    pub cleaned: String,
    pub duration_secs: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_path: Option<String>,
    /// Set when transcription failed: there is no text yet, and `audio_path` holds
    /// the recording to retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `id` comes from `new_id`.
pub fn append(
    id: String,
    raw: &str,
    cleaned: &str,
    duration_secs: f32,
    audio_path: Option<String>,
    error: Option<String>,
) -> Result<HistoryEntry> {
    let entry = HistoryEntry {
        id,
        created_at: chrono::Local::now().to_rfc3339(),
        raw: raw.to_string(),
        cleaned: cleaned.to_string(),
        duration_secs,
        audio_path,
        error,
    };

    with_locked_history(|entries| {
        entries.insert(0, entry.clone());
        if entries.len() > MAX_ENTRIES {
            let dropped: Vec<_> = entries.drain(MAX_ENTRIES..).collect();
            for dropped in dropped {
                remove_audio_file(dropped.audio_path.as_deref());
            }
        }
        Ok(((), true))
    })?;

    Ok(entry)
}

#[cfg(test)]
pub fn load_all() -> Result<Vec<HistoryEntry>> {
    with_locked_history(|entries| Ok((entries.clone(), false)))
}

pub fn search(query: &str) -> Result<Vec<HistoryEntry>> {
    let q = query.trim().to_lowercase();
    with_locked_history(|entries| {
        if q.is_empty() {
            return Ok((entries.clone(), false));
        }
        Ok((
            entries
                .iter()
                .filter(|e| {
                    e.raw.to_lowercase().contains(&q) || e.cleaned.to_lowercase().contains(&q)
                })
                .cloned()
                .collect(),
            false,
        ))
    })
}

pub fn delete(id: &str) -> Result<bool> {
    let mut removed_audio: Option<Option<String>> = None;
    let changed = with_locked_history(|entries| {
        let before = entries.len();
        if let Some(idx) = entries.iter().position(|e| e.id == id) {
            removed_audio = Some(entries[idx].audio_path.clone());
            entries.remove(idx);
        }
        Ok((entries.len() != before, entries.len() != before))
    })?;
    if changed {
        if let Some(path) = removed_audio.flatten() {
            remove_audio_file(Some(&path));
        }
    }
    Ok(changed)
}

/// Replace an entry's cleaned text. Returns `false` when no entry has `id`.
/// Returns the text it replaced, or `None` if there is no such entry.
pub fn update_cleaned(id: &str, cleaned: &str) -> Result<Option<String>> {
    with_locked_history(|entries| {
        let Some(entry) = entries.iter_mut().find(|e| e.id == id) else {
            return Ok((None, false));
        };
        let before = std::mem::replace(&mut entry.cleaned, cleaned.to_string());
        Ok((Some(before), true))
    })
}

pub fn find(id: &str) -> Result<Option<HistoryEntry>> {
    with_locked_history(|entries| Ok((entries.iter().find(|e| e.id == id).cloned(), false)))
}

/// Fill in a failed entry after a successful retry. The recording is deleted unless
/// `keep_audio`. Returns `None` when the entry was deleted meanwhile.
pub fn complete_retry(
    id: &str,
    raw: &str,
    cleaned: &str,
    keep_audio: bool,
) -> Result<Option<HistoryEntry>> {
    let mut finished_audio = None;
    let updated = with_locked_history(|entries| {
        let Some(entry) = entries.iter_mut().find(|e| e.id == id) else {
            return Ok((None, false));
        };
        entry.raw = raw.to_string();
        entry.cleaned = cleaned.to_string();
        entry.error = None;
        if !keep_audio {
            finished_audio = entry.audio_path.take();
        }
        Ok((Some(entry.clone()), true))
    })?;
    remove_audio_file(finished_audio.as_deref());
    Ok(updated)
}

/// Delete every entry and every recording, including recordings no entry points to, and
/// the damaged history files that were set aside.
pub fn clear_all() -> Result<()> {
    with_locked_history(|entries| {
        for entry in entries.drain(..) {
            remove_audio_file(entry.audio_path.as_deref());
        }
        for path in recording_files() {
            remove_audio_file(path.to_str());
        }
        if let Some(path) = history_path() {
            for backup in crate::fs_util::corrupt_backups(&path, "history") {
                fs::remove_file(&backup).with_context(|| format!("delete {}", backup.display()))?;
            }
        }
        Ok(((), true))
    })
}

/// Delete the audio of dictations that were transcribed. Failed ones keep theirs, so they
/// can still be retried.
pub fn remove_finished_recordings() -> Result<usize> {
    with_locked_history(|entries| {
        let finished: Vec<String> = entries
            .iter_mut()
            .filter(|e| e.error.is_none())
            .filter_map(|e| e.audio_path.take())
            .collect();
        for path in &finished {
            remove_audio_file(Some(path));
        }
        Ok((finished.len(), !finished.is_empty()))
    })
}

/// Delete dictations older than `days`, with their audio and any damaged history files that
/// old. 0 means History is off: every dictation goes, except failed ones, whose words exist
/// only in the recording. Returns how many went.
pub fn prune(days: u32) -> Result<usize> {
    let age = chrono::Duration::days(days.into());
    let cutoff = chrono::Local::now() - age;
    let expired = |entry: &HistoryEntry| match days {
        0 => entry.error.is_none(),
        _ => chrono::DateTime::parse_from_rfc3339(&entry.created_at).is_ok_and(|at| at < cutoff),
    };
    with_locked_history(|entries| {
        let (gone, kept): (Vec<_>, Vec<_>) = entries.drain(..).partition(expired);
        *entries = kept;
        for entry in &gone {
            remove_audio_file(entry.audio_path.as_deref());
        }
        let backups = history_path().map(|path| crate::fs_util::corrupt_backups(&path, "history"));
        for backup in backups.unwrap_or_default() {
            let written = fs::metadata(&backup).and_then(|meta| meta.modified());
            if written.is_ok_and(|at| at <= SystemTime::from(cutoff)) {
                fs::remove_file(&backup).with_context(|| format!("delete {}", backup.display()))?;
            }
        }
        Ok((gone.len(), !gone.is_empty()))
    })
}

/// Delete recordings that no entry points to (left by older versions or a crash).
/// Does nothing unless the history file reads cleanly, so a damaged file never
/// takes its recordings with it.
pub fn remove_orphan_recordings() -> Result<usize> {
    let path = history_path().ok_or_else(|| anyhow!("no history path"))?;
    crate::fs_util::with_file_lock(&path, "history.lock", || {
        if !path.exists() {
            return Ok(0);
        }
        let text = fs::read_to_string(&path).context("read history")?;
        let entries: Vec<HistoryEntry> = serde_json::from_str(&text).context("parse history")?;
        // By file name, so a home folder that moved doesn't orphan everything.
        let linked: HashSet<&OsStr> = entries
            .iter()
            .filter_map(|e| Path::new(e.audio_path.as_deref()?).file_name())
            .collect();

        let mut removed = 0;
        for file in recording_files() {
            let is_linked = file.file_name().is_some_and(|name| linked.contains(name));
            // A new recording is written just before its entry; leave those alone.
            let is_recent = fs::metadata(&file)
                .and_then(|meta| meta.modified())
                .map(|at| at.elapsed().unwrap_or_default() < ORPHAN_MIN_AGE)
                .unwrap_or(true);
            if !is_linked && !is_recent && fs::remove_file(&file).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    })
}

/// Where recordings live: next to the history file.
pub fn recordings_dir() -> Option<PathBuf> {
    Some(history_path()?.parent()?.join("recordings"))
}

/// The recordings this app wrote (`rec-*.wav`); anything else there is left alone.
fn recording_files() -> Vec<PathBuf> {
    recordings_dir()
        .map(|dir| crate::fs_util::files_named(&dir, "rec-", ".wav"))
        .unwrap_or_default()
}

fn with_locked_history<F, T>(mut f: F) -> Result<T>
where
    F: FnMut(&mut Vec<HistoryEntry>) -> Result<(T, bool)>,
{
    let path = history_path().ok_or_else(|| anyhow!("no history path"))?;
    crate::fs_util::with_file_lock(&path, "history.lock", || {
        let mut entries = read_history_file(&path)?;
        let (result, dirty) = f(&mut entries)?;
        if dirty {
            let json = serde_json::to_string_pretty(&entries)?;
            crate::fs_util::write_atomic(&path, &json)?;
        }
        Ok(result)
    })
}

fn read_history_file(path: &Path) -> Result<Vec<HistoryEntry>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path).context("read history")?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str(&text) {
        Ok(entries) => Ok(entries),
        Err(e) => {
            // Without this, one bad write would make every later append fail.
            tracing::warn!("history parse failed at {}: {:?}", path.display(), e);
            crate::fs_util::backup_corrupt_file(path, "history");
            Ok(Vec::new())
        }
    }
}

fn remove_audio_file(path: Option<&str>) {
    let Some(path) = path else {
        return;
    };
    if path.is_empty() {
        return;
    }
    match fs::remove_file(path) {
        Ok(()) => tracing::debug!("removed recording {}", path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("could not remove recording {}: {:?}", path, e),
    }
}

fn history_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("DICTAFLOW_HISTORY_PATH") {
        return Some(PathBuf::from(path));
    }
    Some(crate::fs_util::app_dir()?.join("history.json"))
}

pub fn new_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{ms}-{seq}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn append(
        raw: &str,
        cleaned: &str,
        duration_secs: f32,
        audio_path: Option<String>,
        error: Option<String>,
    ) -> Result<HistoryEntry> {
        super::append(new_id(), raw, cleaned, duration_secs, audio_path, error)
    }

    fn temp_history_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "dictaflow-history-test-{}-{}",
            label,
            std::process::id()
        ))
    }

    /// Write a fake recording last modified `age_secs` ago and return its path.
    fn recording(name: &str, age_secs: u64) -> String {
        let dir = recordings_dir().unwrap();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, b"wav").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(age_secs))
            .unwrap();
        path.to_string_lossy().into_owned()
    }

    fn with_temp_history<F: FnOnce()>(label: &str, f: F) {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = temp_history_dir(label);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        std::env::set_var("DICTAFLOW_HISTORY_PATH", dir.join("history.json"));
        f();
        let _ = fs::remove_dir_all(&dir);
        std::env::remove_var("DICTAFLOW_HISTORY_PATH");
    }

    #[test]
    fn append_and_search_matches_cleaned_text() {
        with_temp_history("search", || {
            append("hello world", "Hello world.", 1.2, None, None).unwrap();
            append("foo bar", "Foo bar.", 0.8, None, None).unwrap();
            let hits = search("foo").unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].cleaned, "Foo bar.");
        });
    }

    #[test]
    fn delete_removes_entry() {
        with_temp_history("delete", || {
            let entry = append("x", "X.", 0.5, None, None).unwrap();
            assert!(delete(&entry.id).unwrap());
            assert!(load_all().unwrap().is_empty());
        });
    }

    #[test]
    fn clear_all_removes_unlinked_recordings_but_not_other_files() {
        with_temp_history("clear", || {
            let linked = recording("rec-1.wav", 0);
            let orphan = recording("rec-2.wav", 0);
            let other = recording("notes.txt", 0);
            append("x", "X.", 0.5, Some(linked.clone()), None).unwrap();
            clear_all().unwrap();
            assert!(load_all().unwrap().is_empty());
            assert!(!Path::new(&linked).exists() && !Path::new(&orphan).exists());
            assert!(Path::new(&other).exists());
        });
    }

    #[test]
    fn clear_all_removes_damaged_history_files() {
        with_temp_history("clear-damaged", || {
            let path = history_path().unwrap();
            fs::write(&path, "not json, but it has my words in it").unwrap();
            append("hi", "Hi.", 1.0, None, None).unwrap();
            assert_eq!(crate::fs_util::corrupt_backups(&path, "history").len(), 1);
            clear_all().unwrap();
            assert!(crate::fs_util::corrupt_backups(&path, "history").is_empty());
            assert!(load_all().unwrap().is_empty());
        });
    }

    #[test]
    fn finished_recordings_go_but_failed_ones_can_still_be_retried() {
        with_temp_history("finished", || {
            let done = recording("rec-1.wav", 0);
            let failed = recording("rec-2.wav", 0);
            append("hi", "Hi.", 1.0, Some(done.clone()), None).unwrap();
            append("", "", 1.0, Some(failed.clone()), Some("offline".into())).unwrap();
            append("no audio", "No audio.", 1.0, None, None).unwrap();

            assert_eq!(remove_finished_recordings().unwrap(), 1);
            assert!(!Path::new(&done).exists());
            assert!(Path::new(&failed).exists());
            let entries = load_all().unwrap();
            let texts: Vec<&str> = entries.iter().map(|e| e.cleaned.as_str()).collect();
            assert_eq!(texts, ["No audio.", "", "Hi."]);
            let audio: Vec<_> = entries.iter().map(|e| e.audio_path.clone()).collect();
            assert_eq!(audio, [None, Some(failed), None]);
            assert_eq!(remove_finished_recordings().unwrap(), 0);
        });
    }

    /// Add an entry made `days` ago and return its recording.
    fn old_entry(name: &str, days: i64, error: Option<String>) -> String {
        let audio = recording(name, 0);
        let entry = append(name, name, 1.0, Some(audio.clone()), error).unwrap();
        with_locked_history(|entries| {
            let entry = entries.iter_mut().find(|e| e.id == entry.id).unwrap();
            let at = chrono::Local::now() - chrono::Duration::days(days);
            entry.created_at = at.to_rfc3339();
            Ok(((), true))
        })
        .unwrap();
        audio
    }

    #[test]
    fn old_dictations_expire_with_their_audio() {
        with_temp_history("expire", || {
            let old = old_entry("rec-1.wav", 8, None);
            let old_failed = old_entry("rec-2.wav", 8, Some("offline".into()));
            let recent = old_entry("rec-3.wav", 6, None);
            assert_eq!(prune(7).unwrap(), 2);
            assert!(!Path::new(&old).exists() && !Path::new(&old_failed).exists());
            assert!(Path::new(&recent).exists());
            assert_eq!(load_all().unwrap().len(), 1);
            assert_eq!(prune(7).unwrap(), 0);
        });
    }

    #[test]
    fn turning_history_off_keeps_only_failed_dictations() {
        with_temp_history("off", || {
            let done = old_entry("rec-1.wav", 0, None);
            let failed = old_entry("rec-2.wav", 40, Some("offline".into()));
            assert_eq!(prune(0).unwrap(), 1);
            assert!(!Path::new(&done).exists() && Path::new(&failed).exists());
            assert_eq!(load_all().unwrap()[0].audio_path.as_deref(), Some(&*failed));
        });
    }

    #[test]
    fn damaged_history_files_expire_too() {
        with_temp_history("expire-damaged", || {
            let path = history_path().unwrap();
            fs::write(&path, "not json, but it has my words in it").unwrap();
            assert_eq!(prune(7).unwrap(), 0);
            assert_eq!(crate::fs_util::corrupt_backups(&path, "history").len(), 1);
            prune(0).unwrap();
            assert!(crate::fs_util::corrupt_backups(&path, "history").is_empty());
        });
    }

    #[test]
    fn orphan_cleanup_keeps_linked_and_recent_recordings() {
        with_temp_history("orphans", || {
            let linked = recording("rec-1.wav", 7200);
            let orphan = recording("rec-2.wav", 7200);
            let recent = recording("rec-3.wav", 5);
            // Same file name under an old home folder still counts as linked.
            append("x", "X.", 0.5, Some("/old/home/rec-1.wav".into()), None).unwrap();
            assert_eq!(remove_orphan_recordings().unwrap(), 1);
            assert!(Path::new(&linked).exists() && Path::new(&recent).exists());
            assert!(!Path::new(&orphan).exists());
        });
    }

    #[test]
    fn orphan_cleanup_does_nothing_without_a_readable_history() {
        with_temp_history("orphans-damaged", || {
            let audio = recording("rec-1.wav", 7200);
            assert_eq!(remove_orphan_recordings().unwrap(), 0);
            fs::write(history_path().unwrap(), "{ not json").unwrap();
            assert!(remove_orphan_recordings().is_err());
            assert!(Path::new(&audio).exists());
        });
    }

    #[test]
    fn retry_fills_in_a_failed_entry_and_drops_its_recording() {
        with_temp_history("retry", || {
            let audio = recording("rec-1.wav", 0);
            let failed = append("", "", 3.0, Some(audio.clone()), Some("offline".into())).unwrap();
            let kept = complete_retry(&failed.id, "hi", "Hi.", true)
                .unwrap()
                .unwrap();
            assert_eq!((kept.cleaned.as_str(), kept.error), ("Hi.", None));
            assert!(Path::new(&audio).exists());

            let done = complete_retry(&failed.id, "hi", "Hi.", false)
                .unwrap()
                .unwrap();
            assert_eq!(done.audio_path, None);
            assert!(!Path::new(&audio).exists());
            assert_eq!(find(&failed.id).unwrap(), Some(done));
            assert_eq!(complete_retry("nope", "a", "A.", false).unwrap(), None);
        });
    }

    #[test]
    fn new_ids_are_unique_in_sequence() {
        let a = new_id();
        let b = new_id();
        assert_ne!(a, b);
    }
}
