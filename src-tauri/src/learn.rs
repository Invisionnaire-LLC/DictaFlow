//! Learned words: when the user fixes a misheard word after a dictation, remember the
//! right spelling. Everything stays on this computer, and only the word pair is kept.
//!
//! `watch` looks at the text box a dictation was pasted into, for up to a minute. Edits
//! saved in History go through `from_edit`.

use std::collections::HashSet;
use std::ops::Range;

use tauri::AppHandle;

use crate::{dictionary, settings};

/// Longer texts are not compared; that would be a rewrite, not a fix.
const MAX_CHANGED_WORDS: usize = 300;
const MAX_WORD_CHARS: usize = 40;

/// A misheard word (or two or three) and what the user made of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub heard: String,
    pub word: String,
}

/// A word without the punctuation around it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    text: String,
    /// Its capital letter may only be there because a sentence starts.
    starts_sentence: bool,
}

fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    for line in text.replace('’', "'").lines() {
        let mut starts_sentence = true;
        for raw in line.split_whitespace() {
            let core = raw.trim_matches(|c: char| !c.is_alphanumeric());
            let core = core.strip_suffix("'s").unwrap_or(core);
            if !core.is_empty() {
                out.push(Word {
                    text: core.to_string(),
                    starts_sentence,
                });
                starts_sentence = false;
            }
            if raw.ends_with(['.', '?', '!', ':', '…']) {
                starts_sentence = true;
            }
        }
    }
    out
}

/// Where `part` is in `all`, looking from the end, where text is usually pasted.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn position_of(part: &[Word], all: &[Word]) -> Option<Range<usize>> {
    if part.is_empty() || part.len() > all.len() {
        return None;
    }
    (0..=all.len() - part.len())
        .rev()
        .map(|start| start..start + part.len())
        .find(|range| {
            all[range.clone()]
                .iter()
                .zip(part)
                .all(|(a, b)| a.text == b.text)
        })
}

/// Lowercase letters and digits only, so "Code Forge" and "CodeForge" compare equal.
fn letters(words: &[Word]) -> Vec<char> {
    words
        .iter()
        .flat_map(|w| w.text.chars())
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let substitute = diagonal + usize::from(x != y);
            diagonal = row[j + 1];
            row[j + 1] = substitute.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Close enough in spelling to be the same word heard wrong.
fn alike(a: &[Word], b: &[Word]) -> bool {
    let (a, b) = (letters(a), letters(b));
    let longest = a.len().max(b.len());
    // Under half of the letters may differ: "numb pie" is "numpy", "Friday" isn't "Sunday".
    a.len().abs_diff(b.len()) * 2 < longest && edit_distance(&a, &b) * 2 < longest
}

struct Comparison {
    /// Words that changed into similar ones, as ranges in the old and the new text.
    changed: Vec<(Range<usize>, Range<usize>)>,
    /// How many words of the dictation are still there, changed or not.
    kept: usize,
}

/// Line up two texts word by word. Only similar words are paired; anything else counts as
/// removed or added. `None` when too much changed to compare.
fn compare(old: &[Word], new: &[Word], dictated: &Range<usize>) -> Option<Comparison> {
    const REMOVE_OR_ADD: usize = 2;
    /// Old and new word counts of one step: also "code forge" for "CodeForge".
    const STEPS: [(usize, usize); 5] = [(1, 1), (2, 1), (1, 2), (3, 1), (1, 3)];

    let same = |(a, b): &(&Word, &Word)| a.text == b.text;
    let start = old.iter().zip(new).take_while(same).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(same)
        .count();
    let (a, b) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    if a.len() > MAX_CHANGED_WORDS || b.len() > MAX_CHANGED_WORDS {
        return None;
    }

    // best[i][j]: the lowest cost to turn a[i..] into b[j..], and the first step there.
    let mut best = vec![vec![(0usize, (0usize, 0usize)); b.len() + 1]; a.len() + 1];
    for i in (0..=a.len()).rev() {
        for j in (0..=b.len()).rev() {
            if i == a.len() && j == b.len() {
                continue;
            }
            let mut choice = (usize::MAX, (0, 0));
            let mut offer = |cost: usize, step: (usize, usize)| {
                if cost < choice.0 {
                    choice = (cost, step);
                }
            };
            for (x, y) in STEPS {
                if i + x > a.len() || j + y > b.len() {
                    continue;
                }
                let rest = best[i + x][j + y].0;
                if (x, y) == (1, 1) && a[i].text == b[j].text {
                    offer(rest, (x, y));
                } else if alike(&a[i..i + x], &b[j..j + y]) {
                    offer(rest + x + y - 1, (x, y));
                }
            }
            if i < a.len() {
                offer(best[i + 1][j].0 + REMOVE_OR_ADD, (1, 0));
            }
            if j < b.len() {
                offer(best[i][j + 1].0 + REMOVE_OR_ADD, (0, 1));
            }
            best[i][j] = choice;
        }
    }

    let inside = |range: &Range<usize>| range.start >= dictated.start && range.end <= dictated.end;
    let mut result = Comparison {
        changed: Vec::new(),
        kept: dictated.clone().filter(|i| *i < start).count()
            + dictated.clone().filter(|i| *i >= old.len() - end).count(),
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let (x, y) = best[i][j].1;
        let (from, to) = (start + i..start + i + x, start + j..start + j + y);
        if x > 0 && y > 0 && inside(&from) {
            result.kept += x;
            if (x, y) != (1, 1) || a[i].text != b[j].text {
                result.changed.push((from, to));
            }
        }
        (i, j) = (i + x, j + y);
    }
    Some(result)
}

/// How many misheard words were fixed. A capital more or less is editing, unless it is
/// inside, as in "GitHub".
fn count_fixes(old: &[Word], new: &[Word], dictated: &Range<usize>) -> usize {
    let Some(comparison) = compare(old, new, dictated) else {
        return 0;
    };
    comparison
        .changed
        .into_iter()
        .map(|(from, to)| (&old[from], &new[to]))
        .filter(|(from, to)| {
            from.len() != to.len() || letters(from) != letters(to) || has_inner_capital(&joined(to))
        })
        .count()
}

/// How many misheard words an edit in History fixed.
pub fn fixes_in_edit(before: &str, after: &str) -> usize {
    let (old, new) = (words(before), words(after));
    count_fixes(&old, &new, &(0..old.len()))
}

fn joined(words: &[Word]) -> String {
    let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    texts.join(" ")
}

/// Whether every part is a word from the dictionary. `ordinary` has lowercase words.
fn is_ordinary(text: &str, ordinary: &HashSet<String>) -> bool {
    text.split(' ')
        .all(|part| ordinary.contains(&part.to_lowercase()))
}

/// "walk" and "walked": grammar, not a misheard word.
fn is_inflection(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    long.strip_prefix(short.as_str())
        .is_some_and(|rest| matches!(rest, "s" | "es" | "d" | "ed" | "ing" | "r" | "er" | "ly"))
}

/// A capital after the first letter, as in "GitHub", but not a word in all capitals.
fn has_inner_capital(text: &str) -> bool {
    text.split(' ').any(|part| {
        part.chars().skip(1).any(char::is_uppercase) && part.chars().any(char::is_lowercase)
    })
}

/// Whether a changed word is worth learning: names and terms, not normal editing.
fn is_worth_learning(old: &[Word], new: &[Word], ordinary: &HashSet<String>) -> bool {
    let (heard, word) = (joined(old), joined(new));
    let only_letters = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphabetic())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let has_digits = |text: &str| text.chars().any(|c| c.is_ascii_digit());
    if word.chars().filter(|c| c.is_alphabetic()).count() < 3
        || heard.chars().count() > MAX_WORD_CHARS
        || word.chars().count() > MAX_WORD_CHARS
        || word.contains(['/', '\\', '@'])
        || is_inflection(&heard, &word)
    {
        return false;
    }
    let same_letters = only_letters(&heard) == only_letters(&word);
    if same_letters && (has_digits(&heard) || has_digits(&word)) {
        return false; // "GPT-4" to "GPT-5"
    }

    let capital = |text: &str| text.starts_with(char::is_uppercase);
    if is_ordinary(&word, ordinary) {
        // "rest" to "Rust" is a name; "their" to "there" and "then" to "Then" are not. At
        // the start of a sentence the capital says nothing, unless a name was there before.
        let became_name = !same_letters
            && capital(&word)
            && (!new[0].starts_sentence || !is_ordinary(&heard, ordinary));
        return has_inner_capital(&word) || became_name;
    }
    // One normal word turned into an unknown lowercase one is most likely a typo.
    let lowercase = !word.chars().any(char::is_uppercase);
    !(lowercase && old.len() == 1 && is_ordinary(&heard, ordinary))
}

/// The words worth learning, and whether each misheard one is a normal word.
fn fixes(
    old: &[Word],
    new: &[Word],
    dictated: &Range<usize>,
    find_ordinary: impl FnOnce(Vec<String>) -> HashSet<String>,
) -> Vec<(Fix, bool)> {
    let Some(comparison) = compare(old, new, dictated) else {
        return Vec::new();
    };
    if comparison.changed.is_empty() {
        return Vec::new();
    }
    let ordinary = find_ordinary(
        comparison
            .changed
            .iter()
            .flat_map(|(from, to)| old[from.clone()].iter().chain(&new[to.clone()]))
            .map(|w| w.text.to_lowercase())
            .collect(),
    );
    comparison
        .changed
        .into_iter()
        .map(|(from, to)| (&old[from], &new[to]))
        .filter(|(from, to)| is_worth_learning(from, to, &ordinary))
        .map(|(from, to)| {
            let heard = joined(from);
            // Two normal words in a row, like "code forge", are safe to replace.
            let common = from.len() == 1 && is_ordinary(&heard, &ordinary);
            let word = joined(to);
            (Fix { heard, word }, common)
        })
        .collect()
}

fn enabled() -> bool {
    settings::Settings::load().learns_words()
}

/// Remember the fixes. Returns those with something new to tell the user.
fn remember(fixes: &[(Fix, bool)]) -> Vec<Fix> {
    let mut news = Vec::new();
    for (fix, common) in fixes {
        match dictionary::learn(&fix.heard, &fix.word, *common) {
            Ok(true) => news.push(fix.clone()),
            Ok(false) => {}
            Err(e) => tracing::warn!("could not save a learned word: {:?}", e),
        }
    }
    // Never log the words themselves.
    if !news.is_empty() {
        tracing::info!("learned {} word(s)", news.len());
    }
    news
}

/// Learn from a dictation edited in History. Returns the words learned.
pub fn from_edit(app: &AppHandle, before: &str, after: &str) -> Vec<String> {
    if !enabled() {
        return Vec::new();
    }
    let (old, new) = (words(before), words(after));
    let fixes = fixes(&old, &new, &(0..old.len()), |w| ordinary_words(app, w));
    remember(&fixes).into_iter().map(|f| f.word).collect()
}

/// Which of these lowercase words are in the dictionary that comes with macOS.
#[cfg(target_os = "macos")]
fn ordinary_words(app: &AppHandle, words: Vec<String>) -> HashSet<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let all: HashSet<String> = words.iter().cloned().collect();
    // The spell checker is only for the main thread.
    let sent = app.run_on_main_thread(move || {
        let _ = tx.send(words.into_iter().filter(|w| spelled_right(w)).collect());
    });
    // Without an answer, count them all as normal words, so little is learned.
    sent.ok()
        .and_then(|()| rx.recv_timeout(std::time::Duration::from_secs(5)).ok())
        .unwrap_or(all)
}

/// Without a spell checker, count everything as a normal word: only spellings with
/// unusual capitals, like "GitHub", are learned then.
#[cfg(not(target_os = "macos"))]
fn ordinary_words(_app: &AppHandle, words: Vec<String>) -> HashSet<String> {
    words.into_iter().collect()
}

#[cfg(target_os = "macos")]
#[allow(deprecated, unexpected_cfgs)]
fn spelled_right(word: &str) -> bool {
    use cocoa::base::{id, nil, BOOL, NO, YES};
    use cocoa::foundation::{NSRange, NSString};
    use objc::rc::{autoreleasepool, StrongPtr};
    use objc::{class, msg_send, sel, sel_impl};

    autoreleasepool(|| unsafe {
        let string = |s: &str| StrongPtr::new(NSString::alloc(nil).init_str(s));
        let checker: id = msg_send![class!(NSSpellChecker), sharedSpellChecker];
        let available: id = msg_send![checker, availableLanguages];
        let word = string(word);
        ["en", "es"].into_iter().any(|language| {
            let language = string(language);
            let known: BOOL = msg_send![available, containsObject: *language];
            if known != YES {
                return false;
            }
            let mistake: NSRange = msg_send![
                checker,
                checkSpellingOfString: *word
                startingAt: 0isize
                language: *language
                wrap: NO
                inSpellDocumentWithTag: 0isize
                wordCount: std::ptr::null_mut::<isize>()
            ];
            mistake.length == 0
        })
    })
}

#[cfg(target_os = "macos")]
pub use watching::{stop_watching, undo, watch};

#[cfg(target_os = "macos")]
mod watching {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use objc::rc::autoreleasepool;
    use parking_lot::Mutex;
    use tauri::AppHandle;

    use super::*;
    use crate::{current_state, hud_learned, hud_notice, paste, state::AppState, stats};

    const WATCH_FOR: Duration = Duration::from_secs(60);
    const LOOK_EVERY: Duration = Duration::from_millis(400);
    /// How long an edit must stay the same before it counts as finished.
    const SETTLED: Duration = Duration::from_secs(4);
    /// Looks in a row that may fail before the text counts as gone.
    const MAX_MISSES: u32 = 3;

    /// Changes when a new watch starts or the current one has to end.
    static WATCH: AtomicU64 = AtomicU64::new(0);

    /// What the pill last announced, for its Undo button, and the app it happened in.
    static ANNOUNCED: Mutex<(Vec<Fix>, Option<i32>)> = Mutex::new((Vec::new(), None));

    /// Watch the text box `text` was just pasted into, and learn from fixes made there.
    /// `dictation` is its id in the statistics.
    pub fn watch(app: &AppHandle, text: &str, pid: Option<i32>, dictation: String) {
        let id = WATCH.fetch_add(1, Ordering::SeqCst) + 1;
        let Some(pid) = pid else { return };
        if !enabled() || paste::is_terminal(pid) {
            return;
        }
        let (app, pasted) = (app.clone(), words(text));
        thread::spawn(move || {
            if let Some(fixed) = run(&app, &pasted, pid, id) {
                stats::checked(&dictation, fixed);
            }
        });
    }

    /// A new dictation is starting: take what was fixed so far, and stop looking.
    pub fn stop_watching() {
        WATCH.fetch_add(1, Ordering::SeqCst);
    }

    fn field_texts(pid: i32) -> Vec<Vec<Word>> {
        autoreleasepool(|| paste::field_texts(pid))
            .iter()
            .map(|text| words(text))
            .collect()
    }

    /// Returns how many misheard words were fixed, or `None` if the text can't be read.
    fn run(app: &AppHandle, pasted: &[Word], pid: i32, id: u64) -> Option<usize> {
        // Some apps take a moment to report the pasted text.
        let Some((before, dictated)) = (0..5).find_map(|_| {
            thread::sleep(Duration::from_millis(150));
            field_texts(pid)
                .into_iter()
                .find_map(|field| position_of(pasted, &field).map(|range| (field, range)))
        }) else {
            tracing::debug!("learned words: this text box can't be read");
            return None;
        };

        let started = Instant::now();
        let mut latest = before.clone();
        let mut changed_at = None;
        let mut learned: Vec<(Fix, bool)> = Vec::new();
        let mut misses = 0;
        loop {
            thread::sleep(LOOK_EVERY);
            // Once sent or cleared, the text is gone, and the last look counts.
            let still_there = field_texts(pid).into_iter().find(|field| {
                compare(&before, field, &dictated).is_some_and(|c| c.kept * 2 >= dictated.len())
            });
            match still_there {
                Some(field) => {
                    misses = 0;
                    if field != latest {
                        latest = field;
                        changed_at = Some(Instant::now());
                    }
                }
                None => misses += 1,
            }
            let over = misses >= MAX_MISSES
                || started.elapsed() > WATCH_FOR
                || WATCH.load(Ordering::SeqCst) != id
                || autoreleasepool(paste::target_in_front) != Some(pid);
            if changed_at.is_some_and(|at| over || at.elapsed() > SETTLED) {
                changed_at = None;
                let now = fixes(&before, &latest, &dictated, |w| ordinary_words(app, w));
                learned = update(app, learned, now, pid);
            }
            if over {
                return Some(count_fixes(&before, &latest, &dictated));
            }
        }
    }

    /// Learn what is new, and take back what the user changed again since the last time.
    fn update(
        app: &AppHandle,
        learned: Vec<(Fix, bool)>,
        now: Vec<(Fix, bool)>,
        pid: i32,
    ) -> Vec<(Fix, bool)> {
        if !enabled() {
            return learned;
        }
        for (fix, _) in learned.iter().filter(|fix| !now.contains(fix)) {
            forget(fix);
        }
        let new: Vec<_> = now
            .iter()
            .filter(|fix| !learned.contains(fix))
            .cloned()
            .collect();
        let news = remember(&new);
        if !news.is_empty() {
            announce(app, news, pid);
        }
        now
    }

    fn forget(fix: &Fix) {
        if let Err(e) = dictionary::unlearn(&fix.heard, &fix.word) {
            tracing::warn!("could not take back a learned word: {:?}", e);
        }
    }

    fn announce(app: &AppHandle, news: Vec<Fix>, pid: i32) {
        let words: Vec<&str> = news.iter().map(|fix| fix.word.as_str()).collect();
        let words = words.join(", ");
        crate::emit_learned_changed(app);
        // The pill is busy during a dictation.
        while current_state(app) != AppState::Idle {
            thread::sleep(Duration::from_millis(300));
        }
        *ANNOUNCED.lock() = (news, Some(pid));
        hud_learned(app, words);
    }

    /// The pill's Undo button.
    pub fn undo(app: &AppHandle) {
        let (fixes, pid) = std::mem::take(&mut *ANNOUNCED.lock());
        fixes.iter().for_each(forget);
        crate::emit_learned_changed(app);
        // The click brought DictaFlow forward; go back to where the user was typing.
        paste::activate(pid);
        hud_notice(app, "Undone");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the spell checker.
    const ORDINARY: &str = "send it to please the a an is was in on my new use for with and \
        their there then they rest rust cloud code forge type script walk walked say said \
        not every one everyone air good very meeting monday tuesday works great use cuddle \
        numb pie test web site website tomorrow this that version we shipped mail";

    fn learned(before: &str, after: &str) -> Vec<(String, String, bool)> {
        learned_in(before, before, after)
    }

    fn learned_in(pasted: &str, before: &str, after: &str) -> Vec<(String, String, bool)> {
        let (old, new) = (words(before), words(after));
        let dictated = position_of(&words(pasted), &old).unwrap();
        let known: HashSet<String> = ORDINARY.split_whitespace().map(str::to_string).collect();
        fixes(&old, &new, &dictated, |w| {
            w.into_iter().filter(|w| known.contains(w)).collect()
        })
        .into_iter()
        .map(|(f, common)| (f.heard, f.word, common))
        .collect()
    }

    fn one(heard: &str, word: &str, common: bool) -> Vec<(String, String, bool)> {
        vec![(heard.into(), word.into(), common)]
    }

    #[test]
    fn counts_misheard_words_but_not_editing() {
        let fixed = |before: &str, after: &str| fixes_in_edit(before, after);
        assert_eq!(fixed("send it to numb pie", "send it to numpy"), 1);
        assert_eq!(
            fixed("open git hub and code forge", "open GitHub and CodeForge"),
            2
        );
        assert_eq!(fixed("open github now", "open GitHub now"), 1);
        assert_eq!(fixed("then send it", "Then send it, please."), 0);
        assert_eq!(fixed("send it on Friday", "send it on Sunday or never"), 0);
        assert_eq!(fixed("", "new text"), 0);
    }

    #[test]
    fn learns_names_and_terms() {
        assert_eq!(
            learned("Send it to Mackenzie.", "Send it to McKenzie."),
            one("Mackenzie", "McKenzie", false)
        );
        assert_eq!(
            learned("Mackenzie's meeting", "McKenzie’s meeting"),
            one("Mackenzie", "McKenzie", false)
        );
        assert_eq!(
            learned("use code forge for this", "use CodeForge for this"),
            one("code forge", "CodeForge", false)
        );
        assert_eq!(
            learned("the numb pie test", "the numpy test"),
            one("numb pie", "numpy", false)
        );
        assert_eq!(
            learned("the typescript code", "the TypeScript code"),
            one("typescript", "TypeScript", false)
        );
    }

    #[test]
    fn a_misheard_normal_word_is_marked_as_one() {
        assert_eq!(
            learned("please use cloud for this", "please use Claude for this"),
            one("cloud", "Claude", true)
        );
        assert_eq!(
            learned("the rest code", "the Rust code"),
            one("rest", "Rust", true)
        );
    }

    #[test]
    fn learns_names_that_are_also_in_the_dictionary() {
        // "code" stands in for a name like "shaun", which macOS also accepts in lowercase.
        assert_eq!(
            learned("Kode is great", "Code is great"),
            one("Kode", "Code", false)
        );
        assert_eq!(
            learned("send it to Rest", "send it to Rust"),
            one("Rest", "Rust", true)
        );
        assert_eq!(learned("Their code works", "There code works"), []);
    }

    #[test]
    fn learns_several_fixes_and_ignores_text_typed_afterwards() {
        assert_eq!(
            learned(
                "Send it to Mackenzie and Shawn",
                "Send it to McKenzie and Shaun tomorrow. This works great"
            )
            .len(),
            2
        );
    }

    #[test]
    fn ignores_normal_editing() {
        for (before, after) in [
            ("we walk to the meeting", "we walked to the meeting"),
            ("their code works", "there code works"),
            ("say it then walk", "say it. Then walk"),
            ("say it. their code", "say it. They code"),
            ("this is not good", "this is NOT good"),
            ("the web site", "the website"),
            ("the meeting monday", "the meeting tuesday"),
            ("use the code", "use the coed"),
            ("use GPT-4 for this", "use GPT-5 for this"),
            ("send it", "send it tomorrow please"),
            ("send it to Bob", "send it to Alexander"),
            ("version 1.0.1 shipped", "version 1.0.2 shipped"),
            ("mail bob", "mail bob@example.com"),
            ("", "anything"),
        ] {
            if before.is_empty() {
                assert!(position_of(&words(before), &words(after)).is_none());
            } else {
                assert_eq!(learned(before, after), [], "{before} -> {after}");
            }
        }
    }

    #[test]
    fn only_looks_at_the_dictated_words() {
        let before = "Notes from Shawn\nsend it to Mackenzie";
        let after = "Notes from Shaun\nsend it to McKenzie";
        assert_eq!(
            learned_in("send it to Mackenzie", before, after),
            one("Mackenzie", "McKenzie", false)
        );
    }

    #[test]
    fn notices_when_the_dictation_is_gone() {
        let kept = |before: &str, after: &str| {
            let old = words(before);
            compare(&old, &words(after), &(0..old.len())).map(|c| c.kept)
        };
        let text = "please send it to Mackenzie tomorrow";
        assert_eq!(kept(text, text), Some(6));
        assert_eq!(kept(text, "please send it to McKenzie tomorrow"), Some(6));
        assert_eq!(kept(text, ""), Some(0));
        assert!(kept(text, "Message Slack").unwrap() < 3);
        assert_eq!(kept("Mackenzie", "McKenzie"), Some(1));
        assert_eq!(kept(text, &"word ".repeat(400)), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn spell_checker_knows_normal_words_but_not_names() {
        for word in ["cloud", "there", "website"] {
            assert!(spelled_right(word), "{word}");
        }
        for word in ["mackenzie", "mckenzie", "codeforge", "kubectl"] {
            assert!(!spelled_right(word), "{word}");
        }
    }
}
