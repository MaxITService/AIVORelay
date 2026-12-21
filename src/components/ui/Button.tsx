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
    "aivo-btn font-medium rounded-lg focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 transition-colors duration-200 disabled:opacity-40 disabled:cursor-not-allowed cursor-pointer";

  const variantClasses = {
    primary:
      "text-on-fill bg-accent-fill border border-transparent hover:bg-accent-fill-hover",
    secondary:
      "bg-raised border border-line text-ink hover:bg-lifted hover:border-line-strong",
    danger:
      "text-white bg-[#c02f3b] border border-transparent hover:bg-[#d23a47]",
    ghost:
      "text-ink-3 border border-transparent bg-transparent hover:bg-raised hover:text-ink",
  };

  const sizeClasses = {
    sm: "px-3 py-1.5 text-xs",
    md: "px-4 py-2 text-sm",
    lg: "px-5 py-2.5 text-base",
  };

  return (
    <button
      className={`${baseClasses} ${variantClasses[variant]} ${sizeClasses[size]} ${className}`}
      {...props}
    >
      {children}
    </button>
  );
};
