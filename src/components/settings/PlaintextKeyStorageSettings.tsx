import React, { useEffect, useId, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, KeyRound, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "../ui/Button";
import { Input } from "../ui/Input";
import { ConfirmationModal } from "../ui/ConfirmationModal";
import { HoldToConfirmButton } from "../ui/HoldToConfirmButton";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import Badge from "../ui/Badge";
import { useSharedApiKeysStore } from "@/stores/sharedApiKeysStore";

interface PlaintextKeyStorageStatus {
  available: boolean;
  enabled: boolean;
  path: string | null;
  default_path: string | null;
  custom_location: boolean;
  missing: boolean;
  problem: string | null;
}

const prefix = "settings.advanced.portableStorage.plaintextKeys";

const normalizePhrase = (value: string) =>
  value.trim().replace(/\s+/g, " ").toLocaleLowerCase();

/** Portable-only opt-in that keeps API keys in a plaintext file in the Data folder. */
export const PlaintextKeyStorageSettings: React.FC = () => {
  const { t } = useTranslation();
  const [status, setStatus] = useState<PlaintextKeyStorageStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [wizardOpen, setWizardOpen] = useState(false);
  const [disableOpen, setDisableOpen] = useState(false);
  const [justEnabled, setJustEnabled] = useState(false);

  const mountedRef = useRef(true);

  const load = async () => {
    try {
      const value = await invoke<PlaintextKeyStorageStatus>(
        "get_plaintext_key_storage",
      );
      if (mountedRef.current) setStatus(value);
    } catch (reason) {
      if (mountedRef.current) setError(String(reason));
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    void load();
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const apply = async (enabled: boolean, folder: string | null = null) => {
    setBusy(true);
    setError(null);
    try {
      await invoke("set_plaintext_key_storage", { enabled, folder });
      setJustEnabled(enabled);
      setWizardOpen(false);
    } catch (reason) {
      setError(String(reason));
    } finally {
      await load();
      void useSharedApiKeysStore.getState().refresh();
      if (mountedRef.current) setBusy(false);
    }
  };

  if (!status?.available) {
    return error ? (
      <div className="space-y-2">
        <p role="alert" className="text-sm text-red-400">
          {error}
        </p>
        <Button
          variant="secondary"
          size="sm"
          onClick={() => {
            setError(null);
            void load();
          }}
        >
          {t("common.retry")}
        </Button>
      </div>
    ) : null;
  }

  return (
    <div
      className={`space-y-2 rounded-lg border px-3 py-2.5 text-xs ${
        status.enabled
          ? "border-red-500/40 bg-red-500/5"
          : "border-mid-gray/20 bg-mid-gray/5"
      }`}
    >
      <p className="flex items-center gap-1.5 font-medium text-text/85">
        <KeyRound className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        {t(`${prefix}.title`)}
        <Badge variant="warning" className="!px-2 !py-0.5">
          {t("settings.advanced.portableStorage.experimentalBadge")}
        </Badge>
      </p>
      {status.enabled ? (
        <>
          <p className="text-red-300/90">{t(`${prefix}.descriptionOn`)}</p>
          {status.path && (
            <div className="font-mono break-all text-mid-gray">{status.path}</div>
          )}
          {status.custom_location && (
            <p className="text-text/60">{t(`${prefix}.customLabel`)}</p>
          )}
          {status.missing && (
            <p role="alert" className="text-red-400">
              {t(`${prefix}.missing`)}
            </p>
          )}
          {status.problem && (
            <p className="font-mono break-all text-red-300/80">{status.problem}</p>
          )}
          {justEnabled && (
            <p className="text-amber-300">{t(`${prefix}.enabledNotice`)}</p>
          )}
          <Button
            variant="secondary"
            size="sm"
            disabled={busy}
            onClick={() => setDisableOpen(true)}
          >
            {t(`${prefix}.disable`)}
          </Button>
          <p className="text-mid-gray">{t(`${prefix}.changeLocationHint`)}</p>
        </>
      ) : (
        <>
          <p className="text-text/70">{t(`${prefix}.descriptionOff`)}</p>
          <Button
            variant="secondary"
            size="sm"
            disabled={busy}
            onClick={() => setWizardOpen(true)}
          >
            {t(`${prefix}.enable`)}
          </Button>
        </>
      )}
      {error && !wizardOpen && (
        <p role="alert" className="text-sm text-red-400">
          {error}
        </p>
      )}
      <PlaintextKeyWizard
        isOpen={wizardOpen}
        defaultPath={status.default_path ?? ""}
        busy={busy}
        error={error}
        onClose={() => {
          if (!busy) setWizardOpen(false);
        }}
        onConfirm={(folder) => void apply(true, folder)}
      />
      <ConfirmationModal
        isOpen={disableOpen}
        onClose={() => setDisableOpen(false)}
        onConfirm={() => void apply(false)}
        title={t(`${prefix}.disableTitle`)}
        message={t(`${prefix}.disableMessage`)}
        confirmText={t(`${prefix}.disableConfirm`)}
        cancelText={t(`${prefix}.cancel`)}
      />
    </div>
  );
};

interface PlaintextKeyWizardProps {
  isOpen: boolean;
  defaultPath: string;
  busy: boolean;
  error: string | null;
  onClose: () => void;
  /** `null` keeps the key file in the Data folder. */
  onConfirm: (folder: string | null) => void;
}

const FILE_NAME = "api-keys.json";

const joinPath = (folder: string) =>
  `${folder.replace(/[\\/]+$/, "")}\\${FILE_NAME}`;

const PlaintextKeyWizard: React.FC<PlaintextKeyWizardProps> = ({
  isOpen,
  defaultPath,
  busy,
  error,
  onClose,
  onConfirm,
}) => {
  const { t } = useTranslation();
  const titleId = useId();
  const inputId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  const [typed, setTyped] = useState("");
  const [useCustom, setUseCustom] = useState(false);
  const [folder, setFolder] = useState<string | null>(null);
  const phrase = t(`${prefix}.phrase`);
  const phraseMatches = normalizePhrase(typed) === normalizePhrase(phrase);

  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    if (!isOpen) return;
    setTyped("");
    setUseCustom(false);
    setFolder(null);
    const previousFocus =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const focusTimer = window.setTimeout(() => {
      dialogRef.current?.querySelector<HTMLInputElement>("input")?.focus();
    }, 0);
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCloseRef.current();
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

  const chooseFolder = async () => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: t(`${prefix}.folderDialogTitle`),
    });
    if (typeof selected === "string" && selected.trim().length > 0) {
      setFolder(selected);
    }
  };

  const locationReady = !useCustom || folder !== null;
  const path = useCustom && folder ? joinPath(folder) : defaultPath;

  const risks = [
    "riskPlaintext",
    "riskMalware",
    "riskThreatModel",
    "riskFreshStart",
  ] as const;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center"
      onClick={onClose}
    >
      <div className="absolute inset-0 bg-black/60 backdrop-blur-sm" />
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="relative z-10 mx-4 max-h-[90vh] w-full max-w-lg overflow-y-auto rounded-xl border-2 multi:border border-red-500/50 bg-gradient-to-br multi:bg-(--panel) from-red-500/10 to-red-600/5 shadow-2xl backdrop-blur-md multi:bg-none"
        onClick={(event) => event.stopPropagation()}
      >
        <button
          type="button"
          onClick={onClose}
          aria-label={t(`${prefix}.cancel`)}
          className="absolute top-3 right-3 rounded-md p-1 text-text/60 transition-colors hover:bg-mid-gray/20 hover:text-text"
        >
          <X className="h-5 w-5" />
        </button>
        <div className="space-y-4 p-6 text-sm">
          <div className="flex items-center gap-3">
            <div className="rounded-full bg-black/30 p-2 text-red-400">
              <AlertTriangle className="h-6 w-6" />
            </div>
            <div className="space-y-1">
              <h2 id={titleId} className="text-lg font-semibold text-red-300">
                {t(`${prefix}.wizardTitle`)}
              </h2>
              <Badge variant="warning" className="!px-2 !py-0.5">
                {t("settings.advanced.portableStorage.experimentalBadge")}
              </Badge>
            </div>
          </div>
          <div className="space-y-1">
            <p className="text-text/80">{t(`${prefix}.wizardIntro`)}</p>
            <div className="font-mono text-xs break-all text-mid-gray">
              {useCustom && !folder ? t(`${prefix}.noFolder`) : path}
            </div>
          </div>
          <div className="space-y-2 rounded-lg border border-mid-gray/20 bg-black/15 p-3">
            <div className="flex items-center justify-between gap-3 text-text/85">
              <span>{t(`${prefix}.customLocation`)}</span>
              <ToggleSwitch
                checked={useCustom}
                onChange={setUseCustom}
                disabled={busy}
                ariaLabel={t(`${prefix}.customLocation`)}
              />
            </div>
            {useCustom && (
              <>
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={busy}
                  onClick={() => void chooseFolder()}
                >
                  {t(`${prefix}.chooseFolder`)}
                </Button>
                <p className="text-xs text-mid-gray">{t(`${prefix}.customHint`)}</p>
              </>
            )}
          </div>
          <ul className="list-disc space-y-2 pl-5 text-text/80 leading-relaxed">
            {risks.map((key) => (
              <li key={key}>{t(`${prefix}.${key}`)}</li>
            ))}
          </ul>
          <div className="space-y-1.5">
            <label htmlFor={inputId} className="block text-text/85">
              {t(`${prefix}.typePrompt`)}{" "}
              <span className="font-semibold text-red-200 select-none">
                {phrase}
              </span>
            </label>
            <Input
              id={inputId}
              className="w-full"
              value={typed}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setTyped(event.target.value)}
              onPaste={(event) => event.preventDefault()}
              onDrop={(event) => event.preventDefault()}
            />
          </div>
          <div className="space-y-1.5">
            <HoldToConfirmButton
              label={t(`${prefix}.hold`)}
              holdingLabel={t(`${prefix}.holding`)}
              disabled={!phraseMatches || !locationReady || busy}
              onConfirm={() => onConfirm(useCustom ? folder : null)}
            />
            <p className="text-xs text-mid-gray">{t(`${prefix}.holdHint`)}</p>
          </div>
          {error && (
            <p role="alert" className="text-sm text-red-400">
              {error}
            </p>
          )}
          <div className="flex justify-end">
            <Button variant="ghost" onClick={onClose}>
              {t(`${prefix}.cancel`)}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
};
