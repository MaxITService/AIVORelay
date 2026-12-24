export interface HelpSearchResult {
  anchor: string;
  score: number;
}

interface HelpSearchRecord {
  anchor: string;
  title: string;
  summary: string;
  destination: string;
  keywords: readonly string[];
}

const HELP_SEARCH_RECORDS: readonly HelpSearchRecord[] = [
  {
    anchor: "help-transcription",
    title: "Press a key. Speak. Text appears.",
    summary:
      "In Speech / Mic, choose your microphone, then open Default (Global) to set a model and shortcut. Press the shortcut and speak. For another setup, click Create New Profile. In a profile, open More → Key presses before and after insertion. Set “Press this key after recording ends, before insertion” to open chat and “Press this key after insertion” to send text.",
    destination: "Speech / Mic",
    keywords: ["speech", "mic", "microphone", "shortcut", "cancel", "shared shortcut", "tap", "hold", "dictation", "voice", "profile", "text output", "before insertion", "after insertion", "профиль", "вывод текста", "dashboard", "дашборд"],
  },
  {
    anchor: "help-models",
    title: "Choose a local model or cloud provider.",
    summary:
      "Local models run on your computer. They usually do not need an online account or usage payments, but they need enough disk space, memory, and processing power. Cloud/API providers run online. You usually need to sign in to the provider’s website or console, enable the service, create an API key, and usually add a payment method or credits. Cloud providers may charge for each request. They can have free plans with limits. AivoRelay does not control provider prices. Check the provider’s pricing and usage limits before using it. Never share your API key. It is a secret code that can let someone use your provider account and spend your money on API requests. If the key is exposed, revoke it in the provider’s console and create a new one. Software or network problems can also cause API credits to be used unexpectedly. Avoid adding large amounts of money to an API account, and set spending limits or usage caps wherever the provider allows them.",
    destination: "Models",
    keywords: [
      "model",
      "local",
      "cloud",
      "provider",
      "speech to text",
      "STT",
      "account",
      "sign in",
      "console",
      "API key",
      "revoke",
      "exposed",
      "secret",
      "billing",
      "payment",
      "credits",
      "price",
      "cost",
      "free plan",
      "usage limits",
      "spending limit",
      "usage cap",
      "unexpected usage",
      "astra",
      "gemini neon",
      "gemini helium",
      "fallback",
      "codex",
      "antigravity",
      "whisper",
      "chunking",
      "moonshine",
    ],
  },
  {
    anchor: "help-speech-processing",
    title: "Filter silence and tune voice detection.",
    summary:
      "In Speech Processing, turn on silence removal, choose the Voice Activity Detection (VAD) engine, and tune Voice Detection Sensitivity to trim silence or reduce background noise and stuttering artifacts. Microphone input boost and noise cancellation are in Speech / Mic.",
    destination: "Speech Processing",
    keywords: ["audio", "speech processing", "VAD", "voice activity", "silence", "filter silence", "sensitivity", "stuttering", "noise", "boost", "microphone"],
  },
  {
    anchor: "help-advanced",
    title: "Control advanced application behaviour.",
    summary:
      "Advanced contains less common controls. Use it to change startup, recording limits, playback muting, or model acceleration.",
    destination: "Advanced",
    keywords: ["advanced", "startup", "recording limits", "mute", "acceleration", "behaviour"],
  },
  {
    anchor: "help-post-processing",
    title: "Speak naturally. AI cleans up the result.",
    summary: "An LLM is an AI text editor. It can fix wording after speech becomes text.",
    destination: "LLM Post Processing",
    keywords: ["LLM", "AI", "clean", "cleanup", "rewrite", "post processing", "Codex", "Claude Code", "Antigravity"],
  },
  {
    anchor: "help-ai-replace",
    title: "Select text. Say what to change. It is replaced.",
    summary:
      "Select text, then say what you want changed. AI returns replacement text for the selection.",
    destination: "AI Replace",
    keywords: ["selection", "replace", "rewrite", "instruction"],
  },
  {
    anchor: "help-send-selected-text",
    title: "Select text. Save it or run a command.",
    summary:
      "On Windows, Send Selected Text captures selected text with a shortcut, saves it to Markdown or JSON (creating, appending, or overwriting files), and can optionally run a custom command or script on the saved file.",
    destination: "Send Selected Text",
    keywords: ["selected text", "save", "Markdown", "JSON", "preset", "command", "script", "append", "export", "выделенный текст"],
  },
  {
    anchor: "help-transcribe-file",
    title: "Choose an audio or video file. Get text.",
    summary:
      "Choose a supported audio or video file (WAV, MP3, M4A, OGG/OGA, Opus, FLAC, WebM, MP4, MKV, MOV, or M4V). AivoRelay creates a text transcript you can save.",
    destination: "Transcribe File",
    keywords: ["file", "audio", "wav", "mp3", "m4a", "ogg", "oga", "opus", "flac", "webm", "video", "mp4", "mkv", "mov", "m4v", "transcript", "SRT", "VTT"],
  },
  {
    anchor: "help-live-monitor",
    title: "Play computer audio. See the words live.",
    summary:
      "Play audio from your computer. AivoRelay writes the words while the audio plays.",
    destination: "Live Monitor",
    keywords: ["live", "monitor", "computer audio", "loopback", "stream"],
  },
  {
    anchor: "help-speak-selected-text",
    title: "Select text. Press a key. Hear it spoken.",
    summary:
      "Open Speak selected text, choose a provider, and start with its recommended preset. Assign a shortcut under Actions, then select text in any app and press the shortcut to hear it aloud. You can read the clipboard, copy selected text first, or read a selection directly where Windows supports it; cloud providers send text online, while Windows voices and local models keep speech generation on this computer.",
    destination: "Speak selected text",
    keywords: [
      "text to speech",
      "TTS",
      "read aloud",
      "voice",
      "provider",
      "preset",
      "shortcut",
      "speed",
      "playback",
      "history",
      "read clipboard",
      "copy and read",
      "direct selection",
      "local",
      "cloud",
      "clipboard",
    ],
  },
  {
    anchor: "help-text-file-to-mp3",
    title: "Choose text files. Get MP3, Opus, or WAV audio.",
    summary:
      "Open Text file to mp3, choose a provider, and select a text or Markdown file. Choose MP3, Opus, or WAV, select where to save it, and start conversion; File Operations has its own settings, while synthesis presets can be shared with Speak selected text. The page also supports multiple files, folders, resumable work, folder automation, and File History; optional LLM cleanup can send text online.",
    destination: "Text file to mp3",
    keywords: [
      "text file",
      "Markdown",
      "MP3",
      "Opus",
      "WAV",
      "Kokoro",
      "Qwen",
      "audio",
      "convert",
      "provider",
      "preset",
      "batch",
      "folder",
      "automation",
      "resume",
      "history",
      "bitrate",
      "file operations",
      "synthesis preset",
      "LLM cleanup",
      "local",
      "cloud",
      "CLI",
    ],
  },
  {
    anchor: "help-voice-commands",
    title: "Speak a command. AivoRelay performs it.",
    summary:
      "Voice Commands lets AivoRelay run a saved script or an AI-generated PowerShell command after you speak. It is Windows-only and experimental; open Debug → Experimental Features → Voice Commands, accept the warning, then turn on Enable Voice Commands on the Voice Commands page. This Help entry stays visible while the feature is off so you can find these instructions.",
    destination: "Debug",
    keywords: [
      "voice command",
      "command",
      "action",
      "automation",
      "enable",
      "PowerShell",
      "script",
      "risk",
      "warning",
      "experimental",
      "Debug",
    ],
  },
  {
    anchor: "help-notes",
    title: "Dictate into a scratchpad and save notes.",
    summary:
      "Notes is an experimental scratchpad where you can dictate or type drafts and save copies to your chosen folder as text or Markdown. To turn it on, open Debug → Experimental Features → Notes (experimental) and accept the confirmation.",
    destination: "Notes",
    keywords: ["notes", "voice notes", "draft", "scratchpad", "Markdown", "experimental", "заметки"],
  },
  {
    anchor: "help-connector",
    title: "Connect to an LLM chat open in Chrome via the separate extension.",
    summary:
      "The Connector sends text from AivoRelay to a web chat, such as ChatGPT or Claude, open in Chrome through a separate extension. Open Connector to set up that connection.",
    destination: "Connector",
    keywords: ["Chrome", "extension", "browser", "ChatGPT", "Claude", "connector"],
  },
  {
    anchor: "help-text-processing",
    title: "Add corrections once. Apply them automatically.",
    summary:
      "Add a replacement such as a common spelling fix. AivoRelay applies it when matching text appears.",
    destination: "Text Processing",
    keywords: ["correction", "replacement", "rule", "text", "automatic"],
  },
  {
    anchor: "help-history",
    title: "Find your previous transcriptions.",
    summary:
      "In History, type in Search transcriptions to find saved text; matches are highlighted. To recognize a saved recording again with your active profile, click its circular-arrow button (Re-transcribe). Live models work too.",
    destination: "History",
    keywords: ["history", "previous", "recording", "transcription", "search", "re-transcribe", "live replay", "история", "поиск", "перетранскрибировать"],
  },
  {
    anchor: "help-benchmark",
    title: "Compare models and audio settings side by side.",
    summary:
      "Record or import sample clips, run them across different transcription models, boost, noise cancellation, or VAD settings, and compare transcripts and timing against a reference text.",
    destination: "Benchmark",
    keywords: ["benchmark", "compare", "clips", "speed", "accuracy", "reference", "sweep", "VAD", "boost", "бенчмарк", "сравнение"],
  },
  {
    anchor: "help-user-interface",
    title: "Choose how results appear.",
    summary:
      "Open User Interface → Recording Overlay → Preset Packs and click a preset to change the recording indicator. You can also save your own style and export or import it. To change how the app window looks, choose an Interface Theme on the same page; Workspace adds zoom and light and dark modes.",
    destination: "User Interface",
    keywords: ["UI", "interface", "overlay", "preview", "appearance", "theme", "dark", "light", "zoom", "preset", "export", "import", "пресет", "тема", "multicolor", "classic", "colors", "colours", "light mode", "night mode", "ui scale", "text size", "font size", "bigger text", "larger text", "тёмная тема", "светлая тема", "тёмный режим", "светлый режим", "ночной режим", "ночная тема", "рабочая область", "мультиколор", "оформление", "внешний вид", "увеличить масштаб", "размер текста", "размер шрифта"],
  },
  {
    anchor: "help-debug",
    title: "Test features and diagnose problems.",
    summary:
      "Debug contains tests, logs, and diagnostic tools. Open it when a feature does not behave as expected.",
    destination: "Debug",
    keywords: ["debug", "test", "diagnose", "logs", "troubleshoot"],
  },
];

const normalize = (value: string) =>
  value
    .toLocaleLowerCase()
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "");

export const searchHelp = (query: string): HelpSearchResult[] => {
  const normalizedQuery = normalize(query.trim());
  if (!normalizedQuery) return [];

  const words = normalizedQuery.split(/\s+/).filter(Boolean);

  return HELP_SEARCH_RECORDS.map((record) => {
    const fields = [
      { value: normalize(record.title), weight: 8 },
      { value: normalize(record.destination), weight: 7 },
      { value: normalize(record.summary), weight: 5 },
      ...record.keywords.map((keyword) => ({
        value: normalize(keyword),
        weight: 3,
      })),
    ];

    let score = 0;
    for (const word of words) {
      const matchingField = fields.find((field) => field.value.includes(word));
      if (matchingField) score += matchingField.weight;
    }

    if (normalize(record.title).includes(normalizedQuery)) score += 8;
    if (normalize(record.destination) === normalizedQuery) score += 10;
    // A whole phrase listed as a keyword beats records that only share one of its words.
    if (words.length > 1 && record.keywords.some((keyword) => normalize(keyword) === normalizedQuery)) score += 10;

    return { anchor: record.anchor, score };
  })
    .filter((result) => result.score > 0)
    .sort((a, b) => b.score - a.score)
    .slice(0, 8);
};
