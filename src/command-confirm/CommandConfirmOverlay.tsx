import { withDiagnosticCode } from "@/lib/diagnosticCode";
import { t as uiText } from "i18next";
import { useCallback, useEffect, useState, useRef } from "react";
import { listen, emit } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { commands } from "@/bindings";
import { CommandGuard, isCommandControl } from "./commandGuard";

// Default window dimensions (must match overlay.rs constants)
const DEFAULT_WIDTH = 520;
const DEFAULT_HEIGHT = 280;
// Expanded dimensions for error display
const EXPANDED_WIDTH = 700;
const EXPANDED_HEIGHT = 550;

interface CommandConfirmPayload {
  command: string;
  spoken_text: string;
  from_llm: boolean;
  // Execution options passed from backend
  silent: boolean;
  no_profile: boolean;
  use_pwsh: boolean;
  execution_policy: string | null;
  working_directory: string | null;
  // Auto-run settings (only for predefined commands)
  auto_run?: boolean;
  auto_run_seconds?: number;
}

/** Payload emitted after command execution (for history tracking) */
export interface VoiceCommandResultPayload {
  timestamp: number;
  command: string;
  spokenText: string;
  output: string;
  isError: boolean;
  wasOpenedInWindow: boolean;
}

type Status =
  | null
  | { type: "success"; message: string }
  | { type: "error"; message: string };

/** Destroy the short-lived window so its renderer can be released. */
const destroyWindow = () => {
  getCurrentWindow()
    .destroy()
    .catch((err) => {
      console.error("Failed to destroy window:", err);
    });
};

export default function CommandConfirmOverlay() {
  const [payload, setPayload] = useState<CommandConfirmPayload | null>(null);
  const [isEditing, setIsEditing] = useState(false);
  const [editedCommand, setEditedCommand] = useState("");
  const [status, setStatus] = useState<Status>(null);
  const [isExecuting, setIsExecuting] = useState(false);
  // Auto-run countdown state
  const [countdownMs, setCountdownMs] = useState<number>(0);
  const [isPaused, setIsPaused] = useState(false);
  // Copy button state
  const [copied, setCopied] = useState(false);
  // Double-Enter detection state
  const [enterPressedOnce, setEnterPressedOnce] = useState(false);
  const lastEnterAtRef = useRef<number | null>(null);
  const destroyTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [guard] = useState(() => new CommandGuard());
  const lastRequestIdRef = useRef(0);

  // Whether auto-run is active for current payload
  const isAutoRunActive =
    payload?.auto_run &&
    !payload.from_llm &&
    countdownMs > 0 &&
    !isEditing &&
    !status;

  useEffect(() => {
    let disposed = false;
    const unlisten = listen<{ request_id: number; payload: CommandConfirmPayload }>(
      "show-command-confirm",
      (event) => {
        if (disposed || event.payload.request_id <= lastRequestIdRef.current) return;
        lastRequestIdRef.current = event.payload.request_id;
        const incoming = event.payload.payload;
        guard.reset(incoming);
        if (destroyTimeoutRef.current) {
          clearTimeout(destroyTimeoutRef.current);
          destroyTimeoutRef.current = null;
        }
        setPayload(incoming);
        setEditedCommand(incoming.command);
        setIsEditing(false);
        setStatus(null);
        setIsExecuting(false);
        setIsPaused(false);
        // Initialize countdown if auto_run is enabled for predefined commands
        if (
          incoming.auto_run &&
          !incoming.from_llm &&
          incoming.auto_run_seconds
        ) {
          setCountdownMs(incoming.auto_run_seconds * 1000);
        } else {
          setCountdownMs(0);
        }
        // Reset window size to default when showing new command
        getCurrentWindow()
          .setSize(new LogicalSize(DEFAULT_WIDTH, DEFAULT_HEIGHT))
          .catch(console.error);
      },
    );
    unlisten.then(() => {
      if (!disposed) return emit("command-confirm-ready");
    }).catch(console.error);

    return () => {
      disposed = true;
      guard.reset(null);
      if (destroyTimeoutRef.current) {
        clearTimeout(destroyTimeoutRef.current);
        destroyTimeoutRef.current = null;
      }
      unlisten.then((fn) => fn());
    };
  }, [guard]);

  // Resize window when error status is displayed
  useEffect(() => {
    if (status?.type === "error") {
      // Expand window to show error details
      getCurrentWindow()
        .setSize(new LogicalSize(EXPANDED_WIDTH, EXPANDED_HEIGHT))
        .catch(console.error);
    }
  }, [status]);

  // Countdown timer effect
  useEffect(() => {
    if (
      !payload?.auto_run ||
      payload.from_llm ||
      isPaused ||
      isEditing ||
      status ||
      isExecuting
    ) {
      return;
    }

    if (countdownMs <= 0) {
      return;
    }

    const interval = setInterval(() => {
      setCountdownMs((prev) => {
        const next = prev - 50;
        if (next <= 0) {
          return 0;
        }
        return next;
      });
    }, 50);

    return () => clearInterval(interval);
  }, [payload, isPaused, isEditing, status, isExecuting, countdownMs > 0]);

  // Auto-execute when countdown reaches 0
  useEffect(() => {
    if (
      countdownMs === 0 &&
      payload?.auto_run &&
      !payload.from_llm &&
      !isEditing &&
      !status &&
      !isExecuting
    ) {
      // Check if we actually had a countdown (auto_run_seconds > 0)
      if (payload.auto_run_seconds && payload.auto_run_seconds > 0) {
        handleRun();
      }
    }
  }, [countdownMs]);

  const handleRun = async () => {
    if (!payload || !guard.claim(payload)) return;
    const isCurrent = () => guard.isCurrent(payload);
    let launched = false;

    setIsExecuting(true);
    const commandToRun = isEditing ? editedCommand : payload.command;

    // Extract execution options from payload
    const isSilent = payload.silent;
    const openedInWindow = !isSilent;

    try {
      const result = await commands.executeVoiceCommand(
        commandToRun,
        payload.silent,
        payload.no_profile,
        payload.use_pwsh,
        payload.execution_policy,
        payload.working_directory,
      );

      if (result.status === "ok") {
        launched = true;
        const output = result.data;
        if (isCurrent()) setStatus({
          type: "success",
          message: openedInWindow
            ? "Opened in terminal"
            : "Command started in background",
        });

        // Emit result for history tracking
        await emit("voice-command-result", {
          timestamp: Date.now(),
          command: commandToRun,
          spokenText: payload.spoken_text,
          output: output,
          isError: false,
          wasOpenedInWindow: openedInWindow,
        } as VoiceCommandResultPayload).catch(console.error);

        // Release the renderer after success.
        if (isCurrent()) {
          if (destroyTimeoutRef.current) {
            clearTimeout(destroyTimeoutRef.current);
          }
          destroyTimeoutRef.current = setTimeout(() => {
            destroyTimeoutRef.current = null;
            if (isCurrent()) destroyWindow();
          }, 1000);
        }
      } else {
        const errorMsg = result.error || "Execution failed";
        if (isCurrent()) setStatus({ type: "error", message: errorMsg });

        // Emit error for history tracking
        await emit("voice-command-result", {
          timestamp: Date.now(),
          command: commandToRun,
          spokenText: payload.spoken_text,
          output: errorMsg,
          isError: true,
          wasOpenedInWindow: false,
        } as VoiceCommandResultPayload);
      }
    } catch (err) {
      const errorMsg = String(err);
      if (isCurrent()) setStatus({ type: "error", message: errorMsg });

      // Emit error for history tracking
      await emit("voice-command-result", {
        timestamp: Date.now(),
        command: commandToRun,
        spokenText: payload.spoken_text,
        output: errorMsg,
        isError: true,
        wasOpenedInWindow: false,
      } as VoiceCommandResultPayload);
    } finally {
      if (isCurrent()) {
        if (!launched) guard.allowRetry(payload);
        setIsExecuting(false);
      }
    }
  };

  const handleEdit = () => {
    setIsEditing(true);
    setStatus(null);
    setCountdownMs(0); // Stop auto-run when editing
  };

  const handleContainerClick = (e: React.MouseEvent) => {
    // Only toggle pause if clicking on the container background (not buttons/inputs)
    if (
      (e.target as HTMLElement).closest(
        "button, textarea, .command-confirm-code",
      )
    ) {
      return;
    }
    if (
      isAutoRunActive ||
      (isPaused &&
        payload?.auto_run &&
        !payload.from_llm &&
        !isEditing &&
        !status)
    ) {
      setIsPaused((prev) => !prev);
    }
  };

  const handleCancel = useCallback(() => {
    guard.reset(null);
    setIsPaused(true);
    setPayload(null);
    destroyWindow();
  }, [guard]);

  const statusMessage = status?.type === "error"
    ? withDiagnosticCode(status.message, "E_COMMAND")
    : status?.message;

  const handleCopyOutput = async () => {
    if (statusMessage) {
      try {
        await navigator.clipboard.writeText(statusMessage);
        setCopied(true);
        setTimeout(() => setCopied(false), 2000);
      } catch (err) {
        console.error("Failed to copy:", err);
      }
    }
  };

  // Handle keyboard shortcuts - separate effect for ESC to ensure it always works
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        handleCancel();
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [handleCancel]);

  // Handle Enter (double-press) and Ctrl+Enter to run command
  useEffect(() => {
    if (!payload) return;

    let enterTimeout: ReturnType<typeof setTimeout> | null = null;
    const resetEnter = () => {
      if (enterTimeout !== null) {
        clearTimeout(enterTimeout);
        enterTimeout = null;
      }
      lastEnterAtRef.current = null;
      setEnterPressedOnce(false);
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      // Skip if in editing mode (textarea needs Enter)
      if (isEditing || e.isComposing || e.defaultPrevented) return;
      if (e.key === "Enter" && e.target instanceof Element && isCommandControl(e.target)) {
        resetEnter();
        return;
      }

      if (e.key === "Enter" && !e.repeat && !isExecuting) {
        e.preventDefault();

        // Ctrl/Cmd+Enter - immediate run
        if (e.ctrlKey || e.metaKey) {
          resetEnter();
          handleRun();
          return;
        }

        // Double Enter detection
        const now = performance.now();
        if (lastEnterAtRef.current !== null && now - lastEnterAtRef.current <= 800) {
          resetEnter();
          handleRun();
        } else {
          resetEnter();
          lastEnterAtRef.current = now;
          setEnterPressedOnce(true);
          enterTimeout = setTimeout(resetEnter, 800);
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      resetEnter();
    };
  }, [payload, isEditing, editedCommand, isExecuting]);

  if (!payload) {
    return null;
  }

  // Calculate progress percentage for auto-run bar
  const totalMs = (payload.auto_run_seconds ?? 0) * 1000;
  const progressPercent = totalMs > 0 ? (countdownMs / totalMs) * 100 : 0;
  const showAutoRunBar =
    payload.auto_run &&
    !payload.from_llm &&
    !isEditing &&
    !status &&
    (countdownMs > 0 || isPaused);

  return (
    <div
      className={`command-confirm-container ${isPaused && showAutoRunBar ? "paused" : ""}`}
      onClick={handleContainerClick}
    >
      {/* Auto-run progress bar */}
      {showAutoRunBar && (
        <div className="auto-run-progress-container">
          <div
            className={`auto-run-progress-bar ${isPaused ? "paused" : ""}`}
            style={{ width: `${progressPercent}%` }}
          />
          {isPaused && <span className="auto-run-paused-text">{uiText("uiText.Paused_c7dfb6f")}</span>}
        </div>
      )}

      <div className="command-confirm-header">
        <svg
          className="command-confirm-icon"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
        >
          <path
            d="M4 17l6-6-6-6M12 19h8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
        <span className="command-confirm-title">{uiText("uiText.Voice_Command_c9c0599")}</span>
        <span
          className={`command-confirm-source ${payload.from_llm ? "llm" : ""}`}
        >
          {payload.from_llm ? uiText("uiText.AI_Generated_4fecdba") : uiText("uiText.Matched_1bf3ec5")}
        </span>
        <button
          className="command-confirm-close"
          onClick={handleCancel}
          title={uiText("uiText.Close_Esc_6ae84e4")}
        >
          <svg
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
          >
            <path d="M18 6L6 18M6 6l12 12" strokeLinecap="round" />
          </svg>
        </button>
      </div>

      {payload.spoken_text && (
        <div className="command-confirm-spoken">"{payload.spoken_text}"</div>
      )}

      {isEditing ? (
        <textarea
          className="command-confirm-edit-area"
          value={editedCommand}
          onChange={(e) => setEditedCommand(e.target.value)}
          autoFocus
          spellCheck={false}
        />
      ) : (
        <div className="command-confirm-code">{payload.command}</div>
      )}

      <div className="command-confirm-buttons">
        <button
          className="command-confirm-btn cancel"
          onClick={handleCancel}
          disabled={isExecuting}
        >
          <svg
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
          >
            <path d="M18 6L6 18M6 6l12 12" strokeLinecap="round" />
          </svg>
          {uiText("uiText.Cancel_77dfd21")}
        </button>

        {!isEditing && (
          <button
            className="command-confirm-btn edit"
            onClick={handleEdit}
            disabled={isExecuting || status?.type === "success"}
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
            >
              <path
                d="M11 4H4a2 2 0 00-2 2v14a2 2 0 002 2h14a2 2 0 002-2v-7M18.5 2.5a2.121 2.121 0 013 3L12 15l-4 1 1-4 9.5-9.5z"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
            {uiText("uiText.Edit_5301648")}
          </button>
        )}

        <button
          className={`command-confirm-btn run ${enterPressedOnce ? "enter-primed" : ""}`}
          onClick={handleRun}
          disabled={isExecuting || status?.type === "success"}
          title={uiText("uiText.Tip_Press_Enter_twice_quickly_3cf0237")}
        >
          <svg viewBox="0 0 24 24" fill="currentColor">
            <path d="M8 5v14l11-7z" />
          </svg>
          {isExecuting ? uiText("uiText.Running_126eda8") : enterPressedOnce ? uiText("uiText.Enter_0dd80b5") : uiText("uiText.Run_b1b3926")}
        </button>
      </div>

      {status && (
        <div className={`command-confirm-status-container ${status.type}`}>
          <div className={`command-confirm-status ${status.type}`}>
            {statusMessage}
          </div>
          {status.type === "error" && (
            <button
              className="command-confirm-btn copy"
              onClick={handleCopyOutput}
              title={uiText("uiText.Copy_error_output_1640f55")}
            >
              <svg
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
              >
                {copied ? (
                  <path
                    d="M20 6L9 17l-5-5"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                ) : (
                  <>
                    <rect
                      x="9"
                      y="9"
                      width="13"
                      height="13"
                      rx="2"
                      ry="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                    <path
                      d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  </>
                )}
              </svg>
              {copied ? uiText("uiText.Copied_b7c3ca0") : uiText("uiText.Copy_af74f7c")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
