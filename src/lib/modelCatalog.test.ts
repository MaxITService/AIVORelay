import { expect, test } from "bun:test";
import { catalog } from "./modelCatalog";

test("policy-excluded model sources are absent from the frontend catalog", () => {
  for (const id of ["gigaam-v4-e2e-rnnt", "gigaam-multilingual-v2-e2e-rnnt"]) {
    expect(catalog.models.some((model) => model.id === id)).toBe(false);
    expect(catalog.getModel(id)).toBeUndefined();
  }
});
