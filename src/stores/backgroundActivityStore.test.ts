import { expect, test } from "bun:test";
import { autoStop, backgroundStore, type Activity } from "./backgroundActivityStore";

const item: Activity = {
  id: "cli:4", kind: "codex", state: "idle", trigger: "dictation", started_ms: 0,
  started_by: "astra", profile: null, active_owner: null, pid: 22, ram_bytes: null,
  policies: [
    { owner: "astra", mode: "idle_timeout", minutes: 1, deadline_ms: 60000 },
    { owner: "post_process", mode: "idle_timeout", minutes: 2, deadline_ms: 120000 },
  ],
};

test("events win over delayed snapshots and stale stop responses", async () => {
  const calls: (string | undefined)[] = [];
  const store = backgroundStore({
    subscribe: async receive => {
      receive({ revision: 3, items: [item] });
      return () => {};
    },
    snapshot: async () => ({ revision: 1, items: [] }),
    stop: async id => {
      calls.push(id);
      return { revision: id ? 2 : 4, items: [] };
    },
  });
  const disconnect = store.connect();
  await store.stop(item.id);
  expect(store.useSnapshot.getState().items).toEqual([item]);
  await store.stop();
  expect(store.useSnapshot.getState().items).toEqual([]);
  expect(calls).toEqual([item.id, undefined]);
  disconnect();
});

test("remount removes late listeners and ignores disposed callbacks", async () => {
  let subscriptions = 0;
  let removed = 0;
  let snapshots = 0;
  const store = backgroundStore({
    subscribe: async receive => {
      await Promise.resolve();
      receive({ revision: ++subscriptions === 1 ? 9 : 2, items: [] });
      return () => { removed++; };
    },
    snapshot: async () => ({ revision: ++snapshots, items: [] }),
    stop: async () => ({ revision: 0, items: [] }),
  });
  store.connect()();
  const disconnect = store.connect();
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(store.useSnapshot.getState().revision).toBe(2);
  expect(snapshots).toBe(1);
  disconnect();
  expect(removed).toBe(2);
});

test("latest deadline wins, suspended and permanent retention have no countdown", () => {
  expect(autoStop(item, 59500)).toBe("1:01");
  expect(autoStop(item, 121000)).toBe("0:00");
  expect(autoStop({ ...item, policies: [{ ...item.policies[0], deadline_ms: null }] }, 0)).toBe("afterIdle");
  expect(autoStop({ ...item, policies: [{ ...item.policies[0], mode: "always" }] }, 0)).toBe("never");
  expect(autoStop({ ...item, state: "stopping" }, 0)).toBe("afterWork");
});
