//! Measurements: Whisper hears "seven and three eighths" but may write "7 3 8ths",
//! "7th and 3 8th" or "7 and 3 eighths". This makes it "7 3/8".
//!
//! Only when the top number is already a digit; `numbers` does the ones in words.

use once_cell::sync::Lazy;
use regex::{Captures, Regex};

/// Fractions people measure in. Others are more likely to be something else.
const BOTTOMS: &[u32] = &[2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 16, 32, 64];

/// The bottom number as a word. The last ones have other meanings too ("3 quarters in a row",
/// "3 cuartos" are rooms), so they need a measurement around them.
const WORDS: &[(&str, u32)] = &[
    ("third", 3),
    ("fourth", 4),
    ("fifth", 5),
    ("sixth", 6),
    ("eighth", 8),
    ("tenth", 10),
    ("twelfth", 12),
    ("sixteenth", 16),
    ("tercio", 3),
    ("octavo", 8),
    ("dieciseisavo", 16),
];
const UNSURE_WORDS: &[(&str, u32)] = &[("half", 2), ("quarter", 4), ("cuarto", 4)];

/// After "3 8th", these mean three of the 8th, not three eighths.
const COUNTED: &[&str] = &[
    "grade",
    "grader",
    "graders",
    "grades",
    "place",
    "places",
    "street",
    "st",
    "avenue",
    "ave",
    "floor",
    "floors",
    "birthday",
    "birthdays",
    "century",
    "time",
    "day",
    "row",
    "round",
    "rounds",
    "person",
    "party",
    "parties",
    "edition",
    "generation",
    "quarter",
    "grado",
    "piso",
];

const MONTHS: &[&str] = &[
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

pub(super) const ENGLISH_UNITS: &str = "inch(?:es)?|foot|feet|yards?|miles?|millimeters?|centimeters?|\
    meters?|kilometers?|cups?|teaspoons?|tablespoons?|gallons?|liters?|pounds?|ounces?|grams?|kilos?|\
    kilograms?|tons?";
pub(super) const SPANISH_UNITS: &str = "pulgadas?|pies?|tazas?|cucharadas?|cucharaditas?|libras?|\
    onzas?|litros?|gramos?|kilos?|millas?|metros?|cent[ií]metros?|kil[oó]metros?";

static UNIT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        "^(?:{ENGLISH_UNITS}|{SPANISH_UNITS}|hours?|horas?)$"
    ))
    .unwrap()
});

/// Top, then the bottom as "8th", as a word, or as "/8".
static FRACTION: Lazy<Regex> = Lazy::new(|| {
    let words = WORDS.iter().chain(UNSURE_WORDS).map(|(word, _)| *word);
    let words = words.collect::<Vec<_>>().join("|");
    Regex::new(&format!(
        r"(?i)\b(\d{{1,2}})(?:[ -](?:(\d{{1,2}})(?:st|nd|rd|th)(s?)|({words})(s?))|/(\d{{1,2}})(?:(?:rd|th)s?)?)\b"
    ))
    .expect("valid fraction pattern")
});

/// The whole number in front: "7 and " or, when misheard, "7th and ".
static WHOLE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(?:^|\s|\()(\d{1,3})(st|nd|rd|th)? (?:and|y) $").unwrap());

pub fn write_fractions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied_to = 0;
    for found in FRACTION.captures_iter(text) {
        let all = found.get(0).expect("group 0 always matches");
        let (before, after) = (&text[copied_to..all.start()], &text[all.end()..]);
        // Part of a longer number, such as a date or a decimal.
        let joined = text[..all.start()]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace() && !"(\"“".contains(c));
        if joined || after.starts_with('/') {
            continue;
        }
        let whole = WHOLE
            .captures(before)
            .filter(|whole| !is_date(&before[..whole.get(1).expect("in the pattern").start()]));
        let Some((top, bottom)) = read(&found, whole.is_some(), after) else {
            continue;
        };
        match whole.and_then(|whole| whole.get(1)) {
            Some(whole) => {
                out.push_str(&before[..whole.end()]);
                out.push(' ');
            }
            None => out.push_str(before),
        }
        out.push_str(&format!("{top}/{bottom}"));
        copied_to = all.end();
    }
    out.push_str(&text[copied_to..]);
    out
}

/// Top and bottom, if this is a fraction.
fn read(found: &Captures, has_whole: bool, after: &str) -> Option<(u32, u32)> {
    let top: u32 = found[1].parse().ok()?;
    let mut next = after.split_whitespace().map(bare);
    // Not across punctuation: "3 8th, day two".
    let next = if after.starts_with([' ', '-']) {
        [next.next(), next.next()].map(Option::unwrap_or_default)
    } else {
        Default::default()
    };
    let is_counted = COUNTED.contains(&next[0].as_str())
        || next[0] == "of" && MONTHS.contains(&next[1].as_str());

    let bottom = if let Some(number) = found.get(2) {
        if found[3].is_empty() && is_counted {
            return None;
        }
        number.as_str().parse().ok()?
    } else if let Some(word) = found.get(4) {
        let word = word.as_str().to_lowercase();
        let singular = found[5].is_empty();
        if singular && (top != 1 || is_counted) {
            return None;
        }
        let value = |list: &[(&str, u32)]| list.iter().find(|(w, _)| *w == word).map(|(_, n)| *n);
        match value(WORDS) {
            Some(bottom) => bottom,
            None if has_whole || is_measured(&next) => value(UNSURE_WORDS)?,
            None => return None,
        }
    } else {
        found[6].parse().ok()?
    };
    (0 < top && top < bottom && BOTTOMS.contains(&bottom)).then_some((top, bottom))
}

/// "3 quarters inch", "3 quarters of an inch", "3 cuartos de pulgada".
fn is_measured(next: &[String; 2]) -> bool {
    let is_unit = |word: &str| UNIT.is_match(word);
    is_unit(&next[0])
        || next[0] == "of" && ["a", "an"].contains(&next[1].as_str())
        || next[0] == "de" && is_unit(&next[1])
}

/// Whether the number after this is a day: "March 7th and …", "the 7th and …".
fn is_date(before: &str) -> bool {
    let word = last_word(before);
    word == "the" || MONTHS.contains(&word.as_str())
}

pub(super) fn last_word(text: &str) -> String {
    let word = text.split_whitespace().next_back();
    word.map(bare).unwrap_or_default()
}

/// Bottom numbers in words, for "three quarters" and "a half".
pub(super) fn words_pattern() -> String {
    let words = WORDS.iter().chain(UNSURE_WORDS).map(|(word, _)| *word);
    format!("(?:{})s?|halves", words.collect::<Vec<_>>().join("|"))
}

pub(super) fn word_value(word: &str) -> Option<u32> {
    let word = word.to_lowercase();
    let word = if word == "halves" {
        "half"
    } else {
        word.trim_end_matches('s')
    };
    let mut all = WORDS.iter().chain(UNSURE_WORDS);
    all.find(|(known, _)| *known == word).map(|(_, n)| *n)
}

fn bare(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::write_fractions;

    #[test]
    fn measurements_become_fractions() {
        for (heard, written) in [
            // What Whisper made of real and synthetic speech.
            ("They are 7th and 3 8th height.", "They are 7 3/8 height."),
            ("They are 5 and 1 4th width.", "They are 5 1/4 width."),
            ("They are 7 3 8ths height", "They are 7 3/8 height"),
            ("They are 5 1 4th width.", "They are 5 1/4 width."),
            ("32 and 5 eighths inches wide", "32 5/8 inches wide"),
            ("Use a 1 16th inch gap.", "Use a 1/16 inch gap."),
            ("mide 7 y 3 octavos de alto", "mide 7 3/8 de alto"),
            ("tiene 3 cuartos de pulgada", "tiene 3/4 de pulgada"),
            // Variations.
            ("It's 5 and 3/4 long", "It's 5 3/4 long"),
            ("Add 1/4th cup, then 3/4ths", "Add 1/4 cup, then 3/4"),
            ("2 and 3 quarters by 3 quarters inch", "2 3/4 by 3/4 inch"),
            (
                "3 quarters of an inch, 1 half inches",
                "3/4 of an inch, 1/2 inches",
            ),
            ("7 and 3 8ths by 5 and 1 4th.", "7 3/8 by 5 1/4."),
            ("(3 8ths)", "(3/8)"),
        ] {
            assert_eq!(write_fractions(heard), written);
        }
    }

    #[test]
    fn everything_else_stays() {
        for text in [
            "The board is 7 3/8 by 5 1/4.",
            "11 and a half inches deep and three quarters of an inch thick",
            "On March 3rd, 8th graders go first.",
            "We have 3 8th graders and 1 4th grader.",
            "Two 1 4th of July parties",
            "Meet me on 7th and 3rd Street, May 7th and 8th.",
            "The office is at 4 5th Avenue, or 740 5th Avenue.",
            "He took 1 3rd place.",
            "1 third party and 1 third-party app",
            "We grew 3 quarters in a row.",
            "Una casa con 3 cuartos y 2 baños, 3 cuartos de baño",
            "The date is 3/4/2026, so 5 and 3/4/26.",
            "Open 24/7, from 9/11 and on.",
            "Between 1/2 and 3/4 of them",
            "Version 1.3 4th draft",
            "He lives at 9 5th.",
            "Pages 5 and 6 of 10",
        ] {
            assert_eq!(write_fractions(text), text);
        }
        assert_eq!(
            write_fractions("On May 7th and 3 8ths of it"),
            "On May 7th and 3/8 of it"
        );
    }
}
