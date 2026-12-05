import {
  CartesianGrid,
  ComposedChart,
  Line,
  ReferenceArea,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import type { TelemetrySample, Zone } from "@/lib/types";
import { fmtTime } from "@/lib/utils";

interface ZoneDayChartProps {
  zone: Zone;
  telemetry: TelemetrySample[];
  goldenCurve?: [string, number, number][];
  showGolden?: boolean;
}

export function ZoneDayChart({
  zone,
  telemetry,
  goldenCurve,
  showGolden = false,
}: ZoneDayChartProps) {
  const data = telemetry.map((t, idx) => {
    const gPt =
      showGolden && goldenCurve && goldenCurve.length > 0
        ? goldenCurve[
            Math.min(
              goldenCurve.length - 1,
              Math.round((idx / Math.max(1, telemetry.length - 1)) * (goldenCurve.length - 1)),
            )
          ]
        : null;
    return {
      time: fmtTime(t.at),
      vwc: t.vwc,
      ec: t.ec,
      goldenVwc: gPt ? gPt[1] : undefined,
      phase: t.phase,
      lightsOn: t.lights_on,
    };
  });

  if (data.length === 0) {
    return (
      <div className="flex h-64 items-center justify-center rounded-lg border border-dashed text-sm text-muted-foreground">
        No telemetry samples recorded yet.
      </div>
    );
  }

  return (
    <div className="h-72 w-full">
      <ResponsiveContainer width="100%" height="100%">
        <ComposedChart
          data={data}
          margin={{ top: 10, right: 12, left: -12, bottom: 0 }}
        >
          <CartesianGrid
            strokeDasharray="3 3"
            className="stroke-border"
            vertical={false}
          />
          <XAxis
            dataKey="time"
            tick={{ fontSize: 11 }}
            className="fill-muted-foreground"
            minTickGap={36}
          />
          <YAxis
            yAxisId="vwc"
            domain={[
              Math.max(10, Math.floor(zone.params.p3_emergency_floor - 10)),
              Math.min(100, Math.ceil(zone.params.field_capacity + 8)),
            ]}
            tick={{ fontSize: 11 }}
            unit="%"
            className="fill-muted-foreground"
          />
          <YAxis
            yAxisId="ec"
            orientation="right"
            domain={[0, Math.ceil(zone.params.max_ec + 1)]}
            tick={{ fontSize: 11 }}
            unit=" mS"
            className="fill-muted-foreground"
          />
          <Tooltip
            contentStyle={{
              backgroundColor: "var(--card)",
              borderColor: "var(--border)",
              borderRadius: "8px",
              fontSize: "12px",
            }}
          />

          {/* Maintenance P2 band */}
          <ReferenceArea
            yAxisId="vwc"
            y1={zone.params.p2_threshold}
            y2={zone.params.p1_target}
            fill="#10b981"
            fillOpacity={0.09}
          />

          {/* Field Capacity & Rescue Floor reference lines */}
          <ReferenceLine
            yAxisId="vwc"
            y={zone.params.field_capacity}
            stroke="#ef4444"
            strokeDasharray="4 4"
            label={{
              value: `FC ${zone.params.field_capacity}%`,
              position: "insideTopRight",
              fill: "#ef4444",
              fontSize: 10,
            }}
          />
          <ReferenceLine
            yAxisId="vwc"
            y={zone.params.p2_threshold}
            stroke="#10b981"
            strokeDasharray="3 3"
            label={{
              value: `Re-water ${zone.params.p2_threshold}%`,
              position: "insideBottomRight",
              fill: "#10b981",
              fontSize: 10,
            }}
          />
          <ReferenceLine
            yAxisId="vwc"
            y={zone.params.p3_emergency_floor}
            stroke="#f59e0b"
            strokeDasharray="2 4"
          />

          {showGolden && goldenCurve && goldenCurve.length > 0 && (
            <Line
              yAxisId="vwc"
              type="monotone"
              dataKey="goldenVwc"
              name="Golden Run VWC (%)"
              stroke="#a855f7"
              strokeDasharray="5 4"
              strokeWidth={1.8}
              dot={false}
            />
          )}
          <Line
            yAxisId="vwc"
            type="monotone"
            dataKey="vwc"
            name="VWC (%)"
            stroke="#2563eb"
            strokeWidth={2.2}
            dot={false}
            activeDot={{ r: 4 }}
          />
          <Line
            yAxisId="ec"
            type="monotone"
            dataKey="ec"
            name="Pore EC (mS/cm)"
            stroke="#d97706"
            strokeWidth={1.8}
            dot={false}
            activeDot={{ r: 4 }}
          />
        </ComposedChart>
      </ResponsiveContainer>
    </div>
  );
}
