import { useProviderModels } from "@/lib/subscriptionCli";
import { useTranslation } from "react-i18next";
import { useCallback, useMemo, useState } from "react";
import { useSettings } from "../../../hooks/useSettings";
import { commands, type PostProcessProvider } from "@/bindings";
import { sessionToast as toast } from "@/lib/sessionToast";
import { getActiveProfilePostProcessingEnabled } from "@/lib/postProcessingAvailability";
import type { ModelOption } from "./types";
import type { DropdownOption } from "../../ui/Dropdown";

type PostProcessProviderState = {
  enabled: boolean;
  providerOptions: DropdownOption[];
  selectedProviderId: string;
  selectedProvider: PostProcessProvider | undefined;
  isCustomProvider: boolean;
  isAppleProvider: boolean;
  appleIntelligenceUnavailable: boolean;
  baseUrl: string;
  handleBaseUrlChange: (value: string) => Promise<void>;
  isBaseUrlUpdating: boolean;
  /** Shows the error and rejects when the key was not saved. */
  handleApiKeyChange: (value: string) => Promise<void>;
  isApiKeyUpdating: boolean;
  model: string;
  handleModelChange: (value: string) => void;
  modelOptions: ModelOption[];
  isModelUpdating: boolean;
  isFetchingModels: boolean;
  handleProviderSelect: (providerId: string) => void;
  handleModelSelect: (value: string) => void;
  handleModelCreate: (value: string) => void;
  handleRefreshModels: () => void;
};

const APPLE_PROVIDER_ID = "apple_intelligence";

export const usePostProcessProviderState = (): PostProcessProviderState => {
  const {
    settings,
    isUpdating,
    setPostProcessProvider,
    updatePostProcessBaseUrl,
    updatePostProcessApiKey,
    updatePostProcessModel,
    fetchPostProcessModels,
    postProcessModelOptions,
  } = useSettings();

  const { t } = useTranslation();
  const enabled = getActiveProfilePostProcessingEnabled(settings);

  // Settings are guaranteed to have providers after migration
  const providers = settings?.post_process_providers || [];

  const selectedProviderId = useMemo(() => {
    return settings?.post_process_provider_id || providers[0]?.id || "openai";
  }, [providers, settings?.post_process_provider_id]);

  const selectedProvider = useMemo(() => {
    return (
      providers.find((provider) => provider.id === selectedProviderId) ||
      (selectedProviderId.startsWith("cli_") ? undefined : providers[0])
    );
  }, [providers, selectedProviderId]);

  const isAppleProvider = selectedProvider?.id === APPLE_PROVIDER_ID;
  const [appleIntelligenceUnavailable, setAppleIntelligenceUnavailable] =
    useState(false);

  // Use settings directly as single source of truth
  const baseUrl = selectedProvider?.base_url ?? "";
  const model = settings?.post_process_models?.[selectedProviderId] ?? "";

  const providerOptions = useMemo<DropdownOption[]>(() => {
    return providers.map((provider) => ({
      value: provider.id,
      label: provider.id.startsWith("cli_") ? provider.label + " · " + t("settings.postProcessing.cli.experimental") : provider.label,
    }));
  }, [providers, t]);

  const handleProviderSelect = useCallback(
    async (providerId: string) => {
      // Clear error state on any selection attempt (allows dismissing the error)
      setAppleIntelligenceUnavailable(false);

      if (providerId === selectedProviderId) return;

      // Check Apple Intelligence availability before selecting
      if (providerId === APPLE_PROVIDER_ID) {
        const available = await commands.checkAppleIntelligenceAvailable();
        if (!available) {
          setAppleIntelligenceUnavailable(true);
          // Don't return - still set the provider so dropdown shows the selection
          // The backend gracefully handles unavailable Apple Intelligence
        }
      }

      try {
        await setPostProcessProvider(providerId);
      } catch (error) {
        setAppleIntelligenceUnavailable(false);
        toast.error(error instanceof Error ? error.message : String(error));
        return;
      }

      // Auto-fetch available models for the new provider so the model dropdown
      // reflects what's actually valid. Without this, a stale model value from
      // a previous provider/base_url can persist and silently 404 at runtime.
      // Skip when the provider isn't configured yet (no API key / empty base URL)
      // to avoid unnecessary backend errors.
      if (providerId !== APPLE_PROVIDER_ID && !providerId.startsWith("cli_")) {
        const provider = providers.find((p) => p.id === providerId);
        const hasBaseUrl = (provider?.base_url ?? "").trim() !== "";
        let hasApiKey = false;

        if (provider?.id !== "custom") {
          const storedKeyResult = await commands.llmHasStoredApiKey(
            "post_processing",
            providerId,
          );
          hasApiKey =
            storedKeyResult.status === "ok" && storedKeyResult.data === true;
        }

        if (provider?.id === "custom" ? hasBaseUrl : hasApiKey) {
          void fetchPostProcessModels(providerId);
        }
      }
    },
    [
      selectedProviderId,
      setPostProcessProvider,
      fetchPostProcessModels,
      providers,
      settings,
    ],
  );

  const handleBaseUrlChange = useCallback(
    async (value: string) => {
      if (!selectedProvider || selectedProvider.id !== "custom") {
        return;
      }
      const trimmed = value.trim();
      if (trimmed && trimmed !== baseUrl) {
        try {
          await updatePostProcessBaseUrl(selectedProvider.id, trimmed);
        } catch (error) {
          toast.error(String(error));
        }
      }
    },
    [selectedProvider, baseUrl, updatePostProcessBaseUrl],
  );

  const handleApiKeyChange = useCallback(
    async (value: string) => {
      const trimmed = value.trim();
      try {
        await updatePostProcessApiKey(selectedProviderId, trimmed);
      } catch (error) {
        toast.error(error instanceof Error ? error.message : String(error));
        // Lets the key field keep the draft.
        throw error;
      }
    },
    [selectedProviderId, updatePostProcessApiKey],
  );

  const saveModel = useCallback(
    async (value: string) => {
      try {
        await updatePostProcessModel(selectedProviderId, value);
      } catch (error) {
        toast.error(error instanceof Error ? error.message : String(error));
      }
    },
    [selectedProviderId, updatePostProcessModel],
  );

  const handleModelChange = useCallback(
    (value: string) => {
      const trimmed = value.trim();
      if (trimmed !== model) {
        void saveModel(trimmed);
      }
    },
    [model, saveModel],
  );

  const handleModelSelect = useCallback(
    (value: string) => {
      void saveModel(value.trim());
    },
    [saveModel],
  );

  const handleModelCreate = useCallback(
    (value: string) => {
      void saveModel(value);
    },
    [saveModel],
  );

  const handleRefreshModels = useCallback(() => {
    if (isAppleProvider || selectedProviderId.startsWith("cli_")) return;
    void fetchPostProcessModels(selectedProviderId);
  }, [fetchPostProcessModels, isAppleProvider, selectedProviderId]);

  const availableModelsRaw = useProviderModels(
    selectedProviderId, providers, postProcessModelOptions, fetchPostProcessModels,
  );

  const modelOptions = useMemo<ModelOption[]>(() => {
    const seen = new Set<string>();
    const options: ModelOption[] = [];

    const upsert = (value: string | null | undefined) => {
      const trimmed = value?.trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      options.push({ value: trimmed, label: trimmed });
    };

    // Add available models from API
    for (const candidate of availableModelsRaw) {
      upsert(candidate);
    }

    // Ensure current model is in the list
    upsert(model);

    return options;
  }, [availableModelsRaw, model]);

  const isBaseUrlUpdating = isUpdating(
    `post_process_base_url:${selectedProviderId}`,
  );
  const isApiKeyUpdating = isUpdating(
    `post_process_api_key:${selectedProviderId}`,
  );
  const isModelUpdating = isUpdating(
    `post_process_model:${selectedProviderId}`,
  );
  const isFetchingModels = isUpdating(
    `post_process_models_fetch:${selectedProviderId}`,
  );

  const isCustomProvider = selectedProvider?.id === "custom";

  // Fetching is triggered by provider changes or the explicit refresh button,
  // not merely by mounting this settings section.

  return {
    enabled,
    providerOptions,
    selectedProviderId,
    selectedProvider,
    isCustomProvider,
    isAppleProvider,
    appleIntelligenceUnavailable,
    baseUrl,
    handleBaseUrlChange,
    isBaseUrlUpdating,
    handleApiKeyChange,
    isApiKeyUpdating,
    model,
    handleModelChange,
    modelOptions,
    isModelUpdating,
    isFetchingModels,
    handleProviderSelect,
    handleModelSelect,
    handleModelCreate,
    handleRefreshModels,
  };
};
