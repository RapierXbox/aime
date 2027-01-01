const SWEEP = 220;
const R = 17;

const polar = (deg: number) => {
  const a = ((deg - 90) * Math.PI) / 180;
  return `${24 + R * Math.cos(a)} ${23 + R * Math.sin(a)}`;
};
const ARC = `M${polar(-SWEEP / 2)}A${R} ${R} 0 1 1 ${polar(SWEEP / 2)}`;
const LENGTH = (R * SWEEP * Math.PI) / 180;

/** `position` goes from 0 to 1 */
export function Dial({ position, color }: { position: number; color: string }) {
  return (
    <svg
      aria-hidden
      viewBox="0 0 48 32"
      fill="none"
      strokeLinecap="round"
      className="h-6 w-9 shrink-0"
    >
      <path d={ARC} strokeWidth={5} className="stroke-ai-track" />
      <path
        d={ARC}
        strokeWidth={5}
        className="transition-[stroke-dasharray,stroke] duration-200 motion-reduce:transition-none"
        style={{ stroke: color, strokeDasharray: `${position * LENGTH} 200` }}
      />
      <path
        d="M24 23V12.8"
        strokeWidth={2.6}
        stroke="currentColor"
        className="transition-transform duration-200 motion-reduce:transition-none"
        style={{
          transformOrigin: "24px 23px",
          transform: `rotate(${(position - 0.5) * SWEEP}deg)`,
        }}
      />
    </svg>
  );
}
