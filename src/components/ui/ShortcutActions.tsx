import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { formatKeyCombination, type OSType } from "@/lib/utils/keyboard";
import { shortcutActions } from "@/lib/shortcutActions";
import { ResetButton } from "./ResetButton";
import { Tooltip } from "./Tooltip";

interface ShortcutActionsProps {
  value: string;
  defaultValue?: string;
  osType: OSType;
  disabled?: boolean;
  onClear: () => void;
  onReset: () => void;
}

export const ShortcutActions = ({
  value, defaultValue = "", osType, disabled, onClear, onReset,
}: ShortcutActionsProps) => {
  const { t } = useTranslation();
  const { canClear, canReset } = shortcutActions(value, defaultValue);
  const clearLabel = t("shortcutActions.clear");
  const resetLabel = t("shortcutActions.reset", {
    shortcut: formatKeyCombination(defaultValue, osType),
  });

  // Keep the key picker and each action in place as assignments change.
  return (
    <div className="grid shrink-0 grid-cols-[32px_32px]">
      {canClear && (
        <Tooltip className="inline-flex" content={clearLabel}>
          <ResetButton onClick={onClear} disabled={disabled} ariaLabel={clearLabel}>
            <X size={18} aria-hidden="true" />
          </ResetButton>
        </Tooltip>
      )}
      {canReset && (
        <Tooltip className="col-start-2 inline-flex" content={resetLabel}>
          <ResetButton onClick={onReset} disabled={disabled} ariaLabel={resetLabel} />
        </Tooltip>
      )}
    </div>
  );
};
