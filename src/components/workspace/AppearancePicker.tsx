import { Monitor, Moon, Sun } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useUiThemeStore, type Appearance } from "@/lib/uiTheme";
import { SettingContainer } from "../ui/SettingContainer";

const CHOICES: ReadonlyArray<[Appearance, typeof Sun]> = [
  ["light", Sun],
  ["dark", Moon],
  ["system", Monitor],
];

export const AppearancePicker = () => {
  const { t } = useTranslation();
  const appearance = useUiThemeStore((state) => state.appearance);
  const setAppearance = useUiThemeStore((state) => state.setAppearance);
  const title = t("appearance.title");

  return (
    <SettingContainer
      id="settings-appearance"
      grouped
      title={title}
      description={t("appearance.description")}
      descriptionMode="tooltip"
    >
      <div className="theme-picker" role="group" aria-label={title}>
        {CHOICES.map(([value, Icon]) => (
          <button
            key={value}
            type="button"
            data-choice={value}
            aria-pressed={appearance === value}
            onClick={() => setAppearance(value)}
          >
            <Icon size={16} aria-hidden="true" />
            {t(`appearance.${value}`)}
          </button>
        ))}
      </div>
    </SettingContainer>
  );
};
