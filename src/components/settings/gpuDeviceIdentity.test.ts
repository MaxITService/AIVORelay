import { describe, expect, test } from "bun:test";
import { gpuDeviceQualifier, type GpuIdentityCandidate } from "./gpuDeviceIdentity";

function device(
  overrides: Partial<GpuIdentityCandidate> = {},
): GpuIdentityCandidate {
  return {
    name: "NVIDIA GeForce RTX 4090",
    total_vram_mb: 24576,
    ...overrides,
  };
}

describe("GPU device qualifiers", () => {
  test("keeps single-card menu labels free of extra identifiers", () => {
    const gpu = device({ pci_id: "0000:01:00.0" });
    expect(gpuDeviceQualifier(gpu, [gpu])).toBeNull();
  });

  test("uses short PCI addresses to distinguish otherwise identical cards", () => {
    const first = device({ pci_id: "0000:01:00.0" });
    const second = device({ pci_id: "0000:02:00.0" });
    expect(gpuDeviceQualifier(first, [first, second])).toBe("PCI …01:00.0");
    expect(gpuDeviceQualifier(second, [first, second])).toBe("PCI …02:00.0");
  });

  test("falls back to a short distinguishing UUID fragment when PCI fragments collide", () => {
    const first = device({
      pci_id: "0000:01:00.0",
      device_uuid: "GPU-12345678-aaaa-bbbb-cccc-000000000001",
    });
    const second = device({
      pci_id: "0001:01:00.0",
      device_uuid: "GPU-12345678-aaaa-bbbb-cccc-000000000002",
    });
    expect(gpuDeviceQualifier(first, [first, second])).toBe(
      "UUID …00000001…",
    );
    expect(gpuDeviceQualifier(second, [first, second])).toBe(
      "UUID …00000002…",
    );
  });

  test("does not claim uniqueness when cards have no distinct PCI ID or UUID", () => {
    const first = device({ pci_id: "0000:01:00.0" });
    const second = device({ pci_id: "0001:01:00.0" });
    expect(gpuDeviceQualifier(first, [first, second])).toBeNull();
    expect(gpuDeviceQualifier(second, [first, second])).toBeNull();
  });

  test("does not treat case-only PCI differences as distinct devices", () => {
    const first = device({ pci_id: "0000:01:0A.0" });
    const second = device({ pci_id: "0000:01:0a.0" });
    expect(gpuDeviceQualifier(first, [first, second])).toBeNull();
  });

  test("does not present a device ID as a UUID", () => {
    const first = device({ id: "gpu-index-0", device_uuid: null });
    const second = device({ id: "gpu-index-1", device_uuid: null });
    expect(gpuDeviceQualifier(first, [first, second])).toBeNull();
  });
});
