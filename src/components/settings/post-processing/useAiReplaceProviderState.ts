import { useCallback, useMemo } from "react";
import { useSettings } from "../../../hooks/useSettings";
import { commands } from "@/bindings";
import type { PostProcessProvider } from "@/bindings";
import { sessionToast as toast } from "@/lib/sessionToast";
import type { DropdownOption } from "../../ui/Dropdown";
import {
  SAME_AS_POST_PROCESS_VALUE,
  useInheritedPostProcessStatus,
} from "./useInheritedPostProcessStatus";

export interface ModelOption {
  value: string;
  label: string;
}

type AiReplaceProviderState = {
  /** Whether "use same as post-processing" is selected */
  useSameAsPostProcess: boolean;
  inheritedPostProcessStatus: ReturnType<
    typeof useInheritedPostProcessStatus
  >;
  providerOptions: DropdownOption[];
  selectedProviderId: string;
  selectedProvider: PostProcessProvider | undefined;
  isCustomProvider: boolean;
  isAppleProvider: boolean;
  baseUrl: string;
  handleBaseUrlChange: (value: string) => Promise<void>;
  isBaseUrlUpdating: boolean;
  apiKey: string;
  handleApiKeyChange: (value: string) => void;
  isApiKeyUpdating: boolean;
  model: string;
  handleModelChange: (value: string) => void;
  modelOptions: ModelOption[];
  isModelUpdating: boolean;
  isFetchingModels: boolean;
  handleProviderSelect: (providerId: string | null) => void;
  handleModelSelect: (value: string) => void;
  handleModelCreate: (value: string) => void;
  handleRefreshModels: () => void;
};

const APPLE_PROVIDER_ID = "apple_intelligence";

export const useAiReplaceProviderState = (): AiReplaceProviderState => {
  const {
    settings,
    isUpdating,
    refreshSettings,
    postProcessModelOptions,
    fetchLlmModels,
    setAiReplaceProvider,
    updatePostProcessBaseUrl,
    updateAiReplaceApiKey,
    updateAiReplaceModel,
  } = useSettings();
  const inheritedPostProcessStatus = useInheritedPostProcessStatus();

  const providers = useMemo(
    () => settings?.post_process_providers?.filter((p) => !p.id.startsWith("cli_")) ?? [],
    [settings?.post_process_providers],
  );

  // If ai_replace_provider_id is null/undefined, use post-processing provider
  const useSameAsPostProcess = !settings?.ai_replace_provider_id;

  const effectiveProviderId = useMemo(() => {
    if (settings?.ai_replace_provider_id) {
      return settings.ai_replace_provider_id;
    }
    return settings?.post_process_provider_id || providers[0]?.id || "openai";
  }, [
    settings?.ai_replace_provider_id,
    settings?.post_process_provider_id,
    providers,
  ]);

  const selectedProvider = useMemo(() => {
    return (
      providers.find((provider) => provider.id === effectiveProviderId) ||
      (effectiveProviderId.startsWith("cli_") ? undefined : providers[0])
    );
  }, [providers, effectiveProviderId]);

  const isAppleProvider = selectedProvider?.id === APPLE_PROVIDER_ID;
  const isCustomProvider = selectedProvider?.id === "custom";

  // Use post-processing key only when "Same as Post-Processing" is selected.
  const baseUrl = selectedProvider?.base_url ?? "";
  const apiKey = useMemo(() => {
    if (useSameAsPostProcess) {
      return settings?.post_process_api_keys?.[effectiveProviderId] ?? "";
    }
    return settings?.ai_replace_api_keys?.[effectiveProviderId] ?? "";
  }, [
    useSameAsPostProcess,
    settings?.ai_replace_api_keys,
    settings?.post_process_api_keys,
    effectiveProviderId,
  ]);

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

  const model = useMemo(() => {
    if (useSameAsPostProcess) {
      return settings?.post_process_models?.[effectiveProviderId] ?? "";
    }

    const aiReplaceModel =
      settings?.ai_replace_models?.[effectiveProviderId] ?? "";
    if (aiReplaceModel) return aiReplaceModel;
    return settings?.post_process_models?.[effectiveProviderId] ?? "";
  }, [
    useSameAsPostProcess,
    settings?.ai_replace_models,
    settings?.post_process_models,
    effectiveProviderId,
  ]);

  // Include "Same as Post-Processing" option
  const providerOptions = useMemo<DropdownOption[]>(() => {
    const options: DropdownOption[] = [
      {
        value: SAME_AS_POST_PROCESS_VALUE,
        label: inheritedPostProcessStatus.label,
        className: inheritedPostProcessStatus.className,
      },
    ];
    providers.forEach((provider) => {
      options.push({
        value: provider.id,
        label: provider.label,
      });
    });
    return options;
  }, [inheritedPostProcessStatus, providers]);

  const handleProviderSelect = useCallback(
    async (providerId: string | null) => {
      // If "Same as Post-Processing" is selected, set to null
      const newProviderId =
        providerId === SAME_AS_POST_PROCESS_VALUE ? null : providerId;

      try {
        await setAiReplaceProvider(newProviderId);
      } catch (error) {
        console.error("Failed to set AI Replace provider:", error);
      }
    },
    [setAiReplaceProvider]
  );

  const handleApiKeyChange = useCallback(
    async (value: string) => {
      const trimmed = value.trim();
      try {
        await updateAiReplaceApiKey(effectiveProviderId, trimmed);
      } catch (error) {
        console.error("Failed to update AI Replace API key:", error);
      }
    },
    [effectiveProviderId, updateAiReplaceApiKey]
  );

  const handleModelChange = useCallback(
    async (value: string) => {
      const trimmed = value.trim();
      try {
        await updateAiReplaceModel(effectiveProviderId, trimmed);
      } catch (error) {
        console.error("Failed to update AI Replace model:", error);
      }
    },
    [effectiveProviderId, updateAiReplaceModel]
  );

  const handleModelSelect = useCallback(
    (value: string) => {
      void handleModelChange(value.trim());
    },
    [handleModelChange]
  );

  const handleModelCreate = useCallback(
    (value: string) => {
      void handleModelChange(value);
    },
    [handleModelChange]
  );

  const handleRefreshModels = useCallback(() => {
    if (isAppleProvider) return;
    void fetchLlmModels("ai_replace");
  }, [fetchLlmModels, isAppleProvider]);

  const availableModelsRaw =
    postProcessModelOptions[effectiveProviderId] || [];

  const modelOptions = useMemo<ModelOption[]>(() => {
    const seen = new Set<string>();
    const options: ModelOption[] = [];

    const upsert = (value: string | null | undefined) => {
      const trimmed = value?.trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      options.push({ value: trimmed, label: trimmed });
    };

    for (const candidate of availableModelsRaw) {
      upsert(candidate);
    }
    upsert(model);

    return options;
  }, [availableModelsRaw, model]);

  const isApiKeyUpdating = isUpdating(
    `ai_replace_api_key:${effectiveProviderId}`
  );
  const isBaseUrlUpdating = isUpdating(
    `post_process_base_url:${effectiveProviderId}`
  );
  const isModelUpdating = isUpdating(
    `ai_replace_model:${effectiveProviderId}`
  );
  const isFetchingModels = isUpdating(
    `llm_models_fetch:ai_replace:${effectiveProviderId}`
  );

  // For the dropdown, represent "same as post-processing" selection
  const selectedProviderId = useSameAsPostProcess
    ? SAME_AS_POST_PROCESS_VALUE
    : effectiveProviderId;

  return {
    useSameAsPostProcess,
    inheritedPostProcessStatus,
    providerOptions,
    selectedProviderId,
    selectedProvider,
    isCustomProvider,
    isAppleProvider,
    baseUrl,
    handleBaseUrlChange,
    isBaseUrlUpdating,
    apiKey,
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
