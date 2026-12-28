import React, { useMemo } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  ChevronDown,
  Loader2,
  RotateCcw,
} from "lucide-react";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { useSettings } from "../../../hooks/useSettings";
import { usePersistedSettingText } from "../../../hooks/usePersistedSettingText";
import type { StringSettingKey } from "../../../hooks/usePersistedSettingText";
import { useSettingsStore } from "../../../stores/settingsStore";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { getShortcutAnchorId } from "@/lib/shortcutAnchors";
import { formatKeyCombination, type OSType } from "@/lib/utils/keyboard";
import { HandyShortcut } from "../HandyShortcut";
import { CommittedNumberInput } from "../text-to-speech/CommittedNumberInput";
import { SettingContainer } from "../../ui/SettingContainer";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { Textarea } from "../../ui/Textarea";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { TellMeMore } from "../../ui/TellMeMore";
import { Collapse } from "../../ui/Collapse";
import { LlmConfigSection } from "../PostProcessingSettingsApi/LlmConfigSection";
import { PromptVariableChips } from "../post-processing/PromptVariableChips";
import { useAiReplaceProviderState } from "../post-processing/useAiReplaceProviderState";
import {
  getLlmBlockerActionLabel,
  getLlmBlockerMessage,
  openInheritedPostProcessTarget,
  useLlmFeatureReadiness,
} from "../post-processing/useInheritedPostProcessStatus";

const AI_REPLACE_QUICK_TAP_THRESHOLD_MIN = 100;
const AI_REPLACE_QUICK_TAP_THRESHOLD_MAX = 2000;

const AI_REPLACE_OWN_LLM_ANCHORS = {
  provider: "ai_replace-llm-provider",
  baseUrl: "ai_replace-llm-base-url",
  apiKey: "ai_replace-llm-api-key",
  model: "ai_replace-llm-model",
  fallback: "settings-ai-replace-api",
};

const detectOsType = (): OSType => {
  try {
    const detected = getOsType();
    return detected === "macos" ||
      detected === "windows" ||
      detected === "linux"
      ? detected
      : "unknown";
  } catch {
    return "unknown";
  }
};

const Var: React.FC<{ name: string; desc: string; dim?: boolean }> = ({ name, desc, dim }) => (
  <div className="flex gap-3 items-baseline">
    <code className="text-(--accent-soft,#ff9dbc) font-mono text-xs shrink-0 min-w-[200px]">{name}</code>
    <span className={`text-xs ${dim ? "text-(--ink-4,#606060)" : "text-(--ink-3,#a0a0a0)"}`}>{desc}</span>
  </div>
);

const ExamplePrompt: React.FC<{ label: string; children: string }> = ({ label, children }) => (
  <div className="mt-3">
    <div className="text-xs text-(--ink-4,#808080) mb-1">{label}</div>
    <code className="block bg-(--panel,#1a1a1a) border border-(--line,#333) rounded px-3 py-2 text-xs text-(--ink-2,#c8c8c8) whitespace-pre-wrap font-mono leading-relaxed">
      {children}
    </code>
  </div>
);

/* ── Reusable prompt editor: reset button + textarea + TellMeMore ── */

interface PromptEditorProps {
  settingKey: StringSettingKey;
  rows?: number;
}

const PromptEditor: React.FC<PromptEditorProps> = ({ settingKey, rows = 3 }) => {
  const { t } = useTranslation();
  const { draft, setDraft, persistDraft, resetToDefault } = usePersistedSettingText(settingKey);

  return (
    <div className="relative">
      <Textarea
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={persistDraft}
        variant="compact"
        rows={rows}
        className="w-full py-1.5 pr-9 font-mono text-[12.5px] leading-[1.3] resize-y"
      />
      <button
        type="button"
        onMouseDown={(event) => event.preventDefault()}
        onClick={resetToDefault}
        title={t("common.reset", "Reset to default")}
        aria-label={t("common.reset", "Reset to default")}
        className="absolute top-1.5 right-1.5 flex items-center justify-center h-6 w-6 text-(--ink-3,#b8b8b8) hover:text-white transition-colors rounded bg-(--raised,#232323)/90 hover:bg-(--lifted,#2d2d2d) border border-(--line,#3d3d3d) hover:border-(--line-strong,#5a5a5a)"
      >
        <RotateCcw className="w-3 h-3" />
      </button>
    </div>
  );
};

/* ── Shared variable list snippets ── */

const CommonVars: React.FC = () => {
  const { t } = useTranslation();

  return (
    <>
      <Var name="${current_app}" desc={t("settings.aiReplace.promptHelp.variables.currentApp")} />
      <Var name="${language}" desc={t("settings.aiReplace.promptHelp.variables.language")} />
      <Var name="${profile_name}" desc={t("settings.aiReplace.promptHelp.variables.profileName")} />
      <Var name="${time_local}" desc={t("settings.aiReplace.promptHelp.variables.timeLocal")} />
      <Var name="${date_iso}" desc={t("settings.aiReplace.promptHelp.variables.dateIso")} />
      <Var
        name="${short_prev_transcript}"
        desc={t("settings.aiReplace.promptHelp.variables.shortPrevTranscript")}
      />
    </>
  );
};

type PromptHelpMode = "no-selection" | "quick-tap" | "with-selection";

const promptModeSuffixByMode: Record<PromptHelpMode, "noSelection" | "quickTap" | "withSelection"> = {
  "no-selection": "noSelection",
  "quick-tap": "quickTap",
  "with-selection": "withSelection",
};

const systemPromptTooltipKeyByMode = (mode: PromptHelpMode): string =>
  `settings.aiReplace.promptHelp.tooltips.systemPrompt.${promptModeSuffixByMode[mode]}`;

const userPromptTooltipKeyByMode = (mode: PromptHelpMode): string =>
  `settings.aiReplace.promptHelp.tooltips.userPrompt.${promptModeSuffixByMode[mode]}`;

const PromptPairHelp: React.FC<{ mode: PromptHelpMode }> = ({ mode }) => {
  const { t } = useTranslation();
  const [isOpen, setIsOpen] = React.useState(false);
  const modeSuffix = promptModeSuffixByMode[mode];
  const modeNote = t(`settings.aiReplace.promptHelp.modeNotes.${modeSuffix}`);
  const modeExample = t(`settings.aiReplace.promptHelp.examples.${modeSuffix}`);

  return (
    <div className="px-6 py-2">
      <button
        type="button"
        onClick={() => setIsOpen((prev) => !prev)}
        className="w-full flex items-center gap-1.5 text-xs text-(--ink-2,#c8c8c8) hover:text-white transition-colors"
      >
        <ChevronDown
          className={`w-3.5 h-3.5 text-(--ink-3,#9b9b9b) transition-transform ${isOpen ? "rotate-180" : ""}`}
        />
        {t("settings.aiReplace.promptHelp.toggleLabel")}
      </button>
      <Collapse open={isOpen}>
        <div className="mt-2 space-y-1">
          <p className="text-xs text-(--ink-4,#8f8f8f)">{modeNote}</p>
          <Var
            name="${instruction}"
            desc={t("settings.aiReplace.promptHelp.variables.instruction")}
            dim={mode === "quick-tap"}
          />
          <Var
            name="${output}"
            desc={t("settings.aiReplace.promptHelp.variables.output")}
            dim={mode === "no-selection"}
          />
          <Var
            name="${selection}"
            desc={t("settings.aiReplace.promptHelp.variables.selection")}
            dim={mode === "no-selection"}
          />
          <CommonVars />
          <div className="pt-2">
            <PromptVariableChips showManageLink={true} />
          </div>
          <ExamplePrompt label={t("settings.aiReplace.promptHelp.exampleLabel")}>
            {modeExample}
          </ExamplePrompt>
        </div>
      </Collapse>
    </div>
  );
};

/* ── Main component ── */

export const AiReplaceSelectionSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings, getSetting, updateSetting, isUpdating } = useSettings();
  const aiReplaceState = useAiReplaceProviderState();
  const osType = useMemo(detectOsType, []);

  const rawShortcut =
    settings?.bindings?.ai_replace_selection?.current_binding?.trim() ?? "";
  const shortcutLabel = rawShortcut
    ? formatKeyCombination(rawShortcut, osType)
    : "";
  const hasShortcut = Boolean(rawShortcut);

  const llmReadiness = useLlmFeatureReadiness({
    feature: "ai_replace",
    useSameAsPostProcess: aiReplaceState.useSameAsPostProcess,
    inheritedStatus: aiReplaceState.inheritedPostProcessStatus,
    selectedProvider: aiReplaceState.selectedProvider,
    baseUrl: aiReplaceState.baseUrl,
    model: aiReplaceState.model,
    isApiKeyUpdating: aiReplaceState.isApiKeyUpdating,
    ownAnchors: AI_REPLACE_OWN_LLM_ANCHORS,
  });

  const scrollToLocalAnchor = (targetId: string, fallbackId?: string) => {
    navigateToSettingsAnchor({
      activateSection: () => {},
      targetId,
      fallbackId,
      block: "center",
      updateHash: false,
    });
  };

  const handleOpenLlmTarget = () => {
    if (llmReadiness.targetSection) {
      openInheritedPostProcessTarget({
        targetSection: llmReadiness.targetSection,
        targetAnchorId: llmReadiness.targetAnchorId,
        fallbackAnchorId: llmReadiness.fallbackAnchorId,
      });
      return;
    }
    scrollToLocalAnchor(
      llmReadiness.targetAnchorId,
      llmReadiness.fallbackAnchorId,
    );
  };

  const isReady = hasShortcut && llmReadiness.isReady;
  const isCheckingOnly =
    hasShortcut && !llmReadiness.isReady && llmReadiness.isChecking;
  const hasLlmBlocker = !llmReadiness.isReady && !llmReadiness.isChecking;

  const readySummary = llmReadiness.modelLabel
    ? t("settings.aiReplace.statusBanner.readyWithModel", {
        shortcut: shortcutLabel,
        provider: llmReadiness.providerLabel,
        model: llmReadiness.modelLabel,
        defaultValue:
          "Press {{shortcut}} on selected text to send it to {{provider}} ({{model}}).",
      })
    : t("settings.aiReplace.statusBanner.readyWithoutModel", {
        shortcut: shortcutLabel,
        provider: llmReadiness.providerLabel,
        defaultValue:
          "Press {{shortcut}} on selected text to send it to {{provider}}.",
      });

  const checkingMessage =
    llmReadiness.reason === "cli_checking"
      ? getLlmBlockerMessage(t, llmReadiness)
      : t("settings.postProcessing.api.inherited.blockers.checkingLlm", {
          defaultValue: "Checking LLM configuration…",
        });

  return (
    <div className="max-w-3xl w-full mx-auto space-y-8 pb-12">
      {/* Dynamic Readiness Status Banner */}
      <div
        role="status"
        className={`rounded-lg border px-4 py-3 text-sm ${
          isReady
            ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-100"
            : isCheckingOnly
              ? "border-mid-gray/30 bg-mid-gray/10 text-text/80"
              : "border-amber-500/30 bg-amber-500/10 text-amber-100"
        }`}
      >
        <div className="flex items-start gap-3">
          {isReady ? (
            <CheckCircle2
              className="w-4 h-4 mt-0.5 shrink-0 text-emerald-300"
              aria-hidden="true"
            />
          ) : isCheckingOnly ? (
            <Loader2
              className="w-4 h-4 mt-0.5 shrink-0 animate-spin text-text/70"
              aria-hidden="true"
            />
          ) : (
            <AlertTriangle
              className="w-4 h-4 mt-0.5 shrink-0 text-amber-300"
              aria-hidden="true"
            />
          )}

          <div className="min-w-0 flex-1 space-y-2">
            <div className="font-semibold">
              {isReady
                ? t("settings.aiReplace.statusBanner.readyTitle", {
                    defaultValue: "Ready",
                  })
                : isCheckingOnly
                  ? t("settings.aiReplace.statusBanner.checkingTitle", {
                      defaultValue: "Checking status",
                    })
                  : t("settings.aiReplace.statusBanner.blockedTitle", {
                      defaultValue: "Setup needed",
                    })}
            </div>

            {isReady ? (
              <p className="text-xs text-emerald-100/90 leading-relaxed">
                {readySummary}
              </p>
            ) : isCheckingOnly ? (
              <p className="text-xs text-text/70 leading-relaxed">
                {checkingMessage}
              </p>
            ) : (
              <div className="space-y-2">
                {!hasShortcut && (
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-amber-100/90">
                    <span>
                      {t("settings.aiReplace.statusBanner.missingShortcut", {
                        defaultValue:
                          "No shortcut is assigned for AI Replace.",
                      })}
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        scrollToLocalAnchor(
                          getShortcutAnchorId("ai_replace_selection"),
                        )
                      }
                      className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-500/25 hover:text-white transition-colors cursor-pointer shrink-0"
                    >
                      <span>
                        {t("settings.aiReplace.statusBanner.assignShortcut", {
                          defaultValue: "Assign shortcut",
                        })}
                      </span>
                      <ArrowRight className="w-3 h-3" aria-hidden="true" />
                    </button>
                  </div>
                )}

                {hasLlmBlocker && (
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-amber-100/90">
                    <span>{getLlmBlockerMessage(t, llmReadiness)}</span>
                    <button
                      type="button"
                      onClick={handleOpenLlmTarget}
                      className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-500/25 hover:text-white transition-colors cursor-pointer shrink-0"
                    >
                      <span>{getLlmBlockerActionLabel(t, llmReadiness)}</span>
                      <ArrowRight className="w-3 h-3" aria-hidden="true" />
                    </button>
                  </div>
                )}

                {!hasShortcut && llmReadiness.isChecking && (
                  <p className="text-xs text-amber-100/75 leading-relaxed">
                    {checkingMessage}
                  </p>
                )}
              </div>
            )}
          </div>
        </div>
      </div>

      {/* Help Banner */}
      <TellMeMore title={t("settings.aiReplace.help.title")}>
        <div className="space-y-3">
          <p>{t("settings.aiReplace.help.description")}</p>
          <ol className="list-decimal list-inside space-y-1 ml-1 opacity-90">
            <li>{t("settings.aiReplace.help.step1")}</li>
            <li>{t("settings.aiReplace.help.step2")}</li>
            <li>{t("settings.aiReplace.help.step3")}</li>
          </ol>

          <div className="mt-4 p-3 bg-red-500/10 border border-red-500/20 rounded-md">
            <p className="font-semibold text-red-300 mb-1">
              {t("settings.aiReplace.help.configRequiredTitle")}
            </p>
            <p className="text-xs">
              {t("settings.aiReplace.help.configRequiredBody")}
            </p>
          </div>

          <p className="pt-2">
            <strong>{t("settings.aiReplace.help.proTipTitle")}</strong>
            <br />
            {t("settings.aiReplace.help.proTipBody")}
          </p>
        </div>
      </TellMeMore>

      <SettingsGroup title={t("settings.aiReplace.shortcuts.title")}>
        <HandyShortcut shortcutId="ai_replace_selection" grouped={true} />
        <SettingContainer
          title={t("settings.general.shortcut.bindings.ai_replace_selection.pushToTalk.label")}
          description={t("settings.general.shortcut.bindings.ai_replace_selection.pushToTalk.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <ToggleSwitch
            checked={settings?.ai_replace_selection_push_to_talk ?? true}
            onChange={(enabled) => void updateSetting("ai_replace_selection_push_to_talk", enabled)}
            disabled={isUpdating("ai_replace_selection_push_to_talk")}
          />
        </SettingContainer>
      </SettingsGroup>

      {/* ── No Selection Mode ── */}
      <SettingsGroup
        id="settings-ai-replace-no-selection"
        title={t("settings.aiReplace.noSelection.title")}
        description={t("settings.aiReplace.noSelection.description")}
      >
        <ToggleSwitch
          label={t("settings.aiReplace.noSelection.allowToggle.label")}
          description={t("settings.aiReplace.noSelection.allowToggle.description")}
          descriptionMode="tooltip"
          grouped={true}
          checked={getSetting("ai_replace_allow_no_selection") ?? true}
          onChange={(checked) => void updateSetting("ai_replace_allow_no_selection", checked)}
          disabled={isUpdating("ai_replace_allow_no_selection")}
        />
        {(getSetting("ai_replace_allow_no_selection") ?? true) && (
          <>
            <SettingContainer
              title={t("settings.aiReplace.noSelection.systemPrompt.title")}
              description={t(systemPromptTooltipKeyByMode("no-selection"))}
              descriptionMode="tooltip"
              grouped={true}
              layout="stacked"
              compact={true}
            >
              <PromptEditor settingKey="ai_replace_no_selection_system_prompt" rows={3} />
            </SettingContainer>
            <SettingContainer
              title={t("settings.aiReplace.noSelection.userPrompt.title")}
              description={t(userPromptTooltipKeyByMode("no-selection"))}
              descriptionMode="tooltip"
              grouped={true}
              layout="stacked"
              compact={true}
            >
              <PromptEditor settingKey="ai_replace_no_selection_user_prompt" rows={2} />
            </SettingContainer>
            <PromptPairHelp mode="no-selection" />
          </>
        )}
      </SettingsGroup>

      {/* ── Quick Tap Mode ── */}
      <SettingsGroup
        id="settings-ai-replace-quick-tap"
        title={t("settings.aiReplace.quickTap.title")}
        description={t("settings.aiReplace.quickTap.description")}
      >
        <ToggleSwitch
          label={t("settings.aiReplace.quickTap.allowQuickTap.label")}
          description={t("settings.aiReplace.quickTap.allowQuickTap.description")}
          descriptionMode="tooltip"
          grouped={true}
          checked={getSetting("ai_replace_allow_quick_tap") ?? true}
          onChange={(checked) => void updateSetting("ai_replace_allow_quick_tap", checked)}
          disabled={isUpdating("ai_replace_allow_quick_tap")}
        />
        {(getSetting("ai_replace_allow_quick_tap") ?? true) && (
          <>
            <SettingContainer
              title={t("settings.aiReplace.quickTap.systemPrompt.title")}
              description={t(systemPromptTooltipKeyByMode("quick-tap"))}
              descriptionMode="tooltip"
              grouped={true}
              layout="stacked"
              compact={true}
            >
              <PromptEditor settingKey="ai_replace_quick_tap_system_prompt" rows={3} />
            </SettingContainer>
            <SettingContainer
              title={t("settings.aiReplace.quickTap.userPrompt.title")}
              description={t(userPromptTooltipKeyByMode("quick-tap"))}
              descriptionMode="tooltip"
              grouped={true}
              layout="stacked"
              compact={true}
            >
              <PromptEditor settingKey="ai_replace_quick_tap_user_prompt" rows={2} />
            </SettingContainer>
            <PromptPairHelp mode="quick-tap" />
            <SettingContainer
              id="settings-ai-replace-quick-tap-threshold"
              title={t("settings.aiReplace.quickTap.threshold.title")}
              description={t("settings.aiReplace.quickTap.threshold.description")}
              descriptionMode="tooltip"
              grouped={true}
              layout="horizontal"
            >
              <div className="flex items-center space-x-2">
                <CommittedNumberInput
                  min={AI_REPLACE_QUICK_TAP_THRESHOLD_MIN}
                  max={AI_REPLACE_QUICK_TAP_THRESHOLD_MAX}
                  step={50}
                  value={getSetting("ai_replace_quick_tap_threshold_ms") ?? 500}
                  onCommit={(ms) => updateSetting("ai_replace_quick_tap_threshold_ms", ms)}
                  disabled={isUpdating("ai_replace_quick_tap_threshold_ms")}
                  className="w-24"
                />
                <span className="text-sm text-text">
                  {t("settings.aiReplace.quickTap.threshold.suffix")}
                </span>
              </div>
            </SettingContainer>
          </>
        )}
      </SettingsGroup>

      {/* ── With Selection Mode ── */}
      <SettingsGroup
        id="settings-ai-replace-selection-prompts"
        title={t("settings.aiReplace.withSelection.title")}
        description={t("settings.aiReplace.withSelection.description")}
      >
        <SettingContainer
          title={t("settings.aiReplace.withSelection.systemPrompt.title")}
          description={t(systemPromptTooltipKeyByMode("with-selection"))}
          descriptionMode="tooltip"
          grouped={true}
          layout="stacked"
          compact={true}
        >
          <PromptEditor settingKey="ai_replace_system_prompt" rows={3} />
        </SettingContainer>
        <SettingContainer
          title={t("settings.aiReplace.withSelection.userPrompt.title")}
          description={t(userPromptTooltipKeyByMode("with-selection"))}
          descriptionMode="tooltip"
          grouped={true}
          layout="stacked"
          compact={true}
        >
          <PromptEditor settingKey="ai_replace_user_prompt" rows={2} />
        </SettingContainer>
        <PromptPairHelp mode="with-selection" />
        <SettingContainer
          id="settings-ai-replace-max-characters"
          title={t("settings.aiReplace.withSelection.maxChars.title")}
          description={t("settings.aiReplace.withSelection.maxChars.description")}
          descriptionMode="tooltip"
          grouped={true}
          layout="horizontal"
        >
          <div className="flex items-center space-x-2">
            <CommittedNumberInput
              min={1}
              max={100000}
              value={getSetting("ai_replace_max_chars") ?? 20000}
              onCommit={(chars) => updateSetting("ai_replace_max_chars", chars)}
              disabled={isUpdating("ai_replace_max_chars")}
              className="w-24"
            />
            <span className="text-sm text-text">
              {t("settings.aiReplace.withSelection.maxChars.suffix")}
            </span>
          </div>
        </SettingContainer>
        {osType === "windows" && (
          <ToggleSwitch
            id="settings-ai-replace-protect-target"
            label={t("settings.aiReplace.withSelection.protectTarget.label")}
            description={t("settings.aiReplace.withSelection.protectTarget.description")}
            descriptionMode="tooltip"
            grouped={true}
            checked={getSetting("ai_replace_protect_target") ?? true}
            onChange={(checked) => void updateSetting("ai_replace_protect_target", checked)}
            disabled={isUpdating("ai_replace_protect_target")}
          />
        )}
        <ToggleSwitch
          id="settings-ai-replace-restore-on-error"
          label={t("settings.aiReplace.withSelection.restoreOnError.label")}
          description={t("settings.aiReplace.withSelection.restoreOnError.description")}
          descriptionMode="tooltip"
          grouped={true}
          checked={getSetting("ai_replace_restore_on_error") ?? true}
          onChange={(checked) => void updateSetting("ai_replace_restore_on_error", checked)}
          disabled={isUpdating("ai_replace_restore_on_error") || (osType === "windows" && (getSetting("ai_replace_protect_target") ?? true))}
        />
      </SettingsGroup>

      <SettingsGroup id="settings-ai-replace-api" title={t("settings.aiReplace.api.title")}>
        <LlmConfigSection
          title=""
          description={t("settings.aiReplace.api.description")}
          state={aiReplaceState}
          apiKeyFeature="ai_replace"
          showBaseUrl={true}
          reasoningSettingPrefix="ai_replace"
        />
      </SettingsGroup>
    </div>
  );
};
