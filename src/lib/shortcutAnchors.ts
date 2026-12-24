import type { SidebarSection } from "@/components/Sidebar";

const SHORTCUT_SECTION_BY_ID: Record<string, SidebarSection> = {
  ai_replace_selection: "aiReplace",
  annotate_screenshot: "advanced",
  cancel: "general",
  cycle_profile: "general",
  preview_delete_last_word: "userInterface",
  record_note: "notes",
  repaste_last: "history",
  read_clipboard: "textToSpeech",
  read_selection_tts: "textToSpeech",
  read_selection_direct_tts: "textToSpeech",
  send_screenshot_to_extension: "browserConnector",
  send_to_extension: "browserConnector",
  send_to_extension_with_selection: "browserConnector",
  spawn_button: "userInterface",
  text_replacement_decapitalize_after_edit_key: "textReplacement",
  text_replacement_decapitalize_after_edit_secondary_key: "textReplacement",
  transcribe: "general",
  transcribe_default: "general",
  tts_play_history_fallback: "textToSpeech",
  voice_command: "voiceCommands",
};

export const getShortcutAnchorId = (shortcutId: string): string =>
  `shortcut-${shortcutId.replace(/[^a-zA-Z0-9_-]/g, "-")}`;

export const getShortcutSettingsSection = (
  shortcutId: string,
): SidebarSection => {
  if (shortcutId.startsWith("transcribe_")) {
    return "general";
  }
  if (shortcutId.startsWith("send_selected_text_")) {
    return "sendSelectedText";
  }

  return SHORTCUT_SECTION_BY_ID[shortcutId] ?? "general";
};
