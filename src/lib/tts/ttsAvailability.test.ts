import { expect, test } from "bun:test";
import Select from "react-select/base";
import { ttsSelectionOption } from "./ttsAvailability";
import { TTS_PROVIDER_OPTIONS } from "./ttsProviderMetadata";

test("only Edge and its presets are disabled in the TTS selectors", () => {
  const reason = "Waiting for a library update";
  const options = TTS_PROVIDER_OPTIONS.map(({ value, label }) => ({
    value,
    ...ttsSelectionOption(value, label, reason),
  }));
  const disabled = options.filter(Select.defaultProps.isOptionDisabled);
  expect(disabled.map((option) => option.value)).toEqual(["edge"]);
  expect(disabled[0].label).toContain(reason);
  expect(ttsSelectionOption("edge", "My preset", reason)).toEqual({
    label: `My preset — ${reason}`,
    isDisabled: true,
  });
  expect(ttsSelectionOption("windows", "My preset", reason)).toEqual({
    label: "My preset",
    isDisabled: false,
  });
});
