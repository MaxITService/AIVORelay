import { createCatalog } from "@handy-computer/models";
import bundled from "../../src-tauri/src/catalog/catalog.json";

// Reuse Handy's catalog logic with AivoRelay's policy-filtered catalog data.
export const catalog = createCatalog(
  bundled as unknown as Parameters<typeof createCatalog>[0],
);
