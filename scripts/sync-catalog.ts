// The Rust app compiles a filtered copy of @handy-computer/models' catalog.json
// (src-tauri can't depend on node_modules: cargo-only builds never run bun
// install). Keep the package data intact while excluding model sources blocked
// by project policy from the app's catalog.
//
//   bun run sync:catalog    copy the package's catalog.json into src-tauri
//   bun run check:catalog   fail if the copy differs (CI)
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const source = require.resolve("@handy-computer/models/catalog.json");
const target = fileURLToPath(
  new URL("../src-tauri/src/catalog/catalog.json", import.meta.url),
);
// The package's exports don't expose package.json; it sits beside the catalog.
const { version } = JSON.parse(
  readFileSync(join(dirname(source), "package.json"), "utf8"),
) as { version: string };

const excludedModelIds = new Set([
  "gigaam-v4-e2e-rnnt",
  "gigaam-multilingual-v2-e2e-rnnt",
]);

function matchingEnd(sourceText: string, start: number): number {
  const pairs: Record<string, string> = { "[": "]", "{": "}" };
  const stack: string[] = [];
  let inString = false;
  let escaped = false;

  for (let i = start; i < sourceText.length; i++) {
    const character = sourceText[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') inString = false;
      continue;
    }
    if (character === '"') inString = true;
    else if (character in pairs) stack.push(pairs[character]);
    else if (character === "]" || character === "}") {
      if (stack.pop() !== character) throw new Error("Unbalanced catalog JSON");
      if (stack.length === 0) return i + 1;
    }
  }
  throw new Error("Unclosed catalog JSON value");
}

function skipWhitespace(sourceText: string, start: number): number {
  let i = start;
  while (/\s/.test(sourceText[i] ?? "")) i++;
  return i;
}

function objectEntries(
  sourceText: string,
  property: "models" | "results",
): Array<{ key: string; start: number; end: number }> {
  const propertyPattern = new RegExp(`"${property}"\\s*:\\s*([\\[{])`);
  const match = propertyPattern.exec(sourceText);
  if (!match) throw new Error(`Catalog has no ${property} collection`);
  const open = match.index + match[0].length - 1;
  const close = matchingEnd(sourceText, open) - 1;
  const entries: Array<{ key: string; start: number; end: number }> = [];

  for (let i = open + 1; i < close;) {
    i = skipWhitespace(sourceText, i);
    if (sourceText[i] === ",") {
      i++;
      continue;
    }
    if (i >= close) break;

    if (property === "models") {
      if (sourceText[i] !== "{") throw new Error("Unexpected model catalog entry");
      const end = matchingEnd(sourceText, i);
      const model = JSON.parse(sourceText.slice(i, end)) as { id: string };
      entries.push({ key: model.id, start: i, end });
      i = end;
    } else {
      if (sourceText[i] !== '"') throw new Error("Unexpected results catalog key");
      const start = i;
      let endOfKey = i + 1;
      let escaped = false;
      for (; endOfKey < close; endOfKey++) {
        const character = sourceText[endOfKey];
        if (escaped) escaped = false;
        else if (character === "\\") escaped = true;
        else if (character === '"') break;
      }
      if (endOfKey >= close) throw new Error("Unclosed results catalog key");
      const key = JSON.parse(sourceText.slice(start, endOfKey + 1)) as string;
      const valueStart = skipWhitespace(sourceText, endOfKey + 1);
      if (sourceText[valueStart] !== ":") throw new Error("Malformed results entry");
      const objectStart = skipWhitespace(sourceText, valueStart + 1);
      if (sourceText[objectStart] !== "{") throw new Error("Unexpected results value");
      const end = matchingEnd(sourceText, objectStart);
      entries.push({ key, start, end });
      i = end;
    }
  }
  return entries;
}

function filterCollection(sourceText: string, property: "models" | "results"): string {
  const entries = objectEntries(sourceText, property);
  const removed = entries.map((entry, index) => ({ entry, index }))
    .filter(({ entry }) => excludedModelIds.has(entry.key));
  if (removed.length === 0) return sourceText;

  const edits: Array<{ start: number; end: number }> = [];
  for (let i = 0; i < removed.length;) {
    let last = i;
    while (last + 1 < removed.length && removed[last + 1].index === removed[last].index + 1) last++;
    const firstIndex = removed[i].index;
    const lastIndex = removed[last].index;
    const removesLastEntry = lastIndex === entries.length - 1;
    const start = removesLastEntry && firstIndex > 0
      ? entries[firstIndex - 1].end
      : entries[firstIndex].start;
    const end = removesLastEntry ? entries[lastIndex].end : entries[lastIndex + 1].start;
    edits.push({ start, end });
    i = last + 1;
  }

  let filtered = sourceText;
  for (const edit of edits.sort((a, b) => b.start - a.start)) {
    filtered = filtered.slice(0, edit.start) + filtered.slice(edit.end);
  }
  return filtered;
}

const sourceText = readFileSync(source, "utf8");
const expectedText = filterCollection(filterCollection(sourceText, "models"), "results");
const parsed = JSON.parse(expectedText) as {
  models: Array<{ id: string }>;
  results: Record<string, unknown>;
};
const expected = Buffer.from(expectedText);
if (parsed.models.some(({ id }) => excludedModelIds.has(id))) {
  throw new Error("A policy-excluded model remains in the bundled catalog");
}
if (Object.keys(parsed.results).some((id) => excludedModelIds.has(id))) {
  throw new Error("A policy-excluded model result remains in the bundled catalog");
}
// Only a missing copy counts as "differs"; any other read error is rethrown
// rather than overwriting a file that couldn't be read.
let current: Buffer | undefined;
try {
  current = readFileSync(target);
} catch (e) {
  if ((e as NodeJS.ErrnoException).code !== "ENOENT") throw e;
}

if (current?.equals(expected)) {
  console.log(`catalog.json matches filtered @handy-computer/models@${version}`);
} else if (process.argv.includes("--check")) {
  console.error(
    `src-tauri/src/catalog/catalog.json differs from the filtered @handy-computer/models@${version}; run \`bun run sync:catalog\``,
  );
  process.exit(1);
} else {
  writeFileSync(target, expected);
  console.log(`catalog.json synced from filtered @handy-computer/models@${version}`);
}
