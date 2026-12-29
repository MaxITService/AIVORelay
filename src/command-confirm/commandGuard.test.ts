import { expect, test } from "bun:test";
import { CommandGuard, isCommandControl } from "./commandGuard";

test("a successful request stays claimed until the next confirmation", () => {
  const guard = new CommandGuard();
  const first = { command: "same" };
  const next = { ...first };
  guard.reset(first);
  expect(guard.claim(first)).toBe(true);
  expect(guard.claim(first)).toBe(false);
  guard.reset(next);
  expect(guard.claim(first)).toBe(false);
  expect(guard.claim(next)).toBe(true);
  guard.allowRetry(first);
  expect(guard.claim(next)).toBe(false);
});

test("failure permits retry but cancellation invalidates late callbacks", () => {
  const guard = new CommandGuard();
  const request = {};
  guard.reset(request);
  expect(guard.claim(request)).toBe(true);
  guard.allowRetry(request);
  expect(guard.claim(request)).toBe(true);
  guard.reset(null);
  guard.allowRetry(request);
  expect(guard.claim(request)).toBe(false);
});

test("Enter remains local to confirmation controls and their descendants", () => {
  for (const tag of ["button", "textarea", "input", "select", "div"]) {
    const target = {
      closest: (selector: string) => selector.split(", ").includes(tag) ? {} as Element : null,
    };
    expect(isCommandControl(target)).toBe(tag !== "div");
  }
});
