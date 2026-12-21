import { Toaster } from "sonner";
import { useResolvedAppearance } from "@/lib/uiTheme";

export const ThemedToaster = () => (
  <Toaster
    theme={useResolvedAppearance()}
    toastOptions={{
      style: {
        background: "var(--raised, rgba(26, 26, 26, 0.98))",
        border: "1px solid var(--line-strong, #333333)",
        color: "var(--ink, #f5f5f5)",
        backdropFilter: "blur(12px)",
      },
    }}
  />
);
