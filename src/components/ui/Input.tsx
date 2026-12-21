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
    "text-sm font-medium bg-[#1e1e1e]/80 multi:bg-(--well) border border-(--line,#3c3c3c) rounded-md multi:rounded-lg text-(--ink,#e8e8e8) placeholder-(--ink-4,#6b6b6b) transition-all duration-200";

  const interactiveClasses = disabled
    ? "opacity-50 cursor-not-allowed bg-(--panel,#1a1a1a)/60 border-(--line-faint,#282828)"
    : "hover:border-(--line-strong,#3d3d3d) hover:bg-[#1a1a1a]/80 multi:hover:bg-(--well) focus:outline-none focus:border-(--accent,#ff4d8d) focus:shadow-[0_0_0_2px_rgba(255,77,141,0.2)] multi:focus:shadow-[0_0_0_2px_color-mix(in_srgb,var(--accent)_20%,transparent)]";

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
