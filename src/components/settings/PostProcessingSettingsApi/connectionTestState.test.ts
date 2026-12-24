import { expect, test } from "bun:test";
import {
  IDLE,
  connectionTestReducer,
  visibleConnectionTest,
  type ConnectionTestResult,
} from "./connectionTestState";

function result(over: Partial<ConnectionTestResult> = {}): ConnectionTestResult {
  return {
    ok: true,
    message: "Connected",
    latencyMs: 340,
    model: "m",
    errorKind: null,
    ...over,
  };
}

const testing = connectionTestReducer(IDLE, {
  type: "start",
  context: "a",
  request: 1,
});

test("a test ends with the latency or the backend's reason", () => {
  expect(
    connectionTestReducer(testing, {
      type: "finish",
      request: 1,
      result: result(),
    }),
  ).toEqual({ phase: "success", context: "a", latencyMs: 340 });
  expect(
    connectionTestReducer(testing, {
      type: "finish",
      request: 1,
      result: result({ ok: false, message: "HTTP 401", errorKind: "auth" }),
    }),
  ).toEqual({ phase: "error", context: "a", error: "HTTP 401" });
  expect(
    connectionTestReducer(testing, {
      type: "fail",
      request: 1,
      error: "boom",
    }),
  ).toEqual({ phase: "error", context: "a", error: "boom" });
});

test("late answers of reset or replaced tests are dropped", () => {
  const late = { type: "finish", request: 1, result: result() } as const;
  const reset = connectionTestReducer(testing, { type: "reset" });
  expect(connectionTestReducer(reset, late)).toEqual(IDLE);

  const replaced = connectionTestReducer(testing, {
    type: "start",
    context: "b",
    request: 2,
  });
  expect(connectionTestReducer(replaced, late)).toBe(replaced);
});

test("a result is hidden once the configuration differs", () => {
  const done = connectionTestReducer(testing, {
    type: "finish",
    request: 1,
    result: result(),
  });
  expect(visibleConnectionTest(done, "a")).toBe(done);
  expect(visibleConnectionTest(done, "b")).toEqual(IDLE);
});
