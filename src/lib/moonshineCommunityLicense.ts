export const MOONSHINE_COMMUNITY_LICENSE_URL =
  "https://github.com/moonshine-ai/moonshine/blob/main/LICENSE";

const MOONSHINE_COMMUNITY_LICENSED_MODEL_IDS = new Set([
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
]);

export function isMoonshineCommunityLicensedModel(model: {
  id: string;
  is_custom: boolean;
}): boolean {
  return !model.is_custom && MOONSHINE_COMMUNITY_LICENSED_MODEL_IDS.has(model.id);
}
