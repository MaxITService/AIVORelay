import React from "react";
import { useIsMulticolor } from "@/lib/uiTheme";
import "./Keycaps.css";

interface KeycapsProps {
  /** Text from formatKeyCombination, for example "Right Ctrl + F8". */
  combination: string;
}

/**
 * A shortcut drawn as the keys to press; plain text in the default theme. Reads
 * as plain text to assistive tech either way.
 */
export const Keycaps: React.FC<KeycapsProps> = ({ combination }) => {
  if (!useIsMulticolor()) return combination;

  return (
    <span className="keycaps">
      {combination.split(" + ").map((key, index) => (
        <React.Fragment key={`${index}-${key}`}>
          {index > 0 && <span className="keycaps__plus"> + </span>}
          <kbd className="keycap">{key}</kbd>
        </React.Fragment>
      ))}
    </span>
  );
};
