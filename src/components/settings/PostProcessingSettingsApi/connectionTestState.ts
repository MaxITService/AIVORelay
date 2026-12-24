/** Mirrors `PostProcessConnectionTestResult` of `test_post_process_connection`. */
export type ConnectionTestResult = {
  ok: boolean;
  message: string;
  latencyMs: number;
  model: string | null;
  errorKind: string | null;
};

export type ConnectionTestState =
  | { phase: "idle" }
  | { phase: "testing"; context: string; request: number }
  | { phase: "success"; context: string; latencyMs: number }
  | { phase: "error"; context: string; error: string };

export type ConnectionTestAction =
  | { type: "start"; context: string; request: number }
  | { type: "finish"; request: number; result: ConnectionTestResult }
  | { type: "fail"; request: number; error: string }
  | { type: "reset" };

export const IDLE: ConnectionTestState = { phase: "idle" };

export function connectionTestReducer(
  state: ConnectionTestState,
  action: ConnectionTestAction,
): ConnectionTestState {
  if (action.type === "reset") return IDLE;
  if (action.type === "start") {
    return { phase: "testing", context: action.context, request: action.request };
  }
  // An answer to a test that was reset or replaced is dropped.
  if (state.phase !== "testing" || state.request !== action.request) {
    return state;
  }
  const { context } = state;
  if (action.type === "fail") {
    return { phase: "error", context, error: action.error };
  }
  return action.result.ok
    ? { phase: "success", context, latencyMs: action.result.latencyMs }
    : { phase: "error", context, error: action.result.message };
}

/** A result is shown only for the configuration it was measured with. */
export const visibleConnectionTest = (
  state: ConnectionTestState,
  context: string,
): ConnectionTestState =>
  state.phase !== "idle" && state.context === context ? state : IDLE;
