use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{anyhow, Context, Result};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex::{NoExpand, Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

const MAX_REPLACEMENTS: usize = 200;
const MAX_PROMPT_CHARS: usize = 800;
/// Learned words are kept few: too many hints make Whisper less accurate.
const MAX_LEARNED: usize = 50;
const MAX_LEARNED_PROMPT_CHARS: usize = 300;
/// Fixes of the same word before it is replaced automatically.
const REPLACE_AFTER: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Replacement {
    pub from: String,
    pub to: String,
}

/// A word the user fixed after a dictation (see `learn.rs`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Learned {
    pub heard: String,
    pub word: String,
    /// How often the user made this fix.
    pub times: u32,
    /// `heard` is a normal word like "cloud", so it is never replaced automatically.
    #[serde(default)]
    pub common: bool,
}

impl Learned {
    fn is(&self, heard: &str, word: &str) -> bool {
        self.word == word && self.heard.to_lowercase() == heard.to_lowercase()
    }

    pub fn replaces(&self) -> bool {
        self.times >= REPLACE_AFTER && !self.common
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DictionaryFile {
    #[serde(default)]
    replacements: Vec<Replacement>,
    /// Oldest first.
    #[serde(default)]
    learned: Vec<Learned>,
    /// The file exists but couldn't be read, so saving now would wipe it.
    #[serde(skip)]
    unread: bool,
}

static DICT: Lazy<Mutex<DictionaryFile>> = Lazy::new(|| Mutex::new(DictionaryFile::load()));

/// Bumped whenever the dictionary mutates, so the compiled-regex cache rebuilds lazily.
static DICT_GEN: AtomicU64 = AtomicU64::new(0);

struct CompiledReplacement {
    re: Regex,
    to: String,
}

/// `(generation, compiled)` — rebuilt only when `DICT_GEN` changes, so we don't recompile
/// every regex on every transcription.
static REGEX_CACHE: Lazy<Mutex<(u64, Vec<CompiledReplacement>)>> =
    Lazy::new(|| Mutex::new((u64::MAX, Vec::new())));

fn bump_dictionary_generation() {
    DICT_GEN.fetch_add(1, Ordering::Release);
}

/// Compile each replacement into a `\b…\b` regex once.
fn compile_replacements(dict: &DictionaryFile) -> Vec<CompiledReplacement> {
    let mut ordered: Vec<Replacement> = dict
        .replacements
        .iter()
        .filter(|r| !r.from.is_empty() && !r.from.eq_ignore_ascii_case(&r.to))
        .cloned()
        .collect();
    // The user's own corrections win over learned ones.
    let learned: Vec<Replacement> = dict
        .learned
        .iter()
        .filter(|l| l.replaces())
        .filter(|l| {
            !ordered
                .iter()
                .any(|r| r.from.eq_ignore_ascii_case(&l.heard))
        })
        .map(|l| Replacement {
            from: l.heard.clone(),
            to: l.word.clone(),
        })
        .collect();
    ordered.extend(learned);
    // Longest `from` first so multi-word phrases win over their sub-words.
    ordered.sort_by_key(|r| std::cmp::Reverse(r.from.len()));

    let mut compiled = Vec::new();
    for rep in ordered {
        if is_ambiguous_common_word(&rep.from) && !rep.from.contains(' ') {
            continue;
        }
        let pattern = format!(r"(?i)\b{}\b", regex::escape(&rep.from));
        if let Ok(re) = RegexBuilder::new(&pattern).build() {
            compiled.push(CompiledReplacement { re, to: rep.to });
        }
    }
    compiled
}

impl DictionaryFile {
    fn load() -> Self {
        match dictionary_path() {
            Some(path) => Self::read(&path).unwrap_or_else(|e| {
                tracing::warn!("{:?}", e);
                Self {
                    unread: true,
                    ..Self::default()
                }
            }),
            None => Self::default(),
        }
    }

    /// A missing file is an empty dictionary, and so is a damaged one once it is
    /// backed up. A file that can't be read is an error.
    fn read(path: &Path) -> Result<Self> {
        let raw = match fs::read(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        Ok(serde_json::from_slice(&raw).unwrap_or_else(|e| {
            tracing::warn!("dictionary parse failed at {}: {:?}", path.display(), e);
            crate::fs_util::backup_corrupt_file(path, "dictionary");
            Self::default()
        }))
    }

    /// Call before any change: retries a failed read, so saving never replaces
    /// words that were never loaded.
    fn ensure_read(&mut self, path: Option<PathBuf>) -> Result<()> {
        if self.unread {
            *self = Self::read(&path.ok_or_else(|| anyhow!("no dictionary path"))?)?;
            bump_dictionary_generation();
        }
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let path = dictionary_path().ok_or_else(|| anyhow!("no dictionary path"))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).context("create dictionary dir")?;
        }
        let json = serde_json::to_string_pretty(self)?;
        crate::fs_util::write_atomic(&path, &json).context("write dictionary")
    }

    fn upsert_replacement(&mut self, from: String, to: String) {
        if let Some(existing) = self
            .replacements
            .iter_mut()
            .find(|r| r.from.eq_ignore_ascii_case(&from))
        {
            existing.to = to;
            return;
        }
        self.replacements.push(Replacement { from, to });
        if self.replacements.len() > MAX_REPLACEMENTS {
            let overflow = self.replacements.len() - MAX_REPLACEMENTS;
            self.replacements.drain(0..overflow);
        }
    }

    /// Returns whether there is something new to tell the user: a new word, or a word
    /// that is replaced automatically from now on.
    fn learn(&mut self, heard: &str, word: &str, common: bool) -> bool {
        // Changed back: the earlier fix was a mistake.
        if let Some(i) = self.learned.iter().position(|l| l.is(word, heard)) {
            self.learned.remove(i);
            return false;
        }
        let times = match self.learned.iter().position(|l| l.is(heard, word)) {
            Some(i) => self.learned.remove(i).times + 1,
            None => 1,
        };
        // One spelling per misheard word: the latest.
        let key = heard.to_lowercase();
        self.learned.retain(|l| l.heard.to_lowercase() != key);
        self.learned.push(Learned {
            heard: heard.to_string(),
            word: word.to_string(),
            times,
            common,
        });
        if self.learned.len() > MAX_LEARNED {
            self.learned.remove(0);
        }
        times == 1 || (times == REPLACE_AFTER && !common)
    }

    /// Take back one fix.
    // Learned words can be undone from the pill only on macOS.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn unlearn(&mut self, heard: &str, word: &str) {
        if let Some(i) = self.learned.iter().position(|l| l.is(heard, word)) {
            self.learned[i].times -= 1;
            if self.learned[i].times == 0 {
                self.learned.remove(i);
            }
        }
    }

    /// The newest learned words that are not in `prompt` yet.
    fn learned_prompt(&self, prompt: &str) -> String {
        let mut words: Vec<&str> = Vec::new();
        let mut len = 0;
        for word in self.learned.iter().rev().map(|l| l.word.as_str()) {
            if prompt.contains(word) || words.contains(&word) {
                continue;
            }
            len += word.chars().count() + 2;
            if len > MAX_LEARNED_PROMPT_CHARS {
                break;
            }
            words.push(word);
        }
        words.join(", ")
    }
}

pub fn apply_replacements(text: &str) -> String {
    with_replacements(|replacements| {
        let mut out = text.to_string();
        for rep in replacements {
            // `replace_all` only allocates when the rule actually matches.
            if let Cow::Owned(replaced) = rep.re.replace_all(&out, NoExpand(&rep.to)) {
                out = replaced;
            }
        }
        out
    })
}

/// How many words `apply_replacements` corrects in a text.
pub fn count_corrections(text: &str) -> usize {
    with_replacements(|replacements| {
        replacements
            .iter()
            .flat_map(|rep| rep.re.find_iter(text).filter(|m| m.as_str() != rep.to))
            .count()
    })
}

fn with_replacements<T>(work: impl FnOnce(&[CompiledReplacement]) -> T) -> T {
    let generation = DICT_GEN.load(Ordering::Acquire);
    let mut cache = REGEX_CACHE.lock();
    if cache.0 != generation {
        cache.1 = compile_replacements(&DICT.lock());
        cache.0 = generation;
    }
    work(&cache.1)
}

pub fn add_replacement(from: &str, to: &str) -> Result<()> {
    let from = from.trim();
    let to = to.trim();
    if from.is_empty() || to.is_empty() {
        return Err(anyhow!("both heard and wanted text are required"));
    }
    if from.eq_ignore_ascii_case(to) {
        return Err(anyhow!("heard and wanted text must differ"));
    }
    let mut dict = DICT.lock();
    dict.ensure_read(dictionary_path())?;
    dict.upsert_replacement(from.to_string(), to.to_string());
    dict.save()?;
    drop(dict);
    bump_dictionary_generation();
    Ok(())
}

pub fn list_replacements() -> Vec<Replacement> {
    DICT.lock().replacements.clone()
}

pub fn delete_replacement(from: &str) -> Result<bool> {
    let key = from.trim();
    if key.is_empty() {
        return Ok(false);
    }
    let mut dict = DICT.lock();
    dict.ensure_read(dictionary_path())?;
    let before = dict.replacements.len();
    dict.replacements
        .retain(|r| !r.from.eq_ignore_ascii_case(key));
    if dict.replacements.len() == before {
        return Ok(false);
    }
    dict.save()?;
    drop(dict);
    bump_dictionary_generation();
    Ok(true)
}

/// Change the learned words and save them.
fn change_learned<T>(change: impl FnOnce(&mut DictionaryFile) -> T) -> Result<T> {
    let mut dict = DICT.lock();
    dict.ensure_read(dictionary_path())?;
    let result = change(&mut dict);
    dict.save()?;
    drop(dict);
    bump_dictionary_generation();
    Ok(result)
}

/// Remember a fix the user made. Returns whether it is news to the user.
pub fn learn(heard: &str, word: &str, common: bool) -> Result<bool> {
    change_learned(|dict| dict.learn(heard, word, common))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn unlearn(heard: &str, word: &str) -> Result<()> {
    change_learned(|dict| dict.unlearn(heard, word))
}

pub fn delete_learned(heard: &str, word: &str) -> Result<()> {
    change_learned(|dict| dict.learned.retain(|l| !l.is(heard, word)))
}

/// Newest first.
pub fn list_learned() -> Vec<Learned> {
    DICT.lock().learned.iter().rev().cloned().collect()
}

pub fn learned_prompt(prompt: &str) -> String {
    DICT.lock().learned_prompt(prompt)
}

pub fn whisper_prompt() -> String {
    let dict = DICT.lock();
    let mut words: Vec<String> = dict
        .replacements
        .iter()
        .map(|r| r.to.trim().to_string())
        .filter(|w| !w.is_empty())
        .collect();
    words.sort_by_key(|w| w.to_ascii_lowercase());
    words.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    if words.is_empty() {
        return String::new();
    }

    let mut out = words[0].clone();
    for word in words.iter().skip(1) {
        if out.len() + word.len() + 2 > MAX_PROMPT_CHARS {
            break;
        }
        out.push_str(", ");
        out.push_str(word);
    }
    out.push('.');
    out
}

/// Words a single-word replacement is skipped for, to avoid clobbering ordinary
/// English (e.g. "cloud" in weather talk). Multi-word phrases are still applied.
fn is_ambiguous_common_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "cloud"
            | "clouds"
            | "son"
            | "sun"
            | "piece"
            | "peace"
            | "right"
            | "write"
            | "read"
            | "red"
            | "bear"
            | "bare"
            | "rain"
            | "reign"
            | "mail"
            | "male"
            | "sale"
            | "sail"
            | "code"
    )
}

fn dictionary_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("DICTAFLOW_DICTIONARY_PATH") {
        return Some(PathBuf::from(path));
    }
    Some(crate::fs_util::app_dir()?.join("dictionary.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_replacement_rejects_empty_or_identical() {
        assert!(add_replacement("", "Claude").is_err());
        assert!(add_replacement("cloud", "").is_err());
        assert!(add_replacement("Claude", "Claude").is_err());
    }

    #[test]
    fn preserves_literal_cloud_in_cleanup() {
        let mut dict = DictionaryFile::default();
        dict.replacements.push(Replacement {
            from: "cloud".into(),
            to: "Claude".into(),
        });
        let ordered = dict.replacements;
        let mut out = "This is a cloud in the sky.".to_string();
        for rep in ordered {
            if is_ambiguous_common_word(&rep.from) && !rep.from.contains(' ') {
                continue;
            }
            let pattern = format!(r"(?i)\b{}\b", regex::escape(&rep.from));
            let re = RegexBuilder::new(&pattern).build().unwrap();
            out = re.replace_all(&out, NoExpand(&rep.to)).into_owned();
        }
        assert_eq!(out, "This is a cloud in the sky.");
    }

    #[test]
    fn applies_phrase_cloud_replacement() {
        let pattern = format!(r"(?i)\b{}\b", regex::escape("use cloud"));
        let re = RegexBuilder::new(&pattern).build().unwrap();
        let out = re.replace_all("Let's use cloud for AI", NoExpand("use Claude"));
        assert_eq!(out, "Let's use Claude for AI");
    }

    #[test]
    fn apply_replacement_is_case_insensitive() {
        let rep = Replacement {
            from: "draught".into(),
            to: "Draft".into(),
        };
        let pattern = format!(r"(?i)\b{}\b", regex::escape(&rep.from));
        let re = RegexBuilder::new(&pattern).build().unwrap();
        let out = re.replace_all("Save the draught", rep.to.as_str());
        assert_eq!(out, "Save the Draft");
    }

    #[test]
    fn replacement_preserves_dollar_signs() {
        let rep = Replacement {
            from: "price".into(),
            to: "$5".into(),
        };
        let mut dict = DictionaryFile::default();
        dict.replacements.push(rep);
        drop(dict);
        // apply via same regex path as production
        let pattern = format!(r"(?i)\b{}\b", regex::escape("price"));
        let re = RegexBuilder::new(&pattern).build().unwrap();
        let out = re.replace_all("The price is good", NoExpand("$5"));
        assert_eq!(out, "The $5 is good");
    }

    fn replace(dict: &DictionaryFile, text: &str) -> String {
        compile_replacements(dict)
            .iter()
            .fold(text.to_string(), |out, rep| {
                rep.re.replace_all(&out, NoExpand(&rep.to)).into_owned()
            })
    }

    #[test]
    fn a_learned_word_is_replaced_from_the_second_fix_on() {
        let mut dict = DictionaryFile::default();
        assert!(dict.learn("Mackenzie", "McKenzie", false));
        assert_eq!(dict.learned_prompt(""), "McKenzie");
        assert_eq!(replace(&dict, "Ask Mackenzie."), "Ask Mackenzie.");

        assert!(dict.learn("mackenzie", "McKenzie", false));
        assert_eq!(replace(&dict, "Ask Mackenzie."), "Ask McKenzie.");
        assert!(!dict.learn("Mackenzie", "McKenzie", false));

        dict.learned[0].times = 2;
        dict.unlearn("Mackenzie", "McKenzie");
        assert_eq!(replace(&dict, "Ask Mackenzie."), "Ask Mackenzie.");
        dict.unlearn("Mackenzie", "McKenzie");
        assert!(dict.learned.is_empty());
    }

    #[test]
    fn a_normal_word_is_never_replaced_by_a_learned_one() {
        let mut dict = DictionaryFile::default();
        assert!(dict.learn("rest", "Rust", true));
        assert!(!dict.learn("rest", "Rust", true));
        assert_eq!(replace(&dict, "the rest of it"), "the rest of it");
    }

    #[test]
    fn learned_words_give_way_to_newer_fixes_and_to_the_users_own() {
        let mut dict = DictionaryFile::default();
        dict.learn("Shawn", "Shaun", false);
        dict.learn("Shawn", "Sean", false);
        dict.learn("Shawn", "Sean", false);
        assert_eq!(dict.learned.len(), 1);
        assert_eq!(replace(&dict, "Shawn"), "Sean");
        dict.upsert_replacement("shawn".into(), "SHAWN".into());
        assert_eq!(replace(&dict, "Shawn"), "Sean");
        dict.upsert_replacement("shawn".into(), "Shane".into());
        assert_eq!(replace(&dict, "Shawn"), "Shane");

        // Changing the word back forgets it.
        assert!(!dict.learn("Sean", "Shawn", false));
        assert!(dict.learned.is_empty());
    }

    #[test]
    fn only_the_newest_learned_words_are_kept_and_hinted() {
        let mut dict = DictionaryFile::default();
        for i in 0..60 {
            dict.learn(&format!("heard{i}"), &format!("Word{i}"), false);
        }
        assert_eq!(dict.learned.len(), MAX_LEARNED);
        let prompt = dict.learned_prompt("Word59, Other");
        assert!(prompt.starts_with("Word58, Word57"));
        assert!(prompt.len() <= MAX_LEARNED_PROMPT_CHARS);
    }

    #[test]
    fn dictionaries_from_older_versions_still_load() {
        let old = r#"{"replacements":[{"from":"a","to":"b"}]}"#;
        let dict: DictionaryFile = serde_json::from_str(old).unwrap();
        assert_eq!((dict.replacements.len(), dict.learned.len()), (1, 0));
    }

    fn temp_dictionary(label: &str) -> PathBuf {
        let dir = crate::fs_util::app_dir().unwrap().join(label);
        fs::create_dir_all(&dir).unwrap();
        dir.join("dictionary.json")
    }

    #[test]
    fn damaged_dictionary_is_backed_up() {
        let path = temp_dictionary("damaged-dictionary");
        fs::write(&path, "{ not json").unwrap();
        assert!(DictionaryFile::read(&path).unwrap().replacements.is_empty());
        assert!(!path.exists());
        let backups: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(backups.len(), 1);
        let backup = backups[0].as_ref().unwrap().path();
        assert_eq!(fs::read_to_string(backup).unwrap(), "{ not json");
    }

    #[test]
    fn unreadable_dictionary_blocks_changes_until_it_can_be_read() {
        // A folder in place of the file gives a read error on every platform.
        let path = temp_dictionary("unreadable-dictionary");
        fs::create_dir_all(&path).unwrap();
        let mut dict = DictionaryFile {
            unread: true,
            ..Default::default()
        };
        assert!(dict.ensure_read(Some(path.clone())).is_err());
        assert!(dict.unread && path.is_dir());

        fs::remove_dir(&path).unwrap();
        fs::write(&path, r#"{"replacements":[{"from":"a","to":"b"}]}"#).unwrap();
        dict.ensure_read(Some(path)).unwrap();
        assert_eq!(dict.replacements.len(), 1);
        assert!(!dict.unread);
    }

    #[test]
    fn delete_replacement_does_not_deadlock_while_listing() {
        use std::sync::mpsc;
        use std::thread;
        use std::time::{Duration, Instant};

        const KEY: &str = "_deadlock_test_";
        {
            let mut dict = DICT.lock();
            dict.replacements.retain(|r| r.from != KEY);
            dict.replacements.push(Replacement {
                from: KEY.into(),
                to: "ok".into(),
            });
        }

        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let _ = delete_replacement(KEY);
            let _ = tx.send(());
        });

        let start = Instant::now();
        loop {
            let _ = list_replacements();
            if rx.try_recv().is_ok() {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "delete_replacement deadlocked while holding DICT lock"
            );
            thread::sleep(Duration::from_millis(5));
        }
        handle.join().expect("delete thread panicked");
    }
}
