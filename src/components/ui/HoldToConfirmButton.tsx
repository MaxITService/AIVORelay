import React, { useCallback, useEffect, useRef, useState } from "react";

interface HoldToConfirmButtonProps {
  label: string;
  holdingLabel: string;
  onConfirm: () => void;
  disabled?: boolean;
  durationMs?: number;
}

/** A button that fires only after being pressed and held (mouse, touch, Space or Enter). */
export const HoldToConfirmButton: React.FC<HoldToConfirmButtonProps> = ({
  label,
  holdingLabel,
  onConfirm,
  disabled = false,
  durationMs = 3000,
}) => {
  const [progress, setProgress] = useState(0);
  const frameRef = useRef<number | null>(null);
  const startRef = useRef<number | null>(null);
  const onConfirmRef = useRef(onConfirm);

  useEffect(() => {
    onConfirmRef.current = onConfirm;
  }, [onConfirm]);

  const cancel = useCallback(() => {
    if (frameRef.current !== null) cancelAnimationFrame(frameRef.current);
    frameRef.current = null;
    startRef.current = null;
    setProgress(0);
  }, []);

  const start = useCallback(() => {
    if (disabled || startRef.current !== null) return;
    startRef.current = performance.now();
    const tick = (now: number) => {
      if (startRef.current === null) return;
      const value = Math.min(1, (now - startRef.current) / durationMs);
      setProgress(value);
      if (value >= 1) {
        frameRef.current = null;
        startRef.current = null;
        setProgress(0);
        onConfirmRef.current();
        return;
      }
      frameRef.current = requestAnimationFrame(tick);
    };
    frameRef.current = requestAnimationFrame(tick);
  }, [disabled, durationMs]);

  useEffect(() => {
    if (disabled) cancel();
  }, [disabled, cancel]);

  useEffect(() => cancel, [cancel]);

  const holding = progress > 0;

  return (
    <button
      type="button"
      disabled={disabled}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        start();
      }}
      onPointerUp={cancel}
      onPointerCancel={cancel}
      onLostPointerCapture={cancel}
      onKeyDown={(event) => {
        if (event.key !== " " && event.key !== "Enter") return;
        event.preventDefault();
        if (!event.repeat) start();
      }}
      onKeyUp={(event) => {
        if (event.key === " " || event.key === "Enter") cancel();
      }}
      onBlur={cancel}
      onContextMenu={(event) => event.preventDefault()}
      className="relative w-full select-none overflow-hidden rounded-md border border-red-500/60 bg-red-500/10 px-4 py-2 text-sm font-semibold text-red-200 transition-colors hover:bg-red-500/20 focus:outline-none focus-visible:ring-2 focus-visible:ring-red-400/50 disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-red-500/10"
    >
      <span
        aria-hidden="true"
        className="absolute inset-y-0 left-0 bg-red-500/45"
        style={{ width: `${progress * 100}%` }}
      />
      <span className="relative" aria-live="polite">
        {holding ? holdingLabel : label}
      </span>
    </button>
  );
};
