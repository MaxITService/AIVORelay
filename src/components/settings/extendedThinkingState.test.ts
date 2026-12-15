import { expect, test } from "bun:test";
import type { ModelReasoningStatus } from "../../bindings";
import { describeExtendedThinking } from "./extendedThinkingState";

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

test("without a status the saved preference decides", () => {
  expect(describeExtendedThinking(false, null)).toMatchObject({
    checked: false,
    locked: false,
    showBudget: false,
    note: null,
  });
  expect(describeExtendedThinking(true, null)).toMatchObject({
    checked: true,
    showBudget: true,
  });
});

test("a model that always reasons shows a locked toggle and its minimum level", () => {
  const view = describeExtendedThinking(
    false,
    status({ mandatory: true, effectiveEffort: "minimal", source: "metadata" }),
  );
  expect(view).toMatchObject({
    checked: true,
    locked: true,
    showBudget: false,
    note: "mandatory",
    effort: "minimal",
  });
});

test("a saved ON keeps its budget on a model that always reasons", () => {
  const view = describeExtendedThinking(true, status({ mandatory: true, effectiveEffort: "low" }));
  expect(view).toMatchObject({ checked: true, locked: true, showBudget: true, note: null });
});

test("a model whose provider controls reasoning is explained, not locked", () => {
  const view = describeExtendedThinking(
    false,
    status({ effectiveEffort: null, learned: true, disableRejected: true, source: "learned" }),
  );
  expect(view).toMatchObject({
    checked: false,
    locked: false,
    note: "providerDefault",
    showLearnedNotice: true,
  });
});

test("a remembered level offers the reset notice", () => {
  const view = describeExtendedThinking(
    false,
    status({ mandatory: true, effectiveEffort: "minimal", learned: true, source: "learned" }),
  );
  expect(view.locked).toBe(true);
  expect(view.showLearnedNotice).toBe(true);
});
