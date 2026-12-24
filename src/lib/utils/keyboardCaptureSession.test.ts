import { expect, it } from "bun:test";
import {
  createKeyboardCaptureSession,
  MEDIA_KEY_CAPTURE_AUTO_FINALIZE_MS,
} from "./keyboardCaptureSession";

interface ScheduledTask {
  id: number;
  ms: number;
  fn: () => void;
  cancelled: boolean;
}

const createFakeTimers = () => {
  let nextId = 1;
  const tasks: ScheduledTask[] = [];

  const scheduleTimeout = (fn: () => void, ms: number) => {
    const task: ScheduledTask = { id: nextId++, ms, fn, cancelled: false };
    tasks.push(task);
    return task.id as unknown as ReturnType<typeof setTimeout>;
  };

  const cancelTimeout = (handle: ReturnType<typeof setTimeout>) => {
    const id = handle as unknown as number;
    const task = tasks.find((entry) => entry.id === id);
    if (task) task.cancelled = true;
  };

  const flushAll = () => {
    for (const task of [...tasks]) {
      if (!task.cancelled) {
        task.cancelled = true;
        task.fn();
      }
    }
  };

  const activeTasks = () => tasks.filter((task) => !task.cancelled);

  return { scheduleTimeout, cancelTimeout, flushAll, activeTasks };
};

it("auto-finalizes down-only Bluetooth MediaPlayPause capture without keyup", () => {
  const timers = createFakeTimers();
  const displays: string[] = [];
  const captured: string[] = [];
  let cancels = 0;

  const session = createKeyboardCaptureSession({
    osType: "windows",
    onDisplayChange: (value) => displays.push(value),
    onCaptured: (hotkey) => captured.push(hotkey),
    onCancel: () => {
      cancels += 1;
    },
    scheduleTimeout: timers.scheduleTimeout,
    cancelTimeout: timers.cancelTimeout,
  });

  // Bluetooth headset Play/Pause on Windows: empty code, key = MediaPlayPause, no keyup
  session.handleKeyDown({
    code: "",
    key: "MediaPlayPause",
    keyCode: 179,
    which: 179,
    repeat: false,
  });

  expect(displays).toEqual(["Play/Pause"]);
  expect(captured).toEqual([]);
  expect(timers.activeTasks().map((task) => task.ms)).toEqual([
    MEDIA_KEY_CAPTURE_AUTO_FINALIZE_MS,
  ]);

  timers.flushAll();

  expect(captured).toEqual(["mediaplaypause"]);
  expect(cancels).toBe(0);
  expect(displays[displays.length - 1]).toBe("");
});

it("finalizes physical keyboard MediaPlayPause once on keyup and cancels the fallback timer", () => {
  const timers = createFakeTimers();
  const captured: string[] = [];

  const session = createKeyboardCaptureSession({
    osType: "windows",
    onDisplayChange: () => {},
    onCaptured: (hotkey) => captured.push(hotkey),
    onCancel: () => {},
    scheduleTimeout: timers.scheduleTimeout,
    cancelTimeout: timers.cancelTimeout,
  });

  const physicalEvent = {
    code: "MediaPlayPause",
    key: "MediaPlayPause",
    keyCode: 179,
    which: 179,
    repeat: false,
  };

  session.handleKeyDown(physicalEvent);
  expect(timers.activeTasks().length).toBe(1);

  session.handleKeyUp(physicalEvent);
  expect(captured).toEqual(["mediaplaypause"]);
  expect(timers.activeTasks().length).toBe(0);

  timers.flushAll();
  expect(captured).toEqual(["mediaplaypause"]);
});

it("keeps auto-finalize armed if a modifier is released while a down-only media key never sends keyup", () => {
  const timers = createFakeTimers();
  const captured: string[] = [];

  const session = createKeyboardCaptureSession({
    osType: "windows",
    onDisplayChange: () => {},
    onCaptured: (hotkey) => captured.push(hotkey),
    onCancel: () => {},
    scheduleTimeout: timers.scheduleTimeout,
    cancelTimeout: timers.cancelTimeout,
  });

  const ctrlEvent = {
    code: "ControlLeft",
    key: "Control",
    keyCode: 17,
    which: 17,
    repeat: false,
  };
  const btPlayPause = {
    code: "Unidentified",
    key: "MediaPlayPause",
    keyCode: 179,
    which: 179,
    repeat: false,
  };

  session.handleKeyDown(ctrlEvent);
  expect(timers.activeTasks().length).toBe(0);

  session.handleKeyDown(btPlayPause);
  expect(timers.activeTasks().length).toBe(1);

  // User releases Ctrl before the 250 ms timer expires; media key never sends keyup.
  session.handleKeyUp(ctrlEvent);
  expect(captured).toEqual([]);
  expect(timers.activeTasks().length).toBe(1);

  timers.flushAll();
  expect(captured).toEqual(["ctrl+mediaplaypause"]);
});

it("still finishes when Ctrl is pressed after down-only Play/Pause", () => {
  const timers = createFakeTimers();
  const captured: string[] = [];
  const session = createKeyboardCaptureSession({
    osType: "windows",
    onDisplayChange: () => {},
    onCaptured: (hotkey) => captured.push(hotkey),
    onCancel: () => {},
    scheduleTimeout: timers.scheduleTimeout,
    cancelTimeout: timers.cancelTimeout,
  });
  const ctrl = { code: "ControlLeft", key: "Control", keyCode: 17, which: 17, repeat: false };
  session.handleKeyDown({ code: "", key: "MediaPlayPause", keyCode: 179, which: 179, repeat: false });
  session.handleKeyDown(ctrl);
  session.handleKeyUp(ctrl);
  timers.flushAll();
  expect(captured).toEqual(["ctrl+mediaplaypause"]);
});

it("cancels pending media auto-finalize on Escape without saving", () => {
  const timers = createFakeTimers();
  const captured: string[] = [];
  let cancels = 0;

  const session = createKeyboardCaptureSession({
    osType: "windows",
    onDisplayChange: () => {},
    onCaptured: (hotkey) => captured.push(hotkey),
    onCancel: () => {
      cancels += 1;
    },
    scheduleTimeout: timers.scheduleTimeout,
    cancelTimeout: timers.cancelTimeout,
  });

  session.handleKeyDown({
    code: "MediaPlayPause",
    key: "MediaPlayPause",
    keyCode: 179,
    which: 179,
    repeat: false,
  });
  session.handleKeyDown({
    code: "Escape",
    key: "Escape",
    keyCode: 27,
    which: 27,
    repeat: false,
  });

  expect(cancels).toBe(1);
  expect(timers.activeTasks().length).toBe(0);
  timers.flushAll();
  expect(captured).toEqual([]);
});

it("never arms auto-finalize for ordinary keys", () => {
  const timers = createFakeTimers();
  const captured: string[] = [];

  const session = createKeyboardCaptureSession({
    osType: "windows",
    onDisplayChange: () => {},
    onCaptured: (hotkey) => captured.push(hotkey),
    onCancel: () => {},
    scheduleTimeout: timers.scheduleTimeout,
    cancelTimeout: timers.cancelTimeout,
  });

  const ctrl = { code: "ControlLeft", key: "Control", keyCode: 17, which: 17, repeat: false };
  const space = { code: "Space", key: " ", keyCode: 32, which: 32, repeat: false };

  session.handleKeyDown(ctrl);
  session.handleKeyDown(space);
  expect(timers.activeTasks().length).toBe(0);

  session.handleKeyUp(space);
  expect(captured).toEqual([]);
  session.handleKeyUp(ctrl);
  expect(captured).toEqual(["ctrl+space"]);
});
