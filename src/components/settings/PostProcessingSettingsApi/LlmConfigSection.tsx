import { getActiveProfilePostProcessingEnabled } from "@/lib/postProcessingAvailability";
import { cliKind, cliSettings } from "@/lib/subscriptionCli";
import { CliProcessMode } from "../post-processing/CliProcessMode";
import { CliProviderSettings, CliUnavailable } from "../post-processing/CliProviderSettings";
import { openCliSettings } from "../post-processing/CliStatusPanel";
import React from "react";
import { Alert } from "../../ui/Alert";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { sessionToast as toast } from "@/lib/sessionToast";

import { useSettings } from "../../../hooks/useSettings";
import { SettingContainer } from "../../ui/SettingContainer";
import { ModelRefreshButton } from "./ModelRefreshButton";
import { ProviderSelect } from "./ProviderSelect";
import { BaseUrlField } from "./BaseUrlField";
import { ApiKeyField } from "./ApiKeyField";
import { ApiKeyPicker } from "../SharedApiKeys";
import { ModelSelect } from "./ModelSelect";
import { ExtendedThinkingSection } from "../ExtendedThinkingSection";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { TestConnectionRow } from "./TestConnectionRow";

const DisabledNotice: React.FC<{ children: React.ReactNode }> = ({
  children,
}) => (
  <div className="p-4 bg-mid-gray/5 rounded-lg border border-mid-gray/20">
    <p className="text-sm text-mid-gray">{children}</p>
  </div>
);

interface LlmConfigSectionProps {
  title: string;
  description: string;
  state: any; // Can be from usePostProcessProviderState or useAiReplaceProviderState
  apiKeyFeature: "post_processing" | "ai_replace" | "voice_command";
  showBaseUrl?: boolean;
  /** Setting prefix for Extended Thinking: "post_process" or "ai_replace" */
  reasoningSettingPrefix?: "post_process" | "ai_replace";
}

export const LlmConfigSection: React.FC<LlmConfigSectionProps> = ({
  title,
  description,
  state,
  apiKeyFeature,
  showBaseUrl = true,
  reasoningSettingPrefix,
}) => {
  const { t } = useTranslation();
  const { settings, refreshSettings, isUpdating } = useSettings();
  const kind = cliKind(state.selectedProviderId);
  const unavailable = !state.useSameAsPostProcess &&
    state.selectedProviderId?.startsWith("cli_") && !state.selectedProvider;
  const isPostProcessing = apiKeyFeature === "post_processing";
  const codexInactiveInEditor = isPostProcessing && kind === "codex" &&
    !getActiveProfilePostProcessingEnabled(settings);
  const savedCodex = isPostProcessing && (kind !== "codex" || unavailable)
    ? cliSettings(settings)?.post_process_cli?.codex
    : undefined;
  const allowInsecureHttp = Boolean(
    (state.selectedProvider as any)?.allow_insecure_http ?? false,
  );

  const handleCustomHttpOverrideChange = async (enabled: boolean) => {
    try {
      await invoke("change_post_process_custom_http_override_setting", {
        enabled,
      });
      await refreshSettings();
    } catch (error) {
      toast.error(String(error));
    }
  };

  return (
    <div className="space-y-4 pt-4">
      <div className="px-6">
        <h3 className="text-sm font-semibold text-text">{title}</h3>
        <p className="text-xs text-text/60 mt-1">{description}</p>
      </div>

      <SettingContainer
        id={`${apiKeyFeature}-llm-provider`}
        title={t("settings.postProcessing.api.provider.title")}
        description={t("settings.postProcessing.api.provider.description")}
        descriptionMode="tooltip"
        layout="horizontal"
        grouped={true}
      >
        <div className="flex items-center gap-2">
          <ProviderSelect
            options={unavailable ? [
              ...state.providerOptions,
              {
                value: state.selectedProviderId,
                label: t("settings.postProcessing.cli.unavailable"),
                disabled: true,
              },
            ] : state.providerOptions}
            value={state.selectedProviderId}
            onChange={state.handleProviderSelect}
          />
        </div>
      </SettingContainer>

      {state.appleIntelligenceUnavailable ? (
        <Alert variant="error" contained>
          {t("settings.postProcessing.api.appleIntelligence.unavailable")}
        </Alert>
      ) : null}

      {/* If state has useSameAsPostProcess and it's true, show notice and hide rest */}
      {unavailable ? <CliUnavailable /> : state.useSameAsPostProcess ? (
        <SettingContainer
          title=""
          description=""
          descriptionMode="tooltip"
          layout="stacked"
          grouped={true}
        >
          <div
            className={`rounded-lg border p-3 ${
              state.inheritedPostProcessStatus.isReady
                ? "border-emerald-500/30 bg-emerald-500/10"
                : "border-amber-500/30 bg-amber-500/10"
            }`}
          >
            <p
              className={`text-xs ${state.inheritedPostProcessStatus.className}`}
            >
              <button type="button" className="underline" onClick={() => openCliSettings("postprocessing")}>
                {state.inheritedPostProcessStatus.label}
              </button>
            </p>
          </div>
        </SettingContainer>
      ) : kind ? <CliProviderSettings kind={kind} state={state} inactiveCodex={codexInactiveInEditor} /> : (
        <>
          {state.isAppleProvider ? (
            <SettingContainer
              title={t("settings.postProcessing.api.appleIntelligence.title")}
              description={t(
                "settings.postProcessing.api.appleIntelligence.description",
              )}
              descriptionMode="tooltip"
              layout="stacked"
              grouped={true}
            >
              <DisabledNotice>
                {t(
                  "settings.postProcessing.api.appleIntelligence.requirements",
                )}
              </DisabledNotice>
            </SettingContainer>
          ) : (
            <>
              {showBaseUrl && state.selectedProvider?.id === "custom" && (
                <>
                  <SettingContainer
                    id={`${apiKeyFeature}-llm-base-url`}
                    title={t("settings.postProcessing.api.baseUrl.title")}
                    description={t(
                      "settings.postProcessing.api.baseUrl.description",
                    )}
                    descriptionMode="tooltip"
                    layout="horizontal"
                    grouped={true}
                  >
                    <div className="flex items-center gap-2">
                      <BaseUrlField
                        value={state.baseUrl}
                        onBlur={state.handleBaseUrlChange || (() => {})}
                        placeholder={t(
                          "settings.postProcessing.api.baseUrl.placeholder",
                        )}
                        disabled={state.isBaseUrlUpdating}
                        className="min-w-[380px]"
                      />
                    </div>
                  </SettingContainer>

                  <ToggleSwitch
                    checked={allowInsecureHttp}
                    onChange={(enabled) =>
                      void handleCustomHttpOverrideChange(enabled)
                    }
                    isUpdating={isUpdating("post_process_custom_http_override")}
                    label={t(
                      "settings.postProcessing.api.customHttpOverride.title",
                    )}
                    description={t(
                      "settings.postProcessing.api.customHttpOverride.description",
                    )}
                    descriptionMode="tooltip"
                    grouped={true}
                  />

                  {allowInsecureHttp ? (
                    <div className="mx-6 rounded-lg border border-red-500/40 bg-red-500/10 p-3">
                      <p className="text-sm text-red-200">
                        {t(
                          "settings.postProcessing.api.customHttpOverride.warning",
                        )}
                      </p>
                    </div>
                  ) : null}
                </>
              )}

              <SettingContainer
                id={`${apiKeyFeature}-llm-api-key`}
                title={t("settings.postProcessing.api.apiKey.title")}
                description={t(
                  "settings.postProcessing.api.apiKey.description",
                )}
                descriptionMode="tooltip"
                layout="stacked"
                grouped={true}
              >
                {state.isCustomProvider ? (
                  <ApiKeyField
                    onBlur={state.handleApiKeyChange}
                    placeholder={t(
                      "settings.postProcessing.api.apiKey.placeholder",
                    )}
                    disabled={state.isApiKeyUpdating}
                    className="w-full min-w-0"
                    secureStorage={{
                      feature: apiKeyFeature,
                      providerId: "custom",
                    }}
                  />
                ) : state.selectedProvider?.id ? (
                  <ApiKeyPicker
                    providerId={state.selectedProvider.id}
                    keyUse={apiKeyFeature}
                    placeholder={t(
                      "settings.postProcessing.api.apiKey.placeholder",
                    )}
                  />
                ) : null}
              </SettingContainer>
            </>
          )}

          {!state.isAppleProvider && (
            <SettingContainer
              id={`${apiKeyFeature}-llm-model`}
              title={t("settings.postProcessing.api.model.title")}
              description={
                state.isCustomProvider
                  ? t("settings.postProcessing.api.model.descriptionCustom")
                  : t("settings.postProcessing.api.model.descriptionDefault")
              }
              descriptionMode="tooltip"
              layout="stacked"
              grouped={true}
            >
              <div className="flex items-center gap-2">
                <ModelSelect
                  sortKey={`${apiKeyFeature}-models:${state.selectedProviderId}`}
                  value={state.model || ""}
                  options={state.modelOptions}
                  disabled={state.isModelUpdating}
                  isLoading={state.isFetchingModels}
                  placeholder={
                    (state.modelOptions?.length || 0) > 0
                      ? t("settings.postProcessing.api.model.placeholderWithOptions")
                      : t("settings.postProcessing.api.model.placeholderNoOptions")
                  }
                  onSelect={state.handleModelSelect}
                  onCreate={state.handleModelCreate}
                  onBlur={() => {}}
                  className="flex-1 min-w-[380px]"
                />
                <ModelRefreshButton
                  providerId={state.selectedProvider?.id || ""}
                  onClick={state.handleRefreshModels}
                  isFetching={state.isFetchingModels}
                />
              </div>
            </SettingContainer>
          )}

          {/* Extended Thinking Section - shown for non-Apple providers */}
          {reasoningSettingPrefix && !state.isAppleProvider && (
            <ExtendedThinkingSection
              settingPrefix={reasoningSettingPrefix}
              providerId={state.selectedProvider?.id}
              model={state.model}
            />
          )}
        </>
      )}

      {savedCodex && (
        <CliProcessMode
          mode={savedCodex.process_mode}
          minutes={String(savedCodex.idle_timeout_minutes)}
          inactiveReason="post"
        />
      )}

      {isPostProcessing && !unavailable && (
        <TestConnectionRow
          providerId={state.selectedProviderId}
          baseUrl={state.baseUrl}
          model={state.model}
          allowInsecureHttp={allowInsecureHttp}
          isSaving={state.isBaseUrlUpdating || state.isModelUpdating}
          isSavingApiKey={state.isApiKeyUpdating}
        />
      )}
    </div>
  );
};
