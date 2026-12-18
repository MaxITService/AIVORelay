import { expect, test } from "bun:test";
import { apiRows, projectedCli, probeSequence, validFallback } from "./subscriptionCli";

test("only projected CLI choices expose models", () => {
  expect(projectedCli("cli_codex", [])).toBe(false);
  expect(projectedCli("cli_other", [{ id: "cli_other" }])).toBe(false);
  expect(projectedCli("cli_codex", [{ id: "cli_codex" }])).toBe(true);
});

test("recheck and cleanup invalidate earlier status", () => {
  const next = probeSequence();
  const first = next();
  const second = next();
  expect(first()).toBe(false);
  expect(second()).toBe(true);
  next();
  expect(second()).toBe(false);
});

test("fallback requires an explicit HTTP provider and safe model", () => {
  const rows = apiRows(["openai", "cli_codex", "apple_intelligence"].map(id =>
    ({ id, label: id, base_url: "https://example.org" })));
  expect(rows).toHaveLength(1);
  expect(validFallback(null, rows)).toBe(true);
  expect(validFallback({ provider_id: "cli_codex", model: "m" }, rows)).toBe(false);
  for (const model of ["", " -bad", "a\nb", "я".repeat(129)]) {
    expect(validFallback({ provider_id: "openai", model }, rows)).toBe(false);
  }
  expect(validFallback({ provider_id: "openai", model: "m" }, rows)).toBe(true);
});
