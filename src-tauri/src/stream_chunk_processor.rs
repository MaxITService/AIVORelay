use crate::audio_toolkit::apply_custom_words;
use crate::settings::{
    process_text_replacement_escapes, AppSettings, OutputWhitespaceMode, TextReplacement,
};
use log::warn;
use regex::Regex;

const DEFAULT_STABLE_TAIL_WORDS: usize = 3;

#[derive(Clone)]
enum StreamReplacementRule {
    Plain {
        from: String,
        to: String,
        case_sensitive: bool,
    },
    Regex {
        regex: Regex,
        to: String,
    },
}

#[derive(Clone, Default)]
pub(crate) struct StreamChunkReplacementEngine {
    rules: Vec<StreamReplacementRule>,
}

impl StreamChunkReplacementEngine {
    fn from_settings(settings: &AppSettings) -> Option<Self> {
        if !settings.text_replacements_enabled || settings.text_replacements.is_empty() {
            return None;
        }
        Self::from_replacements(&settings.text_replacements)
    }

    pub(crate) fn from_replacements(replacements: &[TextReplacement]) -> Option<Self> {
        let mut rules = Vec::new();
        for replacement in replacements
            .iter()
            .filter(|replacement| replacement.enabled && !replacement.from.is_empty())
        {
            let to_processed = process_text_replacement_escapes(&replacement.to);
            if replacement.is_regex {
                let pattern = if replacement.case_sensitive {
                    replacement.from.clone()
                } else {
                    format!("(?i){}", replacement.from)
                };

                match Regex::new(&pattern) {
                    Ok(regex) => rules.push(StreamReplacementRule::Regex {
                        regex,
                        to: to_processed,
                    }),
                    Err(err) => {
                        warn!(
                            "Invalid regex pattern '{}' in stream text replacement: {}",
                            replacement.from, err
                        );
                    }
                }
                continue;
            }

            let from_processed = process_text_replacement_escapes(&replacement.from);
            if from_processed.is_empty() {
                continue;
            }

            rules.push(StreamReplacementRule::Plain {
                from: from_processed,
                to: to_processed,
                case_sensitive: replacement.case_sensitive,
            });
        }

        if rules.is_empty() {
            None
        } else {
            Some(Self { rules })
        }
    }

    pub(crate) fn apply(&self, text: &str) -> String {
        let mut result = text.to_string();
        for rule in &self.rules {
            result = match rule {
                StreamReplacementRule::Plain {
                    from,
                    to,
                    case_sensitive,
                } => {
                    if *case_sensitive {
                        result.replace(from, to)
                    } else {
                        replace_case_insensitive(&result, from, to)
                    }
                }
                StreamReplacementRule::Regex { regex, to } => {
                    regex.replace_all(&result, to.as_str()).to_string()
                }
            };
        }
        result
    }
}

#[derive(Clone, Default)]
pub struct StreamChunkProcessor {
    pending_raw: String,
    stable_tail_words: usize,
    fuzzy_enabled: bool,
    custom_words: Vec<String>,
    word_correction_threshold: f64,
    custom_words_ngram_enabled: bool,
    replacements: Option<StreamChunkReplacementEngine>,
    leading_mode: OutputWhitespaceMode,
    leading_applied: bool,
    last_output_character: Option<char>,
    /// Spoken end-word gate of this recording operation.
    end_word: Option<(u64, crate::spoken_end_word::Gate)>,
}

impl StreamChunkProcessor {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let fuzzy_enabled = settings.custom_words_enabled
            && !settings.custom_words.is_empty()
            && settings.soniox_realtime_fuzzy_correction_enabled;
        let stable_tail_words =
            if fuzzy_enabled && settings.soniox_realtime_keep_safety_buffer_enabled {
                DEFAULT_STABLE_TAIL_WORDS
            } else {
                0
            };

        Self {
            pending_raw: String::new(),
            stable_tail_words,
            fuzzy_enabled,
            custom_words: settings.custom_words.clone(),
            word_correction_threshold: settings.word_correction_threshold,
            custom_words_ngram_enabled: settings.custom_words_ngram_enabled,
            replacements: StreamChunkReplacementEngine::from_settings(settings),
            leading_mode: settings.output_whitespace_leading_mode,
            leading_applied: false,
            last_output_character: None,
            end_word: None,
        }
    }

    pub(crate) fn set_end_word_gate(&mut self, operation_id: u64, gate: crate::spoken_end_word::Gate) {
        self.end_word = Some((operation_id, gate));
    }

    /// Instant stop keeps finalized text, including what only the gate held back.
    pub(crate) fn take_end_word_hold(&mut self) -> String {
        let Some((operation_id, gate)) = &mut self.end_word else {
            return String::new();
        };
        let held = gate.flush(crate::spoken_end_word::keeps_phrase(*operation_id));
        // Behind a safety buffer it is dropped together with that buffer.
        if held.is_empty() || self.stable_tail_words > 0 {
            return String::new();
        }
        self.pending_raw.push_str(&held);
        self.flush()
    }

    pub fn push_chunk(&mut self, raw_chunk: &str) -> String {
        if raw_chunk.is_empty() {
            return String::new();
        }

        match &mut self.end_word {
            Some((operation_id, gate)) => {
                let bypass = crate::spoken_end_word::gate_bypassed(*operation_id);
                let released = gate.push(raw_chunk, bypass);
                self.pending_raw.push_str(&released);
            }
            None => self.pending_raw.push_str(raw_chunk),
        }
        let stable_end = stable_prefix_end(&self.pending_raw, self.stable_tail_words);
        if stable_end == 0 {
            return String::new();
        }

        let stable_raw = self.pending_raw[..stable_end].to_string();
        self.pending_raw.drain(..stable_end);
        self.process_pipeline(&stable_raw)
    }

    pub fn flush(&mut self) -> String {
        if let Some((operation_id, gate)) = &mut self.end_word {
            let bypass = crate::spoken_end_word::keeps_phrase(*operation_id);
            let held = gate.flush(bypass);
            self.pending_raw.push_str(&held);
        }
        if self.pending_raw.is_empty() {
            return String::new();
        }

        let remaining = std::mem::take(&mut self.pending_raw);
        self.process_pipeline(&remaining)
    }

    pub fn flush_with_trailing_space(&mut self) -> String {
        let mut tail = self.flush();
        if tail.chars().last().or(self.last_output_character).is_some_and(|ch| !ch.is_whitespace()) {
            tail.push(' ');
        }
        tail
    }

    /// Flush pending text without manufacturing a final separator. A provider's
    /// standalone completion whitespace is discarded, while any tail containing
    /// real text or punctuation is preserved exactly.
    pub fn flush_without_standalone_whitespace(&mut self) -> String {
        let tail = self.flush();
        if !tail.is_empty() && tail.chars().all(char::is_whitespace) {
            String::new()
        } else {
            tail
        }
    }

    pub fn record_output_ending(&mut self, character: Option<char>) {
        if character.is_some() {
            self.last_output_character = character;
        }
    }

    fn process_pipeline(&mut self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }

        // Order is fixed for Soniox realtime chunks:
        // fuzzy custom words -> text replacements -> paste delta.
        let corrected = if self.fuzzy_enabled {
            apply_custom_words_preserving_whitespace(
                text,
                &self.custom_words,
                self.word_correction_threshold,
                self.custom_words_ngram_enabled,
            )
        } else {
            text.to_string()
        };

        let mut processed = match &self.replacements {
            Some(engine) => engine.apply(&corrected),
            None => corrected,
        };

        if !self.leading_applied {
            if processed.is_empty() {
                return processed;
            }

            processed = match self.leading_mode {
                OutputWhitespaceMode::Preserve => processed,
                OutputWhitespaceMode::RemoveIfPresent => processed
                    .trim_start_matches(char::is_whitespace)
                    .to_string(),
                OutputWhitespaceMode::AddIfMissing => {
                    if processed
                        .chars()
                        .next()
                        .map(|ch| ch.is_whitespace())
                        .unwrap_or(false)
                    {
                        processed
                    } else {
                        format!(" {}", processed)
                    }
                }
            };

            // For remove-if-present, keep applying until the first non-whitespace
            // character is emitted; this handles initial whitespace-only chunks.
            self.leading_applied =
                self.leading_mode != OutputWhitespaceMode::RemoveIfPresent || !processed.is_empty();

            if processed.is_empty() {
                return processed;
            }
        }

        crate::text_replacement_decapitalize::maybe_decapitalize_next_chunk_realtime(&processed)
    }
}

fn apply_custom_words_preserving_whitespace(
    text: &str,
    custom_words: &[String],
    threshold: f64,
    enable_ngram: bool,
) -> String {
    if text.is_empty() || custom_words.is_empty() {
        return text.to_string();
    }

    let leading_bytes = count_leading_whitespace_bytes(text);
    let trailing_bytes = count_trailing_whitespace_bytes(text);
    let core_end = text.len().saturating_sub(trailing_bytes);
    let core = if leading_bytes <= core_end {
        &text[leading_bytes..core_end]
    } else {
        ""
    };

    if core.is_empty() {
        return text.to_string();
    }

    // apply_custom_words() tokenizes by whitespace and rejoins with single spaces.
    // Skip fuzzy for this chunk if internal whitespace is non-trivial so we do not
    // normalize tabs/newlines or repeated spaces in streaming output.
    let has_complex_whitespace =
        core.contains("  ") || core.chars().any(|c| matches!(c, '\n' | '\r' | '\t'));
    if has_complex_whitespace {
        return text.to_string();
    }

    let corrected_core = apply_custom_words(core, custom_words, threshold, enable_ngram);
    let mut out = String::with_capacity(text.len() + corrected_core.len());
    out.push_str(&text[..leading_bytes]);
    out.push_str(&corrected_core);
    out.push_str(&text[core_end..]);
    out
}

fn count_leading_whitespace_bytes(text: &str) -> usize {
    let mut total = 0;
    for ch in text.chars() {
        if !ch.is_whitespace() {
            break;
        }
        total += ch.len_utf8();
    }
    total
}

fn count_trailing_whitespace_bytes(text: &str) -> usize {
    let mut total = 0;
    for ch in text.chars().rev() {
        if !ch.is_whitespace() {
            break;
        }
        total += ch.len_utf8();
    }
    total
}

pub(crate) fn stable_prefix_end(text: &str, tail_words: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    if tail_words == 0 {
        return text.len();
    }

    let mut token_starts: Vec<usize> = Vec::new();
    let mut in_token = false;

    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            in_token = false;
            continue;
        }
        if !in_token {
            token_starts.push(idx);
            in_token = true;
        }
    }

    if token_starts.len() <= tail_words {
        0
    } else {
        token_starts[token_starts.len() - tail_words]
    }
}

fn replace_case_insensitive(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_string();
    }

    let pattern = format!("(?i){}", regex::escape(from));
    match Regex::new(&pattern) {
        Ok(re) => re.replace_all(text, regex::NoExpand(to)).into_owned(),
        Err(err) => {
            warn!(
                "Failed to build case-insensitive replacement regex for '{}': {}",
                from, err
            );
            text.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StreamChunkProcessor;

    #[test]
    fn flush_without_standalone_whitespace_discards_provider_separator() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        let mut processor = StreamChunkProcessor::default();
        processor.pending_raw = " ".to_string();

        assert_eq!(processor.flush_without_standalone_whitespace(), "");
    }

    #[test]
    fn flush_without_standalone_whitespace_preserves_real_tail() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        let mut processor = StreamChunkProcessor::default();
        processor.pending_raw = "late words. ".to_string();

        assert_eq!(
            processor.flush_without_standalone_whitespace(),
            "late words. "
        );
    }

    #[test]
    fn gemini_cutoff_adds_one_space_after_confirmed_insertion() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        let mut processor = StreamChunkProcessor::default();
        let inserted = processor.push_chunk("Already inserted.");
        assert_eq!(inserted, "Already inserted.");
        processor.record_output_ending(inserted.chars().last());
        let tail = processor.flush_with_trailing_space();
        assert_eq!(tail, " ");
        processor.record_output_ending(tail.chars().last());
        assert_eq!(processor.flush_with_trailing_space(), "");
    }

    #[test]
    fn gemini_cutoff_does_not_add_space_when_nothing_was_inserted() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        let mut processor = StreamChunkProcessor::default();
        assert_eq!(processor.flush_with_trailing_space(), "");
        assert_eq!(processor.flush_without_standalone_whitespace(), "");
    }

    #[test]
    fn gemini_cutoff_preserves_existing_unicode_whitespace_without_an_extra_space() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        for ending in [' ', '\n', '\t', '\u{2003}'] {
            let mut processor = StreamChunkProcessor::default();
            processor.record_output_ending(Some(ending));
            assert_eq!(processor.flush_with_trailing_space(), "");
            processor.pending_raw = format!("tail{ending}");
            assert_eq!(processor.flush_with_trailing_space(), format!("tail{ending}"));
        }
    }

    #[test]
    fn gemini_cutoff_flushes_buffered_tail_once_with_or_without_final_separator() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        for append_space in [false, true] {
            let mut processor = StreamChunkProcessor::default();
            processor.stable_tail_words = 3;
            assert_eq!(processor.push_chunk("First four words arrive"), "First ");
            let tail = if append_space { processor.flush_with_trailing_space() }
                else { processor.flush_without_standalone_whitespace() };
            assert_eq!(tail, if append_space { "four words arrive " } else { "four words arrive" });
            processor.record_output_ending(tail.chars().last());
            assert_eq!(processor.flush(), "");
        }
    }

    #[test]
    fn gemini_cutoff_without_separator_discards_all_standalone_unicode_whitespace() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        let mut processor = StreamChunkProcessor::default();
        processor.pending_raw = " \t\n\u{2003}".to_string();
        assert_eq!(processor.flush_without_standalone_whitespace(), "");
        assert_eq!(processor.flush_without_standalone_whitespace(), "");
    }

    #[test]
    fn gemini_cutoff_treats_pending_punctuation_as_text() {
        let _guard = crate::text_replacement_decapitalize::TEST_MUTEX.lock().unwrap();
        let mut processor = StreamChunkProcessor::default();
        processor.pending_raw = "…".to_string();
        assert_eq!(processor.flush_without_standalone_whitespace(), "…");
        processor.pending_raw = "!".to_string();
        assert_eq!(processor.flush_with_trailing_space(), "! ");
    }
}
