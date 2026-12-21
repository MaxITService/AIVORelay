import React from "react";

interface TextareaProps
  extends React.TextareaHTMLAttributes<HTMLTextAreaElement> {
  variant?: "default" | "compact";
}

export const Textarea: React.FC<TextareaProps> = ({
  className = "",
  variant = "default",
  ...props
}) => {
  const baseClasses =
    "text-sm font-medium bg-well border border-line rounded-lg text-ink placeholder-ink-4 transition-[border-color,background-color,box-shadow] duration-200 hover:border-line-strong focus:outline-none focus:border-accent focus:shadow-[0_0_0_2px_color-mix(in_srgb,var(--color-accent)_20%,transparent)] resize-y";

  const variantClasses = {
    default: "px-3 py-2.5 min-h-[144px]",
    compact: "px-2 py-1.5 min-h-[120px]",
  };

  return (
    <textarea
      className={`${baseClasses} ${variantClasses[variant]} ${className}`}
      {...props}
    />
  );
};
