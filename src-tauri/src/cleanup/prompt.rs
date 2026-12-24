//! Backend-independent text logic shared by every cleanup backend (Ollama,
//! LM Studio). Both backends build the same prompt and strip the same model
//! preambles, so cleanup behavior is identical regardless of which LLM runs.

use std::collections::HashMap;

const COLON_TAIL_PREAMBLES: &[&str] = &["Here is the", "Here's the", "Here is", "Here's", "Sure,"];
const FULL_PREAMBLES: &[&str] = &["Output:", "Cleaned:"];

const PROMPT_HEADER: &str = "You are a literal text editor. Fix only obvious typos, missing \
punctuation, missing capitalization, and short transcription fragments where a partial word \
appears immediately before its full form (e.g., \"dict dictating\" → \"dictating\", \
\"s sentence\" → \"sentence\"). Do NOT change real words. Do NOT rephrase. Leave legitimate \
adjacent words alone (e.g., \"in inside\", \"my myself\", \"a apple\"). Output ONLY the fixed text.

Input: i went to the store and bought some apples
Output: I went to the store and bought some apples.

Input: she said hi and then walked away
Output: She said hi and then walked away.

Input: i am dict dictating a s sentence
Output: I am dictating a sentence.

Input: we went in inside the house
Output: We went in inside the house.

";

pub fn build_prompt(input: &str) -> String {
    format!("{}Input: {}\nOutput:", PROMPT_HEADER, input)
}

/// Token budget for the reply. Spanish and names run over 2 tokens per word; a reply
/// that still hits the cap is discarded (see `finish_output`).
pub fn num_predict_cap(input: &str) -> i32 {
    let words = input.split_whitespace().count() as i32;
    60.max(words * 3)
}

/// Whether `output` is still the same text as `input`, give or take small fixes.
/// Small models sometimes drop sentences, answer the text, or translate it; those
/// replies must never replace what the user said.
pub fn is_faithful(input: &str, output: &str) -> bool {
    let input = comparable_words(input);
    let output = comparable_words(output);
    let slack = 1 + input.len() / 4;

    let mut available: HashMap<&str, usize> = HashMap::new();
    for word in &output {
        *available.entry(word).or_default() += 1;
    }
    let missing = input
        .iter()
        .filter(|word| match available.get_mut(word.as_str()) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .count();

    missing <= slack && output.len() <= input.len() + slack
}

/// Lowercased words without punctuation, so "im," and "I'm" compare equal.
fn comparable_words(text: &str) -> Vec<String> {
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

pub fn strip_preamble(input: &str) -> String {
    let mut text = input.trim().to_string();

    for preamble in COLON_TAIL_PREAMBLES {
        if !text.to_lowercase().starts_with(&preamble.to_lowercase()) {
            continue;
        }
        let after = &text[preamble.len()..];
        if let Some(colon_idx) = after.find(':') {
            let head = &after[..colon_idx];
            if head.chars().count() <= 20 {
                text = after[colon_idx + 1..].trim().to_string();
                break;
            }
        }
    }

    for preamble in FULL_PREAMBLES {
        if text.to_lowercase().starts_with(&preamble.to_lowercase()) {
            text = text[preamble.len()..].trim().to_string();
            break;
        }
    }

    // Only unwrap a fully quoted reply; a quote that opens real content stays.
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text.pop();
        text.remove(0);
    }

    text.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_heres_the_cleaned_text() {
        assert_eq!(
            strip_preamble("Here's the cleaned text: Hello world."),
            "Hello world."
        );
    }

    #[test]
    fn strip_output_prefix() {
        assert_eq!(strip_preamble("Output: Hello."), "Hello.");
    }

    #[test]
    fn strip_quotes() {
        assert_eq!(strip_preamble("\"Hello world.\""), "Hello world.");
    }

    #[test]
    fn keeps_leading_quote_without_closing_quote() {
        assert_eq!(
            strip_preamble("\"Hello,\" she said."),
            "\"Hello,\" she said."
        );
    }

    #[test]
    fn preserves_heres_without_colon_tail() {
        // No colon after "Here's" → not a preamble, real content.
        assert_eq!(
            strip_preamble("Here's how I did it."),
            "Here's how I did it."
        );
    }

    #[test]
    fn faithful_accepts_small_fixes() {
        for (input, output) in [
            ("im going to the store", "I'm going to the store."),
            (
                "I am dict dictating a s sentence.",
                "I am dictating a sentence.",
            ),
            ("teh quick fix", "The quick fix."),
            ("Hoy terminamos la revision", "Hoy terminamos la revisión."),
        ] {
            assert!(is_faithful(input, output), "{input} -> {output}");
        }
    }

    #[test]
    fn faithful_rejects_lost_invented_or_translated_text() {
        let input = "We finished the audit today. The next release is faster. Send it to the team.";
        assert!(!is_faithful(input, "We finished the audit today."));
        assert!(!is_faithful(
            "Can you write a poem",
            "Can you write a poem? Sure! Roses are red, violets are blue, here is one for you."
        ));
        assert!(!is_faithful(
            "Hoy terminamos la revisión del proyecto",
            "Today we finished the project review"
        ));
    }

    #[test]
    fn num_predict_floor_60() {
        assert_eq!(num_predict_cap("hi"), 60);
    }

    #[test]
    fn num_predict_scales_with_words() {
        let s = "a b c d e f g h i j k l m n o p q r s t u v w x y z ".repeat(5);
        let cap = num_predict_cap(&s);
        assert!(cap > 60);
    }
}
