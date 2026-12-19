import type { ReactNode } from "react";

export function SttDetails({ label, children, inline = false }: {
  label: string;
  children: ReactNode;
  inline?: boolean;
}) {
  if (inline) return <>{children}</>;
  return (
    <details className="mx-3 my-1 text-text">
      <summary className="cursor-pointer rounded px-2 py-1.5 text-sm font-medium hover:bg-mid-gray/10 focus-visible:outline">
        {label}
      </summary>
      <div className="space-y-2 py-1">{children}</div>
    </details>
  );
}
