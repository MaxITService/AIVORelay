import { describe, expect, it } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import enTranslation from "@/i18n/locales/en/translation.json";
import { getShortcutSettingsSection } from "@/lib/shortcutAnchors";
import { SETTINGS_SEARCH_ENTRIES } from "./settingsSearchCatalog";
import type { SettingsSearchEntry } from "./settingsSearchTypes";

const SRC_ROOT = resolve(import.meta.dir, "../..");

/**
 * Anchors built at runtime. Each one still has to be traceable to source: `template` must appear
 * there, and so must the variable part (first capture group) as a quoted string.
 */
const DYNAMIC_ANCHORS: ReadonlyArray<{
  pattern: RegExp;
  template: (match: RegExpExecArray) => string;
}> = [
  {
    pattern: /^transcription-profile-(default)$/,
    template: () => 'PROFILE_ANCHOR_PREFIX = "transcription-profile-"',
  },
  {
    pattern: /^settings-chinese-script-(default)$/,
    template: () => "id={`settings-chinese-script-${scopeKey}`}",
  },
  {
    pattern: /^(post_process|ai_replace)-(thinking|thinking-budget)$/,
    template: (match) => `id={\`\${settingPrefix}-${match[2]}\`}`,
  },
  {
    pattern: /^(post_processing|ai_replace)-llm-(provider|base-url|api-key|model)$/,
    template: (match) => `id={\`\${apiKeyFeature}-llm-${match[2]}\`}`,
  },
  {
    pattern: /^settings-selected-text-(history|presets|help)-tab$/,
    template: () => "id={`settings-selected-text-${id}-tab`}",
  },
  {
    pattern: /^tts-(interactive|files)-(ai-cleanup|ai-cleanup-benchmark)$/,
    template: (match) => `id={\`tts-\${mode}-${match[2]}\`}`,
  },
  {
    pattern: /^tts-(interactive|file)-history$/,
    template: () => "id={`tts-${scope}-history`}",
  },
];

function resolveLocaleKey(obj: unknown, key: string): string | undefined {
  let current: unknown = obj;
  for (const segment of key.split(".")) {
    if (
      current === null ||
      typeof current !== "object" ||
      !(segment in current)
    ) {
      return undefined;
    }
    current = (current as Record<string, unknown>)[segment];
  }
  return typeof current === "string" && current.length > 0
    ? current
    : undefined;
}

function collectComponentSource(dir: string, acc: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const fullPath = join(dir, name);
    if (statSync(fullPath).isDirectory()) {
      collectComponentSource(fullPath, acc);
    } else if (
      /\.(ts|tsx)$/.test(name) &&
      !/\.test\.tsx?$/.test(name) &&
      name !== "searchEntries.ts"
    ) {
      acc.push(readFileSync(fullPath, "utf8"));
    }
  }
  return acc;
}

const settingsSource = [
  ...collectComponentSource(join(SRC_ROOT, "components")),
  ...collectComponentSource(join(SRC_ROOT, "lib")),
].join("\n");
const componentSource = collectComponentSource(
  join(SRC_ROOT, "components"),
).join("\n");
const profileOutputSource = readFileSync(
  join(SRC_ROOT, "components/settings/ProfileOutputSettings.tsx"),
  "utf8",
);

const escapeRegExp = (value: string): string =>
  value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const isQuotedIn = (source: string, value: string): boolean =>
  new RegExp(`["'\`]${escapeRegExp(value)}["'\`]`).test(source);

/** Quoted strings inside `id=...` / `...Id=...` JSX props and `..._ANCHOR_ID` constants. */
const renderedLiteralIds = new Set(
  [
    ...settingsSource.matchAll(
      /\b(?:id|[A-Za-z]+Id)=("[^"]*"|\{[^{}]*\})|_ANCHOR_ID\s*=\s*("[^"]*")/g,
    ),
  ].flatMap((match) =>
    [...(match[1] ?? match[2]).matchAll(/["'`]([^"'`]+)["'`]/g)].map(
      (literal) => literal[1],
    ),
  ),
);

/** True only when the sources render an element with this exact id, not when they merely mention it. */
function anchorIsRendered(anchor: string): boolean {
  if (anchor.startsWith("shortcut-")) {
    return isQuotedIn(componentSource, anchor.slice("shortcut-".length));
  }

  const profileOutput = /^profile-output-default-(.+)$/.exec(anchor);
  if (profileOutput) {
    const suffix = profileOutput[1];
    return (
      profileOutputSource.includes(
        `id={\`profile-output-\${scopeKey}-${suffix}\`}`,
      ) || isQuotedIn(profileOutputSource, suffix)
    );
  }
  if (anchor === "profile-output-default") {
    return profileOutputSource.includes("id={`profile-output-${scopeKey}`}");
  }

  for (const { pattern, template } of DYNAMIC_ANCHORS) {
    const match = pattern.exec(anchor);
    if (match) {
      return (
        settingsSource.includes(template(match)) &&
        isQuotedIn(settingsSource, match[1])
      );
    }
  }

  return renderedLiteralIds.has(anchor);
}

describe("settings search catalog integrity", () => {
  it("uses unique non-empty ids", () => {
    const seen = new Set<string>();
    const duplicates: string[] = [];

    for (const entry of SETTINGS_SEARCH_ENTRIES) {
      expect(entry.id.trim().length).toBeGreaterThan(0);
      if (seen.has(entry.id)) {
        duplicates.push(entry.id);
      }
      seen.add(entry.id);
    }

    expect(duplicates).toEqual([]);
  });

  it("resolves every entry labelKey, groupLabelKey, and unavailableReasonKey in English", () => {
    const missing: string[] = [];

    for (const entry of SETTINGS_SEARCH_ENTRIES) {
      if (!resolveLocaleKey(enTranslation, entry.labelKey)) {
        missing.push(`${entry.id}.labelKey=${entry.labelKey}`);
      }
      if (
        entry.groupLabelKey &&
        !resolveLocaleKey(enTranslation, entry.groupLabelKey)
      ) {
        missing.push(`${entry.id}.groupLabelKey=${entry.groupLabelKey}`);
      }
      if (
        entry.unavailableReasonKey &&
        !resolveLocaleKey(enTranslation, entry.unavailableReasonKey)
      ) {
        missing.push(
          `${entry.id}.unavailableReasonKey=${entry.unavailableReasonKey}`,
        );
      }
    }

    expect(missing).toEqual([]);
  });

  it("references only anchors that the settings UI renders", () => {
    const missingAnchors: string[] = [];
    for (const entry of SETTINGS_SEARCH_ENTRIES as readonly SettingsSearchEntry[]) {
      for (const field of ["anchor", "expandAnchor", "fallbackAnchor"] as const) {
        const value = entry[field];
        if (value && !anchorIsRendered(value)) {
          missingAnchors.push(`${entry.id}.${field}=${value}`);
        }
      }
    }

    expect(missingAnchors).toEqual([]);
  });

  it("does not accept anchors that are only a prefix or a lookalike of a rendered id", () => {
    expect(anchorIsRendered("settings-annotate-screenshot")).toBe(true);
    for (const bogus of [
      "settings-annotate",
      "shortcut-annotate_screenshots",
      "profile-output-default-paste",
      "tts-files-history",
    ]) {
      expect({ bogus, rendered: anchorIsRendered(bogus) }).toEqual({
        bogus,
        rendered: false,
      });
    }
  });

  it("sends shortcut entries to the section that owns the shortcut", () => {
    const misplaced = (SETTINGS_SEARCH_ENTRIES as readonly SettingsSearchEntry[])
      .filter(
        ({ anchor, section }) =>
          anchor?.startsWith("shortcut-") &&
          getShortcutSettingsSection(anchor.slice("shortcut-".length)) !==
            section,
      )
      .map(({ id }) => id);

    expect(misplaced).toEqual([]);
  });
});
