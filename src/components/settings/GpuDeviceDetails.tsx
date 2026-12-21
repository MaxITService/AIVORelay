import { Check, Copy, Fingerprint, X } from "lucide-react";
import {
  type FC,
  type KeyboardEvent,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";

export interface GpuDeviceIdentityFields {
  id: string;
  legacy_id?: string | null;
  device_uuid?: string | null;
  pci_id?: string | null;
}

interface GpuDeviceDetailsProps {
  device: GpuDeviceIdentityFields;
}

type CopyState = { field: string; result: "copied" | "failed" } | null;

export const GpuDeviceDetails: FC<GpuDeviceDetailsProps> = ({ device }) => {
  const { t } = useTranslation();
  const buttonId = useId();
  const panelId = useId();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState<{ top: number; left: number } | null>(null);
  const [copyState, setCopyState] = useState<CopyState>(null);

  const fields = [
    { key: "deviceId", label: t("settings.advanced.acceleration.gpuDevice.deviceId"), value: device.id },
    ...(device.legacy_id
      ? [{ key: "legacyId", label: t("settings.advanced.acceleration.gpuDevice.legacyId"), value: device.legacy_id }]
      : []),
    ...(device.device_uuid
      ? [{ key: "uuid", label: t("settings.advanced.acceleration.gpuDevice.uuid"), value: device.device_uuid }]
      : []),
    ...(device.pci_id
      ? [{ key: "pciId", label: t("settings.advanced.acceleration.gpuDevice.pciId"), value: device.pci_id }]
      : []),
  ];

  useLayoutEffect(() => {
    if (!open || !buttonRef.current || !panelRef.current) return;

    const updatePosition = () => {
      const trigger = buttonRef.current?.getBoundingClientRect();
      const panel = panelRef.current?.getBoundingClientRect();
      if (!trigger || !panel) return;

      const edge = 8;
      const left = Math.max(
        edge,
        Math.min(trigger.right - panel.width, window.innerWidth - panel.width - edge),
      );
      const below = trigger.bottom + 6;
      const top =
        below + panel.height <= window.innerHeight - edge
          ? below
          : Math.max(edge, trigger.top - panel.height - 6);
      setPosition({ top, left });
    };

    updatePosition();
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [device.device_uuid, device.id, device.legacy_id, device.pci_id, open]);

  useEffect(() => {
    if (!open) return;

    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (buttonRef.current?.contains(target) || panelRef.current?.contains(target)) return;
      setOpen(false);
    };
    document.addEventListener("pointerdown", handlePointerDown);
    return () => document.removeEventListener("pointerdown", handlePointerDown);
  }, [open]);

  useEffect(() => {
    if (open) panelRef.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, [open]);

  const closeFromKeyboard = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    setOpen(false);
    buttonRef.current?.focus();
  };

  const copyValue = async (field: string, value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      setCopyState({ field, result: "copied" });
    } catch {
      setCopyState({ field, result: "failed" });
    }
  };

  return (
    <>
      <button
        id={buttonId}
        ref={buttonRef}
        type="button"
        className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded text-text/55 transition-colors hover:text-text focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60"
        aria-label={t("settings.advanced.acceleration.gpuDevice.showDetails")}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        onClick={() => setOpen((wasOpen) => !wasOpen)}
        onKeyDown={closeFromKeyboard}
      >
        <Fingerprint size={15} aria-hidden="true" />
      </button>
      {open &&
        createPortal(
          <div
            id={panelId}
            ref={panelRef}
            role="dialog"
            aria-labelledby={`${panelId}-title`}
            aria-describedby={`${panelId}-status`}
            onKeyDown={closeFromKeyboard}
            className="fixed z-[10000] max-h-[min(70vh,24rem)] w-[min(22rem,calc(100vw-16px))] overflow-y-auto rounded-lg border border-(--line,#3c3c3c) bg-(--raised,#252525)/98 p-3 text-text shadow-[0_12px_40px_rgba(0,0,0,0.5)] backdrop-blur-xl"
            style={
              position
                ? { top: position.top, left: position.left }
                : { top: 0, left: 0, visibility: "hidden" }
            }
          >
            <div className="mb-2 flex items-center justify-between gap-2">
              <h4 id={`${panelId}-title`} className="text-sm font-medium">
                {t("settings.advanced.acceleration.gpuDevice.identifiers")}
              </h4>
              <button
                type="button"
                className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded text-text/65 hover:bg-white/10 hover:text-text focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60"
                aria-label={t("settings.advanced.acceleration.gpuDevice.closeDetails")}
                onClick={() => {
                  setOpen(false);
                  buttonRef.current?.focus();
                }}
              >
                <X size={15} aria-hidden="true" />
              </button>
            </div>
            <div className="space-y-2">
              {fields.map((field) => {
                const copied = copyState?.field === field.key && copyState.result === "copied";
                return (
                  <div key={field.key} className="flex min-w-0 items-start gap-2">
                    <div className="min-w-0 flex-1">
                      <div className="text-xs text-text/60">{field.label}</div>
                      <code className="block break-all text-xs leading-relaxed text-text">
                        {field.value}
                      </code>
                    </div>
                    <button
                      type="button"
                      className="mt-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded text-text/65 hover:bg-white/10 hover:text-text focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60"
                      aria-label={t("settings.advanced.acceleration.gpuDevice.copy", { label: field.label })}
                      onClick={() => void copyValue(field.key, field.value)}
                    >
                      {copied ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
                    </button>
                  </div>
                );
              })}
            </div>
            <p id={`${panelId}-status`} className="sr-only" aria-live="polite">
              {copyState
                ? t(
                    copyState.result === "copied"
                      ? "settings.advanced.acceleration.gpuDevice.copied"
                      : "settings.advanced.acceleration.gpuDevice.copyFailed",
                    { label: fields.find((field) => field.key === copyState.field)?.label ?? "" },
                  )
                : ""}
            </p>
          </div>,
          document.body,
        )}
    </>
  );
};
