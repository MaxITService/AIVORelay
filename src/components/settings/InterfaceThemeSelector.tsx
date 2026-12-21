import React from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { UI_THEMES, useUiThemeStore, type UiTheme } from "@/lib/uiTheme";

interface InterfaceThemeSelectorProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const InterfaceThemeSelector: React.FC<InterfaceThemeSelectorProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
}) => {
  const { t } = useTranslation();
  const theme = useUiThemeStore((state) => state.theme);
  const setTheme = useUiThemeStore((state) => state.setTheme);

  return (
    <SettingContainer
      id="settings-interface-theme"
      title={t("interfaceTheme.title")}
      description={t("interfaceTheme.description")}
      descriptionMode={descriptionMode}
      grouped={grouped}
    >
      <Dropdown
        options={UI_THEMES.map((value) => ({
          value,
          label: t(`interfaceTheme.options.${value}`),
        }))}
        selectedValue={theme}
        onSelect={(value) => setTheme(value as UiTheme)}
        ariaLabel={t("interfaceTheme.title")}
      />
    </SettingContainer>
  );
};
