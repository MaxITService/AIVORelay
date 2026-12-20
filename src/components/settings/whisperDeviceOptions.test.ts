import { describe, expect, it } from "bun:test";
import { displayedWhisperValue, whisperGpuOption } from "./whisperDeviceOptions";

const amdUuid = "11111111-2222-3333-4444-555555555555";
const amd = {
  id: `["vulkan","uuid","${amdUuid}"]`,
  legacy_id: '["vulkan","name","Vulkan1"]',
  device_uuid: amdUuid,
  pci_id: null,
  name: "AMD Radeon Graphics",
  total_vram_mb: 512,
};
const rtx = {
  id: '["vulkan","id","0000:01:00.0"]',
  legacy_id: null,
  device_uuid: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
  pci_id: "0000:01:00.0",
  name: "NVIDIA GeForce RTX 4080 SUPER",
  total_vram_mb: 16384,
};
const auto = { value: "auto", label: "Auto" };
const cpu = { value: "cpu", label: "CPU" };
const options = [auto, whisperGpuOption(rtx), whisperGpuOption(amd), cpu];

describe("displayedWhisperValue", () => {
  it("displays the AMD option for its old Vulkan name without offering the old key", () => {
    const saved = `gpu:${amd.legacy_id}`;
    expect(displayedWhisperValue(options, saved)).toBe(`gpu:${amd.id}`);
    expect(options.map((option) => option.value)).not.toContain(saved);
  });

  it("keeps the UUID selected when the Vulkan name and order change", () => {
    const renamed = { ...amd, legacy_id: '["vulkan","name","Vulkan0"]' };
    const reordered = [auto, whisperGpuOption(renamed), whisperGpuOption(rtx)];
    const saved = `gpu:${amd.id}`;
    expect(displayedWhisperValue(reordered, saved)).toBe(saved);
  });

  it("matches a PCI GPU only by its PCI key even when it reports a UUID", () => {
    const saved = `gpu:${rtx.id}`;
    const uuid = `gpu:["vulkan","uuid","${rtx.device_uuid}"]`;
    const oldName = 'gpu:["vulkan","name","Vulkan0"]';
    expect(displayedWhisperValue(options, saved)).toBe(saved);
    expect(displayedWhisperValue(options, uuid)).toBe("auto");
    expect(displayedWhisperValue(options, oldName)).toBe("auto");
  });

  it("falls back to Auto when the selected GPU is missing", () => {
    const remaining = [auto, whisperGpuOption(rtx), cpu];
    expect(displayedWhisperValue(remaining, `gpu:${amd.id}`)).toBe("auto");
    expect(displayedWhisperValue(remaining, `gpu:${amd.legacy_id}`)).toBe("auto");
  });

  it("preserves Auto, CPU and the existing fallback while options load", () => {
    expect(displayedWhisperValue(options, "auto")).toBe("auto");
    expect(displayedWhisperValue(options, "cpu")).toBe("cpu");
    expect(displayedWhisperValue([cpu], `gpu:${amd.id}`)).toBe("cpu");
    expect(displayedWhisperValue([], `gpu:${amd.id}`)).toBeNull();
  });
});
