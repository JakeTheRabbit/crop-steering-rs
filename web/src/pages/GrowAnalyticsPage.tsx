import * as React from "react";
import {
  ArrowLeftRight,
  Camera,
  Download,
  Film,
  Image as ImageIcon,
  Maximize2,
  Pause,
  Play,
  SkipBack,
  SkipForward,
  Sparkles,
  Upload,
} from "lucide-react";
import {
  CartesianGrid,
  Legend,
  Line,
  LineChart,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Dialog } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { api } from "@/lib/api";
import type { GrowRun, OverviewResponse } from "@/lib/types";
import { cn } from "@/lib/utils";

type StageName = "Stretch" | "Bulk" | "Ripen";

interface DayPoint {
  day: number;
  stage: StageName;
  vwc: number;
  drybackPct: number;
  poreEc: number;
  feedEc: number;
  airTemp: number;
  rh: number;
  vpd: number;
  ppfd: number;
  co2: number;
  waterL: number;
}

interface ReplayRun {
  id: string;
  label: string;
  shortName: string;
  room: string;
  cultivar: string;
  startDate: string; // YYYY-MM-DD
  totalDays: number;
  recordedDays: number; // < totalDays when run is currently active
  yieldGPerM2: number | null;
  cameraId: string;
  hueBase: number; // canopy foliage base hue
  fadeHue: number; // late flower anthocyanin/fade hue
  seed: number;
  notes: string;
  series: DayPoint[];
}

interface MilestonePin {
  day: number;
  title: string;
  note: string;
}

const MILESTONES: MilestonePin[] = [
  { day: 1, title: "Flip Day", note: "12/12 initiation · generative dryback starts" },
  { day: 14, title: "Stretch Peak", note: "Rapid internode elongation · EC climbing" },
  { day: 21, title: "Day 21 Defol", note: "Heavy leaf strip · transition to vegetative Bulk" },
  { day: 35, title: "Mid Bulk", note: "Peak PPFD & CO₂ · high daily water uptake" },
  { day: 49, title: "Peak Resin", note: "Bulk complete · begin Ripen generative steer" },
  { day: 60, title: "Ripen Fade", note: "Temp & EC taper · trichome maturity check" },
];

const GRAPH_TOGGLES = [
  { id: "vwc", label: "VWC & Dryback" },
  { id: "ec", label: "Pore & Feed EC" },
  { id: "climate", label: "Temp & VPD" },
  { id: "light", label: "PPFD & CO₂" },
] as const;

type GraphId = (typeof GRAPH_TOGGLES)[number]["id"];

function round2(n: number): number {
  return Number(n.toFixed(2));
}

function round1(n: number): number {
  return Number(n.toFixed(1));
}

function addDaysIso(iso: string, days: number): string {
  const d = new Date(`${iso}T00:00:00`);
  d.setDate(d.getDate() + days);
  return d.toISOString().slice(0, 10);
}

function stageForDay(day: number): StageName {
  if (day <= 21) return "Stretch";
  if (day <= 49) return "Bulk";
  return "Ripen";
}

function generateRunSeries(cfg: {
  totalDays: number;
  seed: number;
  vwcBias: number;
  drybackBias: number;
  ecBias: number;
  tempBias: number;
  vpdBias: number;
  ppfdPeak: number;
  co2Peak: number;
}): DayPoint[] {
  const out: DayPoint[] = [];
  for (let d = 1; d <= cfg.totalDays; d++) {
    const stage = stageForDay(d);
    const w1 = Math.sin(d * 0.55 + cfg.seed * 1.7);
    const w2 = Math.cos(d * 0.27 + cfg.seed * 2.3);
    const noise = w1 * 0.55 + w2 * 0.45;

    let vwcBase = 62;
    let drybackBase = 16;
    let poreEcBase = 5.4;
    let feedEcBase = 3.0;
    let tempBase = 26.8;
    let vpdBase = 1.28;
    let ppfdBase = cfg.ppfdPeak * 0.78;
    let co2Base = cfg.co2Peak * 0.85;
    let waterBase = 1.6;

    if (stage === "Stretch") {
      const t = (d - 1) / 20;
      vwcBase = 61 - t * 3.5;
      drybackBase = 15.5 + t * 4.5;
      poreEcBase = 4.6 + t * 2.6;
      feedEcBase = 2.9 + t * 0.25;
      tempBase = 27.4 - t * 0.4;
      vpdBase = 1.18 + t * 0.16;
      ppfdBase = cfg.ppfdPeak * (0.68 + t * 0.26);
      co2Base = cfg.co2Peak * (0.78 + t * 0.2);
      waterBase = 1.2 + t * 0.85;
    } else if (stage === "Bulk") {
      const t = (d - 22) / 27;
      vwcBase = 63.5 + Math.sin(t * Math.PI) * 2.2;
      drybackBase = 12.2 - Math.sin(t * Math.PI) * 1.4;
      poreEcBase = 5.2 - Math.sin(t * Math.PI) * 0.7;
      feedEcBase = 3.0 - t * 0.15;
      tempBase = 26.6 - t * 0.8;
      vpdBase = 1.26 + t * 0.14;
      ppfdBase = cfg.ppfdPeak * (0.95 + Math.sin(t * Math.PI) * 0.05);
      co2Base = cfg.co2Peak * (0.98 - t * 0.08);
      waterBase = 2.2 + Math.sin(t * Math.PI) * 0.55;
    } else {
      const t = Math.min(1, (d - 50) / Math.max(1, cfg.totalDays - 50));
      vwcBase = 59.5 - t * 7.5;
      drybackBase = 16.5 + t * 5.8;
      poreEcBase = 5.4 + Math.sin(t * Math.PI * 0.7) * 1.4 - t * 2.0;
      feedEcBase = 2.6 - t * 1.5;
      tempBase = 25.0 - t * 3.4;
      vpdBase = 1.38 + t * 0.14;
      ppfdBase = cfg.ppfdPeak * (0.88 - t * 0.22);
      co2Base = cfg.co2Peak * (0.72 - t * 0.34);
      waterBase = 1.9 - t * 0.75;
    }

    const airTemp = round1(Math.max(18, Math.min(31, tempBase + cfg.tempBias + noise * 0.45)));
    const vpd = round2(Math.max(0.7, Math.min(1.9, vpdBase + cfg.vpdBias + noise * 0.06)));
    // Derive realistic RH from Temp & VPD
    const svp = 0.6108 * Math.exp((17.27 * airTemp) / (airTemp + 237.3));
    const rh = round1(Math.max(38, Math.min(78, (1 - vpd / svp) * 100)));

    out.push({
      day: d,
      stage,
      vwc: round1(Math.max(36, Math.min(74, vwcBase + cfg.vwcBias + noise * 1.3))),
      drybackPct: round1(Math.max(6, Math.min(28, drybackBase + cfg.drybackBias - noise * 0.9))),
      poreEc: round2(Math.max(1.8, Math.min(10.5, poreEcBase + cfg.ecBias + noise * 0.28))),
      feedEc: round2(Math.max(0.6, Math.min(4.2, feedEcBase + cfg.ecBias * 0.25 + w2 * 0.06))),
      airTemp,
      rh,
      vpd,
      ppfd: Math.round(Math.max(350, Math.min(1350, ppfdBase + noise * 18))),
      co2: Math.round(Math.max(420, Math.min(1550, co2Base + w1 * 32))),
      waterL: round2(Math.max(0.6, waterBase + w2 * 0.12)),
    });
  }
  return out;
}

function buildSeedRuns(): ReplayRun[] {
  const today = new Date().toISOString().slice(0, 10);
  return [
    {
      id: "run-pm-current",
      label: "Flower A · Permanent Marker (Current · D38)",
      shortName: "PM · Current",
      room: "Flower 1",
      cultivar: "Permanent Marker",
      startDate: addDaysIso(today, -37),
      totalDays: 63,
      recordedDays: 38,
      yieldGPerM2: null,
      cameraId: "CAM-A-CANOPY",
      hueBase: 132,
      fadeHue: 288,
      seed: 1.1,
      notes: "Active batch on Athena Pro generative stretch → steady bulk; slightly tighter VPD than Batch #12.",
      series: generateRunSeries({
        totalDays: 63,
        seed: 1.1,
        vwcBias: 0.4,
        drybackBias: 0.3,
        ecBias: 0.15,
        tempBias: -0.2,
        vpdBias: 0.02,
        ppfdPeak: 1040,
        co2Peak: 1220,
      }),
    },
    {
      id: "run-pm-golden",
      label: "Flower A · Permanent Marker (Golden · 742 g/m²)",
      shortName: "PM · Golden #12",
      room: "Flower 1",
      cultivar: "Permanent Marker",
      startDate: addDaysIso(today, -124),
      totalDays: 63,
      recordedDays: 63,
      yieldGPerM2: 742,
      cameraId: "CAM-A-CANOPY",
      hueBase: 128,
      fadeHue: 294,
      seed: 2.7,
      notes: "Facility benchmark harvest. Dialed 18% Stretch drybacks, 11.5% Bulk drybacks, crisp 21.5°C Ripen finish.",
      series: generateRunSeries({
        totalDays: 63,
        seed: 2.7,
        vwcBias: 0.9,
        drybackBias: -0.4,
        ecBias: -0.1,
        tempBias: 0.0,
        vpdBias: -0.02,
        ppfdPeak: 1080,
        co2Peak: 1260,
      }),
    },
    {
      id: "run-cap-junky",
      label: "Flower A · Cap Junky (Batch #11 · 695 g/m²)",
      shortName: "Cap Junky #11",
      room: "Flower 1",
      cultivar: "Cap Junky",
      startDate: addDaysIso(today, -198),
      totalDays: 63,
      recordedDays: 63,
      yieldGPerM2: 695,
      cameraId: "CAM-A-CANOPY",
      hueBase: 142,
      fadeHue: 268,
      seed: 4.3,
      notes: "Higher EC stack (7.6 mS peak in stretch) with heavy frost density; slight tip burn Week 6.",
      series: generateRunSeries({
        totalDays: 63,
        seed: 4.3,
        vwcBias: -1.4,
        drybackBias: 1.6,
        ecBias: 0.65,
        tempBias: 0.45,
        vpdBias: 0.08,
        ppfdPeak: 1000,
        co2Peak: 1180,
      }),
    },
    {
      id: "run-zoap-b",
      label: "Flower B · Zoap (Batch #09 · 718 g/m²)",
      shortName: "Zoap #09",
      room: "Flower 2",
      cultivar: "Zoap",
      startDate: addDaysIso(today, -162),
      totalDays: 63,
      recordedDays: 63,
      yieldGPerM2: 718,
      cameraId: "CAM-B-CANOPY",
      hueBase: 124,
      fadeHue: 312,
      seed: 6.2,
      notes: "Deep purple fade under cooler nights (20.8°C Ripen); strong terpene retention with extended flush.",
      series: generateRunSeries({
        totalDays: 63,
        seed: 6.2,
        vwcBias: 1.3,
        drybackBias: -0.9,
        ecBias: -0.35,
        tempBias: -0.65,
        vpdBias: -0.06,
        ppfdPeak: 980,
        co2Peak: 1140,
      }),
    },
  ];
}

function buildRunFromServer(r: GrowRun, idx: number): ReplayRun {
  const startIso = r.started_at.slice(0, 10) || new Date().toISOString().slice(0, 10);
  const seed = 8.3 + idx * 1.9;
  const totalDays = 63;
  return {
    id: `srv-${r.id}`,
    label: `${r.name} · ${r.cultivar}`,
    shortName: r.name,
    room: r.room_id,
    cultivar: r.cultivar,
    startDate: startIso,
    totalDays,
    recordedDays: r.ended_at ? totalDays : 42,
    yieldGPerM2: r.ended_at ? 710 : null,
    cameraId: `CAM-${r.room_id.toUpperCase()}`,
    hueBase: 130 + (idx % 3) * 6,
    fadeHue: 280 + (idx % 3) * 14,
    seed,
    notes: r.notes || "Saved run from server database.",
    series: generateRunSeries({
      totalDays,
      seed,
      vwcBias: (idx % 3) - 1,
      drybackBias: 0.4,
      ecBias: 0.2,
      tempBias: 0.1,
      vpdBias: 0.0,
      ppfdPeak: 1020,
      co2Peak: 1200,
    }),
  };
}

/** Procedural high-craft SVG canopy time-lapse frame for Day D */
function CanopyTimelapseSvg({
  run,
  day,
  point,
}: {
  run: ReplayRun;
  day: number;
  point: DayPoint;
}) {
  const progress = Math.max(0, Math.min(1, (day - 1) / Math.max(1, run.totalDays - 1)));
  // Height rises steeply in Stretch (0..0.33), plateaus in Bulk/Ripen
  const stretchFactor = Math.min(1, progress / 0.36);
  const bulkFactor = Math.max(0, Math.min(1, (progress - 0.25) / 0.55));
  const ripenFactor = Math.max(0, Math.min(1, (progress - 0.72) / 0.28));

  const lightOpacity = Math.max(0.14, Math.min(0.45, (point.ppfd / 1150) * 0.38));

  // Canopy leaf color shifts from bright veg green → deep emerald → anthocyanin/autumn fade
  const leafHue = Math.round(
    run.hueBase * (1 - ripenFactor * 0.55) + (run.fadeHue - 240) * (ripenFactor * 0.35),
  );
  const leafSat = Math.round(48 - ripenFactor * 10);
  const leafLight = Math.round(30 - bulkFactor * 4 + ripenFactor * 3);

  // Bud colas appear after Day 15, swell through Day 55, frost + purple fade in Ripen
  const colaVisible = day >= 14;
  const colaScale = colaVisible ? Math.min(1, (day - 13) / 36) : 0;
  const budHue =
    ripenFactor > 0.15
      ? Math.round(98 * (1 - ripenFactor) + run.fadeHue * ripenFactor)
      : 104;
  const budSat = Math.round(42 + ripenFactor * 16);
  const budLight = Math.round(42 + bulkFactor * 6 - ripenFactor * 4);

  const plants = [0, 1, 2, 3, 4, 5, 6];
  const gradId = `beam-${run.id}-${day}`;
  const roomBgId = `room-${run.id}`;

  return (
    <svg
      viewBox="0 0 640 340"
      className="h-full w-full block select-none"
      role="img"
      aria-label={`${run.shortName} canopy timelapse Day ${day}`}
    >
      <defs>
        <linearGradient id={roomBgId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#09090b" />
          <stop offset="55%" stopColor="#141418" />
          <stop offset="100%" stopColor="#0c0c10" />
        </linearGradient>
        <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#fef3c7" stopOpacity={lightOpacity} />
          <stop offset="70%" stopColor="#fde68a" stopOpacity={lightOpacity * 0.25} />
          <stop offset="100%" stopColor="#fde68a" stopOpacity={0} />
        </linearGradient>
      </defs>

      {/* Grow Room Wall & Perspective Floor */}
      <rect width="640" height="340" fill={`url(#${roomBgId})`} />
      {/* Subtle reflective wall panels */}
      <line x1="90" y1="0" x2="90" y2="270" stroke="#27272a" strokeWidth="1" opacity="0.6" />
      <line x1="550" y1="0" x2="550" y2="270" stroke="#27272a" strokeWidth="1" opacity="0.6" />
      <line x1="0" y1="270" x2="640" y2="270" stroke="#27272a" strokeWidth="1" />

      {/* Overhead LED Bar Fixtures + Light Cone */}
      <polygon points="75,30 565,30 620,285 20,285" fill={`url(#${gradId})`} />
      <rect x="70" y="22" width="500" height="8" rx="3" fill="#27272a" stroke="#3f3f46" />
      {[100, 185, 270, 355, 440, 525].map((x) => (
        <rect
          key={x}
          x={x}
          y="28"
          width="36"
          height="3"
          rx="1.5"
          fill="#fef08a"
          opacity={0.55 + lightOpacity}
        />
      ))}

      {/* Rolling Bench & Rockwool Slabs */}
      <rect x="36" y="266" width="568" height="22" rx="4" fill="#1f2026" stroke="#3f3f46" />
      {plants.map((i) => {
        const cx = 86 + i * 78;
        return (
          <g key={`slab-${i}`}>
            <rect
              x={cx - 24}
              y="252"
              width="48"
              height="16"
              rx="3"
              fill="#e4e4e7"
              opacity="0.88"
            />
            <rect x={cx - 24} y="252" width="48" height="4" rx="1" fill="#18181b" opacity="0.35" />
            {/* Drip emitter stake */}
            <line x1={cx + 10} y1="246" x2={cx + 10} y2="256" stroke="#38bdf8" strokeWidth="2" />
          </g>
        );
      })}

      {/* First Trellis Layer */}
      <line x1="44" y1="204" x2="596" y2="204" stroke="#d4d4d8" strokeWidth="1.2" opacity="0.32" strokeDasharray="6 6" />
      {/* Second Trellis Layer (visible once stretch crosses it) */}
      {day >= 12 && (
        <line x1="44" y1="150" x2="596" y2="150" stroke="#d4d4d8" strokeWidth="1.2" opacity="0.28" strokeDasharray="6 6" />
      )}

      {/* Evolving Canopy Plants & Colas */}
      {plants.map((i) => {
        const cx = 86 + i * 78;
        const variance = Math.sin((i + 1) * 2.1 + run.seed * 3.1);
        const plantH = 44 + stretchFactor * 116 + bulkFactor * 14 + variance * 9;
        const topY = 252 - plantH;
        const spread = 22 + stretchFactor * 18 + bulkFactor * 12;

        return (
          <g key={`plant-${i}`}>
            {/* Main stalk & side branches */}
            <line
              x1={cx}
              y1="252"
              x2={cx}
              y2={topY + 14}
              stroke="#365314"
              strokeWidth={3 + bulkFactor * 1.5}
              strokeLinecap="round"
            />
            <line
              x1={cx}
              y1={252 - plantH * 0.45}
              x2={cx - spread * 0.72}
              y2={topY + 26}
              stroke="#365314"
              strokeWidth="2"
              strokeLinecap="round"
            />
            <line
              x1={cx}
              y1={252 - plantH * 0.48}
              x2={cx + spread * 0.72}
              y2={topY + 24}
              stroke="#365314"
              strokeWidth="2"
              strokeLinecap="round"
            />

            {/* Foliage clusters */}
            <ellipse
              cx={cx}
              cy={topY + plantH * 0.45}
              rx={spread}
              ry={Math.max(16, plantH * 0.34)}
              fill={`hsl(${leafHue}, ${leafSat}%, ${leafLight}%)`}
              opacity="0.92"
            />
            <ellipse
              cx={cx - spread * 0.48}
              cy={topY + plantH * 0.36}
              rx={spread * 0.65}
              ry={Math.max(12, plantH * 0.24)}
              fill={`hsl(${leafHue + 6}, ${leafSat}%, ${leafLight + 4}%)`}
              opacity="0.88"
            />
            <ellipse
              cx={cx + spread * 0.48}
              cy={topY + plantH * 0.38}
              rx={spread * 0.65}
              ry={Math.max(12, plantH * 0.24)}
              fill={`hsl(${leafHue - 5}, ${leafSat}%, ${leafLight + 2}%)`}
              opacity="0.88"
            />

            {/* Flowering Colas (3 tops per plant) */}
            {colaVisible && (
              <g>
                {[-0.58, 0, 0.58].map((offset, k) => {
                  const bx = cx + offset * spread;
                  const by = topY + (k === 1 ? 8 : 22) - colaScale * 6;
                  const rx = 5 + colaScale * (k === 1 ? 10 : 7.5);
                  const ry = 8 + colaScale * (k === 1 ? 22 : 16);
                  return (
                    <g key={`cola-${i}-${k}`}>
                      <ellipse
                        cx={bx}
                        cy={by}
                        rx={rx}
                        ry={ry}
                        fill={`hsl(${budHue}, ${budSat}%, ${budLight}%)`}
                      />
                      {/* Trichome frost highlight */}
                      {day >= 30 && (
                        <ellipse
                          cx={bx - rx * 0.2}
                          cy={by - ry * 0.18}
                          rx={rx * 0.48}
                          ry={ry * 0.52}
                          fill="#f4f4f5"
                          opacity={0.14 + ripenFactor * 0.24}
                        />
                      )}
                      {/* Orange/amber pistils in late bulk / ripen */}
                      {day >= 40 && (
                        <circle
                          cx={bx + rx * 0.22}
                          cy={by - ry * 0.1}
                          r={1.6 + ripenFactor * 1.1}
                          fill="#f59e0b"
                          opacity={0.55 + ripenFactor * 0.35}
                        />
                      )}
                    </g>
                  );
                })}
              </g>
            )}
          </g>
        );
      })}

      {/* Subtle scanline / lens vignette */}
      <rect
        width="640"
        height="340"
        fill="none"
        stroke="#09090b"
        strokeWidth="12"
        opacity="0.35"
      />
    </svg>
  );
}

interface TimeLapsePaneProps {
  slot: "A" | "B";
  run: ReplayRun;
  day: number;
  point: DayPoint;
  uploadedFrames: string[];
  cameraUrlTemplate: string;
  onUploadFrames: (urls: string[]) => void;
  onOpenCameraConfig: () => void;
  onOpenLightbox: () => void;
}

function TimeLapsePane({
  slot,
  run,
  day,
  point,
  uploadedFrames,
  cameraUrlTemplate,
  onUploadFrames,
  onOpenCameraConfig,
  onOpenLightbox,
}: TimeLapsePaneProps) {
  const fileRef = React.useRef<HTMLInputElement | null>(null);
  const [imgErr, setImgErr] = React.useState(false);

  const isProjected = day > run.recordedDays;
  const frameDate = addDaysIso(run.startDate, day - 1);

  const uploadedUrl = React.useMemo(() => {
    if (uploadedFrames.length === 0) return null;
    const idx = Math.min(
      uploadedFrames.length - 1,
      Math.floor(((day - 1) / Math.max(1, run.totalDays)) * uploadedFrames.length),
    );
    return uploadedFrames[idx] ?? null;
  }, [uploadedFrames, day, run.totalDays]);

  const templateUrl = React.useMemo(() => {
    const trimmed = cameraUrlTemplate.trim();
    if (!trimmed) return null;
    return trimmed
      .replace(/\{day\}/g, String(day))
      .replace(/\{date\}/g, frameDate)
      .replace(/\{run\}/g, encodeURIComponent(run.id));
  }, [cameraUrlTemplate, day, frameDate, run.id]);

  React.useEffect(() => {
    setImgErr(false);
  }, [templateUrl, uploadedUrl]);

  const activePhotoUrl = uploadedUrl || (!imgErr ? templateUrl : null);

  function handleFileChange(e: React.ChangeEvent<HTMLInputElement>) {
    const files = Array.from(e.target.files ?? []).sort((a, b) =>
      a.name.localeCompare(b.name),
    );
    if (files.length === 0) return;
    const urls = files.map((f) => URL.createObjectURL(f));
    onUploadFrames(urls);
    e.target.value = "";
  }

  return (
    <div className="overflow-hidden rounded-xl border bg-zinc-950 text-zinc-100 shadow-sm">
      {/* Top Viewport Header Bar */}
      <div className="flex items-center justify-between gap-2 border-b border-zinc-800/90 bg-zinc-900/90 px-3 py-2 text-xs">
        <div className="flex items-center gap-2 min-w-0">
          <span
            className={cn(
              "inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-md text-[11px] font-bold",
              slot === "A"
                ? "bg-emerald-500/20 text-emerald-300 border border-emerald-500/40"
                : "bg-sky-500/20 text-sky-300 border border-sky-500/40",
            )}
          >
            {slot}
          </span>
          <div className="min-w-0">
            <p className="truncate font-semibold text-zinc-100">
              {run.shortName}
            </p>
            <p className="truncate text-[10px] text-zinc-400 tabular-nums">
              {run.room} · {run.cultivar} · {frameDate}
            </p>
          </div>
        </div>
        <div className="flex items-center gap-1 shrink-0">
          <input
            ref={fileRef}
            type="file"
            multiple
            accept="image/*"
            className="hidden"
            onChange={handleFileChange}
          />
          <button
            type="button"
            title="Upload local time-lapse frames"
            onClick={() => fileRef.current?.click()}
            className="inline-flex h-7 items-center gap-1 rounded-md border border-zinc-700/80 bg-zinc-800/80 px-2 text-[11px] text-zinc-200 hover:bg-zinc-700 cursor-pointer"
          >
            <Upload className="h-3 w-3" />
            <span className="hidden sm:inline">Frames</span>
          </button>
          <button
            type="button"
            title="Configure Home Assistant camera / timelapse URL"
            onClick={onOpenCameraConfig}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-zinc-700/80 bg-zinc-800/80 text-zinc-200 hover:bg-zinc-700 cursor-pointer"
          >
            <Camera className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            title="Inspect Day Snapshot"
            onClick={onOpenLightbox}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-zinc-700/80 bg-zinc-800/80 text-zinc-200 hover:bg-zinc-700 cursor-pointer"
          >
            <Maximize2 className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Viewport Canvas */}
      <div className="relative aspect-[16/9] w-full bg-zinc-950 overflow-hidden">
        {activePhotoUrl ? (
          <img
            src={activePhotoUrl}
            alt={`${run.shortName} Day ${day}`}
            onError={() => setImgErr(true)}
            className="h-full w-full object-cover"
          />
        ) : (
          <CanopyTimelapseSvg run={run} day={day} point={point} />
        )}

        {/* Top-Left Camera HUD */}
        <div className="pointer-events-none absolute top-2.5 left-2.5 flex flex-wrap items-center gap-1.5">
          <span className="inline-flex items-center gap-1.5 rounded-md bg-black/70 px-2 py-0.5 text-[11px] font-semibold backdrop-blur-sm tabular-nums">
            <span
              className={cn(
                "h-2 w-2 rounded-full",
                slot === "A" ? "bg-emerald-400" : "bg-sky-400",
              )}
            />
            Day {day} / {run.totalDays}
          </span>
          <span
            className={cn(
              "rounded-md px-2 py-0.5 text-[10px] font-semibold uppercase tracking-wide backdrop-blur-sm",
              point.stage === "Stretch"
                ? "bg-violet-500/30 text-violet-200 border border-violet-400/30"
                : point.stage === "Bulk"
                  ? "bg-emerald-500/30 text-emerald-200 border border-emerald-400/30"
                  : "bg-amber-500/30 text-amber-200 border border-amber-400/30",
            )}
          >
            {point.stage}
          </span>
          {isProjected && (
            <span className="rounded-md bg-amber-500/25 border border-amber-400/40 px-2 py-0.5 text-[10px] font-medium text-amber-200 backdrop-blur-sm">
              Projected (&gt; D{run.recordedDays})
            </span>
          )}
        </div>

        {/* Top-Right Camera ID & Yield Badge */}
        <div className="pointer-events-none absolute top-2.5 right-2.5 flex items-center gap-1.5">
          {run.yieldGPerM2 !== null && (
            <span className="rounded-md bg-black/70 px-2 py-0.5 text-[10px] font-semibold text-emerald-300 backdrop-blur-sm tabular-nums">
              {run.yieldGPerM2} g/m²
            </span>
          )}
          <span className="hidden sm:inline-block rounded-md bg-black/60 px-2 py-0.5 font-mono text-[10px] text-zinc-300 backdrop-blur-sm">
            {uploadedUrl ? `IMG ${uploadedFrames.length}` : run.cameraId}
          </span>
        </div>

        {/* Bottom Translucent Telemetry HUD */}
        <div className="pointer-events-none absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/85 via-black/55 to-transparent px-3 pt-5 pb-2">
          <div className="grid grid-cols-3 sm:grid-cols-6 gap-x-2 gap-y-1 text-[11px] tabular-nums">
            <div>
              <span className="text-zinc-400 block text-[9px] uppercase">VWC</span>
              <span className="font-semibold text-sky-300">{point.vwc}%</span>
            </div>
            <div>
              <span className="text-zinc-400 block text-[9px] uppercase">Dryback</span>
              <span className="font-semibold text-indigo-300">{point.drybackPct}%</span>
            </div>
            <div>
              <span className="text-zinc-400 block text-[9px] uppercase">Pore EC</span>
              <span className="font-semibold text-emerald-300">{point.poreEc}</span>
            </div>
            <div>
              <span className="text-zinc-400 block text-[9px] uppercase">Air Temp</span>
              <span className="font-semibold text-amber-300">{point.airTemp}°C</span>
            </div>
            <div>
              <span className="text-zinc-400 block text-[9px] uppercase">VPD</span>
              <span className="font-semibold text-violet-300">{point.vpd} kPa</span>
            </div>
            <div>
              <span className="text-zinc-400 block text-[9px] uppercase">PPFD</span>
              <span className="font-semibold text-yellow-200">{point.ppfd}</span>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

interface GrowAnalyticsPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onNotify: (msg: string) => void;
}

export function GrowAnalyticsPage({
  selectedRoomId,
  onNotify,
}: GrowAnalyticsPageProps) {
  const [serverRuns, setServerRuns] = React.useState<GrowRun[]>([]);

  React.useEffect(() => {
    const roomFilter = selectedRoomId === "all" ? undefined : selectedRoomId;
    api
      .listRuns(roomFilter)
      .then((res) => setServerRuns(res.runs))
      .catch(() => {
        /* fallback cleanly to seeded comparison runs */
      });
  }, [selectedRoomId]);

  const allRuns = React.useMemo<ReplayRun[]>(() => {
    const seeds = buildSeedRuns();
    const mapped = serverRuns.map((r, i) => buildRunFromServer(r, i));
    return [...seeds, ...mapped];
  }, [serverRuns]);

  const [runAId, setRunAId] = React.useState<string>("run-pm-current");
  const [runBId, setRunBId] = React.useState<string>("run-pm-golden");

  const runA = allRuns.find((r) => r.id === runAId) ?? allRuns[0];
  const runB = allRuns.find((r) => r.id === runBId) ?? allRuns[1] ?? allRuns[0];

  const maxDay = Math.max(runA.totalDays, runB.totalDays);

  const [day, setDay] = React.useState<number>(35);
  const [playing, setPlaying] = React.useState<boolean>(false);
  const [speed, setSpeed] = React.useState<1 | 4 | 10>(4);
  const [visibleGraphs, setVisibleGraphs] = React.useState<Record<GraphId, boolean>>({
    vwc: true,
    ec: true,
    climate: true,
    light: true,
  });

  // Uploaded local frames & optional HA camera URL template per run
  const [framesByRun, setFramesByRun] = React.useState<Record<string, string[]>>({});
  const [cameraUrlByRun, setCameraUrlByRun] = React.useState<Record<string, string>>({});
  const [cameraModalRun, setCameraModalRun] = React.useState<ReplayRun | null>(null);
  const [cameraDraftUrl, setCameraDraftUrl] = React.useState("");
  const [lightboxOpen, setLightboxOpen] = React.useState(false);

  // Clamp day if runs change
  React.useEffect(() => {
    setDay((d) => Math.max(1, Math.min(maxDay, d)));
  }, [maxDay]);

  // Playback loop
  React.useEffect(() => {
    if (!playing) return;
    const ms = Math.round(1000 / speed);
    const id = window.setInterval(() => {
      setDay((prev) => (prev >= maxDay ? 1 : prev + 1));
    }, ms);
    return () => window.clearInterval(id);
  }, [playing, speed, maxDay]);

  // Keyboard transport shortcuts (Space, Left, Right)
  React.useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "SELECT" ||
          target.tagName === "TEXTAREA")
      ) {
        return;
      }
      if (e.code === "Space") {
        e.preventDefault();
        setPlaying((p) => !p);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        setPlaying(false);
        setDay((d) => Math.max(1, d - 1));
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        setPlaying(false);
        setDay((d) => Math.min(maxDay, d + 1));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [maxDay]);

  const pointA = runA.series[Math.min(day - 1, runA.series.length - 1)];
  const pointB = runB.series[Math.min(day - 1, runB.series.length - 1)];

  // Combined day-aligned dataset for synchronized Recharts graphs underneath
  const chartData = React.useMemo(() => {
    const rows = [];
    for (let d = 1; d <= maxDay; d++) {
      const a = runA.series[d - 1];
      const b = runB.series[d - 1];
      rows.push({
        day: d,
        label: `D${d}`,
        aVwc: a?.vwc ?? null,
        bVwc: b?.vwc ?? null,
        aDryback: a?.drybackPct ?? null,
        bDryback: b?.drybackPct ?? null,
        aPoreEc: a?.poreEc ?? null,
        bPoreEc: b?.poreEc ?? null,
        aFeedEc: a?.feedEc ?? null,
        bFeedEc: b?.feedEc ?? null,
        aTemp: a?.airTemp ?? null,
        bTemp: b?.airTemp ?? null,
        aVpd: a?.vpd ?? null,
        bVpd: b?.vpd ?? null,
        aPpfd: a?.ppfd ?? null,
        bPpfd: b?.ppfd ?? null,
        aCo2: a?.co2 ?? null,
        bCo2: b?.co2 ?? null,
      });
    }
    return rows;
  }, [runA, runB, maxDay]);

  // Run-level KPI summaries
  const summaryA = React.useMemo(() => {
    const slice = runA.series.slice(0, runA.recordedDays);
    const n = Math.max(1, slice.length);
    return {
      avgVpd: round2(slice.reduce((s, p) => s + p.vpd, 0) / n),
      avgDryback: round1(slice.reduce((s, p) => s + p.drybackPct, 0) / n),
      avgPoreEc: round2(slice.reduce((s, p) => s + p.poreEc, 0) / n),
      totalWaterL: round1(slice.reduce((s, p) => s + p.waterL, 0)),
    };
  }, [runA]);

  const summaryB = React.useMemo(() => {
    const slice = runB.series.slice(0, runB.recordedDays);
    const n = Math.max(1, slice.length);
    return {
      avgVpd: round2(slice.reduce((s, p) => s + p.vpd, 0) / n),
      avgDryback: round1(slice.reduce((s, p) => s + p.drybackPct, 0) / n),
      avgPoreEc: round2(slice.reduce((s, p) => s + p.poreEc, 0) / n),
      totalWaterL: round1(slice.reduce((s, p) => s + p.waterL, 0)),
    };
  }, [runB]);

  function handleChartClick(
    state: {
      activeLabel?: string | number;
      activeTooltipIndex?: number;
      activePayload?: { payload?: { day?: number } }[];
    } | null,
  ) {
    if (!state) return;
    const fromPayload = state.activePayload?.[0]?.payload?.day;
    const fromLabel =
      state.activeLabel !== undefined ? Number(state.activeLabel) : NaN;
    const fromIndex =
      typeof state.activeTooltipIndex === "number"
        ? chartData[state.activeTooltipIndex]?.day
        : undefined;
    const clicked =
      typeof fromPayload === "number" && Number.isFinite(fromPayload)
        ? fromPayload
        : Number.isFinite(fromLabel)
          ? fromLabel
          : typeof fromIndex === "number" && Number.isFinite(fromIndex)
            ? fromIndex
            : NaN;
    if (Number.isFinite(clicked) && clicked >= 1 && clicked <= maxDay) {
      setPlaying(false);
      setDay(Math.round(clicked));
    }
  }

  function exportComparisonCsv() {
    const header = [
      "day",
      "stage",
      `${runA.shortName}_vwc`,
      `${runB.shortName}_vwc`,
      `${runA.shortName}_dryback_pct`,
      `${runB.shortName}_dryback_pct`,
      `${runA.shortName}_pore_ec`,
      `${runB.shortName}_pore_ec`,
      `${runA.shortName}_temp_c`,
      `${runB.shortName}_temp_c`,
      `${runA.shortName}_vpd_kpa`,
      `${runB.shortName}_vpd_kpa`,
      `${runA.shortName}_ppfd`,
      `${runB.shortName}_ppfd`,
    ].join(",");
    const lines = chartData.map((r) =>
      [
        r.day,
        stageForDay(r.day),
        r.aVwc ?? "",
        r.bVwc ?? "",
        r.aDryback ?? "",
        r.bDryback ?? "",
        r.aPoreEc ?? "",
        r.bPoreEc ?? "",
        r.aTemp ?? "",
        r.bTemp ?? "",
        r.aVpd ?? "",
        r.bVpd ?? "",
        r.aPpfd ?? "",
        r.bPpfd ?? "",
      ].join(","),
    );
    const blob = new Blob([[header, ...lines].join("\n")], { type: "text/csv" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `grow-compare-${runA.id}-vs-${runB.id}.csv`;
    a.click();
    URL.revokeObjectURL(url);
    onNotify("Exported day-aligned run comparison CSV");
  }

  function formatDelta(a: number, b: number, unit: string, decimals = 1): string {
    const d = a - b;
    const sign = d > 0 ? "+" : "";
    return `${sign}${d.toFixed(decimals)}${unit}`;
  }

  const dayMetrics = [
    {
      label: "VWC",
      a: `${pointA.vwc}%`,
      b: `${pointB.vwc}%`,
      delta: formatDelta(pointA.vwc, pointB.vwc, "%", 1),
    },
    {
      label: "Dryback",
      a: `${pointA.drybackPct}%`,
      b: `${pointB.drybackPct}%`,
      delta: formatDelta(pointA.drybackPct, pointB.drybackPct, "%", 1),
    },
    {
      label: "Pore EC",
      a: `${pointA.poreEc} mS`,
      b: `${pointB.poreEc} mS`,
      delta: formatDelta(pointA.poreEc, pointB.poreEc, "mS", 2),
    },
    {
      label: "Air Temp",
      a: `${pointA.airTemp}°C`,
      b: `${pointB.airTemp}°C`,
      delta: formatDelta(pointA.airTemp, pointB.airTemp, "°C", 1),
    },
    {
      label: "VPD",
      a: `${pointA.vpd} kPa`,
      b: `${pointB.vpd} kPa`,
      delta: formatDelta(pointA.vpd, pointB.vpd, "", 2),
    },
    {
      label: "PPFD",
      a: `${pointA.ppfd}`,
      b: `${pointB.ppfd}`,
      delta: formatDelta(pointA.ppfd, pointB.ppfd, "", 0),
    },
  ];

  return (
    <div className="space-y-5">
      {/* Header + Run A / Run B Selector Bar */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-end sm:justify-between">
        <div>
          <div className="flex items-center gap-2">
            <Film className="h-5 w-5 text-primary" />
            <h1 className="text-2xl font-semibold tracking-tight">
              Grow Analytics · Compare Runs
            </h1>
          </div>
          <p className="text-sm text-muted-foreground">
            Day-aligned dual canopy time-lapse locked to synchronized sensor graphs underneath. Click any chart point to seek both cameras.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              const prevA = runA.id;
              setRunAId(runB.id);
              setRunBId(prevA);
              onNotify("Swapped Run A and Run B");
            }}
          >
            <ArrowLeftRight className="h-3.5 w-3.5" /> Swap A ↔ B
          </Button>
          <Button variant="outline" size="sm" onClick={exportComparisonCsv}>
            <Download className="h-3.5 w-3.5" /> Export CSV
          </Button>
        </div>
      </div>

      {/* Run Picker Card */}
      <Card>
        <CardContent className="pt-4 pb-4">
          <div className="grid gap-3 md:grid-cols-2">
            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-xs">
                <span className="inline-flex items-center gap-1.5 font-semibold">
                  <span className="h-2.5 w-2.5 rounded-full bg-emerald-500" />
                  Run A (Solid Line)
                </span>
                <span className="text-muted-foreground tabular-nums">
                  {runA.yieldGPerM2 ? `${runA.yieldGPerM2} g/m²` : `Live · Day ${runA.recordedDays}`}
                </span>
              </div>
              <select
                aria-label="Select Run A"
                value={runA.id}
                onChange={(e) => setRunAId(e.target.value)}
                className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm font-medium focus:outline-none focus:ring-2 focus:ring-ring"
              >
                {allRuns.map((r) => (
                  <option key={r.id} value={r.id}>
                    {r.label}
                  </option>
                ))}
              </select>
              <p className="text-[11px] text-muted-foreground">{runA.notes}</p>
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-xs">
                <span className="inline-flex items-center gap-1.5 font-semibold">
                  <span className="h-2.5 w-2.5 rounded-full bg-sky-500" />
                  Run B (Dashed Line)
                </span>
                <span className="text-muted-foreground tabular-nums">
                  {runB.yieldGPerM2 ? `${runB.yieldGPerM2} g/m²` : `Live · Day ${runB.recordedDays}`}
                </span>
              </div>
              <select
                aria-label="Select Run B"
                value={runB.id}
                onChange={(e) => setRunBId(e.target.value)}
                className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm font-medium focus:outline-none focus:ring-2 focus:ring-ring"
              >
                {allRuns.map((r) => (
                  <option key={r.id} value={r.id}>
                    {r.label}
                  </option>
                ))}
              </select>
              <p className="text-[11px] text-muted-foreground">{runB.notes}</p>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Dual Synchronized Canopy Time-Lapse Viewports */}
      <div className="grid gap-4 lg:grid-cols-2">
        <TimeLapsePane
          slot="A"
          run={runA}
          day={day}
          point={pointA}
          uploadedFrames={framesByRun[runA.id] ?? []}
          cameraUrlTemplate={cameraUrlByRun[runA.id] ?? ""}
          onUploadFrames={(urls) => {
            setFramesByRun((prev) => ({ ...prev, [runA.id]: urls }));
            onNotify(`Loaded ${urls.length} local frames for ${runA.shortName}`);
          }}
          onOpenCameraConfig={() => {
            setCameraModalRun(runA);
            setCameraDraftUrl(cameraUrlByRun[runA.id] ?? "");
          }}
          onOpenLightbox={() => setLightboxOpen(true)}
        />
        <TimeLapsePane
          slot="B"
          run={runB}
          day={day}
          point={pointB}
          uploadedFrames={framesByRun[runB.id] ?? []}
          cameraUrlTemplate={cameraUrlByRun[runB.id] ?? ""}
          onUploadFrames={(urls) => {
            setFramesByRun((prev) => ({ ...prev, [runB.id]: urls }));
            onNotify(`Loaded ${urls.length} local frames for ${runB.shortName}`);
          }}
          onOpenCameraConfig={() => {
            setCameraModalRun(runB);
            setCameraDraftUrl(cameraUrlByRun[runB.id] ?? "");
          }}
          onOpenLightbox={() => setLightboxOpen(true)}
        />
      </div>

      {/* Shared Premiere-Style Timeline Scrubber + Milestone Pins */}
      <Card>
        <CardContent className="pt-4 pb-4 space-y-3.5">
          {/* Transport Row */}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <Button
                variant="outline"
                size="sm"
                aria-label="Previous day"
                onClick={() => {
                  setPlaying(false);
                  setDay((d) => Math.max(1, d - 1));
                }}
              >
                <SkipBack className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">-1d</span>
              </Button>
              <Button
                size="sm"
                onClick={() => setPlaying((p) => !p)}
                className="min-w-[88px]"
              >
                {playing ? (
                  <>
                    <Pause className="h-3.5 w-3.5" /> Pause
                  </>
                ) : (
                  <>
                    <Play className="h-3.5 w-3.5" /> Play
                  </>
                )}
              </Button>
              <Button
                variant="outline"
                size="sm"
                aria-label="Next day"
                onClick={() => {
                  setPlaying(false);
                  setDay((d) => Math.min(maxDay, d + 1));
                }}
              >
                <span className="hidden sm:inline">+1d</span>
                <SkipForward className="h-3.5 w-3.5" />
              </Button>

              {/* Speed pills */}
              <div className="ml-1 flex items-center rounded-md border bg-muted/40 p-0.5 text-xs">
                {([1, 4, 10] as const).map((sp) => (
                  <button
                    key={sp}
                    type="button"
                    onClick={() => setSpeed(sp)}
                    className={cn(
                      "rounded px-2 py-1 font-medium tabular-nums transition-colors cursor-pointer",
                      speed === sp
                        ? "bg-background text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {sp} d/s
                  </button>
                ))}
              </div>
            </div>

            <div className="flex items-center gap-2 text-xs">
              <Badge variant="outline" className="tabular-nums font-semibold">
                Grow Day {day} / {maxDay} · {stageForDay(day)}
              </Badge>
              <Button
                variant="ghost"
                size="sm"
                className="h-7 text-xs"
                onClick={() => setLightboxOpen(true)}
              >
                <ImageIcon className="h-3.5 w-3.5" /> Compare Frame
              </Button>
            </div>
          </div>

          {/* Stage Band + Range Scrubber */}
          <div className="space-y-1.5">
            <div className="flex h-2 w-full overflow-hidden rounded-full bg-muted">
              <div
                className="bg-violet-500/75"
                style={{ width: `${(21 / maxDay) * 100}%` }}
                title="Stretch (Days 1-21)"
              />
              <div
                className="bg-emerald-500/75"
                style={{ width: `${(28 / maxDay) * 100}%` }}
                title="Bulk (Days 22-49)"
              />
              <div
                className="bg-amber-500/75 flex-1"
                title={`Ripen (Days 50-${maxDay})`}
              />
            </div>

            <input
              type="range"
              aria-label="Grow Day Timeline Scrubber"
              min={1}
              max={maxDay}
              value={day}
              onChange={(e) => {
                setPlaying(false);
                setDay(Number(e.target.value));
              }}
              className="w-full accent-primary cursor-pointer"
            />

            <div className="flex items-center justify-between text-[10px] text-muted-foreground tabular-nums">
              <span>D1 · Stretch</span>
              <span>D21 · Bulk</span>
              <span>D49 · Ripen</span>
              <span>D{maxDay} · Harvest</span>
            </div>
          </div>

          {/* Clickable Milestone Photo Pins */}
          <div className="flex flex-wrap items-center gap-1.5 pt-1">
            <span className="text-[11px] font-medium text-muted-foreground mr-1">
              Milestones:
            </span>
            {MILESTONES.filter((m) => m.day <= maxDay).map((m) => {
              const active = day === m.day;
              return (
                <button
                  key={m.day}
                  type="button"
                  onClick={() => {
                    setPlaying(false);
                    setDay(m.day);
                  }}
                  title={m.note}
                  className={cn(
                    "inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition-colors cursor-pointer tabular-nums",
                    active
                      ? "border-primary bg-primary text-primary-foreground"
                      : "bg-muted/40 text-muted-foreground hover:bg-accent hover:text-foreground",
                  )}
                >
                  <span>D{m.day}</span>
                  <span>{m.title}</span>
                </button>
              );
            })}
          </div>
        </CardContent>
      </Card>

      {/* Live Day D Instant Delta Strip + Run Scorecard */}
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-6">
        {dayMetrics.map((m) => (
          <Card key={m.label}>
            <CardContent className="p-3 space-y-1">
              <div className="flex items-center justify-between gap-1.5">
                <span className="truncate text-[11px] font-medium text-muted-foreground">
                  {m.label} · D{day}
                </span>
                <span className="shrink-0 whitespace-nowrap rounded bg-muted px-1.5 py-0.5 text-[10px] font-semibold tabular-nums">
                  Δ {m.delta}
                </span>
              </div>
              <div className="flex items-baseline justify-between text-xs tabular-nums pt-0.5">
                <span className="font-semibold text-emerald-500 dark:text-emerald-400">
                  A: {m.a}
                </span>
                <span className="font-medium text-sky-500 dark:text-sky-400">
                  B: {m.b}
                </span>
              </div>
            </CardContent>
          </Card>
        ))}
      </div>

      {/* Run-Level Cycle Scorecard */}
      <Card>
        <CardHeader className="pb-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="text-base flex items-center gap-1.5">
                <Sparkles className="h-4 w-4 text-primary" />
                Cycle Averages &amp; Harvest Scorecard
              </CardTitle>
              <CardDescription>
                Full-cycle comparison across recorded days ({runA.shortName}: D1–D{runA.recordedDays} vs {runB.shortName}: D1–D{runB.recordedDays}).
              </CardDescription>
            </div>
          </div>
        </CardHeader>
        <CardContent>
          <div className="overflow-x-auto">
            <table className="w-full text-xs">
              <thead>
                <tr className="border-b text-left text-muted-foreground">
                  <th className="py-2 pr-3 font-medium">Run</th>
                  <th className="py-2 px-3 font-medium">Cultivar</th>
                  <th className="py-2 px-3 font-medium">Harvest Yield</th>
                  <th className="py-2 px-3 font-medium">Avg VPD</th>
                  <th className="py-2 px-3 font-medium">Avg Dryback</th>
                  <th className="py-2 px-3 font-medium">Avg Pore EC</th>
                  <th className="py-2 pl-3 font-medium text-right">Water / Plant</th>
                </tr>
              </thead>
              <tbody className="divide-y tabular-nums">
                <tr>
                  <td className="py-2 pr-3 font-semibold text-emerald-500 dark:text-emerald-400">
                    A · {runA.shortName}
                  </td>
                  <td className="py-2 px-3">{runA.cultivar}</td>
                  <td className="py-2 px-3 font-semibold">
                    {runA.yieldGPerM2 ? `${runA.yieldGPerM2} g/m²` : `In Progress (D${runA.recordedDays})`}
                  </td>
                  <td className="py-2 px-3">{summaryA.avgVpd} kPa</td>
                  <td className="py-2 px-3">{summaryA.avgDryback}%</td>
                  <td className="py-2 px-3">{summaryA.avgPoreEc} mS</td>
                  <td className="py-2 pl-3 text-right">{summaryA.totalWaterL} L</td>
                </tr>
                <tr>
                  <td className="py-2 pr-3 font-semibold text-sky-500 dark:text-sky-400">
                    B · {runB.shortName}
                  </td>
                  <td className="py-2 px-3">{runB.cultivar}</td>
                  <td className="py-2 px-3 font-semibold">
                    {runB.yieldGPerM2 ? `${runB.yieldGPerM2} g/m²` : `In Progress (D${runB.recordedDays})`}
                  </td>
                  <td className="py-2 px-3">{summaryB.avgVpd} kPa</td>
                  <td className="py-2 px-3">{summaryB.avgDryback}%</td>
                  <td className="py-2 px-3">{summaryB.avgPoreEc} mS</td>
                  <td className="py-2 pl-3 text-right">{summaryB.totalWaterL} L</td>
                </tr>
              </tbody>
            </table>
          </div>
        </CardContent>
      </Card>

      {/* Synchronized Sensor Graphs Underneath */}
      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-base font-semibold tracking-tight">
              Synchronized Sensor Graphs (Day 1 → Day {maxDay})
            </h2>
            <p className="text-xs text-muted-foreground">
              Solid = Run A ({runA.shortName}) · Dashed = Run B ({runB.shortName}) · Click anywhere on a graph to jump the time-lapse playhead.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {GRAPH_TOGGLES.map((g) => {
              const active = visibleGraphs[g.id];
              return (
                <button
                  key={g.id}
                  type="button"
                  onClick={() =>
                    setVisibleGraphs((prev) => ({
                      ...prev,
                      [g.id]: !prev[g.id],
                    }))
                  }
                  className={cn(
                    "rounded-full border px-2.5 py-1 text-xs font-medium transition-colors cursor-pointer",
                    active
                      ? "border-primary bg-primary/15 text-foreground"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {g.label}
                </button>
              );
            })}
          </div>
        </div>

        {/* Graph 1: Moisture (VWC %) & Dryback (%) */}
        {visibleGraphs.vwc && (
          <Card>
            <CardHeader className="pb-2">
              <div className="flex items-center justify-between gap-2">
                <CardTitle className="text-sm">
                  Substrate Moisture (VWC %) &amp; Dryback (%)
                </CardTitle>
                <span className="text-xs text-muted-foreground tabular-nums">
                  D{day}: A {pointA.vwc}% ({pointA.drybackPct}% DB) · B {pointB.vwc}% ({pointB.drybackPct}% DB)
                </span>
              </div>
            </CardHeader>
            <CardContent className="pt-0">
              <div className="h-[220px] w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart
                    data={chartData}
                    syncId="grow-analytics-replay"
                    onClick={handleChartClick}
                    margin={{ top: 20, right: 12, left: -4, bottom: 0 }}
                  >
                    <CartesianGrid strokeDasharray="3 3" strokeOpacity={0.18} />
                    <XAxis
                      dataKey="day"
                      tick={{ fontSize: 11 }}
                      tickFormatter={(v) => `D${v}`}
                    />
                    <YAxis
                      yAxisId="left"
                      tick={{ fontSize: 11 }}
                      domain={[35, 76]}
                      tickFormatter={(v) => `${Number(Number(v).toFixed(1))}%`}
                    />
                    <YAxis
                      yAxisId="right"
                      orientation="right"
                      tick={{ fontSize: 11 }}
                      domain={[5, 28]}
                      tickFormatter={(v) => `${Number(Number(v).toFixed(1))}%`}
                    />
                    <Tooltip
                      labelFormatter={(v) => `Grow Day ${v} (${stageForDay(Number(v))})`}
                      contentStyle={{
                        backgroundColor: "hsl(var(--card))",
                        borderColor: "hsl(var(--border))",
                        borderRadius: "0.5rem",
                        fontSize: "12px",
                      }}
                    />
                    <Legend wrapperStyle={{ fontSize: "11px" }} />
                    <ReferenceLine
                      x={day}
                      yAxisId="left"
                      stroke="#f59e0b"
                      strokeWidth={2}
                      label={{
                        value: `D${day}`,
                        position: "top",
                        fill: "#f59e0b",
                        fontSize: 11,
                      }}
                    />
                    <Line
                      yAxisId="left"
                      type="monotone"
                      dataKey="aVwc"
                      name={`A · VWC (${runA.shortName})`}
                      stroke="#10b981"
                      strokeWidth={2}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="left"
                      type="monotone"
                      dataKey="bVwc"
                      name={`B · VWC (${runB.shortName})`}
                      stroke="#38bdf8"
                      strokeWidth={2}
                      strokeDasharray="5 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="right"
                      type="monotone"
                      dataKey="aDryback"
                      name="A · Dryback %"
                      stroke="#6366f1"
                      strokeWidth={1.6}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="right"
                      type="monotone"
                      dataKey="bDryback"
                      name="B · Dryback %"
                      stroke="#a78bfa"
                      strokeWidth={1.6}
                      strokeDasharray="4 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                  </LineChart>
                </ResponsiveContainer>
              </div>
            </CardContent>
          </Card>
        )}

        {/* Graph 2: Pore EC & Feed EC */}
        {visibleGraphs.ec && (
          <Card>
            <CardHeader className="pb-2">
              <div className="flex items-center justify-between gap-2">
                <CardTitle className="text-sm">
                  Substrate Pore EC &amp; Feed EC (mS/cm)
                </CardTitle>
                <span className="text-xs text-muted-foreground tabular-nums">
                  D{day}: A {pointA.poreEc} mS (Feed {pointA.feedEc}) · B {pointB.poreEc} mS (Feed {pointB.feedEc})
                </span>
              </div>
            </CardHeader>
            <CardContent className="pt-0">
              <div className="h-[220px] w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart
                    data={chartData}
                    syncId="grow-analytics-replay"
                    onClick={handleChartClick}
                    margin={{ top: 20, right: 12, left: -4, bottom: 0 }}
                  >
                    <CartesianGrid strokeDasharray="3 3" strokeOpacity={0.18} />
                    <XAxis
                      dataKey="day"
                      tick={{ fontSize: 11 }}
                      tickFormatter={(v) => `D${v}`}
                    />
                    <YAxis
                      tick={{ fontSize: 11 }}
                      domain={[0, 10]}
                      tickFormatter={(v) => `${Number(Number(v).toFixed(1))}`}
                    />
                    <Tooltip
                      labelFormatter={(v) => `Grow Day ${v} (${stageForDay(Number(v))})`}
                      contentStyle={{
                        backgroundColor: "hsl(var(--card))",
                        borderColor: "hsl(var(--border))",
                        borderRadius: "0.5rem",
                        fontSize: "12px",
                      }}
                    />
                    <Legend wrapperStyle={{ fontSize: "11px" }} />
                    <ReferenceLine
                      x={day}
                      stroke="#f59e0b"
                      strokeWidth={2}
                      label={{
                        value: `D${day}`,
                        position: "top",
                        fill: "#f59e0b",
                        fontSize: 11,
                      }}
                    />
                    <Line
                      type="monotone"
                      dataKey="aPoreEc"
                      name={`A · Pore EC (${runA.shortName})`}
                      stroke="#10b981"
                      strokeWidth={2}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      type="monotone"
                      dataKey="bPoreEc"
                      name={`B · Pore EC (${runB.shortName})`}
                      stroke="#38bdf8"
                      strokeWidth={2}
                      strokeDasharray="5 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      type="monotone"
                      dataKey="aFeedEc"
                      name="A · Feed EC"
                      stroke="#f59e0b"
                      strokeWidth={1.5}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      type="monotone"
                      dataKey="bFeedEc"
                      name="B · Feed EC"
                      stroke="#fb923c"
                      strokeWidth={1.5}
                      strokeDasharray="4 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                  </LineChart>
                </ResponsiveContainer>
              </div>
            </CardContent>
          </Card>
        )}

        {/* Graph 3: Climate (Air Temp & VPD) */}
        {visibleGraphs.climate && (
          <Card>
            <CardHeader className="pb-2">
              <div className="flex items-center justify-between gap-2">
                <CardTitle className="text-sm">
                  Climate: Air Temp (°C) &amp; VPD (kPa)
                </CardTitle>
                <span className="text-xs text-muted-foreground tabular-nums">
                  D{day}: A {pointA.airTemp}°C · {pointA.vpd} kPa · B {pointB.airTemp}°C · {pointB.vpd} kPa
                </span>
              </div>
            </CardHeader>
            <CardContent className="pt-0">
              <div className="h-[220px] w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart
                    data={chartData}
                    syncId="grow-analytics-replay"
                    onClick={handleChartClick}
                    margin={{ top: 20, right: 12, left: -4, bottom: 0 }}
                  >
                    <CartesianGrid strokeDasharray="3 3" strokeOpacity={0.18} />
                    <XAxis
                      dataKey="day"
                      tick={{ fontSize: 11 }}
                      tickFormatter={(v) => `D${v}`}
                    />
                    <YAxis
                      yAxisId="left"
                      tick={{ fontSize: 11 }}
                      domain={[18, 30]}
                      tickFormatter={(v) => `${Number(Number(v).toFixed(1))}°`}
                    />
                    <YAxis
                      yAxisId="right"
                      orientation="right"
                      tick={{ fontSize: 11 }}
                      domain={[0.8, 1.8]}
                      tickFormatter={(v) => `${Number(Number(v).toFixed(2))}`}
                    />
                    <Tooltip
                      labelFormatter={(v) => `Grow Day ${v} (${stageForDay(Number(v))})`}
                      contentStyle={{
                        backgroundColor: "hsl(var(--card))",
                        borderColor: "hsl(var(--border))",
                        borderRadius: "0.5rem",
                        fontSize: "12px",
                      }}
                    />
                    <Legend wrapperStyle={{ fontSize: "11px" }} />
                    <ReferenceLine
                      x={day}
                      yAxisId="left"
                      stroke="#f59e0b"
                      strokeWidth={2}
                      label={{
                        value: `D${day}`,
                        position: "top",
                        fill: "#f59e0b",
                        fontSize: 11,
                      }}
                    />
                    <Line
                      yAxisId="left"
                      type="monotone"
                      dataKey="aTemp"
                      name="A · Temp (°C)"
                      stroke="#f97316"
                      strokeWidth={2}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="left"
                      type="monotone"
                      dataKey="bTemp"
                      name="B · Temp (°C)"
                      stroke="#fdba74"
                      strokeWidth={2}
                      strokeDasharray="5 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="right"
                      type="monotone"
                      dataKey="aVpd"
                      name="A · VPD (kPa)"
                      stroke="#8b5cf6"
                      strokeWidth={2}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="right"
                      type="monotone"
                      dataKey="bVpd"
                      name="B · VPD (kPa)"
                      stroke="#c4b5fd"
                      strokeWidth={2}
                      strokeDasharray="5 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                  </LineChart>
                </ResponsiveContainer>
              </div>
            </CardContent>
          </Card>
        )}

        {/* Graph 4: Canopy PPFD & CO2 */}
        {visibleGraphs.light && (
          <Card>
            <CardHeader className="pb-2">
              <div className="flex items-center justify-between gap-2">
                <CardTitle className="text-sm">
                  Canopy PPFD (µmol/m²/s) &amp; CO₂ (ppm)
                </CardTitle>
                <span className="text-xs text-muted-foreground tabular-nums">
                  D{day}: A {pointA.ppfd} µmol · {pointA.co2} ppm · B {pointB.ppfd} µmol · {pointB.co2} ppm
                </span>
              </div>
            </CardHeader>
            <CardContent className="pt-0">
              <div className="h-[220px] w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart
                    data={chartData}
                    syncId="grow-analytics-replay"
                    onClick={handleChartClick}
                    margin={{ top: 20, right: 12, left: 2, bottom: 0 }}
                  >
                    <CartesianGrid strokeDasharray="3 3" strokeOpacity={0.18} />
                    <XAxis
                      dataKey="day"
                      tick={{ fontSize: 11 }}
                      tickFormatter={(v) => `D${v}`}
                    />
                    <YAxis
                      yAxisId="left"
                      tick={{ fontSize: 11 }}
                      domain={[400, 1250]}
                      tickFormatter={(v) => `${Math.round(Number(v))}`}
                    />
                    <YAxis
                      yAxisId="right"
                      orientation="right"
                      tick={{ fontSize: 11 }}
                      domain={[400, 1500]}
                      tickFormatter={(v) => `${Math.round(Number(v))}`}
                    />
                    <Tooltip
                      labelFormatter={(v) => `Grow Day ${v} (${stageForDay(Number(v))})`}
                      contentStyle={{
                        backgroundColor: "hsl(var(--card))",
                        borderColor: "hsl(var(--border))",
                        borderRadius: "0.5rem",
                        fontSize: "12px",
                      }}
                    />
                    <Legend wrapperStyle={{ fontSize: "11px" }} />
                    <ReferenceLine
                      x={day}
                      yAxisId="left"
                      stroke="#f59e0b"
                      strokeWidth={2}
                      label={{
                        value: `D${day}`,
                        position: "top",
                        fill: "#f59e0b",
                        fontSize: 11,
                      }}
                    />
                    <Line
                      yAxisId="left"
                      type="monotone"
                      dataKey="aPpfd"
                      name="A · PPFD"
                      stroke="#eab308"
                      strokeWidth={2}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="left"
                      type="monotone"
                      dataKey="bPpfd"
                      name="B · PPFD"
                      stroke="#fde047"
                      strokeWidth={2}
                      strokeDasharray="5 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="right"
                      type="monotone"
                      dataKey="aCo2"
                      name="A · CO₂ (ppm)"
                      stroke="#14b8a6"
                      strokeWidth={1.8}
                      dot={false}
                      isAnimationActive={false}
                    />
                    <Line
                      yAxisId="right"
                      type="monotone"
                      dataKey="bCo2"
                      name="B · CO₂ (ppm)"
                      stroke="#5eead4"
                      strokeWidth={1.8}
                      strokeDasharray="5 4"
                      dot={false}
                      isAnimationActive={false}
                    />
                  </LineChart>
                </ResponsiveContainer>
              </div>
            </CardContent>
          </Card>
        )}
      </div>

      {/* Home Assistant Camera / Snapshot URL Modal */}
      <Dialog
        open={cameraModalRun !== null}
        onOpenChange={(o) => !o && setCameraModalRun(null)}
        title={`Camera Time-Lapse Source · ${cameraModalRun?.shortName ?? ""}`}
        description="Point this pane to your Home Assistant snapshot endpoint or image URL pattern using {day}, {date}, or {run} placeholders."
      >
        {cameraModalRun && (
          <div className="space-y-4">
            <div className="space-y-1.5">
              <Label htmlFor="cam-url-template">Snapshot URL Template</Label>
              <Input
                id="cam-url-template"
                placeholder="/api/agency_sensor_analytics_v2/timelapse?run={run}&day={day}"
                value={cameraDraftUrl}
                onChange={(e) => setCameraDraftUrl(e.target.value)}
              />
              <p className="text-[11px] text-muted-foreground">
                Leave empty to use the built-in procedural canopy simulator or uploaded local frames.
              </p>
            </div>
            <div className="flex justify-end gap-2">
              <Button
                variant="outline"
                size="sm"
                onClick={() => {
                  setCameraUrlByRun((prev) => {
                    const next = { ...prev };
                    delete next[cameraModalRun.id];
                    return next;
                  });
                  setCameraModalRun(null);
                  onNotify("Cleared custom camera URL");
                }}
              >
                Reset
              </Button>
              <Button
                size="sm"
                onClick={() => {
                  setCameraUrlByRun((prev) => ({
                    ...prev,
                    [cameraModalRun.id]: cameraDraftUrl.trim(),
                  }));
                  setCameraModalRun(null);
                  onNotify(`Saved camera URL for ${cameraModalRun.shortName}`);
                }}
              >
                Save Source
              </Button>
            </div>
          </div>
        )}
      </Dialog>

      {/* Side-by-Side Frame Inspection Lightbox */}
      <Dialog
        open={lightboxOpen}
        onOpenChange={setLightboxOpen}
        title={`Day ${day} Side-by-Side Frame Inspection (${stageForDay(day)})`}
        description={`${runA.shortName} vs ${runB.shortName} · Use -1d / +1d to step frames directly.`}
        className="max-w-4xl"
      >
        <div className="space-y-4">
          <div className="grid gap-3 md:grid-cols-2">
            <div className="overflow-hidden rounded-lg border bg-zinc-950">
              <div className="flex items-center justify-between px-2.5 py-1.5 text-xs text-zinc-200 border-b border-zinc-800">
                <span className="font-semibold text-emerald-400">A · {runA.shortName}</span>
                <span className="tabular-nums text-zinc-400">
                  {pointA.vwc}% VWC · {pointA.poreEc} mS · {pointA.vpd} kPa
                </span>
              </div>
              <div className="aspect-[16/9] w-full">
                <CanopyTimelapseSvg run={runA} day={day} point={pointA} />
              </div>
            </div>
            <div className="overflow-hidden rounded-lg border bg-zinc-950">
              <div className="flex items-center justify-between px-2.5 py-1.5 text-xs text-zinc-200 border-b border-zinc-800">
                <span className="font-semibold text-sky-400">B · {runB.shortName}</span>
                <span className="tabular-nums text-zinc-400">
                  {pointB.vwc}% VWC · {pointB.poreEc} mS · {pointB.vpd} kPa
                </span>
              </div>
              <div className="aspect-[16/9] w-full">
                <CanopyTimelapseSvg run={runB} day={day} point={pointB} />
              </div>
            </div>
          </div>
          <div className="flex items-center justify-between">
            <Button
              variant="outline"
              size="sm"
              onClick={() => setDay((d) => Math.max(1, d - 1))}
            >
              <SkipBack className="h-3.5 w-3.5" /> Day {Math.max(1, day - 1)}
            </Button>
            <span className="text-xs font-medium text-muted-foreground tabular-nums">
              Day {day} / {maxDay}
            </span>
            <Button
              variant="outline"
              size="sm"
              onClick={() => setDay((d) => Math.min(maxDay, d + 1))}
            >
              Day {Math.min(maxDay, day + 1)} <SkipForward className="h-3.5 w-3.5" />
            </Button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
