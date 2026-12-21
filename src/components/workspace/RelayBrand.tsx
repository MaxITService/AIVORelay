import HandyTextLogo from "../icons/HandyTextLogo";
import logoMark from "../../assets/logo_mark.png?inline";

/** The logo at the top of the sidebar; its mark alone when the sidebar is narrow. */
export const RelayBrand = () => (
  <div className="relay-brand">
    <HandyTextLogo />
    <img
      src={logoMark}
      alt=""
      className="relay-brand__mark"
      draggable={false}
    />
  </div>
);
