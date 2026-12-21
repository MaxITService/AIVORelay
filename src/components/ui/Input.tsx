import React from "react";

interface InputProps extends React.InputHTMLAttributes<HTMLInputElement> {
  variant?: "default" | "compact";
}

export const Input: React.FC<InputProps> = ({
  className = "",
  variant = "default",
  disabled,
  ...props
}) => {
  const baseClasses =
    "text-sm font-medium bg-well border border-line rounded-lg text-ink placeholder-ink-4 transition-all duration-200";

  const interactiveClasses = disabled
    ? "opacity-50 cursor-not-allowed bg-panel/60 border-line-faint"
    : "hover:border-line-strong focus:outline-none focus:border-accent focus:shadow-[0_0_0_2px_color-mix(in_srgb,var(--color-accent)_20%,transparent)]";

  const variantClasses = {
    default: "px-3 py-2",
    compact: "px-2 py-1.5",
  } as const;

  return (
    <input
      className={`${baseClasses} ${variantClasses[variant]} ${interactiveClasses} ${className}`}
      disabled={disabled}
      {...props}
    />
  );
};
