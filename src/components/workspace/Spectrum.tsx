import { memo } from "react";

// Decorative audio dial, independent of recording state.
export const Spectrum = memo(function Spectrum() {
  return (
    <svg className="spectrum" viewBox="-110 -110 220 220" aria-hidden="true">
      <g fill="currentColor">
        {Array.from({ length: 60 }, (_, i) => {
          const angle = i * Math.PI / 30;
          const rows = 4 + Math.round(2 * Math.sin(angle * 3) + Math.cos(angle * 7));
          return (
            <g key={i} transform={`rotate(${i * 6})`}>
              {Array.from({ length: rows }, (_, row) => (
                <circle key={row} cy={-48 - row * 8} r={2.2 - row * .1}
                  opacity={1 - row * .11} />
              ))}
            </g>
          );
        })}
      </g>
      <g stroke="currentColor" strokeWidth="5" strokeLinecap="round">
        {[6, 14, 23, 10, 17, 7].map((height, i) => (
          <line key={i} x1={i * 9 - 22.5} x2={i * 9 - 22.5} y1={-height} y2={height} />
        ))}
      </g>
    </svg>
  );
});
