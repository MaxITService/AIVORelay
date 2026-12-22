import { useTranslation } from "react-i18next";
import React, { useEffect, useId, useRef } from "react";
import { AlertTriangle, X } from "lucide-react";
import { Button } from "./Button";

interface ConfirmationModalProps {
  isOpen: boolean;
  onClose: () => void;
  onConfirm: () => void;
  title: string;
  message: React.ReactNode;
  confirmText: string;
  /** A second way to confirm, shown before the main one. */
  alternative?: { text: string; onConfirm: () => void };
  cancelText?: string;
  variant?: "warning" | "danger";
}

export const ConfirmationModal: React.FC<ConfirmationModalProps> = ({
  isOpen,
  onClose,
  onConfirm,
  title,
  message,
  confirmText,
  alternative,
  cancelText: cancelLabel,
  variant = "warning",
}) => {
  const { t } = useTranslation();
  const cancelText = cancelLabel ?? t("interfaceDefaults.cancel");
  const titleId = useId();
  const descriptionId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);

  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    if (!isOpen) return;
    const previousFocus =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const focusTimer = window.setTimeout(() => {
      dialogRef.current?.querySelector<HTMLButtonElement>("[data-cancel]")?.focus();
    }, 0);
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const buttons = Array.from(
        dialogRef.current?.querySelectorAll<HTMLButtonElement>(
          "button:not(:disabled)",
        ) ?? [],
      );
      if (buttons.length === 0) return;
      const first = buttons[0];
      const last = buttons[buttons.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.clearTimeout(focusTimer);
      window.removeEventListener("keydown", handleKeyDown);
      previousFocus?.focus();
    };
  }, [isOpen]);

  if (!isOpen) return null;

  const bgGradient =
    variant === "danger"
      ? "from-red-500/10 to-red-600/5"
      : "from-yellow-500/10 to-orange-500/5";
  const borderColor =
    variant === "danger" ? "border-red-500/50" : "border-yellow-500/50";
  const iconColor = variant === "danger" ? "text-red-400" : "text-yellow-400";
  const titleColor = variant === "danger" ? "text-red-300" : "text-yellow-300";
  const confirmVariant = variant === "danger" ? "danger" : "primary";

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center"
      onClick={onClose}
    >
      {/* Backdrop with blur */}
      <div className="absolute inset-0 bg-black/60 backdrop-blur-sm" />

      {/* Modal */}
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descriptionId}
        className={`
          relative z-10 w-full max-w-md mx-4
          bg-gradient-to-br ${bgGradient}
          border-2 ${borderColor}
          rounded-xl shadow-2xl
          backdrop-blur-md
          multi:border multi:bg-(--panel) multi:bg-none multi:backdrop-blur-none
          animate-in fade-in zoom-in-95 duration-200
        `}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Close button */}
        <button
          type="button"
          onClick={onClose}
          aria-label={cancelText}
          className="absolute top-3 right-3 p-1 rounded-md text-text/60 hover:text-text hover:bg-mid-gray/20 transition-colors"
        >
          <X className="w-5 h-5" />
        </button>

        {/* Content */}
        <div className="p-6">
          {/* Icon and Title */}
          <div className="flex items-center gap-3 mb-4">
            <div className={`p-2 rounded-full bg-black/30 ${iconColor}`}>
              <AlertTriangle className="w-6 h-6" />
            </div>
            <h2 id={titleId} className={`text-lg font-semibold ${titleColor}`}>
              {title}
            </h2>
          </div>

          {/* Message */}
          <p
            id={descriptionId}
            className="text-text/80 text-sm leading-relaxed mb-6"
          >
            {message}
          </p>

          {/* Actions */}
          <div className="flex flex-wrap gap-3 justify-end">
            <Button data-cancel variant="ghost" onClick={onClose}>
              {cancelText}
            </Button>
            {alternative && (
              <Button
                variant="secondary"
                onClick={() => {
                  alternative.onConfirm();
                  onClose();
                }}
              >
                {alternative.text}
              </Button>
            )}
            <Button
              variant={confirmVariant}
              onClick={() => {
                onConfirm();
                onClose();
              }}
            >
              {confirmText}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
};
