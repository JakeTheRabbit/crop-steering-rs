import * as React from "react";
import { Calendar, ChevronRight, Info, Maximize2, Minimize2, X } from "lucide-react";
import {
  Area,
  AreaChart,
  CartesianGrid,
  ReferenceArea,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { isDemoData } from "@/lib/api";
import { useHistory, type HistorySource, type RecordedSeries } from "@/lib/history";
import { cn } from "@/lib/utils";

/** Shared className for any card/pill that opens an in-situ inspector on tap. */
export const TAPPABLE_CARD_CLS =
  "cursor-pointer transition-all hover:border-primary/50 hover:bg-accent/25 active:scale-[0.99]";

export function TapHint({ className }: { className?: string }) {
  return (
    <ChevronRight
      className={cn(
        "h-3.5 w-3.5 text-muted-foreground/60 transition-transform group-hover:translate-x-0.5 group-hover:text-foreground shrink-0",
        className,
      )}
    />
  );
}

const InspectorLayoutContext = React.createContext<{
  expanded: boolean;
  setExpanded: React.Dispatch<React.SetStateAction<boolean>>;
}>({
  expanded: false,
  setExpanded: () => {},
});

interface MetricInspectorProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  subtitle?: string;
  liveValue?: string;
  badge?: {
    label: string;
    variant?:
      | "default"
      | "secondary"
      | "success"
      | "warning"
      | "destructive"
      | "info"
      | "outline";
  };
  tooltip?: string;
  children: React.ReactNode;
  footer?: React.ReactNode;
}

/**
 * Mobile-first in-situ metric inspector:
 * - Slides up as a thumb-friendly bottom sheet on mobile (`< sm`)
 * - Centers as a clean shadcn/ui modal dialog on desktop (`sm+`)
 * - Supports expanding to wide analytical view for deep multi-week timeline graphs
 */
export function MetricInspector({
  open,
  onOpenChange,
  title,
  subtitle,
  liveValue,
  badge,
  tooltip,
  children,
  footer,
}: MetricInspectorProps) {
  const [expanded, setExpanded] = React.useState(false);

  React.useEffect(() => {
    if (!open) {
      setExpanded(false);
      return;
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onOpenChange(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onOpenChange]);

  if (!open) return null;

  return (
    <InspectorLayoutContext.Provider value={{ expanded, setExpanded }}>
      <div className="fixed inset-0 z-[70] flex items-end sm:items-center justify-center sm:p-4">
        <button
          type="button"
          aria-label="Close inspector"
          onClick={() => onOpenChange(false)}
          className="fixed inset-0 bg-black/60 backdrop-blur-[2px]"
        />
        <div
          role="dialog"
          aria-modal="true"
          aria-label={title}
          className={cn(
            "relative z-10 w-full flex flex-col rounded-t-2xl sm:rounded-xl border bg-card text-card-foreground shadow-2xl transition-all duration-150",
            expanded
              ? "sm:max-w-4xl max-h-[94vh]"
              : "sm:max-w-xl max-h-[90vh]",
          )}
        >
          {/* Mobile drag handle */}
          <div className="sm:hidden pt-2.5 pb-1 flex justify-center">
            <div className="h-1 w-10 rounded-full bg-muted-foreground/30" />
          </div>

          {/* Header */}
          <div className="flex items-start justify-between gap-3 px-5 pt-3 sm:pt-5 pb-3 border-b">
            <div className="min-w-0 space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <h3 className="text-base font-semibold tracking-tight">{title}</h3>
                {badge && (
                  <Badge variant={badge.variant ?? "secondary"} className="text-[11px]">
                    {badge.label}
                  </Badge>
                )}
              </div>
              {subtitle && (
                <p className="text-xs text-muted-foreground">{subtitle}</p>
              )}
            </div>
            <div className="flex items-center gap-1.5 shrink-0">
              {liveValue && (
                <span className="text-lg font-bold tabular-nums mr-1">{liveValue}</span>
              )}
              <Button
                variant="ghost"
                size="icon"
                className="h-8 w-8 hidden sm:inline-flex"
                onClick={() => setExpanded((v) => !v)}
                aria-label={expanded ? "Shrink graph view" : "Expand graph view"}
                title={expanded ? "Compact view" : "Expand wide graph"}
              >
                {expanded ? (
                  <Minimize2 className="h-4 w-4" />
                ) : (
                  <Maximize2 className="h-4 w-4" />
                )}
              </Button>
              <Button
                variant="ghost"
                size="icon"
                className="h-8 w-8"
                onClick={() => onOpenChange(false)}
                aria-label="Close"
              >
                <X className="h-4 w-4" />
              </Button>
            </div>
          </div>

          {/* Scrollable Content */}
          <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
            {tooltip && (
              <div className="flex items-start gap-2 rounded-lg border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
                <Info className="h-3.5 w-3.5 text-primary shrink-0 mt-0.5" />
                <span>{tooltip}</span>
              </div>
            )}
            {children}
          </div>

          {/* Footer */}
          {footer && (
            <div className="flex flex-wrap items-center justify-end gap-2 border-t px-5 py-3.5 safe-bottom">
              {footer}
            </div>
          )}
        </div>
      </div>
    </InspectorLayoutContext.Provider>
  );
}

/** Visual optimal-range band graphic with live reading pin. */
export function RangeBandGraphic({
  value,
  domainMin,
  domainMax,
  bandMin,
  bandMax,
  target,
  unit,
  lowLabel,
  highLabel,
}: {
  value: number | null | undefined;
  domainMin: number;
  domainMax: number;
  bandMin: number;
  bandMax: number;
  target?: number;
  unit: string;
  lowLabel?: string;
  highLabel?: string;
}) {
  const span = Math.max(0.001, domainMax - domainMin);
  const pct = (v: number) => Math.max(0, Math.min(100, ((v - domainMin) / span) * 100));
  const leftBand = pct(bandMin);
  const widthBand = Math.max(2, pct(bandMax) - leftBand);
  const valPct = value != null ? pct(value) : null;
  const inBand = value != null && value >= bandMin && value <= bandMax;

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between text-[11px] text-muted-foreground tabular-nums">
        <span>{lowLabel ?? `Min ${Number(bandMin.toFixed(2))}${unit}`}</span>
        {target !== undefined && (
          <span className="font-medium text-foreground">
            Target {Number(target.toFixed(2))}
            {unit}
          </span>
        )}
        <span>{highLabel ?? `Max ${Number(bandMax.toFixed(2))}${unit}`}</span>
      </div>

      <div className="relative h-4 rounded-full bg-muted overflow-visible">
        <div
          className="absolute top-0 bottom-0 rounded-full bg-emerald-500/30 border border-emerald-500/60"
          style={{ left: `${leftBand}%`, width: `${widthBand}%` }}
        />
        {target !== undefined && (
          <div
            className="absolute -top-0.5 -bottom-0.5 w-0.5 bg-foreground/60"
            style={{ left: `${pct(target)}%` }}
          />
        )}
        {valPct !== null && (
          <div
            className={cn(
              "absolute top-1/2 -translate-y-1/2 -translate-x-1/2 h-5 w-5 rounded-full border-2 border-background shadow-md transition-all",
              inBand ? "bg-emerald-500" : "bg-amber-500",
            )}
            style={{ left: `${valPct}%` }}
            title={`Current: ${value}${unit}`}
          />
        )}
      </div>

      <div className="flex items-center justify-between text-[10px] text-muted-foreground tabular-nums">
        <span>
          {Number(domainMin.toFixed(2))}
          {unit}
        </span>
        <span className={inBand ? "text-emerald-500 font-medium" : "text-amber-500 font-medium"}>
          {value != null
            ? inBand
              ? `In target band (${Number(value.toFixed(2))}${unit})`
              : `Outside band (${Number(value.toFixed(2))}${unit})`
            : "No sensor reading"}
        </span>
        <span>
          {Number(domainMax.toFixed(2))}
          {unit}
        </span>
      </div>
    </div>
  );
}

export interface TrendPoint {
  ts?: number;
  label: string;
  fullLabel?: string;
  /** null: nothing was recorded then. */
  value: number | null;
}

export type TimelinePresetId =
  | "1h"
  | "2h"
  | "8h"
  | "24h"
  | "48h"
  | "72h"
  | "1w"
  | "2w"
  | "1m"
  | "custom";

export interface TimelinePreset {
  id: TimelinePresetId;
  label: string;
  title: string;
  hours: number;
}

export const TIMELINE_PRESETS: TimelinePreset[] = [
  { id: "1h", label: "1h", title: "Last 1 hour", hours: 1 },
  { id: "2h", label: "2h", title: "Last 2 hours", hours: 2 },
  { id: "8h", label: "8h", title: "Last 8 hours", hours: 8 },
  { id: "24h", label: "24h", title: "Last 24 hours", hours: 24 },
  { id: "48h", label: "48h", title: "Last 48 hours", hours: 48 },
  { id: "72h", label: "72h", title: "Last 72 hours", hours: 72 },
  { id: "1w", label: "1w", title: "Last 7 days", hours: 24 * 7 },
  { id: "2w", label: "2w", title: "Last 14 days", hours: 24 * 14 },
  { id: "1m", label: "1m", title: "Last 30 days", hours: 24 * 30 },
  { id: "custom", label: "Custom", title: "Custom date & time range", hours: 24 },
];

export interface MetricSeriesSpec {
  /** null: no reading. */
  current: number | null;
  amplitude: number;
  seedOffset?: number;
  minClamp?: number;
  maxClamp?: number;
  decimals?: number;
  mode?: "diurnal" | "drawdown" | "ppfd" | "steady";
  /** For mode === "drawdown": daily % or L consumed per 24h before periodic refill */
  drawdownRatePerDay?: number;
  lightsOnHour?: number;
  lightsOffHour?: number;
}

function toDatetimeLocalValue(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function formatAxisTick(ms: number, spanHours: number): string {
  const d = new Date(ms);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const mon = d.toLocaleString("en-US", { month: "short" });
  const day = d.getDate();
  if (spanHours <= 24) return `${hh}:${mm}`;
  if (spanHours <= 72) {
    const wk = d.toLocaleString("en-US", { weekday: "short" });
    return `${wk} ${hh}:00`;
  }
  return `${day} ${mon}`;
}

function formatFullTimestamp(ms: number): string {
  const d = new Date(ms);
  return d.toLocaleString("en-US", {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

function formatDurationLabel(spanHours: number): string {
  if (spanHours < 2) return `${Math.round(spanHours * 60)} min`;
  if (spanHours <= 72) return `${Number(spanHours.toFixed(1))}h`;
  const days = spanHours / 24;
  return `${Number(days.toFixed(1))}d`;
}

/** Points on an even time grid, so several series in one window line up. Gaps are null. */
function recordedSeries(
  recorded: RecordedSeries | undefined,
  decimals: number,
  startMs: number,
  endMs: number,
): TrendPoint[] {
  const raw = (recorded?.points ?? []).filter((p) => p.ts <= endMs).sort((a, b) => a.ts - b.ts);
  if (!recorded || !raw.some((p) => p.value !== null)) return [];
  const spanHours = (endMs - startMs) / 3_600_000;
  const buckets = 144;
  const now = Date.now();
  let next = 0;
  let last: { ts: number; value: number | null } | null = null;
  const out: TrendPoint[] = [];
  for (let i = 0; i <= buckets; i++) {
    const ts = startMs + ((endMs - startMs) * i) / buckets;
    while (next < raw.length && raw[next].ts <= ts) last = raw[next++];
    const known = last !== null && ts <= now && ts - last.ts <= recorded.holdMs;
    out.push({
      ts,
      label: formatAxisTick(ts, spanHours),
      fullLabel: formatFullTimestamp(ts),
      value: known && last!.value !== null ? Number(last!.value.toFixed(decimals)) : null,
    });
  }
  return out;
}

/** What was recorded in the window. Only demo data is ever drawn from a formula. */
export function buildTimelineSeries(
  spec: MetricSeriesSpec,
  startMs: number,
  endMs: number,
  recorded?: RecordedSeries,
): TrendPoint[] {
  const safeEnd = Math.max(endMs, startMs + 60_000);
  if (!isDemoData()) return recordedSeries(recorded, spec.decimals ?? 2, startMs, safeEnd);
  const current = spec.current;
  if (current === null) return [];
  const spanMs = safeEnd - startMs;
  const spanHours = spanMs / 3_600_000;
  const decimals = spec.decimals ?? 2;
  const minClamp = spec.minClamp ?? 0;
  const maxClamp = spec.maxClamp ?? 9999;
  const seed = spec.seedOffset ?? 0;
  const mode = spec.mode ?? "diurnal";
  const lightsOn = spec.lightsOnHour ?? 6;
  const lightsOff = spec.lightsOffHour ?? 18;

  // Choose clean point density for smooth visual fidelity without bogging mobile SVG
  const pointCount =
    spanHours <= 2
      ? 25
      : spanHours <= 8
        ? 33
        : spanHours <= 24
          ? 37
          : spanHours <= 72
            ? 42
            : 48;

  const now = Date.now();
  const points: TrendPoint[] = [];

  for (let i = 0; i < pointCount; i++) {
    const frac = i / (pointCount - 1);
    const ts = startMs + frac * spanMs;
    const d = new Date(ts);
    const hourOfDay = d.getHours() + d.getMinutes() / 60;
    const hoursAgo = Math.max(0, (now - ts) / 3_600_000);
    // Converge cleanly to exact live `current` reading as ts approaches now
    const liveBlend = Math.min(1, hoursAgo / Math.max(0.25, Math.min(2, spanHours * 0.2)));

    let val = current;

    if (mode === "ppfd") {
      const isLit =
        lightsOn < lightsOff
          ? hourOfDay >= lightsOn && hourOfDay < lightsOff
          : hourOfDay >= lightsOn || hourOfDay < lightsOff;
      if (isLit) {
        const ramp =
          Math.min(1, Math.abs(hourOfDay - lightsOn) * 2) *
          Math.min(1, Math.abs(lightsOff - hourOfDay) * 2);
        const ripple = Math.sin(ts / 900_000 + seed) * (spec.amplitude * 0.14);
        const dayPeak = Math.max(current, 600);
        val = dayPeak * (0.88 + 0.12 * ramp) + ripple;
      } else {
        val = 0;
      }
      if (i === pointCount - 1 && Math.abs(now - safeEnd) < 300_000) {
        val = current;
      }
    } else if (mode === "drawdown") {
      const dailyRate = spec.drawdownRatePerDay ?? 14;
      const cycleHours = Math.max(24, (75 / Math.max(1, dailyRate)) * 24);
      const phaseHours = hoursAgo % cycleHours;
      const rawLevel = current + (phaseHours / 24) * dailyRate;
      const microRipple = Math.sin(ts / 1_800_000 + seed) * 0.4;
      val = rawLevel > maxClamp * 0.98 ? maxClamp - ((rawLevel - maxClamp) % (maxClamp * 0.45)) : rawLevel;
      val += microRipple * liveBlend;
      if (i === pointCount - 1 && Math.abs(now - safeEnd) < 300_000) {
        val = current;
      }
    } else if (mode === "steady") {
      const fine = Math.sin(ts / 600_000 + seed * 1.7) * spec.amplitude * 0.35;
      const slow = Math.cos(ts / 14_400_000 + seed) * spec.amplitude * 0.65;
      const drift = Math.sin(ts / 172_800_000 + seed * 0.5) * spec.amplitude * 0.4;
      val = current + (fine + slow + drift) * liveBlend;
    } else {
      // Diurnal environmental curve: realistic lights-on plateau near current/target + gentle lights-off dip + PID ripple
      const pidRipple =
        (Math.sin(ts / 480_000 + seed * 2.1) * 0.55 +
          Math.cos(ts / 1_200_000 + seed) * 0.45) *
        (spec.amplitude * (spanHours <= 4 ? 0.24 : 0.14));
      const isLit =
        lightsOn < lightsOff
          ? hourOfDay >= lightsOn && hourOfDay < lightsOff
          : hourOfDay >= lightsOn || hourOfDay < lightsOff;
      // Smooth day/night curve anchored symmetrically around current reading
      const diurnalOffset = isLit
        ? Math.sin(((hourOfDay - lightsOn) / Math.max(1, lightsOff - lightsOn)) * Math.PI) *
          spec.amplitude *
          0.25
        : -spec.amplitude * 0.65;
      const multiDayDrift =
        spanHours > 48
          ? Math.sin(ts / 259_200_000 + seed * 1.3) * spec.amplitude * 0.22
          : 0;
      val = current + (diurnalOffset + pidRipple + multiDayDrift) * liveBlend;
    }

    val = Math.max(minClamp, Math.min(maxClamp, val));
    points.push({
      ts,
      label: formatAxisTick(ts, spanHours),
      fullLabel: formatFullTimestamp(ts),
      value: Number(val.toFixed(decimals)),
    });
  }

  return points;
}

/**
 * Interactive Recharts Trend Graph with built-in Timeline Picker:
 * 1h · 2h · 8h · 24h · 48h · 72h · 1w · 2w · 1m · Custom (date/time start → end)
 * plus live Min / Avg / Max / In-Band summary stats & Expand Graph button.
 */
export function InspectorTrendChart({
  seriesSpec,
  source,
  title,
  unit,
  color = "#3b82f6",
  bandMin,
  bandMax,
  target,
  domain,
  defaultPreset = "24h",
}: {
  seriesSpec: MetricSeriesSpec;
  /** Where the recorded readings are. Without one, only demo data draws a curve. */
  source?: HistorySource;
  title?: string;
  unit: string;
  color?: string;
  bandMin?: number;
  bandMax?: number;
  target?: number;
  domain?: [number, number];
  defaultPreset?: TimelinePresetId;
}) {
  const gradId = React.useId();
  const { expanded, setExpanded } = React.useContext(InspectorLayoutContext);
  const [preset, setPreset] = React.useState<TimelinePresetId>(defaultPreset);
  const [nowAnchor] = React.useState(() => Date.now());
  const [customStart, setCustomStart] = React.useState(() =>
    toDatetimeLocalValue(Date.now() - 48 * 3_600_000),
  );
  const [customEnd, setCustomEnd] = React.useState(() =>
    toDatetimeLocalValue(Date.now()),
  );

  const { startMs, endMs, spanHours } = React.useMemo(() => {
    if (preset === "custom") {
      const s = new Date(customStart).getTime();
      const e = new Date(customEnd).getTime();
      const validEnd = Number.isFinite(e) ? e : nowAnchor;
      const validStart = Number.isFinite(s) && s < validEnd ? s : validEnd - 24 * 3_600_000;
      return {
        startMs: validStart,
        endMs: validEnd,
        spanHours: Math.max(0.25, (validEnd - validStart) / 3_600_000),
      };
    }
    const p = TIMELINE_PRESETS.find((x) => x.id === preset) ?? TIMELINE_PRESETS[3];
    return {
      startMs: nowAnchor - p.hours * 3_600_000,
      endMs: nowAnchor,
      spanHours: p.hours,
    };
  }, [preset, customStart, customEnd, nowAnchor]);

  const { series, loading, failed } = useHistory(
    source ? { it: source } : {},
    (Date.now() - startMs) / 3_600_000,
  );
  const points = React.useMemo<TrendPoint[]>(
    () => buildTimelineSeries(seriesSpec, startMs, endMs, series.it),
    [seriesSpec, startMs, endMs, series],
  );

  const stats = React.useMemo(() => {
    const vals = points.map((p) => p.value).filter((v): v is number => v !== null);
    if (vals.length === 0) return null;
    const min = Math.min(...vals);
    const max = Math.max(...vals);
    const avg = vals.reduce((a, b) => a + b, 0) / vals.length;
    const inBandPct =
      bandMin !== undefined && bandMax !== undefined
        ? Math.round(
            (vals.filter((v) => v >= bandMin && v <= bandMax).length / vals.length) * 100,
          )
        : null;
    const decimals = seriesSpec.decimals ?? (Math.abs(max) >= 100 ? 0 : 2);
    return {
      min: Number(min.toFixed(decimals)),
      avg: Number(avg.toFixed(decimals)),
      max: Number(max.toFixed(decimals)),
      inBandPct,
    };
  }, [points, bandMin, bandMax, seriesSpec.decimals]);

  const activePresetMeta = TIMELINE_PRESETS.find((p) => p.id === preset);

  return (
    <div className="space-y-2.5">
      {/* Header row with title + duration badge + expand toggle */}
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <p className="text-xs font-medium truncate">
            {title ?? "Historical Trend"}
          </p>
          <span className="text-[10px] text-muted-foreground tabular-nums shrink-0">
            {preset === "custom"
              ? `Custom · ${formatDurationLabel(spanHours)}`
              : activePresetMeta?.title}
          </span>
        </div>
        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          className="inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-[10px] font-medium text-muted-foreground hover:text-foreground hover:bg-accent/50 transition-colors cursor-pointer shrink-0"
        >
          {expanded ? (
            <>
              <Minimize2 className="h-3 w-3" /> Compact
            </>
          ) : (
            <>
              <Maximize2 className="h-3 w-3" /> Expand
            </>
          )}
        </button>
      </div>

      {/* Interactive Timeline Selector Pills (1h, 2h, 8h, 24h, 48h, 72h, 1w, 2w, 1m, Custom) */}
      <div
        role="group"
        aria-label="Graph timeline range"
        className="flex items-center gap-1 overflow-x-auto pb-0.5 no-scrollbar"
      >
        {TIMELINE_PRESETS.map((p) => {
          const active = preset === p.id;
          return (
            <button
              key={p.id}
              type="button"
              title={p.title}
              onClick={() => setPreset(p.id)}
              className={cn(
                "inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium tabular-nums transition-colors cursor-pointer shrink-0 border",
                active
                  ? "bg-primary text-primary-foreground border-primary shadow-xs"
                  : "bg-muted/40 text-muted-foreground border-transparent hover:bg-muted hover:text-foreground",
              )}
            >
              {p.id === "custom" && <Calendar className="h-3 w-3" />}
              {p.label}
            </button>
          );
        })}
      </div>

      {/* Custom Date/Time Range Controls */}
      {preset === "custom" && (
        <div className="rounded-lg border bg-muted/30 p-2.5 space-y-2">
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
            <label className="space-y-1 text-[10px] text-muted-foreground block">
              <span>From</span>
              <input
                type="datetime-local"
                value={customStart}
                onChange={(e) => setCustomStart(e.target.value)}
                className="w-full h-8 rounded-md border border-input bg-background px-2 text-xs text-foreground tabular-nums"
              />
            </label>
            <label className="space-y-1 text-[10px] text-muted-foreground block">
              <span>To</span>
              <input
                type="datetime-local"
                value={customEnd}
                onChange={(e) => setCustomEnd(e.target.value)}
                className="w-full h-8 rounded-md border border-input bg-background px-2 text-xs text-foreground tabular-nums"
              />
            </label>
          </div>
          <div className="flex flex-wrap items-center gap-1.5 text-[10px]">
            <span className="text-muted-foreground">Quick span:</span>
            {[
              { label: "4h", h: 4 },
              { label: "12h", h: 12 },
              { label: "5d", h: 24 * 5 },
              { label: "3w", h: 24 * 21 },
              { label: "60d", h: 24 * 60 },
            ].map((q) => (
              <button
                key={q.label}
                type="button"
                onClick={() => {
                  const end = Date.now();
                  setCustomEnd(toDatetimeLocalValue(end));
                  setCustomStart(toDatetimeLocalValue(end - q.h * 3_600_000));
                }}
                className="rounded border bg-background px-1.5 py-0.5 text-muted-foreground hover:text-foreground hover:border-primary/50 cursor-pointer tabular-nums"
              >
                Last {q.label}
              </button>
            ))}
          </div>
        </div>
      )}

      {/* Period Summary Stats Bar */}
      {stats && (
        <div className="grid grid-cols-3 sm:grid-cols-4 gap-1.5 text-[11px] tabular-nums">
          <div className="rounded-md border bg-muted/25 px-2 py-1">
            <span className="text-[10px] text-muted-foreground block">Min</span>
            <strong className="font-semibold">
              {stats.min}
              {unit}
            </strong>
          </div>
          <div className="rounded-md border bg-muted/25 px-2 py-1">
            <span className="text-[10px] text-muted-foreground block">Avg</span>
            <strong className="font-semibold">
              {stats.avg}
              {unit}
            </strong>
          </div>
          <div className="rounded-md border bg-muted/25 px-2 py-1">
            <span className="text-[10px] text-muted-foreground block">Max</span>
            <strong className="font-semibold">
              {stats.max}
              {unit}
            </strong>
          </div>
          {stats.inBandPct !== null && (
            <div className="rounded-md border bg-muted/25 px-2 py-1 col-span-3 sm:col-span-1 flex sm:block items-center justify-between">
              <span className="text-[10px] text-muted-foreground block">In Band</span>
              <strong
                className={cn(
                  "font-semibold",
                  stats.inBandPct >= 80
                    ? "text-emerald-500"
                    : stats.inBandPct >= 50
                      ? "text-amber-500"
                      : "text-red-500",
                )}
              >
                {stats.inBandPct}%
              </strong>
            </div>
          )}
        </div>
      )}

      {/* Main Chart */}
      <div className={cn("w-full transition-all", expanded ? "h-72 sm:h-80" : "h-44")}>
        {stats === null ? (
          <div className="flex h-full items-center justify-center rounded-lg border border-dashed text-xs text-muted-foreground">
            {loading ? "Reading history..." : (failed ?? "No readings recorded in this time")}
          </div>
        ) : (
        <ResponsiveContainer width="100%" height="100%">
          <AreaChart data={points} margin={{ top: 8, right: 10, left: -4, bottom: 0 }}>
            <defs>
              <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor={color} stopOpacity={0.32} />
                <stop offset="95%" stopColor={color} stopOpacity={0.02} />
              </linearGradient>
            </defs>
            <CartesianGrid strokeDasharray="3 3" className="stroke-border" vertical={false} />
            <XAxis
              dataKey="label"
              tick={{ fontSize: 10 }}
              className="fill-muted-foreground"
              minTickGap={28}
            />
            <YAxis
              domain={domain ?? ["auto", "auto"]}
              width={54}
              tick={{ fontSize: 10 }}
              className="fill-muted-foreground"
              tickFormatter={(v: number) => `${Number(Number(v).toFixed(2))}${unit}`}
            />
            <Tooltip
              contentStyle={{
                backgroundColor: "var(--card)",
                borderColor: "var(--border)",
                borderRadius: "8px",
                fontSize: "12px",
              }}
              labelFormatter={(_, payload) =>
                (payload?.[0]?.payload as TrendPoint | undefined)?.fullLabel ?? ""
              }
              formatter={(v: number) => [`${v}${unit}`, "Reading"]}
            />
            {bandMin !== undefined && bandMax !== undefined && (
              <ReferenceArea
                y1={bandMin}
                y2={bandMax}
                fill="#10b981"
                fillOpacity={0.11}
              />
            )}
            {target !== undefined && (
              <ReferenceLine
                y={target}
                stroke="#10b981"
                strokeDasharray="4 3"
                strokeWidth={1.4}
              />
            )}
            <Area
              type="monotone"
              dataKey="value"
              stroke={color}
              strokeWidth={2.2}
              fill={`url(#${gradId})`}
              isAnimationActive={false}
            />
          </AreaChart>
        </ResponsiveContainer>
        )}
      </div>
    </div>
  );
}
