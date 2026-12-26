import { expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  LOW_MEMORY_OVERLAY_DESIGNS,
  type LowMemoryOverlayDesign,
} from "@/stores/settingsStore";
import { advancedSearchEntries } from "../advanced/searchEntries";
import {
  createDelayedSave,
  createPreviewQueue,
  updateVisibleDesigns,
  LOW_MEMORY_OVERLAY_GROUPS,
  MAX_CONCURRENT_PREVIEW_REQUESTS,
} from "./LowMemoryOverlayDesign";
import { userInterfaceSearchEntries } from "./searchEntries";

const LOCALES_DIR = join(import.meta.dir, "..", "..", "..", "i18n", "locales");

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  return { promise, resolve, reject };
}

test("low-memory overlay groups cover all 20 designs in the exact order", () => {
  const flattened = LOW_MEMORY_OVERLAY_GROUPS.flatMap((group) => [...group.designs]);
  expect(flattened).toEqual([
    "neon_bars",
    "light_ink",
    "ember_bars",
    "dot_matrix",
    "vu_meter",
    "ribbon",
    "flow_wave",
    "paper_wave",
    "aurora",
    "heartbeat",
    "phosphor",
    "helix",
    "pulse_orb",
    "halo_ring",
    "ripple",
    "eclipse",
    "liquid_blob",
    "tiny_dot",
    "hairline",
    "constellation",
  ]);
  expect(flattened).toEqual([...LOW_MEMORY_OVERLAY_DESIGNS]);
  expect(new Set(flattened).size).toBe(20);
});

test("all 14 locales define headings and all 20 low-memory overlay designs", () => {
  const locales = readdirSync(LOCALES_DIR, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort();
  expect(locales.length).toBe(14);

  for (const locale of locales) {
    const json = JSON.parse(
      readFileSync(join(LOCALES_DIR, locale, "translation.json"), "utf8"),
    ) as {
      settings: {
        userInterface: {
          lowMemoryOverlay: Record<string, unknown>;
        };
      };
    };
    const section = json.settings.userInterface.lowMemoryOverlay;
    const groups = section.groups as Record<string, string>;
    for (const group of LOW_MEMORY_OVERLAY_GROUPS) {
      expect(groups?.[group.id]?.trim(), `${locale}.groups.${group.id}`).toBeTruthy();
    }
    for (const design of LOW_MEMORY_OVERLAY_DESIGNS) {
      const entry = section[design] as { name?: string; description?: string } | undefined;
      expect(entry?.name?.trim(), `${locale}.${design}.name`).toBeTruthy();
      expect(entry?.description?.trim(), `${locale}.${design}.description`).toBeTruthy();
    }
  }
});

test("search entry includes English and Russian names for all 20 designs", () => {
  const entry = userInterfaceSearchEntries.find(
    (item) => item.id === "low-memory-overlay-design",
  );
  expect(entry).toBeDefined();
  const keywords = new Set(entry!.keywords.map((k) => k.toLowerCase()));

  for (const locale of ["en", "ru"] as const) {
    const json = JSON.parse(
      readFileSync(join(LOCALES_DIR, locale, "translation.json"), "utf8"),
    ) as {
      settings: {
        userInterface: {
          lowMemoryOverlay: Record<string, { name?: string }>;
        };
      };
    };
    for (const design of LOW_MEMORY_OVERLAY_DESIGNS) {
      const name = json.settings.userInterface.lowMemoryOverlay[design].name!.toLowerCase();
      expect(keywords.has(name), `missing ${locale} keyword "${name}"`).toBe(true);
    }
  }
});

test("a card scrolled through in one observer batch releases its preview", () => {
  const target = { dataset: { design: "ribbon" } } as unknown as HTMLElement;
  const visible = updateVisibleDesigns({ neon_bars: true }, [
    { target, isIntersecting: true },
    { target, isIntersecting: false },
  ]);
  expect(visible).toEqual({ neon_bars: true, ribbon: false });
});

test("preview queue limits concurrency to 2, deduplicates, tolerates failures, and cancels on dispose", async () => {
  const pending = new Map<LowMemoryOverlayDesign, ReturnType<typeof deferred<string>>>();
  const started: LowMemoryOverlayDesign[] = [];
  let inFlight = 0;
  let peakInFlight = 0;

  const queue = createPreviewQueue(async (design) => {
    started.push(design);
    inFlight += 1;
    peakInFlight = Math.max(peakInFlight, inFlight);
    const gate = deferred<string>();
    pending.set(design, gate);
    try {
      return await gate.promise;
    } finally {
      inFlight -= 1;
    }
  }, MAX_CONCURRENT_PREVIEW_REQUESTS);

  const delivered: Array<[LowMemoryOverlayDesign, string]> = [];
  const onResult = (design: LowMemoryOverlayDesign, value: string) => {
    delivered.push([design, value]);
  };

  queue.enqueue("neon_bars", onResult);
  queue.enqueue("neon_bars", onResult); // duplicate ignored
  queue.enqueue("light_ink", onResult);
  queue.enqueue("ember_bars", onResult);
  queue.enqueue("dot_matrix", onResult);
  queue.enqueue("vu_meter", onResult);

  expect(started).toEqual(["neon_bars", "light_ink"]);
  expect(peakInFlight).toBe(2);

  const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

  // One failure must not stall the queue.
  pending.get("neon_bars")!.reject(new Error("boom"));
  await flush();
  expect(started).toEqual(["neon_bars", "light_ink", "ember_bars"]);
  expect(peakInFlight).toBe(2);

  pending.get("light_ink")!.resolve("img-light");
  await flush();
  expect(delivered).toEqual([["light_ink", "img-light"]]);
  expect(started).toEqual(["neon_bars", "light_ink", "ember_bars", "dot_matrix"]);

  // Disposing stops queued work and drops late completions.
  queue.dispose();
  pending.get("ember_bars")!.resolve("img-ember");
  pending.get("dot_matrix")!.resolve("img-dot");
  await flush();
  expect(delivered).toEqual([["light_ink", "img-light"]]);
  expect(started).toEqual(["neon_bars", "light_ink", "ember_bars", "dot_matrix"]);
});

test("all locales have the same low-memory overlay keys and link tags as English", () => {
  const texts = (locale: string) => {
    const { settings } = JSON.parse(
      readFileSync(join(LOCALES_DIR, locale, "translation.json"), "utf8"),
    );
    const found: Record<string, string> = {};
    const collect = (value: unknown, path: string) => {
      if (typeof value === "string") {
        found[path] = (value.match(/<\/?\w+>/g) ?? []).join("");
        return;
      }
      for (const [key, child] of Object.entries(value as object)) collect(child, `${path}.${key}`);
    };
    collect(settings.userInterface.lowMemoryOverlay, "lowMemoryOverlay");
    return found;
  };
  const english = texts("en");
  expect(english["lowMemoryOverlay.description"]).toBe("<mode></mode>");
  expect(english["lowMemoryOverlay.disabled"]).toBe("<toggle></toggle>");
  for (const locale of readdirSync(LOCALES_DIR)) {
    expect(texts(locale), locale).toEqual(english);
  }
});

test("low-memory overlay search entries point to ids that exist", () => {
  const source = ["LowMemoryOverlayDesign.tsx", "../NeverLaunchWebView.tsx"]
    .map((file) => readFileSync(join(import.meta.dir, file), "utf8"))
    .join("");
  const ids = [...userInterfaceSearchEntries, ...advancedSearchEntries]
    .map((entry) => entry.id)
    .filter((id) => id.startsWith("low-memory-overlay-"));
  expect(ids.length).toBe(4);
  for (const id of ids) expect(source).toContain(`id="${id}"`);
});

test("delayed save keeps only the last value and flush does not lose or repeat it", async () => {
  const saved: string[] = [];
  const gate = deferred<void>();
  const delayed = createDelayedSave((value: string) => {
    saved.push(value);
    return gate.promise;
  }, 5);

  await delayed.flush();
  expect(saved).toEqual([]);

  delayed.schedule("#000001");
  delayed.schedule("#000002");
  void delayed.flush();
  expect(saved).toEqual(["#000002"]);

  // A second flush waits for the save in progress.
  let finished = false;
  const waiting = delayed.flush().then(() => {
    finished = true;
  });
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(saved).toEqual(["#000002"]);
  expect(finished).toBe(false);
  gate.resolve();
  await waiting;

  delayed.schedule("");
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(saved).toEqual(["#000002", ""]);
});
