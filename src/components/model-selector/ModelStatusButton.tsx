import React from "react";

type ModelStatus =
  | "ready"
  | "loading"
  | "downloading"
  | "extracting"
  | "error"
  | "unloaded"
  | "none";

interface ModelStatusButtonProps {
  status: ModelStatus;
  displayText: string;
  nativeStreaming?: boolean;
  nativeStreamingTitle?: string;
  isDropdownOpen: boolean;
  onClick: () => void;
  disabled?: boolean;
  className?: string;
  isRemote?: boolean;
  remoteProvider?: string;
}

const ModelStatusButton: React.FC<ModelStatusButtonProps> = ({
  status,
  displayText,
  nativeStreaming = false,
  nativeStreamingTitle = "Native streaming",
  isDropdownOpen,
  onClick,
  disabled = false,
  className = "",
  isRemote = false,
  remoteProvider,
}) => {
  const getStatusColor = (status: ModelStatus, isRemote: boolean): string => {
    if (isRemote) {
      if (remoteProvider === "remote_soniox") {
        return "bg-teal-400";
      }
      if (remoteProvider === "remote_deepgram") {
        return "bg-cyan-400";
      }
      return "bg-blue-400";
    }
    switch (status) {
      case "ready":
        return "bg-green-400";
      case "loading":
        return "bg-yellow-400 animate-pulse";
      case "downloading":
        return "bg-logo-primary animate-pulse";
      case "extracting":
        return "bg-orange-400 animate-pulse";
      case "error":
        return "bg-red-400";
      case "unloaded":
        return "bg-mid-gray/60";
      case "none":
        return "bg-red-400";
      default:
        return "bg-mid-gray/60";
    }
  };

  return (
    <button
      onClick={disabled ? undefined : onClick}
      disabled={disabled}
      className={`flex min-w-0 items-center gap-2 transition-colors ${disabled ? "opacity-60 cursor-not-allowed" : "hover:text-text/80"} ${className}`}
      title={`Model status: ${displayText}`}
    >
      <div className={`w-2 h-2 shrink-0 rounded-full ${getStatusColor(status, isRemote)}`} />
      <span className="max-w-40 sm:max-w-56 md:max-w-72 truncate">{displayText}</span>
      {nativeStreaming && (
        <span
          className="shrink-0 text-[11px] leading-none text-yellow-300 drop-shadow-[0_0_4px_rgba(250,204,21,0.35)]"
          title={nativeStreamingTitle}
          aria-label={nativeStreamingTitle}
        >
          ⚡
        </span>
      )}
      <svg
        className={`w-3 h-3 shrink-0 transition-transform ${isDropdownOpen ? "rotate-180" : ""}`}
        fill="none"
        stroke="currentColor"
        viewBox="0 0 24 24"
      >
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M19 9l-7 7-7-7"
        />
      </svg>
    </button>
  );
};

export default ModelStatusButton;
