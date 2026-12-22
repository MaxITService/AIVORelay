import { SavedApiKeysCard } from "../SharedApiKeys";
import { t as uiText } from "i18next";
import React, { useLayoutEffect, useMemo, useState, useRef } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { ArrowDown, Cloud, Download, Filter, HardDrive, Radio, RotateCcw } from "lucide-react";
import { useModels } from "../../../hooks/useModels";
import { useModelDeletions } from "../../../hooks/useModelDeletions";
import { cancelModelDeletion, cancelModelDeletionBeforeSelection } from "@/lib/modelDeletion";
import { ModelDeleteAction } from "../../shared/ModelDeleteAction";
import { LocalModelCleanup } from "../../shared/LocalModelCleanup";
import { LanguageDetectorDownload } from "../../shared/LanguageDetectorDownload";
import { useSettings } from "../../../hooks/useSettings";
import { useSortedDisplayNames } from "../../../hooks/useSortedDisplayNames";
import { useListSortDirection } from "../../../hooks/useListSortPreference";
import { useModelFilters } from "../../../hooks/useModelFilters";
import {
  getTranslatedModelDescription,
  getTranslatedModelName,
} from "../../../lib/utils/modelTranslation";
import { formatModelSize } from "../../../lib/utils/format";
import { sessionToast as toast } from "../../../lib/sessionToast";
import { Button } from "../../ui/Button";
import { NameSortControl } from "../../ui/NameSortControl";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { TellMeMore } from "../../ui/TellMeMore";
import { RemoteSttSettings } from "../remote-stt/RemoteSttSettings";
import { ModelMetadataPanel } from "./ModelMetadataPanel";
import { ModelCapabilityBadges } from "./ModelCapabilityBadges";
import { ModelSelectionProfileNotice } from "./ModelSelectionProfileNotice";
import { ModelFilterBar } from "./ModelFilterBar";
import { ModelReleaseDate } from "../../shared/ModelReleaseDate";
import { invalidateModelDownloadActivationIntent } from "@/lib/modelDownloadActivation";
import { scrollAndFocusAnchor } from "@/lib/anchorNavigation";
import { openDefaultProfile } from "@/lib/transcriptionProfileNavigation";
import { languageIdentity } from "@handy-computer/models";
import { MODEL_CAPABILITY_LANGUAGES } from "@/lib/constants/languages";
import { readModelLanguagePreference, saveModelLanguagePreference } from "@/components/onboarding/modelLanguages";
import { modelLanguageGrades } from "@/components/onboarding/modelGrades";
import { resolveRemoteSttProfileContext } from "@/lib/remoteSttProfileContext";
import {
  getGeminiLlmModel,
  getRemoteApiRows,
  isGeminiLlmRowId,
  resolveRemoteApiRow,
  resolveRemoteApiSelection,
  type RemoteApiRow,
  type RemoteApiRowId,
} from "@/lib/remoteApiModels";
import {
  commands,
  type ModelInfo,
  type RemoteSttSettings as RemoteSttSettingsConfig,
  type SttModelSelection,
} from "@/bindings";

type RemoteEntry =
  | { kind: "api"; title: string; row: RemoteApiRow }
  | { kind: "soniox" | "deepgram"; title: string };

type ModelFilterSummaryBarProps = {
  activeFilterCount: number;
  shownCount: number;
  totalCount: number;
  profileNoticeHeight: number;
  onEdit: () => void;
  onClear: () => void;
};

const ModelFilterSummaryBar: React.FC<ModelFilterSummaryBarProps> = ({
  activeFilterCount,
  shownCount,
  totalCount,
  profileNoticeHeight,
  onEdit,
  onClear,
}) => {
  const { t } = useTranslation();
  const activeFilterLabel =
    activeFilterCount === 1
      ? t("modelSelector.filter.activeSummaryOne", "1 filter active")
      : t("modelSelector.filter.activeSummary", {
          count: activeFilterCount,
          defaultValue: "{{count}} filters active",
        });

  return (
    <div
      className="sticky z-30"
      style={{ top: `calc(${profileNoticeHeight}px + 2.25rem)` }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-emerald-500/45 bg-[#121f1a]/90 px-3 py-2 text-xs text-emerald-100 shadow-[0_10px_30px_rgba(0,0,0,0.28),0_0_24px_rgba(52,211,153,0.18)] backdrop-blur-md">
        <button
          type="button"
          onClick={onEdit}
          className="flex min-w-0 flex-1 items-center gap-2 text-left transition-colors hover:text-white"
          title={t("modelSelector.filter.scrollToFilter", "Filter is active - click to scroll to filter")}
        >
          <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-emerald-400/40 bg-emerald-400/10">
            <Filter className="h-3 w-3 text-emerald-300" />
          </span>
          <span className="min-w-0 truncate">
            <span className="font-medium">
              {activeFilterLabel}
            </span>
            <span className="mx-1.5 text-emerald-500/70">·</span>
            <span className="text-emerald-200/80">
              {t("modelSelector.filter.modelsShown", {
                shown: shownCount,
                total: totalCount,
                defaultValue: "{{shown}} / {{total}} models shown",
              })}
            </span>
          </span>
        </button>
        <div className="flex shrink-0 items-center gap-1.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={onEdit}
            className="!px-2.5 !py-1 !text-[11px] !text-emerald-100 hover:!border-emerald-500/35 hover:!bg-emerald-500/10"
          >
            {t("common.edit", "Edit")}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={onClear}
            className="flex items-center gap-1.5 !px-2.5 !py-1 !text-[11px] !text-emerald-100 hover:!border-emerald-500/35 hover:!bg-emerald-500/10"
          >
            <RotateCcw className="h-3 w-3" />
            {t("modelSelector.filter.reset", "Reset")}
          </Button>
        </div>
      </div>
    </div>
  );
};

export const ModelsSettings: React.FC = () => {
  const { t } = useTranslation();
  const [comparisonLanguages, setComparisonLanguages] = useState<string[]>(() => readModelLanguagePreference() ?? []);
  const changeComparisonLanguages = (languages: string[]) => {
    setComparisonLanguages(languages);
    saveModelLanguagePreference(languages);
  };
  const renderLanguageGrades = (model: ModelInfo) => {
    const grades = modelLanguageGrades(model, comparisonLanguages);
    if (!grades.length) return null;
    return <p className="mt-1 text-xs text-(--ink-3,#a0a0a0)">
      {t("onboarding.modelLanguages.benchmarks", "Language benchmark grades")}: {grades.map((grade) =>
        `${grade.language}: ${grade.kind === "measured" ? grade.label : grade.kind === "unmeasured" ? t("onboarding.modelLanguages.unmeasured", "not measured") : t("onboarding.modelLanguages.unsupported", "not supported")}`
      ).join("; ")}
    </p>;
  };
  const {
    models,
    currentModel,
    downloadProgress,
    downloadingModels,
    extractingModels,
    loading,
    selectModel,
    downloadModel,
    cancelDownload,
    deleteModel,
  } = useModels();
  const modelDeletions = useModelDeletions();
  const {
    settings,
    getSetting,
    setTranscriptionProvider,
    updateRemoteSttModelId,
    refreshSettings,
  } = useSettings();
  const [switchingModelId, setSwitchingModelId] = useState<string | null>(null);
  const [switchingRemoteApiId, setSwitchingRemoteApiId] =
    useState<RemoteApiRowId | null>(null);
  const {
    filters,
    resetVersion,
    isAnyFilterActive,
    applyFilters,
    resetFilters,
    setSearch,
    toggleSetValue,
    toggleBoolean,
    toggleRecommended,
    setReleasedAfter,
  } = useModelFilters();

  const filterBarRef = useRef<HTMLDivElement>(null);
  const discouragedModelsRef = useRef<HTMLDivElement>(null);
  const profileNoticeRef = useRef<HTMLDivElement>(null);
  const [profileNoticeHeight, setProfileNoticeHeight] = useState(0);

  useLayoutEffect(() => {
    const notice = profileNoticeRef.current;
    if (!notice) return;
    const updateHeight = () =>
      setProfileNoticeHeight(notice.getBoundingClientRect().height);
    updateHeight();
    const observer = new ResizeObserver(updateHeight);
    observer.observe(notice);
    return () => observer.disconnect();
  }, []);

  const scrollToFilter = () => {
    filterBarRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
  };

  const transcriptionProvider = String(
    getSetting("transcription_provider") || "local",
  );
  const activeProfile = useMemo(() => {
    const activeProfileId = settings?.active_profile_id ?? "default";
    if (activeProfileId === "default") return null;
    return (
      (settings?.transcription_profiles ?? []).find(
        (profile) => profile.id === activeProfileId,
      ) ?? null
    );
  }, [settings?.active_profile_id, settings?.transcription_profiles]);
  const profileModelSelection = activeProfile?.stt_model_selection_override;
  const effectiveTranscriptionProvider = String(
    profileModelSelection?.provider ?? transcriptionProvider,
  );
  const remoteStt = (getSetting("remote_stt") || {}) as RemoteSttSettingsConfig;
  const { remotePreset, effectiveRemoteModelId: remoteModelId } =
    resolveRemoteSttProfileContext(settings, activeProfile);
  const isRemoteProvider =
    effectiveTranscriptionProvider === "remote_openai_compatible" ||
    effectiveTranscriptionProvider === "remote_soniox" ||
    effectiveTranscriptionProvider === "remote_deepgram";
  const activeGeminiLlm = getGeminiLlmModel(remotePreset, remoteModelId);
  const activeRemoteApiId: RemoteApiRowId | null =
    effectiveTranscriptionProvider !== "remote_openai_compatible"
      ? null
      : activeGeminiLlm
        ? activeGeminiLlm.rowId
      : remotePreset === "groq"
        ? "groq"
        : remotePreset === "vercel" || remotePreset === "google"
          ? (remoteModelId === "google/gemini-3.5-transcribe-live" ||
             remoteModelId === "gemini-3.5-transcribe-live"
            ? "gemini_live"
            : "gemini_transcribe")
        : remotePreset === "reson8"
          ? "reson8"
        : remotePreset === "elevenlabs"
          ? "elevenlabs"
        : remotePreset === "codex" || remotePreset === "openrouter"
          ? "astra"
        : remotePreset === "custom"
          ? "custom"
          : remoteModelId === "gpt-6.3-astra"
            ? "astra"
          : remoteModelId === "gpt-transcribe"
            ? "openai_transcribe"
          : remoteModelId === "gpt-live-transcribe"
            ? "openai_live_transcribe"
          : remoteModelId === "gpt-realtime-whisper"
            ? "openai_realtime_whisper"
          : remoteModelId === "gpt-realtime-2"
            ? "openai_realtime2"
          : remoteModelId === "gpt-realtime-2.1"
            ? "openai_realtime2_1"
          : remoteModelId === "gpt-realtime-translate"
            ? "openai_translate"
            : "openai_other";
  const remoteApiRows = getRemoteApiRows(t);
  // The wizard accepts arbitrary OpenAI model IDs, including whisper-1.
  // Keep the active model's settings accessible without adding it to the catalog.
  if (activeRemoteApiId === "openai_other") {
    remoteApiRows.push({
      id: "openai_other",
      title: `OpenAI ${remoteModelId}`.trim(),
      description: t("modelSelector.remoteModeDescription"),
      preset: "openai",
      modelId: remoteModelId,
      iconClassName: "text-emerald-400",
    });
  }
  const [modelSortDirection, setModelSortDirection] =
    useListSortDirection("models-page");
  // Streaming providers sort together with the recommended API rows; the
  // not-recommended rows stay in their own group at the end.
  const remoteEntries: RemoteEntry[] = [
    ...remoteApiRows
      .filter((row) => !row.notRecommended)
      .map((row) => ({ kind: "api" as const, title: row.title, row })),
    { kind: "soniox", title: t("modelSelector.remoteSonioxMode") },
    {
      kind: "deepgram",
      title: t("modelSelector.remoteDeepgramMode", "Remote via Deepgram"),
    },
    ...remoteApiRows
      .filter((row) => row.notRecommended)
      .map((row) => ({ kind: "api" as const, title: row.title, row })),
  ];
  const { items: visibleRemoteEntries } = useSortedDisplayNames(
    remoteEntries,
    (entry) => entry.title,
    modelSortDirection,
    {
      getGroup: (entry) =>
        entry.kind === "api" && entry.row.notRecommended ? "discouraged" : "primary",
    },
  );
  const primaryRemoteEntries = visibleRemoteEntries.filter(
    (entry) => entry.kind !== "api" || !entry.row.notRecommended,
  );
  const discouragedRemoteRows = visibleRemoteEntries.flatMap(
    (entry) => entry.kind === "api" && entry.row.notRecommended ? [entry.row] : [],
  );

  const downloadedModels = useMemo(
    () =>
      models
        .filter((model: ModelInfo) => model.is_downloaded)
        .sort((a, b) => {
          if (a.is_custom === b.is_custom) return 0;
          return a.is_custom ? 1 : -1;
        }),
    [models],
  );
  const downloadableModels = useMemo(
    () => models.filter((model: ModelInfo) => !model.is_downloaded),
    [models],
  );
  const allLocalModels = useMemo(
    () => [...downloadedModels, ...downloadableModels],
    [downloadedModels, downloadableModels],
  );
  const filteredDownloaded = useMemo(
    () => applyFilters(downloadedModels),
    [downloadedModels, applyFilters],
  );
  const filteredDownloadable = useMemo(
    () => applyFilters(downloadableModels),
    [downloadableModels, applyFilters],
  );
  const { items: visibleDownloaded } =
    useSortedDisplayNames(
      filteredDownloaded,
      (model) => getTranslatedModelName(model, t),
      modelSortDirection,
      { getGroup: (model) => model.is_custom ? "custom" : "built-in" },
    );
  const { items: visibleDownloadable } =
    useSortedDisplayNames(
      filteredDownloadable,
      (model) => getTranslatedModelName(model, t),
      modelSortDirection,
    );
  const activeFilterCount = useMemo(() => {
    return (
      (filters.search !== "" ? 1 : 0) +
      filters.engines.size +
      filters.sizeRanges.size +
      filters.languages.size +
      (filters.supportsTranslation !== null ? 1 : 0) +
      (filters.supportsStreaming !== null ? 1 : 0) +
      (filters.recommendedOnly ? 1 : 0) +
      (filters.releasedAfter !== "" ? 1 : 0)
    );
  }, [filters]);
  const shownLocalModelsCount = filteredDownloaded.length + filteredDownloadable.length;
  const customModelsCount = useMemo(
    () => downloadedModels.filter((model) => model.is_custom).length,
    [downloadedModels],
  );

  const setActiveProfileModelSelection = async (
    selection: SttModelSelection,
    modelLabel: string,
  ) => {
    if (!activeProfile) return false;

    await invoke("change_active_profile_stt_model_selection_override", {
      selection,
    });
    await refreshSettings();
    toast.success(
      t("modelSelector.profileModelChanged", {
        profile: activeProfile.name,
        model: modelLabel,
        defaultValue: 'Profile "{{profile}}" now uses {{model}}.',
      }),
    );
    return true;
  };

  const notifyDefaultProfileModelSelection = (modelLabel: string) => {
    toast.success(
      t("modelSelector.profileModelChanged", {
        profile: t("settings.transcriptionProfiles.defaultProfile", "Default"),
        model: modelLabel,
      }),
    );
  };

  const handleSelectModel = async (modelId: string) => {
    setSwitchingModelId(modelId);
    try {
      await cancelModelDeletionBeforeSelection(modelId);
      const selectedModel = allLocalModels.find((model) => model.id === modelId);
      if (
        await setActiveProfileModelSelection(
          {
            provider: "local",
            model_id: modelId,
            provider_preset: "",
          },
          selectedModel ? getTranslatedModelName(selectedModel, t) : modelId,
        )
      ) {
        return;
      }

      const selected = await selectModel(modelId);
      if (!selected) return;
      await refreshSettings();
      notifyDefaultProfileModelSelection(
        selectedModel ? getTranslatedModelName(selectedModel, t) : modelId,
      );

      // A model can have direct final output enabled before it becomes active.
      // Re-apply the setting after selection so enabling that model cannot
      // leave the persisted Preview toggle in a conflicting state.
      const directOutputModels = (getSetting(
        "native_streaming_live_output_models",
      ) || []) as string[];
      if (
        directOutputModels.includes(modelId) &&
        selectedModel?.engine_type === "TranscribeCpp" &&
        selectedModel.supports_streaming
      ) {
        const result =
          await commands.changeNativeStreamingLiveOutputModelSetting(
            modelId,
            true,
          );
        if (result.status === "error") throw new Error(result.error);
        if (result.status === "ok" && result.data) {
          await refreshSettings();
          toast.info(t("modelSelector.nativeLiveOutput.previewDisabledTitle"), {
            description: t(
              "modelSelector.nativeLiveOutput.previewDisabledDescription",
              { model: selectedModel.name || modelId },
            ),
          });
        }
      }
    } catch (error) {
      toast.error(String(error));
    } finally {
      setSwitchingModelId(null);
    }
  };

  const handleDownloadModel = async (modelId: string) => {
    await downloadModel(modelId);
  };

  const handleRemoteApiSelect = async (row: RemoteApiRow) => {
    const plan = resolveRemoteApiSelection(row, {
      isCustomProfile: Boolean(activeProfile),
      currentEffectivePreset: remotePreset,
      globalRemoteStt: remoteStt,
    });
    if (plan.target === "blocked") {
      toast.info(t("modelSelector.profileRemoteCustomGuard"));
      return;
    }

    invalidateModelDownloadActivationIntent();
    setSwitchingRemoteApiId(row.id);
    try {
      const modelLabel = row.title.replace(/^Remote via /, "");
      if (plan.target === "profile") {
        await setActiveProfileModelSelection(plan.selection, modelLabel);
        return;
      }

      if (plan.preset) {
        const presetResult = await commands.changeRemoteSttProviderPresetSetting(
          plan.preset,
        );
        if (presetResult.status === "error") {
          throw new Error(presetResult.error);
        }
      }
      if (plan.modelId) {
        await updateRemoteSttModelId(plan.modelId);
      }
      await setTranscriptionProvider("remote_openai_compatible");
      await refreshSettings();
      notifyDefaultProfileModelSelection(modelLabel);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setSwitchingRemoteApiId(null);
    }
  };

  const handleRemoteProviderSelect = async (
    provider: string,
    modelId: string,
    modelLabel: string,
  ) => {
    invalidateModelDownloadActivationIntent();
    try {
      if (
        await setActiveProfileModelSelection(
          {
            provider: provider as SttModelSelection["provider"],
            model_id: modelId,
            provider_preset: "",
          },
          modelLabel,
        )
      ) {
        return;
      }
      await setTranscriptionProvider(provider);
      notifyDefaultProfileModelSelection(modelLabel);
    } catch (error) {
      toast.error(String(error));
    }
  };

  const renderRemoteApiRows = (rows: RemoteApiRow[]) =>
    rows.map((row) => {
      const isActive = activeRemoteApiId === row.id;
      const cardModel = resolveRemoteApiRow(row, remotePreset);
      const selectionPlan = resolveRemoteApiSelection(row, {
        isCustomProfile: Boolean(activeProfile),
        currentEffectivePreset: remotePreset,
        globalRemoteStt: remoteStt,
      });
      const isCustomUnavailable = !isActive && selectionPlan.target === "blocked";
      return (
        <React.Fragment key={row.id}>
          <div
            id={
              row.id === "elevenlabs"
                ? "settings-elevenlabs-stt"
                : row.id === "astra"
                  ? "settings-astra-stt"
                  : row.id === "gemini_neon"
                    ? "settings-gemini-neon-stt"
                    : row.id === "gemini_helium"
                      ? "settings-gemini-helium-stt"
                      : undefined
            }
            tabIndex={
              row.id === "elevenlabs" || row.id === "astra" || isGeminiLlmRowId(row.id)
                ? -1
                : undefined
            }
            className={`px-6 py-4 flex flex-col gap-3 first:rounded-t-xl last:rounded-b-xl transition-colors ${
              isActive ? "bg-green-500/5" : ""
            }`}
          >
            <div className="flex items-center justify-between gap-4">
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <Cloud className={`w-4 h-4 ${row.iconClassName}`} />
                  <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {row.title}
                  </p>
                  {isActive && (
                    <span className={`text-xs ${row.iconClassName}`}>
                      {t("modelSelector.active")}
                    </span>
                  )}
                </div>
                <ModelCapabilityBadges selection={{
                  provider: "remote_openai_compatible",
                  provider_preset: cardModel.preset,
                  model_id: cardModel.modelId || "",
                }} />
                {(isActive ||
                  row.notRecommended ||
                  row.id === "reson8" ||
                  row.id === "astra" ||
                  isGeminiLlmRowId(row.id) ||
                  row.id === "elevenlabs") && (
                  <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
                    {row.notRecommended && (
                      <>
                        <span className="font-medium text-red-400">
                          {uiText("uiText.Not_recommended_0f40fb2")}
                        </span>{" "}
                      </>
                    )}
                    {row.description}
                  </p>
                )}
              </div>
              {!isActive && (
                <Button
                  variant="secondary"
                  size="sm"
                  className="shrink-0 whitespace-nowrap"
                  disabled={switchingRemoteApiId === row.id || isCustomUnavailable}
                  onClick={() => void handleRemoteApiSelect(row)}
                >
                  {t("modelSelector.chooseModel")}
                </Button>
              )}
            </div>
            {isCustomUnavailable && (
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-2.5 text-xs text-amber-100">
                <p className="min-w-0 flex-1 leading-relaxed text-amber-100/90">
                  {t("modelSelector.profileRemoteCustomGuard")}
                </p>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  className="shrink-0 whitespace-nowrap"
                  onClick={openDefaultProfile}
                >
                  {t("modelSelector.openDefaultProfile")}
                </Button>
              </div>
            )}
            {isActive && (
              <div className="border-t border-(--line,#3d3d3d) pt-3">
                <RemoteSttSettings
                  descriptionMode="tooltip"
                  grouped={true}
                  hideProviderSelector
                  hideRemoteInterfaceSelector
                />
              </div>
            )}
          </div>
        </React.Fragment>
      );
    });

  const renderStreamingProviderRow = (kind: "soniox" | "deepgram") =>
    kind === "soniox" ? (
      <React.Fragment key={kind}>
        <div
          className={`px-6 py-4 flex flex-col gap-3 transition-colors ${
            effectiveTranscriptionProvider === "remote_soniox"
              ? "bg-green-500/5"
              : ""
          }`}
        >
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <Radio className="w-4 h-4 text-teal-400" />
                <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                  {t("modelSelector.remoteSonioxMode")}
                </p>
                {effectiveTranscriptionProvider === "remote_soniox" && (
                  <span className="text-xs text-teal-400">
                    {t("modelSelector.active")}
                  </span>
                )}
              </div>
              <ModelCapabilityBadges selection={{
                provider: "remote_soniox", provider_preset: "", model_id: "stt-rt-v6",
              }} />
              {effectiveTranscriptionProvider === "remote_soniox" && (
                <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
                  {t("modelSelector.remoteSonioxModeDescription")}
                </p>
              )}
            </div>
            {effectiveTranscriptionProvider !== "remote_soniox" && (
              <Button
                variant="secondary"
                size="sm"
                className="shrink-0 whitespace-nowrap"
                onClick={() =>
                  void handleRemoteProviderSelect(
                    "remote_soniox",
                    String(getSetting("soniox_model") || "stt-rt-v6"),
                    "Soniox",
                  )
                }
              >
                {t("modelSelector.chooseModel")}
              </Button>
            )}
          </div>
          {effectiveTranscriptionProvider === "remote_soniox" && (
            <div className="border-t border-(--line,#3d3d3d) pt-3">
              <RemoteSttSettings
                descriptionMode="tooltip"
                grouped={true}
                hideProviderSelector
              />
            </div>
          )}
        </div>

        <div className="border-t border-(--line,#3d3d3d)" />
      </React.Fragment>
    ) : (
      <React.Fragment key={kind}>
        <div
          className={`px-6 py-4 flex flex-col gap-3 transition-colors ${
            effectiveTranscriptionProvider === "remote_deepgram"
              ? "bg-green-500/5"
              : ""
          }`}
        >
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <Radio className="w-4 h-4 text-cyan-400" />
                <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                  {t("modelSelector.remoteDeepgramMode", "Remote via Deepgram")}
                </p>
                {effectiveTranscriptionProvider === "remote_deepgram" && (
                  <span className="text-xs text-cyan-400">
                    {t("modelSelector.active")}
                  </span>
                )}
              </div>
              <ModelCapabilityBadges selection={{
                provider: "remote_deepgram", provider_preset: "", model_id: "nova-3",
              }} />
              {effectiveTranscriptionProvider === "remote_deepgram" && (
                <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
                  {t(
                    "modelSelector.remoteDeepgramModeDescription",
                    "Deepgram Nova streaming service",
                  )}
                </p>
              )}
            </div>
            {effectiveTranscriptionProvider !== "remote_deepgram" && (
              <Button
                variant="secondary"
                size="sm"
                className="shrink-0 whitespace-nowrap"
                onClick={() =>
                  void handleRemoteProviderSelect(
                    "remote_deepgram",
                    String(getSetting("deepgram_model") || "nova-3"),
                    "Deepgram",
                  )
                }
              >
                {t("modelSelector.chooseModel")}
              </Button>
            )}
          </div>
          {effectiveTranscriptionProvider === "remote_deepgram" && (
            <div className="border-t border-(--line,#3d3d3d) pt-3">
              <RemoteSttSettings
                descriptionMode="tooltip"
                grouped={true}
                hideProviderSelector
              />
            </div>
          )}
        </div>

        <div className="border-t border-(--line,#3d3d3d)" />
      </React.Fragment>
    );

  return (
    <div
      id="settings-models"
      tabIndex={-1}
      className="max-w-3xl w-full mx-auto space-y-8 pb-12 outline-none"
      style={{
        "--models-profile-notice-offset": `calc(${profileNoticeHeight}px + 2.25rem)`,
      } as React.CSSProperties}
    >
      <div ref={profileNoticeRef} className="sticky top-3 z-40 rounded-xl bg-(--well,#121212)">
        <ModelSelectionProfileNotice />
      </div>
      {/* Help Section */}
      <TellMeMore title={t("modelSelector.tellMeMore.title")}>
        <div className="space-y-3">
          <p>
            <strong>{t("modelSelector.tellMeMore.headline")}</strong>
          </p>
          <p className="opacity-90">{t("modelSelector.tellMeMore.intro")}</p>
          <ul className="list-disc list-inside space-y-2 ml-1 opacity-90">
            <li>
              <strong>{t("modelSelector.tellMeMore.remoteApi.title")}</strong>{" "}
              {t("modelSelector.tellMeMore.remoteApi.description")}
            </li>
            <li>
              <strong>
                {t("modelSelector.tellMeMore.remoteSoniox.title")}
              </strong>{" "}
              {t("modelSelector.tellMeMore.remoteSoniox.description")}
            </li>
            <li>
              <strong>
                {t(
                  "modelSelector.tellMeMore.remoteDeepgram.title",
                  "Remote via Deepgram",
                )}
              </strong>{" "}
              {t(
                "modelSelector.tellMeMore.remoteDeepgram.description",
                "Uses Deepgram live streaming API with Nova models and control messages (Finalize, KeepAlive, CloseStream).",
              )}
            </li>
            <li>
              <strong>{t("modelSelector.tellMeMore.localModels.title")}</strong>{" "}
              {t("modelSelector.tellMeMore.localModels.description")}
            </li>
          </ul>
          <p className="pt-2 text-xs text-text/70">
            {t("modelSelector.tellMeMore.tip")}
          </p>
        </div>
      </TellMeMore>

      <div className="flex items-center justify-between gap-3">
        <LocalModelCleanup onCleaned={() => void refreshSettings()} />
        <NameSortControl
          direction={modelSortDirection}
          onChange={setModelSortDirection}
          label={t("listSorting.modelsLabel", "Sort models")}
        />
      </div>
      <SavedApiKeysCard />
      {(
        <SettingsGroup id="settings-api-keys" title={t("modelSelector.remoteMode")}>
        {primaryRemoteEntries.map((entry) =>
          entry.kind === "api"
            ? renderRemoteApiRows([entry.row])
            : renderStreamingProviderRow(entry.kind),
        )}
        {discouragedRemoteRows.length > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-3 px-6 py-3">
            <p className="text-xs text-(--ink-3,#a0a0a0)">
              {t("modelSelector.discouragedModelsMoved")}
            </p>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => {
                if (discouragedModelsRef.current) {
                  scrollAndFocusAnchor(discouragedModelsRef.current);
                }
              }}
              className="flex items-center gap-1.5"
            >
              <ArrowDown aria-hidden="true" className="h-3.5 w-3.5" />
              {t("modelSelector.goToDiscouragedModels")}
            </Button>
          </div>
        )}
        </SettingsGroup>
      )}

      <div className="glass-panel-subtle border border-(--line,#3d3d3d) rounded-xl p-4">
        <p className="text-sm text-(--ink,#f5f5f5)">
          {t("modelSelector.customModelsHelpTitle")}
        </p>
        <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
          {t("modelSelector.customModelsHelpDescription")}
        </p>
        <p className="text-xs text-(--ink-4,#8a8a8a) mt-2">
          {customModelsCount > 0
            ? t("modelSelector.customModelsDetected", {
                count: customModelsCount,
              })
            : t("modelSelector.customModelsHelpHint")}
        </p>
      </div>

      <SettingsGroup title={t("onboarding.modelLanguages.title", "Languages to compare")}>
        <div className="space-y-2 px-4 py-3">
          <p className="text-xs text-(--ink-3,#a0a0a0)">{t("onboarding.modelLanguages.savedHint", "These languages are saved for model comparison and do not change dictation settings. Grades use FLEURS data for the catalog's default model files.")}</p>
          <select aria-label={t("onboarding.modelLanguages.add", "Add a language…")} value="" onChange={(event) => {
            const code = languageIdentity(event.target.value);
            if (code && !comparisonLanguages.includes(code)) changeComparisonLanguages([...comparisonLanguages, code]);
          }} className="w-full rounded-lg border border-(--line-strong,#4a4a4a) bg-(--raised,#202020) p-2 text-sm text-(--ink,#f5f5f5)">
            <option value="">{t("onboarding.modelLanguages.add", "Add a language…")}</option>
            {MODEL_CAPABILITY_LANGUAGES.filter((language) => !comparisonLanguages.includes(languageIdentity(language.value))).map((language) => <option key={language.value} value={language.value}>{language.label}</option>)}
          </select>
          <div className="flex flex-wrap gap-2">{comparisonLanguages.map((code) => <button key={code} type="button" className="rounded-full border border-(--line-strong,#4a4a4a) px-3 py-1 text-xs text-(--ink-2,#d0d0d0) hover:border-(--accent,#ff4d8d)" onClick={() => changeComparisonLanguages(comparisonLanguages.filter((item) => item !== code))} aria-label={t("onboarding.modelLanguages.remove", { defaultValue: "Remove {{language}}", language: MODEL_CAPABILITY_LANGUAGES.find((item) => languageIdentity(item.value) === code)?.label ?? code })}>{MODEL_CAPABILITY_LANGUAGES.find((item) => languageIdentity(item.value) === code)?.label ?? code} ×</button>)}</div>
        </div>
      </SettingsGroup>
      <ModelFilterBar
        filterBarRef={filterBarRef}
        scrollMarginTop={`calc(${profileNoticeHeight}px + 2.25rem)`}
        allLocalModels={allLocalModels}
        filters={filters}
        resetVersion={resetVersion}
        isAnyFilterActive={isAnyFilterActive}
        onSearch={setSearch}
        onToggleSet={toggleSetValue}
        onToggleBoolean={toggleBoolean}
        onToggleRecommended={toggleRecommended}
        onReleasedAfterChange={setReleasedAfter}
        onReset={resetFilters}
      />

      {isAnyFilterActive && (
        <ModelFilterSummaryBar
          activeFilterCount={activeFilterCount}
          shownCount={shownLocalModelsCount}
          totalCount={allLocalModels.length}
          profileNoticeHeight={profileNoticeHeight}
          onEdit={scrollToFilter}
          onClear={resetFilters}
        />
      )}

      <SettingsGroup title={t("modelSelector.availableModels")}>
        {loading && (
          <div className="px-6 py-4 text-sm text-(--ink-3,#a0a0a0)">
            {t("common.loading")}
          </div>
        )}

        {!loading && downloadedModels.length === 0 && (
          <div className="px-6 py-4 text-sm text-(--ink-3,#a0a0a0)">
            {t("modelSelector.noModelsAvailable")}
          </div>
        )}

        {!loading && downloadedModels.length > 0 && filteredDownloaded.length === 0 && (
          <div className="px-6 py-4 text-sm text-(--ink-3,#a0a0a0)">
            {t("modelSelector.filter.noResults", "No models match the current filters")}
          </div>
        )}

        {!loading &&
          visibleDownloaded.map((model) => {
            const modelName = getTranslatedModelName(model, t);
            const effectiveLocalModelId =
              profileModelSelection?.provider === "local"
                ? profileModelSelection.model_id
                : currentModel;
            const isActive =
              model.id === effectiveLocalModelId && !isRemoteProvider;
            const isSwitching = switchingModelId === model.id;
            const deletion = modelDeletions.jobs.get(model.id);
            const secondsRemaining = modelDeletions.secondsRemaining(model.id);
            const isDeleting = deletion != null && (deletion.status === "deleting" || secondsRemaining === 0);

            return (
              <div
                key={model.id}
                className={`px-6 py-4 flex flex-col gap-3 md:flex-row md:items-center md:justify-between transition-colors ${
                  isActive ? "bg-green-500/5" : ""
                }`}
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span
                      title={t("modelSelector.downloadedTooltip", "Downloaded")}
                      aria-label={t(
                        "modelSelector.downloadedTooltip",
                        "Downloaded",
                      )}
                    >
                      <HardDrive
                        aria-hidden="true"
                        className="h-4 w-4 text-(--ink-3,#a0a0a0)"
                      />
                    </span>
                    <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                      <ModelReleaseDate
                        modelId={model.id}
                        className="mr-2 text-[10px] font-normal text-(--ink-4,#777)"
                      />
                      {modelName}
                    </p>
                    {model.is_custom && (
                      <span className="text-[10px] multi:text-[11px] tracking-wide uppercase text-(--ink-3,#a0a0a0) multi:tracking-[inherit] multi:normal-case">
                        {t("modelSelector.custom")}
                      </span>
                    )}
                    {isActive && (
                      <span className="text-xs text-(--accent,#ff4d8d)">
                        {t("modelSelector.active")}
                      </span>
                    )}
                  </div>
                  <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
                    {getTranslatedModelDescription(model, t)}
                  </p>
                  {renderLanguageGrades(model)}
                  <p className="mt-1 flex items-center gap-1.5 text-xs text-(--ink-4,#8a8a8a)">
                    <Download aria-hidden="true" className="h-3.5 w-3.5" />
                    <span>
                      {t("modelSelector.downloadSize")} ·{" "}
                      {formatModelSize(Number(model.size_mb))}
                    </span>
                  </p>
                  <ModelMetadataPanel
                    model={model}
                    showProfileScopedSettings={isActive}
                  />
                </div>

                <div className="flex shrink-0 items-center gap-2">
                  {!isActive && (
                    <Button
                      variant="secondary"
                      size="sm"
                      className="shrink-0 whitespace-nowrap"
                      onClick={() => handleSelectModel(model.id)}
                      disabled={isSwitching || isDeleting}
                    >
                      {isSwitching
                        ? t("modelSelector.loadingGeneric")
                        : t("modelSelector.chooseModel")}
                    </Button>
                  )}
                  <ModelDeleteAction modelName={modelName} job={deletion} secondsRemaining={secondsRemaining}
                    busy={modelDeletions.busyModels.has(model.id)} onDelete={() => deleteModel(model.id)}
                    onUndo={() => cancelModelDeletion(model.id, deletion?.job_id)} />
                </div>
              </div>
            );
          })}
      </SettingsGroup>

      <SettingsGroup title={t("modelSelector.downloadModels")}>
        {downloadableModels.length === 0 && (
          <div className="px-6 py-4 text-sm text-(--ink-3,#a0a0a0)">
            {t("modelSelector.noModelsAvailable")}
          </div>
        )}

        {downloadableModels.length > 0 && filteredDownloadable.length === 0 && (
          <div className="px-6 py-4 text-sm text-(--ink-3,#a0a0a0)">
            {t("modelSelector.filter.noResults", "No models match the current filters")}
          </div>
        )}

        {visibleDownloadable.map((model) => {
          const isDownloading = downloadingModels.has(model.id);
          const isExtracting = extractingModels.has(model.id);
          const effectiveLocalModelId =
            profileModelSelection?.provider === "local"
              ? profileModelSelection.model_id
              : currentModel;
          const isActive =
            model.id === effectiveLocalModelId && !isRemoteProvider;
          const isSwitching = switchingModelId === model.id;
          const progress = downloadProgress.get(model.id);
          const percent = progress
            ? Math.max(0, Math.min(100, Math.round(progress.percentage)))
            : 0;

          return (
            <div
              key={model.id}
              className="px-6 py-4 flex flex-col gap-3 md:flex-row md:items-center md:justify-between"
            >
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium text-(--ink,#f5f5f5)">
                  <ModelReleaseDate
                    modelId={model.id}
                    className="mr-2 text-[10px] font-normal text-(--ink-4,#777)"
                  />
                  {getTranslatedModelName(model, t)}
                  {isActive && (
                    <span className="ml-2 text-xs text-(--accent,#ff4d8d)">
                      {t("modelSelector.active")}
                    </span>
                  )}
                </p>
                <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
                  {getTranslatedModelDescription(model, t)}
                </p>
                {renderLanguageGrades(model)}
                <ModelMetadataPanel
                  model={model}
                  showProfileScopedSettings={isActive}
                />
                <p className="text-xs text-(--ink-4,#8a8a8a) mt-1">
                  {t("modelSelector.downloadSize")} ·{" "}
                  {formatModelSize(Number(model.size_mb))}
                </p>
                {isDownloading && (
                  <p className="text-xs text-(--accent,#ff4d8d) mt-1">
                    {t("modelSelector.downloading", { percentage: percent })}
                  </p>
                )}
                {isExtracting && (
                  <p className="text-xs text-(--accent,#ff4d8d) mt-1">
                    {t("modelSelector.extractingGeneric")}
                  </p>
                )}
                {isActive && !isDownloading && !isExtracting && (
                  <p className="mt-1 text-xs text-red-400">
                    {t("modelSelector.selectedDownloadOnUse")}
                  </p>
                )}
              </div>

              <div className="flex shrink-0 items-center gap-2">
                {!isActive && (
                  <Button
                    variant="secondary"
                    size="sm"
                    className="shrink-0 whitespace-nowrap"
                    onClick={() => handleSelectModel(model.id)}
                    disabled={isSwitching || isExtracting}
                  >
                    {isSwitching
                      ? t("modelSelector.loadingGeneric")
                      : t("modelSelector.chooseModel")}
                  </Button>
                )}
                {isDownloading ? (
                  <Button
                    variant="secondary"
                    size="sm"
                    className="shrink-0 whitespace-nowrap"
                    onClick={() => cancelDownload(model.id)}
                  >
                    {t("common.cancel")}
                  </Button>
                ) : (
                  <Button
                    variant="primary"
                    size="sm"
                    className="shrink-0 whitespace-nowrap"
                    onClick={() => handleDownloadModel(model.id)}
                    disabled={isExtracting}
                  >
                    {t("modelSelector.download")}
                  </Button>
                )}
              </div>
            </div>
          );
        })}
      </SettingsGroup>
      <SettingsGroup id="settings-language-detector-download" title={t("settings.spokenLanguage.detectorModel")}>
        <div className="p-4"><LanguageDetectorDownload /></div>
      </SettingsGroup>
      {discouragedRemoteRows.length > 0 && (
        <div
          id="settings-discouraged-models"
          ref={discouragedModelsRef}
          tabIndex={-1}
          className="outline-none"
          style={{ scrollMarginTop: `calc(${profileNoticeHeight}px + 2.25rem)` }}
        >
          <SettingsGroup title={t("modelSelector.discouragedModelsTitle")}>
            {renderRemoteApiRows(discouragedRemoteRows)}
          </SettingsGroup>
        </div>
      )}
    </div>
  );
};
