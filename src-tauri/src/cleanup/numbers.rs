//! Amounts: Whisper spells small numbers out, so "one hour" and "ten percent" become "1 hour"
//! and "10%". Only in front of a unit or after a word like "step": "one thing" and "two people"
//! read better as words.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use regex::{Captures, Regex};

use super::fractions::{self, last_word};

const ENGLISH: &[(&str, u32)] = &[
    ("one", 1),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
    ("ten", 10),
    ("eleven", 11),
    ("twelve", 12),
    ("thirteen", 13),
    ("fourteen", 14),
    ("fifteen", 15),
    ("sixteen", 16),
    ("seventeen", 17),
    ("eighteen", 18),
    ("nineteen", 19),
    ("twenty", 20),
    ("thirty", 30),
    ("forty", 40),
    ("fifty", 50),
    ("sixty", 60),
    ("seventy", 70),
    ("eighty", 80),
    ("ninety", 90),
];

/// Without "un" and "una", which are also "a": "una hora" is "an hour".
const SPANISH: &[(&str, u32)] = &[
    ("dos", 2),
    ("tres", 3),
    ("cuatro", 4),
    ("cinco", 5),
    ("seis", 6),
    ("siete", 7),
    ("ocho", 8),
    ("nueve", 9),
    ("diez", 10),
    ("once", 11),
    ("doce", 12),
    ("trece", 13),
    ("catorce", 14),
    ("quince", 15),
    ("veinte", 20),
    ("treinta", 30),
    ("cuarenta", 40),
    ("cincuenta", 50),
    ("sesenta", 60),
    ("setenta", 70),
    ("ochenta", 80),
    ("noventa", 90),
    ("cien", 100),
];

/// Sizes and weights are in `fractions`.
const ENGLISH_UNITS: &str = "seconds?|minutes?|hours?|days?|weeks?|months?|years?|degrees?|\
    pixels?|kilobytes?|megabytes?|gigabytes?|terabytes?|gigs?|megs?|watts?|volts?|amps?|\
    dollars?|bucks?|cents?|percent|o'clock|[ap]\\.m\\.|[ap]m";
const SPANISH_UNITS: &str = "segundos|minutos|horas|d[ií]as|semanas|meses|años|grados|p[ií]xeles|\
    megas|gigas|d[oó]lares|pesos|centavos|por ciento";

/// "Step two". Not after a word that makes it "the next step two people take".
const LABELS: &str = "version|step|level|chapter|page|phase|option|question|season|episode";
const BEFORE_A_PLAIN_LABEL: &[&str] = &[
    "a", "an", "the", "this", "that", "next", "last", "first", "each", "every", "new", "one",
];

/// "One" after these stands for a thing: "I sent that one weeks ago".
const BEFORE_A_PRONOUN: &[&str] = &[
    "no", "this", "that", "which", "each", "every", "another", "other", "any",
];
/// "One day we'll see" and "one second, please" aren't amounts, but these make them one.
const BEFORE_AN_AMOUNT: &[&str] = &[
    "in", "within", "for", "only", "about", "than", "least", "takes", "took", "after",
];

static VALUES: Lazy<HashMap<&str, u32>> =
    Lazy::new(|| ENGLISH.iter().chain(SPANISH).copied().collect());

/// One number in words, or in digits when Whisper mixed the two.
fn english_number() -> String {
    let words = |from: u32, to: u32| {
        let fitting = ENGLISH.iter().filter(|(_, n)| (from..=to).contains(n));
        fitting.map(|(word, _)| *word).collect::<Vec<_>>().join("|")
    };
    let (ones, teens, tens) = (words(1, 9), words(10, 19), words(20, 90));
    // Longest first, because the first that fits is taken.
    let low = format!("(?:(?:{tens})[ -](?:{ones})|{tens}|{teens}|{ones})");
    format!("(?:(?:{ones}) hundred(?:(?: and)? {low})?|{low})(?: thousand)?|\\d{{1,3}}")
}

/// "Two hours", "two or three weeks", "two and a half inches".
static ENGLISH_AMOUNT: Lazy<Regex> = Lazy::new(|| {
    let number = english_number();
    let part = fractions::words_pattern();
    let units = format!("{ENGLISH_UNITS}|{}", fractions::ENGLISH_UNITS);
    pattern(&format!(
        r"\b(?P<first>{number})(?:(?P<to> to | or | and | by |-)(?P<second>{number})| and (?P<top>a|{number})[ -](?P<bottom>{part}))?(?P<gap>[ -])(?P<unit>{units})(?P<end>\W|$)"
    ))
});

static SPANISH_AMOUNT: Lazy<Regex> = Lazy::new(|| {
    let words = SPANISH.iter().map(|(word, _)| *word);
    let number = words.collect::<Vec<_>>().join("|");
    let number = format!(r"(?:{number})(?: y (?:uno?|{number}))?|\d{{1,3}}");
    let units = format!("{SPANISH_UNITS}|{}", fractions::SPANISH_UNITS);
    pattern(&format!(
        r"\b(?P<first>{number})(?:(?P<to> a | o |-)(?P<second>{number}))?(?P<gap> )(?P<unit>{units})(?P<end>\W|$)"
    ))
});

/// "Seven and three eighths", and "5 and a half" with the 5 in digits.
static MIXED: Lazy<Regex> = Lazy::new(|| {
    let (number, part) = (english_number(), fractions::words_pattern());
    pattern(&format!(
        r"\b(?P<first>{number}) and (?P<top>a|{number})[ -](?P<bottom>{part})\b"
    ))
});

/// "Three quarters of an inch", "one third cup".
static PART: Lazy<Regex> = Lazy::new(|| {
    let (number, part) = (english_number(), fractions::words_pattern());
    let units = fractions::ENGLISH_UNITS;
    pattern(&format!(
        r"\b(?P<top>{number})[ -](?P<bottom>{part})(?P<unit>(?: of an?)?[ -](?:{units}))\b"
    ))
});

static LABELLED: Lazy<Regex> = Lazy::new(|| {
    let number = english_number();
    pattern(&format!(r"\b(?P<label>{LABELS}) (?P<first>{number})\b"))
});

fn pattern(text: &str) -> Regex {
    Regex::new(&format!("(?i){text}")).expect("valid number pattern")
}

pub fn write_numbers(text: &str) -> String {
    let text = replace(&ENGLISH_AMOUNT, text, amount);
    let text = replace(&SPANISH_AMOUNT, &text, amount);
    let text = replace(&MIXED, &text, |found, _, _| {
        let (top, bottom) = fraction(found)?;
        let in_digits = found["first"].starts_with(|c: char| c.is_ascii_digit());
        (in_digits || bottom >= 8)
            .then(|| Some(format!("{} {top}/{bottom}", digits(&found["first"])?)))?
    });
    let text = replace(&PART, &text, |found, _, _| {
        let (top, bottom) = fraction(found)?;
        Some(format!("{top}/{bottom}{}", &found["unit"]))
    });
    replace(&LABELLED, &text, |found, before, after| {
        let number = value(&found["first"])?;
        let next = after.trim_start_matches([' ', '-']);
        let ends_here = !next.starts_with(char::is_alphanumeric);
        let is_label = !BEFORE_A_PLAIN_LABEL.contains(&last_word(before).as_str());
        // "The question one should ask".
        (is_label && (number > 1 || ends_here)).then(|| format!("{} {number}", &found["label"]))
    })
}

/// Replace what `write` has an answer for. It also gets the text before and after.
fn replace(
    pattern: &Regex,
    text: &str,
    write: impl Fn(&Captures, &str, &str) -> Option<String>,
) -> String {
    let written = pattern.replace_all(text, |found: &Captures| {
        let all = found.get(0).expect("group 0 always matches");
        let (before, after) = (&text[..all.start()], &text[all.end()..]);
        // The rest of a longer number: "two thousand five hundred dollars", "1.5 hours".
        let previous = last_word(before);
        let continues = before.ends_with(['.', ',', '/', ':', '-', '$', '\''])
            || before.ends_with(' ')
                && !before.trim_end().ends_with([',', '.', '?', '!', ';', ':'])
                && (["point", "hundred", "thousand", "million", "billion"]
                    .contains(&previous.as_str())
                    || VALUES.contains_key(previous.as_str())
                    || previous.parse::<f64>().is_ok());
        let written = if continues {
            None
        } else {
            write(found, before, after)
        };
        written.unwrap_or_else(|| all.as_str().to_string())
    });
    written.into_owned()
}

fn amount(found: &Captures, before: &str, _: &str) -> Option<String> {
    let (gap, unit, end) = (&found["gap"], &found["unit"], &found["end"]);
    let unit_word = unit.to_lowercase();
    let first = value(&found["first"])?;
    let second = found.name("second").map(|n| digits(n.as_str()));
    let has_part = found.name("bottom").is_some();

    if second.is_none() && !has_part {
        let previous = last_word(before);
        let previous = previous.as_str();
        if first == 1 {
            let is_plural = unit_word.ends_with('s') || unit_word == "feet";
            let is_saying = gap == " "
                && ["day", "second", "foot"].contains(&unit_word.as_str())
                && !BEFORE_AN_AMOUNT.contains(&previous);
            if is_plural || is_saying || unit_word == "am" || BEFORE_A_PRONOUN.contains(&previous) {
                return None;
            }
        // "The first two second graders".
        } else if unit_word == "second" && gap == " " {
            return None;
        }
    }

    let mut number = digits(&found["first"])?;
    if let Some(second) = second {
        number = format!("{number}{}{}", &found["to"], second?);
    } else if has_part {
        let (top, bottom) = fraction(found)?;
        number = match (unit_word.as_str(), top * 100 % bottom) {
            ("percent" | "dollar" | "dollars", 0) => {
                let decimals = format!("{:02}", top * 100 / bottom);
                format!("{number}.{}", decimals.trim_end_matches('0'))
            }
            _ => format!("{number} {top}/{bottom}"),
        };
    }
    Some(match unit_word.as_str() {
        "percent" | "por ciento" if gap == " " => format!("{number}%{end}"),
        "dollar" | "dollars" if gap == " " && found.name("second").is_none() && !has_part => {
            format!("${number}{end}")
        }
        _ => format!("{number}{gap}{unit}{end}"),
    })
}

/// The fraction in words in `top` and `bottom`.
fn fraction(found: &Captures) -> Option<(u32, u32)> {
    let top = match &found["top"] {
        "a" | "A" => 1,
        top => value(top)?,
    };
    let bottom = fractions::word_value(&found["bottom"])?;
    (top < bottom).then_some((top, bottom))
}

fn digits(words: &str) -> Option<String> {
    let number = value(words)?;
    Some(match number / 1000 {
        0 => number.to_string(),
        thousands => format!("{thousands},{:03}", number % 1000),
    })
}

fn value(words: &str) -> Option<u32> {
    let mut total = 0;
    for word in words.to_lowercase().split([' ', '-']) {
        match word {
            "and" | "y" => {}
            "hundred" => total *= 100,
            "thousand" => total *= 1000,
            "un" | "uno" => total += 1,
            _ => total += word.parse().ok().or_else(|| VALUES.get(word).copied())?,
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::write_numbers;

    fn check(pairs: &[(&str, &str)]) {
        for (heard, written) in pairs {
            assert_eq!(write_numbers(heard), *written);
        }
    }

    #[test]
    fn time_and_sizes_get_digits() {
        check(&[
            ("It takes one hour.", "It takes 1 hour."),
            ("One hour and thirty minutes", "1 hour and 30 minutes"),
            (
                "one or two hours, two to three weeks",
                "1 or 2 hours, 2 to 3 weeks",
            ),
            ("in one day, for one second", "in 1 day, for 1 second"),
            (
                "a one-hour call with a two-year-old",
                "a 1-hour call with a 2-year-old",
            ),
            (
                "twenty five minutes, forty-five seconds",
                "25 minutes, 45 seconds",
            ),
            (
                "at five o'clock or six p.m. today",
                "at 5 o'clock or 6 p.m. today",
            ),
            (
                "three gigabytes and ten pixels",
                "3 gigabytes and 10 pixels",
            ),
            (
                "one hundred and five feet by two hundred feet",
                "105 feet by 200 feet",
            ),
            ("two thousand miles", "2,000 miles"),
            (
                "dos horas y treinta y cinco minutos",
                "2 horas y 35 minutos",
            ),
            ("de tres a cuatro días", "de 3 a 4 días"),
        ]);
    }

    #[test]
    fn money_and_percentages_get_their_sign() {
        check(&[
            ("five dollars and fifty cents", "$5 and 50 cents"),
            ("one hundred percent, ten percent.", "100%, 10%."),
            ("two and a half percent", "2.5%"),
            ("five or ten dollars", "5 or 10 dollars"),
            ("cincuenta por ciento", "50%"),
        ]);
    }

    #[test]
    fn fractions_in_words_get_digits() {
        check(&[
            ("two and a half hours", "2 1/2 hours"),
            ("11 and a half inches deep", "11 1/2 inches deep"),
            ("one and three quarters teaspoons", "1 3/4 teaspoons"),
            (
                "seven and three eighths by 5 and a quarter",
                "7 3/8 by 5 1/4",
            ),
            (
                "three quarters of an inch, one third cup",
                "3/4 of an inch, 1/3 cup",
            ),
        ]);
    }

    #[test]
    fn steps_and_versions_get_digits() {
        check(&[
            (
                "in step two we open page twelve",
                "in step 2 we open page 12",
            ),
            ("This is version one.", "This is version 1."),
        ]);
    }

    #[test]
    fn everything_else_stays() {
        for text in [
            "One thing, two people, three versions and one of them",
            "No one hours later, and I sent that one weeks ago",
            "One day we'll see. One second, please.",
            "The first two second graders",
            "One am I, the other isn't",
            "Half an hour, an hour and a half, a quarter of a mile",
            "Two thousand five hundred dollars",
            "Two point five inches",
            "The next step two people take",
            "That's a question one should ask",
            "Two thirds of the people, nine to five, one on one, a two by four",
            "I called once hours ago",
            "Una hora, un minuto, dos personas",
            "1.5 hours, 2 hours, $5, 10%",
            "Give me five. Minutes later",
        ] {
            assert_eq!(write_numbers(text), text);
        }
    }
}
