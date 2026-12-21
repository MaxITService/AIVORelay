import type { SidebarSection } from "../Sidebar";

/** Help topic that explains each settings section. */
export const QUICK_HELP_ANCHORS: Partial<Record<SidebarSection, string>> = {
  general: "help-transcription",
  notes: "help-notes",
  models: "help-models",
  advanced: "help-advanced",
  postprocessing: "help-post-processing",
  aiReplace: "help-ai-replace",
  sendSelectedText: "help-send-selected-text",
  voiceCommands: "help-voice-commands",
  browserConnector: "help-connector",
  textReplacement: "help-text-processing",
  userInterface: "help-user-interface",
  history: "help-history",
  benchmark: "help-benchmark",
  audioProcessing: "help-speech-processing",
  debug: "help-debug",
  liveSoundTranscription: "help-live-monitor",
  transcribeFile: "help-transcribe-file",
  textToSpeech: "help-speak-selected-text",
  ttsFiles: "help-text-file-to-mp3",
};
