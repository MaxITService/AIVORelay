export interface GpuIdentityCandidate {
  id?: string;
  name: string;
  total_vram_mb: number;
  device_uuid?: string | null;
  pci_id?: string | null;
}

function normalized(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

function shortPciId(value: string): string {
  const address = value.match(/^(?:[\da-f]{4}:)?([\da-f]{2}:[\da-f]{2}\.[0-7])$/i);
  if (address) return address[1];
  return value.length > 12 ? `…${value.slice(-12)}` : value;
}

function allDistinct(values: Array<string | null>): values is string[] {
  const present = values.filter(
    (value): value is string => value !== null && value.length > 0,
  );
  return (
    present.length === values.length &&
    new Set(present.map((value) => value.toLowerCase())).size === values.length
  );
}

function uniqueUuidPrefixes(values: string[]): string[] | null {
  const normalizedValues = values.map((value) => value.trim());
  if (!allDistinct(normalizedValues)) return null;

  const minLength = Math.min(...normalizedValues.map((value) => value.length));
  const maxLength = Math.max(...normalizedValues.map((value) => value.length));
  for (let length = Math.min(8, minLength); length <= maxLength; length += 1) {
    for (let offset = 0; offset + length <= minLength; offset += 1) {
      const fragments = normalizedValues.map((value) =>
        value.slice(offset, offset + length),
      );
      if (allDistinct(fragments)) {
        return fragments.map((fragment) => `…${fragment}…`);
      }
    }

    const prefixes = normalizedValues.map((value) => value.slice(0, length));
    if (allDistinct(prefixes)) {
      return prefixes.map((prefix, index) =>
        prefix.length < normalizedValues[index].length ? `${prefix}…` : prefix,
      );
    }
  }
  return null;
}

/** Returns a compact qualifier only when it distinguishes same-name, same-VRAM devices. */
export function gpuDeviceQualifier(
  device: GpuIdentityCandidate,
  devices: GpuIdentityCandidate[],
): string | null {
  const peers = devices.filter(
    (candidate) =>
      candidate.name === device.name &&
      candidate.total_vram_mb === device.total_vram_mb,
  );
  if (peers.length < 2) return null;

  const pciValues = peers.map((peer) => normalized(peer.pci_id));
  const shortPciValues = pciValues.map((value) =>
    value ? shortPciId(value) : null,
  );
  if (allDistinct(shortPciValues)) {
    const index = peers.indexOf(device);
    return `PCI …${shortPciValues[index]}`;
  }

  const uuidValues = peers.map((peer) => normalized(peer.device_uuid));
  if (allDistinct(uuidValues)) {
    const prefixes = uniqueUuidPrefixes(uuidValues);
    if (prefixes) return `UUID ${prefixes[peers.indexOf(device)]}`;
  }

  return null;
}
