import { expect, test } from "bun:test";
import { nextMicrophonePermission } from "./windowsMicrophonePermission";

test("inconclusive microphone checks keep recovery available after a denial", () => {
  expect(nextMicrophonePermission("checking", "unknown")).toBe("granted");
  expect(nextMicrophonePermission("needed", "unknown")).toBe("needed");
  expect(nextMicrophonePermission("waiting", "unknown")).toBe("waiting");
  expect(nextMicrophonePermission("waiting", "denied")).toBe("waiting");
  expect(nextMicrophonePermission("waiting", "allowed")).toBe("granted");
  expect(nextMicrophonePermission("granted", "denied")).toBe("needed");
});
