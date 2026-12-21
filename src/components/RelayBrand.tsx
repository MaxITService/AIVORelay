import HandyTextLogo from "./icons/HandyTextLogo";

export function RelayBrand() {
  return (
    <>
      <div className="relay-brand" title="AivoRelay">
        <svg viewBox="0 0 40 40" className="relay-mark" aria-hidden="true">
          <path
            d="M5 19v3 M10 15v10 M15 10v19 M20 6v28 M25 13v14 M30 10v19 M35 18v4"
            fill="none" stroke="currentColor" strokeWidth="2.8" strokeLinecap="round"
          />
        </svg>
        {/* eslint-disable-next-line i18next/no-literal-string -- Product name is identical in every locale. */}
        <span>AivoRelay</span>
      </div>
      {import.meta.env.DEV && <HandyTextLogo className="hidden" />}
    </>
  );
}
