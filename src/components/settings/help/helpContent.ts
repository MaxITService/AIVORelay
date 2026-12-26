import type { SidebarSection } from "../../Sidebar";

export interface HelpLinkTarget {
  destination: SidebarSection;
  searchEntryId: string;
}

export interface HelpWhatsNewItem extends HelpLinkTarget {
  key: string;
}

export interface HelpSubsectionDefinition {
  id: string;
  anchor: string;
  titleKey: string;
  summaryKey: string;
  summaryLinks?: Readonly<Record<string, HelpLinkTarget>>;
  warningKey?: string;
  destination: SidebarSection;
  destinationLabelKey: string;
}

export interface HelpSectionDefinition {
  id: string;
  anchor: string;
  titleKey: string;
  summaryKey: string;
  summaryLinks?: Readonly<Record<string, HelpLinkTarget>>;
  destination: SidebarSection;
  destinationLabelKey: string;
  subsections?: readonly HelpSubsectionDefinition[];
}

// A settings search entry opens the exact setting the same way settings search does.
export const WHATS_NEW_ITEMS: readonly HelpWhatsNewItem[] = [
  { key: "help.whatsNew.items.unloadInterfaceOnClose", destination: "advanced", searchEntryId: "unload-webview-on-close" },
  { key: "help.whatsNew.items.lightweightOverlays", destination: "userInterface", searchEntryId: "low-memory-overlay-design" },
  { key: "help.whatsNew.items.handsFreeStop", destination: "advanced", searchEntryId: "recording-silence-auto-stop" },
  { key: "help.whatsNew.items.annotateScreenshot", destination: "advanced", searchEntryId: "annotate-screenshot" },
  { key: "help.whatsNew.items.smartSpacing", destination: "textReplacement", searchEntryId: "smart-spacing" },
  { key: "help.whatsNew.items.videoTranscription", destination: "transcribeFile", searchEntryId: "file-transcription-input" },
  { key: "help.whatsNew.items.mediaKeyShortcuts", destination: "general", searchEntryId: "active-profile-shortcut" },
  { key: "help.whatsNew.items.postProcessingTools", destination: "postprocessing", searchEntryId: "custom-prompt-variables" },
  { key: "help.whatsNew.items.saveCancelledRecordings", destination: "advanced", searchEntryId: "save-cancelled-recordings-in-history" },
  { key: "help.whatsNew.items.interfaceLanguages", destination: "about", searchEntryId: "application-language" },
  { key: "help.whatsNew.items.reliableDictation", destination: "history", searchEntryId: "history" },
] as const;

export const HELP_SECTIONS: readonly HelpSectionDefinition[] = [
  {
    id: "transcription",
    anchor: "help-transcription",
    titleKey: "help.sections.transcription.title",
    summaryKey: "help.sections.transcription.summary",
    destination: "general",
    destinationLabelKey: "sidebar.general",
    subsections: [
      {
        id: "models",
        anchor: "help-models",
        titleKey: "help.sections.transcription.models.title",
        summaryKey: "help.sections.transcription.models.summary",
        warningKey: "help.sections.transcription.models.warning",
        destination: "models",
        destinationLabelKey: "sidebar.models",
      },
      {
        id: "speechProcessing",
        anchor: "help-speech-processing",
        titleKey: "help.sections.transcription.speechProcessing.title",
        summaryKey: "help.sections.transcription.speechProcessing.summary",
        summaryLinks: {
          speechMic: { destination: "general", searchEntryId: "microphone-boost" },
        },
        destination: "audioProcessing",
        destinationLabelKey: "sidebar.audioProcessing",
      },
      {
        id: "advanced",
        anchor: "help-advanced",
        titleKey: "help.sections.transcription.advanced.title",
        summaryKey: "help.sections.transcription.advanced.summary",
        summaryLinks: {
          history: { destination: "history", searchEntryId: "history" },
          unloadOnClose: { destination: "advanced", searchEntryId: "unload-webview-on-close" },
          dictationOnly: { destination: "advanced", searchEntryId: "speech-only-low-memory" },
          lowMemoryToggle: { destination: "advanced", searchEntryId: "low-memory-overlay-enabled" },
          lowMemoryDesign: { destination: "userInterface", searchEntryId: "low-memory-overlay-design" },
        },
        destination: "advanced",
        destinationLabelKey: "sidebar.advanced",
      },
    ],
  },
  {
    id: "postProcessing",
    anchor: "help-post-processing",
    titleKey: "help.sections.postProcessing.title",
    summaryKey: "help.sections.postProcessing.summary",
    destination: "postprocessing",
    destinationLabelKey: "sidebar.postProcessing",
  },
  {
    id: "aiReplace",
    anchor: "help-ai-replace",
    titleKey: "help.sections.aiReplace.title",
    summaryKey: "help.sections.aiReplace.summary",
    destination: "aiReplace",
    destinationLabelKey: "sidebar.aiReplace",
  },
  {
    id: "sendSelectedText",
    anchor: "help-send-selected-text",
    titleKey: "help.sections.sendSelectedText.title",
    summaryKey: "help.sections.sendSelectedText.summary",
    destination: "sendSelectedText",
    destinationLabelKey: "sidebar.sendSelectedText",
  },
  {
    id: "transcribeFile",
    anchor: "help-transcribe-file",
    titleKey: "help.sections.transcribeFile.title",
    summaryKey: "help.sections.transcribeFile.summary",
    destination: "transcribeFile",
    destinationLabelKey: "sidebar.transcribeFile",
  },
  {
    id: "liveMonitor",
    anchor: "help-live-monitor",
    titleKey: "help.sections.liveMonitor.title",
    summaryKey: "help.sections.liveMonitor.summary",
    destination: "liveSoundTranscription",
    destinationLabelKey: "sidebar.liveSoundTranscription",
  },
  {
    id: "speakSelectedText",
    anchor: "help-speak-selected-text",
    titleKey: "help.sections.speakSelectedText.title",
    summaryKey: "help.sections.speakSelectedText.summary",
    destination: "textToSpeech",
    destinationLabelKey: "sidebar.textToSpeech",
  },
  {
    id: "textFileToMp3",
    anchor: "help-text-file-to-mp3",
    titleKey: "help.sections.textFileToMp3.title",
    summaryKey: "help.sections.textFileToMp3.summary",
    destination: "ttsFiles",
    destinationLabelKey: "sidebar.ttsFiles",
  },
  {
    id: "voiceCommands",
    anchor: "help-voice-commands",
    titleKey: "help.sections.voiceCommands.title",
    summaryKey: "help.sections.voiceCommands.summary",
    destination: "debug",
    destinationLabelKey: "sidebar.debug",
  },
  {
    id: "notes",
    anchor: "help-notes",
    titleKey: "help.sections.notes.title",
    summaryKey: "help.sections.notes.summary",
    destination: "notes",
    destinationLabelKey: "sidebar.notes",
  },
  {
    id: "connector",
    anchor: "help-connector",
    titleKey: "help.sections.connector.title",
    summaryKey: "help.sections.connector.summary",
    destination: "browserConnector",
    destinationLabelKey: "sidebar.browserConnector",
  },
  {
    id: "textProcessing",
    anchor: "help-text-processing",
    titleKey: "help.sections.textProcessing.title",
    summaryKey: "help.sections.textProcessing.summary",
    destination: "textReplacement",
    destinationLabelKey: "sidebar.textReplacement",
  },
  {
    id: "history",
    anchor: "help-history",
    titleKey: "help.sections.history.title",
    summaryKey: "help.sections.history.summary",
    summaryLinks: {
      saveCancelled: { destination: "advanced", searchEntryId: "save-cancelled-recordings-in-history" },
    },
    destination: "history",
    destinationLabelKey: "sidebar.history",
  },
  {
    id: "benchmark",
    anchor: "help-benchmark",
    titleKey: "help.sections.benchmark.title",
    summaryKey: "help.sections.benchmark.summary",
    destination: "benchmark",
    destinationLabelKey: "sidebar.benchmark",
  },
  {
    id: "userInterface",
    anchor: "help-user-interface",
    titleKey: "help.sections.userInterface.title",
    summaryKey: "help.sections.userInterface.summary",
    summaryLinks: {
      lowMemoryToggle: { destination: "advanced", searchEntryId: "low-memory-overlay-enabled" },
      unloadOnClose: { destination: "advanced", searchEntryId: "unload-webview-on-close" },
    },
    destination: "userInterface",
    destinationLabelKey: "sidebar.userInterface",
  },
  {
    id: "debug",
    anchor: "help-debug",
    titleKey: "help.sections.debug.title",
    summaryKey: "help.sections.debug.summary",
    destination: "debug",
    destinationLabelKey: "sidebar.debug",
  },
] as const;
