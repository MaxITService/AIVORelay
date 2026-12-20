import React from "react";
import { useTranslation } from "react-i18next";
import {
  isMoonshineCommunityLicensedModel,
  MOONSHINE_COMMUNITY_LICENSE_URL,
} from "@/lib/moonshineCommunityLicense";

interface MoonshineCommunityLicenseNoticeProps {
  model: {
    id: string;
    is_custom: boolean;
  };
  className?: string;
}

export const MoonshineCommunityLicenseNotice: React.FC<
  MoonshineCommunityLicenseNoticeProps
> = ({ model, className = "" }) => {
  const { t } = useTranslation();

  if (!isMoonshineCommunityLicensedModel(model)) {
    return null;
  }

  return (
    <div
      role="note"
      className={`rounded-lg border border-amber-400/20 bg-amber-400/[0.05] px-3 py-2 ${className}`}
    >
      <p className="text-[11px] leading-snug text-[#c8c0aa]">
        {t(
          "modelSelector.moonshineCommunityLicense.description",
          "Moonshine Community License: commercial use requires registration and is limited to users with up to US$1M annual revenue. Redistribution requires attribution and a license copy.",
        )}
      </p>
      <a
        href={MOONSHINE_COMMUNITY_LICENSE_URL}
        target="_blank"
        rel="noopener noreferrer"
        className="mt-1 inline-block text-[11px] text-amber-200 underline underline-offset-2 hover:text-amber-100"
      >
        {t(
          "modelSelector.moonshineCommunityLicense.fullText",
          "Full license text",
        )}
      </a>
    </div>
  );
};
