import { createContext } from "react";

/** Name shown on the section header, so a group does not repeat it as its title. */
export const StageTitleContext = createContext<string | null>(null);
