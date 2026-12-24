//! Which recordings warm up the LLM connection.
use super::*;
use crate::settings::get_default_settings;

const PROMPT_ID: &str = "warmup_test_prompt";

fn configured_settings() -> AppSettings {
    let mut settings = get_default_settings();
    settings.post_process_connection_warmup = true;
    settings.post_process_enabled = true;
    settings.post_process_provider_id = "groq".to_string();
    settings
        .post_process_models
        .insert("groq".to_string(), "some-model".to_string());
    settings.post_process_prompts = vec![crate::settings::LLMPrompt {
        id: PROMPT_ID.to_string(),
        name: "Test".to_string(),
        prompt: "Fix: ${output}".to_string(),
    }];
    settings.post_process_selected_prompt_id = Some(PROMPT_ID.to_string());
    settings
}

fn profile(json: serde_json::Value) -> TranscriptionProfile {
    let mut value = serde_json::json!({
        "id": "profile_warmup",
        "name": "Warm-up",
        "language": "auto",
        "translate_to_english": false
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(json.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

fn feature(settings: &AppSettings, binding: &str) -> Option<LlmFeature> {
    post_process_warmup_feature(settings, binding, None, false)
}

#[test]
fn setting_is_off_by_default_and_gates_everything() {
    assert!(!get_default_settings().post_process_connection_warmup);

    let mut settings = configured_settings();
    assert_eq!(feature(&settings, "transcribe"), Some(LlmFeature::PostProcessing));
    settings.post_process_connection_warmup = false;
    for binding in ["transcribe", "send_to_extension", "ai_replace_selection"] {
        assert_eq!(feature(&settings, binding), None, "{binding}");
    }
}

#[test]
fn transcription_actions_warm_up_post_processing() {
    let settings = configured_settings();
    for binding in [
        "transcribe",
        "transcribe_profile_example",
        "send_to_extension",
        "send_to_extension_with_selection",
        "annotate_screenshot",
    ] {
        assert_eq!(
            feature(&settings, binding),
            Some(LlmFeature::PostProcessing),
            "{binding}"
        );
    }
}

#[test]
fn actions_without_a_post_processing_pass_never_warm_up() {
    let settings = configured_settings();
    for binding in [
        "voice_command",
        "record_note",
        "send_screenshot_to_extension",
        LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
        "cancel",
    ] {
        assert_eq!(feature(&settings, binding), None, "{binding}");
    }
}

#[test]
fn post_processing_must_be_requested_and_configured() {
    let mut settings = configured_settings();
    settings.post_process_enabled = false;
    assert_eq!(feature(&settings, "transcribe"), None);

    // Forced from the command line even though the toggle is off.
    assert_eq!(
        post_process_warmup_feature(&settings, "transcribe", None, true),
        Some(LlmFeature::PostProcessing)
    );

    let mut blank_model = configured_settings();
    blank_model
        .post_process_models
        .insert("groq".to_string(), "  ".to_string());
    assert_eq!(feature(&blank_model, "transcribe"), None);

    let mut no_model = configured_settings();
    no_model.post_process_models.clear();
    assert_eq!(feature(&no_model, "transcribe"), None);

    let mut blank_prompt = configured_settings();
    blank_prompt.post_process_prompts[0].prompt = " \n".to_string();
    assert_eq!(feature(&blank_prompt, "transcribe"), None);

    let mut no_prompt = configured_settings();
    no_prompt.post_process_selected_prompt_id = None;
    assert_eq!(feature(&no_prompt, "transcribe"), None);

    let mut no_provider = configured_settings();
    no_provider.post_process_provider_id = "missing".to_string();
    assert_eq!(feature(&no_provider, "transcribe"), None);
}

#[test]
fn the_captured_profile_decides_for_dictation() {
    let mut settings = configured_settings();
    settings.post_process_enabled = false;
    let enabled = profile(serde_json::json!({ "llm_post_process_enabled": true }));
    let disabled = profile(serde_json::json!({ "llm_post_process_enabled": false }));

    assert_eq!(
        post_process_warmup_feature(&settings, "transcribe_profile_warmup", Some(&enabled), false),
        Some(LlmFeature::PostProcessing)
    );
    settings.post_process_enabled = true;
    assert_eq!(
        post_process_warmup_feature(&settings, "transcribe_profile_warmup", Some(&disabled), false),
        None
    );
}

#[test]
fn profile_model_and_prompt_overrides_count() {
    let mut settings = configured_settings();
    settings.post_process_models.clear();
    let with_model = profile(serde_json::json!({
        "llm_post_process_enabled": true,
        "llm_model_override": "profile-model"
    }));
    settings.transcription_profiles.push(with_model.clone());
    assert_eq!(
        post_process_warmup_feature(&settings, "transcribe_profile_warmup", Some(&with_model), false),
        Some(LlmFeature::PostProcessing)
    );

    let mut blank_global_prompt = configured_settings();
    blank_global_prompt.post_process_prompts[0].prompt = String::new();
    let with_prompt = profile(serde_json::json!({
        "llm_post_process_enabled": true,
        "llm_prompt_override": "Profile prompt"
    }));
    blank_global_prompt.transcription_profiles.push(with_prompt.clone());
    assert_eq!(
        post_process_warmup_feature(
            &blank_global_prompt,
            "transcribe_profile_warmup",
            Some(&with_prompt),
            false
        ),
        Some(LlmFeature::PostProcessing)
    );
}

#[test]
fn ai_replace_uses_its_own_provider_and_model() {
    let mut settings = configured_settings();
    settings.post_process_enabled = false;

    // Inherits the post-processing provider and model.
    assert_eq!(
        feature(&settings, "ai_replace_selection"),
        Some(LlmFeature::AiReplace)
    );

    settings.ai_replace_provider_id = Some("openai".to_string());
    assert_eq!(feature(&settings, "ai_replace_selection"), None);
    settings
        .ai_replace_models
        .insert("openai".to_string(), "replace-model".to_string());
    assert_eq!(
        feature(&settings, "ai_replace_selection"),
        Some(LlmFeature::AiReplace)
    );

    settings.ai_replace_provider_id = Some("missing".to_string());
    assert_eq!(feature(&settings, "ai_replace_selection"), None);
}
