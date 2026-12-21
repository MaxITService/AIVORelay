import React from "react";
import { useTranslation } from "react-i18next";
import { Download } from "lucide-react";
import type { ModelInfo } from "@/bindings";
import { formatModelSize } from "../../lib/utils/format";
import {
  getTranslatedModelName,
  getTranslatedModelDescription,
} from "../../lib/utils/modelTranslation";
import Badge from "../ui/Badge";
import { ModelReleaseDate } from "../shared/ModelReleaseDate";
import { MoonshineCommunityLicenseNotice } from "../shared/MoonshineCommunityLicenseNotice";
import { inferPrecision } from "../settings/models/ModelMetadataPanel";
import { missingModelLanguages } from "./modelLanguages";
import type { RecommendationRole } from "./modelRecommendations";
import { modelLanguageGrades } from "./modelGrades";

interface ModelCardProps {
  model: ModelInfo;
  variant?: "default" | "featured";
  disabled?: boolean;
  modelLanguages?: string[];
  recommendationRole?: RecommendationRole;
  className?: string;
  onSelect: (model: ModelInfo) => void;
}

const ModelCard: React.FC<ModelCardProps> = ({
  model,
  variant = "default",
  disabled = false,
  modelLanguages = [],
  recommendationRole,
  className = "",
  onSelect,
}) => {
  const { t } = useTranslation();
  const isFeatured = variant === "featured";

  // Get translated model name and description
  const displayName = getTranslatedModelName(model, t);
  const displayDescription = getTranslatedModelDescription(model, t);
  // Alternate quants found on disk already carry the quant in their name.
  const precision = inferPrecision(model);
  const quantLabel =
    precision && !displayName.includes(precision) ? precision : null;
  const missingLanguages = missingModelLanguages(model.supported_languages, modelLanguages);
  const grades = modelLanguageGrades(model, modelLanguages);

  const baseButtonClasses =
    "flex justify-between items-center rounded-xl p-4 px-5 text-start transition-all duration-200 disabled:opacity-40 disabled:cursor-not-allowed focus:outline-none focus:ring-2 focus:ring-(--accent,#ff4d8d)/30 active:scale-[0.98] cursor-pointer group";

  const variantClasses = isFeatured
    ? "glass-panel border border-(--accent,#ff4d8d)/30 hover:border-(--accent,#ff4d8d)/50 hover:shadow-[0_8px_32px_rgba(255,77,141,0.2)] multi:hover:shadow-[0_8px_32px_color-mix(in_srgb,var(--accent)_20%,transparent)] hover:-translate-y-0.5 disabled:hover:border-(--accent,#ff4d8d)/30 disabled:hover:shadow-none disabled:hover:translate-y-0"
    : "glass-panel-subtle hover:border-(--line,#3d3d3d) hover:shadow-[0_8px_24px_rgba(0,0,0,0.5)] hover:-translate-y-0.5 disabled:hover:border-(--line-faint,#282828) disabled:hover:shadow-none disabled:hover:translate-y-0";

  return (
  <>
    <button
      onClick={() => onSelect(model)}
      disabled={disabled}
      className={[baseButtonClasses, variantClasses, className]
        .filter(Boolean)
        .join(" ")}
      type="button"
    >
      <div className="flex flex-col">
        <div className="flex items-center gap-3">
          <ModelReleaseDate
            modelId={model.id}
            className="text-[10px] text-(--ink-4,#6b6b6b)"
          />
          <h3 className="text-lg font-semibold text-(--ink,#f5f5f5) group-hover:text-(--accent,#ff4d8d) transition-colors">
            {displayName}
            {quantLabel && (
              <span className="ms-1.5 text-[10px] font-normal text-(--ink-4,#6b6b6b)">
                ({quantLabel})
              </span>
            )}
          </h3>
          {model.is_downloaded ? (
            <Badge variant="secondary">{t("modelSelector.modelReady")}</Badge>
          ) : (
            <DownloadSize sizeMb={Number(model.size_mb)} />
          )}
          {isFeatured && (
            <Badge variant="primary">{recommendationRole === "fast"
              ? t("onboarding.modelLanguages.faster", "Faster")
              : recommendationRole === "accurate"
                ? t("onboarding.modelLanguages.moreAccurate", "More accurate")
                : t("onboarding.recommended")}</Badge>
          )}
          {model.is_custom && (
            <Badge variant="secondary">{t("modelSelector.custom")}</Badge>
          )}
        </div>
        <p className="text-(--ink-3,#a0a0a0) text-sm leading-relaxed mt-1">
          {displayDescription}
        </p>
        {modelLanguages.length > 0 && model.supported_languages.length > 0 && (
          <p className="text-xs text-(--ink-3,#a0a0a0) mt-1">
            {missingLanguages.length
              ? t("onboarding.modelLanguages.missing", { defaultValue: "Not listed for: {{languages}}", languages: missingLanguages.join(", ") })
              : t("onboarding.modelLanguages.covered", "Lists all chosen languages")}
          </p>
        )}
        {grades.length > 0 && (
          <div className="mt-2 text-xs text-(--ink-3,#a0a0a0)">
            <span>{t("onboarding.modelLanguages.benchmarks", "Language benchmark grades")}: </span>
            {grades.map((grade, index) => (
              <span key={grade.language} className="inline-block me-2">
                {grade.language}: {grade.kind === "measured" ? grade.label : grade.kind === "unmeasured"
                  ? t("onboarding.modelLanguages.unmeasured", "not measured")
                  : t("onboarding.modelLanguages.unsupported", "not supported")}{index < grades.length - 1 ? ";" : ""}
              </span>
            ))}
          </div>
        )}
      </div>

      {(model.accuracy_score > 0 || model.speed_score > 0) && (
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <p className="text-xs text-(--ink-4,#6b6b6b) w-24 text-end">
              {t("onboarding.modelCard.accuracy")}
            </p>
            <div className="w-20 h-1.5 bg-(--raised,#2b2b2b) rounded-full overflow-hidden">
              <div
                className="h-full bg-gradient-to-r multi:bg-(--accent) from-[#ff4d8d] to-[#9b5de5] rounded-full transition-all duration-300 multi:bg-none"
                style={{ width: `${model.accuracy_score * 100}%` }}
              />
            </div>
          </div>
          <div className="flex items-center gap-2">
            <p className="text-xs text-(--ink-4,#6b6b6b) w-24 text-end">
              {t("onboarding.modelCard.speed")}
            </p>
            <div className="w-20 h-1.5 bg-(--raised,#2b2b2b) rounded-full overflow-hidden">
              <div
                className="h-full bg-gradient-to-r multi:bg-(--accent) from-[#ff4d8d] to-[#9b5de5] rounded-full transition-all duration-300 multi:bg-none"
                style={{ width: `${model.speed_score * 100}%` }}
              />
            </div>
          </div>
        </div>
      )}
    </button>
    <MoonshineCommunityLicenseNotice model={model} className="mt-2" />
  </>
  );
};

const DownloadSize = ({ sizeMb }: { sizeMb: number }) => {
  const { t } = useTranslation();

  return (
    <div className="flex items-center gap-1.5 text-xs text-(--ink-4,#6b6b6b) tabular-nums">
      <Download
        aria-hidden="true"
        className="h-3.5 w-3.5 text-(--ink-5,#4a4a4a)"
        strokeWidth={1.75}
      />
      <span className="sr-only">{t("modelSelector.downloadSize")}</span>
      <span className="font-medium text-(--ink-3,#a0a0a0)">
        {formatModelSize(sizeMb)}
      </span>
    </div>
  );
};

export default ModelCard;
