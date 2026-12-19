import { expect, test } from "bun:test";
import de from "./locales/de/translation.json";
import en from "./locales/en/translation.json";

function catalog(node: unknown, prefix = "", entries = new Map<string, string>()) {
  if (typeof node === "string") entries.set(prefix, node);
  else for (const [key, child] of Object.entries(node as object)) {
    catalog(child, prefix ? prefix + "." + key : key, entries);
  }
  return entries;
}

test("German covers every English interface string and preserves runtime tokens", () => {
  const reference = catalog(en);
  const german = catalog(de);
  const tokens = (value: string) =>
    (value.match(/\{\{[^}]+\}\}|\$\{[^}]+\}|<\/?[a-zA-Z0-9]+>|--[a-z][\w-]*|https?:\/\/[^\s)]+/g) ?? []).sort();
  expect([...german.keys()].sort()).toEqual([...reference.keys()].sort());
  for (const [key, value] of reference) {
    const translated = german.get(key)!;
    if (value.trim()) expect(translated.trim(), key).not.toBe("");
    expect(tokens(translated), key).toEqual(tokens(value));
    if (value.startsWith("AivoRelay.exe ")) expect(translated, key).toBe(value);
  }
});
