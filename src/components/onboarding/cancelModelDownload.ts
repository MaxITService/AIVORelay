export async function cancelModelDownloadAndWaitForWorker(
  requestCancellation: () => Promise<{ status: string; error?: unknown }>,
  workerCompletion: Promise<unknown>,
): Promise<void> {
  const result = await requestCancellation();
  if (result.status === "error") throw result.error;
  await workerCompletion.then(() => undefined, () => undefined);
}
