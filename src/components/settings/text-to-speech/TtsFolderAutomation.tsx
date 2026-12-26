import React from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertCircle, AlertTriangle, CheckCircle2, FolderOpen } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/Button";
import { Input } from "@/components/ui/Input";
import { SettingContainer } from "@/components/ui/SettingContainer";
import { SettingsGroup } from "@/components/ui/SettingsGroup";
import { ToggleSwitch } from "@/components/ui/ToggleSwitch";
import { Tooltip } from "@/components/ui/Tooltip";
import {
  AIVORELAY_TTS_GUIDE_URL,
  TTS_PROVIDER_OPTIONS,
} from "@/lib/tts/ttsProviderMetadata";
import { isTtsProviderUnavailable } from "@/lib/tts/ttsAvailability";
import { CommittedNumberInput } from "./CommittedNumberInput";
import { TtsHelpDisclosure } from "./TtsHelpDisclosure";

export type TtsFolderProviderNotReadyReason =
  | "unavailable"
  | "missingApiKey"
  | "localNotInstalled"
  | "localInstalling"
  | null;

type TtsFolderAutomationProps = {
  tts: any;
  savingField: string | null;
  updateTts: (patch: any, field: string) => Promise<void>;
  providerLabel?: string;
  providerNotReadyReason?: TtsFolderProviderNotReadyReason;
  onFixProvider?: (
    reason: Exclude<TtsFolderProviderNotReadyReason, null>,
  ) => void;
  unfinishedAudio?: boolean;
};

const ActionTooltip: React.FC<{
  content?: string | null;
  children: React.ReactNode;
}> = ({ content, children }) =>
  content ? <Tooltip content={content}>{children}</Tooltip> : children;

export const TtsFolderAutomation: React.FC<TtsFolderAutomationProps> = ({
  tts,
  savingField,
  updateTts,
  providerLabel,
  providerNotReadyReason,
  onFixProvider,
  unfinishedAudio = false,
}) => {
  const { t } = useTranslation();
  const enabled = Boolean(tts?.watch_folder_enabled ?? false);
  const providerUnavailable = isTtsProviderUnavailable(tts.provider);
  const resolvedProviderLabel =
    providerLabel ||
    TTS_PROVIDER_OPTIONS.find((option) => option.value === tts?.provider)
      ?.label ||
    String(tts?.provider ?? "");
  const effectiveNotReadyReason: TtsFolderProviderNotReadyReason =
    providerUnavailable ? "unavailable" : (providerNotReadyReason ?? null);
  const recursive = Boolean(tts?.watch_recursive ?? false);
  const inputDirectory = String(tts?.watch_input_directory ?? "");
  const outputDirectory = String(tts?.watch_output_directory ?? "");
  const foldersMissing = !inputDirectory || !outputDirectory;
  const enableToggleDisabled = providerUnavailable
    ? !enabled
    : foldersMissing;
  const settleDelayMs = Number(tts?.watch_settle_delay_ms ?? 1500);
  const diskReserveMb = Number(tts?.disk_reserve_mb ?? 512);

  const disabledReasonText = !enableToggleDisabled
    ? null
    : providerUnavailable && !enabled
      ? t("textToSpeech.folder.disabledProviderUnavailable", {
          provider: resolvedProviderLabel,
          defaultValue:
            "Automatic conversion cannot be enabled while {{provider}} is unavailable. Choose another provider first.",
        })
      : !inputDirectory && !outputDirectory
        ? t("textToSpeech.folder.disabledBothFoldersMissing", {
            defaultValue:
              "Select both an input folder and an output folder below to enable automatic conversion.",
          })
        : !inputDirectory
          ? t("textToSpeech.folder.disabledInputFolderMissing", {
              defaultValue:
                "Select an input folder below to enable automatic conversion.",
            })
          : t("textToSpeech.folder.disabledOutputFolderMissing", {
              defaultValue:
                "Select an output folder below to enable automatic conversion.",
            });

  const fixActionLabel =
    effectiveNotReadyReason === "unavailable"
      ? t("textToSpeech.folder.fixProviderAction", {
          defaultValue: "Choose provider",
        })
      : effectiveNotReadyReason === "missingApiKey"
        ? t("textToSpeech.folder.fixApiKeyAction", {
            defaultValue: "Configure API key",
          })
        : effectiveNotReadyReason === "localNotInstalled"
          ? t("textToSpeech.folder.fixLocalRuntimeAction", {
              defaultValue: "Install runtime",
            })
          : effectiveNotReadyReason === "localInstalling"
            ? t("textToSpeech.folder.viewLocalInstallAction", {
                defaultValue: "View progress",
              })
            : null;

  const activeWarningText = !enabled
    ? null
    : foldersMissing
      ? t("textToSpeech.folder.statusWarningMissingFolders", {
          defaultValue:
            "Automatic folder conversion is enabled, but both an input folder and an output folder must be selected for files to convert.",
        })
      : effectiveNotReadyReason === "unavailable"
        ? t("textToSpeech.folder.statusWarningProviderUnavailable", {
            folder: inputDirectory,
            provider: resolvedProviderLabel,
            defaultValue:
              "Watching {{folder}}, but {{provider}} is unavailable. Files dropped into this folder will fail until you switch to an available provider.",
          })
        : effectiveNotReadyReason === "missingApiKey"
          ? t("textToSpeech.folder.statusWarningMissingApiKey", {
              folder: inputDirectory,
              provider: resolvedProviderLabel,
              defaultValue:
                "Watching {{folder}}, but {{provider}} is missing an API key. Files dropped into this folder will fail until an API key is saved.",
            })
          : effectiveNotReadyReason === "localNotInstalled"
            ? t("textToSpeech.folder.statusWarningLocalNotInstalled", {
                folder: inputDirectory,
                provider: resolvedProviderLabel,
                defaultValue:
                  "Watching {{folder}}, but the local {{provider}} runtime is not installed yet. Files dropped into this folder will fail until installation is complete.",
              })
            : effectiveNotReadyReason === "localInstalling"
              ? t("textToSpeech.folder.statusWarningLocalInstalling", {
                  folder: inputDirectory,
                  provider: resolvedProviderLabel,
                  defaultValue:
                    "Watching {{folder}}, while the local {{provider}} runtime is still installing. Files dropped into this folder will fail until installation finishes.",
                })
              : null;

  const chooseDirectory = async (
    field: "watch_input_directory" | "watch_output_directory",
  ) => {
    const selected = await open({
      directory: true,
      multiple: false,
    });
    if (typeof selected === "string") {
      await updateTts({ [field]: selected }, field);
    }
  };

  return (
    <SettingsGroup
      id="tts-folder-automation"
      title={t("textToSpeech.folder.title")}
      description={t("textToSpeech.folder.description")}
      help={
        <TtsHelpDisclosure
          summary={t("textToSpeech.help.folderSummary")}
          items={[
            {
              term: t("textToSpeech.help.inputFolder"),
              description: t("textToSpeech.help.inputFolderDescription"),
            },
            {
              term: t("textToSpeech.help.settleDelay"),
              description: t("textToSpeech.help.settleDelayDescription"),
            },
            {
              term: t("textToSpeech.help.diskReserve"),
              description: t("textToSpeech.help.diskReserveDescription"),
            },
          ]}
          links={[
            {
              label: t("textToSpeech.help.aivoRelayGuide"),
              href: AIVORELAY_TTS_GUIDE_URL,
            },
          ]}
        />
      }
    >
      <div className="px-6 py-4">
        <div
          role="alert"
          className="flex items-start gap-3 rounded-lg border border-amber-400/60 bg-amber-400/15 px-4 py-3 text-amber-100"
        >
          <AlertTriangle
            className="mt-0.5 h-5 w-5 shrink-0 text-amber-300"
            aria-hidden="true"
          />
          <div>
            <p className="text-sm font-bold tracking-wide">
              {t("textToSpeech.folder.caution")}
            </p>
            <p className="mt-1 text-xs leading-relaxed text-amber-100/80">
              {t("textToSpeech.folder.cautionDescription")}
            </p>
          </div>
        </div>
      </div>

      <ToggleSwitch
        grouped
        checked={enabled}
        disabled={enableToggleDisabled}
        onChange={(nextEnabled) =>
          void updateTts(
            { watch_folder_enabled: nextEnabled },
            "watch_folder_enabled",
          )
        }
        isUpdating={savingField === "watch_folder_enabled"}
        label={t("textToSpeech.folder.enable")}
        description={
          providerUnavailable
            ? t("textToSpeech.edge.unavailable")
            : t("textToSpeech.folder.enableDescription")
        }
        descriptionMode="inline"
      />

      {!enabled && enableToggleDisabled && disabledReasonText && (
        <div className="px-6 py-3">
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-amber-400/35 bg-amber-400/10 px-3.5 py-2.5 text-xs leading-relaxed text-amber-100"
          >
            <div className="flex min-w-0 flex-1 items-start gap-2.5">
              <AlertCircle
                className="mt-0.5 h-4 w-4 shrink-0 text-amber-300"
                aria-hidden="true"
              />
              <span>{disabledReasonText}</span>
            </div>
            {providerUnavailable && onFixProvider && (
              <button
                type="button"
                onClick={() => onFixProvider("unavailable")}
                className="shrink-0 rounded-md border border-amber-300/40 bg-amber-300/15 px-2.5 py-1 text-xs font-semibold text-amber-100 transition-colors hover:bg-amber-300/25 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-300/60"
              >
                {t("textToSpeech.folder.fixProviderAction", {
                  defaultValue: "Choose provider",
                })}
              </button>
            )}
          </div>
        </div>
      )}

      {enabled && (
        <div className="px-6 py-3">
          {activeWarningText ? (
            <div
              role="alert"
              className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-amber-400/45 bg-amber-400/12 px-3.5 py-2.5 text-xs leading-relaxed text-amber-100"
            >
              <div className="flex min-w-0 flex-1 items-start gap-2.5">
                <AlertTriangle
                  className="mt-0.5 h-4 w-4 shrink-0 text-amber-300"
                  aria-hidden="true"
                />
                <span className="break-all">{activeWarningText}</span>
              </div>
              {!foldersMissing &&
                effectiveNotReadyReason &&
                fixActionLabel &&
                onFixProvider && (
                <button
                  type="button"
                  onClick={() => onFixProvider(effectiveNotReadyReason)}
                  className="shrink-0 rounded-md border border-amber-300/40 bg-amber-300/15 px-2.5 py-1 text-xs font-semibold text-amber-100 transition-colors hover:bg-amber-300/25 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-300/60"
                >
                  {fixActionLabel}
                </button>
              )}
            </div>
          ) : (
            <div
              role="status"
              className="flex items-start gap-2.5 rounded-lg border border-emerald-400/35 bg-emerald-400/10 px-3.5 py-2.5 text-xs leading-relaxed text-emerald-100"
            >
              <CheckCircle2
                className="mt-0.5 h-4 w-4 shrink-0 text-emerald-300"
                aria-hidden="true"
              />
              <span className="break-all">
                {t("textToSpeech.folder.statusWatching", {
                  folder: inputDirectory,
                  provider: resolvedProviderLabel,
                  defaultValue:
                    "Actively watching {{folder}} using {{provider}}.",
                })}
              </span>
            </div>
          )}
          {unfinishedAudio && (
            <div
              role="status"
              className="mt-2 flex items-start gap-2.5 rounded-lg border border-amber-400/35 bg-amber-400/10 px-3.5 py-2.5 text-xs leading-relaxed text-amber-100"
            >
              <AlertTriangle
                className="mt-0.5 h-4 w-4 shrink-0 text-amber-300"
                aria-hidden="true"
              />
              <span>{t("textToSpeech.restartWarning.watched")}</span>
            </div>
          )}
        </div>
      )}

      <ToggleSwitch
        grouped
        checked={recursive}
        disabled={enabled && providerUnavailable}
        onChange={(nextRecursive) =>
          void updateTts({ watch_recursive: nextRecursive }, "watch_recursive")
        }
        isUpdating={savingField === "watch_recursive"}
        label={t("textToSpeech.folder.recursive")}
        description={t("textToSpeech.folder.recursiveDescription")}
        descriptionMode="inline"
      />

      <SettingContainer
        grouped
        layout="stacked"
        title={t("textToSpeech.folder.input")}
        description={t("textToSpeech.folder.inputDescription")}
        descriptionMode="inline"
      >
        <div className="flex gap-2">
          <Input
            className="min-w-0 flex-1"
            value={inputDirectory}
            readOnly
            placeholder={t("textToSpeech.folder.noInput")}
          />
          <ActionTooltip
            content={
              savingField !== null
                ? t("textToSpeech.disabledWhileSaving")
                : null
            }
          >
            <Button
              variant="secondary"
              disabled={savingField !== null || (enabled && providerUnavailable)}
              onClick={() => void chooseDirectory("watch_input_directory")}
            >
              <FolderOpen className="mr-2 inline h-4 w-4" />
              {t("textToSpeech.folder.chooseInput")}
            </Button>
          </ActionTooltip>
        </div>
      </SettingContainer>

      <SettingContainer
        grouped
        layout="stacked"
        title={t("textToSpeech.folder.output")}
        description={t("textToSpeech.folder.outputDescription")}
        descriptionMode="inline"
      >
        <div className="flex gap-2">
          <Input
            className="min-w-0 flex-1"
            value={outputDirectory}
            readOnly
            placeholder={t("textToSpeech.folder.noOutput")}
          />
          <ActionTooltip
            content={
              savingField !== null
                ? t("textToSpeech.disabledWhileSaving")
                : null
            }
          >
            <Button
              variant="secondary"
              disabled={savingField !== null || (enabled && providerUnavailable)}
              onClick={() => void chooseDirectory("watch_output_directory")}
            >
              <FolderOpen className="mr-2 inline h-4 w-4" />
              {t("textToSpeech.folder.chooseOutput")}
            </Button>
          </ActionTooltip>
        </div>
      </SettingContainer>

      <SettingContainer
        grouped
        title={t("textToSpeech.folder.settleDelay")}
        description={t("textToSpeech.folder.settleDelayDescription")}
        descriptionMode="inline"
        disabled={!enabled}
      >
        <div className="flex items-center gap-2">
          <CommittedNumberInput
            className="w-28"
            min={100}
            max={60000}
            step={100}
            value={settleDelayMs}
            disabled={!enabled}
            onCommit={(watch_settle_delay_ms) =>
              void updateTts(
                { watch_settle_delay_ms },
                "watch_settle_delay_ms",
              )
            }
          />
          <span className="text-xs text-(--ink-4,#808080)">
            {t("textToSpeech.units.milliseconds")}
          </span>
        </div>
      </SettingContainer>

      <SettingContainer
        grouped
        title={t("textToSpeech.folder.diskReserve")}
        description={t("textToSpeech.folder.diskReserveDescription")}
        descriptionMode="inline"
        disabled={!enabled}
      >
        <div className="flex items-center gap-2">
          <CommittedNumberInput
            className="w-28"
            min={0}
            max={1048576}
            step={128}
            value={diskReserveMb}
            disabled={!enabled}
            onCommit={(disk_reserve_mb) =>
              void updateTts(
                { disk_reserve_mb },
                "disk_reserve_mb",
              )
            }
          />
          <span className="text-xs text-(--ink-4,#808080)">
            {t("textToSpeech.units.megabytes")}
          </span>
        </div>
      </SettingContainer>

      <div className="px-6 py-4 text-xs leading-relaxed text-(--ink-3,#a0a0a0)">
        {t("textToSpeech.folder.footer")}
      </div>
      <div className="px-6 py-4 text-xs leading-relaxed text-amber-200/80">
        {t("textToSpeech.folder.eventReliability")}
      </div>
    </SettingsGroup>
  );
};

export default TtsFolderAutomation;
