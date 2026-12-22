import * as React from "react";
import { Flame, ShieldCheck, Thermometer, Wind } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent } from "@/components/ui/card";
import { Progress } from "@/components/ui/progress";
import { isDemoData } from "@/lib/api";
import type { Room, Zone } from "@/lib/types";
import { cn } from "@/lib/utils";

export type OverviewVizMode = "slab" | "curve" | "map";

interface SparkData {
  vwcPts: number[];
  ecPts: number[];
  shotIndices: number[];
}

/** The moisture readings the controller holds. Only demo data gets a drawn-up day. */
function zoneSparkData(zone: Zone): SparkData {
  if (isDemoData()) return demoSparkData(zone);
  const kept = (zone.live.vwc_window ?? []).map(([, v]) => v);
  const step = Math.ceil(kept.length / 48);
  return {
    vwcPts: kept.length < 2 ? [] : kept.filter((_, i) => (kept.length - 1 - i) % step === 0),
    ecPts: [],
    shotIndices: [],
  };
}

function demoSparkData(zone: Zone): SparkData {
  const vwcNow = zone.live.vwc ?? zone.params.p2_threshold;
  const ecNow = zone.live.ec ?? zone.params.ec_target_p2;
  const p1 = zone.params.p1_target;
  const p2 = zone.params.p2_threshold;
  const db = Math.max(4, zone.live.dryback_pct || 12);
  const low = Math.max(20, p1 * (1 - db / 100));
  const seed = zone.id * 1.37;

  const vwcPts: number[] = [];
  const ecPts: number[] = [];
  const shotIndices: number[] = [];

  for (let i = 0; i < 24; i++) {
    let v: number;
    let e: number;
    if (i < 7) {
      // Overnight P3 dryback
      const t = i / 6;
      v = p1 - t * (p1 - low);
      e = ecNow + 0.35 * (1 - t);
    } else if (i < 11) {
      // Morning P1 wet-up shots
      const t = (i - 6) / 4;
      v = low + t * (p1 - low);
      e = ecNow + 0.25 - t * 0.35;
      shotIndices.push(i);
    } else if (i < 23) {
      // P2 maintenance sawtooth
      const cycle = (i - 11) % 4;
      v = p1 - cycle * ((p1 - p2) / 3.4) + Math.sin(i + seed) * 0.6;
      e = ecNow + (cycle - 1.5) * 0.08 + Math.cos(i * 0.7 + seed) * 0.1;
      if (cycle === 0) shotIndices.push(i);
    } else {
      v = vwcNow;
      e = ecNow;
    }
    vwcPts.push(Number(v.toFixed(1)));
    ecPts.push(Number(e.toFixed(2)));
  }
  return { vwcPts, ecPts, shotIndices };
}

/** Option A: Physical Slab Fill Tank + Pore EC Spectrum Needle + 24h Sparkline */
export function SlabFillVisual({ zone }: { zone: Zone }) {
  const { vwc, ec } = zone.live;
  const p2 = zone.params.p2_threshold;
  const p1 = zone.params.p1_target;
  const fc = zone.params.field_capacity;
  const ecTarget = zone.params.ec_target_p2;
  const ecMax = Math.max(ecTarget + 2.5, zone.params.max_ec || 8.0);
  const ecMin = 1.5;

  const vwcFillPct =
    vwc === null ? 0 : Math.max(5, Math.min(100, (vwc / Math.max(75, fc + 5)) * 100));
  const bandBottomPct = Math.max(0, Math.min(95, (p2 / Math.max(75, fc + 5)) * 100));
  const bandTopPct = Math.max(bandBottomPct + 4, Math.min(100, (p1 / Math.max(75, fc + 5)) * 100));
  const ecNeedlePct =
    ec === null ? null : Math.max(2, Math.min(98, ((ec - ecMin) / Math.max(1, ecMax - ecMin)) * 100));
  const ecHigh = ec !== null && ec > ecTarget * 1.15;

  const { vwcPts, ecPts } = React.useMemo(() => zoneSparkData(zone), [zone]);
  const vMin = Math.min(...vwcPts, p2 - 4);
  const vMax = Math.max(...vwcPts, p1 + 3);
  const eMin = Math.min(...ecPts, ecTarget - 1);
  const eMax = Math.max(...ecPts, ecTarget + 1.5);

  const vPoly = vwcPts
    .map((v, i) => {
      const x = (i / (vwcPts.length - 1)) * 180;
      const y = 48 - ((v - vMin) / Math.max(1, vMax - vMin)) * 42;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  const ePoly = ecPts
    .map((e, i) => {
      const x = (i / (ecPts.length - 1)) * 180;
      const y = 48 - ((e - eMin) / Math.max(0.5, eMax - eMin)) * 40;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  const bandYTop = 48 - ((p1 - vMin) / Math.max(1, vMax - vMin)) * 42;
  const bandYBot = 48 - ((p2 - vMin) / Math.max(1, vMax - vMin)) * 42;

  return (
    <div className="grid grid-cols-[68px_1fr] gap-3 items-stretch">
      {/* Vertical Rockwool/Coco Slab Moisture Tank */}
      <div
        className="relative h-[112px] rounded-lg border bg-muted/40 overflow-hidden select-none"
        title={`VWC ${vwc?.toFixed(1) ?? "unknown"}% · Target P2–P1 band ${p2}–${p1}%`}
      >
        <div
          className="absolute inset-x-0 bottom-0 transition-all duration-300 bg-gradient-to-t from-sky-600/55 via-sky-500/75 to-cyan-400/80"
          style={{ height: `${vwcFillPct}%` }}
        />
        <div
          className="absolute inset-x-0 border-y border-dashed border-emerald-400/90 bg-emerald-500/15"
          style={{
            bottom: `${bandBottomPct}%`,
            height: `${Math.max(6, bandTopPct - bandBottomPct)}%`,
          }}
        />
        <div className="absolute inset-0 flex flex-col items-center justify-center text-center drop-shadow-[0_1px_2px_rgba(0,0,0,0.8)] tabular-nums">
          <span className="text-base font-bold text-white leading-tight">
            {vwc !== null ? `${vwc.toFixed(1)}%` : "—"}
          </span>
          <span className="text-[9px] font-semibold uppercase tracking-wider text-white/85">
            VWC
          </span>
        </div>
      </div>

      {/* Right Column: Pore EC Spectrum Bar + 24h Sparkline */}
      <div className="flex flex-col justify-between gap-2 min-w-0">
        <div className="space-y-1">
          <div className="flex items-center justify-between text-xs tabular-nums">
            <span className="text-muted-foreground flex items-center gap-1">
              Pore EC
              {ecHigh && <Flame className="h-3 w-3 text-amber-500" />}
            </span>
            <strong className={ecHigh ? "text-amber-400" : "text-foreground"}>
              {ec !== null ? `${ec.toFixed(2)} mS` : "—"}
            </strong>
          </div>
          <div className="relative h-2.5 rounded-full bg-gradient-to-r from-sky-500 via-emerald-500 via-55% to-red-500">
            {ecNeedlePct !== null && (
              <div
                className="absolute -top-0.5 h-3.5 w-1.5 -translate-x-1/2 rounded-sm bg-foreground ring-2 ring-card"
                style={{ left: `${ecNeedlePct}%` }}
              />
            )}
          </div>
          <div className="flex justify-between text-[10px] text-muted-foreground tabular-nums">
            <span>{ecMin.toFixed(1)}</span>
            <span>Target {ecTarget.toFixed(1)}</span>
            <span>{ecMax.toFixed(1)} max</span>
          </div>
        </div>

        <div className="rounded-md border bg-muted/25 px-1.5 py-1">
          <svg viewBox="0 0 180 52" className="h-[46px] w-full block" preserveAspectRatio="none">
            <rect
              x="0"
              y={Math.max(2, bandYTop)}
              width="180"
              height={Math.max(4, bandYBot - bandYTop)}
              fill="#10b981"
              opacity="0.14"
            />
            <polyline fill="none" stroke="#38bdf8" strokeWidth="2" points={vPoly} />
            <polyline
              fill="none"
              stroke="#f59e0b"
              strokeWidth="1.5"
              strokeDasharray="3 2"
              points={ePoly}
            />
          </svg>
        </div>
      </div>
    </div>
  );
}

/** Option B: Aroya-Style Live 24h Dual Mini-Chart Hero Card */
export function MiniCurveVisual({ zone }: { zone: Zone }) {
  const vwc = zone.live.vwc;
  const ec = zone.live.ec;
  const p1 = zone.params.p1_target;
  const p2 = zone.params.p2_threshold;
  const ecTarget = zone.params.ec_target_p2;
  const ecHigh = ec !== null && ec > ecTarget * 1.15;

  const { vwcPts, ecPts, shotIndices } = React.useMemo(() => zoneSparkData(zone), [zone]);
  const vMin = Math.min(...vwcPts, p2 - 5);
  const vMax = Math.max(...vwcPts, p1 + 3);
  const eMin = Math.min(...ecPts, ecTarget - 1.2);
  const eMax = Math.max(...ecPts, ecTarget + 1.5);

  const vPoly = vwcPts
    .map((v, i) => {
      const x = (i / (vwcPts.length - 1)) * 240;
      const y = 70 - ((v - vMin) / Math.max(1, vMax - vMin)) * 60;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  const ePoly = ecPts
    .map((e, i) => {
      const x = (i / (ecPts.length - 1)) * 240;
      const y = 68 - ((e - eMin) / Math.max(0.5, eMax - eMin)) * 56;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  const bandYTop = 70 - ((p1 - vMin) / Math.max(1, vMax - vMin)) * 60;
  const bandYBot = 70 - ((p2 - vMin) / Math.max(1, vMax - vMin)) * 60;

  return (
    <div className="space-y-2.5">
      <div className="grid grid-cols-2 gap-2 tabular-nums">
        <div className="rounded-lg bg-muted/55 px-2.5 py-2">
          <span className="text-[10px] font-medium uppercase text-muted-foreground">
            VWC Moisture
          </span>
          <div className="text-xl font-bold text-sky-400 leading-tight">
            {vwc !== null ? `${vwc.toFixed(1)}%` : "—"}
          </div>
          <span className="text-[10px] text-muted-foreground">
            Band {p2}–{p1}%
          </span>
        </div>
        <div className="rounded-lg bg-muted/55 px-2.5 py-2">
          <span className="text-[10px] font-medium uppercase text-muted-foreground flex items-center gap-1">
            Pore EC {ecHigh && <Flame className="h-3 w-3 text-amber-500" />}
          </span>
          <div className="text-xl font-bold text-amber-400 leading-tight">
            {ec !== null ? `${ec.toFixed(2)}` : "—"}
            <span className="text-[11px] font-normal text-muted-foreground ml-1">mS</span>
          </div>
          <span className="text-[10px] text-muted-foreground">
            Target {ecTarget.toFixed(1)} mS
          </span>
        </div>
      </div>

      <div className="rounded-lg border bg-muted/20 p-2">
        <svg viewBox="0 0 240 86" className="h-[82px] w-full block" preserveAspectRatio="none">
          <rect
            x="0"
            y={Math.max(4, bandYTop)}
            width="240"
            height={Math.max(6, bandYBot - bandYTop)}
            fill="#10b981"
            opacity="0.14"
          />
          <line
            x1="0"
            y1={Math.max(4, bandYTop)}
            x2="240"
            y2={Math.max(4, bandYTop)}
            stroke="#10b981"
            strokeOpacity="0.45"
            strokeDasharray="3 3"
          />
          <line
            x1="0"
            y1={Math.min(72, bandYBot)}
            x2="240"
            y2={Math.min(72, bandYBot)}
            stroke="#10b981"
            strokeOpacity="0.45"
            strokeDasharray="3 3"
          />
          {shotIndices.map((idx) => {
            const x = (idx / 23) * 240;
            return (
              <rect
                key={idx}
                x={x - 2}
                y="73"
                width="4"
                height="12"
                rx="1"
                fill="#38bdf8"
                opacity="0.6"
              />
            );
          })}
          <polyline fill="none" stroke="#38bdf8" strokeWidth="2.2" points={vPoly} />
          <polyline fill="none" stroke="#f59e0b" strokeWidth="1.7" points={ePoly} />
        </svg>
      </div>
    </div>
  );
}

/** Option C helper: Compact Band-Track Bar for individual zone cards when Steering Map is active */
export function BandTrackVisual({ zone }: { zone: Zone }) {
  const { vwc, ec } = zone.live;
  const p2 = zone.params.p2_threshold;
  const p1 = zone.params.p1_target;
  const ecTarget = zone.params.ec_target_p2;
  const ecMax = Math.max(ecTarget + 2.5, zone.params.max_ec || 8.0);
  const vwcPos = vwc === null ? null : Math.max(2, Math.min(98, ((vwc - 30) / 50) * 100));
  const ecHigh = ec !== null && ec > ecTarget * 1.15;
  const vwcBandL = Math.max(0, Math.min(95, ((p2 - 30) / 50) * 100));
  const vwcBandW = Math.max(6, Math.min(100 - vwcBandL, ((p1 - p2) / 50) * 100));
  const ecPos = ec === null ? null : Math.max(2, Math.min(98, ((ec - 1.5) / Math.max(1, ecMax - 1.5)) * 100));
  const ecBandL = Math.max(0, Math.min(90, (((ecTarget - 0.6) - 1.5) / Math.max(1, ecMax - 1.5)) * 100));
  const ecBandW = Math.max(8, Math.min(100 - ecBandL, (1.2 / Math.max(1, ecMax - 1.5)) * 100));

  return (
    <div className="space-y-3 tabular-nums">
      <div className="space-y-1">
        <div className="flex justify-between text-xs">
          <span className="text-muted-foreground">VWC Moisture</span>
          <strong className="text-sky-400">
            {vwc !== null ? `${vwc.toFixed(1)}%` : "—"}
          </strong>
        </div>
        <div className="relative h-2.5 rounded-full bg-muted overflow-hidden border">
          <div
            className="absolute inset-y-0 bg-emerald-500/30 border-x border-emerald-500"
            style={{ left: `${vwcBandL}%`, width: `${vwcBandW}%` }}
          />
          {vwcPos !== null && (
            <div
              className="absolute top-1/2 h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-sky-400 ring-2 ring-card"
              style={{ left: `${vwcPos}%` }}
            />
          )}
        </div>
      </div>

      <div className="space-y-1">
        <div className="flex justify-between text-xs">
          <span className="text-muted-foreground">Pore EC</span>
          <strong className={ecHigh ? "text-amber-400" : "text-foreground"}>
            {ec !== null ? `${ec.toFixed(2)} mS` : "—"}
          </strong>
        </div>
        <div className="relative h-2.5 rounded-full bg-muted overflow-hidden border">
          <div
            className="absolute inset-y-0 bg-emerald-500/30 border-x border-emerald-500"
            style={{ left: `${ecBandL}%`, width: `${ecBandW}%` }}
          />
          {ecPos !== null && (
            <div
              className={cn(
                "absolute top-1/2 h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full ring-2 ring-card",
                ecHigh ? "bg-amber-400" : "bg-emerald-400",
              )}
              style={{ left: `${ecPos}%` }}
            />
          )}
        </div>
      </div>
    </div>
  );
}

/** Option C Room-Level 2D Steering Quadrant Map (VWC % × Pore EC) */
export function SteeringQuadrantMap({
  roomName,
  zones,
  onSelectZone,
}: {
  roomName: string;
  zones: Zone[];
  onSelectZone: (zoneId: number) => void;
}) {
  if (zones.length === 0) return null;
  const unread = zones.filter((z) => z.live.vwc === null || z.live.ec === null);
  const avgP2 = zones.reduce((s, z) => s + z.params.p2_threshold, 0) / zones.length;
  const avgP1 = zones.reduce((s, z) => s + z.params.p1_target, 0) / zones.length;
  const avgEcT = zones.reduce((s, z) => s + z.params.ec_target_p2, 0) / zones.length;

  const vMin = 35;
  const vMax = 80;
  const eMin = 1.5;
  const eMax = 8.5;

  const xOf = (v: number) => 44 + ((Math.max(vMin, Math.min(vMax, v)) - vMin) / (vMax - vMin)) * 520;
  const yOf = (e: number) => 166 - ((Math.max(eMin, Math.min(eMax, e)) - eMin) / (eMax - eMin)) * 144;

  const boxX = xOf(avgP2);
  const boxW = Math.max(36, xOf(avgP1) - boxX);
  const boxY = yOf(avgEcT + 0.7);
  const boxH = Math.max(24, yOf(avgEcT - 0.7) - boxY);

  return (
    <Card>
      <CardContent className="p-4 space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
          <span className="font-semibold">
            {roomName} · 2D Crop-Steering Quadrant (VWC % × Pore EC)
          </span>
          <span className="text-muted-foreground">
            Click any table dot to open full Zone Detail
          </span>
        </div>
        <svg viewBox="0 0 600 194" className="w-full h-[185px] block select-none">
          <rect x="44" y="16" width="520" height="154" rx="8" fill="currentColor" opacity="0.04" stroke="currentColor" strokeOpacity="0.18" />
          {/* Sweet-spot target box */}
          <rect
            x={boxX}
            y={boxY}
            width={boxW}
            height={boxH}
            rx="5"
            fill="#10b981"
            fillOpacity="0.16"
            stroke="#10b981"
            strokeDasharray="4 3"
          />
          <text
            x={boxX + boxW / 2}
            y={boxY + boxH + 12}
            textAnchor="middle"
            fontSize="9"
            fill="#10b981"
            fontWeight="600"
          >
            TARGET ({avgP2.toFixed(0)}–{avgP1.toFixed(0)}% · {avgEcT.toFixed(1)} mS)
          </text>
          {/* Quadrant hints */}
          <text x="54" y="32" fontSize="9.5" fill="#f59e0b" opacity="0.85">
            Dry + High EC (Generative / Stacking)
          </text>
          <text x="554" y="160" textAnchor="end" fontSize="9.5" fill="#38bdf8" opacity="0.85">
            Wet + Low EC (Vegetative / Dilute)
          </text>
          {/* Axes */}
          <text x="304" y="188" textAnchor="middle" fontSize="10" fill="currentColor" opacity="0.55">
            Substrate VWC % (35% ← → 80%)
          </text>
          <text
            x="16"
            y="95"
            textAnchor="middle"
            fontSize="10"
            fill="currentColor"
            opacity="0.55"
            transform="rotate(-90 16 95)"
          >
            Pore EC (mS)
          </text>
          {/* Clickable Table Dots */}
          {zones.map((z, idx) => {
            if (z.live.vwc === null || z.live.ec === null) return null;
            const cx = xOf(z.live.vwc);
            const cy = yOf(z.live.ec);
            const high = z.live.ec > z.params.ec_target_p2 * 1.15;
            const fill = high ? "#f59e0b" : "#38bdf8";
            const leftSide = idx % 2 === 1;
            return (
              <g
                key={z.id}
                onClick={() => onSelectZone(z.id)}
                className="cursor-pointer"
              >
                <circle cx={cx} cy={cy} r="10" fill={fill} opacity="0.2" />
                <circle cx={cx} cy={cy} r="5.5" fill={fill} stroke="#09090b" strokeWidth="1.6" />
                <text
                  x={leftSide ? cx - 9 : cx + 9}
                  y={cy + 3.5}
                  textAnchor={leftSide ? "end" : "start"}
                  fontSize="10"
                  fontWeight="600"
                  fill={high ? "#fbbf24" : "currentColor"}
                >
                  Z{z.id} ({z.live.vwc?.toFixed(0) ?? "—"}% · {z.live.ec?.toFixed(1) ?? "—"})
                </text>
              </g>
            );
          })}
        </svg>
        {unread.length > 0 && (
          <p className="text-xs text-amber-500">
            Not on the map, no reading: {unread.map((z) => z.name).join(", ")}
          </p>
        )}
      </CardContent>
    </Card>
  );
}

/** Dedicated Drying & Curing Vault Card (DryCure Room Mode — 60/60 band + Mold Risk Index, no irrigation clutter) */
export function DryCureVaultCard({
  room,
  onOpenClimate,
}: {
  room: Room;
  onOpenClimate: () => void;
}) {
  const temp = room.env.air_temp_c ?? null;
  const rh = room.env.humidity_pct ?? null;
  const dp = room.env.dew_point_c ?? null;
  const mold = room.env.mold_risk_pct ?? null;
  const tMin = room.climate?.dry_temp_min_c ?? 15.5;
  const tMax = room.climate?.dry_temp_max_c ?? 19.5;
  const rhMin = room.climate?.dry_rh_min_pct ?? 55.0;
  const rhMax = room.climate?.dry_rh_max_pct ?? 63.0;
  const inTemp = temp !== null && temp >= tMin && temp <= tMax;
  const inRh = rh !== null && rh >= rhMin && rh <= rhMax;
  const dayPct = Math.min(100, Math.round((room.grow_day / Math.max(1, room.grow_total_days)) * 100));

  return (
    <Card
      role="button"
      tabIndex={0}
      onClick={onOpenClimate}
      onKeyDown={(e) => e.key === "Enter" && onOpenClimate()}
      className="cursor-pointer transition-colors hover:border-primary/50"
    >
      <CardContent className="p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-lg font-semibold tracking-tight">{room.name}</h2>
            <Badge variant="info">Dry &amp; Cure Vault</Badge>
            <Badge variant="secondary" className="tabular-nums">
              Dry Day {room.grow_day} / {room.grow_total_days}
            </Badge>
          </div>
          <Badge variant={inTemp && inRh && mold !== null && mold < 45 ? "success" : "warning"}>
            <ShieldCheck className="h-3.5 w-3.5" />
            {temp === null || rh === null
              ? "No reading"
              : inTemp && inRh
                ? "60/60 Band Optimal"
                : "Excursion Watch"}
          </Badge>
        </div>

        <div className="flex items-center gap-2 max-w-xs">
          <Progress value={dayPct} className="h-1.5" />
          <span className="text-xs text-muted-foreground tabular-nums whitespace-nowrap">
            {dayPct}% cure
          </span>
        </div>

        <div className="grid gap-3 sm:grid-cols-4 tabular-nums">
          <div className="rounded-lg border bg-muted/35 p-3">
            <span className="text-[11px] text-muted-foreground flex items-center gap-1">
              <Thermometer className="h-3.5 w-3.5 text-sky-400" /> Vault Temp
            </span>
            <p className="mt-1 text-2xl font-bold">{temp?.toFixed(1) ?? "—"}°C</p>
            <span className="text-[11px] text-muted-foreground">
              Band {tMin.toFixed(1)}–{tMax.toFixed(1)}°C
            </span>
          </div>
          <div className="rounded-lg border bg-muted/35 p-3">
            <span className="text-[11px] text-muted-foreground flex items-center gap-1">
              <Wind className="h-3.5 w-3.5 text-cyan-400" /> Humidity (RH)
            </span>
            <p className="mt-1 text-2xl font-bold">{rh?.toFixed(1) ?? "—"}%</p>
            <span className="text-[11px] text-muted-foreground">
              Band {rhMin.toFixed(0)}–{rhMax.toFixed(0)}%
            </span>
          </div>
          <div className="rounded-lg border bg-muted/35 p-3">
            <span className="text-[11px] text-muted-foreground">Dew Point / VPD</span>
            <p className="mt-1 text-2xl font-bold">{dp?.toFixed(1) ?? "—"}°C</p>
            <span className="text-[11px] text-muted-foreground">
              VPD {room.env.vpd_kpa?.toFixed(2) ?? "—"} kPa
            </span>
          </div>
          <div className="rounded-lg border bg-muted/35 p-3">
            <span className="text-[11px] text-muted-foreground">Mold Risk Index</span>
            <p
              className={cn(
                "mt-1 text-2xl font-bold",
                mold === null
                  ? "text-muted-foreground"
                  : mold >= 60 ? "text-destructive" : mold >= 35 ? "text-amber-400" : "text-emerald-400",
              )}
            >
              {mold?.toFixed(0) ?? "—"}%
            </p>
            <Progress
              value={mold ?? 0}
              className="mt-1 h-1.5"
              indicatorClassName={
                (mold ?? 0) >= 60 ? "bg-destructive" : (mold ?? 0) >= 35 ? "bg-amber-500" : "bg-emerald-500"
              }
            />
          </div>
        </div>
      </CardContent>
    </Card>
  );
}
