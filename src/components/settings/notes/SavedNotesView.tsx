import React, { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import {
  ArrowLeft,
  Download,
  FileText,
  FolderOpen,
  HardDrive,
  Lock,
  RefreshCw,
  ShieldAlert,
  Trash2,
  X,
} from "lucide-react";
import { commands, type NoteFormat, type SavedNoteCopy } from "@/bindings";
import { formatDateTime } from "@/utils/dateFormat";
import { Alert } from "../../ui/Alert";
import { Button } from "../../ui/Button";
import { ConfirmationModal } from "../../ui/ConfirmationModal";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { getDeleteCopyMeta, groupSavedNoteCopies } from "./notesHelpers";

interface SavedNotesViewProps {
  copies: SavedNoteCopy[];
  storageEncrypted: boolean;
  defaultFolder: string | null;
  busy: boolean;
  statusMessage: string | null;
  errorMessage: string | null;
  onBack: () => void;
  onRefresh: () => Promise<void>;
  onStatus: (message: string | null) => void;
  onError: (message: string | null) => void;
  onBusyChange: (busy: boolean) => void;
}

export const SavedNotesView: React.FC<SavedNotesViewProps> = ({
  copies,
  storageEncrypted,
  defaultFolder,
  busy,
  statusMessage,
  errorMessage,
  onBack,
  onRefresh,
  onStatus,
  onError,
  onBusyChange,
}) => {
  const { t, i18n } = useTranslation();
  const [previewState, setPreviewState] = useState<{
    title: string;
    text: string;
  } | null>(null);
  const [copiedPreview, setCopiedPreview] = useState(false);
  const [exportingCopy, setExportingCopy] = useState<SavedNoteCopy | null>(null);
  const [exportFormat, setExportFormat] = useState<NoteFormat>("md");
  const [deletingCopy, setDeletingCopy] = useState<SavedNoteCopy | null>(null);

  const groups = useMemo(() => groupSavedNoteCopies(copies), [copies]);

  const runAction = async (work: () => Promise<void>) => {
    if (busy) return;
    onBusyChange(true);
    onError(null);
    onStatus(null);
    try {
      await work();
    } finally {
      onBusyChange(false);
    }
  };

  const handleOpenCopy = async (copy: SavedNoteCopy) => {
    await runAction(async () => {
      const result = await commands.readSavedNoteCopy(copy.id);
      if (result.status === "ok") {
        setCopiedPreview(false);
        setPreviewState({ title: copy.title, text: result.data });
      } else {
        onError(t("notes.errors.readFailed", { error: result.error }));
      }
    });
  };

  const handleImportToApp = async (copy: SavedNoteCopy) => {
    await runAction(async () => {
      const result = await commands.importSavedNoteCopyToApp(copy.id);
      if (result.status === "ok") {
        onStatus(t("notes.status.importedToApp"));
        await onRefresh();
      } else {
        onError(t("notes.errors.importFailed", { error: result.error }));
      }
    });
  };

  const handleConfirmExport = async () => {
    if (!exportingCopy) return;
    const targetCopy = exportingCopy;
    const format = exportFormat;
    setExportingCopy(null);

    const picked = await open({
      directory: true,
      multiple: false,
      defaultPath: defaultFolder ?? targetCopy.folder_path ?? undefined,
    });
    if (!picked || typeof picked !== "string") return;

    await runAction(async () => {
      const result = await commands.exportSavedNoteCopy(
        targetCopy.id,
        picked,
        format,
      );
      if (result.status === "ok") {
        onStatus(
          t("notes.status.exportedFile", { filename: result.data.file_name }),
        );
        await onRefresh();
      } else {
        onError(t("notes.errors.exportFailed", { error: result.error }));
      }
    });
  };

  const handleConfirmDelete = async () => {
    if (!deletingCopy) return;
    const targetCopy = deletingCopy;
    const meta = getDeleteCopyMeta(targetCopy);
    const forgetOnly = meta.mode === "removeLink";

    await runAction(async () => {
      const result = await commands.deleteSavedNoteCopy(
        targetCopy.id,
        forgetOnly,
      );
      if (result.status === "ok") {
        if (result.data.removed_link_only) {
          onStatus(t("notes.status.removedLink"));
        } else if (result.data.deleted_internal) {
          onStatus(t("notes.status.deletedInApp"));
        } else {
          onStatus(
            t("notes.status.deletedFile", {
              filename: result.data.file_name ?? targetCopy.title,
            }),
          );
        }
        await onRefresh();
      } else {
        onError(t("notes.errors.deleteFailed", { error: result.error }));
      }
    });
  };

  const handleCopyPreview = async () => {
    if (!previewState) return;
    try {
      await navigator.clipboard.writeText(previewState.text);
      setCopiedPreview(true);
      window.setTimeout(() => setCopiedPreview(false), 1800);
    } catch (error) {
      console.error("Failed to copy saved note preview:", error);
    }
  };

  const deleteMeta = deletingCopy ? getDeleteCopyMeta(deletingCopy) : null;

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold text-(--ink,#f5f5f5)">
            {t("notes.library.title")}
          </h2>
          <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
            {t("notes.library.subtitle")}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={busy}
            onClick={() => void onRefresh()}
            className="inline-flex items-center gap-1.5"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${busy ? "animate-spin" : ""}`} />
            {t("notes.actions.refresh")}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={onBack}
            className="inline-flex items-center gap-1.5"
          >
            <ArrowLeft className="w-3.5 h-3.5" />
            {t("notes.actions.backToEditor")}
          </Button>
        </div>
      </div>

      {!storageEncrypted && (
        <Alert variant="warning">
          {t("notes.storage.inAppUnencryptedWarning")}
        </Alert>
      )}

      <Alert variant="info">
        {t("notes.storage.externalUnencryptedWarning")}
      </Alert>

      {errorMessage && <Alert variant="error">{errorMessage}</Alert>}
      {statusMessage && <Alert variant="success">{statusMessage}</Alert>}

      {groups.length === 0 ? (
        <SettingsGroup>
          <div className="p-6 text-center text-sm text-(--ink-3,#a0a0a0)">
            {t("notes.library.empty")}
          </div>
        </SettingsGroup>
      ) : (
        <div className="space-y-4">
          {groups.map((group) => (
            <SettingsGroup key={group.noteId}>
              <div className="p-4 space-y-3">
                <div className="flex flex-wrap items-baseline justify-between gap-2">
                  <h3 className="text-sm font-semibold text-(--ink,#f5f5f5) break-words">
                    {group.title}
                  </h3>
                  <span className="text-xs text-(--ink-4,#888888) shrink-0">
                    {formatDateTime(
                      String(Math.floor(group.createdAtMs / 1000)),
                      i18n.language,
                    )}
                  </span>
                </div>

                <div className="divide-y divide-white/[0.06]">
                  {group.copies.map((copy) => {
                    const meta = getDeleteCopyMeta(copy);
                    return (
                      <div
                        key={copy.id}
                        className="py-3 first:pt-1 last:pb-0 space-y-2"
                      >
                        <div className="flex flex-wrap items-center gap-2 text-xs">
                          <span className="inline-flex items-center gap-1.5 font-semibold text-(--accent-soft,#ff6ea3)">
                            {copy.is_internal ? (
                              storageEncrypted ? (
                                <Lock className="w-3.5 h-3.5" />
                              ) : (
                                <ShieldAlert className="w-3.5 h-3.5 text-yellow-400" />
                              )
                            ) : (
                              <HardDrive className="w-3.5 h-3.5" />
                            )}
                            {copy.is_internal
                              ? t("notes.library.locationInApp")
                              : t("notes.library.locationOnDisk")}
                          </span>
                          {!copy.is_internal && (
                            <span className="px-1.5 py-0.5 rounded bg-white/[0.06] text-[11px] uppercase text-(--ink-2,#c4c4c4)">
                              .{copy.format}
                            </span>
                          )}
                        </div>

                        {!copy.is_internal && copy.file_path && (
                          <p className="text-xs text-(--ink-3,#b8b8b8) break-all font-mono">
                            {copy.file_path}
                          </p>
                        )}

                        {copy.unavailable && !copy.is_internal && (
                          <p className="text-xs text-yellow-400">
                            {t("notes.library.fileUnavailable")}
                          </p>
                        )}

                        {copy.unreadable_error && (
                          <p className="text-xs text-red-400">
                            {t("notes.library.unreadableInternal", {
                              error: copy.unreadable_error,
                            })}
                          </p>
                        )}

                        <div className="flex flex-wrap items-center gap-2 pt-1">
                          {!copy.unavailable && (
                            <>
                              <Button
                                type="button"
                                variant="secondary"
                                size="sm"
                                disabled={busy}
                                onClick={() => void handleOpenCopy(copy)}
                                className="inline-flex items-center gap-1.5"
                              >
                                <FileText className="w-3.5 h-3.5" />
                                {t("notes.actions.open")}
                              </Button>
                              <Button
                                type="button"
                                variant="secondary"
                                size="sm"
                                disabled={busy}
                                onClick={() => {
                                  setExportFormat(copy.format);
                                  setExportingCopy(copy);
                                }}
                                className="inline-flex items-center gap-1.5"
                              >
                                <FolderOpen className="w-3.5 h-3.5" />
                                {t("notes.actions.export")}
                              </Button>
                              {!copy.is_internal && !group.hasInternalCopy && (
                                <Button
                                  type="button"
                                  variant="secondary"
                                  size="sm"
                                  disabled={busy}
                                  onClick={() => void handleImportToApp(copy)}
                                  className="inline-flex items-center gap-1.5"
                                >
                                  <Download className="w-3.5 h-3.5" />
                                  {t("notes.actions.saveInApp")}
                                </Button>
                              )}
                            </>
                          )}
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            disabled={busy}
                            onClick={() => setDeletingCopy(copy)}
                            className="inline-flex items-center gap-1.5 text-red-400 hover:text-red-300"
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                            {meta.mode === "removeLink"
                              ? t("notes.actions.removeLink")
                              : meta.mode === "deleteInternal"
                                ? t("notes.actions.deleteInApp")
                                : t("notes.actions.deleteFile")}
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </SettingsGroup>
          ))}
        </div>
      )}

      {previewState && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4"
          onClick={() => setPreviewState(null)}
        >
          <div className="absolute inset-0 bg-black/60 backdrop-blur-sm" />
          <div
            role="dialog"
            aria-modal="true"
            className="relative z-10 w-full max-w-2xl max-h-[80vh] flex flex-col rounded-xl border border-white/15 bg-(--panel,#18181b) shadow-2xl"
            onClick={(event) => event.stopPropagation()}
          >
            <div className="flex items-center justify-between gap-3 px-5 py-4 border-b border-white/10">
              <h3 className="text-base font-semibold text-(--ink,#f5f5f5) truncate">
                {previewState.title || t("notes.library.previewTitle")}
              </h3>
              <button
                type="button"
                onClick={() => setPreviewState(null)}
                aria-label={t("notes.actions.close")}
                className="p-1 rounded-md text-(--ink-3,#a0a0a0) hover:text-white hover:bg-white/10"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="p-5 overflow-y-auto flex-1">
              <pre className="whitespace-pre-wrap break-words font-sans text-sm leading-relaxed text-(--ink,#e5e5e5) select-text">
                {previewState.text}
              </pre>
            </div>
            <div className="flex items-center justify-end gap-2 px-5 py-3 border-t border-white/10">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                onClick={() => void handleCopyPreview()}
              >
                {copiedPreview
                  ? t("notes.actions.copied")
                  : t("notes.actions.copyText")}
              </Button>
              <Button
                type="button"
                variant="primary"
                size="sm"
                onClick={() => setPreviewState(null)}
              >
                {t("notes.actions.close")}
              </Button>
            </div>
          </div>
        </div>
      )}

      {exportingCopy && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center p-4"
          onClick={() => setExportingCopy(null)}
        >
          <div className="absolute inset-0 bg-black/60 backdrop-blur-sm" />
          <div
            role="dialog"
            aria-modal="true"
            className="relative z-10 w-full max-w-md rounded-xl border border-white/15 bg-(--panel,#18181b) p-6 shadow-2xl space-y-4"
            onClick={(event) => event.stopPropagation()}
          >
            <h3 className="text-base font-semibold text-(--ink,#f5f5f5)">
              {t("notes.library.exportModal.title")}
            </h3>
            <p className="text-xs leading-relaxed text-(--ink-3,#b8b8b8)">
              {t("notes.library.exportModal.description")}
            </p>
            <div className="space-y-2">
              {(["md", "txt"] as const).map((fmt) => (
                <label
                  key={fmt}
                  className={`flex items-center gap-3 p-3 rounded-lg border cursor-pointer transition-colors ${
                    exportFormat === fmt
                      ? "border-(--accent,#ff4d8d)/70 bg-(--accent,#ff4d8d)/10 text-(--ink,#f5f5f5)"
                      : "border-white/10 bg-white/[0.02] text-(--ink-2,#c4c4c4) hover:border-white/20"
                  }`}
                >
                  <input
                    type="radio"
                    name="note-export-format"
                    checked={exportFormat === fmt}
                    onChange={() => setExportFormat(fmt)}
                    className="accent-(--accent,#ff4d8d)"
                  />
                  <span className="text-sm font-medium">
                    {fmt === "md"
                      ? t("notes.storage.formatMd")
                      : t("notes.storage.formatTxt")}
                  </span>
                </label>
              ))}
            </div>
            <div className="flex justify-end gap-2 pt-2">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => setExportingCopy(null)}
              >
                {t("notes.library.exportModal.cancel")}
              </Button>
              <Button
                type="button"
                variant="primary"
                size="sm"
                onClick={() => void handleConfirmExport()}
              >
                {t("notes.library.exportModal.confirm")}
              </Button>
            </div>
          </div>
        </div>
      )}

      <ConfirmationModal
        isOpen={Boolean(deletingCopy && deleteMeta)}
        onClose={() => setDeletingCopy(null)}
        onConfirm={() => void handleConfirmDelete()}
        variant="danger"
        title={
          deleteMeta?.mode === "removeLink"
            ? t("notes.library.deleteModal.titleRemoveLink")
            : deleteMeta?.mode === "deleteInternal"
              ? t("notes.library.deleteModal.titleInternal")
              : t("notes.library.deleteModal.titleFile")
        }
        message={
          deleteMeta ? (
            <span className="space-y-2 block">
              <span className="block font-mono text-xs text-(--ink,#f5f5f5) break-all">
                {deleteMeta.targetLabel}
              </span>
              <span className="block">
                {deleteMeta.mode === "removeLink"
                  ? t("notes.library.deleteModal.messageRemoveLink")
                  : deleteMeta.mode === "deleteInternal"
                    ? t("notes.library.deleteModal.messageInternal")
                    : t("notes.library.deleteModal.messageFile")}
              </span>
            </span>
          ) : (
            ""
          )
        }
        confirmText={
          deleteMeta?.mode === "removeLink"
            ? t("notes.library.deleteModal.confirmRemoveLink")
            : t("notes.library.deleteModal.confirmDelete")
        }
        cancelText={t("notes.library.deleteModal.cancel")}
      />
    </div>
  );
};
