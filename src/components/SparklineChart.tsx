import { memo, useMemo } from "react";

interface SparklineProps {
  values: number[];
  secondaryValues?: number[];
  maxVal?: number;
  color: string;
  secondaryColor?: string;
  height?: number;
}

function findMax(arr: number[]): number {
  let max = 0;
  for (let i = 0; i < arr.length; i++) {
    if (arr[i] > max) max = arr[i];
  }
  return max;
}

function buildAreaAndLine(arr: number[], w: number, h: number, peak: number) {
  if (arr.length < 2) return { line: "", area: "" };
  const step = w / (arr.length - 1);
  let line = "";
  for (let i = 0; i < arr.length; i++) {
    const x = (i * step).toFixed(2);
    const y = (h - 4 - (Math.max(0, arr[i]) / peak) * (h - 10)).toFixed(2);
    line += i === 0 ? `M${x},${y}` : ` L${x},${y}`;
  }
  return { line, area: `${line} L${w},${h} L0,${h} Z` };
}

export const SparklineChart = memo(function SparklineChart({
  values,
  secondaryValues,
  maxVal,
  color,
  secondaryColor,
  height = 84,
}: SparklineProps) {
  const w = 320;
  const h = height;

  const { primary, secondary } = useMemo(() => {
    const peak =
      maxVal != null
        ? Math.max(maxVal, 1)
        : Math.max(1, findMax(values), secondaryValues ? findMax(secondaryValues) : 0);
    return {
      primary: buildAreaAndLine(values, w, h, peak),
      secondary: secondaryValues ? buildAreaAndLine(secondaryValues, w, h, peak) : null,
    };
  }, [values, secondaryValues, maxVal, h]);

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
});
