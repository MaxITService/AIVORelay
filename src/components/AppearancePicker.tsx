import { Monitor, Moon, Sun } from "lucide-react";
import { useTranslation } from "react-i18next";
import { setAppearance, useAppearance } from "@/lib/appearance";
import { SettingContainer } from "./ui/SettingContainer";

const choices = [
  ["light", Sun],
  ["dark", Moon],
  ["system", Monitor],
] as const;

export function AppearancePicker() {
  const { t } = useTranslation();
  const preference = useAppearance();
  const title = t("appearance.title");
  return (
    <SettingContainer id="settings-appearance" grouped title={title}
      description={t("appearance.description")} descriptionMode="tooltip">
      <div className="theme-picker" role="group" aria-label={title}>
        {choices.map(([value, Icon]) => (
          <button key={value} type="button" data-choice={value}
            aria-pressed={preference === value} onClick={() => setAppearance(value)}>
            <Icon size={16} aria-hidden="true" />
            {t("appearance." + value)}
          </button>
        ))}
      </div>
    </SettingContainer>
  );
}
