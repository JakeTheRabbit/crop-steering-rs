import * as React from "react";
import {
  AlertTriangle,
  Calendar,
  CalendarRange,
  Download,
  Plus,
  RotateCcw,
  Trash2,
  Upload,
} from "lucide-react";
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
import { buildDefaultAthenaRecipes } from "@/lib/athena-recipes";
import { isDemoData } from "@/lib/api";
import type { OverviewResponse } from "@/lib/types";
import { cn } from "@/lib/utils";

const ATHENA_RECIPES = buildDefaultAthenaRecipes();

type PhaseId = "rooting" | "veg" | "reset" | "flower" | "dry" | "trim";
type ZoomLevel = "day" | "week" | "month" | "sixMonth";

interface ScheduledPhase {
  phase: PhaseId;
  start: string; // YYYY-MM-DD
  duration: number; // days
}

interface ScheduledBatch {
  id: string;
  name: string;
  room: string;
  strain: string;
  recipeId: string;
  tasks: ScheduledPhase[];
}

const PHASE_META: Record<
  PhaseId,
  { label: string; roomType: string; barCls: string; dotCls: string }
> = {
  rooting: {
    label: "Rooting",
    roomType: "Propagation",
    barCls: "bg-cyan-500/85 hover:bg-cyan-500 border-cyan-400/50 text-white",
    dotCls: "bg-cyan-500",
  },
  veg: {
    label: "Veg",
    roomType: "Veg Room",
    barCls: "bg-emerald-500/85 hover:bg-emerald-500 border-emerald-400/50 text-white",
    dotCls: "bg-emerald-500",
  },
  reset: {
    label: "Reset",
    roomType: "Flower Room",
    barCls: "bg-zinc-500/85 hover:bg-zinc-500 border-zinc-400/50 text-white",
    dotCls: "bg-zinc-500",
  },
  flower: {
    label: "Flower",
    roomType: "Flower Room",
    barCls: "bg-violet-500/90 hover:bg-violet-500 border-violet-400/50 text-white",
    dotCls: "bg-violet-500",
  },
  dry: {
    label: "Dry",
    roomType: "Dry/Trim Room",
    barCls: "bg-amber-600/90 hover:bg-amber-600 border-amber-400/50 text-white",
    dotCls: "bg-amber-600",
  },
  trim: {
    label: "Trim",
    roomType: "Dry/Trim Room",
    barCls: "bg-pink-500/85 hover:bg-pink-500 border-pink-400/50 text-white",
    dotCls: "bg-pink-500",
  },
};

const ZOOM_PX: Record<ZoomLevel, number> = {
  day: 36,
  week: 16,
  month: 7,
  sixMonth: 3.2,
};

/** The demo keeps its made-up batches apart from real ones. */
const storageKey = () =>
  isDemoData() ? "cs-grow-scheduler-demo" : "cs-grow-scheduler-batches-v2";
const DAY_MS = 86_400_000;

function addDays(iso: string, days: number): string {
  const d = new Date(`${iso}T00:00:00`);
  d.setDate(d.getDate() + days);
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${dd}`;
}

function diffDays(aIso: string, bIso: string): number {
  const a = new Date(`${aIso}T00:00:00`).getTime();
  const b = new Date(`${bIso}T00:00:00`).getTime();
  return Math.round((b - a) / DAY_MS);
}

function fmtShortDate(iso: string): string {
  const d = new Date(`${iso}T00:00:00`);
  return d.toLocaleDateString("en-US", { month: "short", day: "numeric" });
}

function buildBatchTasks(rootStart: string, flowerDays: number): ScheduledPhase[] {
  const vegStart = addDays(rootStart, 14);
  const resetStart = addDays(vegStart, 11);
  const flowerStart = addDays(vegStart, 14);
  const dryStart = addDays(flowerStart, flowerDays);
  const trimStart = addDays(dryStart, 14);
  return [
    { phase: "rooting", start: rootStart, duration: 14 },
    { phase: "veg", start: vegStart, duration: 14 },
    { phase: "reset", start: resetStart, duration: 3 },
    { phase: "flower", start: flowerStart, duration: flowerDays },
    { phase: "dry", start: dryStart, duration: 14 },
    { phase: "trim", start: trimStart, duration: 7 },
  ];
}

function defaultBatches(): ScheduledBatch[] {
  if (!isDemoData()) return [];
  const today = new Date();
  const baseIso = addDays(today.toISOString().slice(0, 10), -52);
  return [
    {
      id: "a-c1",
      name: "Flower A · Cycle 1",
      room: "Flower A",
      strain: "Permanent Marker",
      recipeId: ATHENA_RECIPES[0]?.id ?? "athena-permanent-marker",
      tasks: buildBatchTasks(baseIso, 63),
    },
    {
      id: "b-c1",
      name: "Flower B · Cycle 1",
      room: "Flower B",
      strain: "Cap Junky",
      recipeId: ATHENA_RECIPES[1]?.id ?? "athena-cap-junky",
      tasks: buildBatchTasks(addDays(baseIso, 34), 63),
    },
    {
      id: "a-c2",
      name: "Flower A · Cycle 2",
      room: "Flower A",
      strain: "Zoap",
      recipeId: ATHENA_RECIPES[2]?.id ?? "athena-zoap",
      tasks: buildBatchTasks(addDays(baseIso, 66), 63),
    },
    {
      id: "b-c2",
      name: "Flower B · Cycle 2",
      room: "Flower B",
      strain: "GMO Cookies",
      recipeId: ATHENA_RECIPES[3]?.id ?? "athena-gmo-cookies",
      tasks: buildBatchTasks(addDays(baseIso, 100), 70),
    },
    {
      id: "a-c3",
      name: "Flower A · Cycle 3",
      room: "Flower A",
      strain: "Gelato 41",
      recipeId: ATHENA_RECIPES[4]?.id ?? "athena-gelato-41",
      tasks: buildBatchTasks(addDays(baseIso, 132), 56),
    },
    {
      id: "b-c3",
      name: "Flower B · Cycle 3",
      room: "Flower B",
      strain: "Permanent Marker",
      recipeId: ATHENA_RECIPES[0]?.id ?? "athena-permanent-marker",
      tasks: buildBatchTasks(addDays(baseIso, 173), 63),
    },
  ];
}

function loadBatches(): ScheduledBatch[] {
  try {
    const raw = localStorage.getItem(storageKey());
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) return parsed;
    }
  } catch {
    /* fallback to default */
  }
  return defaultBatches();
}

interface GrowSchedulerPageProps {
  overview: OverviewResponse;
  onNotify: (msg: string) => void;
  onNavigate?: (page: "recipes" | "climate" | "analytics") => void;
}

export function GrowSchedulerPage({
  overview,
  onNotify,
  onNavigate,
}: GrowSchedulerPageProps) {
  const [batches, setBatches] = React.useState<ScheduledBatch[]>(loadBatches);
  const [zoom, setZoom] = React.useState<ZoomLevel>("month");
  const [roomFilter, setRoomFilter] = React.useState<string>("all");
  const flowerRooms = React.useMemo(() => {
    const own = overview.rooms.filter((r) => r.room.room_type === "flower").map((r) => r.room.name);
    return [...new Set([...own, ...batches.map((b) => b.room)])].sort();
  }, [overview.rooms, batches]);

  // Edit phase modal
  const [editing, setEditing] = React.useState<{
    batchId: string;
    taskIdx: number;
    start: string;
    duration: number;
    cascade: boolean;
  } | null>(null);

  // Add batch modal
  const [addOpen, setAddOpen] = React.useState(false);
  const [newRoom, setNewRoom] = React.useState("");
  const [newStrainId, setNewStrainId] = React.useState(
    ATHENA_RECIPES[0]?.id ?? "athena-permanent-marker",
  );
  const [newRootStart, setNewRootStart] = React.useState(() =>
    addDays(new Date().toISOString().slice(0, 10), 14),
  );
  const [newFlowerDays, setNewFlowerDays] = React.useState(63);

  const importRef = React.useRef<HTMLInputElement | null>(null);

  React.useEffect(() => {
    try {
      localStorage.setItem(storageKey(), JSON.stringify(batches));
    } catch {
      /* ignore quota */
    }
  }, [batches]);

  const todayIso = React.useMemo(() => new Date().toISOString().slice(0, 10), []);

  const visibleBatches = React.useMemo(
    () => (roomFilter === "all" ? batches : batches.filter((b) => b.room === roomFilter)),
    [batches, roomFilter],
  );

  // Timeline bounds across all scheduled batches
  const { startIso, totalDays, months } = React.useMemo(() => {
    let minIso = addDays(todayIso, -21);
    let maxIso = addDays(todayIso, 210);
    for (const b of batches) {
      for (const t of b.tasks) {
        if (t.start < minIso) minIso = t.start;
        const end = addDays(t.start, t.duration + 7);
        if (end > maxIso) maxIso = end;
      }
    }
    const s = addDays(minIso, -7);
    const span = Math.max(90, diffDays(s, maxIso));
    const mList: { label: string; offsetDays: number; widthDays: number }[] = [];
    const cur = new Date(`${s}T00:00:00`);
    cur.setDate(1);
    while (diffDays(s, cur.toISOString().slice(0, 10)) < span) {
      const mStartIso = cur.toISOString().slice(0, 10);
      const next = new Date(cur.getFullYear(), cur.getMonth() + 1, 1);
      const mEndIso = next.toISOString().slice(0, 10);
      const left = Math.max(0, diffDays(s, mStartIso));
      const right = Math.min(span, diffDays(s, mEndIso));
      if (right > left) {
        mList.push({
          label: cur.toLocaleDateString("en-US", { month: "short", year: "2-digit" }),
          offsetDays: left,
          widthDays: right - left,
        });
      }
      cur.setMonth(cur.getMonth() + 1);
    }
    return { startIso: s, totalDays: span, months: mList };
  }, [batches, todayIso]);

  // Conflict detection: overlapping Flower rooms or Dry/Trim rooms
  const conflicts = React.useMemo(() => {
    const found: { kind: string; a: string; b: string; range: string }[] = [];
    const flowerSlots: { batch: string; room: string; start: string; end: string }[] = [];
    const drySlots: { batch: string; start: string; end: string }[] = [];
    for (const b of batches) {
      for (const t of b.tasks) {
        const end = addDays(t.start, t.duration);
        if (t.phase === "flower" || t.phase === "reset") {
          flowerSlots.push({ batch: b.name, room: b.room, start: t.start, end });
        }
        if (t.phase === "dry") {
          drySlots.push({ batch: b.name, start: t.start, end });
        }
      }
    }
    for (let i = 0; i < flowerSlots.length; i++) {
      for (let j = i + 1; j < flowerSlots.length; j++) {
        const x = flowerSlots[i];
        const y = flowerSlots[j];
        if (x.room === y.room && x.batch !== y.batch && x.start < y.end && y.start < x.end) {
          found.push({
            kind: `${x.room} Flower Overlap`,
            a: x.batch,
            b: y.batch,
            range: `${fmtShortDate(x.start > y.start ? x.start : y.start)} – ${fmtShortDate(
              x.end < y.end ? x.end : y.end,
            )}`,
          });
        }
      }
    }
    for (let i = 0; i < drySlots.length; i++) {
      for (let j = i + 1; j < drySlots.length; j++) {
        const x = drySlots[i];
        const y = drySlots[j];
        if (x.start < y.end && y.start < x.end) {
          found.push({
            kind: "Dry Room Overlap",
            a: x.batch,
            b: y.batch,
            range: `${fmtShortDate(x.start > y.start ? x.start : y.start)} – ${fmtShortDate(
              x.end < y.end ? x.end : y.end,
            )}`,
          });
        }
      }
    }
    return found;
  }, [batches]);

  // Upcoming operational milestones (next 45 days)
  const milestones = React.useMemo(() => {
    const out: {
      date: string;
      inDays: number;
      batch: string;
      room: string;
      strain: string;
      event: string;
      badge: "info" | "warning" | "success" | "secondary";
    }[] = [];
    for (const b of batches) {
      const fl = b.tasks.find((t) => t.phase === "flower");
      const rst = b.tasks.find((t) => t.phase === "reset");
      if (fl) {
        const events: [string, string, "info" | "warning" | "success" | "secondary"][] = [
          [fl.start, "Flip to 12/12 Flower", "info"],
          [addDays(fl.start, 21), "Day 21 Defoliation & Lollipop", "warning"],
          [addDays(fl.start, fl.duration - 10), "Ripen / Flush Transition", "secondary"],
          [addDays(fl.start, fl.duration), "Harvest & Hang Dry", "success"],
        ];
        for (const [d, ev, badge] of events) {
          const delta = diffDays(todayIso, d);
          if (delta >= -2 && delta <= 45) {
            out.push({
              date: d,
              inDays: delta,
              batch: b.name,
              room: b.room,
              strain: b.strain,
              event: ev,
              badge,
            });
          }
        }
      }
      if (rst) {
        const delta = diffDays(todayIso, rst.start);
        if (delta >= -1 && delta <= 30) {
          out.push({
            date: rst.start,
            inDays: delta,
            batch: b.name,
            room: b.room,
            strain: b.strain,
            event: "Room Sanitize & Reset",
            badge: "secondary",
          });
        }
      }
    }
    return out.sort((a, b) => a.inDays - b.inDays).slice(0, 8);
  }, [batches, todayIso]);

  const dayPx = ZOOM_PX[zoom];
  const chartW = Math.max(640, Math.round(totalDays * dayPx));
  const todayX = diffDays(startIso, todayIso) * dayPx;

  function savePhaseEdit() {
    if (!editing) return;
    setBatches((prev) =>
      prev.map((b) => {
        if (b.id !== editing.batchId) return b;
        const old = b.tasks[editing.taskIdx];
        const deltaStart = diffDays(old.start, editing.start);
        const deltaDur = editing.duration - old.duration;
        const nextTasks = b.tasks.map((t, idx) => {
          if (idx === editing.taskIdx) {
            return { ...t, start: editing.start, duration: Math.max(1, editing.duration) };
          }
          if (editing.cascade && idx > editing.taskIdx) {
            return { ...t, start: addDays(t.start, deltaStart + deltaDur) };
          }
          return t;
        });
        return { ...b, tasks: nextTasks };
      }),
    );
    onNotify("Updated schedule phase");
    setEditing(null);
  }

  function addBatch(e: React.FormEvent) {
    e.preventDefault();
    const room = newRoom || flowerRooms[0];
    if (!room) return onNotify("Add a flower room first");
    const rec = ATHENA_RECIPES.find((r) => r.id === newStrainId) ?? ATHENA_RECIPES[0];
    const count = batches.filter((b) => b.room === room).length + 1;
    const next: ScheduledBatch = {
      id: `${room.toLowerCase()}-c${count}-${Date.now().toString(36)}`,
      name: `${room} · Cycle ${count}`,
      room,
      strain: rec?.strain ?? "Custom Cultivar",
      recipeId: rec?.id ?? "",
      tasks: buildBatchTasks(newRootStart, Math.max(35, newFlowerDays)),
    };
    setBatches((prev) => [...prev, next]);
    setAddOpen(false);
    onNotify(`Scheduled ${next.name} (${next.strain})`);
  }

  function exportJson() {
    const blob = new Blob([JSON.stringify(batches, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `grow-schedule-${todayIso}.json`;
    a.click();
    URL.revokeObjectURL(url);
    onNotify("Exported grow schedule JSON");
  }

  function importJson(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    file.text().then((txt) => {
      try {
        const parsed = JSON.parse(txt);
        if (!Array.isArray(parsed)) throw new Error("Invalid schedule JSON");
        setBatches(parsed);
        onNotify(`Imported ${parsed.length} scheduled batches`);
      } catch (err) {
        onNotify(err instanceof Error ? err.message : "Failed to import schedule");
      }
    });
    e.target.value = "";
  }

  // Annual harvest throughput calculation
  const harvestsPerYear = batches.filter((b) => {
    const fl = b.tasks.find((t) => t.phase === "flower");
    if (!fl) return false;
    const harv = addDays(fl.start, fl.duration);
    const delta = diffDays(todayIso, harv);
    return delta >= -60 && delta <= 305;
  }).length;

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <CalendarRange className="h-5 w-5 text-primary" />
            Grow Scheduler · Perpetual Harvest Gantt
          </h1>
          <p className="text-sm text-muted-foreground">
            Multi-room batch planning across Rooting, Veg, Reset, Flower, Dry, and Trim with conflict checks & Athena recipe links.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" onClick={() => setAddOpen(true)}>
            <Plus className="h-4 w-4" /> Add Batch
          </Button>
          <Button size="sm" variant="outline" onClick={exportJson}>
            <Download className="h-3.5 w-3.5" /> Export
          </Button>
          <Button
            size="sm"
            variant="outline"
            onClick={() => importRef.current?.click()}
          >
            <Upload className="h-3.5 w-3.5" /> Import
          </Button>
          <input
            ref={importRef}
            type="file"
            accept="application/json"
            className="hidden"
            onChange={importJson}
          />
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setBatches(defaultBatches());
              onNotify(isDemoData() ? "Reset demo perpetual schedule" : "Cleared the schedule");
            }}
            title="Reset schedule"
          >
            <RotateCcw className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>

      {/* KPI Strip */}
      <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
        <Card>
          <CardContent className="p-3.5">
            <span className="text-xs text-muted-foreground">Scheduled Batches</span>
            <p className="text-xl font-semibold tabular-nums mt-0.5">{batches.length}</p>
            <span className="text-[11px] text-muted-foreground">
              Across all flower rooms
            </span>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="p-3.5">
            <span className="text-xs text-muted-foreground">12-Month Harvests</span>
            <p className="text-xl font-semibold tabular-nums mt-0.5">{harvestsPerYear} runs</p>
            <span className="text-[11px] text-muted-foreground">
              ~{Math.round(365 / Math.max(1, harvestsPerYear))}d cadence between chops
            </span>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="p-3.5">
            <span className="text-xs text-muted-foreground">Next Harvest</span>
            <p className="text-xl font-semibold tabular-nums mt-0.5">
              {milestones.find((m) => m.event.includes("Harvest"))
                ? fmtShortDate(milestones.find((m) => m.event.includes("Harvest"))!.date)
                : "—"}
            </p>
            <span className="text-[11px] text-muted-foreground truncate block">
              {milestones.find((m) => m.event.includes("Harvest"))?.strain ?? "Schedule a run"}
            </span>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="p-3.5">
            <span className="text-xs text-muted-foreground">Room Conflicts</span>
            <p
              className={cn(
                "text-xl font-semibold tabular-nums mt-0.5",
                conflicts.length > 0 ? "text-amber-500" : "text-emerald-500",
              )}
            >
              {conflicts.length === 0 ? "None" : `${conflicts.length} overlap`}
            </p>
            <span className="text-[11px] text-muted-foreground">
              Flower & Dry/Trim collision check
            </span>
          </CardContent>
        </Card>
      </div>

      {/* Room Conflict Alert Banner */}
      {conflicts.length > 0 && (
        <div className="rounded-xl border border-amber-500/40 bg-amber-500/10 p-3.5 space-y-1.5">
          <div className="flex items-center gap-2 text-xs font-semibold text-amber-500">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            Room Schedule Overlaps Detected ({conflicts.length})
          </div>
          <div className="flex flex-wrap gap-2 text-xs text-muted-foreground">
            {conflicts.map((c, i) => (
              <span
                key={i}
                className="rounded-md border border-amber-500/30 bg-background/60 px-2 py-0.5"
              >
                <strong className="text-foreground">{c.kind}:</strong> {c.a} vs {c.b} ({c.range})
              </span>
            ))}
          </div>
        </div>
      )}

      {/* Interactive Gantt Chart */}
      <Card>
        <CardHeader className="pb-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="text-base">Facility Cycle Timeline</CardTitle>
              <CardDescription>
                Tap any phase bar to reschedule dates, adjust duration, or cascade-shift the batch.
              </CardDescription>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <div className="flex items-center rounded-lg border bg-muted/40 p-0.5 text-xs">
                {["all", ...flowerRooms].map((rm) => (
                  <button
                    key={rm}
                    type="button"
                    onClick={() => setRoomFilter(rm)}
                    className={cn(
                      "px-2.5 py-1 rounded-md font-medium transition-colors cursor-pointer",
                      roomFilter === rm
                        ? "bg-background text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {rm === "all" ? "All Rooms" : rm}
                  </button>
                ))}
              </div>
              <div className="flex items-center rounded-lg border bg-muted/40 p-0.5 text-xs">
                {(
                  [
                    ["day", "Day"],
                    ["week", "Week"],
                    ["month", "Month"],
                    ["sixMonth", "6 Mo"],
                  ] as [ZoomLevel, string][]
                ).map(([z, lbl]) => (
                  <button
                    key={z}
                    type="button"
                    onClick={() => setZoom(z)}
                    className={cn(
                      "px-2 py-1 rounded-md font-medium transition-colors cursor-pointer",
                      zoom === z
                        ? "bg-background text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {/* Phase Legend */}
          <div className="flex flex-wrap items-center gap-3 pt-2 text-[11px] text-muted-foreground">
            {(Object.keys(PHASE_META) as PhaseId[]).map((p) => (
              <span key={p} className="inline-flex items-center gap-1.5">
                <span className={cn("h-2.5 w-2.5 rounded-xs", PHASE_META[p].dotCls)} />
                {PHASE_META[p].label}
              </span>
            ))}
            <span className="inline-flex items-center gap-1.5 ml-auto">
              <span className="h-3 w-0.5 bg-red-500" />
              Today ({fmtShortDate(todayIso)})
            </span>
          </div>
        </CardHeader>

        <CardContent className="p-0 border-t">
          <div className="overflow-x-auto">
            <div style={{ minWidth: `${chartW + 170}px` }}>
              {/* Month Ruler Header */}
              <div className="flex border-b bg-muted/30 text-[11px] font-medium text-muted-foreground">
                <div className="w-[170px] shrink-0 px-3 py-2 border-r sticky left-0 z-20 bg-card">
                  Batch / Cultivar
                </div>
                <div className="relative h-8 flex-1" style={{ width: `${chartW}px` }}>
                  {months.map((m) => (
                    <div
                      key={`${m.label}-${m.offsetDays}`}
                      className="absolute top-0 bottom-0 border-r border-border/60 px-2 flex items-center truncate"
                      style={{
                        left: `${m.offsetDays * dayPx}px`,
                        width: `${m.widthDays * dayPx}px`,
                      }}
                    >
                      {m.label}
                    </div>
                  ))}
                </div>
              </div>

              {/* Batch Rows */}
              <div className="divide-y">
                {visibleBatches.map((batch) => (
                  <div key={batch.id} className="flex items-stretch hover:bg-accent/15">
                    <div className="w-[170px] shrink-0 px-3 py-2.5 border-r sticky left-0 z-20 bg-card flex flex-col justify-center">
                      <div className="flex items-center justify-between gap-1">
                        <span className="text-xs font-semibold truncate">{batch.name}</span>
                        <Badge variant="outline" className="text-[10px] px-1.5 py-0">
                          {batch.room}
                        </Badge>
                      </div>
                      <div className="flex items-center justify-between gap-1 mt-0.5">
                        <button
                          type="button"
                          onClick={() => onNavigate?.("recipes")}
                          className="text-[11px] text-muted-foreground hover:text-primary truncate cursor-pointer text-left"
                          title="Open Strain Recipe Library"
                        >
                          {batch.strain}
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            setBatches((prev) => prev.filter((b) => b.id !== batch.id));
                            onNotify(`Removed ${batch.name}`);
                          }}
                          className="text-muted-foreground/60 hover:text-destructive cursor-pointer"
                          title="Delete batch"
                        >
                          <Trash2 className="h-3 w-3" />
                        </button>
                      </div>
                    </div>

                    <div
                      className="relative h-12 flex-1"
                      style={{ width: `${chartW}px` }}
                    >
                      {/* Month gridlines */}
                      {months.map((m) => (
                        <div
                          key={m.offsetDays}
                          className="absolute top-0 bottom-0 border-r border-border/30 pointer-events-none"
                          style={{ left: `${m.offsetDays * dayPx}px` }}
                        />
                      ))}

                      {/* Today line */}
                      {todayX >= 0 && todayX <= chartW && (
                        <div
                          className="absolute top-0 bottom-0 w-0.5 bg-red-500/80 z-10 pointer-events-none"
                          style={{ left: `${todayX}px` }}
                        />
                      )}

                      {/* Phase Bars */}
                      {batch.tasks.map((task, idx) => {
                        const left = diffDays(startIso, task.start) * dayPx;
                        const width = Math.max(18, task.duration * dayPx);
                        const meta = PHASE_META[task.phase];
                        return (
                          <button
                            key={`${batch.id}-${task.phase}-${idx}`}
                            type="button"
                            onClick={() =>
                              setEditing({
                                batchId: batch.id,
                                taskIdx: idx,
                                start: task.start,
                                duration: task.duration,
                                cascade: true,
                              })
                            }
                            style={{ left: `${left}px`, width: `${width}px` }}
                            title={`${batch.name} · ${meta.label}: ${fmtShortDate(task.start)} → ${fmtShortDate(
                              addDays(task.start, task.duration),
                            )} (${task.duration}d)`}
                            className={cn(
                              "absolute top-2 h-8 rounded-md border px-1.5 text-[10px] font-semibold flex items-center justify-between overflow-hidden shadow-xs transition-all cursor-pointer tabular-nums",
                              meta.barCls,
                            )}
                          >
                            <span className="truncate">{meta.label}</span>
                            {width >= 44 && (
                              <span className="opacity-85 ml-1 shrink-0">{task.duration}d</span>
                            )}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Upcoming Milestones Calendar */}
      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base flex items-center gap-2">
            <Calendar className="h-4 w-4 text-primary" />
            Upcoming Facility Milestones (Next 45 Days)
          </CardTitle>
          <CardDescription>
            Auto-calculated flip dates, Day-21 defoliations, ripen flushes, room resets, and harvests.
          </CardDescription>
        </CardHeader>
        <CardContent>
          {milestones.length === 0 ? (
            <p className="text-sm text-muted-foreground py-4 text-center">
              No milestones scheduled in the next 45 days.
            </p>
          ) : (
            <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-4">
              {milestones.map((m, i) => (
                <div
                  key={i}
                  className="rounded-lg border bg-muted/20 p-3 space-y-1.5"
                >
                  <div className="flex items-center justify-between gap-2">
                    <Badge variant={m.badge} className="text-[10px]">
                      {m.inDays === 0
                        ? "TODAY"
                        : m.inDays < 0
                          ? `${Math.abs(m.inDays)}d ago`
                          : `in ${m.inDays}d`}
                    </Badge>
                    <span className="text-xs font-medium tabular-nums text-muted-foreground">
                      {fmtShortDate(m.date)}
                    </span>
                  </div>
                  <p className="text-xs font-semibold">{m.event}</p>
                  <p className="text-[11px] text-muted-foreground truncate">
                    {m.batch} · {m.strain}
                  </p>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      {/* Edit Phase Dialog */}
      <Dialog
        open={!!editing}
        onOpenChange={(o) => !o && setEditing(null)}
        title={
          editing
            ? `Edit ${
                PHASE_META[
                  batches.find((b) => b.id === editing.batchId)?.tasks[editing.taskIdx]
                    ?.phase ?? "flower"
                ].label
              } Phase`
            : "Edit Phase"
        }
        description="Adjust start date or duration. Enable cascade to shift downstream phases automatically."
        footer={
          <>
            <Button variant="outline" size="sm" onClick={() => setEditing(null)}>
              Cancel
            </Button>
            <Button size="sm" onClick={savePhaseEdit}>
              Save Phase
            </Button>
          </>
        }
      >
        {editing && (
          <div className="space-y-3">
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1">
                <Label className="text-xs">Start Date</Label>
                <Input
                  type="date"
                  value={editing.start}
                  onChange={(e) => setEditing({ ...editing, start: e.target.value })}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Duration (days)</Label>
                <Input
                  type="number"
                  min={1}
                  max={120}
                  value={editing.duration}
                  onChange={(e) =>
                    setEditing({ ...editing, duration: Number(e.target.value) })
                  }
                />
              </div>
            </div>
            <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer">
              <input
                type="checkbox"
                checked={editing.cascade}
                onChange={(e) => setEditing({ ...editing, cascade: e.target.checked })}
                className="rounded border-input"
              />
              Cascade-shift later phases in this batch (Dry / Trim / Flower)
            </label>
          </div>
        )}
      </Dialog>

      {/* Add Batch Dialog */}
      <Dialog
        open={addOpen}
        onOpenChange={setAddOpen}
        title="Schedule New Grow Batch"
        description="Auto-generates Rooting (14d), Veg (14d), Reset (3d), Flower, Dry (14d), and Trim (7d)."
        footer={
          <>
            <Button variant="outline" size="sm" onClick={() => setAddOpen(false)}>
              Cancel
            </Button>
            <Button size="sm" onClick={addBatch}>
              Add to Schedule
            </Button>
          </>
        }
      >
        <form onSubmit={addBatch} className="space-y-3">
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1">
              <Label className="text-xs">Flower Room</Label>
              <select
                value={newRoom || flowerRooms[0] || ""}
                onChange={(e) => setNewRoom(e.target.value)}
                className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm"
              >
                {flowerRooms.map((name) => (
                  <option key={name}>{name}</option>
                ))}
              </select>
            </div>
            <div className="space-y-1">
              <Label className="text-xs">Athena Strain Recipe</Label>
              <select
                value={newStrainId}
                onChange={(e) => {
                  const id = e.target.value;
                  setNewStrainId(id);
                  const r = ATHENA_RECIPES.find((x) => x.id === id);
                  if (r) setNewFlowerDays(r.total_days);
                }}
                className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm"
              >
                {ATHENA_RECIPES.map((r) => (
                  <option key={r.id} value={r.id}>
                    {r.strain} ({r.total_days}d)
                  </option>
                ))}
              </select>
            </div>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div className="space-y-1">
              <Label className="text-xs">Clone / Rooting Start</Label>
              <Input
                type="date"
                value={newRootStart}
                onChange={(e) => setNewRootStart(e.target.value)}
              />
            </div>
            <div className="space-y-1">
              <Label className="text-xs">Flower Length (days)</Label>
              <Input
                type="number"
                min={42}
                max={90}
                value={newFlowerDays}
                onChange={(e) => setNewFlowerDays(Number(e.target.value))}
              />
            </div>
          </div>
        </form>
      </Dialog>
    </div>
  );
}
