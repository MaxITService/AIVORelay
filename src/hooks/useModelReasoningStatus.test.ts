import { expect, test } from "bun:test";
import type { ModelReasoningStatus } from "../bindings";
import {
  REASONING_POLICY_EVENT,
  subscribeModelReasoningStatus,
} from "./useModelReasoningStatus";

function status(over: Partial<ModelReasoningStatus> = {}): ModelReasoningStatus {
  return {
    mandatory: false,
    effectiveEffort: "none",
    source: "default",
    learned: false,
    disableRejected: false,
    ...over,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((ok) => {
    resolve = ok;
  });
  return { promise, resolve };
}

async function settle() {
  for (let i = 0; i < 20; i++) await Promise.resolve();
}

function harness() {
  const reads: Array<ReturnType<typeof deferred<ModelReasoningStatus | null>>> = [];
  const seen: Array<ModelReasoningStatus | null> = [];
  let handler: (() => void) | undefined;
  let unlistened = 0;
  const dispose = subscribeModelReasoningStatus({
    read: () => {
      const read = deferred<ModelReasoningStatus | null>();
      reads.push(read);
      return read.promise;
    },
    subscribe: async (name, callback) => {
      expect(name).toBe(REASONING_POLICY_EVENT);
      handler = callback;
      return () => {
        unlistened++;
      };
    },
    setStatus: (value) => seen.push(value),
  });
  return { reads, seen, dispose, fire: () => handler?.(), unlistened: () => unlistened };
}

test("reads once on start and again after a policy event", async () => {
  const h = harness();
  await settle();
  h.reads[0].resolve(status());
  await settle();
  h.fire();
  h.reads[1].resolve(status({ mandatory: true, effectiveEffort: "minimal", source: "metadata" }));
  await settle();
  expect(h.seen.map((s) => s?.mandatory)).toEqual([false, true]);
});

test("an older answer never replaces a newer one", async () => {
  const h = harness();
  await settle();
  h.fire();
  h.reads[1].resolve(status({ learned: true }));
  await settle();
  h.reads[0].resolve(status({ learned: false }));
  await settle();
  expect(h.seen).toHaveLength(1);
  expect(h.seen[0]?.learned).toBe(true);
});

test("answers after dispose are dropped and the listener is released", async () => {
  const h = harness();
  await settle();
  h.dispose();
  h.reads[0].resolve(status());
  await settle();
  expect(h.seen).toHaveLength(0);
  expect(h.unlistened()).toBe(1);
});

test("a failed read clears the status", async () => {
  const seen: Array<ModelReasoningStatus | null> = [];
  const dispose = subscribeModelReasoningStatus({
    read: async () => {
      throw new Error("offline");
    },
    subscribe: async () => () => {},
    setStatus: (value) => seen.push(value),
  });
  await settle();
  expect(seen).toEqual([null]);
  dispose();
});
