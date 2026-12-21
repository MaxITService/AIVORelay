import { t as uiText } from "i18next";
import React, { useEffect } from "react";
import { formatKeyCombination, type OSType } from "@/lib/utils/keyboard";
import { useKeyboardCapture } from "@/hooks/useKeyboardCapture";
import { holdBindingSuspension } from "@/lib/bindingSuspension";
import { Keycaps } from "./Keycaps";
import { ShortcutActions } from "./ShortcutActions";

interface HotkeyCaptureProps {
  value: string;
  defaultValue?: string;
  isCapturing: boolean;
  onStartCapture: () => void;
  onCaptured: (hotkey: string) => void | Promise<void>;
  onCancel: () => void | Promise<void>;
  onClear?: () => void;
  disabled?: boolean;
  osType: OSType;
  placeholder?: string;
}

export const HotkeyCapture: React.FC<HotkeyCaptureProps> = ({
  value,
  defaultValue = "",
  isCapturing,
  onStartCapture,
  onCaptured,
  onCancel,
  onClear,
  disabled = false,
  osType,
  placeholder = uiText("interfaceDefaults.notSet"),
}) => {
  const { containerRef, displayKeys } = useKeyboardCapture({
    isCapturing,
    osType,
    onCaptured,
    onCancel,
  });

  // Keys pressed while capturing must not also run the app's global shortcuts.
  useEffect(() => (isCapturing ? holdBindingSuspension() : undefined), [isCapturing]);

  const formattedValue = value
    ? formatKeyCombination(value, osType)
    : "";

  return (
    <div ref={containerRef} className="flex items-center space-x-1">
      {isCapturing ? (
        <div
          role="status"
          aria-live="polite"
          className="shortcut-field shortcut-field--recording select-none"
        >
          {displayKeys || uiText("uiText.Press_keys_80b97fb")}
        </div>
      ) : (
        <button
          type="button"
          className="shortcut-field select-none"
          onClick={onStartCapture}
          disabled={disabled}
        >
          {formattedValue ? <Keycaps combination={formattedValue} /> : placeholder}
        </button>
      )}
      <ShortcutActions
        value={value}
        defaultValue={defaultValue}
        osType={osType}
        disabled={disabled || isCapturing}
        onClear={onClear ?? (() => onCaptured(""))}
        onReset={() => onCaptured(defaultValue)}
      />
    </div>
  );
};
