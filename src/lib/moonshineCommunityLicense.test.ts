import { describe, expect, test } from "bun:test";
import { isMoonshineCommunityLicensedModel } from "./moonshineCommunityLicense";

describe("Moonshine Community License model matching", () => {
  test("matches only the twelve non-English Base and Tiny catalog models", () => {
    const licensedModelIds = [
      "moonshine-base-ar",
      "moonshine-base-ja",
      "moonshine-base-ko",
      "moonshine-base-uk",
      "moonshine-base-vi",
      "moonshine-base-zh",
      "moonshine-tiny-ar",
      "moonshine-tiny-ja",
      "moonshine-tiny-ko",
      "moonshine-tiny-uk",
      "moonshine-tiny-vi",
      "moonshine-tiny-zh",
    ];

    for (const id of licensedModelIds) {
      expect(isMoonshineCommunityLicensedModel({ id, is_custom: false })).toBe(true);
    }

    for (const id of [
      "moonshine-base",
      "moonshine-tiny",
      "moonshine-base-es",
      "moonshine-streaming-tiny",
      "moonshine-base-ar-custom",
      "whisper-base",
    ]) {
      expect(isMoonshineCommunityLicensedModel({ id, is_custom: false })).toBe(false);
    }

    expect(
      isMoonshineCommunityLicensedModel({
        id: "moonshine-base-ar",
        is_custom: true,
      }),
    ).toBe(false);
  });
});
