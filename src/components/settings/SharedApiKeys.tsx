import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, KeyRound, Pencil, Plus, RefreshCw, Trash2 } from "lucide-react";

import {
  commands,
  type KeyUse,
  type SharedApiKey,
  type SharedKeyProvider,
} from "@/bindings";
import { sessionToast as toast } from "@/lib/sessionToast";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";
import {
  findKeyInUse,
  findSharedKeyProvider,
  startSharedApiKeys,
  useSharedApiKeysStore,
} from "@/stores/sharedApiKeysStore";
import { ApiKeyEditor } from "./ApiKeyControls";
import { Button } from "../ui/Button";
import { ConfirmationModal } from "../ui/ConfirmationModal";
import { Dropdown } from "../ui/Dropdown";
import { Input } from "../ui/Input";

export const SAVED_API_KEYS_ANCHOR_ID = "settings-saved-api-keys";

export const openSavedApiKeys = () =>
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection("models"),
    targetId: SAVED_API_KEYS_ANCHOR_ID,
    block: "center",
  });

const KEY_NAME_MAX_LENGTH = 64;

export const keyLabelName = (label: { name: string; number: number }) =>
  label.name || `unnamed key ${label.number}`;

export const KeyIconButton: React.FC<{
  label: string; icon: typeof Pencil; disabled: boolean; onClick: () => void;
}> = ({ label, icon: Icon, disabled, onClick }) => (
  <button type="button" title={label} aria-label={label} disabled={disabled} onClick={onClick}
    className="cursor-pointer rounded-md p-1.5 text-text/60 transition-colors hover:bg-mid-gray/20 hover:text-text disabled:cursor-not-allowed disabled:opacity-40">
    <Icon className="h-3.5 w-3.5" aria-hidden="true" />
  </button>
);

/** Name input of a saved key: Enter saves, Escape cancels. */
export const KeyNameForm: React.FC<{
  label: { name: string; number: number };
  busy: boolean;
  onRename: (name: string) => Promise<boolean>;
  onClose: () => void;
}> = ({ label, busy, onRename, onClose }) => {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(label.name);
  useWebviewBusy(busy || draft !== label.name);
  return (
    <form
      className="flex min-w-0 flex-1 items-center gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        void onRename(draft).then((renamed) => renamed && onClose());
      }}
    >
      <Input
        autoFocus
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            onClose();
          }
        }}
        aria-label={t("settings.advanced.remoteStt.apiKey.name")}
        placeholder={`unnamed key ${label.number}`}
        autoComplete="off"
        maxLength={KEY_NAME_MAX_LENGTH}
        disabled={busy}
        className="min-w-0 flex-1"
      />
      <Button type="submit" variant="secondary" size="sm" disabled={busy}>
        {t("settings.advanced.remoteStt.apiKey.save")}
      </Button>
      <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onClose}>
        {t("settings.advanced.remoteStt.apiKey.cancel")}
      </Button>
    </form>
  );
};

/** The saved keys of all providers; loads them on first use. */
export function useSharedApiKeys() {
  useEffect(startSharedApiKeys, []);
  return useSharedApiKeysStore();
}

const unwrap = <T,>(result: { status: "ok"; data: T } | { status: "error"; error: string }) => {
  if (result.status === "error") throw new Error(result.error);
  return result.data;
};

/** Runs one change of the saved keys at a time and shows its error. */
function useKeyChange() {
  const refresh = useSharedApiKeysStore((state) => state.refresh);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const run = useCallback(async (action: () => Promise<unknown>) => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setBusy(true);
    try {
      await action();
      return true;
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
      return false;
    } finally {
      await refresh();
      busyRef.current = false;
      setBusy(false);
    }
  }, [refresh]);
  return { busy, run };
}

function useUseNames() {
  const { t } = useTranslation();
  return (uses: KeyUse[]) => uses.map((use) => t(`settings.apiKeys.uses.${use}`)).join(", ");
}

const NewKeyForm: React.FC<{
  inputId?: string;
  busy: boolean;
  /** Without a name field the key keeps the name it has. */
  withName: boolean;
  placeholder?: string;
  maxLength?: number;
  hint: string;
  autoFocus?: boolean;
  onSave: (apiKey: string, name: string | null) => Promise<boolean>;
  onCancel?: () => void;
}> = ({ inputId, busy, withName, placeholder, maxLength, hint, autoFocus, onSave, onCancel }) => {
  const { t } = useTranslation();
  const generatedId = React.useId();
  const id = inputId ?? generatedId;
  const [apiKey, setApiKey] = useState("");
  const [name, setName] = useState("");
  useWebviewBusy(busy || !!apiKey || !!name);
  useEffect(() => {
    if (autoFocus) document.getElementById(id)?.focus();
  }, [autoFocus, id]);
  return (
    <div className="space-y-2">
      {withName && (
        <Input value={name} onChange={(event) => setName(event.target.value)}
          aria-label={t("settings.advanced.remoteStt.apiKey.name")}
          placeholder={t("settings.advanced.remoteStt.apiKey.name")}
          autoComplete="off" maxLength={KEY_NAME_MAX_LENGTH} disabled={busy} className="w-full" />
      )}
      <ApiKeyEditor inputId={id} value={apiKey} onChange={setApiKey} loading={busy}
        placeholder={placeholder} maxLength={maxLength} hint={hint}
        showCancel={Boolean(onCancel)} onCancel={onCancel}
        onSave={() => void onSave(apiKey.trim(), name.trim() || null).then((saved) => {
          if (saved) { setApiKey(""); setName(""); }
        })} />
    </div>
  );
};

const DeleteKeyModal: React.FC<{
  provider: SharedKeyProvider | undefined;
  target: SharedApiKey | null;
  onClose: () => void;
  onConfirm: (key: SharedApiKey, withoutFallback: boolean) => void;
}> = ({ provider, target, onClose, onConfirm }) => {
  const { t } = useTranslation();
  const useNames = useUseNames();
  const used = Boolean(target?.uses.length);
  const hasOthers = (provider?.keys.length ?? 0) > 1;
  const message = !used ? "deleteUnused" : hasOthers ? "deleteUsed" : "deleteLast";
  return (
    <ConfirmationModal
      isOpen={target !== null}
      variant="danger"
      title={t("settings.advanced.remoteStt.apiKey.removeTitle")}
      message={target
        ? t(`settings.apiKeys.${message}`, {
            provider: provider?.title, name: keyLabelName(target), uses: useNames(target.uses),
          })
        : ""}
      confirmText={t("settings.advanced.remoteStt.apiKey.delete")}
      cancelText={t("common.cancel")}
      onClose={onClose}
      onConfirm={() => { if (target) onConfirm(target, false); }}
      alternative={target && used && hasOthers
        ? { text: t("settings.apiKeys.deleteWithoutFallback"), onConfirm: () => onConfirm(target, true) }
        : undefined}
    />
  );
};

/** Clickable text that opens the list of all saved keys. */
export const SavedApiKeysLink: React.FC<{ children?: React.ReactNode }> = ({ children }) => {
  const { t } = useTranslation();
  return (
    <button type="button"
      onClick={openSavedApiKeys}
      className="cursor-pointer text-left text-xs text-(--accent,#ff4d8d) underline-offset-2 hover:underline">
      {children ?? t("settings.apiKeys.openList")}
    </button>
  );
};

/**
 * Chooses which saved key of a provider one kind of work takes. The keys are
 * shared by the whole app, so a key entered anywhere is offered here too.
 */
export const ApiKeyPicker: React.FC<{
  providerId: string;
  keyUse: KeyUse;
  inputId?: string;
  placeholder?: string;
  maxLength?: number;
  disabled?: boolean;
  className?: string;
  /** Runs one change: lets a caller finish its own saving first and reload after it. */
  wrapChange?: (change: () => Promise<void>) => Promise<void>;
}> = ({ providerId, keyUse, inputId, placeholder, maxLength, disabled = false, className = "", wrapChange }) => {
  const { t } = useTranslation();
  const { providers, failed, refresh } = useSharedApiKeys();
  const { busy, run } = useKeyChange();
  const useNames = useUseNames();
  const [mode, setMode] = useState<"add" | "rename" | "replace" | null>(null);
  const [removing, setRemoving] = useState<SharedApiKey | null>(null);
  useEffect(() => { setMode(null); setRemoving(null); }, [providerId, keyUse]);

  const provider = findSharedKeyProvider(providers, providerId);
  if (!provider) {
    return failed && !providers ? (
      <div className={`flex items-center gap-2 text-xs text-amber-500 ${className}`}>
        <span>{t("settings.apiKeys.failed")}</span>
        <Button variant="ghost" size="sm" onClick={() => void refresh()}>{t("settings.apiKeys.retry")}</Button>
      </div>
    ) : null;
  }
  const current = findKeyInUse(provider, keyUse);
  const change = (action: () => Promise<unknown>) => run(async () => {
    const perform = async () => { await action(); };
    await (wrapChange ? wrapChange(perform) : perform());
  });
  const add = (apiKey: string, name: string | null) => change(async () =>
    unwrap(await commands.sharedApiKeyAdd(providerId, apiKey, name, keyUse)));
  const locked = disabled || busy;

  if (provider.keys.length === 0 || mode === "add") {
    return (
      <div className={className}>
        <NewKeyForm key="add" inputId={inputId} busy={locked} withName placeholder={placeholder}
          maxLength={maxLength} autoFocus={mode === "add"}
          hint={t("settings.apiKeys.addHint", { provider: provider.title })}
          onCancel={mode === "add" ? () => setMode(null) : undefined}
          onSave={async (apiKey, name) => {
            const saved = await add(apiKey, name);
            if (saved) setMode(null);
            return saved;
          }} />
      </div>
    );
  }

  const otherUses = current?.uses.filter((use) => use !== keyUse) ?? [];
  return (
    <div className={`space-y-2 ${className}`}>
      {mode === "rename" && current ? (
        <KeyNameForm label={current} busy={locked} onClose={() => setMode(null)}
          onRename={(name) => change(async () =>
            unwrap(await commands.sharedApiKeyRename(providerId, current.number, name.trim())))} />
      ) : (
        <div className="flex flex-wrap items-center gap-1.5">
          <Dropdown
            className="min-w-40 flex-1"
            ariaLabel={t("settings.apiKeys.choose", { provider: provider.title })}
            options={provider.keys.map((key) => ({ value: String(key.number), label: keyLabelName(key) }))}
            selectedValue={current ? String(current.number) : null}
            placeholder={t("settings.apiKeys.noneChosen")}
            disabled={locked || mode !== null}
            dropUp={false}
            onSelect={(value) => {
              const number = Number(value);
              if (number === current?.number) return;
              void change(async () =>
                unwrap(await commands.sharedApiKeySelect(providerId, number, keyUse)));
            }}
          />
          {current && (
            <>
              <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.rename")} icon={Pencil}
                disabled={locked || mode !== null} onClick={() => setMode("rename")} />
              <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.replace")} icon={RefreshCw}
                disabled={locked || mode !== null} onClick={() => setMode("replace")} />
              <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.delete")} icon={Trash2}
                disabled={locked || mode !== null} onClick={() => setRemoving(current)} />
            </>
          )}
          <Button variant="secondary" size="sm" disabled={locked || mode !== null}
            onClick={() => setMode("add")} className="inline-flex shrink-0 items-center gap-1.5">
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            {t("settings.apiKeys.add")}
          </Button>
        </div>
      )}
      {mode === "replace" && current && (
        <NewKeyForm key={`replace-${current.number}`} inputId={inputId} busy={locked} withName={false} autoFocus
          placeholder={placeholder} maxLength={maxLength}
          hint={otherUses.length > 0
            ? t("settings.apiKeys.replaceUsedHint", { uses: useNames(current.uses) })
            : t("settings.apiKeys.replaceHint")}
          onCancel={() => setMode(null)}
          onSave={async (apiKey) => {
            const saved = await change(async () =>
              unwrap(await commands.sharedApiKeyReplace(providerId, current.number, apiKey)));
            if (saved) setMode(null);
            return saved;
          }} />
      )}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-text/60">
        {otherUses.length > 0 && <span>{t("settings.apiKeys.alsoUsed", { uses: useNames(otherUses) })}</span>}
        <SavedApiKeysLink />
      </div>
      <DeleteKeyModal provider={provider} target={removing} onClose={() => setRemoving(null)}
        onConfirm={(key, withoutFallback) => void change(async () =>
          unwrap(await commands.sharedApiKeyDelete(providerId, key.number, withoutFallback)))} />
    </div>
  );
};

type CardEditing =
  | { kind: "add"; provider?: SharedKeyProvider }
  | { kind: "rename" | "replace"; providerId: string; number: number };

/** The list of every saved key: one place to add, rename, replace and delete them. */
export const SavedApiKeysCard: React.FC = () => {
  const { t } = useTranslation();
  const { providers, failed } = useSharedApiKeys();
  const { busy, run } = useKeyChange();
  const useNames = useUseNames();
  const [editing, setEditing] = useState<CardEditing | null>(null);
  const [removing, setRemoving] = useState<{ provider: SharedKeyProvider; key: SharedApiKey } | null>(null);
  const rows = providers?.flatMap((provider) => provider.keys.map((key) => ({ provider, key }))) ?? [];
  const adding = editing?.kind === "add" ? editing : null;
  const close = () => setEditing(null);

  return (
    <details className="group/keys glass-panel-subtle divide-y divide-(--line,#3d3d3d) rounded-xl border border-(--line,#3d3d3d) text-sm text-(--ink,#f5f5f5)">
      <summary id={SAVED_API_KEYS_ANCHOR_ID}
        className="flex cursor-pointer list-none items-center gap-2 rounded-xl px-4 py-2 font-medium hover:bg-mid-gray/10 [&::-webkit-details-marker]:hidden">
        <KeyRound className="h-4 w-4 shrink-0 text-text/60" aria-hidden="true" />
        {t("settings.apiKeys.title")}
        {providers && <span className="text-xs text-text/60">({rows.length})</span>}
        {failed && <span className="text-xs text-amber-500">{t("settings.apiKeys.failed")}</span>}
        <ChevronRight className="ms-auto h-4 w-4 shrink-0 group-open/keys:rotate-90" aria-hidden="true" />
      </summary>
      <div className="flex items-center gap-3 px-4 py-2">
        <p className="min-w-0 flex-1 text-xs text-(--ink-3,#a0a0a0)">{t("settings.apiKeys.description")}</p>
        {adding ? (
          !adding.provider && (
            <Button size="sm" variant="ghost" className="shrink-0" onClick={close}>{t("common.cancel")}</Button>
          )
        ) : (
          <Button size="sm" variant="secondary" disabled={busy || !providers || editing !== null}
            onClick={() => setEditing({ kind: "add" })} className="inline-flex shrink-0 items-center gap-1.5">
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            {t("settings.apiKeys.add")}
          </Button>
        )}
      </div>
      {adding && (
        <div className="space-y-3 px-4 py-3">
          <div className="flex flex-wrap items-center gap-2" role="group" aria-label={t("settings.apiKeys.chooseProvider")}>
            <span className="text-text/70">{t("settings.apiKeys.chooseProvider")}</span>
            {providers?.map((provider) => {
              const chosen = adding.provider?.id === provider.id;
              return (
                <button key={provider.id} type="button" disabled={busy} aria-pressed={chosen}
                  title={useNames(provider.uses)}
                  onClick={() => setEditing({ kind: "add", provider })}
                  className={`cursor-pointer rounded-full border px-3 py-1 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40 ${
                    chosen
                      ? "border-(--accent,#9b5de5) bg-(--accent,#9b5de5)/20 text-text"
                      : "border-mid-gray/40 text-text/70 hover:border-mid-gray hover:text-text"
                  }`}>
                  {provider.title}
                </button>
              );
            })}
          </div>
          {adding.provider && (
            <NewKeyForm key={adding.provider.id} busy={busy} withName autoFocus
              maxLength={adding.provider.id === "soniox" ? 256 : undefined}
              placeholder={t("settings.apiKeys.keyOf", { provider: adding.provider.title })}
              hint={t("settings.apiKeys.usableFor", { uses: useNames(adding.provider.uses) })}
              onCancel={close}
              onSave={async (apiKey, name) => {
                const providerId = adding.provider!.id;
                const saved = await run(async () =>
                  unwrap(await commands.sharedApiKeyAdd(providerId, apiKey, name, null)));
                if (saved) close();
                return saved;
              }} />
          )}
        </div>
      )}
      {rows.map(({ provider, key }) => {
        const active = editing && editing.kind !== "add" && editing.providerId === provider.id
          && editing.number === key.number ? editing.kind : null;
        const locked = busy || editing !== null;
        return (
          <div key={`${provider.id}:${key.number}`} className="space-y-2 px-4 py-2">
            <div className="flex items-center gap-2">
              <span className="shrink-0 rounded-full bg-mid-gray/20 px-2 py-0.5 text-xs text-text/70">{provider.title}</span>
              {active === "rename" ? (
                <KeyNameForm label={key} busy={busy} onClose={close}
                  onRename={(name) => run(async () =>
                    unwrap(await commands.sharedApiKeyRename(provider.id, key.number, name.trim())))} />
              ) : (
                <>
                  <div className="min-w-0 flex-1">
                    <p className="break-words">{keyLabelName(key)}</p>
                    <p className="text-xs text-(--ink-3,#a0a0a0)">
                      {key.uses.length > 0
                        ? t("settings.apiKeys.usedFor", { uses: useNames(key.uses) })
                        : t("settings.apiKeys.unused")}
                    </p>
                  </div>
                  <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.rename")} icon={Pencil} disabled={locked}
                    onClick={() => setEditing({ kind: "rename", providerId: provider.id, number: key.number })} />
                  <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.replace")} icon={RefreshCw} disabled={locked}
                    onClick={() => setEditing({ kind: "replace", providerId: provider.id, number: key.number })} />
                  <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.delete")} icon={Trash2} disabled={locked}
                    onClick={() => setRemoving({ provider, key })} />
                </>
              )}
            </div>
            {active === "replace" && (
              <NewKeyForm busy={busy} withName={false} autoFocus
                maxLength={provider.id === "soniox" ? 256 : undefined}
                placeholder={t("settings.apiKeys.keyOf", { provider: provider.title })}
                hint={key.uses.length > 1
                  ? t("settings.apiKeys.replaceUsedHint", { uses: useNames(key.uses) })
                  : t("settings.apiKeys.replaceHint")}
                onCancel={close}
                onSave={async (apiKey) => {
                  const saved = await run(async () =>
                    unwrap(await commands.sharedApiKeyReplace(provider.id, key.number, apiKey)));
                  if (saved) close();
                  return saved;
                }} />
            )}
          </div>
        );
      })}
      {providers && rows.length === 0 && !adding && (
        <p className="px-4 py-3 text-xs text-(--ink-3,#a0a0a0)">{t("settings.apiKeys.empty")}</p>
      )}
      <DeleteKeyModal provider={removing?.provider} target={removing?.key ?? null}
        onClose={() => setRemoving(null)}
        onConfirm={(key, withoutFallback) => {
          const providerId = removing!.provider.id;
          void run(async () => unwrap(await commands.sharedApiKeyDelete(providerId, key.number, withoutFallback)));
        }} />
    </details>
  );
};
