import type { ReactNode } from "react";

export function SttDetails({ id, label, children, inline = false, open, onToggle }: {
  id?: string;
  label: string;
  children: ReactNode;
  inline?: boolean;
  open?: boolean;
  onToggle?: (isOpen: boolean) => void;
}) {
  if (inline) return <>{children}</>;
  return (
    <details
      id={id}
      className="mx-3 my-1 text-text"
      open={open}
      onToggle={onToggle ? event => onToggle(event.currentTarget.open) : undefined}
    >
      <summary className="cursor-pointer rounded px-2 py-1.5 text-sm font-medium hover:bg-mid-gray/10 focus-visible:outline">
        {label}
      </summary>
      <div className="space-y-2 py-1">{children}</div>
    </details>
  );
}
