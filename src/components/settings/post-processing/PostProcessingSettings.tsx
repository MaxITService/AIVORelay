import { trackPageWork } from "@/hooks/useWebviewBusy";
import { useSettingsStore } from "@/stores/settingsStore";
import React, { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { type as getOsType } from "@tauri-apps/plugin-os";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  Info,
  Loader2,
  RefreshCcw,
  Trash2,
} from "lucide-react";
import { commands, type LlmPostProcessBenchmarkResult } from "@/bindings";
import {
  cliKind,
  cliSettings,
  reportKey,
  requiresOptIn,
  useCliReports,
} from "@/lib/subscriptionCli";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { sessionToast as toast } from "@/lib/sessionToast";
import { useNavigationStore } from "@/stores/navigationStore";
import { openCliSettings } from "./CliStatusPanel";
import { CustomPromptVariablesSettings } from "./CustomPromptVariablesSettings";
import { PromptVariableChips } from "./PromptVariableChips";

import { SettingsGroup } from "../../ui/SettingsGroup";
import { TellMeMore } from "../../ui/TellMeMore";
import { SettingContainer } from "../../ui/SettingContainer";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { Button } from "../../ui/Button";
import { Collapse } from "../../ui/Collapse";
import { Tooltip } from "../../ui/Tooltip";
import { ResetButton } from "../../ui/ResetButton";
import { Textarea } from "../../ui/Textarea";
import { TextFileActions } from "../../ui/TextFileActions";
import { PromptEditor } from "../PromptEditor";
import { PostProcessingToggle } from "../PostProcessingToggle";
import { LlmLiveStreamInsertToggle } from "../LlmLiveStreamInsertToggle";
import { SkipShortDictationsSetting } from "./SkipShortDictationsSetting";
import { ProviderSelect } from "../PostProcessingSettingsApi/ProviderSelect";
import { BaseUrlField } from "../PostProcessingSettingsApi/BaseUrlField";
import { useSharedApiKeys } from "../SharedApiKeys";
import { ModelSelect } from "../PostProcessingSettingsApi/ModelSelect";
import { usePostProcessProviderState } from "../PostProcessingSettingsApi/usePostProcessProviderState";
import { useSettings } from "../../../hooks/useSettings";
import { usePersistedSettingText } from "../../../hooks/usePersistedSettingText";
import { ExtendedThinkingSection } from "../ExtendedThinkingSection";
import { LlmConfigSection } from "../PostProcessingSettingsApi/LlmConfigSection";
import {
  getActiveProfilePostProcessingEnabled,
  getPostProcessingAvailability,
} from "../../../lib/postProcessingAvailability";
import {
  openActiveTranscriptionProfile,
  openLivePreviewSettings,
} from "../../../lib/transcriptionProfileNavigation";



const PostProcessingSettingsApiComponent: React.FC = () => {
  const { t } = useTranslation();
  const postProcessState = usePostProcessProviderState();

  return (
    <div className="divide-y divide-mid-gray/10 space-y-6">
      <LlmConfigSection
        title={t("settings.postProcessing.api.transcription.title")}
        description={t("settings.postProcessing.api.transcription.description")}
        state={postProcessState}
        apiKeyFeature="post_processing"
        reasoningSettingPrefix="post_process"
      />
    </div>
  );
};

const ConnectionWarmupToggle: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();

  return (
    <ToggleSwitch
      id="settings-postprocess-connection-warmup"
      checked={Boolean(getSetting("post_process_connection_warmup"))}
      onChange={(enabled) => updateSetting("post_process_connection_warmup", enabled)}
      isUpdating={isUpdating("post_process_connection_warmup")}
      label={t("settings.postProcessing.connectionWarmup.title")}
      description={t("settings.postProcessing.connectionWarmup.description")}
      descriptionMode="inline"
      grouped={true}
    />
  );
};

const formatBenchmarkTimestamp = (timestampMs: number) =>
  new Date(timestampMs).toLocaleString();

const formatBenchmarkDuration = (durationMs: number) =>
  durationMs > 0 ? `${durationMs.toLocaleString()} ms` : "0 ms";

const formatBenchmarkRate = (t: TFunction, charsPerSecond: number) =>
  t("settings.postProcessing.benchmark.format.charsPerSecond", "{{rate}} chars/sec", {
    rate: charsPerSecond.toFixed(charsPerSecond >= 100 ? 0 : 1),
  });

const formatBenchmarkFirstToken = (t: TFunction, item: LlmPostProcessBenchmarkResult) => {
  if (item.first_token_ms != null) {
    return t("settings.postProcessing.benchmark.format.toFirstToken", "{{duration}} to first token", {
      duration: formatBenchmarkDuration(item.first_token_ms),
    });
  }
  if (!item.stream_requested) {
    return t("settings.postProcessing.benchmark.format.streamingOff", "Streaming off");
  }
  return item.streamed || !item.success
    ? t("settings.postProcessing.benchmark.format.noFirstToken", "No first token")
    : t("settings.postProcessing.benchmark.format.answeredWithoutStreaming", "Answered without streaming");
};

const PostProcessingBenchmarkComponent: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const [isRunning, setIsRunning] = useState(false);
  const [expandedItems, setExpandedItems] = useState<Set<string>>(new Set());

  const collapsed = getSetting("post_process_benchmark_collapsed") ?? true;
  const customSystemPrompt = usePersistedSettingText(
    "post_process_benchmark_system_prompt",
  );
  const userMessage = usePersistedSettingText("post_process_benchmark_user_message");
  const log = getSetting("post_process_benchmark_log") ?? [];
  // When true (default), benchmark uses the currently selected post-processing prompt.
  // When false, user can type a custom system prompt.
  const useSelectedPrompt = getSetting("post_process_benchmark_use_selected_prompt") ?? true;
  const streamBenchmark = getSetting("post_process_benchmark_stream") ?? true;

  // Resolve the active post-processing prompt text for display and benchmark use.
  const prompts = getSetting("post_process_prompts") ?? [];
  const selectedPromptId = getSetting("post_process_selected_prompt_id") ?? "";
  const activePrompt = prompts.find((p) => p.id === selectedPromptId) ?? null;
  const activePromptText = activePrompt?.prompt ?? "";
  const activePromptName = activePrompt?.name ?? null;

  // The prompt actually sent to the LLM when running the benchmark.
  const effectiveSystemPrompt = useSelectedPrompt ? activePromptText : customSystemPrompt.draft;

  const updateCollapsed = (nextCollapsed: boolean) => {
    updateSetting("post_process_benchmark_collapsed", nextCollapsed);
  };

  const toggleItem = (itemKey: string) => {
    setExpandedItems((current) => {
      const next = new Set(current);
      if (next.has(itemKey)) {
        next.delete(itemKey);
      } else {
        next.add(itemKey);
      }
      return next;
    });
  };

  const runBenchmark = async () => {
    if (isRunning) return;

    setIsRunning(true);
    try {
      const result = await trackPageWork(commands.runLlmPostProcessBenchmark(
        effectiveSystemPrompt,
        userMessage.draft,
      ));
      if (result.status === "ok") {
        const currentLog = useSettingsStore.getState().settings?.post_process_benchmark_log ?? [];
        const nextLog = [result.data, ...currentLog].slice(0, 100);
        await updateSetting("post_process_benchmark_log", nextLog);
      } else {
        console.error("Failed to run LLM post-processing benchmark:", result.error);
      }
    } catch (error) {
      console.error("Failed to run LLM post-processing benchmark:", error);
    } finally {
      setIsRunning(false);
    }
  };

  const clearLog = async () => {
    setExpandedItems(new Set());
    await updateSetting("post_process_benchmark_log", []);
  };

  const removeLogItem = async (index: number) => {
    const nextLog = [...log];
    nextLog.splice(index, 1);
    await updateSetting("post_process_benchmark_log", nextLog);
  };

  const renderLogDetails = (item: LlmPostProcessBenchmarkResult) => (
    <div className="space-y-3 border-t border-white/[0.05] px-4 py-3 text-xs text-(--ink-2,#d8d8d8)">
      <div className="grid gap-2 sm:grid-cols-2">
        <div>
          <span className="text-(--ink-3,#a0a0a0)">
            {t("settings.postProcessing.benchmark.result.provider", "Provider:")}
          </span>{" "}
          {item.provider_label || item.provider_id || t("settings.postProcessing.benchmark.result.unknownProvider", "Unknown")}
        </div>
        <div>
          <span className="text-(--ink-3,#a0a0a0)">
            {t("settings.postProcessing.benchmark.result.model", "Model:")}
          </span>{" "}
          {item.model || t("settings.postProcessing.benchmark.result.notConfigured", "Not configured")}
        </div>
        <div>
          <span className="text-(--ink-3,#a0a0a0)">
            {t("settings.postProcessing.benchmark.result.duration", "Duration:")}
          </span>{" "}
          {formatBenchmarkDuration(item.duration_ms)}
        </div>
        <div>
          <span className="text-(--ink-3,#a0a0a0)">
            {t("settings.postProcessing.benchmark.firstToken", "First token:")}
          </span>{" "}
          {formatBenchmarkFirstToken(t, item)}
        </div>
        <div>
          <span className="text-(--ink-3,#a0a0a0)">
            {t("settings.postProcessing.benchmark.result.inputOutput", "Input / output:")}
          </span>{" "}
          {t("settings.postProcessing.benchmark.result.inputOutputValue", "{{input}} / {{output}} chars", {
            input: item.input_chars.toLocaleString(),
            output: item.output_chars.toLocaleString(),
          })}
        </div>
      </div>

      <div className="space-y-1.5">
        <div className="font-semibold text-(--ink,#f5f5f5)">
          {t("settings.postProcessing.benchmark.result.systemPrompt", "System Prompt")}
        </div>
        <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md border border-white/[0.06] bg-(--well,#101010)/80 p-3 text-(--ink-2,#d8d8d8)">
          {item.system_prompt || t("settings.postProcessing.benchmark.result.empty", "(empty)")}
        </pre>
      </div>

      <div className="space-y-1.5">
        <div className="font-semibold text-(--ink,#f5f5f5)">
          {t("settings.postProcessing.benchmark.result.userMessage", "User Message")}
        </div>
        <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md border border-white/[0.06] bg-(--well,#101010)/80 p-3 text-(--ink-2,#d8d8d8)">
          {item.user_message || t("settings.postProcessing.benchmark.result.empty", "(empty)")}
        </pre>
      </div>

      {item.response_text && (
        <div className="space-y-1.5">
          <div className="font-semibold text-(--ink,#f5f5f5)">
            {t("settings.postProcessing.benchmark.result.response", "Response")}
          </div>
          <pre className="max-h-64 overflow-auto whitespace-pre-wrap rounded-md border border-white/[0.06] bg-(--well,#101010)/80 p-3 text-(--ink-2,#d8d8d8)">
            {item.response_text}
          </pre>
        </div>
      )}

      {item.error && (
        <div className="space-y-1.5">
          <div className="font-semibold text-red-300">
            {t("settings.postProcessing.benchmark.result.errorDetails", "Error Details")}
          </div>
          <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md border border-red-500/20 bg-red-500/10 p-3 text-red-200">
            {item.error}
          </pre>
        </div>
      )}
    </div>
  );

  return (
    <SettingsGroup
      id="settings-llm-benchmark"
      title={t("settings.postProcessing.benchmark.title", "Benchmark")}
      description={t(
        "settings.postProcessing.benchmark.description",
        "Want to see how fast your model processes your own correction example? Add typical recognition mistakes here, run the benchmark, and compare latency and output quality across models.",
      )}
      collapsible={true}
      collapsed={collapsed}
      collapseLabel={t("settings.postProcessing.benchmark.collapse", "Collapse")}
      expandLabel={t("settings.postProcessing.benchmark.expand", "Expand")}
      onCollapsedChange={updateCollapsed}
    >
      <SettingContainer
        title={t(
          "settings.postProcessing.benchmark.systemPrompt.title",
          "System Prompt",
        )}
        description={t(
          "settings.postProcessing.benchmark.systemPrompt.description",
          "The correction instructions sent as the system message for this benchmark.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        {useSelectedPrompt ? (
          // "Use Active Prompt" mode: show read-only info about the active prompt.
          <div className="space-y-2">
            {activePrompt ? (
              <>
                <p className="text-sm text-(--ink-3,#a0a0a0)">
                  {t(
                    "settings.postProcessing.benchmark.systemPrompt.usingActive",
                    "Using your currently selected post-processing prompt:",
                  )}
                </p>
                <div className="flex items-center gap-2">
                  <span className="text-sm text-(--ink-3,#a0a0a0)">
                    {t(
                      "settings.postProcessing.benchmark.systemPrompt.promptName",
                      "Prompt name:",
                    )}
                  </span>
                  <span className="truncate text-sm font-semibold multi:text-(--accent)">
                    {activePromptName}
                  </span>
                </div>
                <div className="mt-1 rounded-md border border-white/[0.07] bg-(--well,#101010)/60 px-4 py-3">
                  <pre className="max-h-24 overflow-auto whitespace-pre-wrap text-sm text-(--ink-2,#d8d8d8) leading-relaxed">
                    {activePromptText}
                  </pre>
                </div>
              </>
            ) : (
              <p className="text-xs text-yellow-400/80">
                {t(
                  "settings.postProcessing.benchmark.systemPrompt.noActivePrompt",
                  "No post-processing prompt is selected. Select one above or switch to Custom.",
                )}
              </p>
            )}
            <div className="flex justify-end">
              <Button
                onClick={async () => {
                  if (activePromptText) {
                    await updateSetting(
                      "post_process_benchmark_system_prompt",
                      activePromptText,
                    );
                  }
                  await updateSetting(
                    "post_process_benchmark_use_selected_prompt",
                    false,
                  );
                }}
                variant="secondary"
                size="md"
              >
                {t("settings.postProcessing.benchmark.systemPrompt.customize", "No I want to test using different prompt!")}
              </Button>
            </div>
          </div>
        ) : (
          // "Custom" mode: editable textarea + button to revert to active prompt.
          <div className="space-y-2">
            <Textarea
              value={customSystemPrompt.draft}
              onChange={(event) => customSystemPrompt.setDraft(event.target.value)}
              onBlur={customSystemPrompt.persistDraft}
              className="w-full"
            />
            <div className="flex flex-wrap items-center justify-end gap-2">
              <TextFileActions
                value={customSystemPrompt.draft}
                defaultFileName="benchmark-system-prompt.txt"
                onOpen={customSystemPrompt.persistValue}
              />
              <Button
                onClick={() => updateSetting("post_process_benchmark_use_selected_prompt", true)}
                variant="secondary"
                size="md"
              >
                {t(
                  "settings.postProcessing.benchmark.systemPrompt.useActive",
                  "Use Active Prompt",
                )}
              </Button>
            </div>
          </div>
        )}
      </SettingContainer>

      <SettingContainer
        title={t(
          "settings.postProcessing.benchmark.userMessage.title",
          "User Message (This is the text that benchmark will use as if you would have spoken it and it is sent to be post processed by AI)",
        )}
        description={t(
          "settings.postProcessing.benchmark.userMessage.description",
          "Add recognition mistakes, bad punctuation, repeated words, casing problems, spoken punctuation, or other examples that match your real dictation.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        <Textarea
          value={userMessage.draft}
          onChange={(event) => userMessage.setDraft(event.target.value)}
          onBlur={userMessage.persistDraft}
          className="w-full"
        />
      </SettingContainer>

      <ToggleSwitch
        id="settings-llm-benchmark-stream"
        checked={streamBenchmark}
        onChange={(checked) => updateSetting("post_process_benchmark_stream", checked)}
        isUpdating={isUpdating("post_process_benchmark_stream")}
        label={t("settings.postProcessing.benchmark.stream.title", "Stream the answer")}
        description={t(
          "settings.postProcessing.benchmark.stream.description",
          "Ask the model to stream its answer and measure the time to the first token. Models that cannot stream answer all at once instead.",
        )}
        descriptionMode="inline"
        grouped={true}
      />

      <SettingContainer
        title={t("settings.postProcessing.benchmark.actions.title", "Run")}
        description={t(
          "settings.postProcessing.benchmark.actions.description",
          "Send the current prompts to the configured post-processing provider and save the measured result.",
        )}
        descriptionMode="inline"
        grouped={true}
      >
        <div className="flex flex-wrap justify-end gap-2">
          <Button
            onClick={runBenchmark}
            variant="primary"
            size="md"
            disabled={isRunning || !userMessage.draft.trim()}
            className="inline-flex items-center gap-2"
          >
            {isRunning ? (
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            ) : (
              <RefreshCcw className="h-4 w-4" aria-hidden="true" />
            )}
            {isRunning
              ? t("settings.postProcessing.benchmark.running", "Running...")
              : t("settings.postProcessing.benchmark.run", "Run Benchmark")}
          </Button>
          <Button
            onClick={clearLog}
            variant="secondary"
            size="md"
            disabled={log.length === 0 || isUpdating("post_process_benchmark_log")}
            className="inline-flex items-center gap-2"
          >
            <Trash2 className="h-4 w-4" aria-hidden="true" />
            {t("settings.postProcessing.benchmark.clearLog", "Clear Log")}
          </Button>
        </div>
      </SettingContainer>

      <SettingContainer
        title={t("settings.postProcessing.benchmark.log.title", "Log")}
        description={t(
          "settings.postProcessing.benchmark.log.description",
          "Newest benchmark results are kept first and persisted with settings. Maximum of 100 entries, then they will be overwritten.",
        )}
        descriptionMode="inline"
        layout="stacked"
        grouped={true}
      >
        {log.length === 0 ? (
          <div className="rounded-md border border-white/[0.06] bg-(--well,#101010)/50 p-3 text-sm text-mid-gray">
            {t(
              "settings.postProcessing.benchmark.log.empty",
              "No benchmark runs yet.",
            )}
          </div>
        ) : (
          <div className="space-y-2">
            <div className="hidden sm:flex items-center justify-between gap-3 px-4 pb-1 text-xs font-medium text-(--ink-3,#a0a0a0)">
              <div className="grid min-w-0 flex-1 gap-1 sm:grid-cols-[1.2fr_1fr_0.8fr_1.1fr_0.8fr_0.7fr] sm:items-center">
                <Tooltip
                  content={t(
                    "settings.postProcessing.benchmark.columns.model.tooltip",
                    "The LLM model tested in this benchmark run.",
                  )}
                  className="w-fit border-b border-dotted border-white/25 transition-colors hover:text-(--ink,#e8e8e8)"
                >
                  {t("settings.postProcessing.benchmark.columns.model.title", "Model")}
                </Tooltip>
                <Tooltip
                  content={t(
                    "settings.postProcessing.benchmark.columns.provider.tooltip",
                    "The API service that processed the request.",
                  )}
                  className="w-fit border-b border-dotted border-white/25 transition-colors hover:text-(--ink,#e8e8e8)"
                >
                  {t("settings.postProcessing.benchmark.columns.provider.title", "Provider")}
                </Tooltip>
                <Tooltip
                  content={t(
                    "settings.postProcessing.benchmark.columns.totalTime.tooltip",
                    "Total time in milliseconds from sending the request until the complete answer arrived.",
                  )}
                  className="w-fit border-b border-dotted border-white/25 transition-colors hover:text-(--ink,#e8e8e8)"
                >
                  {t("settings.postProcessing.benchmark.columns.totalTime.title", "Total time")}
                </Tooltip>
                <Tooltip
                  content={t(
                    "settings.postProcessing.benchmark.columns.firstToken.tooltip",
                    "Time in milliseconds until the first piece of the streamed answer arrived. Shows why it was not measured when streaming was off or unsupported.",
                  )}
                  className="w-fit border-b border-dotted border-white/25 transition-colors hover:text-(--ink,#e8e8e8)"
                >
                  {t("settings.postProcessing.benchmark.columns.firstToken.title", "First token")}
                </Tooltip>
                <Tooltip
                  content={t(
                    "settings.postProcessing.benchmark.columns.speed.tooltip",
                    "Average output speed in characters per second over the full duration of the request.",
                  )}
                  className="w-fit border-b border-dotted border-white/25 transition-colors hover:text-(--ink,#e8e8e8)"
                >
                  {t("settings.postProcessing.benchmark.columns.speed.title", "Speed")}
                </Tooltip>
                <Tooltip
                  content={t(
                    "settings.postProcessing.benchmark.columns.status.tooltip",
                    "Whether the request succeeded or returned an error. Click a row to inspect the prompt, response, or error.",
                  )}
                  className="w-fit border-b border-dotted border-white/25 transition-colors hover:text-(--ink,#e8e8e8)"
                >
                  {t("settings.postProcessing.benchmark.columns.status.title", "Status")}
                </Tooltip>
              </div>
              <div className="w-11 shrink-0" aria-hidden="true" />
            </div>
            {log.map((item, index) => {
              const itemKey = `${item.timestamp_ms}-${index}`;
              const expanded = expandedItems.has(itemKey);
              const statusClass = item.success ? "text-emerald-300" : "text-red-300";
              return (
                <div
                  key={itemKey}
                  className="overflow-hidden rounded-md border border-white/[0.06] bg-(--well,#101010)/50"
                >
                  <div className="flex w-full items-center gap-1 pr-4 transition-colors hover:bg-white/[0.03]">
                    <button
                      type="button"
                      onClick={() => toggleItem(itemKey)}
                      className="flex min-w-0 flex-1 items-center justify-between gap-3 py-3 pl-4 text-left focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/35"
                      aria-expanded={expanded}
                    >
                      <span className="grid min-w-0 flex-1 gap-1 text-xs sm:grid-cols-[1.2fr_1fr_0.8fr_1.1fr_0.8fr_0.7fr] sm:items-center">
                        <span className="truncate font-semibold text-(--ink,#f5f5f5)">
                          {item.model || t("settings.postProcessing.benchmark.result.noModel", "No model")}
                        </span>
                        <span className="truncate text-(--ink-2,#d8d8d8)">
                          {item.provider_label || item.provider_id || t("settings.postProcessing.benchmark.result.unknownProvider", "Unknown")}
                        </span>
                        <span className="text-(--ink-2,#d8d8d8)">
                          {formatBenchmarkDuration(item.duration_ms)}
                        </span>
                        <span className="text-(--ink-2,#d8d8d8)">
                          {formatBenchmarkFirstToken(t, item)}
                        </span>
                        <span className="text-(--ink-2,#d8d8d8)">
                          {formatBenchmarkRate(t, item.chars_per_second)}
                        </span>
                        <span className={statusClass}>
                          {item.success
                            ? t("settings.postProcessing.benchmark.result.success", "Success")
                            : t("settings.postProcessing.benchmark.result.error", "Error")}
                        </span>
                        <span className="text-(--ink-3,#a0a0a0) sm:col-span-6">
                          {formatBenchmarkTimestamp(item.timestamp_ms)}
                        </span>
                      </span>
                      <ChevronDown
                        className={`h-4 w-4 shrink-0 text-(--ink-3,#a0a0a0) transition-transform ${
                          expanded ? "rotate-180" : "rotate-0"
                        }`}
                        aria-hidden="true"
                      />
                    </button>
                    <button
                      type="button"
                      onClick={() => void removeLogItem(index)}
                      className="shrink-0 rounded p-1 text-(--ink-3,#a0a0a0) transition-colors hover:text-red-400 focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/35"
                      title={t("settings.postProcessing.benchmark.result.deleteEntry", "Delete entry")}
                      aria-label={t("settings.postProcessing.benchmark.result.deleteEntry", "Delete entry")}
                    >
                      <Trash2 className="h-4 w-4" aria-hidden="true" />
                    </button>
                  </div>
                  <Collapse open={expanded}>{renderLogDetails(item)}</Collapse>
                </div>
              );
            })}
          </div>
        )}
      </SettingContainer>
    </SettingsGroup>
  );
};

const PostProcessingSettingsPromptsComponent: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating, refreshSettings } =
    useSettings();

  const prompts = getSetting("post_process_prompts") || [];
  const selectedPromptId = getSetting("post_process_selected_prompt_id") || "";
  const seedPrompt = prompts.find(
    (prompt) => prompt.id === "default_improve_transcriptions",
  );

  const handleCreatePrompt = async (name: string, text: string) => {
    try {
      const result = await commands.addPostProcessPrompt(name, text);
      if (result.status === "ok") {
        await refreshSettings();
        updateSetting("post_process_selected_prompt_id", result.data.id);
        return true;
      }
      toast.error(result.error);
    } catch (error) {
      console.error("Failed to create prompt:", error);
      toast.error(String(error));
    }
    return false;
  };

  const handleUpdatePrompt = async (
    promptId: string,
    name: string,
    text: string,
  ) => {
    try {
      await commands.updatePostProcessPrompt(promptId, name, text);
      await refreshSettings();
    } catch (error) {
      console.error("Failed to update prompt:", error);
    }
  };

  const handleDeletePrompt = async (promptId: string) => {
    try {
      await commands.deletePostProcessPrompt(promptId);
      await refreshSettings();
    } catch (error) {
      console.error("Failed to delete prompt:", error);
    }
  };

  return (
    <PromptEditor
      title={t("settings.postProcessing.prompts.selectedPrompt.title")}
      description={t(
        "settings.postProcessing.prompts.selectedPrompt.description",
      )}
      prompts={prompts}
      selectedId={selectedPromptId}
      selectDisabled={isUpdating("post_process_selected_prompt_id")}
      sortKey="post-process-prompts"
      fileName="post-processing-prompt.txt"
      instructionsPlaceholder={t(
        "settings.postProcessing.prompts.promptInstructionsPlaceholder",
      )}
      tip={
        <Trans
          i18nKey="settings.postProcessing.prompts.promptTip"
          components={{ code: <code /> }}
        />
      }
      footer={<PromptVariableChips className="pt-1" />}
      createSeedText={seedPrompt?.prompt ?? ""}
      canDelete={() => prompts.length > 1}
      onSelect={(promptId) =>
        updateSetting("post_process_selected_prompt_id", promptId)
      }
      onCreate={handleCreatePrompt}
      onUpdate={handleUpdatePrompt}
      onDelete={handleDeletePrompt}
    />
  );
};

export const PostProcessingSettingsApi = React.memo(
  PostProcessingSettingsApiComponent,
);
PostProcessingSettingsApi.displayName = "PostProcessingSettingsApi";

export const PostProcessingSettingsPrompts = React.memo(
  PostProcessingSettingsPromptsComponent,
);
PostProcessingSettingsPrompts.displayName = "PostProcessingSettingsPrompts";

const STATUS_LINK_CLASS =
  "font-medium underline decoration-current/60 underline-offset-2 hover:decoration-current";

const CLI_PROVIDER_LABELS: Record<string, string> = {
  cli_codex: "Codex CLI",
  cli_claude: "Claude Code CLI",
  cli_antigravity: "Antigravity CLI",
};

const scrollToPostProcessingAnchor = (
  targetId: string,
  fallbackId = "settings-postprocess-api",
) => {
  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection("postprocessing"),
    targetId,
    readyId: "settings-postprocess-prompts",
    fallbackId,
    block: "center",
    updateHash: false,
  });
};

type BannerTone = "ready" | "warning" | "muted";

interface StatusBlocker {
  id: string;
  content: React.ReactNode;
}

const isWindows = (() => {
  try {
    return getOsType() === "windows";
  } catch {
    return false;
  }
})();

const PostProcessingStatusBanner: React.FC = () => {
  const { t } = useTranslation();
  const { settings, isUpdating } = useSettings();
  const [primaryKeyCheck, setPrimaryKeyCheck] = useState<{
    providerId: string;
    hasKey: boolean;
  } | null>(null);
  const [fallbackKeyCheck, setFallbackKeyCheck] = useState<{
    providerId: string;
    hasKey: boolean;
  } | null>(null);
  const [cliOptInRequired, setCliOptInRequired] = useState<boolean | null>(
    null,
  );

  const availability = getPostProcessingAvailability(settings);
  const configuredEnabled = getActiveProfilePostProcessingEnabled(settings);

  const activeProfileId = String(settings?.active_profile_id || "default");
  const activeProfile =
    activeProfileId === "default"
      ? undefined
      : settings?.transcription_profiles?.find(
          (profile) => profile.id === activeProfileId,
        );
  const activeProfileName = activeProfile
    ? activeProfile.name || activeProfile.id
    : t("settings.postProcessing.defaultProfileName", {
        defaultValue: "Default (Global)",
      });

  const providers = settings?.post_process_providers ?? [];
  const selectedProviderId =
    settings?.post_process_provider_id || providers[0]?.id || "openai";
  const selectedProvider =
    providers.find((provider) => provider.id === selectedProviderId) ||
    (selectedProviderId.startsWith("cli_") ? undefined : providers[0]);

  const isCliProvider = selectedProviderId.startsWith("cli_");
  const isCliUnavailable = isCliProvider && !selectedProvider;
  const kind = cliKind(selectedProviderId);
  const isAppleProvider = selectedProvider?.id === "apple_intelligence";
  const isCustomProvider = selectedProvider?.id === "custom";
  const providerLabel =
    selectedProvider?.label ||
    CLI_PROVIDER_LABELS[selectedProviderId] ||
    selectedProviderId;

  const baseUrl = (selectedProvider?.base_url ?? "").trim();
  const globalModel = (
    settings?.post_process_models?.[selectedProviderId] ?? ""
  ).trim();
  const profileModelOverride = activeProfile?.llm_model_override?.trim() ?? "";
  const effectiveModel = profileModelOverride || globalModel;

  const profilePromptOverride =
    activeProfile?.llm_prompt_override?.trim() ?? "";
  const hasProfilePromptOverride = profilePromptOverride.length > 0;
  const prompts = settings?.post_process_prompts ?? [];
  const selectedPromptId = settings?.post_process_selected_prompt_id ?? "";
  const selectedPrompt =
    prompts.find((prompt) => prompt.id === selectedPromptId) ?? null;
  const hasSelectedPrompt = Boolean(
    selectedPrompt && selectedPrompt.prompt.trim().length > 0,
  );

  const { version: savedKeysVersion } = useSharedApiKeys();
  // Custom endpoints (e.g. Ollama / LM Studio) and Apple Intelligence do not require an API key.
  const needsPrimaryApiKey = Boolean(
    selectedProvider &&
      !isCliProvider &&
      !isAppleProvider &&
      !isCustomProvider,
  );
  const isPrimaryKeyUpdating = isUpdating(
    `post_process_api_key:${selectedProviderId}`,
  );

  const cliOptions = kind
    ? cliSettings(settings)?.post_process_cli?.[kind]
    : undefined;
  const cliReportKey = kind
    ? reportKey(
        kind,
        "post_processing",
        cliOptions?.path ?? null,
        cliOptions?.profile ?? null,
      )
    : "";
  const cliReport = useCliReports((state) =>
    cliReportKey ? state[cliReportKey] : undefined,
  );

  const fallbackChoice =
    kind && selectedProvider ? (cliOptions?.api_fallback ?? null) : null;
  const fallbackProviderId = fallbackChoice?.provider_id?.trim() ?? "";
  const fallbackProvider = fallbackProviderId
    ? providers.find((provider) => provider.id === fallbackProviderId)
    : undefined;
  const fallbackProviderLabel = fallbackProvider?.label || fallbackProviderId;
  const fallbackNeedsKey = Boolean(
    fallbackProviderId && fallbackProviderId !== "custom",
  );
  const isFallbackKeyUpdating = fallbackProviderId
    ? isUpdating(`post_process_api_key:${fallbackProviderId}`)
    : false;

  const shouldCheckRuntimeReadiness =
    Boolean(settings) && availability.available && configuredEnabled;

  useEffect(() => {
    let cancelled = false;

    if (!shouldCheckRuntimeReadiness || !needsPrimaryApiKey) {
      setPrimaryKeyCheck(null);
      return () => {
        cancelled = true;
      };
    }

    if (isPrimaryKeyUpdating) {
      return () => {
        cancelled = true;
      };
    }

    setPrimaryKeyCheck((current) =>
      current?.providerId === selectedProviderId ? current : null,
    );

    void commands
      .llmHasStoredApiKey("post_processing", selectedProviderId)
      .then((result) => {
        if (!cancelled) {
          setPrimaryKeyCheck({
            providerId: selectedProviderId,
            hasKey: result.status === "ok" && result.data === true,
          });
        }
      })
      .catch((error) => {
        console.error("Failed to check post-processing API key status:", error);
        if (!cancelled) {
          setPrimaryKeyCheck({ providerId: selectedProviderId, hasKey: false });
        }
      });

    return () => {
      cancelled = true;
    };
  }, [
    shouldCheckRuntimeReadiness,
    savedKeysVersion,
    needsPrimaryApiKey,
    selectedProviderId,
    isPrimaryKeyUpdating,
  ]);

  useEffect(() => {
    let cancelled = false;

    if (!shouldCheckRuntimeReadiness || !fallbackNeedsKey) {
      setFallbackKeyCheck(null);
      return () => {
        cancelled = true;
      };
    }

    if (isFallbackKeyUpdating) {
      return () => {
        cancelled = true;
      };
    }

    setFallbackKeyCheck((current) =>
      current?.providerId === fallbackProviderId ? current : null,
    );

    void commands
      .llmHasStoredApiKey("post_processing", fallbackProviderId)
      .then((result) => {
        if (!cancelled) {
          setFallbackKeyCheck({
            providerId: fallbackProviderId,
            hasKey: result.status === "ok" && result.data === true,
          });
        }
      })
      .catch((error) => {
        console.error("Failed to check CLI fallback API key status:", error);
        if (!cancelled) {
          setFallbackKeyCheck({
            providerId: fallbackProviderId,
            hasKey: false,
          });
        }
      });

    return () => {
      cancelled = true;
    };
  }, [
    shouldCheckRuntimeReadiness,
    savedKeysVersion,
    fallbackNeedsKey,
    fallbackProviderId,
    isFallbackKeyUpdating,
  ]);

  useEffect(() => {
    let cancelled = false;

    if (!shouldCheckRuntimeReadiness || !isCliUnavailable) {
      setCliOptInRequired(null);
      return () => {
        cancelled = true;
      };
    }

    void requiresOptIn()
      .then((restricted) => {
        if (!cancelled) {
          setCliOptInRequired(Boolean(restricted));
        }
      })
      .catch(() => {
        if (!cancelled) {
          setCliOptInRequired(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [shouldCheckRuntimeReadiness, isCliUnavailable]);

  if (!settings) {
    return null;
  }

  const renderBanner = (
    tone: BannerTone,
    title: React.ReactNode,
    body: React.ReactNode,
    isChecking = false,
  ) => {
    const styles: Record<
      BannerTone,
      { container: string; title: string; icon: string }
    > = {
      ready: {
        container: "border-emerald-500/30 bg-emerald-500/10 text-emerald-100",
        title: "text-emerald-300",
        icon: "text-emerald-400",
      },
      warning: {
        container: "border-amber-500/30 bg-amber-500/10 text-amber-100",
        title: "text-amber-300",
        icon: "text-amber-400",
      },
      muted: {
        container: "border-white/10 bg-white/[0.03] text-text/80",
        title: "text-text/95",
        icon: "text-text/60",
      },
    };
    const palette = styles[tone];

    return (
      <div
        role="status"
        aria-live="polite"
        className={`rounded-lg border px-4 py-3 ${palette.container}`}
      >
        <div className="flex items-start gap-2.5">
          {isChecking ? (
            <Loader2
              className={`mt-0.5 h-4 w-4 shrink-0 animate-spin ${palette.icon}`}
              aria-hidden="true"
            />
          ) : tone === "ready" ? (
            <CheckCircle2
              className={`mt-0.5 h-4 w-4 shrink-0 ${palette.icon}`}
              aria-hidden="true"
            />
          ) : tone === "warning" ? (
            <AlertTriangle
              className={`mt-0.5 h-4 w-4 shrink-0 ${palette.icon}`}
              aria-hidden="true"
            />
          ) : (
            <Info
              className={`mt-0.5 h-4 w-4 shrink-0 ${palette.icon}`}
              aria-hidden="true"
            />
          )}
          <div className="min-w-0 flex-1 space-y-1">
            <p className={`text-sm font-semibold ${palette.title}`}>{title}</p>
            <div className="text-xs leading-relaxed opacity-95">{body}</div>
          </div>
        </div>
      </div>
    );
  };

  // 1. Blocked by direct realtime output route.
  if (!availability.available) {
    return renderBanner(
      "warning",
      t("settings.postProcessing.statusBanner.blockedRealtimeTitle", {
        defaultValue: "Unavailable during direct live output",
      }),
      <Trans
        i18nKey="settings.postProcessing.unavailableDirectRealtime"
        defaults="LLM post-processing is unavailable while realtime text is inserted directly into the target application. Use <preview>Preview</preview> or a non-live output route. Your saved choice is preserved for compatible routes."
        components={{
          preview: (
            <button
              type="button"
              className={STATUS_LINK_CLASS}
              onClick={openLivePreviewSettings}
            />
          ),
        }}
      />,
    );
  }

  // 2. Post-processing is OFF for the active profile.
  if (!configuredEnabled) {
    const voiceCommandsEnabled =
      isWindows && (settings?.beta_voice_commands_enabled ?? false);
    const openAiReplace = () =>
      useNavigationStore.getState().setSection("aiReplace");
    const openVoiceCommands = () =>
      useNavigationStore.getState().setSection("voiceCommands");
    const scrollToToggle = () =>
      scrollToPostProcessingAnchor(
        "settings-llm-postprocessing-enabled",
        "settings-postprocess-prompts",
      );

    const commonComponents: Record<string, React.ReactElement> = {
      toggle: (
        <button
          type="button"
          className={STATUS_LINK_CLASS}
          onClick={scrollToToggle}
        />
      ),
      aiReplace: (
        <button
          type="button"
          className={STATUS_LINK_CLASS}
          onClick={openAiReplace}
        />
      ),
    };
    if (voiceCommandsEnabled) {
      commonComponents.voiceCommands = (
        <button
          type="button"
          className={STATUS_LINK_CLASS}
          onClick={openVoiceCommands}
        />
      );
    }

    return renderBanner(
      "muted",
      t("settings.postProcessing.statusBanner.offTitle", {
        defaultValue: "Post-processing is off",
      }),
      activeProfile ? (
        <Trans
          i18nKey={
            voiceCommandsEnabled
              ? "settings.postProcessing.statusBanner.offProfileBody"
              : "settings.postProcessing.statusBanner.offProfileBodyAiReplaceOnly"
          }
          values={{ profile: activeProfileName }}
          defaults={
            voiceCommandsEnabled
              ? "LLM post-processing is currently off for profile <profile>«{{profile}}»</profile>. Transcripts will be inserted as-is. <toggle>Enable it below</toggle> — <aiReplace>AI Replace</aiReplace> and <voiceCommands>Voice Commands</voiceCommands> can still use the LLM provider configured below."
              : "LLM post-processing is currently off for profile <profile>«{{profile}}»</profile>. Transcripts will be inserted as-is. <toggle>Enable it below</toggle> — <aiReplace>AI Replace</aiReplace> can still use the LLM provider configured below."
          }
          components={{
            profile: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={openActiveTranscriptionProfile}
              />
            ),
            ...commonComponents,
          }}
        />
      ) : (
        <Trans
          i18nKey={
            voiceCommandsEnabled
              ? "settings.postProcessing.statusBanner.offGlobalBody"
              : "settings.postProcessing.statusBanner.offGlobalBodyAiReplaceOnly"
          }
          defaults={
            voiceCommandsEnabled
              ? "LLM post-processing is currently off for dictation. Transcripts will be inserted as-is. <toggle>Enable it below</toggle> — <aiReplace>AI Replace</aiReplace> and <voiceCommands>Voice Commands</voiceCommands> can still use the LLM provider configured below."
              : "LLM post-processing is currently off for dictation. Transcripts will be inserted as-is. <toggle>Enable it below</toggle> — <aiReplace>AI Replace</aiReplace> can still use the LLM provider configured below."
          }
          components={commonComponents}
        />
      ),
    );
  }

  // 3. Post-processing is ON — evaluate every real blocker and secondary warning.
  const primaryKeyState: "not_needed" | "present" | "checking" | "missing" =
    !needsPrimaryApiKey
      ? "not_needed"
      : isPrimaryKeyUpdating ||
            primaryKeyCheck?.providerId !== selectedProviderId
          ? "checking"
          : primaryKeyCheck.hasKey
            ? "present"
            : "missing";

  const fallbackKeyState: "not_needed" | "present" | "checking" | "missing" =
    !fallbackNeedsKey
      ? "not_needed"
      : isFallbackKeyUpdating ||
            fallbackKeyCheck?.providerId !== fallbackProviderId
          ? "checking"
          : fallbackKeyCheck.hasKey
            ? "present"
            : "missing";

  const blockers: StatusBlocker[] = [];

  if (isCliUnavailable) {
    if (cliOptInRequired === true) {
      blockers.push({
        id: "cli-disabled",
        content: (
          <Trans
            i18nKey="settings.postProcessing.statusBanner.blockers.cliDisabled"
            values={{ provider: providerLabel }}
            defaults="The selected CLI provider ({{provider}}) is disabled in experimental settings. Enable it in <debug>Debug settings</debug> or <provider>choose another provider</provider>."
            components={{
              debug: (
                <button
                  type="button"
                  className={STATUS_LINK_CLASS}
                  onClick={() => openCliSettings("debug")}
                />
              ),
              provider: (
                <button
                  type="button"
                  className={STATUS_LINK_CLASS}
                  onClick={() =>
                    scrollToPostProcessingAnchor("post_processing-llm-provider")
                  }
                />
              ),
            }}
          />
        ),
      });
    } else if (cliOptInRequired === false) {
      blockers.push({
        id: "cli-unavailable",
        content: (
          <Trans
            i18nKey="settings.postProcessing.statusBanner.blockers.cliUnavailable"
            values={{ provider: providerLabel }}
            defaults="The selected CLI provider ({{provider}}) is unavailable in this configuration. <provider>Choose another provider</provider>."
            components={{
              provider: (
                <button
                  type="button"
                  className={STATUS_LINK_CLASS}
                  onClick={() =>
                    scrollToPostProcessingAnchor("post_processing-llm-provider")
                  }
                />
              ),
            }}
          />
        ),
      });
    }
  } else if (!selectedProvider) {
    blockers.push({
      id: "no-provider",
      content: (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.blockers.noProvider"
          defaults="No LLM provider is selected. <provider>Choose a provider</provider>."
          components={{
            provider: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor("post_processing-llm-provider")
                }
              />
            ),
          }}
        />
      ),
    });
  }

  if (
    kind &&
    selectedProvider &&
    cliReport &&
    (cliReport.reason === "profile_unavailable" || cliReport.status !== "ready")
  ) {
    const cliStatusMeta =
      cliReport.reason === "profile_unavailable"
        ? {
            key: "settings.postProcessing.statusBanner.blockers.cliProfileUnavailable",
            defaults:
              "{{provider}} cannot run because its profile folder is unavailable. <cli>Check CLI settings</cli>.",
          }
        : cliReport.status === "not_found"
          ? {
              key: "settings.postProcessing.statusBanner.blockers.cliNotFound",
              defaults:
                "{{provider}} cannot run because the CLI executable was not found. <cli>Install or select the CLI</cli>.",
            }
          : cliReport.status === "found_not_runnable"
            ? {
                key: "settings.postProcessing.statusBanner.blockers.cliNotRunnable",
                defaults:
                  "{{provider}} cannot run because the CLI executable could not be verified. <cli>Check CLI settings</cli>.",
              }
            : cliReport.status === "found_not_signed_in"
              ? {
                  key: "settings.postProcessing.statusBanner.blockers.cliNotSignedIn",
                  defaults:
                    "{{provider}} cannot run until you sign in to the CLI. <cli>Open CLI status</cli>.",
                }
              : {
                  key: "settings.postProcessing.statusBanner.blockers.cliVersionTooOld",
                  defaults:
                    "{{provider}} cannot run because the installed CLI version is too old. <cli>Update the CLI</cli>.",
                };

    blockers.push({
      id: "cli-not-ready",
      content: (
        <Trans
          i18nKey={cliStatusMeta.key}
          values={{ provider: providerLabel }}
          defaults={cliStatusMeta.defaults}
          components={{
            cli: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "post_processing-cli-status",
                    "settings-postprocess-api",
                  )
                }
              />
            ),
          }}
        />
      ),
    });
  }

  if (selectedProvider && isCustomProvider && !baseUrl) {
    blockers.push({
      id: "missing-base-url",
      content: (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.blockers.missingBaseUrl"
          defaults="No Base URL is configured for the Custom provider, so post-processing will fail. <baseUrl>Set Base URL</baseUrl>."
          components={{
            baseUrl: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "post_processing-llm-base-url",
                    "settings-postprocess-api",
                  )
                }
              />
            ),
          }}
        />
      ),
    });
  }

  if (primaryKeyState === "missing") {
    blockers.push({
      id: "missing-api-key",
      content: (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.blockers.missingApiKey"
          values={{ provider: providerLabel }}
          defaults="No API key is configured for {{provider}}, so post-processing will fail. <apiKey>Add API key</apiKey>."
          components={{
            apiKey: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "post_processing-llm-api-key",
                    "settings-postprocess-api",
                  )
                }
              />
            ),
          }}
        />
      ),
    });
  }

  if (selectedProvider && !isAppleProvider && !effectiveModel) {
    blockers.push({
      id: "missing-model",
      content: (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.blockers.missingModel"
          values={{ provider: providerLabel }}
          defaults="No model is selected for {{provider}}, so post-processing will be skipped. <model>Select a model</model>."
          components={{
            model: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "post_processing-llm-model",
                    "settings-postprocess-api",
                  )
                }
              />
            ),
          }}
        />
      ),
    });
  }

  if (!hasProfilePromptOverride && !hasSelectedPrompt) {
    blockers.push({
      id: "missing-prompt",
      content: selectedPrompt ? (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.blockers.emptyPrompt"
          values={{ prompt: selectedPrompt.name }}
          defaults="The selected prompt «{{prompt}}» is empty, so post-processing will be skipped. <prompts>Edit the prompt</prompts>."
          components={{
            prompts: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "settings-postprocess-prompts",
                    "settings-postprocess-prompts",
                  )
                }
              />
            ),
          }}
        />
      ) : (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.blockers.missingPrompt"
          defaults="No post-processing prompt is selected, so post-processing will be skipped. <prompts>Select a prompt</prompts>."
          components={{
            prompts: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "settings-postprocess-prompts",
                    "settings-postprocess-prompts",
                  )
                }
              />
            ),
          }}
        />
      ),
    });
  }

  let cliFallbackWarning: React.ReactNode = null;
  if (fallbackChoice && fallbackProviderId) {
    if (fallbackKeyState === "missing") {
      cliFallbackWarning = (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.warnings.cliFallbackMissingKey"
          values={{ provider: fallbackProviderLabel }}
          defaults="CLI API fallback is set to {{provider}}, which has no API key — fallback will fail if the CLI errors. <fallback>Review fallback settings</fallback>."
          components={{
            fallback: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "post_processing-cli-fallback",
                    "settings-postprocess-api",
                  )
                }
              />
            ),
          }}
        />
      );
    } else if (
      fallbackProviderId === "custom" &&
      !(fallbackProvider?.base_url?.trim())
    ) {
      cliFallbackWarning = (
        <Trans
          i18nKey="settings.postProcessing.statusBanner.warnings.cliFallbackMissingBaseUrl"
          defaults="CLI API fallback is set to Custom, which has no Base URL configured. <fallback>Review fallback settings</fallback>."
          components={{
            fallback: (
              <button
                type="button"
                className={STATUS_LINK_CLASS}
                onClick={() =>
                  scrollToPostProcessingAnchor(
                    "post_processing-cli-fallback",
                    "settings-postprocess-api",
                  )
                }
              />
            ),
          }}
        />
      );
    }
  }

  if (blockers.length > 0) {
    return renderBanner(
      "warning",
      t("settings.postProcessing.statusBanner.blockedTitle", {
        defaultValue: "Post-processing is on, but won't run yet",
      }),
      <>
        {blockers.length === 1 ? (
          <p>{blockers[0].content}</p>
        ) : (
          <ul className="list-disc list-inside space-y-1">
            {blockers.map((blocker) => (
              <li key={blocker.id}>{blocker.content}</li>
            ))}
          </ul>
        )}
        {cliFallbackWarning && (
          <p className="mt-1.5 border-t border-amber-500/20 pt-1.5 text-amber-200/90">
            {cliFallbackWarning}
          </p>
        )}
      </>,
    );
  }

  const isCheckingReadiness =
    primaryKeyState === "checking" ||
    (isCliUnavailable && cliOptInRequired === null) ||
    Boolean(kind && selectedProvider && !cliReport);

  if (isCheckingReadiness) {
    return renderBanner(
      "muted",
      t("settings.postProcessing.statusBanner.checkingTitle", {
        defaultValue: "Checking post-processing configuration…",
      }),
      t("settings.postProcessing.statusBanner.checkingBody", {
        defaultValue: "Verifying provider credentials and readiness.",
      }),
      true,
    );
  }

  // 4. Post-processing is ON and READY.
  const displayModel = isAppleProvider
    ? ""
    : kind && effectiveModel === "default"
      ? t("settings.postProcessing.cli.defaultModel", {
          defaultValue: "CLI default",
        })
      : effectiveModel;
  const providerSummary = displayModel
    ? `${providerLabel} (${displayModel})`
    : providerLabel;
  const promptName = selectedPrompt?.name ?? "";

  return renderBanner(
    "ready",
    t("settings.postProcessing.statusBanner.readyTitle", {
      defaultValue: "Post-processing is ready",
    }),
    <>
      <p>
        {activeProfile ? (
          hasProfilePromptOverride ? (
            <Trans
              i18nKey="settings.postProcessing.statusBanner.readyProfileCustomPromptBody"
              values={{
                profile: activeProfileName,
                provider: providerSummary,
              }}
              defaults="For profile <profile>«{{profile}}»</profile>, transcript text after each recording will be processed by {{provider}} using the profile's custom prompt."
              components={{
                profile: (
                  <button
                    type="button"
                    className={STATUS_LINK_CLASS}
                    onClick={openActiveTranscriptionProfile}
                  />
                ),
              }}
            />
          ) : (
            <Trans
              i18nKey="settings.postProcessing.statusBanner.readyProfileBody"
              values={{
                profile: activeProfileName,
                provider: providerSummary,
                prompt: promptName,
              }}
              defaults="For profile <profile>«{{profile}}»</profile>, transcript text after each recording will be processed by {{provider}} using prompt «{{prompt}}»."
              components={{
                profile: (
                  <button
                    type="button"
                    className={STATUS_LINK_CLASS}
                    onClick={openActiveTranscriptionProfile}
                  />
                ),
              }}
            />
          )
        ) : (
          t("settings.postProcessing.statusBanner.readyGlobalBody", {
            provider: providerSummary,
            prompt: promptName,
            defaultValue:
              "After each recording, transcript text will be processed by {{provider}} using prompt «{{prompt}}».",
          })
        )}
      </p>
      {cliFallbackWarning && (
        <p className="mt-1.5 border-t border-emerald-500/20 pt-1.5 text-amber-300">
          {cliFallbackWarning}
        </p>
      )}
    </>,
  );
};

export const PostProcessingSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings } = useSettings();

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      <PostProcessingStatusBanner />

      {/* Help Section */}
      <TellMeMore title={t("settings.postProcessing.tellMeMore.title")}>
        <div className="space-y-3">
          <p>
            <strong>{t("settings.postProcessing.tellMeMore.headline")}</strong>
          </p>
          <p className="opacity-90">
            {t("settings.postProcessing.tellMeMore.intro")}
          </p>
          <ul className="list-disc list-inside space-y-2 ml-1 opacity-90">
            <li>
              <strong>{t("settings.postProcessing.tellMeMore.apiKey.title")}</strong>{" "}
              {t("settings.postProcessing.tellMeMore.apiKey.description")}
              <p className="ml-5 mt-1 text-xs text-text/70 italic">
                {t("settings.postProcessing.tellMeMore.apiKey.securityNote")}
              </p>
            </li>
            <li>
              <strong>{t("settings.postProcessing.tellMeMore.provider.title")}</strong>{" "}
              {t("settings.postProcessing.tellMeMore.provider.description")}
            </li>
            <li>
              <strong>{t("settings.postProcessing.tellMeMore.model.title")}</strong>{" "}
              {t("settings.postProcessing.tellMeMore.model.description")}
            </li>
            <li>
              <strong>{t("settings.postProcessing.tellMeMore.prompts.title")}</strong>{" "}
              {t("settings.postProcessing.tellMeMore.prompts.description")}
            </li>
          </ul>
          <div className="mt-3 p-2 multi:bg-(--accent)/10 border multi:border-(--accent)/20 rounded-md text-xs">
            <p className="mb-1">{t("settings.postProcessing.tellMeMore.tip")}</p>
            <a
              href="https://openrouter.ai"
              target="_blank"
              rel="noopener noreferrer"
              className="multi:text-(--accent) hover:underline font-medium"
              // eslint-disable-next-line i18next/no-literal-string
            >
              openrouter.ai
            </a>
          </div>
          <div className="mt-3 p-3 bg-red-500/10 border border-red-500/30 rounded-md">
            <p className="text-sm font-semibold text-red-400 mb-1">
              {t("settings.postProcessing.tellMeMore.privacyWarning.title")}
            </p>
            <p className="text-xs text-red-300/90">
              {t("settings.postProcessing.tellMeMore.privacyWarning.description")}
            </p>
          </div>
        </div>
      </TellMeMore>

      <SettingsGroup id="settings-postprocess-prompts" title={t("settings.postProcessing.prompts.title")}>
        <PostProcessingToggle descriptionMode="inline" grouped={true} />
        <LlmLiveStreamInsertToggle grouped={true} />
        <SkipShortDictationsSetting grouped={true} />
        <PostProcessingSettingsPrompts />
      </SettingsGroup>

      <CustomPromptVariablesSettings />

      <SettingsGroup id="settings-postprocess-api" title={t("settings.postProcessing.api.title")}>
        <PostProcessingSettingsApi />
        {!settings?.post_process_provider_id?.startsWith("cli_") && <ConnectionWarmupToggle />}
      </SettingsGroup>

      <PostProcessingBenchmarkComponent />
    </div>
  );
};
