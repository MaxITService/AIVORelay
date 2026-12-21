import React from "react";
import "./Button.css";

interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: "primary" | "secondary" | "danger" | "ghost";
  size?: "sm" | "md" | "lg";
}

export const Button: React.FC<ButtonProps> = ({
  children,
  className = "",
  variant = "primary",
  size = "md",
  ...props
}) => {
  const baseClasses =
    "aivo-btn font-medium rounded-md multi:rounded-lg focus:outline-none transition-all multi:transition-colors duration-200 disabled:opacity-40 disabled:cursor-not-allowed cursor-pointer multi:focus-visible:ring-2 multi:focus-visible:ring-(--accent)/60";

  const variantClasses = {
    primary:
      "text-white multi:text-(--on-fill) bg-(--accent-fill,#9b5de5) border-none multi:border-transparent hover:shadow-[0_4px_16px_rgba(155,93,229,0.35)] hover:-translate-y-0.5 active:translate-y-0 multi:border multi:border-solid multi:hover:bg-(--accent-fill-hover) multi:hover:shadow-none multi:hover:translate-y-0",
    secondary:
      "bg-[#1a1a1a]/70 multi:bg-(--raised) border border-(--line,#333333) text-(--ink,#f5f5f5) backdrop-blur-sm hover:bg-[#222222]/80 multi:hover:bg-(--lifted) hover:border-(--line-strong,#3d3d3d) hover:shadow-[0_4px_12px_rgba(0,0,0,0.4)] multi:hover:shadow-none",
    danger:
      "text-white bg-gradient-to-r multi:bg-[#c02f3b] from-[#ff4757] to-[#ff6b7a] border-none multi:border-transparent hover:shadow-[0_4px_16px_rgba(255,71,87,0.4)] hover:-translate-y-0.5 multi:border multi:border-solid multi:hover:bg-[#d23a47] multi:bg-none multi:hover:shadow-none multi:hover:translate-y-0",
    ghost:
      "text-(--ink-3,#b8b8b8) border border-transparent bg-transparent hover:bg-[#1a1a1a]/60 multi:hover:bg-(--raised) hover:text-(--ink,#f5f5f5) hover:border-[#333333] multi:hover:border-transparent",
  };

  const sizeClasses = {
    sm: "px-3 py-1.5 text-xs",
    md: "px-4 py-2 text-sm",
    lg: "px-5 py-2.5 text-base",
  };

  return (
    <button
      data-variant={variant}
      className={`${baseClasses} ${variantClasses[variant]} ${sizeClasses[size]} ${className}`}
      {...props}
    >
      {children}
    </button>
  );
};
