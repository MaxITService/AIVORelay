import { type FC, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSettings } from "../../hooks/useSettings";
import { commands } from "@/bindings";
import type {
  GpuDeviceOption,
  OrtAcceleratorSetting,
  WhisperAcceleratorSetting,
} from "@/bindings";
import { Dropdown, type DropdownOption } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { GpuDeviceDetails } from "./GpuDeviceDetails";
import {
  displayedWhisperValue,
  whisperGpuOption,
  type WhisperOption,
} from "./whisperDeviceOptions";

const ORT_LABELS: Record<OrtAcceleratorSetting, string> = {
  auto: "Auto",
  cpu: "CPU",
  cuda: "CUDA",
  directml: "DirectML",
  rocm: "ROCm",
};

interface AccelerationSelectorProps {
  descriptionMode?: "tooltip" | "inline";
  grouped?: boolean;
}

function encodeWhisperValue(
  accelerator: WhisperAcceleratorSetting,
  gpuDevice: string | null,
): string {
  if (accelerator === "cpu") return "cpu";
  if (accelerator === "gpu" && gpuDevice !== null) return `gpu:${gpuDevice}`;
  return "auto";
}

function decodeWhisperValue(value: string): {
  accelerator: WhisperAcceleratorSetting;
  gpuDevice: string | null;
} {
  if (value === "cpu") return { accelerator: "cpu", gpuDevice: null };
  if (value.startsWith("gpu:")) {
    return { accelerator: "gpu", gpuDevice: value.slice(4) };
  }
  return { accelerator: "auto", gpuDevice: null };
}

export const AccelerationSelector: FC<AccelerationSelectorProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const [whisperOptions, setWhisperOptions] = useState<WhisperOption[]>([]);
  const [gpuDevices, setGpuDevices] = useState<GpuDeviceOption[]>([]);
  const [ortOptions, setOrtOptions] = useState<DropdownOption[]>([]);

  useEffect(() => {
    commands.getAvailableAccelerators().then((available) => {
      const nextWhisperOptions: WhisperOption[] = [];
      if (available.whisper.includes("auto")) {
        nextWhisperOptions.push({
          value: "auto",
          label: t("settings.advanced.acceleration.gpuDevice.auto"),
        });
      }

      if (available.whisper.includes("gpu")) {
        setGpuDevices(available.gpu_devices);
        for (const device of available.gpu_devices) {
          nextWhisperOptions.push(
            whisperGpuOption(device, available.gpu_devices),
          );
        }
      } else {
        setGpuDevices([]);
      }

      if (available.whisper.includes("cpu")) {
        nextWhisperOptions.push({
          value: "cpu",
          label: "CPU",
        });
      }
      setWhisperOptions(nextWhisperOptions);

      const ortValues = available.ort.includes("auto")
        ? available.ort
        : ["auto", ...available.ort];
      setOrtOptions(
        ortValues.map((value) => ({
          value,
          label: ORT_LABELS[value as OrtAcceleratorSetting] ?? value,
        })),
      );
    });
  }, [t]);

  const currentAccelerator = getSetting("whisper_accelerator") ?? "auto";
  const currentGpuDevice = getSetting("whisper_gpu_device") ?? null;
  const currentWhisper = encodeWhisperValue(
    currentAccelerator as WhisperAcceleratorSetting,
    currentGpuDevice as string | null,
  );
  const displayedWhisper = displayedWhisperValue(whisperOptions, currentWhisper);
  const selectedGpuDetails =
    currentAccelerator === "gpu" &&
    currentGpuDevice !== null &&
    displayedWhisper?.startsWith("gpu:")
    ? gpuDevices.find((device) => `gpu:${device.id}` === displayedWhisper)
    : undefined;
  const currentOrt = getSetting("ort_accelerator") ?? "auto";

  const handleWhisperChange = async (value: string) => {
    const { accelerator, gpuDevice } = decodeWhisperValue(value);
    await updateSetting("whisper_gpu_device", gpuDevice);
    await updateSetting("whisper_accelerator", accelerator);
  };

  return (
    <>
      <SettingContainer
        id="settings-whisper-acceleration"
        title={
          <span className="inline-flex items-center gap-1.5">
            {t("settings.advanced.acceleration.whisper.title")}
            {selectedGpuDetails && <GpuDeviceDetails device={selectedGpuDetails} />}
          </span>
        }
        description={t("settings.advanced.acceleration.whisper.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
        layout="horizontal"
      >
        <Dropdown
          options={whisperOptions}
          selectedValue={displayedWhisper}
          onSelect={handleWhisperChange}
          disabled={
            isUpdating("whisper_accelerator") ||
            isUpdating("whisper_gpu_device")
          }
        />
      </SettingContainer>
      {ortOptions.length > 2 && (
        <SettingContainer
          id="settings-onnx-acceleration"
          title={t("settings.advanced.acceleration.ort.title")}
          description={t("settings.advanced.acceleration.ort.description")}
          descriptionMode={descriptionMode}
          grouped={grouped}
          layout="horizontal"
        >
          <Dropdown
            options={ortOptions}
            selectedValue={currentOrt}
            onSelect={(value) =>
              updateSetting("ort_accelerator", value as OrtAcceleratorSetting)
            }
            disabled={isUpdating("ort_accelerator")}
          />
        </SettingContainer>
      )}
    </>
  );
};
