import React from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { Wind } from "lucide-react";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { SettingContainer } from "../ui/SettingContainer";
import { Dropdown } from "../ui/Dropdown";
import { useSettings } from "../../hooks/useSettings";
import { sessionToast as toast } from "@/lib/sessionToast";

interface MicrophoneNoiseCancellationProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const MicrophoneNoiseCancellation: React.FC<MicrophoneNoiseCancellationProps> =
  React.memo(({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { settings, getSetting, updateSetting, isUpdating } = useSettings();

    const enabled =
      (getSetting("microphone_noise_cancellation_enabled") ?? false) === true;
    const method = getSetting("microphone_noise_cancellation_method") ?? "rnnoise";
    const methodUpdating = isUpdating("microphone_noise_cancellation_method");
    const methodLabel = t("settings.sound.microphone.noiseCancellation.method");

    const [preparingModel, setPreparingModel] = React.useState(false);

    // A remembered DPDFNet-4 method may point at a deleted model file.
    const setEnabled = async (checked: boolean) => {
      if (checked && method === "dpdfnet4") {
        setPreparingModel(true);
        try {
          await invoke("prepare_microphone_dpdfnet4_model");
        } catch (error) {
          toast.error(t("settings.sound.microphone.noiseCancellation.enableError"), {
            description: error instanceof Error ? error.message : String(error),
          });
          return;
        } finally {
          setPreparingModel(false);
        }
      }
      void updateSetting("microphone_noise_cancellation_enabled", checked);
    };

    const selectMethod = async (value: string) => {
      if (value !== "rnnoise" && value !== "dpdfnet4") return;
      if (value === "rnnoise" && value === method) return;
      try {
        await updateSetting("microphone_noise_cancellation_method", value, {
          throwOnError: true,
        });
      } catch (error) {
        toast.error(t("settings.sound.microphone.noiseCancellation.methodError"), {
          description: error instanceof Error ? error.message : String(error),
        });
      }
    };

    return (
      <SettingContainer
        id="settings-microphone-noise-cancellation"
        title={
          <span className="inline-flex items-center gap-2">
            <Wind className="h-4 w-4 text-(--accent,#9b5de5)" />
            <span>
              {t(
                "settings.sound.microphone.noiseCancellation.title",
                "Noise Cancellation",
              )}
            </span>
          </span>
        }
        description={t(
          "settings.sound.microphone.noiseCancellation.description",
        )}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <div className="flex flex-wrap items-center gap-3">
          {enabled && (
            <Dropdown
              ariaLabel={methodLabel}
              options={[
                {
                  value: "rnnoise",
                  label: t("settings.sound.microphone.noiseCancellation.rnnoise"),
                },
                {
                  value: "dpdfnet4",
                  label: t("settings.sound.microphone.noiseCancellation.dpdfnet4"),
                },
              ]}
              selectedValue={method}
              onSelect={(value) => void selectMethod(value)}
              disabled={!settings || methodUpdating}
            />
          )}
          <ToggleSwitch
            ariaLabel={t("settings.sound.microphone.noiseCancellation.title")}
            checked={enabled}
            onChange={(checked) => void setEnabled(checked)}
            isUpdating={
              preparingModel || isUpdating("microphone_noise_cancellation_enabled")
            }
          />
        </div>
        {(methodUpdating || preparingModel) && (
          <p role="status" className="mt-1 text-xs text-(--ink-3,#b8b8b8)">
            {t("settings.sound.microphone.noiseCancellation.preparingMethod")}
          </p>
        )}
      </SettingContainer>
    );
  });

MicrophoneNoiseCancellation.displayName = "MicrophoneNoiseCancellation";
