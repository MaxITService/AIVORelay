import type { GpuDeviceOption } from "@/bindings";
import type { DropdownOption } from "../ui/Dropdown";

export interface WhisperOption extends DropdownOption {
  legacyValue?: string;
}

export function whisperGpuOption(device: GpuDeviceOption): WhisperOption {
  const vramLabel =
    device.total_vram_mb >= 1024
      ? `${(device.total_vram_mb / 1024).toFixed(1)} GB`
      : `${device.total_vram_mb} MB`;
  return {
    value: `gpu:${device.id}`,
    legacyValue: device.legacy_id ? `gpu:${device.legacy_id}` : undefined,
    label: `${device.name} (${vramLabel})`,
  };
}

export function displayedWhisperValue(
  options: WhisperOption[],
  current: string,
): string | null {
  const match = options.find(
    (option) => option.value === current || option.legacyValue === current,
  );
  return match?.value ?? options[0]?.value ?? null;
}
