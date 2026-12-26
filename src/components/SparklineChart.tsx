interface SparklineProps {
  values: number[];
  secondaryValues?: number[];
  maxVal?: number;
  color: string;
  secondaryColor?: string;
  height?: number;
}

export function SparklineChart({
  values,
  secondaryValues,
  maxVal,
  color,
  secondaryColor,
  height = 84,
}: SparklineProps) {
  const w = 320;
  const h = height;
  const all = secondaryValues ? [...values, ...secondaryValues] : values;
  const peak = Math.max(maxVal ?? 1, ...all, 1);

  const buildPath = (arr: number[]) => {
    if (arr.length < 2) return { line: "", area: "" };
    const step = w / (arr.length - 1);
    const pts = arr.map((v, i) => {
      const x = +(i * step).toFixed(2);
      const y = +(h - 4 - (Math.max(0, v) / peak) * (h - 10)).toFixed(2);
      return [x, y] as const;
    });
    const line = pts.map(([x, y], i) => `${i === 0 ? "M" : "L"}${x},${y}`).join(" ");
    const area = `${line} L${w},${h} L0,${h} Z`;
    return { line, area };
  };

  const primary = buildPath(values);
  const secondary = secondaryValues ? buildPath(secondaryValues) : null;

  return (
    <svg
      viewBox={`0 0 ${w} ${h}`}
      preserveAspectRatio="none"
      style={{ width: "100%", height: `${h}px`, display: "block" }}
    >
      <line x1="0" y1={h * 0.25} x2={w} y2={h * 0.25} stroke="var(--stroke-soft)" strokeDasharray="3 3" />
      <line x1="0" y1={h * 0.6} x2={w} y2={h * 0.6} stroke="var(--stroke-soft)" strokeDasharray="3 3" />
      {secondary && secondary.area && (
        <>
          <path d={secondary.area} fill={secondaryColor ?? color} fillOpacity="0.14" />
          <path d={secondary.line} fill="none" stroke={secondaryColor ?? color} strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        </>
      )}
      {primary.area && (
        <>
          <path d={primary.area} fill={color} fillOpacity="0.18" />
          <path d={primary.line} fill="none" stroke={color} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </>
      )}
    </svg>
  );
}
