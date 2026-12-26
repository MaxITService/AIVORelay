import React, { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";

import { queuedAudioIsAtRisk, type RestartRiskJob } from "@/lib/tts/ttsRestartRisk";
import { entryKey, useTtsBatchQueueStore } from "@/stores/ttsBatchQueueStore";

export type TtsRestartRisk = { queued: boolean; watched: boolean };

/** Which unfinished files would lose finished audio if speech settings change. */
export const useTtsRestartRisk = (
  enabled: boolean,
  watchSettingsKey: string,
): TtsRestartRisk => {
  const queue = useTtsBatchQueueStore((state) => state.queue);
  const runningEntries = useTtsBatchQueueStore((state) => state.runningEntries);
  const [jobs, setJobs] = useState<RestartRiskJob[]>([]);
  const [watched, setWatched] = useState(false);

  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let timer: number | undefined;
    const refresh = () => {
      void invoke<{ jobs: RestartRiskJob[]; watchedAudioAtRisk: boolean }>(
        "list_tts_file_jobs",
      )
        .then((next) => {
          if (disposed) return;
          setJobs(next.jobs);
          setWatched(next.watchedAudioAtRisk);
        })
        .catch(() => undefined);
    };
    refresh();
    window.addEventListener("aivorelay:tts-jobs-changed", refresh);
    const listening = listen<{ kind?: string | null; phase?: string | null }>(
      "tts://state",
      ({ payload }) => {
        if (disposed || payload.kind !== "file_conversion") return;
        // A finished, stopped, or newly started file changes what is waiting.
        if (!["preparing", "completed", "cancelled", "error"].includes(payload.phase ?? "")) return;
        window.clearTimeout(timer);
        timer = window.setTimeout(refresh, 300);
      },
    ).catch(() => undefined);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      window.removeEventListener("aivorelay:tts-jobs-changed", refresh);
      void listening.then((unlisten) => unlisten?.());
    };
  }, [enabled, watchSettingsKey]);

  return useMemo(() => {
    const running = new Set(runningEntries);
    const waiting = queue
      .filter((file) => !running.has(entryKey(file)))
      .map((file) => file.outputPath);
    return {
      queued: enabled && queuedAudioIsAtRisk(jobs, waiting),
      watched: enabled && watched,
    };
  }, [enabled, jobs, queue, runningEntries, watched]);
};

type TtsRestartWarningProps = {
  risk: TtsRestartRisk;
  onShowUnfinished: () => void;
};

export const TtsRestartWarning: React.FC<TtsRestartWarningProps> = ({
  risk,
  onShowUnfinished,
}) => {
  const { t } = useTranslation();
  if (!risk.queued && !risk.watched) return null;
  return (
    <div
      className="flex items-start gap-2.5 rounded-lg border border-amber-400/35 bg-amber-400/10 px-3.5 py-2.5 text-xs leading-relaxed text-amber-100"
    >
      <AlertTriangle
        className="mt-0.5 h-4 w-4 shrink-0 text-amber-300"
        aria-hidden="true"
      />
      <div className="min-w-0 space-y-1.5">
        {risk.queued && (
          <p>
            {t("textToSpeech.restartWarning.queued")}{" "}
            <button
              type="button"
              onClick={onShowUnfinished}
              className="cursor-pointer font-semibold text-amber-200 underline decoration-amber-200/60 underline-offset-2 hover:text-amber-100"
            >
              {t("textToSpeech.unfinishedJobs.title")}
            </button>
          </p>
        )}
        {risk.watched && <p>{t("textToSpeech.restartWarning.watched")}</p>}
      </div>
    </div>
  );
};
