use natural::phonetics::soundex;
use once_cell::sync::Lazy;
use regex::Regex;
use strsim::levenshtein;

/// Builds an n-gram string by cleaning and concatenating words.
///
/// Strips non-alphanumeric chars from each token, lowercases, and joins
/// without spaces so split-token artifacts can match compact terms.
fn build_ngram(words: &[&str]) -> String {
    words
        .iter()
        .map(|word| build_match_key(word))
        .collect::<Vec<_>>()
        .concat()
}

fn build_match_key(word: &str) -> String {
    word.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

struct CustomWordMatchKey {
    word_index: usize,
    key: String,
}

fn build_custom_word_match_keys(word: &str, word_index: usize) -> Vec<CustomWordMatchKey> {
    let primary_key = build_match_key(word);
    let mut keys = Vec::with_capacity(2);

    // The fallback matcher is intentionally limited to ASCII terms. Its
    // whitespace tokenization and Soundex scoring are not suitable for CJK
    // scripts. Unicode custom words remain available to models that accept
    // them as native decode prompts; they are simply skipped by this fallback.
    if is_supported_fuzzy_key(&primary_key) {
        keys.push(CustomWordMatchKey {
            word_index,
            key: primary_key.clone(),
        });
    }

    if word.contains('&') {
        let spoken_ampersand_key = build_match_key(&word.replace('&', " and "));
        if is_supported_fuzzy_key(&spoken_ampersand_key) && spoken_ampersand_key != primary_key {
            keys.push(CustomWordMatchKey {
                word_index,
                key: spoken_ampersand_key,
            });
        }
    }

    keys
}

fn is_supported_fuzzy_key(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric())
}

fn supports_soundex(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic())
}

/// Finds the best matching custom word for a normalized candidate string.
///
/// Returns the original custom word and best score when a match under
/// `threshold` is found.
fn find_best_match<'a>(
    candidate: &str,
    custom_words: &'a [String],
    custom_word_match_keys: &[CustomWordMatchKey],
    threshold: f64,
) -> Option<(&'a String, f64)> {
    if !is_supported_fuzzy_key(candidate) || candidate.chars().count() > 50 {
        return None;
    }

    let mut best_match: Option<&String> = None;
    let mut best_score = f64::MAX;

    for custom_word_match_key in custom_word_match_keys {
        // Guard against over-matching very different lengths.
        let candidate_len = candidate.chars().count();
        let custom_word_len = custom_word_match_key.key.chars().count();
        let len_diff = candidate_len.abs_diff(custom_word_len) as f64;
        let max_len = candidate_len.max(custom_word_len) as f64;
        let max_allowed_diff = (max_len * 0.25).max(2.0);
        if len_diff > max_allowed_diff {
            continue;
        }

        let levenshtein_dist = levenshtein(candidate, &custom_word_match_key.key);
        let levenshtein_score = if max_len > 0.0 {
            levenshtein_dist as f64 / max_len
        } else {
            1.0
        };

        // Soundex is an English/ASCII phonetic algorithm. Numeric terms can
        // still use edit distance, but must not receive a phonetic boost.
        let phonetic_match = supports_soundex(candidate)
            && supports_soundex(&custom_word_match_key.key)
            && soundex(candidate, &custom_word_match_key.key);
        let combined_score = if phonetic_match {
            levenshtein_score * 0.3
        } else {
            levenshtein_score
        };

        if combined_score < threshold && combined_score < best_score {
            best_match = Some(&custom_words[custom_word_match_key.word_index]);
            best_score = combined_score;
        }
    }

    best_match.map(|m| (m, best_score))
}

/// Applies custom word corrections to transcribed text using fuzzy matching
///
/// This function corrects words in the input text by finding the best matches
/// from a list of custom words using a combination of:
/// - Levenshtein distance for string similarity
/// - Soundex phonetic matching for pronunciation similarity
/// - N-gram matching for split-token artifacts (e.g., "Chat G P T" -> "ChatGPT")
///
/// # Arguments
/// * `text` - The input text to correct
/// * `custom_words` - List of custom words to match against
/// * `threshold` - Maximum similarity score to accept (0.0 = exact match, 1.0 = any match)
/// * `enable_ngram` - Enable 2-3 token greedy n-gram matching
///
/// # Returns
/// The corrected text with custom words applied
pub fn apply_custom_words(
    text: &str,
    custom_words: &[String],
    threshold: f64,
    enable_ngram: bool,
) -> String {
    if custom_words.is_empty() {
        return text.to_string();
    }

    // Pre-compute normalized comparison keys, including spoken forms of '&'.
    let custom_word_match_keys: Vec<CustomWordMatchKey> = custom_words
        .iter()
        .enumerate()
        .flat_map(|(index, word)| build_custom_word_match_keys(word, index))
        .collect();

    let words: Vec<&str> = text.split_whitespace().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let max_ngram = if enable_ngram { 3 } else { 1 };

    while i < words.len() {
        let mut best_match: Option<(usize, &String, f64)> = None;

        // Consider n-grams up to the configured maximum and choose the closest
        // match. A longest-first match can consume a following ordinary word
        // when both candidates happen to share a Soundex code, so on equal
        // scores the shorter n-gram wins.
        for n in 1..=max_ngram {
            if i + n > words.len() {
                continue;
            }

            let ngram_words = &words[i..i + n];
            // Do not consume across a punctuation boundary. In
            // "Charge B, che", the comma closes the candidate at "B,".
            if ngram_words[..n.saturating_sub(1)]
                .iter()
                .any(|word| !extract_punctuation(word).1.is_empty())
            {
                continue;
            }
            let ngram = build_ngram(ngram_words);
            if ngram.is_empty() {
                continue;
            }

            if let Some((replacement, score)) =
                find_best_match(&ngram, custom_words, &custom_word_match_keys, threshold)
            {
                let is_better = best_match
                    .as_ref()
                    .is_none_or(|(_, _, best_score)| score < *best_score);
                if is_better {
                    best_match = Some((n, replacement, score));
                }
            }
        }

        if let Some((n, replacement, _)) = best_match {
            let ngram_words = &words[i..i + n];
            let (prefix, _) = extract_punctuation(ngram_words[0]);
            let (_, suffix) = extract_punctuation(ngram_words[n - 1]);
            let corrected = preserve_case_pattern(ngram_words[0], replacement);
            result.push(format!("{}{}{}", prefix, corrected, suffix));
            i += n;
        } else {
            result.push(words[i].to_string());
            i += 1;
        }
    }

    result.join(" ")
}

/// Preserves the case pattern of the original word when applying a replacement
fn preserve_case_pattern(original: &str, replacement: &str) -> String {
    let letters: Vec<char> = original.chars().filter(|c| c.is_alphabetic()).collect();
    // A lone capital ("I phone") is capitalization, not all caps.
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        replacement.to_uppercase()
    } else if letters.first().is_some_and(|c| c.is_uppercase())
        // Keep deliberate casing such as "iPhone" or "macOS".
        && !replacement.chars().any(char::is_uppercase)
    {
        let mut chars: Vec<char> = replacement.chars().collect();
        if let Some(first_char) = chars.get_mut(0) {
            *first_char = first_char.to_uppercase().next().unwrap_or(*first_char);
        }
        chars.into_iter().collect()
    } else {
        replacement.to_string()
    }
}

/// Extracts punctuation prefix and suffix from a word
fn extract_punctuation(word: &str) -> (&str, &str) {
    // String slices use byte offsets. Derive both boundaries from char_indices
    // so multibyte punctuation such as `。` and `「」` can never be split.
    let prefix_end = word
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(index, _)| index)
        .unwrap_or(word.len());
    let suffix_start = word
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(index, c)| index + c.len_utf8())
        .unwrap_or(0);

    let prefix = if prefix_end > 0 {
        &word[..prefix_end]
    } else {
        ""
    };

    let suffix = if suffix_start < word.len() {
        &word[suffix_start..]
    } else {
        ""
    };

    (prefix, suffix)
}

/// Evidence for the language of the transcription output.
///
/// UI language is deliberately excluded. Unknown output languages fail closed
/// for ambiguous filler words rather than applying an English profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputLanguageEvidence {
    UserSelected(String),
    ModelConstrained(String),
    ModelDetected(String),
    TextDetected(String),
    TranslatedToEnglish,
    /// Provider output may intentionally contain multiple languages. A single
    /// document-level text detection must not select one profile for all text.
    Multilingual,
    Unknown,
}

impl OutputLanguageEvidence {
    pub fn from_requested_language(language: Option<&str>, translated_to_english: bool) -> Self {
        if translated_to_english {
            return Self::TranslatedToEnglish;
        }

        match language.map(str::trim) {
            Some(language)
                if !language.is_empty()
                    && !language.eq_ignore_ascii_case("auto")
                    && !language.eq_ignore_ascii_case("os_input") =>
            {
                Self::UserSelected(language.to_string())
            }
            _ => Self::Unknown,
        }
    }

    fn language(&self) -> Option<&str> {
        match self {
            Self::UserSelected(language)
            | Self::ModelConstrained(language)
            | Self::ModelDetected(language)
            | Self::TextDetected(language) => Some(language),
            Self::TranslatedToEnglish => Some("en"),
            Self::Multilingual | Self::Unknown => None,
        }
    }
}

/// Fillers that are safe across every language supported by AivoRelay.
/// Ambiguous lexical words such as English "um" and Spanish "ha" are kept in
/// language-gated profiles below.
const UNIVERSAL_FILLER_WORDS: &[&str] = &[
    "uh", "uhm", "umm", "uhh", "uhhh", "ehh", "ehm", "ahm", "hmm", "hm", "mmm", "хм", "ммм",
];

fn gated_filler_words_for_language(lang: &str) -> &'static [&'static str] {
    let base_lang = lang.split(&['-', '_'][..]).next().unwrap_or(lang);

    match base_lang {
        "en" => &["um", "ah", "eh"],
        "de" => &["äh", "ähm"],
        "fr" => &["euh"],
        _ => &[],
    }
}

/// Pre-compiled regex patterns for filtering transcription output
/// Note: Matches simple XML-like tags (Rust regex doesn't support backreferences)
static TAG_BLOCK_PATTERN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"<[A-Za-z][A-Za-z0-9:_-]*[^>]*>.*?</[A-Za-z][A-Za-z0-9:_-]*>").unwrap()
});

static BRACKET_PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[[^\]]*\]").unwrap());
static PAREN_PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\([^)]*\)").unwrap());
static BRACE_PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\{[^}]*\}").unwrap());
static MULTI_SPACE_PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s{2,}").unwrap());

/// Collapses repeated 1-2 letter words (3+ repetitions) to a single instance.
/// E.g., "wh wh wh wh" -> "wh", "I I I I" -> "I"
fn collapse_stutters(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return text.to_string();
    }

    let mut result: Vec<&str> = Vec::new();
    let mut i = 0;

    while i < words.len() {
        let word = words[i];
        let word_lower = word.to_lowercase();

        // Only process 1-2 letter words
        if word_lower.chars().count() <= 2 && word_lower.chars().all(|c| c.is_alphabetic()) {
            // Count consecutive repetitions (case-insensitive)
            let mut count = 1;
            while i + count < words.len() && words[i + count].to_lowercase() == word_lower {
                count += 1;
            }

            // If 3+ repetitions, collapse to single instance
            if count >= 3 {
                result.push(word);
                i += count;
            } else {
                result.push(word);
                i += 1;
            }
        } else {
            result.push(word);
            i += 1;
        }
    }

    result.join(" ")
}

/// Whether the next word would open a sentence.
fn opens_sentence(kept: &str) -> bool {
    kept.trim_end()
        .chars()
        .next_back()
        .is_none_or(|c| matches!(c, '.' | '!' | '?' | '…'))
}

fn push_restoring_capital(kept: &mut String, segment: &str, capital_owed: &mut bool) {
    if *capital_owed {
        if let Some((index, first)) = segment.char_indices().find(|(_, c)| c.is_alphanumeric()) {
            *capital_owed = false;
            kept.push_str(&segment[..index]);
            kept.extend(first.to_uppercase());
            kept.push_str(&segment[index + first.len_utf8()..]);
            return;
        }
    }
    kept.push_str(segment);
}

/// A capitalized sentence-opening filler passes its capital to the next word.
fn remove_filler_matches(text: &str, pattern: &Regex) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut resume = 0;
    let mut capital_owed = false;

    for filler in pattern.find_iter(text) {
        push_restoring_capital(&mut kept, &text[resume..filler.start()], &mut capital_owed);
        let capitalized = filler.as_str().starts_with(char::is_uppercase);
        capital_owed |= capitalized && opens_sentence(&kept);
        resume = filler.end();
    }
    push_restoring_capital(&mut kept, &text[resume..], &mut capital_owed);

    kept
}

/// Remove filler words when the opt-in setting is enabled.
///
/// A custom list is an explicit override and replaces both built-in tiers.
/// `Some(empty vec)` therefore preserves the existing power-user behavior of
/// disabling all filler deletion while leaving general normalization active.
pub fn remove_filler_words(
    text: &str,
    language: &OutputLanguageEvidence,
    custom_filler_words: &Option<Vec<String>>,
    enabled: bool,
) -> String {
    if !enabled {
        return text.to_string();
    }

    let filler_patterns: Vec<Regex> = match custom_filler_words {
        Some(words) => words
            .iter()
            .filter_map(|word| Regex::new(&format!(r"(?i)\b{}\b[,.]?", regex::escape(word))).ok())
            .collect(),
        None => UNIVERSAL_FILLER_WORDS
            .iter()
            .chain(
                language
                    .language()
                    .map(gated_filler_words_for_language)
                    .unwrap_or_default(),
            )
            .map(|word| Regex::new(&format!(r"(?i)\b{}\b[,.]?", regex::escape(word))).unwrap())
            .collect(),
    };

    let mut filtered = text.to_string();
    for pattern in &filler_patterns {
        filtered = remove_filler_matches(&filtered, pattern);
    }

    filtered
}

/// Apply non-filler cleanup independently from filler deletion.
///
/// Keeping this separate from filler deletion preserves the fork's broader
/// hallucination and repeated-short-word cleanup without treating those
/// patterns as language-specific fillers.
pub fn normalize_transcription_output(text: &str) -> String {
    let mut normalized = TAG_BLOCK_PATTERN.replace_all(text, "").to_string();
    normalized = BRACKET_PATTERN.replace_all(&normalized, "").to_string();
    normalized = PAREN_PATTERN.replace_all(&normalized, "").to_string();
    normalized = BRACE_PATTERN.replace_all(&normalized, "").to_string();

    normalized = collapse_stutters(&normalized);
    normalized = MULTI_SPACE_PATTERN
        .replace_all(&normalized, " ")
        .to_string();
    normalized.trim().to_string()
}

/// Apply language-safe filler deletion followed by general normalization.
///
/// Unknown output languages use strict, confidence-gated text detection only
/// when built-in filler profiles are active. Short or ambiguous text keeps all
/// language-gated words.
pub fn clean_transcription_output(
    text: &str,
    language: &OutputLanguageEvidence,
    supported_languages: &[String],
    custom_filler_words: &Option<Vec<String>>,
    filler_word_filter_enabled: bool,
) -> String {
    // AivoRelay's cleanup is explicitly opt-in. Keep the entire existing
    // speech-cleanup policy disabled until the user enables it.
    if !filler_word_filter_enabled {
        return text.to_string();
    }

    let language = match language {
        OutputLanguageEvidence::Unknown if custom_filler_words.is_none() => {
            match crate::audio_toolkit::lang_id::detect_output_language(text, supported_languages) {
                Some(language) => OutputLanguageEvidence::TextDetected(language),
                None => OutputLanguageEvidence::Unknown,
            }
        }
        other => other.clone(),
    };

    let without_fillers = remove_filler_words(text, &language, custom_filler_words, true);
    normalize_transcription_output(&without_fillers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter_transcription_output(
        text: &str,
        language: &str,
        custom_filler_words: &Option<Vec<String>>,
    ) -> String {
        clean_transcription_output(
            text,
            &OutputLanguageEvidence::UserSelected(language.to_string()),
            &[],
            custom_filler_words,
            true,
        )
    }

    #[test]
    fn test_apply_custom_words_exact_match() {
        let text = "hello world";
        let custom_words = vec!["Hello".to_string(), "World".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert_eq!(result, "Hello World");
    }

    #[test]
    fn test_apply_custom_words_fuzzy_match() {
        let text = "helo wrold";
        let custom_words = vec!["hello".to_string(), "world".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert_eq!(result, "hello world");
    }

    #[test]
    fn test_apply_custom_words_multi_word_phrase() {
        let text = "using Mac Book Pro";
        let custom_words = vec!["MacBook Pro".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert_eq!(result, "using MacBook Pro");
    }

    #[test]
    fn test_preserve_case_pattern() {
        assert_eq!(preserve_case_pattern("HELLO", "world"), "WORLD");
        assert_eq!(preserve_case_pattern("Hello", "world"), "World");
        assert_eq!(preserve_case_pattern("hello", "WORLD"), "WORLD");
    }

    #[test]
    fn test_extract_punctuation() {
        assert_eq!(extract_punctuation("hello"), ("", ""));
        assert_eq!(extract_punctuation("!hello?"), ("!", "?"));
        assert_eq!(extract_punctuation("...hello..."), ("...", "..."));
    }

    #[test]
    fn test_extract_punctuation_uses_unicode_boundaries() {
        assert_eq!(extract_punctuation("你好。"), ("", "。"));
        assert_eq!(extract_punctuation("「你好」"), ("「", "」"));
        assert_eq!(extract_punctuation("你好！"), ("", "！"));
    }

    #[test]
    fn test_empty_custom_words() {
        let text = "hello world";
        let custom_words = vec![];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert_eq!(result, "hello world");
    }

    #[test]
    fn test_apply_custom_words_ngram_two_words() {
        let text = "il cui nome e Charge B, che permette";
        let custom_words = vec!["ChargeBee".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert!(result.contains("ChargeBee,"), "unexpected result: {result}");
        assert!(!result.contains("Charge B"));
    }

    #[test]
    fn test_apply_custom_words_ngram_three_words() {
        let text = "use Chat G P T for this";
        let custom_words = vec!["ChatGPT".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert!(result.contains("ChatGPT"));
    }

    #[test]
    fn test_apply_custom_words_ngram_preserves_case() {
        let text = "CHARGE B is great";
        let custom_words = vec!["ChargeBee".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert!(result.contains("CHARGEBEE"));
    }

    #[test]
    fn test_apply_custom_words_lone_capital_is_not_all_caps() {
        let custom_words = vec!["iPhone".to_string(), "GitHub".to_string(), "AI".to_string()];
        // 0.18 is the default threshold.
        let apply = |text| apply_custom_words(text, &custom_words, 0.18, true);
        assert_eq!(apply("I bought an I phone today"), "I bought an iPhone today");
        assert_eq!(apply("Iphone is great"), "iPhone is great");
        assert_eq!(apply("Github is great"), "GitHub is great");
        assert_eq!(apply("GITHUB, now"), "GITHUB, now");
        assert_eq!(apply("use A I tools"), "use AI tools");
    }

    #[test]
    fn test_apply_custom_words_equal_score_does_not_consume_next_word() {
        let custom_words = vec!["ChargeBee".to_string()];
        // "Charge B" and "Charge B is" score the same; the extra word must stay.
        let result = apply_custom_words("we use Charge B is great", &custom_words, 0.18, true);
        assert_eq!(result, "we use ChargeBee is great");
    }

    #[test]
    fn test_apply_custom_words_ngram_can_be_disabled() {
        let text = "use Chat G P T for this";
        let custom_words = vec!["ChatGPT".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, false);
        assert_eq!(result, text);
    }

    #[test]
    fn test_apply_custom_words_trailing_number_not_doubled() {
        let text = "use GPT4 for this";
        let custom_words = vec!["GPT-4".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert!(
            !result.contains("GPT-44"),
            "got double-counted result: {}",
            result
        );
    }

    #[test]
    fn test_apply_custom_words_preserves_ampersand_term() {
        let text = "send it to R&D for review";
        let custom_words = vec!["R&D".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.18, true);
        assert_eq!(result, "send it to R&D for review");
    }

    #[test]
    fn test_apply_custom_words_matches_split_ampersand_term() {
        let text = "send it to R D for review";
        let custom_words = vec!["R&D".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.18, true);
        assert_eq!(result, "send it to R&D for review");
    }

    #[test]
    fn test_apply_custom_words_matches_spoken_ampersand_term() {
        let text = "send it to R and D for review";
        let custom_words = vec!["R&D".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.18, true);
        assert_eq!(result, "send it to R&D for review");
    }

    #[test]
    fn test_apply_custom_words_handles_unicode_punctuation() {
        let text = "「Handee。」";
        let custom_words = vec!["Handy".to_string()];
        let result = apply_custom_words(text, &custom_words, 0.5, true);
        assert_eq!(result, "「Handy。」");
    }

    #[test]
    fn test_apply_custom_words_skips_cjk_fuzzy_matching() {
        let text = "你好。";
        let custom_words = vec!["你号".to_string()];
        let result = apply_custom_words(text, &custom_words, 1.0, true);
        assert_eq!(result, text);
    }

    #[test]
    fn test_filter_filler_words() {
        let text = "So um I was thinking uh about this";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "So I was thinking about this");
    }

    #[test]
    fn test_filter_filler_words_case_insensitive() {
        let text = "UM this is UH a test";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "This is a test");
    }

    #[test]
    fn test_filter_filler_words_with_punctuation() {
        let text = "Well, um, I think, uh. that's right";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "Well, I think, that's right");
    }

    #[test]
    fn test_filter_bracketed_hallucinations() {
        let text = "Hello [AUDIO] world (pause) test {noise}";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "Hello world test");
    }

    #[test]
    fn test_filter_tag_blocks() {
        let text = "Hello <speaker>John</speaker> world";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "Hello world");
    }

    #[test]
    fn test_filter_cleans_whitespace() {
        let text = "Hello    world   test";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "Hello world test");
    }

    #[test]
    fn test_filter_trims() {
        let text = "  Hello world  ";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "Hello world");
    }

    #[test]
    fn test_filter_combined() {
        let text = "  Um, so [AUDIO] I was, uh, thinking (pause) about this  ";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "So I was, thinking about this");
    }

    #[test]
    fn test_filter_preserves_ha_names() {
        for text in ["Ha Long Bay is beautiful.", "Ha Noi is the capital.", "ha ha"] {
            assert_eq!(filter_transcription_output(text, "en", &None), text);
        }
    }

    #[test]
    fn test_filter_restores_sentence_capitals() {
        for (text, expected) in [
            (
                "Um, so I think we should ship it.",
                "So I think we should ship it.",
            ),
            ("That works. Um, let me check.", "That works. Let me check."),
            ("He said, Um, not today.", "He said, not today."),
            ("um, so I think", "so I think"),
            ("Um, uh, let's go.", "Let's go."),
            ("Um, über alles.", "Über alles."),
            ("Um, 42 things.", "42 things."),
        ] {
            assert_eq!(filter_transcription_output(text, "en", &None), expected);
        }
    }

    #[test]
    fn test_filter_custom_fillers_restore_capitals_only_when_enabled() {
        let fillers = Some(vec!["maybe".to_string()]);
        assert_eq!(
            filter_transcription_output("Maybe, this works.", "en", &fillers),
            "This works."
        );
        assert_eq!(
            remove_filler_words(
                "Maybe, this works.",
                &OutputLanguageEvidence::Unknown,
                &fillers,
                false,
            ),
            "Maybe, this works."
        );
    }

    #[test]
    fn test_filter_preserves_valid_text() {
        let text = "This is a completely normal sentence.";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "This is a completely normal sentence.");
    }

    #[test]
    fn test_filter_stutter_collapse() {
        let text = "w wh wh wh wh wh wh wh wh wh why";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "w wh why");
    }

    #[test]
    fn test_filter_stutter_short_words() {
        let text = "I I I I think so so so so";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "I think so");
    }

    #[test]
    fn test_filter_stutter_cyrillic() {
        let result = filter_transcription_output("ну ну ну ну да", "ru", &None);
        assert_eq!(result, "ну да");
    }

    #[test]
    fn test_filter_stutter_mixed_case() {
        let text = "No NO no NO no";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "No");
    }

    #[test]
    fn test_filter_stutter_preserves_two_repetitions() {
        let text = "no no is fine";
        let result = filter_transcription_output(text, "en", &None);
        assert_eq!(result, "no no is fine");
    }

    #[test]
    fn test_filter_respects_language_specific_fillers() {
        let text = "isso foi um teste";
        let result = filter_transcription_output(text, "pt-BR", &None);
        assert_eq!(result, "isso foi um teste");
    }

    #[test]
    fn test_filter_uses_custom_filler_words_when_provided() {
        let text = "like this should stay, but maybe this should go";
        let custom_filler_words = Some(vec!["maybe".to_string()]);
        let result = filter_transcription_output(text, "en", &custom_filler_words);
        assert_eq!(result, "like this should stay, but this should go");
    }

    #[test]
    fn test_unknown_language_preserves_ambiguous_um() {
        let result = clean_transcription_output(
            "um uhm ok",
            &OutputLanguageEvidence::Unknown,
            &["en".to_string(), "pt".to_string()],
            &None,
            true,
        );
        assert_eq!(result, "um ok");
    }

    #[test]
    fn test_detected_portuguese_preserves_um() {
        let result = clean_transcription_output(
            "eu vi um carro na rua ontem de manhã quando fui ao mercado",
            &OutputLanguageEvidence::Unknown,
            &["en".to_string(), "pt".to_string(), "es".to_string()],
            &None,
            true,
        );
        assert_eq!(
            result,
            "eu vi um carro na rua ontem de manhã quando fui ao mercado"
        );
    }

    #[test]
    fn test_multilingual_output_does_not_apply_one_language_profile() {
        let result = clean_transcription_output(
            "um uhm so the English portion is long enough for document-level language detection",
            &OutputLanguageEvidence::Multilingual,
            &[],
            &None,
            true,
        );
        assert_eq!(
            result,
            "um so the English portion is long enough for document-level language detection"
        );
    }

    #[test]
    fn test_cleanup_remains_opt_in() {
        let text = "um [AUDIO] I I I I think";
        let result = clean_transcription_output(
            text,
            &OutputLanguageEvidence::UserSelected("en".to_string()),
            &[],
            &None,
            false,
        );
        assert_eq!(result, text);
    }

    #[test]
    fn test_filter_preserves_millimetre_unit() {
        let result = filter_transcription_output("the screw is 5 mm long", "en", &None);
        assert_eq!(result, "the screw is 5 mm long");
    }
}
