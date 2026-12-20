import { expect, test } from "bun:test";
import { catalog } from "@handy-computer/models";

const gigaamModels = [
  {
    id: "gigaam-v4-e2e-rnnt",
    repository: "handy-computer/gigaam-v4-e2e-rnnt-gguf",
    revision: "442d9ac7b0e71f6db48ad8021600a51bf48509c8",
    filename: "gigaam-v4-e2e-rnnt-Q8_0.gguf",
    size: 255076352,
    sha256: "debd6179b9948beba5c60c0944285e577f732610dd50dee1233884e4b46e3e29",
  },
  {
    id: "gigaam-multilingual-v2-e2e-rnnt",
    repository: "handy-computer/gigaam-multilingual-v2-e2e-rnnt-gguf",
    revision: "900498822f139362454a97a487a9e9778ca57b01",
    filename: "gigaam-multilingual-v2-e2e-rnnt-Q8_0.gguf",
    size: 827548800,
    sha256: "7918692c4479aef98a73df426df7d0487919676880f5ce667d8c484413cfaf03",
  },
] as const;

test("GigaAM GGUF catalog entries retain MIT licensing and pinned Q8_0 metadata", () => {
  for (const expected of gigaamModels) {
    const model = catalog.getModel(expected.id);
    expect(model).toBeDefined();
    expect(model?.repository).toBe(expected.repository);
    expect(model?.revision).toBe(expected.revision);
    expect(model?.license).toBe("mit");
    expect(model?.quant).toBe("Q8_0");
    expect(model?.files.Q8_0).toEqual({
      filename: expected.filename,
      size: expected.size,
      sha256: expected.sha256,
    });
  }
});
