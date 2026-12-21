import React from "react";

interface BadgeProps {
  children: React.ReactNode;
  variant?: "primary" | "secondary" | "success" | "warning";
  className?: string;
}

const Badge: React.FC<BadgeProps> = ({
  children,
  variant = "primary",
  className = "",
}) => {
  const variantClasses = {
    primary: "bg-gradient-to-r multi:bg-(--accent-fill) from-[#ff4d8d] to-[#9b5de5] text-white multi:text-(--on-fill) multi:bg-none",
    secondary: "bg-(--panel,#1a1a1a) border border-(--line,#333333) text-(--ink,#f5f5f5)",
    success: "bg-gradient-to-r multi:bg-[#ffd93d] from-[#ffd93d] to-[#ffb347] text-[#121212] multi:bg-none",
    warning: "bg-gradient-to-r multi:bg-[#ffb347] from-[#ffb347] to-[#ff8c42] text-[#121212] multi:bg-none",
  };

  return (
    <span
      className={`inline-flex items-center px-3 py-1 rounded-full text-xs font-semibold shadow-sm multi:shadow-none ${variantClasses[variant]} ${className}`}
    >
      {children}
    </span>
  );
};

export { Badge };
export default Badge;
