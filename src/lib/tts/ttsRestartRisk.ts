import { outputPathKey } from "@/lib/batchQueueUtils";

export type RestartRiskJob = {
  outputPath: string;
  status: string;
  partialAvailable: boolean;
};

/**
 * True when a file waiting in the batch queue already has finished audio. Such
 * a file continues with the settings of that moment, so changed speech settings
 * discard the audio. Files of the running batch keep the settings it started
 * with, and jobs outside the queue always keep their own saved settings.
 */
export const queuedAudioIsAtRisk = (
  jobs: readonly RestartRiskJob[],
  waitingOutputs: readonly string[],
): boolean => {
  const waiting = new Set(waitingOutputs.map(outputPathKey));
  return jobs.some(
    (job) =>
      job.partialAvailable &&
      !["preparing", "running", "retrying"].includes(job.status) &&
      waiting.has(outputPathKey(job.outputPath)),
  );
};
