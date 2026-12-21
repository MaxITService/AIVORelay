import type { SidebarSection } from "../Sidebar";

/**
 * Sections that do related work share a colour. App sets the family on <html>,
 * where src/theme/multicolor.css turns it into the accent, slab and tint tokens.
 */
export type SectionFamily = "voice" | "mind" | "text" | "file" | "system";

/** Plate mode: cos(nπx)·cos(mπy) + sign·cos(mπx)·cos(nπy). */
export type PlateMode = readonly [n: number, m: number, sign: 1 | -1];

export const SECTION_STAGE: Record<
  SidebarSection,
  { family: SectionFamily; mode: PlateMode }
> = {
  general: { family: "voice", mode: [3, 7, 1] },
  notes: { family: "voice", mode: [2, 5, 1] },
  history: { family: "voice", mode: [4, 7, -1] },
  audioProcessing: { family: "voice", mode: [5, 8, 1] },
  liveSoundTranscription: { family: "voice", mode: [1, 6, 1] },
  models: { family: "mind", mode: [5, 7, 1] },
  postprocessing: { family: "mind", mode: [3, 8, -1] },
  aiReplace: { family: "mind", mode: [2, 7, 1] },
  voiceCommands: { family: "mind", mode: [4, 9, 1] },
  benchmark: { family: "mind", mode: [1, 8, -1] },
  textReplacement: { family: "text", mode: [4, 6, 1] },
  sendSelectedText: { family: "text", mode: [2, 9, -1] },
  browserConnector: { family: "text", mode: [3, 5, 1] },
  transcribeFile: { family: "file", mode: [5, 9, -1] },
  textToSpeech: { family: "file", mode: [2, 6, 1] },
  ttsFiles: { family: "file", mode: [4, 8, 1] },
  advanced: { family: "system", mode: [6, 8, 1] },
  userInterface: { family: "system", mode: [1, 7, 1] },
  debug: { family: "system", mode: [5, 6, -1] },
  help: { family: "system", mode: [2, 4, 1] },
  about: { family: "system", mode: [3, 6, 1] },
};
