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
    "text-sm font-medium bg-[#121212]/80 multi:bg-(--well) border border-(--line,#333333) rounded-md multi:rounded-lg text-(--ink,#f5f5f5) placeholder-(--ink-4,#707070) transition-[border-color,background-color,box-shadow] duration-200 hover:border-(--line-strong,#3d3d3d) hover:bg-[#1a1a1a]/80 focus:outline-none focus:border-(--accent,#ff4d8d) focus:shadow-[0_0_0_2px_rgba(255,77,141,0.2)] multi:focus:shadow-[0_0_0_2px_color-mix(in_srgb,var(--accent)_20%,transparent)] resize-y multi:hover:bg-(--well)";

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
