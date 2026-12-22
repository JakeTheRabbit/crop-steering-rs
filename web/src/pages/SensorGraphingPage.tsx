import * as React from "react";
import {
  Activity,
  ArrowDown,
  ArrowUp,
  Calendar,
  Download,
  Pencil,
  Plus,
  RotateCcw,
  Trash2,
} from "lucide-react";
import {
  CartesianGrid,
  Legend,
  Line,
  LineChart,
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
import {
  TIMELINE_PRESETS,
  buildTimelineSeries,
  type MetricSeriesSpec,
  type TimelinePresetId,
} from "@/components/ui/metric-inspector";
import type { OverviewResponse } from "@/lib/types";
import { useHistory, type HistorySource } from "@/lib/history";
import { cn } from "@/lib/utils";

interface SensorCatalogItem {
  id: string;
  label: string;
  group: "Climate" | "Light & Air" | "Feed & Tank" | "Substrate";
  unit: string;
  color: string;
  spec: MetricSeriesSpec;
}

interface GraphCardConfig {
  id: string;
  title: string;
  sensors: string[];
}

const PALETTE = [
  "#ef4444",
  "#3b82f6",
  "#10b981",
  "#f59e0b",
  "#8b5cf6",
  "#06b6d4",
  "#ec4899",
  "#eab308",
];

function toDatetimeLocalValue(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function defaultCards(zoneIds: number[]): GraphCardConfig[] {
  const z1 = zoneIds[0] ?? 1;
  const z2 = zoneIds[1];
  return [
    {
      id: "climate-vpd",
      title: "Climate & VPD",
      sensors: ["air_temp", "leaf_temp", "air_vpd", "leaf_vpd"],
    },
    {
      id: "substrate-steering",
      title: "Substrate Steering (VWC & Pore EC)",
      sensors: [
        `z${z1}_vwc`,
        ...(z2 ? [`z${z2}_vwc`] : []),
        `z${z1}_ec`,
        ...(z2 ? [`z${z2}_ec`] : []),
      ],
    },
    {
      id: "light-co2",
      title: "Canopy Light & CO₂",
      sensors: ["ppfd", "co2"],
    },
    {
      id: "feed-tank",
      title: "Feed Tank EC & pH",
      sensors: ["feed_ec", "feed_ph"],
    },
  ];
}

const SENSOR_FIELDS: Record<string, string> = {
  air_temp: "air_temp_entity",
  leaf_temp: "leaf_temp_entity",
  root_temp: "root_temp_entity",
  humidity: "humidity_entity",
  dew_point: "dew_point_entity",
  air_vpd: "vpd_entity",
  leaf_vpd: "leaf_vpd_entity",
  co2: "co2_entity",
  ppfd: "ppfd_entity",
  air_vel: "air_velocity_entity",
  feed_ec: "feed_ec_entity",
  feed_ph: "feed_ph_entity",
  tank_pct: "tank_level_entity",
};

function sourceOf(roomId: string, id: string): HistorySource | null {
  const zone = /^z(\d+)_(vwc|ec)$/.exec(id);
  if (zone) return { roomId, zoneId: Number(zone[1]), field: zone[2] as "vwc" | "ec" };
  return SENSOR_FIELDS[id] ? { roomId, sensor: SENSOR_FIELDS[id] } : null;
}

function layoutKey(roomId: string): string {
  return `cs-sensor-graphs-layout-v1-${roomId}`;
}

interface SensorGraphingPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onNotify: (msg: string) => void;
}

export function SensorGraphingPage({
  overview,
  selectedRoomId,
  onNotify,
}: SensorGraphingPageProps) {
  const bundle =
    overview.rooms.find((b) => b.room.id === selectedRoomId) ??
    overview.rooms[0];

  const [preset, setPreset] = React.useState<TimelinePresetId>("24h");
  const [nowAnchor] = React.useState(() => Date.now());
  const [customStart, setCustomStart] = React.useState(() =>
    toDatetimeLocalValue(Date.now() - 48 * 3_600_000),
  );
  const [customEnd, setCustomEnd] = React.useState(() =>
    toDatetimeLocalValue(Date.now()),
  );

  // Build dynamic sensor catalog from the active room + its zones
  const catalog = React.useMemo<SensorCatalogItem[]>(() => {
    if (!bundle) return [];
    const { room, zones } = bundle;
    const env = room.env;
    const base: SensorCatalogItem[] = [
      {
        id: "air_temp",
        label: "Air Temp",
        group: "Climate",
        unit: "°C",
        color: "#ef4444",
        spec: {
          current: env.air_temp_c ?? null,
          amplitude: 1.8,
          seedOffset: 1,
          minClamp: 14,
          maxClamp: 36,
          decimals: 1,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "leaf_temp",
        label: room.hardware.leaf_temp_entity ? "Leaf Temp" : "Leaf Temp (estimated)",
        group: "Climate",
        unit: "°C",
        color: "#fb923c",
        spec: {
          current: env.leaf_temp_c ?? null,
          amplitude: 1.6,
          seedOffset: 2,
          minClamp: 14,
          maxClamp: 35,
          decimals: 1,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "root_temp",
        label: "Root Zone Temp",
        group: "Substrate",
        unit: "°C",
        color: "#38bdf8",
        spec: {
          current: env.root_temp_c ?? null,
          amplitude: 0.9,
          seedOffset: 3,
          minClamp: 14,
          maxClamp: 30,
          decimals: 1,
          mode: "steady",
        },
      },
      {
        id: "humidity",
        label: "Humidity (RH)",
        group: "Climate",
        unit: "%",
        color: "#06b6d4",
        spec: {
          current: env.humidity_pct ?? null,
          amplitude: 4.5,
          seedOffset: 4,
          minClamp: 25,
          maxClamp: 90,
          decimals: 1,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "dew_point",
        label: "Dew Point",
        group: "Climate",
        unit: "°C",
        color: "#0284c7",
        spec: {
          current: env.dew_point_c ?? null,
          amplitude: 1.2,
          seedOffset: 4.5,
          minClamp: 8,
          maxClamp: 30,
          decimals: 1,
          mode: "diurnal",
        },
      },
      {
        id: "air_vpd",
        label: "Air VPD",
        group: "Climate",
        unit: "kPa",
        color: "#10b981",
        spec: {
          current: env.vpd_kpa ?? null,
          amplitude: 0.18,
          seedOffset: 5,
          minClamp: 0.3,
          maxClamp: 2.2,
          decimals: 2,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "leaf_vpd",
        label: room.hardware.leaf_vpd_entity || room.hardware.leaf_temp_entity ? "Leaf VPD" : "Leaf VPD (estimated)",
        group: "Climate",
        unit: "kPa",
        color: "#14b8a6",
        spec: {
          current: env.leaf_vpd_kpa ?? null,
          amplitude: 0.16,
          seedOffset: 6,
          minClamp: 0.25,
          maxClamp: 2.0,
          decimals: 2,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "co2",
        label: "CO₂ Level",
        group: "Light & Air",
        unit: "ppm",
        color: "#8b5cf6",
        spec: {
          current: env.co2_ppm ?? null,
          amplitude: 180,
          seedOffset: 7,
          minClamp: 380,
          maxClamp: 1800,
          decimals: 0,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "ppfd",
        label: "Canopy PPFD",
        group: "Light & Air",
        unit: "µmol",
        color: "#f59e0b",
        spec: {
          current: env.ppfd_umol ?? null,
          amplitude: 90,
          seedOffset: 8,
          minClamp: 0,
          maxClamp: 1400,
          decimals: 0,
          mode: "ppfd",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      },
      {
        id: "air_vel",
        label: "Air Velocity",
        group: "Light & Air",
        unit: "m/s",
        color: "#60a5fa",
        spec: {
          current: env.air_velocity_ms ?? null,
          amplitude: 0.08,
          seedOffset: 9,
          minClamp: 0,
          maxClamp: 1.5,
          decimals: 2,
          mode: "steady",
        },
      },
      {
        id: "feed_ec",
        label: "Feed Tank EC",
        group: "Feed & Tank",
        unit: "mS",
        color: "#0ea5e9",
        spec: {
          current: env.feed_ec ?? null,
          amplitude: 0.14,
          seedOffset: 10,
          minClamp: 0.4,
          maxClamp: 5.0,
          decimals: 2,
          mode: "steady",
        },
      },
      {
        id: "feed_ph",
        label: "Feed Tank pH",
        group: "Feed & Tank",
        unit: "pH",
        color: "#22c55e",
        spec: {
          current: env.feed_ph ?? null,
          amplitude: 0.12,
          seedOffset: 11,
          minClamp: 4.5,
          maxClamp: 7.5,
          decimals: 2,
          mode: "steady",
        },
      },
      {
        id: "tank_pct",
        label: "Reservoir Level",
        group: "Feed & Tank",
        unit: "%",
        color: "#38bdf8",
        spec: {
          current: env.tank_level_pct ?? null,
          amplitude: 5,
          seedOffset: 12,
          minClamp: 0,
          maxClamp: 100,
          decimals: 1,
          mode: "drawdown",
          drawdownRatePerDay: 18,
        },
      },
    ];

    zones.forEach((z, idx) => {
      base.push({
        id: `z${z.id}_vwc`,
        label: `${z.name} · VWC`,
        group: "Substrate",
        unit: "%",
        color: PALETTE[idx % PALETTE.length],
        spec: {
          current: z.live.vwc ?? null,
          amplitude: Math.max(4, z.params.dryback_target * 0.5),
          seedOffset: 20 + idx * 1.7,
          minClamp: 20,
          maxClamp: 85,
          decimals: 1,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      });
      base.push({
        id: `z${z.id}_ec`,
        label: `${z.name} · Pore EC`,
        group: "Substrate",
        unit: "mS",
        color: PALETTE[(idx + 3) % PALETTE.length],
        spec: {
          current: z.live.ec ?? null,
          amplitude: 0.7,
          seedOffset: 30 + idx * 1.9,
          minClamp: 0.5,
          maxClamp: 12,
          decimals: 2,
          mode: "diurnal",
          lightsOnHour: room.lights_on_hour,
          lightsOffHour: room.lights_off_hour,
        },
      });
    });

    return base;
  }, [bundle]);

  const catalogById = React.useMemo(
    () => new Map(catalog.map((c) => [c.id, c])),
    [catalog],
  );

  const [cards, setCards] = React.useState<GraphCardConfig[]>([]);

  React.useEffect(() => {
    if (!bundle) return;
    const key = layoutKey(bundle.room.id);
    try {
      const raw = localStorage.getItem(key);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed) && parsed.length > 0) {
          setCards(parsed);
          return;
        }
      }
    } catch {
      /* fallback */
    }
    setCards(defaultCards(bundle.zones.map((z) => z.id)));
  }, [bundle?.room.id]);

  function persistCards(next: GraphCardConfig[]) {
    setCards(next);
    if (!bundle) return;
    try {
      localStorage.setItem(layoutKey(bundle.room.id), JSON.stringify(next));
    } catch {
      /* ignore */
    }
  }

  // Card editor dialog state
  const [editingCard, setEditingCard] = React.useState<{
    id: string | null;
    title: string;
    sensors: string[];
  } | null>(null);

  // Compute time window
  const { startMs, endMs } = React.useMemo(() => {
    if (preset === "custom") {
      const s = new Date(customStart).getTime();
      const e = new Date(customEnd).getTime();
      const validEnd = Number.isFinite(e) ? e : nowAnchor;
      const validStart =
        Number.isFinite(s) && s < validEnd ? s : validEnd - 24 * 3_600_000;
      return { startMs: validStart, endMs: validEnd };
    }
    const p = TIMELINE_PRESETS.find((x) => x.id === preset) ?? TIMELINE_PRESETS[3];
    return { startMs: nowAnchor - p.hours * 3_600_000, endMs: nowAnchor };
  }, [preset, customStart, customEnd, nowAnchor]);

  // Only what is on a card is read from the server
  const sources = React.useMemo(() => {
    const out: Record<string, HistorySource> = {};
    for (const id of bundle ? cards.flatMap((c) => c.sensors) : []) {
      const source = sourceOf(bundle.room.id, id);
      if (source) out[id] = source;
    }
    return out;
  }, [bundle?.room.id, cards]);
  const { series: recorded, loading, failed } = useHistory(
    sources,
    (Date.now() - startMs) / 3_600_000,
  );

  // Precompute all plotted series once per window change
  const seriesCache = React.useMemo(() => {
    const out = new Map<string, ReturnType<typeof buildTimelineSeries>>();
    for (const item of catalog) {
      out.set(item.id, buildTimelineSeries(item.spec, startMs, endMs, recorded[item.id]));
    }
    return out;
  }, [catalog, startMs, endMs, recorded]);

  if (!bundle) return null;

  function moveCard(idx: number, delta: -1 | 1) {
    const target = idx + delta;
    if (target < 0 || target >= cards.length) return;
    const next = [...cards];
    [next[idx], next[target]] = [next[target], next[idx]];
    persistCards(next);
  }

  function saveCardModal() {
    if (!editingCard) return;
    if (editingCard.sensors.length === 0) {
      onNotify("Pick at least 1 sensor for the graph card");
      return;
    }
    const title = editingCard.title.trim() || "Custom Sensor Graph";
    if (editingCard.id) {
      persistCards(
        cards.map((c) =>
          c.id === editingCard.id ? { ...c, title, sensors: editingCard.sensors } : c,
        ),
      );
      onNotify(`Updated "${title}"`);
    } else {
      persistCards([
        ...cards,
        { id: `card-${Date.now().toString(36)}`, title, sensors: editingCard.sensors },
      ]);
      onNotify(`Added "${title}"`);
    }
    setEditingCard(null);
  }

  function exportCsv() {
    const allIds = Array.from(new Set(cards.flatMap((c) => c.sensors))).filter((id) =>
      catalogById.has(id),
    );
    if (allIds.length === 0) return;
    const baseSeries =
      allIds.map((id) => seriesCache.get(id) ?? []).find((pts) => pts.length > 0) ?? [];
    if (baseSeries.length === 0) {
      onNotify("No readings recorded in this time");
      return;
    }
    const header = [
      "Timestamp",
      ...allIds.map((id) => {
        const m = catalogById.get(id)!;
        return `${m.label} (${m.unit})`;
      }),
    ].join(",");
    const rows = baseSeries.map((pt, i) =>
      [
        `"${pt.fullLabel ?? pt.label}"`,
        ...allIds.map((id) => seriesCache.get(id)?.[i]?.value ?? ""),
      ].join(","),
    );
    const blob = new Blob([[header, ...rows].join("\n")], { type: "text/csv" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `sensor-graphs-${bundle.room.id}-${preset}.csv`;
    a.click();
    URL.revokeObjectURL(url);
    onNotify(`Exported ${allIds.length} sensors to CSV`);
  }

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <Activity className="h-5 w-5 text-primary" />
            Sensor Graphing Studio · {bundle.room.name}
          </h1>
          <p className="text-sm text-muted-foreground">
            Overlay any room climate, light, feed, and substrate sensors on synchronized multi-axis cards with custom timelines.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            onClick={() =>
              setEditingCard({
                id: null,
                title: "Custom Overlay",
                sensors: ["air_temp", "air_vpd"],
              })
            }
          >
            <Plus className="h-4 w-4" /> Add Graph Card
          </Button>
          <Button size="sm" variant="outline" onClick={exportCsv}>
            <Download className="h-3.5 w-3.5" /> CSV
          </Button>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              persistCards(defaultCards(bundle.zones.map((z) => z.id)));
              onNotify("Reset graph cards to default layout");
            }}
            title="Reset default cards"
          >
            <RotateCcw className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>

      {/* Global Synchronized Timeline Bar */}
      <Card>
        <CardContent className="p-3.5 space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div
              role="group"
              aria-label="Global sensor graph timeline"
              className="flex items-center gap-1 overflow-x-auto pb-0.5 no-scrollbar"
            >
              {TIMELINE_PRESETS.map((p) => {
                const active = preset === p.id;
                return (
                  <button
                    key={p.id}
                    type="button"
                    onClick={() => setPreset(p.id)}
                    className={cn(
                      "inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-xs font-medium tabular-nums transition-colors cursor-pointer shrink-0 border",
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
            <Badge variant="outline" className="text-[11px]">
              Crosshair Sync ON · {cards.length} Cards
            </Badge>
          </div>

          {preset === "custom" && (
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 pt-2 border-t">
              <label className="space-y-1 text-[11px] text-muted-foreground block">
                <span>From</span>
                <input
                  type="datetime-local"
                  value={customStart}
                  onChange={(e) => setCustomStart(e.target.value)}
                  className="w-full h-8 rounded-md border border-input bg-background px-2 text-xs text-foreground tabular-nums"
                />
              </label>
              <label className="space-y-1 text-[11px] text-muted-foreground block">
                <span>To</span>
                <input
                  type="datetime-local"
                  value={customEnd}
                  onChange={(e) => setCustomEnd(e.target.value)}
                  className="w-full h-8 rounded-md border border-input bg-background px-2 text-xs text-foreground tabular-nums"
                />
              </label>
            </div>
          )}
        </CardContent>
      </Card>

      {/* Stacked Synchronized Multi-Axis Chart Cards */}
      <div className="space-y-4">
        {cards.map((card, cardIdx) => {
          const validSensors = card.sensors
            .map((id) => catalogById.get(id))
            .filter((x): x is SensorCatalogItem => !!x);

          // Group distinct units into Left Axis (first unit) and Right Axis (second unit, if any)
          const units = Array.from(new Set(validSensors.map((s) => s.unit)));
          const leftUnit = units[0] ?? "";
          const rightUnit = units.length > 1 ? units[1] : null;

          const basePts =
            validSensors
              .map((x) => seriesCache.get(x.id) ?? [])
              .find((pts) => pts.length > 0) ?? [];
          const mergedData = basePts.map((pt, i) => {
            const row: Record<string, string | number | null> = {
              label: pt.label,
              fullLabel: pt.fullLabel ?? pt.label,
            };
            for (const s of validSensors) {
              row[s.id] = seriesCache.get(s.id)?.[i]?.value ?? null;
            }
            return row;
          });

          return (
            <Card key={card.id}>
              <CardHeader className="pb-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <CardTitle className="text-base">{card.title}</CardTitle>
                    <CardDescription className="text-xs">
                      {validSensors.length} sensor{validSensors.length === 1 ? "" : "s"}
                      {rightUnit ? ` · Dual Y-axis (${leftUnit} / ${rightUnit})` : ` · Unit ${leftUnit}`}
                    </CardDescription>
                  </div>
                  <div className="flex items-center gap-1">
                    <Button
                      size="icon"
                      variant="ghost"
                      className="h-7 w-7"
                      disabled={cardIdx === 0}
                      onClick={() => moveCard(cardIdx, -1)}
                      aria-label="Move card up"
                    >
                      <ArrowUp className="h-3.5 w-3.5" />
                    </Button>
                    <Button
                      size="icon"
                      variant="ghost"
                      className="h-7 w-7"
                      disabled={cardIdx === cards.length - 1}
                      onClick={() => moveCard(cardIdx, 1)}
                      aria-label="Move card down"
                    >
                      <ArrowDown className="h-3.5 w-3.5" />
                    </Button>
                    <Button
                      size="icon"
                      variant="ghost"
                      className="h-7 w-7"
                      onClick={() =>
                        setEditingCard({
                          id: card.id,
                          title: card.title,
                          sensors: [...card.sensors],
                        })
                      }
                      aria-label="Edit sensors"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </Button>
                    <Button
                      size="icon"
                      variant="ghost"
                      className="h-7 w-7 text-muted-foreground hover:text-destructive"
                      onClick={() => {
                        persistCards(cards.filter((c) => c.id !== card.id));
                        onNotify(`Removed "${card.title}"`);
                      }}
                      aria-label="Delete card"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </Button>
                  </div>
                </div>

                {/* Live Per-Series Min / Avg / Max / Delta Strip */}
                <div className="flex flex-wrap gap-2 pt-2">
                  {validSensors.map((s) => {
                    const pts = seriesCache.get(s.id) ?? [];
                    const vals = pts
                      .map((p) => p.value)
                      .filter((v): v is number => v !== null);
                    const live = s.spec.current;
                    const now = live === null ? "—" : Number(live.toFixed(s.spec.decimals ?? 1));
                    const delta =
                      vals.length > 1
                        ? Number((vals[vals.length - 1] - vals[0]).toFixed(s.spec.decimals ?? 1))
                        : 0;
                    return (
                      <div
                        key={s.id}
                        className="inline-flex items-center gap-2 rounded-md border bg-muted/25 px-2.5 py-1 text-[11px] tabular-nums"
                      >
                        <span
                          className="h-2.5 w-2.5 rounded-full shrink-0"
                          style={{ backgroundColor: s.color }}
                        />
                        <span className="font-medium">{s.label}</span>
                        <strong>
                          {now}
                          {s.unit}
                        </strong>
                        <span className="text-muted-foreground hidden sm:inline">
                          {vals.length > 0 ? `(${Math.min(...vals)}–${Math.max(...vals)})` : "(no history)"}
                        </span>
                        <span
                          className={cn(
                            "text-[10px]",
                            delta > 0
                              ? "text-emerald-500"
                              : delta < 0
                                ? "text-amber-500"
                                : "text-muted-foreground",
                          )}
                        >
                          {delta > 0 ? `+${delta}` : delta}
                        </span>
                      </div>
                    );
                  })}
                </div>
              </CardHeader>

              <CardContent className="pt-2">
                <div className="h-56 sm:h-64 w-full">
                  {basePts.length === 0 ? (
                    <div className="flex h-full items-center justify-center rounded-lg border border-dashed text-xs text-muted-foreground">
                      {loading ? "Reading history..." : (failed ?? "No readings recorded in this time")}
                    </div>
                  ) : (
                  <ResponsiveContainer width="100%" height="100%">
                    <LineChart
                      data={mergedData}
                      syncId="sensor-graph-studio"
                      margin={{ top: 8, right: rightUnit ? 8 : 12, left: 4, bottom: 0 }}
                    >
                      <CartesianGrid
                        strokeDasharray="3 3"
                        className="stroke-border"
                        vertical={false}
                      />
                      <XAxis
                        dataKey="label"
                        tick={{ fontSize: 10 }}
                        className="fill-muted-foreground"
                        minTickGap={28}
                      />
                      <YAxis
                        yAxisId="left"
                        width={66}
                        domain={["auto", "auto"]}
                        tick={{ fontSize: 10 }}
                        className="fill-muted-foreground"
                        tickFormatter={(v: number) =>
                          `${Number(Number(v).toFixed(2))}${leftUnit}`
                        }
                      />
                      {rightUnit && (
                        <YAxis
                          yAxisId="right"
                          orientation="right"
                          width={64}
                          domain={["auto", "auto"]}
                          tick={{ fontSize: 10 }}
                          className="fill-muted-foreground"
                          tickFormatter={(v: number) =>
                            `${Number(Number(v).toFixed(2))}${rightUnit}`
                          }
                        />
                      )}
                      <Tooltip
                        contentStyle={{
                          backgroundColor: "var(--card)",
                          borderColor: "var(--border)",
                          borderRadius: "8px",
                          fontSize: "12px",
                        }}
                        labelFormatter={(_, payload) =>
                          String(payload?.[0]?.payload?.fullLabel ?? "")
                        }
                      />
                      <Legend wrapperStyle={{ fontSize: "11px" }} />
                      {validSensors.map((s) => (
                        <Line
                          key={s.id}
                          yAxisId={rightUnit && s.unit !== leftUnit ? "right" : "left"}
                          type="monotone"
                          dataKey={s.id}
                          name={`${s.label} (${s.unit})`}
                          stroke={s.color}
                          strokeWidth={2}
                          dot={false}
                          isAnimationActive={false}
                        />
                      ))}
                    </LineChart>
                  </ResponsiveContainer>
                  )}
                </div>
              </CardContent>
            </Card>
          );
        })}
      </div>

      {/* Add / Edit Graph Card Modal */}
      <Dialog
        open={!!editingCard}
        onOpenChange={(o) => !o && setEditingCard(null)}
        title={editingCard?.id ? "Edit Graph Card" : "Add Sensor Graph Card"}
        description="Pick any combination of climate, light, feed, and substrate sensors to overlay on one card."
        footer={
          <>
            <Button variant="outline" size="sm" onClick={() => setEditingCard(null)}>
              Cancel
            </Button>
            <Button size="sm" onClick={saveCardModal}>
              Save Card
            </Button>
          </>
        }
      >
        {editingCard && (
          <div className="space-y-4">
            <div className="space-y-1">
              <Label className="text-xs">Card Title</Label>
              <Input
                value={editingCard.title}
                onChange={(e) =>
                  setEditingCard({ ...editingCard, title: e.target.value })
                }
                placeholder="e.g. Canopy Stress & Root EC"
              />
            </div>

            <div className="space-y-3 max-h-72 overflow-y-auto pr-1">
              {(["Climate", "Light & Air", "Feed & Tank", "Substrate"] as const).map(
                (grp) => {
                  const items = catalog.filter((c) => c.group === grp);
                  if (items.length === 0) return null;
                  return (
                    <div key={grp} className="space-y-1.5">
                      <p className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">
                        {grp}
                      </p>
                      <div className="grid grid-cols-2 gap-1.5">
                        {items.map((item) => {
                          const checked = editingCard.sensors.includes(item.id);
                          return (
                            <button
                              key={item.id}
                              type="button"
                              onClick={() => {
                                const next = checked
                                  ? editingCard.sensors.filter((x) => x !== item.id)
                                  : [...editingCard.sensors, item.id];
                                setEditingCard({ ...editingCard, sensors: next });
                              }}
                              className={cn(
                                "flex items-center gap-2 rounded-lg border px-2.5 py-2 text-xs text-left transition-colors cursor-pointer",
                                checked
                                  ? "border-primary bg-primary/10 text-foreground font-medium"
                                  : "bg-muted/20 text-muted-foreground hover:bg-muted/50",
                              )}
                            >
                              <span
                                className="h-2.5 w-2.5 rounded-full shrink-0"
                                style={{ backgroundColor: item.color }}
                              />
                              <span className="truncate flex-1">{item.label}</span>
                              <span className="text-[10px] opacity-70">{item.unit}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  );
                },
              )}
            </div>
          </div>
        )}
      </Dialog>
    </div>
  );
}
