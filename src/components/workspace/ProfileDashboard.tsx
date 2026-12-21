import { AudioLines, PanelsTopLeft, Repeat2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { HandyShortcut } from "../settings/HandyShortcut";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { Spectrum } from "./Spectrum";

interface ProfileDashboardProps {
  activeProfileName: string;
  overlayEnabled: boolean;
  onOverlayChange: (enabled: boolean) => void;
}

/** The active profile and its main controls, above the list of profiles. */
export const ProfileDashboard = ({
  activeProfileName,
  overlayEnabled,
  onOverlayChange,
}: ProfileDashboardProps) => {
  const { t } = useTranslation();
  const overlayTitle = t("settings.transcriptionProfiles.showOverlayOnSwitch");

  return (
    <div className="profile-dashboard">
      <section className="voice-hero">
        <Spectrum />
        <div className="voice-caption">
          <AudioLines size={18} aria-hidden="true" />
          {t("workspace.active")}
        </div>
        <h2>{activeProfileName}</h2>
        <HandyShortcut
          shortcutId="transcribe"
          grouped={true}
          descriptionMode="tooltip"
          title={t("settings.transcriptionProfiles.transcribeActiveProfile")}
          description={t(
            "settings.transcriptionProfiles.transcribeActiveProfileDescription",
          )}
        />
      </section>
      <div className="profile-controls">
        <div className="profile-line glass-panel-subtle">
          <Repeat2 aria-hidden="true" />
          <HandyShortcut
            shortcutId="cycle_profile"
            grouped={true}
            descriptionMode="inline"
            title={t("workspace.cycle")}
            description={t(
              "settings.transcriptionProfiles.cycleActiveProfilesShort",
              "Global shortcut to cycle through active profiles",
            )}
          />
        </div>
        <div className="profile-line glass-panel-subtle">
          <PanelsTopLeft aria-hidden="true" />
          <div className="profile-line__text">
            <h3 id="settings-profile-switch-overlay" tabIndex={-1}>
              {overlayTitle}
            </h3>
            <p>
              {t("settings.transcriptionProfiles.showOverlayOnSwitchDescription")}
            </p>
          </div>
          <ToggleSwitch
            checked={overlayEnabled}
            onChange={onOverlayChange}
            ariaLabel={overlayTitle}
          />
        </div>
      </div>
    </div>
  );
};
