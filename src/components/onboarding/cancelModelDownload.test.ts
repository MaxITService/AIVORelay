import { expect, test } from "bun:test";
import { cancelModelDownloadAndWaitForWorker } from "./cancelModelDownload";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => { resolve = settle; });
  return { promise, resolve };
}

test("cancel acknowledgement keeps the attempt pending until its worker settles", async () => {
  const cancellation = deferred<{ status: string }>();
  const worker = deferred<unknown>();
  let settled = false;
  const waiting = cancelModelDownloadAndWaitForWorker(
    () => cancellation.promise,
    worker.promise,
  ).then(() => { settled = true; });

  cancellation.resolve({ status: "ok" });
  await Promise.resolve();
  await Promise.resolve();
  expect(settled).toBe(false);

  worker.resolve(undefined);
  await waiting;
  expect(settled).toBe(true);
});

test("cancel command errors propagate without waiting for the worker", async () => {
  const worker = deferred<unknown>();
  await expect(cancelModelDownloadAndWaitForWorker(
    async () => ({ status: "error", error: "cancel failed" }),
    worker.promise,
  )).rejects.toBe("cancel failed");
});
