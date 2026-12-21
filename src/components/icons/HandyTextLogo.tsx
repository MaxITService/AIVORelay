import { t as uiText } from "i18next";
import { exit } from "@tauri-apps/plugin-process";
import logoMarkUrl from "../../assets/logo_mark.png?inline";

const PRODUCT_NAME = "AivoRelay";

interface HandyTextLogoProps {
  size?: "sm" | "lg";
}

const HandyTextLogo = ({ size = "sm" }: HandyTextLogoProps) => {
  const isLarge = size === "lg";

  const handleDevModeDoubleClick = async () => {
    try {
      await exit(0);
    } catch (err) {
      console.error("Failed to exit app:", err);
    }
  };

  return (
    <div
      className={`flex items-center ${isLarge ? "flex-col gap-3" : "gap-2.5"}`}
    >
      <img
        src={logoMarkUrl}
        alt=""
        className={`w-auto ${isLarge ? "h-24" : "h-10"}`}
      />
      <div className={isLarge ? "text-center" : undefined}>
        <span
          className={`block font-display font-semibold leading-none text-ink ${isLarge ? "text-4xl" : "text-xl"}`}
        >
          {PRODUCT_NAME}
        </span>
        {import.meta.env.DEV && (
          <span
            className="mt-1 block cursor-pointer select-none text-xs font-semibold text-orange-400 transition-colors hover:text-orange-300"
            onDoubleClick={handleDevModeDoubleClick}
            title={uiText("uiText.Double_click_to_exit_app_d4b77cc")}
          >
            {uiText("uiText.Dev_Mode_78cb84c")}
          </span>
        )}
      </div>
    </div>
  );
};

export default HandyTextLogo;
