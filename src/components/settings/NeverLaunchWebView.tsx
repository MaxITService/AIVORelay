import React, { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { relaunch } from "@tauri-apps/plugin-process";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { AlertTriangle, RefreshCw } from "lucide-react";
import { ExperimentalTag } from "../ui/ExperimentalTag";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";
import { navigateToSettingsAnchor } from "../../lib/anchorNavigation";
import { useNavigationStore } from "../../stores/navigationStore";

const openInterfaceSettings = (targetId: string, expandId?: string) => {
  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection("userInterface"),
    targetId,
    readyId: expandId,
    expandId,
    updateHash: false,
  });
};

export const NeverLaunchWebView: React.FC = React.memo(() => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const [isRestarting, setIsRestarting] = useState(false);
  const [restartError, setRestartError] = useState<string | null>(null);
  const enabled = getSetting("never_launch_webview") ?? false;
  const showInTray = getSetting("show_speech_only_mode_in_tray") ?? false;

  const restartDisabled = isRestarting || isUpdating("never_launch_webview") ||
    isUpdating("recording_overlay_enabled") || isUpdating("show_tray_icon") ||
    isUpdating("unload_webview_on_close") || isUpdating("low_memory_overlay_enabled") ||
    isUpdating("show_speech_only_mode_in_tray") || isUpdating("low_memory_overlay_in_normal_mode");
  const isWindows = getOsType() === "windows";
  const unloadOnClose = getSetting("unload_webview_on_close") ?? false;
  const [unloadsNow, setUnloadsNow] = useState<boolean | null>(null);

  const lightweightOnly = enabled || unloadOnClose || unloadsNow === true;
  const visibilityKey = enabled ? "low_memory_overlay_enabled" : "recording_overlay_enabled";
  const visible = getSetting(visibilityKey) ?? true;
  const lightweight = getSetting("low_memory_overlay_in_normal_mode") ?? false;
  const trayVisible = getSetting("show_tray_icon") ?? true;
  const indicator = visible
    ? (lightweightOnly || lightweight ? "lightweight" : "standard")
    : (trayVisible ? "tray" : null);

  const selectIndicator = async (choice: "standard" | "lightweight" | "tray") => {
    setRestartError(null);
    try {
      // Prepare the selected indicator before changing visibility.
      if (choice === "tray" && !trayVisible) {
        await updateSetting("show_tray_icon", true, { throwOnError: true });
      }
      if (!lightweightOnly && choice !== "tray" && lightweight !== (choice === "lightweight")) {
        await updateSetting("low_memory_overlay_in_normal_mode", choice === "lightweight", {
          throwOnError: true,
        });
      }
      if (visible !== (choice !== "tray")) {
        await updateSetting(visibilityKey, choice !== "tray", { throwOnError: true });
      }
    } catch (error) {
      setRestartError(error instanceof Error ? error.message : String(error));
    }
  };

  useEffect(() => {
    if (!isWindows) return;
    invoke<boolean>("is_webview_unloaded_on_close")
      .then(setUnloadsNow)
      .catch((error) => console.error("Failed to read the interface mode:", error));
  }, [isWindows]);

  const changeMode = async (key: "never_launch_webview" | "unload_webview_on_close", nextEnabled: boolean) => {
    setRestartError(null);
    try {
      await updateSetting(key, nextEnabled, {
        throwOnError: true,
      });
    } catch (error) {
      setRestartError(error instanceof Error ? error.message : String(error));
    }
  };

  const restartApp = async () => {
    setIsRestarting(true);
    setRestartError(null);
    try {
      await relaunch();
    } catch (error) {
      setRestartError(error instanceof Error ? error.message : String(error));
      setIsRestarting(false);
    }
  };

  return (
    <div className="wrap-anywhere">
      {isWindows && (
        <fieldset
          id="memory-lightweight-overlay"
          className="mx-6 my-4 min-w-0"
          disabled={restartDisabled}
        >
          <legend id={enabled ? "low-memory-overlay-enabled" : undefined} className="text-sm font-medium">
            {t("settings.advanced.neverLaunchWebview.lightOverlay")}
          </legend>
          <div className="mt-2 flex flex-wrap gap-x-5 gap-y-2 text-sm">
            {(["standard", "lightweight", "tray"] as const).map((choice) => {
              const unavailable = choice === "standard" && lightweightOnly;
              return (
                <label key={choice} className={`inline-flex items-center gap-2 ${unavailable ? "cursor-not-allowed opacity-50" : "cursor-pointer"}`}>
                  <input
                    type="radio"
                    name="memory-recording-indicator"
                    className="accent-primary multi:accent-(--accent)"
                    value={choice}
                    checked={indicator === choice}
                    disabled={unavailable}
                    onChange={() => void selectIndicator(choice)}
                  />
                  {t(`settings.advanced.neverLaunchWebview.indicator.${choice}`)}
                </label>
              );
            })}
          </div>
          <div className="mt-2 text-xs text-text/70">
            {t(lightweightOnly
              ? "settings.advanced.neverLaunchWebview.lightOverlayAutomatic"
              : "settings.advanced.neverLaunchWebview.lightOverlayDescription")}
            <button
              type="button"
              className="ml-1 text-xs font-medium text-primary underline underline-offset-2 hover:text-primary/80 multi:text-(--accent)"
              onClick={() => openInterfaceSettings("low-memory-overlay-design", "recording-overlay-settings")}
            >
              {t("settings.advanced.neverLaunchWebview.overlayDesignLink")}
            </button>
          </div>
        </fieldset>
      )}

      {isWindows && (
        <ToggleSwitch
          id="unload-webview-on-close"
          // Dictation-only startup takes precedence without clearing the preference.
          checked={unloadOnClose}
          onChange={(value) => void changeMode("unload_webview_on_close", value)}
          isUpdating={isUpdating("unload_webview_on_close")}
          disabled={isRestarting || enabled}
          label={t("settings.advanced.neverLaunchWebview.unloadOnClose")}
          labelSuffix={<ExperimentalTag />}
          description={
            <>
              {t("settings.advanced.neverLaunchWebview.unloadOnCloseDescription")}
              <span className="mt-1.5 block">
                <Trans
                  i18nKey="settings.advanced.neverLaunchWebview.previewMemory"
                  components={{
                    preview: (
                      <button
                        type="button"
                        className="font-medium text-primary underline underline-offset-2 multi:text-(--accent)"
                        onClick={() => openInterfaceSettings("live-preview-settings", "live-preview-settings")}
                      />
                    ),
                  }}
                />
              </span>
            </>
          }
          descriptionMode="inline"
          grouped={true}
        />
      )}
      {isWindows && !enabled && unloadsNow !== null && unloadsNow !== unloadOnClose && (
        <p className="mx-6 mb-3 text-xs text-text/70" role="status">
          {t("settings.advanced.neverLaunchWebview.unloadOnCloseRestart")}{" "}
          <button
            type="button"
            onClick={restartApp}
            disabled={restartDisabled}
            className="font-medium text-primary underline underline-offset-2 transition-colors hover:text-primary/80 disabled:cursor-not-allowed disabled:opacity-50 multi:text-(--accent) multi:hover:text-(--accent)/80"
          >
            {t("settings.advanced.neverLaunchWebview.unloadOnCloseRestartNow")}
          </button>
        </p>
      )}

      <ToggleSwitch
        checked={enabled}
        onChange={(nextEnabled) => void changeMode("never_launch_webview", nextEnabled)}
        disabled={isRestarting}
        isUpdating={isUpdating("never_launch_webview")}
        label={t("settings.advanced.neverLaunchWebview.label")}
        labelSuffix={<ExperimentalTag />}
        description={t("settings.advanced.neverLaunchWebview.description")}
        descriptionMode="inline"
        grouped={true}
      />

      {restartError && (
        <p className="mx-6 mb-3 text-xs text-red-300" role="alert">
          {restartError}
        </p>
      )}

      {enabled && (
        <div className="mx-4 mb-4 rounded-lg border border-orange-500/30 bg-orange-500/10 p-3">
          <div className="flex items-start gap-2">
            <AlertTriangle className="mt-0.5 h-4 w-4 flex-shrink-0 text-orange-400" />
            <div className="min-w-0 flex-1 space-y-2 text-xs text-orange-100/80">
              <div>
                <p className="font-semibold text-orange-100">
                  {t(
                    "settings.advanced.neverLaunchWebview.warningTitle",
                  )}
                </p>
                {isWindows && <p>{t("settings.advanced.neverLaunchWebview.overrides")}</p>}
                <p>{t("settings.advanced.neverLaunchWebview.warning")}</p>
              </div>
              <p className="text-text/70">
                {t("settings.advanced.neverLaunchWebview.recovery")}
              </p>
              <button
                type="button"
                onClick={restartApp}
                disabled={restartDisabled}
                className="inline-flex items-center gap-1.5 rounded-lg border border-orange-500/50 bg-orange-500/20 px-3 py-1.5 font-medium text-orange-100 transition-colors hover:bg-orange-500/30 disabled:cursor-not-allowed disabled:opacity-50"
              >
                <RefreshCw
                  className={`h-3.5 w-3.5 ${isRestarting ? "animate-spin" : ""}`}
                />
                {t("settings.advanced.neverLaunchWebview.restart")}
              </button>
            </div>
          </div>
        </div>
      )}

      <h3 className="mx-6 border-t border-current/10 pt-4 text-sm font-semibold">
        {t("settings.advanced.neverLaunchWebview.extras")}
      </h3>
      {isWindows && !enabled && (
        <ToggleSwitch
          id="low-memory-overlay-enabled"
          checked={getSetting("low_memory_overlay_enabled") ?? true}
          onChange={(value) => void updateSetting("low_memory_overlay_enabled", value)}
          isUpdating={isUpdating("low_memory_overlay_enabled")}
          disabled={isRestarting}
          label={t("settings.advanced.neverLaunchWebview.overlayEnabled")}
          description={t("settings.advanced.neverLaunchWebview.overlayDescription")}
          descriptionMode="tooltip"
          grouped={true}
        />
      )}

      <ToggleSwitch
        checked={showInTray}
        onChange={(nextEnabled) =>
          void updateSetting("show_speech_only_mode_in_tray", nextEnabled)
        }
        disabled={isRestarting}
        isUpdating={isUpdating("show_speech_only_mode_in_tray")}
        label={t("settings.advanced.neverLaunchWebview.showInTray")}
        description={t(
          "settings.advanced.neverLaunchWebview.showInTrayDescription",
        )}
        descriptionMode="tooltip"
        grouped={true}
      />

      <p className="mx-6 mb-3 text-xs text-text/70">
        {t("settings.advanced.neverLaunchWebview.trayIndicatorHint")} {" "}
        <button
          type="button"
          onClick={() => openInterfaceSettings("tray-icon-settings")}
          className="font-medium text-primary underline underline-offset-2 transition-colors hover:text-primary/80 multi:text-(--accent) multi:hover:text-(--accent)/80"
        >
          {t("settings.advanced.neverLaunchWebview.trayIndicatorLink")}
        </button>
      </p>
    </div>
  );
});
